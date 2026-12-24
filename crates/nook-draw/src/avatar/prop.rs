//! 立體道具（#1127）：黑板旁可以轉的鍋具、麵包板。靜態 GLB 讀成只有一根「骨頭」的 [`Model`]，
//! 沿用人物那套 [`super::render::Offscreen`] 畫（畫布用正方形）；轉它就是轉那根骨頭，光不跟著轉。
use std::collections::HashMap;

use glam::{Mat3, Mat4, Vec3};

use super::model::{Alpha, Image, LoadError, Material, Mesh, Model, Node, Prim, Skin};
use super::Frame;

/// 跟後端收檔的上限同一組
const MAX_BYTES: usize = 5 * 1024 * 1024;
const MAX_TRIANGLES: usize = 30_000;
/// 整個檔（不是每個部分）的頂點；展開前照宣告的筆數算，記憶體爆掉接不住
const MAX_VERTICES: usize = MAX_TRIANGLES * 3;
/// 一個部分就是一組 GPU 緩衝
const MAX_PARTS: usize = 64;
const MAX_TEX: u32 = 1024;
/// 縮到外接球這麼大：人物的鏡頭（離 2.0、垂直 24 度）剛好整個看得到，轉到哪都不出框
const RADIUS: f32 = 0.4;
/// 畫面上墊的底色，深淺色都一樣：黑鍋子放在深色黑板上會看不見
pub const PAPER: u32 = 0xf3f0e8;
/// 暗面是亮面的幾成
const SHADE: f32 = 0.55;

/// 轉到 yaw（左右）、pitch（上下，最多四分之一圈）弧度的那一幀
pub fn frame(yaw: f32, pitch: f32) -> Frame {
    let finite = |a: f32| if a.is_finite() { a } else { 0.0 };
    let limit = std::f32::consts::FRAC_PI_2;
    let turn = Mat4::from_rotation_x(finite(pitch).clamp(-limit, limit))
        * Mat4::from_rotation_y(finite(yaw));
    Frame {
        joints: vec![vec![turn]],
        morph: vec![vec![]],
        // 鏡頭看的高度是 head_y - CAM_DROP，道具中心在 0
        head_y: super::render::CAM_DROP,
    }
}

/// 檔案是外面來的：gltf crate 讀到怪資料會 panic 的地方也當成壞檔
pub fn load(bytes: &[u8]) -> Result<Model, LoadError> {
    std::panic::catch_unwind(|| read(bytes)).unwrap_or(Err(LoadError::Bad("讀 GLB 出錯")))
}

