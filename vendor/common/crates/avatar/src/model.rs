//! 讀 VRM 1.0（.vrm 就是 glb）：幾何、骨架、貼圖用 gltf crate 讀；VRMC_vrm（骨架對照、表情）、
//! VRMC_materials_mtoon（卡通材質參數）從 glb 的 JSON 直接讀。VRM 0.x 不讀：Natasha 的檔是 1.0。
use std::collections::HashMap;

use glam::{Quat, Vec3};
use serde_json::Value;

#[derive(Debug)]
pub enum LoadError {
    Gltf(gltf::Error),
    /// 不是 VRM 1.0（沒有 VRMC_vrm）
    NotVrm1,
    /// 缺必要的資料（說明是哪個）
    Missing(&'static str),
    /// 資料自相矛盾（編號越界、筆數對不上、父子成環）
    Bad(&'static str),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Gltf(e) => write!(f, "讀不了 glTF：{e}"),
            LoadError::NotVrm1 => write!(f, "不是 VRM 1.0"),
            LoadError::Missing(w) => write!(f, "模型缺 {w}"),
            LoadError::Bad(w) => write!(f, "模型資料不對：{w}"),
        }
    }
}
impl std::error::Error for LoadError {}

#[derive(Clone, Debug)]
pub struct Node {
    pub parent: Option<usize>,
    pub t: Vec3,
    pub r: Quat,
    pub s: Vec3,
}

/// 作者沒做頭髮陰影時用的暗面顏色（線性色）
const HAIR_SHADE: [f32; 3] = [0.62, 0.50, 0.52];

/// 暗面顏色：照檔案，兩種例外。頭髮的暗面設得跟亮面一模一樣（整頭一片平的色塊）時補一點暖色陰影；
/// 衣服只改了亮面的色、暗面還是灰的（背光處透出一塊灰黃色）時，暗面跟著染成那個色
fn shade_color(
    name: Option<&str>,
    base: [f32; 4],
    factor: [f32; 3],
    shade_tex: Option<usize>,
    base_tex: Option<usize>,
) -> [f32; 3] {
    let is = |k: &str| name.is_some_and(|n| n.contains(k));
    let spread = |c: &[f32]| {
        c.iter().fold(0.0, |m, &v| f32::max(m, v)) - c.iter().fold(1.0, |m, &v| f32::min(m, v))
    };
    let flat = factor == [1.0; 3] && shade_tex.is_none_or(|t| Some(t) == base_tex);
    if flat && is("HAIR") {
        HAIR_SHADE
    } else if is("CLOTH") && spread(&base[..3]) > 0.2 && spread(&factor) < 0.1 {
        std::array::from_fn(|i| factor[i] * base[i])
    } else {
        factor
    }
}

/// 一個 primitive 的頂點（蒙皮前、表情前）
pub struct Prim {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    pub material: usize,
    /// 表情用的 morph：每個 target 的位置和法線差（沒有的 primitive 是空的）
    pub targets: Vec<(Vec<Vec3a>, Vec<Vec3a>)>,
}

/// 一個頂點的 x、y、z（glTF 的原樣，直接傳給 GPU）
pub type Vec3a = [f32; 3];

pub struct Mesh {
    /// 掛在哪個節點（表情的 morphTargetBinds 用節點指）
    pub node: usize,
    pub skin: usize,
    pub prims: Vec<Prim>,
}

pub struct Skin {
    pub joints: Vec<usize>,
    pub inverse_bind: Vec<glam::Mat4>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpha {
    Opaque,
    Mask,
    Blend,
}

/// MToon 的參數（只取畫得到的：亮面、暗面、陰影分界、外框）
#[derive(Clone, Debug)]
pub struct Material {
    pub base_color: [f32; 4],
    pub base_tex: Option<usize>,
    pub shade_color: [f32; 3],
    /// MToon 的 shadeMultiplyTexture（圖片編號）；暗面顏色 = shade_color × 這張
    pub shade_tex: Option<usize>,
    pub shading_shift: f32,
    pub shading_toony: f32,
    pub alpha: Alpha,
    pub cutoff: f32,
    pub double_sided: bool,
    /// 外框寬（公尺；worldCoordinates 模式）；0＝沒有外框
    pub outline_width: f32,
    pub outline_color: [f32; 3],
    /// 道具用：太黑的地方補多少灰和亮邊（0～1）；人物是 0
    pub lift: f32,
}

/// 貼圖（已解成 RGBA8）
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 貼圖最長的邊：人物最大畫到一千多像素高，再細也看不到
const MAX_TEX: u32 = 1024;

impl Image {
    /// 2×2 平均縮一半
    pub fn half(&self) -> Image {
        let (w, h) = (self.width, self.height);
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut rgba = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                for c in 0..4 {
                    let at = |xx: u32, yy: u32| {
                        self.rgba[((yy.min(h - 1) * w + xx.min(w - 1)) * 4 + c) as usize] as u32
                    };
                    let s = at(2 * x, 2 * y)
                        + at(2 * x + 1, 2 * y)
                        + at(2 * x, 2 * y + 1)
                        + at(2 * x + 1, 2 * y + 1);
                    rgba[((y * nw + x) * 4 + c) as usize] = (s / 4) as u8;
                }
            }
        }
        Image {
            width: nw,
            height: nh,
            rgba,
        }
    }
}

