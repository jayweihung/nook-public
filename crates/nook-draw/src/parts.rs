//! 電子零件的立體圖（#1452）：Blender 出的 GLB（`tools/parts/`），每個部位是一個同名的材質。
//! 讀檔和畫沿用立體道具那套（[`common_avatar::prop`]），這裡只加零件要的：照部位名字換色、發亮，和
//! 「點到哪個部位」。顏色、邊線、明暗讀 `tools/parts/style.json`，跟建模同一份。電腦版、手機同一份。

use common_avatar::model::{LoadError, Model};
use common_avatar::prop;
use glam::{Mat4, Vec3};
use serde_json::Value;

const STYLE: &str = include_str!("../../../tools/parts/style.json");
/// 下面三個照 common-avatar 的鏡頭和道具大小（`render.rs` 的 CAM_BACK、FOV_DEG，`prop.rs` 的 RADIUS）
const EYE: Vec3 = Vec3::new(0.0, 0.0, 2.0);
const FOV_DEG: f32 = 24.0;
const RADIUS: f32 = 0.4;

/// 做好的四個零件和它們的部位名字（`tools/parts/build.py` 出的；重建後蓋掉 `assets/parts/`）
pub const BUILTIN: [(&str, &[u8], &[&str]); 4] = [
    (
        "resistor",
        include_bytes!("../assets/parts/resistor.glb"),
        &["body", "band1", "band2", "band3", "band4", "lead1", "lead2"],
    ),
    (
        "led",
        include_bytes!("../assets/parts/led.glb"),
        &["lens", "flange", "anode", "cathode"],
    ),
    (
        "battery",
        include_bytes!("../assets/parts/battery.glb"),
        &["body", "label", "positive", "negative"],
    ),
    (
        "switch",
        include_bytes!("../assets/parts/switch.glb"),
        &["body", "actuator", "pin1", "common", "pin3"],
    ),
];

pub struct Part {
    /// 直接交給 [`common_avatar::render::Offscreen`] 畫；改過顏色要重開一個畫布
    pub model: Model,
    /// 材質編號 → 部位名字
    names: Vec<String>,
}

fn style() -> Value {
    serde_json::from_str(STYLE).unwrap_or_default()
}

/// `#rrggbb`（sRGB）→ 材質用的線性值
pub fn linear(hex: &str) -> Option<[f32; 3]> {
    let hex = hex.strip_prefix('#').filter(|h| h.len() == 6)?;
    let ch = |i: usize| {
        let c = f32::from(u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()?) / 255.0;
        Some(if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        })
    };
    Some([ch(0)?, ch(2)?, ch(4)?])
}

/// 色環、LED 的顏色名字（`brown`、`red`…）照共用設定
pub fn named(table: &str, name: &str) -> Option<String> {
    Some(style().get(table)?.get(name)?.as_str()?.to_owned())
}

impl Part {
    pub fn load(glb: &[u8]) -> Result<Self, LoadError> {
        let mut model = prop::load(glb)?;
        let doc = gltf::Gltf::from_slice(glb).map_err(LoadError::Gltf)?;
        let names = (doc.materials())
            .map(|m| m.name().unwrap_or_default().to_owned())
            .collect();
        let s = style();
        let num = |a: &str, b: &str| s[a][b].as_f64().map(|v| v as f32);
        let line = s["outline"]["color"].as_str().and_then(linear);
        let dark = num("shade", "dark").unwrap_or(0.55);
        for m in &mut model.materials {
            m.shade_color = [0, 1, 2].map(|i| m.base_color[i] * dark);
            m.shading_toony = num("shade", "toony").unwrap_or(0.2);
            m.outline_width = num("outline", "width_of_radius").unwrap_or(0.0) * RADIUS;
            m.outline_color = line.unwrap_or_default();
        }
        Ok(Self { model, names })
    }

    pub fn has(&self, part: &str) -> bool {
        self.names.iter().any(|n| n == part)
    }

    fn each(&mut self, part: &str, f: impl Fn(&mut common_avatar::model::Material)) -> bool {
        let mut hit = false;
        for (m, name) in self.model.materials.iter_mut().zip(&self.names) {
            if name == part {
                f(m);
                hit = true;
            }
        }
        hit
    }

    /// 換一個部位的顏色（色環）；沒有這個部位、顏色寫錯是 false
    pub fn paint(&mut self, part: &str, hex: &str) -> bool {
        let Some(c) = linear(hex) else { return false };
        let dark = style()["shade"]["dark"].as_f64().unwrap_or(0.55) as f32;
        self.each(part, |m| {
            m.base_color = [c[0], c[1], c[2], m.base_color[3]];
            m.shade_color = c.map(|v| v * dark);
        })
    }

    /// 發亮：沒有暗面、整塊提到接近白（LED 導通）
    pub fn glow(&mut self, part: &str) -> bool {
        self.each(part, |m| {
            let c = [0, 1, 2].map(|i| m.base_color[i] + (1.0 - m.base_color[i]) * 0.16);
            m.base_color = [c[0], c[1], c[2], m.base_color[3]];
            m.shade_color = c;
        })
    }