fn read(bytes: &[u8]) -> Result<Model, LoadError> {
    if bytes.len() > MAX_BYTES {
        return Err(LoadError::Bad("道具檔超過 5 MB"));
    }
    let gltf::Gltf {
        document: doc,
        blob,
    } = gltf::Gltf::from_slice(bytes).map_err(LoadError::Gltf)?;
    // 壓縮過的（extensionsRequired）gltf crate 上面就擋了。不給基底路徑：指到外面檔案的不讀
    let buffers = gltf::import_buffers(&doc, None, blob).map_err(LoadError::Gltf)?;

    let mut prims = Vec::new();
    let (mut triangles, mut vertices) = (0, 0usize);
    let mut seen = vec![false; doc.nodes().len()];
    let scene = doc.default_scene().or_else(|| doc.scenes().next());
    let mut stack: Vec<(gltf::Node, Mat4)> = scene
        .ok_or(LoadError::Missing("scene"))?
        .nodes()
        .map(|n| (n, Mat4::IDENTITY))
        .collect();
    while let Some((node, parent)) = stack.pop() {
        if std::mem::replace(&mut seen[node.index()], true) {
            return Err(LoadError::Bad("節點重複或成環"));
        }
        let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        stack.extend(node.children().map(|c| (c, world)));
        let Some(mesh) = node.mesh() else { continue };
        let linear = Mat3::from_mat4(world);
        let turn_normal = linear.inverse().transpose();
        for p in mesh.primitives() {
            if p.mode() != gltf::mesh::Mode::Triangles {
                return Err(LoadError::Bad("只收三角形"));
            }
            // 展開之前先看宣告的筆數（稀疏的幾百 bytes 就能宣告幾千萬筆）
            let declared = |k| p.get(&k).map_or(0, |a| a.count());
            let count = declared(gltf::Semantic::Positions);
            let extra =
                declared(gltf::Semantic::Normals).max(declared(gltf::Semantic::TexCoords(0)));
            vertices = vertices.saturating_add(count.max(extra));
            if vertices > MAX_VERTICES {
                return Err(LoadError::Bad("頂點太多"));
            }
            triangles += p.indices().map_or(count, |i| i.count()).div_ceil(3);
            if triangles > MAX_TRIANGLES {
                return Err(LoadError::Bad("三角形超過 30,000"));
            }
            if prims.len() == MAX_PARTS {
                return Err(LoadError::Bad("分成太多部分"));
            }
            let r = p.reader(|b| buffers.get(b.index()).map(|d| &d.0[..]));
            let positions: Vec<[f32; 3]> = r
                .read_positions()
                .ok_or(LoadError::Missing("POSITION"))?
                .map(|v| world.transform_point3(Vec3::from(v)).to_array())
                .collect();
            let count = positions.len();
            if positions.iter().flatten().any(|v| !v.is_finite()) {
                return Err(LoadError::Bad("座標不是數字"));
            }
            let mut indices: Vec<u32> = r
                .read_indices()
                .map(|i| i.into_u32().collect())
                .unwrap_or_else(|| (0..count as u32).collect());
            indices.truncate(indices.len() / 3 * 3);
            if indices.iter().any(|&i| i as usize >= count) {
                return Err(LoadError::Bad("頂點編號越界"));
            }
            // 鏡射過的節點，三角形的繞向反過來
            if linear.determinant() < 0.0 {
                indices
                    .as_chunks_mut::<3>()
                    .0
                    .iter_mut()
                    .for_each(|t| t.swap(1, 2));
            }
            let mut normals: Vec<Vec3> = match r.read_normals() {
                Some(n) => n.map(|v| turn_normal * Vec3::from(v)).collect(),
                None => flat_normals(&positions, &indices),
            };
            normals.resize(count, Vec3::Z);
            let mut uvs: Vec<[f32; 2]> = r
                .read_tex_coords(0)
                .map(|i| i.into_f32().collect())
                .unwrap_or_default();
            uvs.resize(count, [0.0; 2]);
            prims.push(Prim {
                positions,
                normals: normals
                    .into_iter()
                    .map(|n| n.normalize_or(Vec3::Z).to_array())
                    .collect(),
                uvs,
                joints: vec![[0; 4]; count],
                weights: vec![[1.0, 0.0, 0.0, 0.0]; count],
                indices,
                // 沒指定材質的用最後那個預設材質
                material: p.material().index().unwrap_or(doc.materials().len()),
                targets: vec![],
            });
        }
    }
    fit(&mut prims)?;

    let mut materials: Vec<Material> = doc
        .materials()
        .map(|m| {
            let pbr = m.pbr_metallic_roughness();
            let tex = pbr
                .base_color_texture()
                .map(|t| t.texture().source().index());
            let alpha = match m.alpha_mode() {
                gltf::material::AlphaMode::Opaque => Alpha::Opaque,
                gltf::material::AlphaMode::Mask => Alpha::Mask,
                gltf::material::AlphaMode::Blend => Alpha::Blend,
            };
            let cutoff = m.alpha_cutoff().unwrap_or(0.5);
            material(
                pbr.base_color_factor(),
                tex,
                alpha,
                cutoff,
                m.double_sided(),
            )
        })
        .collect();
    materials.push(material([1.0; 4], None, Alpha::Opaque, 0.5, false));

    let mut used = doc
        .images()
        .filter(|i| materials.iter().any(|m| m.base_tex == Some(i.index())));
    let first = used.next();
    if used.next().is_some() {
        return Err(LoadError::Bad("貼圖超過 1 張"));
    }
    let mut images: Vec<Image> = doc
        .images()
        .map(|_| Image {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        })
        .collect();
    if let Some(img) = first {
        images[img.index()] = texture(img.source(), &buffers)?;
    }

    let model = Model {
        nodes: vec![Node {
            parent: None,
            t: Vec3::ZERO,
            r: glam::Quat::IDENTITY,
            s: Vec3::ONE,
        }],
        humanoid: HashMap::new(),
        meshes: vec![Mesh {
            node: 0,
            skin: 0,
            prims,
        }],
        skins: vec![Skin {
            joints: vec![0],
            inverse_bind: vec![Mat4::IDENTITY],
        }],
        materials,
        images,
        expressions: HashMap::new(),
        eyes: None,
        springs: Default::default(),
    };
    model.check()?;
    Ok(model)
}