pub struct Model {
    pub nodes: Vec<Node>,
    /// VRM 的骨頭名（hips、neck、leftUpperArm…）→ 節點
    pub humanoid: HashMap<String, usize>,
    pub meshes: Vec<Mesh>,
    pub skins: Vec<Skin>,
    pub materials: Vec<Material>,
    pub images: Vec<Image>,
    /// 表情名（aa、blink、happy…）→ [(節點, morph 編號, 權重)]
    pub expressions: HashMap<String, Vec<(usize, usize, f32)>>,
    /// 眼睛能轉多少；不是用骨頭轉眼睛的模型是 None（眼睛不動）
    pub eyes: Option<super::motion::EyeRange>,
    /// 彈簧骨（VRMC_springBone）；沒有就是空的
    pub springs: super::spring::Setup,
}

fn f32s<const N: usize>(v: Option<&Value>, default: [f32; N]) -> [f32; N] {
    let mut out = default;
    if let Some(a) = v.and_then(Value::as_array) {
        for (o, x) in out.iter_mut().zip(a) {
            *o = x.as_f64().unwrap_or(0.0) as f32;
        }
    }
    out
}

/// VRoid 臉上分開的眉、眼、嘴變形也能用名字叫（motion::PARTS）；模型自己定義的同名表情優先
fn name_targets(
    json: &Value,
    node: usize,
    mesh: usize,
    expressions: &mut HashMap<String, Vec<(usize, usize, f32)>>,
) {
    let at = format!("/meshes/{mesh}");
    let names = json
        .pointer(&format!("{at}/extras/targetNames"))
        .or_else(|| json.pointer(&format!("{at}/primitives/0/extras/targetNames")))
        .and_then(Value::as_array);
    for (i, name) in names.into_iter().flatten().enumerate() {
        if let Some(name) = name.as_str().filter(|s| s.starts_with("Fcl_")) {
            expressions
                .entry(name.to_string())
                .or_insert_with(|| vec![(node, i, 1.0)]);
        }
    }
}

