//! 電子零件的立體圖（#1452）：Blender 出的 GLB（`tools/parts/`），每個部位是一個同名的材質。
//! 讀檔和畫沿用立體道具那套（[`common_avatar::prop`]），這裡只加零件要的：照部位名字換色、發亮，和
//! 「點到哪個部位」。顏色、邊線、明暗讀 `tools/parts/style.json`，跟建模同一份。電腦版、手機同一份。

use std::sync::LazyLock;

use common_avatar::model::{LoadError, Model};
use common_avatar::prop;
use glam::{Mat4, Vec3};
use nook_core::lab::{bands, bands_say, Lab};
use serde_json::Value;

const STYLE: &str = include_str!("../../../tools/parts/style.json");
/// 零件名單（中文名、電路符號、部位中文名，#1497）：後端的 `parts3d.json` 照這份
pub const LIST: &str = include_str!("../../../tools/parts/parts3d.json");
/// 下面三個照 common-avatar 的鏡頭和道具大小（`render.rs` 的 CAM_BACK、FOV_DEG，`prop.rs` 的 RADIUS）
const EYE: Vec3 = Vec3::new(0.0, 0.0, 2.0);
const FOV_DEG: f32 = 24.0;
const RADIUS: f32 = 0.4;

/// 做好的零件和它們的部位名字（`tools/parts/build.py` 出的；重建後蓋掉 `assets/parts/`）
pub const BUILTIN: [(&str, &[u8], &[&str]); 20] = [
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
    (
        "tapped_resistor",
        include_bytes!("../assets/parts/tapped_resistor.glb"),
        &["body", "winding", "end1", "tap", "end2"],
    ),
    (
        "rheostat_slide",
        include_bytes!("../assets/parts/rheostat_slide.glb"),
        &[
            "core",
            "winding",
            "frame",
            "rod",
            "slider",
            "knob",
            "terminal_a",
            "terminal_b",
        ],
    ),
    (
        "rheostat_rotary",
        include_bytes!("../assets/parts/rheostat_rotary.glb"),
        &[
            "base",
            "core",
            "winding",
            "wiper",
            "shaft",
            "knob",
            "end",
            "wiper_pin",
        ],
    ),
    (
        "potentiometer",
        include_bytes!("../assets/parts/potentiometer.glb"),
        &[
            "body", "bushing", "shaft", "slot", "board", "pin1", "wiper", "pin3",
        ],
    ),
    (
        "trimmer",
        include_bytes!("../assets/parts/trimmer.glb"),
        &["body", "screw", "slot", "pin1", "wiper", "pin3"],
    ),
    (
        "thermistor",
        include_bytes!("../assets/parts/thermistor.glb"),
        &["body", "lead1", "lead2"],
    ),
    (
        "photoresistor",
        include_bytes!("../assets/parts/photoresistor.glb"),
        &["body", "track", "lead1", "lead2"],
    ),
    (
        "varistor",
        include_bytes!("../assets/parts/varistor.glb"),
        &["body", "lead1", "lead2"],
    ),
    (
        "diode",
        include_bytes!("../assets/parts/diode.glb"),
        &["body", "band", "anode", "cathode"],
    ),
    (
        "zener",
        include_bytes!("../assets/parts/zener.glb"),
        &["glass", "band", "anode", "cathode"],
    ),
    (
        "capacitor_electrolytic",
        include_bytes!("../assets/parts/capacitor_electrolytic.glb"),
        &[
            "body",
            "top",
            "stripe",
            "stripe_mark",
            "positive",
            "negative",
        ],
    ),
    (
        "capacitor_ceramic",
        include_bytes!("../assets/parts/capacitor_ceramic.glb"),
        &["body", "lead1", "lead2"],
    ),
    (
        "inductor",
        include_bytes!("../assets/parts/inductor.glb"),
        &["core", "winding", "lead1", "lead2"],
    ),
    (
        "to92",
        include_bytes!("../assets/parts/to92.glb"),
        &["body", "pin1", "pin2", "pin3"],
    ),
    (
        "to220",
        include_bytes!("../assets/parts/to220.glb"),
        &["body", "tab", "pin1", "pin2", "pin3"],
    ),
    (
        "dip8",
        include_bytes!("../assets/parts/dip8.glb"),
        &[
            "body", "notch", "dot", "pin1", "pin2", "pin3", "pin4", "pin5", "pin6", "pin7", "pin8",
        ],
    ),
];