/// 解開之前先看檔頭的尺寸：幾百 KB 的圖解開可以是幾百 MB
fn texture(
    source: gltf::image::Source,
    buffers: &[gltf::buffer::Data],
) -> Result<Image, LoadError> {
    let bad = || LoadError::Bad("貼圖讀不出來（只收包在檔裡的 PNG、JPEG）");
    let gltf::image::Source::View { view, .. } = source else {
        return Err(bad());
    };
    let bytes = buffers
        .get(view.buffer().index())
        .and_then(|b| b.0.get(view.offset()..)?.get(..view.length()))
        .ok_or_else(bad)?;
    let reader = || {
        image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|_| bad())
    };
    let (w, h) = reader()?.into_dimensions().map_err(|_| bad())?;
    if w.max(h) > MAX_TEX {
        return Err(LoadError::Bad("貼圖超過 1024"));
    }
    let rgba = reader()?.decode().map_err(|_| bad())?.into_rgba8();
    Ok(Image {
        width: w,
        height: h,
        rgba: rgba.into_raw(),
    })
}

/// 兩段明暗、沒有外框；暗面用同一張貼圖壓暗
fn material(
    base: [f32; 4],
    tex: Option<usize>,
    alpha: Alpha,
    cutoff: f32,
    double_sided: bool,
) -> Material {
    Material {
        base_color: base,
        base_tex: tex,
        shade_color: [base[0] * SHADE, base[1] * SHADE, base[2] * SHADE],
        shade_tex: tex,
        shading_shift: 0.0,
        shading_toony: 0.2,
        alpha,
        cutoff,
        double_sided,
        outline_width: 0.0,
        outline_color: [0.0; 3],
        lift: 1.0,
    }
}

/// 沒附法線的：用相鄰三角形的面法線平均
fn flat_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<Vec3> {
    let mut out = vec![Vec3::ZERO; positions.len()];
    for t in indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| Vec3::from(positions[i as usize]));
        let n = (b - a).cross(c - a);
        t.iter().for_each(|&i| out[i as usize] += n);
    }
    out
}