impl Model {
    pub fn load(bytes: &[u8]) -> Result<Model, LoadError> {
        let glb = gltf::Glb::from_slice(bytes).map_err(LoadError::Gltf)?;
        let json: Value =
            serde_json::from_slice(&glb.json).map_err(|_| LoadError::Missing("JSON"))?;
        let vrm = json
            .pointer("/extensions/VRMC_vrm")
            .ok_or(LoadError::NotVrm1)?;
        let gltf::Gltf {
            document: doc,
            blob,
        } = gltf::Gltf::from_slice(bytes).map_err(LoadError::Gltf)?;
        let buffers = gltf::import_buffers(&doc, None, blob).map_err(LoadError::Gltf)?;

        let mut nodes: Vec<Node> = doc
            .nodes()
            .map(|n| {
                let (t, r, s) = n.transform().decomposed();
                Node {
                    parent: None,
                    t: Vec3::from(t),
                    r: Quat::from_array(r),
                    s: Vec3::from(s),
                }
            })
            .collect();
        for n in doc.nodes() {
            for c in n.children() {
                nodes[c.index()].parent = Some(n.index());
            }
        }

        let humanoid = vrm
            .pointer("/humanoid/humanBones")
            .and_then(Value::as_object)
            .ok_or(LoadError::Missing("humanoid"))?
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.get("node")?.as_u64()? as usize)))
            .collect();

        let mut expressions = HashMap::new();
        for group in ["preset", "custom"] {
            let Some(map) = vrm
                .pointer(&format!("/expressions/{group}"))
                .and_then(Value::as_object)
            else {
                continue;
            };
            for (name, e) in map {
                let binds = e
                    .get("morphTargetBinds")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|b| {
                                Some((
                                    b.get("node")?.as_u64()? as usize,
                                    b.get("index")?.as_u64()? as usize,
                                    b.get("weight")?.as_f64()? as f32,
                                ))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                expressions.insert(name.clone(), binds);
            }
        }
        for n in doc.nodes() {
            if let Some(mesh) = n.mesh() {
                name_targets(&json, n.index(), mesh.index(), &mut expressions);
            }
        }

        let jmats = json.get("materials").and_then(Value::as_array);
        let materials: Vec<Material> = doc
            .materials()
            .map(|m| {
                let pbr = m.pbr_metallic_roughness();
                let mt = m
                    .index()
                    .and_then(|i| jmats?.get(i)?.pointer("/extensions/VRMC_materials_mtoon"));
                let mt = mt.unwrap_or(&Value::Null);
                let outline =
                    mt.get("outlineWidthMode").and_then(Value::as_str) == Some("worldCoordinates");
                let base_tex = pbr
                    .base_color_texture()
                    .map(|t| t.texture().source().index());
                let shade_tex = mt
                    .pointer("/shadeMultiplyTexture/index")
                    .and_then(Value::as_u64)
                    .and_then(|i| doc.textures().nth(i as usize))
                    .map(|t| t.source().index());
                let shade_color = shade_color(
                    m.name(),
                    pbr.base_color_factor(),
                    f32s(mt.get("shadeColorFactor"), [1.0; 3]),
                    shade_tex,
                    base_tex,
                );
                Material {
                    base_color: pbr.base_color_factor(),
                    base_tex,
                    shade_color,
                    shade_tex,
                    shading_shift: mt
                        .get("shadingShiftFactor")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0) as f32,
                    shading_toony: mt
                        .get("shadingToonyFactor")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.9) as f32,
                    alpha: match m.alpha_mode() {
                        gltf::material::AlphaMode::Opaque => Alpha::Opaque,
                        gltf::material::AlphaMode::Mask => Alpha::Mask,
                        gltf::material::AlphaMode::Blend => Alpha::Blend,
                    },
                    // 網頁踩過的雷：three-vrm 把 MASK 的門檻弄丟，裙子蝴蝶結變黑。這裡照檔案讀，沒寫就 0.5（glTF 預設）
                    cutoff: m.alpha_cutoff().unwrap_or(0.5),
                    double_sided: m.double_sided(),
                    outline_width: if outline {
                        mt.get("outlineWidthFactor")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0) as f32
                    } else {
                        0.0
                    },
                    outline_color: f32s(mt.get("outlineColorFactor"), [0.0; 3]),
                    lift: 0.0,
                }
            })
            .collect();

        let skins = doc
            .skins()
            .map(|s| {
                let r = s.reader(|b| Some(&buffers[b.index()]));
                let joints: Vec<usize> = s.joints().map(|j| j.index()).collect();
                let inverse_bind = match r.read_inverse_bind_matrices() {
                    Some(m) => m.map(|m| glam::Mat4::from_cols_array_2d(&m)).collect(),
                    None => vec![glam::Mat4::IDENTITY; joints.len()],
                };
                Skin {
                    joints,
                    inverse_bind,
                }
            })
            .collect();

        let mut meshes = Vec::new();
        for n in doc.nodes() {
            let (Some(mesh), Some(skin)) = (n.mesh(), n.skin()) else {
                continue;
            };
            let mut prims = Vec::new();
            for p in mesh.primitives() {
                let r = p.reader(|b| Some(&buffers[b.index()]));
                let positions: Vec<[f32; 3]> = r
                    .read_positions()
                    .ok_or(LoadError::Missing("POSITION"))?
                    .collect();
                let count = positions.len();
                prims.push(Prim {
                    normals: r
                        .read_normals()
                        .map(|i| i.collect())
                        .unwrap_or_else(|| vec![[0.0, 0.0, 1.0]; count]),
                    uvs: r
                        .read_tex_coords(0)
                        .map(|i| i.into_f32().collect())
                        .unwrap_or_else(|| vec![[0.0; 2]; count]),
                    joints: r
                        .read_joints(0)
                        .ok_or(LoadError::Missing("JOINTS_0"))?
                        .into_u16()
                        .collect(),
                    weights: r
                        .read_weights(0)
                        .ok_or(LoadError::Missing("WEIGHTS_0"))?
                        .into_f32()
                        .collect(),
                    indices: r
                        .read_indices()
                        .map(|i| i.into_u32().collect())
                        .unwrap_or_else(|| (0..count as u32).collect()),
                    material: p.material().index().unwrap_or(0),
                    targets: r
                        .read_morph_targets()
                        .map(|(pos, nor, _)| {
                            (
                                pos.map(|i| i.collect())
                                    .unwrap_or_else(|| vec![[0.0; 3]; count]),
                                nor.map(|i| i.collect())
                                    .unwrap_or_else(|| vec![[0.0; 3]; count]),
                            )
                        })
                        .collect(),
                    positions,
                });
            }
            meshes.push(Mesh {
                node: n.index(),
                skin: skin.index(),
                prims,
            });
        }

        // 一張一張解、解完就縮，材質沒用到的（縮圖、法線圖）不解：全部一起解開要兩百多 MB
        let images = (doc.images().enumerate())
            .map(|(i, img)| {
                let used = |m: &Material| m.base_tex == Some(i) || m.shade_tex == Some(i);
                if !materials.iter().any(used) {
                    return Ok(Image {
                        width: 1,
                        height: 1,
                        rgba: vec![255; 4],
                    });
                }
                let d = gltf::image::Data::from_source(img.source(), None, &buffers)
                    .map_err(LoadError::Gltf)?;
                let mut img = Image {
                    width: d.width,
                    height: d.height,
                    rgba: to_rgba(d.format, d.pixels, d.width, d.height),
                };
                while img.width.max(img.height) > MAX_TEX {
                    img = img.half();
                }
                Ok(img)
            })
            .collect::<Result<_, LoadError>>()?;

        // shortcut: 只做骨頭型；表情型（lookLeft…）的模型眼睛不動，換成那種模型再補
        let eyes =
            (vrm.pointer("/lookAt/type").and_then(Value::as_str) == Some("bone")).then(|| {
                let range = |k: &str| {
                    let f = |n: &str| {
                        vrm.pointer(&format!("/lookAt/rangeMap{k}/{n}"))
                            .and_then(Value::as_f64)
                    };
                    // 上限 0 會除以零，當 90（VRM 1.0 的預設：90 度轉 10 度）
                    (
                        f("inputMaxValue").filter(|v| *v > 0.0).unwrap_or(90.0),
                        f("outputScale").unwrap_or(10.0),
                    )
                };
                super::motion::EyeRange {
                    inner: range("HorizontalInner"),
                    outer: range("HorizontalOuter"),
                    up: range("VerticalUp"),
                    down: range("VerticalDown"),
                }
            });
        let springs = super::spring::parse(&json, |i| nodes.get(i).map(|n| n.t));
        let m = Model {
            nodes,
            humanoid,
            meshes,
            skins,
            materials,
            images,
            expressions,
            eyes,
            springs,
        };
        m.check()?;
        Ok(m)
    }
}