/// 實驗桌上一個零件現在長什麼樣：阻值換了色環跟著換、開關撥過去、LED 亮起來。一樣就不用重畫
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    file: &'static str,
    /// 不含誤差環
    bands: Vec<&'static str>,
    on: bool,
    say: String,
}

impl Look {
    /// 還沒有立體圖的零件是 None
    pub fn of(lab: &Lab, p: &nook_core::lab::Part) -> Option<Self> {
        let set = |key: &str| {
            let init = || Some(lab.kind(&p.kind)?.set.iter().find(|k| k.key == key)?.init);
            p.set.get(key).copied().or_else(init)
        };
        let none = Vec::new;
        let (file, bands, on, say) = match p.kind.as_str() {
            "battery" => ("battery", none(), false, cells(set("v")?)),
            "resistor" => {
                let b = Some(bands(set("ohm")?)).filter(|b| b.len() == 3)?;
                let say = format!("色環：{} 金（±5%）", bands_say(&b));
                ("resistor", b, false, say)
            }
            "switch" => {
                let say = "中間那支腳共用，撥到哪邊就跟哪邊接通；這裡只用到一邊";
                ("switch", none(), set("on")? > 0.5, say.into())
            }
            // 跟桌上的圖同一條線：再暗就當沒亮
            "led_red" => {
                let on = lab.glow(&p.id) > 0.02;
                ("led", none(), on, "長腳是＋，平的那邊是−".into())
            }
            _ => return None,
        };
        Some(Self {
            file,
            bands,
            on,
            say,
        })
    }

    /// 樣子一樣就一樣：不用重開模型（電池撥電壓，圖不變）
    pub fn key(&self) -> String {
        format!("{} {:?} {}", self.file, self.bands, self.on)
    }

    /// 圖底下那句
    pub fn say(&self) -> &str {
        &self.say
    }

    /// 開檔、上色；要一點時間，不要在畫面那條執行緒叫
    pub fn part(&self) -> Option<Part> {
        let mut p = Part::load(BUILTIN.iter().find(|b| b.0 == self.file)?.1).ok()?;
        let gold = (!self.bands.is_empty()).then_some("gold");
        for (i, c) in self.bands.iter().copied().chain(gold).enumerate() {
            p.paint(&format!("band{}", i + 1), &named("bands", c)?);
        }
        if self.file == "led" {
            p.paint("lens", &named("led", "red")?);
            p.paint("flange", &named("led", "red")?);
            if self.on {
                p.glow("lens");
                p.glow("flange");
            }
        }
        if self.file == "switch" && self.on {
            p.flip("actuator", "body");
        }
        Some(p)
    }
}

/// 回答裡的一個零件（#1497）：打開時的樣子，標出來的部位換一個顏色
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Shape {
    id: &'static str,
    marks: Vec<&'static str>,
}

impl Shape {
    /// 有一個 App 沒有的就全部不畫：少畫一個，跟下面的符號對不起來。不認得的部位不標
    pub fn all(pieces: &[nook_core::lesson::Piece]) -> Vec<Self> {
        let one = |p: &nook_core::lesson::Piece| {
            let (id, _, parts) = BUILTIN.iter().find(|b| b.0 == p.id)?;
            let marks = parts.iter().copied();
            let marks = marks.filter(|m| p.mark.iter().any(|x| x == m)).collect();
            Some(Self { id, marks })
        };
        pieces
            .iter()
            .map(one)
            .collect::<Option<_>>()
            .unwrap_or_default()
    }