    /// 畫面上的 (x, y)（0–1，左上是 0）點到哪個部位；轉角跟畫的時候一樣
    pub fn pick(&self, x: f32, y: f32, yaw: f32, pitch: f32) -> Option<&str> {
        // 畫的時候轉模型；這裡反過來轉視線
        let back: Mat4 = prop::frame(yaw, pitch).joints.first()?.first()?.inverse();
        let half = (FOV_DEG.to_radians() / 2.0).tan();
        let ray = Vec3::new((x * 2.0 - 1.0) * half, (1.0 - y * 2.0) * half, -1.0);
        let (from, dir) = (
            back.transform_point3(EYE),
            back.transform_vector3(ray).normalize(),
        );
        let mut best: Option<(f32, usize)> = None;
        for p in self.model.meshes.iter().flat_map(|m| &m.prims) {
            for t in p.indices.as_chunks::<3>().0 {
                let v = |i: u32| Vec3::from(p.positions[i as usize]);
                let d = hit(from, dir, v(t[0]), v(t[1]), v(t[2]));
                if let Some(d) = d.filter(|d| best.is_none_or(|b| *d < b.0)) {
                    best = Some((d, p.material));
                }
            }
        }
        self.names.get(best?.1).map(String::as_str)
    }
}

/// 射線打到三角形的距離（Möller–Trumbore）
fn hit(from: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let s = from - a;
    let u = s.dot(p) / det;
    let q = s.cross(e1);
    let v = dir.dot(q) / det;
    let d = e2.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && d > 0.0).then_some(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 兩個正方形並排：左邊材質叫 left、右邊叫 right
    fn glb() -> Vec<u8> {
        let quad = |x: f32| {
            [
                [x, -0.5, 0.0],
                [x + 1.0, -0.5, 0.0],
                [x + 1.0, 0.5, 0.0],
                [x, 0.5, 0.0],
            ]
        };
        let mut bin: Vec<u8> = vec![];
        for x in [-1.0, 0.0] {
            bin.extend(quad(x).iter().flatten().flat_map(|v| f32::to_le_bytes(*v)));
        }
        bin.extend([0u16, 1, 2, 0, 2, 3].iter().flat_map(|i| i.to_le_bytes()));
        let pos = |view: u32, lo: f32| {
            serde_json::json!({"bufferView": view, "componentType": 5126, "count": 4, "type": "VEC3",
                               "min": [lo, -0.5, 0.0], "max": [lo + 1.0, 0.5, 0.0]})
        };
        let doc = serde_json::json!({
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [
                {"attributes": {"POSITION": 0}, "indices": 2, "material": 0},
                {"attributes": {"POSITION": 1}, "indices": 2, "material": 1}]}],
            "materials": [{"name": "left"}, {"name": "right"}],
            "accessors": [pos(0, -1.0), pos(1, 0.0),
                {"bufferView": 2, "componentType": 5123, "count": 6, "type": "SCALAR"}],
            "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 48},
                {"buffer": 0, "byteOffset": 48, "byteLength": 48},
                {"buffer": 0, "byteOffset": 96, "byteLength": 12}],
            "buffers": [{"byteLength": 108}]
        });
        let mut json = serde_json::to_vec(&doc).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut out = b"glTF".to_vec();
        for n in [
            2,
            (12 + 8 + json.len() + 8 + bin.len()) as u32,
            json.len() as u32,
        ] {
            out.extend(n.to_le_bytes());
        }
        out.extend(b"JSON");
        out.extend(json);
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(b"BIN\0");
        out.extend(bin);
        out
    }

    // mutation：assets 裡的檔少一個部位、改名、被擋在別的部位裡面 → 點不到
    #[test]
    fn 做好的零件每個部位都點得到() {
        for (name, glb, parts) in BUILTIN {
            let p = Part::load(glb).unwrap();
            let mut left: Vec<&str> = parts.to_vec();
            // 從幾個角度掃一遍（背面的色環、腳要轉過去才看得到）
            for k in 0..8 {
                let (yaw, pitch) = (k as f32 * 0.8, if k % 2 == 0 { 0.35 } else { -0.6 });
                if left.is_empty() {
                    break;
                }
                for i in 0..80 * 80 {
                    let at = |n: i32| (n as f32 + 0.5) / 80.0;
                    if let Some(hit) = p.pick(at(i % 80), at(i / 80), yaw, pitch) {
                        left.retain(|n| *n != hit);
                    }
                }
            }
            assert!(left.is_empty(), "{name} 點不到：{left:?}");
        }
    }

    // mutation：視線沒反著轉、y 沒顛倒、材質編號對錯名字 → 點到的部位不對
    #[test]
    fn 點部位和換色() {
        let mut p = Part::load(&glb()).unwrap();
        assert_eq!(p.pick(0.3, 0.5, 0.0, 0.0), Some("left"));
        assert_eq!(p.pick(0.7, 0.5, 0.0, 0.0), Some("right"));
        assert_eq!(p.pick(0.5, 0.02, 0.0, 0.0), None);
        // 轉半圈，左右對調
        assert_eq!(p.pick(0.3, 0.5, std::f32::consts::PI, 0.0), Some("right"));
        let red = named("bands", "red").unwrap();
        assert!(p.paint("left", &red) && !p.paint("nope", &red) && !p.paint("left", "red"));
        assert_eq!(p.model.materials[0].base_color[..3], linear(&red).unwrap());
        assert!(p.glow("right"));
        let m = &p.model.materials[1];
        assert_eq!(m.shade_color[..], m.base_color[..3]);
        assert!(m.outline_width > 0.0 && p.has("right") && !p.has("nope"));
    }
}