impl Model {
    /// 檔案是外面來的：畫圖和擺姿勢會直接拿這些編號當索引，先驗過，不對就回錯、不讓 App 當掉
    pub fn check(&self) -> Result<(), LoadError> {
        let n = self.nodes.len();
        let ok = |i: usize| i < n;
        for start in 0..n {
            let (mut c, mut steps) = (self.nodes[start].parent, 0);
            while let Some(p) = c {
                steps += 1;
                if !ok(p) || steps > n {
                    return Err(LoadError::Bad("節點的父子關係成環或越界"));
                }
                c = self.nodes[p].parent;
            }
        }
        if !self.humanoid.values().all(|&i| ok(i)) {
            return Err(LoadError::Bad("骨頭對照的節點越界"));
        }
        for s in &self.skins {
            if !s.joints.iter().all(|&i| ok(i)) || s.inverse_bind.len() != s.joints.len() {
                return Err(LoadError::Bad("skin 的骨頭"));
            }
        }
        for i in &self.images {
            if i.width == 0
                || i.height == 0
                || i.rgba.len() != i.width as usize * i.height as usize * 4
            {
                return Err(LoadError::Bad("貼圖大小和資料對不上"));
            }
        }
        for me in &self.meshes {
            // 一個 mesh 的 morph 權重共用一串，每個 prim 的 target 數要一樣
            let targets = me.prims.first().map_or(0, |p| p.targets.len());
            if me.prims.iter().any(|p| p.targets.len() != targets) {
                return Err(LoadError::Bad("同一個 mesh 的 morph 數不一樣"));
            }
            let joints = self
                .skins
                .get(me.skin)
                .ok_or(LoadError::Bad("mesh 的 skin 越界"))?
                .joints
                .len();
            if !ok(me.node) {
                return Err(LoadError::Bad("mesh 的節點越界"));
            }
            for p in &me.prims {
                let c = p.positions.len();
                let same = [
                    p.normals.len(),
                    p.uvs.len(),
                    p.joints.len(),
                    p.weights.len(),
                ]
                .iter()
                .all(|&l| l == c)
                    && p.targets.iter().all(|(a, b)| a.len() == c && b.len() == c);
                if !same {
                    return Err(LoadError::Bad("頂點資料筆數對不上"));
                }
                if !p.indices.iter().all(|&i| (i as usize) < c) {
                    return Err(LoadError::Bad("頂點編號越界"));
                }
                if !p.joints.iter().flatten().all(|&j| (j as usize) < joints) {
                    return Err(LoadError::Bad("頂點的骨頭編號越界"));
                }
                if p.material >= self.materials.len() {
                    return Err(LoadError::Bad("材質編號越界"));
                }
            }
        }
        if !self.springs.joints.iter().all(|j| ok(j.node))
            || !self.springs.colliders.iter().all(|c| ok(c.node))
        {
            return Err(LoadError::Bad("彈簧骨的節點越界"));
        }
        Ok(())
    }
}