    fn entry(&self) -> Option<&'static Value> {
        static ALL: LazyLock<Value> =
            LazyLock::new(|| serde_json::from_str(LIST).unwrap_or_default());
        ALL.as_array()?.iter().find(|e| e["id"] == self.id)
    }

    /// 照這個再拿得回同一個（手機把它繞過畫面傳回來）
    pub fn piece(&self) -> Value {
        serde_json::json!({ "id": self.id, "mark": self.marks })
    }

    pub fn name(&self) -> &'static str {
        self.entry()
            .and_then(|e| e["name"].as_str())
            .unwrap_or(self.id)
    }

    /// 開檔、上色；要一點時間，不要在畫面那條執行緒叫
    pub fn part(&self) -> Option<Part> {
        // 電阻畫成 1 kΩ 的色環
        let bands = if self.id == "resistor" {
            vec!["brown", "black", "red"]
        } else {
            Vec::new()
        };
        let look = Look {
            file: self.id,
            bands,
            on: false,
            say: String::new(),
        };
        let mut p = look.part()?;
        let hex = style()["mark"].as_str().unwrap_or("#19b866").to_owned();
        for m in &self.marks {
            p.paint(m, &hex);
        }
        Some(p)
    }
}

/// 圖上是一顆 3 號電池，桌上的電壓可以撥：說清楚差在哪
fn cells(v: f64) -> String {
    let n = v / 1.5;
    if (n - 1.0).abs() < 1e-6 {
        "3 號電池，一顆 1.5 V".into()
    } else if n > 1.0 && (n - n.round()).abs() < 1e-6 {
        format!("圖是一顆 1.5 V 的 3 號電池，{v} V 要 {n:.0} 顆串起來")
    } else {
        format!("圖是一顆 1.5 V 的 3 號電池，{v} V 要用可調電源")
    }
}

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

    /// 一個部位平移到另一個部位中心線的對面（撥桿撥過去）
    fn flip(&mut self, part: &str, about: &str) {
        let names = &self.names;
        let is = |m: usize, want: &str| names.get(m).is_some_and(|n| n == want);
        let mid = |model: &Model, want: &str| {
            let xs = (model.meshes.iter().flat_map(|m| &m.prims))
                .filter(|p| is(p.material, want))
                .flat_map(|p| p.positions.iter().map(|v| v[0]));
            let (lo, hi) = xs.fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x), b.max(x)));
            (lo + hi) / 2.0
        };
        let by = 2.0 * (mid(&self.model, about) - mid(&self.model, part));
        for p in self.model.meshes.iter_mut().flat_map(|m| &mut m.prims) {
            if is(p.material, part) {
                p.positions.iter_mut().for_each(|v| v[0] += by);
            }
        }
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

    // mutation：名單和模型對不上、代號打錯、GLB 連到檔外 → 紅（後面兩條是資安條件）
    #[test]
    fn 名單跟模型一致() {
        let list: Value = serde_json::from_str(LIST).unwrap();
        let list = list.as_array().unwrap();
        assert_eq!(list.len(), BUILTIN.len());
        let key = |k: &str| {
            k.len() <= 24
                && k.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        const SYMBOLS: &str =
            "r r_var pot r_tap thermistor ldr varistor c c_pol l d zener led npn nmos battery switch ic";
        for (name, glb, parts) in BUILTIN {
            let e = list.iter().find(|e| e["id"] == name).expect(name);
            assert!(key(name) && e["name"].as_str().is_some_and(|n| !n.is_empty()));
            let symbol = e["symbol"].as_str().unwrap();
            assert!(SYMBOLS.split(' ').any(|s| s == symbol), "{name} {symbol}");
            let have = e["parts"].as_object().unwrap();
            assert_eq!(have.len(), parts.len(), "{name}");
            for p in parts {
                assert!(
                    key(p) && have.get(*p).is_some_and(Value::is_string),
                    "{name} {p}"
                );
            }
            let doc = gltf::Gltf::from_slice(glb).unwrap();
            assert!(doc
                .buffers()
                .all(|b| matches!(b.source(), gltf::buffer::Source::Bin)));
            assert!(doc
                .images()
                .all(|i| matches!(i.source(), gltf::image::Source::View { .. })));
        }
    }

    // mutation：不認得的零件跳過不管、標的部位沒換色 → 紅
    #[test]
    fn 回答裡的零件只查自己的表() {
        let p = |id: &str, mark: &[&str]| nook_core::lesson::Piece {
            id: id.into(),
            mark: mark.iter().map(|m| (*m).to_owned()).collect(),
        };
        let v = Shape::all(&[p("rheostat_rotary", &["wiper", "nope"]), p("led", &[])]);
        assert_eq!((v.len(), v[0].name()), (2, "環形可變電阻"));
        assert_eq!((v[0].marks.len(), v[1].marks.len()), (1, 0));
        let back = serde_json::from_value(v[0].piece()).unwrap();
        assert_eq!(Shape::all(&[back])[0], v[0]);
        assert!(Shape::all(&[p("led", &[]), p("flux_capacitor", &[])]).is_empty());
        let color = |s: &Shape, name: &str| {
            let p = s.part().unwrap();
            let at = p.names.iter().position(|n| n == name).unwrap();
            p.model.materials[at].base_color
        };
        let plain = &Shape::all(&[p("rheostat_rotary", &[])])[0];
        assert_ne!(color(&v[0], "wiper"), color(plain, "wiper"));
        assert_eq!(color(&v[0], "base"), color(plain, "base"));
        // 每一個都開得了
        for (id, _, parts) in BUILTIN {
            assert!(Shape::all(&[p(id, parts)])[0].part().is_some(), "{id}");
        }
    }

    // mutation：色環沒跟阻值、亮不亮沒算進去、撥桿沒動、沒有圖的零件硬給一張 → 不一樣
    #[test]
    fn 實驗桌上的零件長什麼樣() {
        use nook_core::lab::{sample_table, Lab, Pick};
        let mut l = Lab::first(sample_table());
        let look = |l: &Lab, id: &str| Look::of(l, l.part(id).unwrap());
        let r = look(&l, "R1").unwrap();
        assert_eq!(r.say(), "色環：橙 橙 棕 金（±5%）");
        l.pick = Some(Pick::Part("R1".into()));
        l.turn("ohm", 1000.0);
        let r2 = look(&l, "R1").unwrap();
        assert!(r != r2 && r2.say().contains("棕 黑 紅"));
        let color = |p: &Part, name: &str| {
            let i = p.names.iter().position(|n| n == name).unwrap();
            p.model.materials[i].base_color
        };
        let (a, b) = (r.part().unwrap(), r2.part().unwrap());
        assert_eq!(
            color(&b, "band1")[..3],
            linear(&named("bands", "brown").unwrap()).unwrap()
        );
        assert_ne!(color(&a, "band1"), color(&b, "band1"));
        // 開關撥過去：撥桿換邊、本體不動
        let mid = |p: &Part, name: &str| {
            let i = p.names.iter().position(|n| n == name).unwrap();
            let xs = (p.model.meshes.iter().flat_map(|m| &m.prims))
                .filter(|q| q.material == i)
                .flat_map(|q| q.positions.iter().map(|v| v[0]));
            let (lo, hi) = xs.fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x), b.max(x)));
            (lo + hi) / 2.0
        };
        let off = look(&l, "S1").unwrap();
        l.pick = Some(Pick::Part("S1".into()));
        l.turn("on", 1.0);
        let on = look(&l, "S1").unwrap();
        assert_ne!(off, on);
        let (off, on) = (off.part().unwrap(), on.part().unwrap());
        let c = mid(&off, "body");
        assert_eq!(c, mid(&on, "body"));
        let (x, y) = (mid(&off, "actuator") - c, mid(&on, "actuator") - c);
        assert!(x < -0.01 && (x + y).abs() < 1e-4, "{x} {y}");
        for (v, want) in [(1.5, "一顆 1.5 V"), (9.0, "6 顆"), (5.0, "可調電源")] {
            assert!(cells(v).contains(want), "{v}");
        }
        assert!(look(&l, "D1").unwrap().part().is_some() && look(&l, "B1").is_some());
        for k in sample_table().parts {
            let have = ["battery", "resistor", "switch", "led_red"].contains(&k.kind.as_str());
            let p = nook_core::lab::Part {
                kind: k.kind.clone(),
                ..l.part("R1").unwrap().clone()
            };
            assert_eq!(Look::of(&l, &p).is_some(), have, "{}", k.kind);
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