/// 移到原點、縮到固定大小
fn fit(prims: &mut [Prim]) -> Result<(), LoadError> {
    let all = || {
        prims
            .iter()
            .flat_map(|p| p.positions.iter().map(|v| Vec3::from(*v)))
    };
    let (lo, hi) = all().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), v| {
        (lo.min(v), hi.max(v))
    });
    let center = (lo + hi) / 2.0;
    let radius = all().map(|v| v.distance(center)).fold(0.0, f32::max);
    if !(radius > 0.0 && radius.is_finite()) {
        return Err(LoadError::Bad("沒有看得到的形狀"));
    }
    for v in prims.iter_mut().flat_map(|p| p.positions.iter_mut()) {
        *v = ((Vec3::from(*v) - center) * (RADIUS / radius)).to_array();
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 一個三角形的 GLB；各欄給測試改
    pub(crate) struct Glb {
        extra: &'static str,
        node: &'static str,
        parts: usize,
        /// 頂點宣告幾筆（超過 3 筆的用稀疏的寫法，檔不會變大）
        declared: usize,
        indices: Vec<u32>,
        texture: Option<Vec<u8>>,
    }

    impl Default for Glb {
        fn default() -> Self {
            Glb {
                extra: "",
                node: "",
                parts: 1,
                declared: 3,
                indices: vec![0, 1, 2],
                texture: None,
            }
        }
    }

    impl Glb {
        pub(crate) fn build(&self) -> Vec<u8> {
            let mut bin: Vec<u8> = [[10.0f32, 0.0, 0.0], [12.0, 0.0, 0.0], [10.0, 2.0, 0.0]]
                .iter()
                .flatten()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            bin.extend(self.indices.iter().flat_map(|i| i.to_le_bytes()));
            let at = bin.len();
            let mut material = String::new();
            let mut view = String::new();
            if let Some(t) = &self.texture {
                bin.extend(t);
                bin.resize(bin.len().next_multiple_of(4), 0);
                view = format!(
                    r#",{{"buffer":0,"byteOffset":{at},"byteLength":{}}}"#,
                    t.len()
                );
                material = r#""materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],"textures":[{"source":0}],"images":[{"bufferView":2,"mimeType":"image/png"}],"#.into();
            }
            let base = if self.declared == 3 {
                r#""bufferView":0,"#.to_string()
            } else {
                r#""sparse":{"count":1,"indices":{"bufferView":1,"componentType":5125},"values":{"bufferView":0}},"#.to_string()
            };
            let mat = if material.is_empty() {
                ""
            } else {
                r#","material":0"#
            };
            let part = format!(r#"{{"attributes":{{"POSITION":0}},"indices":1{mat}}}"#);
            let parts = vec![part; self.parts].join(",");
            let mut json = format!(
                r#"{{"asset":{{"version":"2.0"}},{}{material}"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0{}}}],
"meshes":[{{"primitives":[{parts}]}}],
"accessors":[{{{base}"componentType":5126,"count":{},"type":"VEC3","min":[10,0,0],"max":[12,2,0]}},
{{"bufferView":1,"componentType":5125,"count":{},"type":"SCALAR"}}],
"bufferViews":[{{"buffer":0,"byteLength":36}},{{"buffer":0,"byteOffset":36,"byteLength":{}}}{view}],
"buffers":[{{"byteLength":{}}}]}}"#,
                self.extra,
                self.node,
                self.declared,
                self.indices.len(),
                self.indices.len() * 4,
                bin.len()
            )
            .into_bytes();
            json.resize(json.len().next_multiple_of(4), b' ');
            let total = 12 + 8 + json.len() + 8 + bin.len();
            let mut out = b"glTF".to_vec();
            out.extend(2u32.to_le_bytes());
            out.extend((total as u32).to_le_bytes());
            out.extend((json.len() as u32).to_le_bytes());
            out.extend(b"JSON");
            out.extend(json);
            out.extend((bin.len() as u32).to_le_bytes());
            out.extend(b"BIN\0");
            out.extend(bin);
            out
        }
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(w, h)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    /// 為什麼不收（收了、或是別的錯就紅）
    fn why(g: Glb) -> &'static str {
        match load(&g.build()) {
            Err(LoadError::Bad(s)) => s,
            other => panic!("{:?}", other.err()),
        }
    }

    #[test]
    fn 讀進來置中縮到固定大小() {
        let m = load(&Glb::default().build()).unwrap();
        let p = &m.meshes[0].prims[0];
        let far = p
            .positions
            .iter()
            .map(|v| Vec3::from(*v).length())
            .fold(0.0, f32::max);
        assert!((far - RADIUS).abs() < 1e-5, "{far}");
        assert_eq!(p.indices, [0, 1, 2]);
        assert_eq!(p.normals[0], [0.0, 0.0, 1.0]);
    }

    #[test]
    fn 鏡射過的節點三角形繞向反過來() {
        let g = Glb {
            node: r#","scale":[-1,1,1]"#,
            ..Default::default()
        };
        assert_eq!(
            load(&g.build()).unwrap().meshes[0].prims[0].indices,
            [0, 2, 1]
        );
    }

    #[test]
    fn 貼圖解得開() {
        let g = Glb {
            texture: Some(png(4, 2)),
            ..Default::default()
        };
        let m = load(&g.build()).unwrap();
        assert_eq!((m.images[0].width, m.images[0].height), (4, 2));
    }

    #[test]
    fn 超過上限和壞檔不收() {
        let d = Glb::default;
        assert_eq!(
            why(Glb {
                indices: vec![0, 1, 3],
                ..d()
            }),
            "頂點編號越界"
        );
        let many = vec![0; (MAX_TRIANGLES + 1) * 3];
        assert_eq!(
            why(Glb {
                indices: many,
                ..d()
            }),
            "三角形超過 30,000"
        );
        // 一個部分沒超過，全部加起來超過
        assert_eq!(
            why(Glb {
                declared: 2000,
                parts: 46,
                ..d()
            }),
            "頂點太多"
        );
        assert_eq!(
            why(Glb {
                declared: 20_000_000,
                ..d()
            }),
            "頂點太多"
        );
        assert_eq!(
            why(Glb {
                parts: MAX_PARTS + 1,
                ..d()
            }),
            "分成太多部分"
        );
        assert_eq!(
            why(Glb {
                texture: Some(png(MAX_TEX + 1, 1)),
                ..d()
            }),
            "貼圖超過 1024"
        );
        let draco = r#""extensionsRequired":["KHR_draco_mesh_compression"],"#;
        assert!(load(
            &Glb {
                extra: draco,
                ..d()
            }
            .build()
        )
        .is_err());
        assert!(load(b"not a glb").is_err());
        assert!(load(&vec![0; MAX_BYTES + 1]).is_err());
        let cut = d().build();
        assert!(load(&cut[..cut.len() - 8]).is_err());
    }

    #[test]
    fn 轉動值壞掉當沒轉() {
        assert_eq!(frame(f32::NAN, f32::INFINITY).joints[0][0], Mat4::IDENTITY);
    }
}