fn to_rgba(f: gltf::image::Format, px: Vec<u8>, w: u32, h: u32) -> Vec<u8> {
    use gltf::image::Format::*;
    match f {
        R8G8B8A8 => px,
        R8G8B8 => px
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        R8G8 => px
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[g, a]| [g, g, g, a])
            .collect(),
        R8 => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        // shortcut: 16 位元和浮點貼圖畫成白的（VRoid 匯出的都是 8 位元 PNG），遇到再轉
        _ => vec![255; w as usize * h as usize * 4],
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    // 1 個節點、1 個 skin、1 個三角形、1 個材質：合法的最小模型
    pub(crate) fn tiny() -> Model {
        let node = Node {
            parent: None,
            t: Vec3::ZERO,
            r: Quat::IDENTITY,
            s: Vec3::ONE,
        };
        Model {
            nodes: vec![node],
            humanoid: [("head".to_string(), 0)].into(),
            meshes: vec![Mesh {
                node: 0,
                skin: 0,
                prims: vec![Prim {
                    positions: vec![[0.0; 3]; 3],
                    normals: vec![[0.0; 3]; 3],
                    uvs: vec![[0.0; 2]; 3],
                    joints: vec![[0; 4]; 3],
                    weights: vec![[1.0, 0.0, 0.0, 0.0]; 3],
                    indices: vec![0, 1, 2],
                    material: 0,
                    targets: vec![(vec![[0.0; 3]; 3], vec![[0.0; 3]; 3])],
                }],
            }],
            skins: vec![Skin {
                joints: vec![0],
                inverse_bind: vec![glam::Mat4::IDENTITY],
            }],
            materials: vec![Material {
                base_color: [1.0; 4],
                base_tex: None,
                shade_color: [1.0; 3],
                shade_tex: None,
                shading_shift: 0.0,
                shading_toony: 0.9,
                alpha: Alpha::Opaque,
                cutoff: 0.5,
                double_sided: false,
                outline_width: 0.0,
                outline_color: [0.0; 3],
                lift: 0.0,
            }],
            images: vec![],
            expressions: Default::default(),
            eyes: None,
            springs: Default::default(),
        }
    }

    fn bad(f: impl FnOnce(&mut Model)) -> bool {
        let mut m = tiny();
        f(&mut m);
        matches!(m.check(), Err(LoadError::Bad(_)))
    }

    // mutation：讀錯欄位 / 編號對錯 / 蓋掉模型自己的表情 → 紅
    #[test]
    fn face_targets_are_callable_by_name() {
        let names = serde_json::json!(["Fcl_ALL_Joy", "other", "Fcl_MTH_Fun"]);
        for mesh in [
            serde_json::json!({"extras": {"targetNames": names}}),
            serde_json::json!({"primitives": [{"extras": {"targetNames": names}}]}),
        ] {
            let json = serde_json::json!({"meshes": [mesh]});
            let mut e = HashMap::from([("Fcl_ALL_Joy".to_string(), vec![(9, 9, 0.5)])]);
            name_targets(&json, 4, 0, &mut e);
            assert_eq!(e["Fcl_MTH_Fun"], vec![(4, 2, 1.0)]);
            assert_eq!(e["Fcl_ALL_Joy"], vec![(9, 9, 0.5)]);
            assert_eq!(e.len(), 2);
        }
    }

    // mutation：拿掉 check 裡任一項 → 對應那行紅
    #[test]
    fn rejects_broken_files() {
        assert!(tiny().check().is_ok());
        assert!(bad(|m| {
            // 0 → 1 → 0 成環
            m.nodes.push(m.nodes[0].clone());
            m.nodes[0].parent = Some(1);
            m.nodes[1].parent = Some(0);
        }));
        assert!(bad(|m| m.nodes[0].parent = Some(9)));
        assert!(bad(|m| {
            m.humanoid.insert("neck".into(), 5);
        }));
        assert!(bad(|m| m.skins[0].inverse_bind.clear()));
        assert!(bad(|m| m.meshes[0].skin = 3));
        assert!(bad(|m| {
            m.meshes[0].prims[0].uvs.pop();
        }));
        assert!(bad(|m| m.meshes[0].prims[0].targets[0].1.clear()));
        assert!(bad(|m| m.meshes[0].prims[0].indices[2] = 3));
        assert!(bad(|m| m.meshes[0].prims[0].joints[0][1] = 1));
        assert!(bad(|m| m.meshes[0].prims[0].material = 1));
        assert!(bad(|m| {
            let mut p = tiny().meshes.remove(0).prims.remove(0);
            p.targets.clear();
            m.meshes[0].prims.push(p);
        }));
        assert!(bad(|m| {
            m.images.push(Image {
                width: 2,
                height: 2,
                rgba: vec![0; 15],
            })
        }));
        assert!(bad(|m| {
            let sb = serde_json::json!({"extensions": {"VRMC_springBone": {"springs": [
                {"joints": [{"node": 99}, {"node": 0}]}
            ]}}});
            m.springs = super::super::spring::parse(&sb, |_| Some(Vec3::X));
        }));
    }

    #[test]
    fn half_averages_and_keeps_at_least_one_pixel() {
        let img = |width, height, v: &[u8]| Image {
            width,
            height,
            rgba: v.iter().flat_map(|&g| [g; 4]).collect(),
        };
        let h = img(2, 2, &[0, 10, 20, 30]).half();
        assert_eq!((h.width, h.height, h.rgba), (1, 1, vec![15; 4]));
        let h = img(4, 1, &[0, 10, 20, 40]).half();
        assert_eq!(
            (h.width, h.height, h.rgba),
            (2, 1, [[5u8; 4], [30; 4]].concat())
        );
    }

    #[test]
    fn only_unshaded_hair_gets_a_shade() {
        let hair = Some("N00_000_Hair_00_HAIR (Instance)");
        let white = [1.0; 3];
        assert_eq!(
            shade_color(hair, [1.0; 4], white, Some(3), Some(3)),
            HAIR_SHADE
        );
        assert_eq!(
            shade_color(hair, [1.0; 4], white, None, Some(3)),
            HAIR_SHADE
        );
        // 作者有做暗面（另一張貼圖或另一個顏色）照作者的
        assert_eq!(shade_color(hair, [1.0; 4], white, Some(4), Some(3)), white);
        assert_eq!(
            shade_color(hair, [1.0; 4], [0.5; 3], Some(3), Some(3)),
            [0.5; 3]
        );
        // 臉和衣服不動
        assert_eq!(
            shade_color(Some("Face_00_SKIN"), [1.0; 4], white, None, None),
            white
        );
        // 改色的外套：暗面沒跟著染就染上；作者自己染過的、接近灰的褲子、皮膚不動
        let (coat, blue) = (Some("Tops_01_CLOTH_01"), [0.2, 0.1, 1.0, 1.0]);
        let got = shade_color(coat, blue, [0.5, 0.4, 0.5], None, None);
        assert_eq!(got, [0.5 * 0.2, 0.4 * 0.1, 0.5]);
        let own = [0.1, 0.06, 0.6];
        assert_eq!(shade_color(coat, blue, own, None, None), own);
        let pants = [0.34, 0.34, 0.39, 1.0];
        assert_eq!(shade_color(coat, pants, [0.5; 3], None, None), [0.5; 3]);
        assert_eq!(
            shade_color(Some("Body_00_SKIN"), blue, [0.5; 3], None, None),
            [0.5; 3]
        );
    }
}
