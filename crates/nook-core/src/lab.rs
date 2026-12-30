//! 虛擬實驗桌（#1452）：麵包板上放零件、接線、撥開關，送後端當場算，電表讀數和警告都是算出來的。
//! 放哪個孔、點到什麼、怎麼變成接線、讀數怎麼寫都在這裡，電腦、手機同一份；畫在 `nook_draw::lab`。
//! 零件表（腳名、範圍、上限）從後端拿，這裡不另抄一份；只有「長什麼樣子、放板上還是桌上」是這裡的。
//! 座標一格是 2.54 mm（麵包板的孔距），x 往右、y 往下。

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::{check, lenient, ApiError, Client, Result};
use crate::journey::or_default;

/// 麵包板：30 欄；上下各兩條長排（＋、−），中間 a–e、f–j 兩半
pub const COLS: u8 = 30;
/// 每一列在哪個高度：長排、a–e、中間的溝、f–j、長排
const ROW_Y: [f64; 14] = [
    0., 1., 3., 4., 5., 6., 7., 10., 11., 12., 13., 14., 16., 17.,
];
/// 桌上的東西（電池、電表）從這個高度開始排，一格多寬多高、一排幾個
const DESK_Y: f64 = 20.;
pub const DESK_W: f64 = 9.;
pub const DESK_H: f64 = 7.;
const DESK_ROW: usize = 3;
/// 零件兩支腳最近、最遠幾格
const NEAR: f64 = 2.;
const FAR: f64 = 10.;
const UNDO: usize = 50;

/// 後端的零件表
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Table {
    #[serde(deserialize_with = "lenient")]
    pub parts: Vec<Kind>,
    #[serde(deserialize_with = "or_default")]
    pub max: Max,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Max {
    pub parts: usize,
    pub wires: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Kind {
    pub kind: String,
    pub title: String,
    pub pins: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    pub set: Vec<Knob>,
    pub about: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Knob {
    pub key: String,
    pub title: String,
    pub unit: String,
    pub min: f64,
    pub max: f64,
    pub init: f64,
}

impl Knob {
    /// 撥得到的值，小到大：範圍大的照市售的 E12 跳，額定功率是買得到的那幾種，其他每 0.5 一格
    pub fn stops(&self) -> Vec<f64> {
        const E12: [f64; 12] = [1., 1.2, 1.5, 1.8, 2.2, 2.7, 3.3, 3.9, 4.7, 5.6, 6.8, 8.2];
        const WATT: [f64; 8] = [0.125, 0.25, 0.5, 1., 2., 3., 5., 10.];
        let all: Vec<f64> = match self.key.as_str() {
            "on" => vec![0., 1.],
            "watt" => WATT.to_vec(),
            _ if self.min > 0. && self.max / self.min >= 1000. => {
                let (a, b) = (self.min.log10().floor(), self.max.log10().ceil());
                (a as i32..=b as i32)
                    .flat_map(|e| E12.iter().map(move |m| m * 10f64.powi(e)))
                    .collect()
            }
            _ => ((self.min * 2.).ceil() as i64..=(self.max * 2.).floor() as i64)
                .take(1000)
                .map(|n| n as f64 / 2.)
                .collect(),
        };
        // 10 的次方乘出來會差一點點，邊上的不要因此掉了
        let (lo, hi) = (self.min * (1. - 1e-9), self.max * (1. + 1e-9));
        all.into_iter().filter(|v| (lo..=hi).contains(v)).collect()
    }

    /// 離這個值最近的那一格
    pub fn stop(&self, v: f64) -> usize {
        let off = |x: &f64| (x - v).abs();
        (self.stops().iter().enumerate())
            .min_by(|a, b| off(a.1).total_cmp(&off(b.1)))
            .map_or(0, |(i, _)| i)
    }

    /// 寫給人看的值：`4.7 kΩ`、`100 µF`
    pub fn say(&self, v: f64) -> String {
        match self.unit.as_str() {
            // si 把 1 奈以下當雜訊寫成 0，電容要寫得出皮法拉
            "µF" if v < 1e-3 => si(v * 1e6, "pF"),
            "µF" => si(v * 1e-6, "F"),
            u => si(v, u),
        }
    }
}

/// 電阻的色環（不含誤差環）：兩位有效就兩個數字加倍率，三位的三個加倍率；寫不出來的是空的。
/// 名字跟 `tools/parts/style.json` 的 `bands` 一樣，平面圖、立體圖同一份
pub fn bands(ohm: f64) -> Vec<&'static str> {
    if !(ohm.is_finite() && ohm >= 0.1) {
        return vec![];
    }
    // 三位有效
    let mut exp = ohm.log10().floor() as i32 - 2;
    let mut n = (ohm / 10f64.powi(exp)).round() as usize;
    if n >= 1000 {
        n /= 10;
        exp += 1;
    }
    let mut digits = vec![n / 100, n / 10 % 10, n % 10];
    if digits[2] == 0 {
        digits.pop();
        exp += 1;
    }
    let mult = match exp {
        -1 => "gold",
        -2 => "silver",
        e @ 0..=9 => BAND[e as usize].0,
        _ => return vec![],
    };
    let mut out: Vec<_> = digits.iter().map(|d| BAND[*d].0).collect();
    out.push(mult);
    out
}

/// 色環 0–9 和中文
pub const BAND: [(&str, &str); 10] = [
    ("black", "黑"),
    ("brown", "棕"),
    ("red", "紅"),
    ("orange", "橙"),
    ("yellow", "黃"),
    ("green", "綠"),
    ("blue", "藍"),
    ("violet", "紫"),
    ("grey", "灰"),
    ("white", "白"),
];

/// 色環寫給人看：`橙 橙 棕`
pub fn bands_say(b: &[&str]) -> String {
    let zh = |c: &&str| match BAND.iter().find(|x| x.0 == *c) {
        Some(x) => x.1,
        None if *c == "gold" => "金",
        None => "銀",
    };
    b.iter().map(zh).collect::<Vec<_>>().join(" ")
}

/// 這版會畫的零件：代號、編號的字母、放桌上（不插麵包板）、加的時候怎麼說第一支腳
const KNOWN: [(&str, &str, bool, &str); 7] = [
    ("battery", "B", true, ""),
    ("voltmeter", "V", true, ""),
    ("ammeter", "A", true, ""),
    ("switch", "S", false, "一支腳"),
    ("resistor", "R", false, "一支腳"),
    ("capacitor", "C", false, "＋（長腳）"),
    ("led_red", "D", false, "＋（長腳）"),
];

fn known(kind: &str) -> Option<&'static (&'static str, &'static str, bool, &'static str)> {
    KNOWN.iter().find(|k| k.0 == kind)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Hole {
    pub row: u8,
    /// 1 到 [`COLS`]
    pub col: u8,
}

impl Hole {
    pub fn at(self) -> (f64, f64) {
        (f64::from(self.col), ROW_Y[usize::from(self.row)])
    }

    /// 通在一起的那一排；送後端用的名字（英文字母或數字）
    fn strip(self) -> String {
        match self.row {
            0 => "TP".into(),
            1 => "TN".into(),
            2..=6 => format!("{}T", self.col),
            7..=11 => format!("{}B", self.col),
            12 => "BP".into(),
            _ => "BN".into(),
        }
    }

    /// `5c`、`上面的＋排`
    pub fn name(self) -> String {
        match self.row {
            0 => "上面的＋排".into(),
            1 => "上面的−排".into(),
            r @ 2..=11 => format!("{}{}", self.col, char::from(b'a' + r - 2)),
            12 => "下面的＋排".into(),
            _ => "下面的−排".into(),
        }
    }

    pub fn all() -> impl Iterator<Item = Hole> {
        (0..ROW_Y.len() as u8).flat_map(|row| (1..=COLS).map(move |col| Hole { row, col }))
    }
}

/// 線的一頭：麵包板的一個孔，或桌上東西的一個接頭
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Spot {
    Hole(Hole),
    Pin(String, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// 兩支腳插在哪兩個孔（照零件表的腳序）
    Board([Hole; 2]),
    /// 桌上第幾格
    Desk(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub id: String,
    pub kind: String,
    pub set: BTreeMap<String, f64>,
    pub place: Place,
}

impl Part {
    /// 腳在哪裡
    pub fn pin_at(&self, pin: usize) -> (f64, f64) {
        match &self.place {
            Place::Board(h) => h[pin.min(1)].at(),
            Place::Desk(n) => {
                let (x, y) = desk_at(*n);
                (x + if pin == 0 { 2.5 } else { 6.5 }, y + 1.)
            }
        }
    }

    pub fn on(&self) -> bool {
        self.set.get("on").is_some_and(|v| *v > 0.5)
    }
}

/// 桌上第幾格的左上角
pub fn desk_at(n: usize) -> (f64, f64) {
    (
        1. + (n % DESK_ROW) as f64 * (DESK_W + 1.),
        DESK_Y + (n / DESK_ROW) as f64 * (DESK_H + 2.),
    )
}

/// 線的顏色只是好認：接＋的紅、接−的黑，其他照順序換
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Tint {
    Plus,
    Minus,
    Other(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wire {
    pub a: Spot,
    pub b: Spot,
    pub tint: Tint,
}

/// 手上拿著什麼
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Tool {
    #[default]
    Idle,
    /// 要放的零件、第一支腳插在哪
    Place(String, Option<Hole>),
    /// 拉線：從哪裡開始
    Wire(Spot),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    Part(String),
    Wire(usize),
}

/// 後端算出來的
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Reply {
    pub pins: HashMap<String, String>,
    pub nets: HashMap<String, f64>,
    pub now: HashMap<String, Now>,
    pub reads: HashMap<String, Read>,
    #[serde(deserialize_with = "lenient")]
    pub warnings: Vec<Warn>,
}

/// 跨在兩支腳的電壓、從第一支腳流進去的電流
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Now {
    pub v: f64,
    pub i: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Read {
    pub value: f64,
    pub unit: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Warn {
    pub part: String,
    pub code: String,
    pub value: f64,
    pub limit: f64,
    pub unit: String,
}

impl Warn {
    pub fn say(&self) -> String {
        let (v, l) = (si(self.value, &self.unit), si(self.limit, &self.unit));
        match self.code.as_str() {
            "too_much_current" => {
                format!("電流 {v}，超過上限 {l}：真的會燒掉。串一顆電阻，或把阻值調大")
            }
            "reverse_voltage" => format!("接反了：逆向 {v}，超過上限 {l}。兩支腳對調"),
            "too_hot" => {
                format!("發熱 {v}，這顆只撐得住 {l}：會燙到燒掉。阻值調大，或換瓦數大的")
            }
            "fuse_blown" => {
                format!("電流 {v}，保險絲 {l} 會斷：電流檔要串在路上，不能直接跨在電池兩端")
            }
            "short_circuit" => {
                format!("電池短路，流出 {v}：＋和−之間沒有東西擋著電流，先拔掉一條線")
            }
            _ => format!("{v} 超過上限 {l}"),
        }
    }
}

/// 沒算成的原因；`part` 是哪個零件的問題
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Fault {
    pub code: String,
    pub message: String,
    #[serde(deserialize_with = "or_default")]
    pub part: String,
}

/// 帶單位的數字，三位有效：`20.9 mA`、`1.5 kΩ`
pub fn si(x: f64, unit: &str) -> String {
    let a = x.abs();
    let (k, p) = match a {
        _ if a < 1e-9 => return format!("0 {unit}").trim_end().to_owned(),
        _ if a < 0.9995e-6 => (1e9, "n"),
        _ if a < 0.9995e-3 => (1e6, "µ"),
        _ if a < 0.9995 => (1e3, "m"),
        _ if a < 999.5 => (1., ""),
        _ if a < 999.5e3 => (1e-3, "k"),
        _ => (1e-6, "M"),
    };
    let n = x * k;
    let digits = (2 - n.abs().log10().floor() as i32).clamp(0, 2) as usize;
    let s = format!("{n:.digits$}");
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        &s
    };
    format!("{s} {p}{unit}").trim_end().to_owned()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lab {
    pub table: Table,
    pub parts: Vec<Part>,
    pub wires: Vec<Wire>,
    pub tool: Tool,
    pub pick: Option<Pick>,
    /// 剛才那一下做不到的原因；沒有就照手上拿的東西提示（[`Lab::hint`]）
    pub oops: Option<String>,
    pub reply: Option<Reply>,
    pub fault: Option<Fault>,
    undo: Vec<(Vec<Part>, Vec<Wire>)>,
    /// 接法改一次加一：晚回來的那次不蓋掉
    rev: u64,
    /// 上一次轉的是哪個零件的哪個旋鈕、那時的 rev
    turned: (String, String, u64),
}

fn near(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// 點到線段多遠
fn off(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = dx * dx + dy * dy;
    let t = if l == 0. {
        0.
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l).clamp(0., 1.)
    };
    near(p, (a.0 + t * dx, a.1 + t * dy))
}

impl Lab {
    pub fn new(table: Table) -> Lab {
        Lab {
            table,
            ..Lab::default()
        }
    }

    /// 接好的第一個電路：電池、開關、330 Ω、LED，開關還沒接通
    pub fn first(table: Table) -> Lab {
        let mut l = Lab::new(table);
        let h = |row, col| Hole { row, col };
        for (kind, legs) in [
            ("battery", None),
            ("switch", Some([h(4, 5), h(4, 8)])),
            ("resistor", Some([h(3, 8), h(3, 13)])),
            ("led_red", Some([h(4, 13), h(4, 15)])),
        ] {
            let Some(k) = l.kind(kind).cloned() else {
                return Lab::new(l.table);
            };
            l.put(&k, legs);
        }
        for (a, b) in [
            (Spot::Pin("B1".into(), 0), Spot::Hole(h(0, 2))),
            (Spot::Pin("B1".into(), 1), Spot::Hole(h(1, 6))),
            (Spot::Hole(h(0, 5)), Spot::Hole(h(2, 5))),
            (Spot::Hole(h(2, 15)), Spot::Hole(h(1, 15))),
        ] {
            l.join(a, b);
        }
        (l.undo, l.pick) = (vec![], None);
        l
    }

    pub fn kind(&self, kind: &str) -> Option<&Kind> {
        self.table.parts.iter().find(|k| k.kind == kind)
    }

    /// 零件盒：後端有、這版也會畫的
    pub fn tray(&self) -> impl Iterator<Item = &Kind> {
        (self.table.parts.iter()).filter(|k| known(&k.kind).is_some() && k.pins.len() == 2)
    }

    pub fn part(&self, id: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.id == id)
    }

    pub fn picked(&self) -> Option<&Part> {
        match &self.pick {
            Some(Pick::Part(id)) => self.part(id),
            _ => None,
        }
    }

    /// 整張桌子多大：左、上、右、下
    pub fn bounds(&self) -> [f64; 4] {
        let desk = (self.parts.iter()).filter_map(|p| match p.place {
            Place::Desk(n) => Some(desk_at(n).1 + DESK_H + 1.),
            Place::Board(_) => None,
        });
        [-0.5, -1.5, 31.5, desk.fold(19., f64::max)]
    }

    pub fn spot_at(&self, s: &Spot) -> Option<(f64, f64)> {
        match s {
            Spot::Hole(h) => Some(h.at()),
            Spot::Pin(id, n) => self.part(id).map(|p| p.pin_at(*n)),
        }
    }

    fn save(&mut self) {
        if self.undo.len() == UNDO {
            self.undo.remove(0);
        }
        self.undo.push((self.parts.clone(), self.wires.clone()));
        self.touch();
    }

    fn touch(&mut self) {
        self.rev += 1;
        self.fault = None;
    }

    /// 接法、旋鈕動一次加一：變了才要重算
    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some((p, w)) = self.undo.pop() {
            (self.parts, self.wires) = (p, w);
            (self.tool, self.pick, self.oops) = (Tool::Idle, None, None);
            self.touch();
        }
    }

    fn put(&mut self, k: &Kind, legs: Option<[Hole; 2]>) {
        let Some((_, letter, ..)) = known(&k.kind) else {
            return;
        };
        let id = (1..)
            .map(|n| format!("{letter}{n}"))
            .find(|id| self.part(id).is_none())
            .unwrap_or_default();
        let place = legs.map_or_else(
            || {
                let used = |n: &usize| self.parts.iter().all(|p| p.place != Place::Desk(*n));
                Place::Desk((0..).find(used).unwrap_or(0))
            },
            Place::Board,
        );
        self.save();
        self.parts.push(Part {
            id: id.clone(),
            kind: k.kind.clone(),
            set: k.set.iter().map(|s| (s.key.clone(), s.init)).collect(),
            place,
        });
        self.pick = Some(Pick::Part(id));
    }

    /// 從零件盒拿一個：桌上的直接放好，插板子的等他點兩個孔。再點一次同一種是放回去
    pub fn take(&mut self, kind: &str) {
        self.oops = None;
        if matches!(&self.tool, Tool::Place(k, _) if k == kind) {
            self.tool = Tool::Idle;
            return;
        }
        self.tool = Tool::Idle;
        let Some(k) = self.kind(kind).cloned() else {
            return;
        };
        if self.table.max.parts > 0 && self.parts.len() >= self.table.max.parts {
            self.oops = Some(format!("桌上最多放 {} 個零件", self.table.max.parts));
        } else if known(kind).is_some_and(|k| k.2) {
            self.put(&k, None);
        } else {
            (self.tool, self.pick) = (Tool::Place(kind.into(), None), None);
        }
    }

    /// 不做了：放回零件、收線、取消選取
    pub fn cancel(&mut self) {
        (self.tool, self.pick, self.oops) = (Tool::Idle, None, None);
    }

    /// 這個孔插了誰（零件的腳或線）
    fn taken(&self, h: Hole) -> bool {
        self.parts
            .iter()
            .any(|p| matches!(&p.place, Place::Board(l) if l.contains(&h)))
            || (self.wires.iter()).any(|w| w.a == Spot::Hole(h) || w.b == Spot::Hole(h))
    }

    fn hole_near(&self, p: (f64, f64), tol: f64) -> Option<Hole> {
        (Hole::all().map(|h| (near(h.at(), p), h)))
            .filter(|(d, _)| *d <= tol)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, h)| h)
    }

    fn spot_near(&self, p: (f64, f64), tol: f64) -> Option<Spot> {
        // 桌上的接頭比孔大，也比孔好按
        let pin = (self.parts.iter())
            .filter(|x| matches!(x.place, Place::Desk(_)))
            .flat_map(|x| [0, 1].map(|n| (near(x.pin_at(n), p), Spot::Pin(x.id.clone(), n))))
            .filter(|(d, _)| *d <= tol.max(1.2))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        pin.map(|(_, s)| s)
            .or_else(|| self.hole_near(p, tol).map(Spot::Hole))
    }

    fn body_at(&self, p: (f64, f64)) -> Option<&Part> {
        (self.parts.iter().rev()).find(|x| match &x.place {
            Place::Board([a, b]) => {
                let (a, b) = (a.at(), b.at());
                off(p, a, b) < 0.9 && near(p, a) > 0.6 && near(p, b) > 0.6
            }
            Place::Desk(n) => {
                let (l, t) = desk_at(*n);
                (l..=l + DESK_W).contains(&p.0) && (t..=t + DESK_H).contains(&p.1)
            }
        })
    }

    fn join(&mut self, a: Spot, b: Spot) {
        let plus = |s: &Spot| match s {
            Spot::Hole(h) => matches!(h.row, 0 | 12),
            Spot::Pin(id, n) => *n == 0 && id.starts_with('B'),
        };
        let minus = |s: &Spot| match s {
            Spot::Hole(h) => matches!(h.row, 1 | 13),
            Spot::Pin(id, n) => *n == 1 && !id.starts_with('A'),
        };
        let tint = if plus(&a) || plus(&b) {
            Tint::Plus
        } else if minus(&a) || minus(&b) {
            Tint::Minus
        } else {
            Tint::Other((self.wires.len() % 4) as u8)
        };
        self.save();
        self.wires.push(Wire { a, b, tint });
        self.pick = None;
    }

    /// 點桌子上的一點；`tol` 是手指或滑鼠差多少格還算點到孔。接法有變回 true（要重算）
    pub fn tap(&mut self, x: f64, y: f64, tol: f64) -> bool {
        let (p, was) = ((x, y), self.rev);
        self.oops = None;
        match std::mem::take(&mut self.tool) {
            Tool::Place(kind, first) => self.tap_place(kind, first, p, tol),
            Tool::Wire(from) => match self.spot_near(p, tol) {
                Some(s) if s == from => {}
                Some(Spot::Hole(h)) if self.taken(h) => {
                    self.full(h);
                    self.tool = Tool::Wire(from);
                }
                Some(_) if self.table.max.wires > 0 && self.wires.len() >= self.table.max.wires => {
                    self.oops = Some(format!("最多接 {} 條線", self.table.max.wires));
                }
                Some(s) => self.join(from, s),
                None => {}
            },
            Tool::Idle => self.tap_idle(p, tol),
        }
        self.rev != was
    }

    fn full(&mut self, h: Hole) {
        self.oops = Some(format!(
            "{} 插了東西，一個孔只插一支腳；同一排的其他孔是通的，插旁邊就好",
            h.name()
        ));
    }

    fn tap_place(&mut self, kind: String, first: Option<Hole>, p: (f64, f64), tol: f64) {
        let Some(h) = self.hole_near(p, tol) else {
            self.oops = Some("要點在麵包板的孔上".into());
            self.tool = Tool::Place(kind, first);
            return;
        };
        if self.taken(h) && first != Some(h) {
            self.full(h);
            self.tool = Tool::Place(kind, first);
            return;
        }
        match first {
            None => self.tool = Tool::Place(kind, Some(h)),
            // 同一個孔再點一次：第一支腳重插
            Some(a) if a == h => self.tool = Tool::Place(kind, None),
            Some(a) => {
                let d = near(a.at(), h.at());
                if !(NEAR..=FAR).contains(&d) {
                    self.oops = Some(
                        if d < NEAR {
                            "兩支腳太近，隔兩格以上"
                        } else {
                            "太遠了，腳搆不到；隔 10 格以內"
                        }
                        .into(),
                    );
                    self.tool = Tool::Place(kind, Some(a));
                } else if let Some(k) = self.kind(&kind).cloned() {
                    self.put(&k, Some([a, h]));
                    if a.strip() == h.strip() {
                        self.oops =
                            Some("兩支腳插在同一排，等於用線把它跨過去，電流不會走它".into());
                    }
                }
            }
        }
    }

    fn tap_idle(&mut self, p: (f64, f64), tol: f64) {
        // 桌上的接頭在盒子裡面：先看接頭
        let spot = self.spot_near(p, tol);
        if let Some(s @ Spot::Pin(..)) = spot {
            (self.tool, self.pick) = (Tool::Wire(s), None);
            return;
        }
        if let Some((id, kind)) = self.body_at(p).map(|x| (x.id.clone(), x.kind.clone())) {
            if kind == "switch" {
                self.flip_switch(&id);
            }
            self.pick = Some(Pick::Part(id));
            return;
        }
        if let Some(Spot::Hole(h)) = spot {
            if self.taken(h) {
                self.pick = self.at_hole(h);
                if self.pick.is_none() {
                    self.full(h);
                }
            } else {
                (self.tool, self.pick) = (Tool::Wire(Spot::Hole(h)), None);
            }
            return;
        }
        let wire = (self.wires.iter().enumerate())
            .filter_map(|(i, w)| Some((off(p, self.spot_at(&w.a)?, self.spot_at(&w.b)?), i)))
            .filter(|(d, _)| *d <= tol)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        self.pick = wire.map(|(_, i)| Pick::Wire(i));
    }

    /// 插在這個孔的零件或線
    fn at_hole(&self, h: Hole) -> Option<Pick> {
        (self.parts.iter())
            .find(|p| matches!(&p.place, Place::Board(l) if l.contains(&h)))
            .map(|p| Pick::Part(p.id.clone()))
            .or_else(|| {
                (self.wires.iter())
                    .position(|w| w.a == Spot::Hole(h) || w.b == Spot::Hole(h))
                    .map(Pick::Wire)
            })
    }

    fn flip_switch(&mut self, id: &str) {
        self.save();
        if let Some(p) = self.parts.iter_mut().find(|p| p.id == id) {
            let on = if p.on() { 0. } else { 1. };
            p.set.insert("on".into(), on);
        }
    }

    /// 選著的零件轉到某個值，超出範圍收在邊上；連續拉同一個旋鈕只記一次復原
    pub fn turn(&mut self, key: &str, value: f64) {
        let Some((id, k)) = self.picked().and_then(|p| {
            let k = self.kind(&p.kind)?.set.iter().find(|k| k.key == key)?;
            Some((p.id.clone(), k.clone()))
        }) else {
            return;
        };
        if !value.is_finite() {
            return;
        }
        let v = value.clamp(k.min, k.max);
        if self.part(&id).and_then(|p| p.set.get(key)) == Some(&v) {
            return;
        }
        // 中間沒做別的事，還是同一個旋鈕：接著上一次的
        let (part, knob, rev) = &self.turned;
        if (part.as_str(), knob.as_str(), *rev) == (id.as_str(), key, self.rev) && key != "on" {
            self.touch();
        } else {
            self.save();
        }
        if let Some(p) = self.parts.iter_mut().find(|p| p.id == id) {
            p.set.insert(key.into(), v);
        }
        self.turned = (id, key.into(), self.rev);
    }

    /// 選著的零件撥到第幾格（[`Knob::stops`]）
    pub fn turn_to(&mut self, key: &str, stop: usize) {
        let v = (self.picked().and_then(|p| self.kind(&p.kind)))
            .and_then(|k| k.set.iter().find(|k| k.key == key))
            .and_then(|k| k.stops().get(stop).copied());
        if let Some(v) = v {
            self.turn(key, v);
        }
    }

    /// 選著的零件兩支腳對調
    pub fn swap(&mut self) {
        let Some(id) = self.picked().map(|p| p.id.clone()) else {
            return;
        };
        self.save();
        for p in self.parts.iter_mut().filter(|p| p.id == id) {
            if let Place::Board(l) = &mut p.place {
                l.swap(0, 1);
            }
        }
    }

    /// 拿掉選著的零件（接在它身上的線一起）或線
    pub fn remove(&mut self) {
        let Some(pick) = self.pick.take() else { return };
        self.save();
        match pick {
            Pick::Part(id) => {
                self.parts.retain(|p| p.id != id);
                let on = |s: &Spot| matches!(s, Spot::Pin(p, _) if *p == id);
                self.wires.retain(|w| !on(&w.a) && !on(&w.b));
            }
            Pick::Wire(i) if i < self.wires.len() => {
                self.wires.remove(i);
            }
            Pick::Wire(_) => {}
        }
    }

    pub fn clear(&mut self) {
        self.save();
        (self.parts, self.wires) = (vec![], vec![]);
        self.cancel();
    }

    /// 上面那行：做不到的原因，或手上拿著東西時接著點哪裡
    pub fn hint(&self) -> String {
        if let Some(s) = &self.oops {
            return s.clone();
        }
        match &self.tool {
            Tool::Place(k, first) => {
                let title = self.kind(k).map_or("零件", |k| &k.title);
                match first {
                    None => {
                        let leg = known(k).map_or("一支腳", |k| k.3);
                        format!("{title}：點一個孔，插{leg}")
                    }
                    Some(h) => format!("{title}：{} 插好了，再點另一支腳的孔", h.name()),
                }
            }
            Tool::Wire(s) => format!("從{}拉線：點另一頭", self.spot_name(s)),
            Tool::Idle if self.parts.is_empty() => "從零件盒拿一顆電池開始".into(),
            Tool::Idle if !self.powered() => "桌上還沒有電池，沒有電".into(),
            Tool::Idle => "點一個空的孔或接頭開始拉線，點零件看它的電壓和電流".into(),
        }
    }

    fn spot_name(&self, s: &Spot) -> String {
        match s {
            Spot::Hole(h) => format!(" {} ", h.name()),
            Spot::Pin(id, n) => {
                let k = self.part(id).and_then(|p| self.kind(&p.kind));
                let pin = k.and_then(|k| k.pins.get(*n)).map_or("", |p| p);
                format!("{} 的 {pin} ", k.map_or("", |k| &k.title))
            }
        }
    }

    fn powered(&self) -> bool {
        self.parts.iter().any(|p| p.kind == "battery")
    }

    /// 要送去算的；桌上沒有電池就不送。號碼交回 [`Lab::got`]
    pub fn ask(&mut self) -> Option<(u64, Value)> {
        if !self.powered() {
            (self.reply, self.fault) = (None, None);
            return None;
        }
        let term = |s: &Spot| match s {
            Spot::Hole(h) => Some(format!("bb.{}", h.strip())),
            Spot::Pin(id, n) => {
                let k = self.part(id).and_then(|p| self.kind(&p.kind))?;
                Some(format!("{id}.{}", k.pins.get(*n)?))
            }
        };
        let legs = self.parts.iter().flat_map(|p| {
            let holes = match &p.place {
                Place::Board(l) => l.to_vec(),
                Place::Desk(_) => vec![],
            };
            (holes.into_iter().enumerate())
                .map(|(n, h)| (Spot::Pin(p.id.clone(), n), Spot::Hole(h)))
        });
        let wires: Vec<_> = legs
            .chain(self.wires.iter().map(|w| (w.a.clone(), w.b.clone())))
            .filter_map(|(a, b)| Some([term(&a)?, term(&b)?]))
            .collect();
        let parts: Vec<_> = (self.parts.iter())
            .map(|p| json!({"id": p.id, "kind": p.kind, "set": p.set}))
            .collect();
        Some((self.rev, json!({"parts": parts, "wires": wires})))
    }

    /// 算好了；接法又改過的那次不要。沒算成時上一次的讀數收掉，免得看成現在的
    pub fn got(&mut self, rev: u64, got: std::result::Result<Reply, Fault>) {
        if rev != self.rev {
            return;
        }
        match got {
            Ok(r) => (self.reply, self.fault) = (Some(r), None),
            Err(f) => (self.reply, self.fault) = (None, Some(f)),
        }
    }

    /// LED 多亮：0 到 1（20 mA 算全亮）
    pub fn glow(&self, id: &str) -> f64 {
        let i = self.now(id).map_or(0., |n| n.i);
        (i / 0.02).clamp(0., 1.).sqrt()
    }

    fn now(&self, id: &str) -> Option<Now> {
        self.reply.as_ref()?.now.get(id).copied()
    }

    /// 電表上的數字：`2.05 V`；還沒算出來是 `---`
    pub fn read(&self, id: &str) -> String {
        (self.reply.as_ref().and_then(|r| r.reads.get(id)))
            .map_or_else(|| "---".into(), |r| si(r.value, &r.unit))
    }

    pub fn warn(&self, id: &str) -> Option<&Warn> {
        (self.reply.as_ref()?.warnings.iter()).find(|w| w.part == id)
    }

    /// 這一排（這個接頭）現在幾伏；沒接到東西是 None
    pub fn volt(&self, s: &Spot) -> Option<f64> {
        let r = self.reply.as_ref()?;
        let name = match s {
            Spot::Hole(h) => format!("bb.{}", h.strip()),
            Spot::Pin(id, n) => {
                let k = self.part(id).and_then(|p| self.kind(&p.kind))?;
                format!("{id}.{}", k.pins.get(*n)?)
            }
        };
        r.nets.get(r.pins.get(&name)?).copied()
    }

    /// 零件的名字：`電阻 R1`
    pub fn title(&self, p: &Part) -> String {
        format!("{} {}", self.kind(&p.kind).map_or("", |k| &k.title), p.id)
    }

    /// 選著的零件現在怎麼了：跨壓、電流、功率
    pub fn facts(&self, p: &Part) -> Vec<(&'static str, String)> {
        let Some(n) = self.now(&p.id) else {
            return vec![];
        };
        // 電池是流出來的，寫成正的
        let (say, i) = if p.kind == "battery" {
            ("流出電流", -n.i)
        } else {
            ("電流", n.i)
        };
        vec![
            ("兩端電壓", si(n.v, "V")),
            (say, si(i, "A")),
            ("功率", si((n.v * n.i).abs(), "W")),
        ]
    }

    /// 給 Natasha：桌上有什麼、怎麼接、量到多少、哪裡不對
    pub fn seen(&self) -> Vec<String> {
        if self.parts.is_empty() {
            return vec!["實驗桌：空的".into()];
        }
        let mut out = vec!["實驗桌上的電路（數字是模擬算的）：".into()];
        for p in &self.parts {
            let mut s = self.title(p);
            for k in self.kind(&p.kind).map_or(&[][..], |k| &k.set) {
                let v = p.set.get(&k.key).copied().unwrap_or(k.init);
                s += &match k.key.as_str() {
                    "on" => format!("，{}", if v > 0.5 { "接通" } else { "斷開" }),
                    _ => format!("，{} {v} {}", k.title, k.unit),
                };
            }
            if let Place::Board([a, b]) = &p.place {
                let pins = self.kind(&p.kind).map(|k| k.pins.clone());
                let pin = |n: usize| (pins.as_ref()).and_then(|p| p.get(n)).map_or("", |p| p);
                s += &format!(
                    "，{} 腳在 {}、{} 腳在 {}",
                    pin(0),
                    a.name(),
                    pin(1),
                    b.name()
                );
            }
            for (k, v) in self.facts(p) {
                s += &format!("，{k} {v}");
            }
            if let Some(w) = self.warn(&p.id) {
                s += &format!("。警告：{}", w.say());
            }
            out.push(s);
        }
        for w in &self.wires {
            out.push(format!(
                "線：{} 到 {}",
                self.spot_name(&w.a).trim(),
                self.spot_name(&w.b).trim()
            ));
        }
        out
    }
}

impl Client {
    /// 實驗桌的零件表
    pub fn lab_table(&self) -> Result<Table> {
        self.get_json("/api/v1/eda/bench", &[])
    }

    /// 送一次接法。外面那層是連不上、登入過期；裡面的是這個接法算不成的原因
    pub fn lab_run(&self, ask: &Value) -> Result<std::result::Result<Reply, Fault>> {
        let mut resp = self.post("/api/v1/eda/bench", ask)?;
        let s = resp.status().as_u16();
        if (400..=503).contains(&s) && !matches!(s, 401 | 403 | 404) {
            #[derive(Deserialize)]
            struct Got {
                detail: Fault,
            }
            let got: Option<Got> = resp.body_mut().read_json().ok();
            // 撥太快、那邊正忙：不是接法的問題，照 429 讓畫面等一下自己再送
            if s == 429 || got.as_ref().is_some_and(|g| g.detail.code == "busy") {
                return Err(ApiError::Http(429));
            }
            return match got.filter(|g| !g.detail.message.is_empty()) {
                Some(g) => Ok(Err(g.detail)),
                None => Err(ApiError::Http(s)),
            };
        }
        Ok(Ok(check(resp)?.body_mut().read_json()?))
    }
}

/// 後端零件表的一份（測試、截圖用）
pub fn sample_table() -> Table {
    let k = |key: &str, title: &str, unit: &str, min: f64, max: f64, init: f64| json!({"key": key, "title": title, "unit": unit, "min": min, "max": max, "init": init});
    let p = |kind: &str, title: &str, pins: [&str; 2], set: Vec<Value>| json!({"kind": kind, "title": title, "pins": pins, "set": set});
    serde_json::from_value(json!({"max": {"parts": 40, "wires": 160}, "parts": [
        p("battery", "電池", ["+", "-"], vec![k("v", "電壓", "V", 0.5, 24., 9.)]),
        p("switch", "開關", ["1", "2"], vec![k("on", "接通", "", 0., 1., 0.)]),
        p("resistor", "電阻", ["1", "2"], vec![k("ohm", "阻值", "Ω", 0.1, 1e7, 330.), k("watt", "額定功率", "W", 0.05, 10., 0.25)]),
        p("capacitor", "電容", ["+", "-"], vec![k("uf", "容量", "µF", 1e-6, 1e5, 100.)]),
        p("led_red", "紅色 LED", ["A", "K"], vec![]),
        p("voltmeter", "三用電表（電壓檔）", ["V", "COM"], vec![]),
        p("ammeter", "三用電表（電流檔）", ["A", "COM"], vec![]),
    ]}))
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(row: u8, col: u8) -> (f64, f64) {
        Hole { row, col }.at()
    }

    fn tap(l: &mut Lab, p: (f64, f64)) -> bool {
        l.tap(p.0 + 0.2, p.1 - 0.2, 0.6)
    }

    // mutation：次方算錯一位、進位沒處理、0.1 Ω 沒有銀色 → 顏色不對
    #[test]
    fn 色環照阻值() {
        for (ohm, want) in [
            (330., "橙 橙 棕"),
            (1000., "棕 黑 紅"),
            (4700., "黃 紫 紅"),
            (1e7, "棕 黑 藍"),
            (1., "棕 黑 金"),
            (0.1, "棕 黑 銀"),
            (99.96, "棕 黑 棕"),
            // 三位有效是五環
            (4990., "黃 白 白 棕"),
            (0., ""),
            (-1., ""),
            (f64::NAN, ""),
            (f64::INFINITY, ""),
            (1e13, ""),
        ] {
            assert_eq!(bands_say(&bands(ohm)), want, "{ohm}");
        }
        // 撥得到的每一格都是四環（立體圖只有四環的電阻）
        let t = sample_table();
        let k = &t.parts.iter().find(|k| k.kind == "resistor").unwrap().set[0];
        assert!(k.stops().iter().all(|v| bands(*v).len() == 3));
    }

    #[test]
    fn 旋鈕照買得到的值跳() {
        let t = sample_table();
        let k = |kind: &str, key: &str| {
            let k = t.parts.iter().find(|k| k.kind == kind).unwrap();
            k.set.iter().find(|k| k.key == key).unwrap().clone()
        };
        for p in &t.parts {
            for k in &p.set {
                let s = k.stops();
                assert!(s.windows(2).all(|w| w[0] < w[1]), "{}", k.key);
                assert!(s.iter().all(|v| *v >= k.min * 0.999 && *v <= k.max * 1.001));
                // 預設值就在格子上
                assert!((s[k.stop(k.init)] / k.init - 1.).abs() < 1e-6 || k.init == 0.);
            }
        }
        let ohm = k("resistor", "ohm");
        let s = ohm.stops();
        assert_eq!(ohm.say(s[ohm.stop(330.) + 1]), "390 Ω");
        assert_eq!(
            (ohm.say(s[0]), ohm.say(s[s.len() - 1])),
            ("100 mΩ".into(), "10 MΩ".into())
        );
        let uf = k("capacitor", "uf");
        assert_eq!(
            (uf.say(uf.stops()[0]), uf.say(100.)),
            ("1 pF".into(), "100 µF".into())
        );
        let mut l = Lab::first(t);
        l.pick = Some(Pick::Part("R1".into()));
        l.turn_to("ohm", ohm.stop(1000.));
        assert!((l.part("R1").unwrap().set["ohm"] - 1000.).abs() < 1e-6);
        l.turn_to("ohm", 9999);
        assert!((l.part("R1").unwrap().set["ohm"] - 1000.).abs() < 1e-6);
        // 同一個旋鈕一路拉過去，復原一次回到拉之前；換一個旋鈕另外算
        l.turn_to("ohm", ohm.stop(4700.));
        l.turn_to("watt", 2);
        l.undo();
        assert!((l.part("R1").unwrap().set["ohm"] - 4700.).abs() < 1e-6);
        l.undo();
        assert_eq!(l.part("R1").unwrap().set["ohm"], 330.);
        assert!(!l.can_undo());
    }

    #[test]
    fn 接好的第一個電路_送出去的接點是通的() {
        let mut l = Lab::first(sample_table());
        assert!(!l.can_undo());
        let (_, q) = l.ask().unwrap();
        let wires: Vec<[String; 2]> = serde_json::from_value(q["wires"].clone()).unwrap();
        // 從電池＋走到−：每一步都接得到
        let mut at = std::collections::HashSet::from(["B1.+".to_owned()]);
        for _ in 0..20 {
            for [a, b] in &wires {
                if at.contains(a) || at.contains(b) {
                    at.extend([a.clone(), b.clone()]);
                }
            }
            for (a, b) in [("S1.1", "S1.2"), ("R1.1", "R1.2"), ("D1.A", "D1.K")] {
                if at.contains(a) {
                    at.insert(b.into());
                }
            }
        }
        assert!(at.contains("D1.K") && at.contains("B1.-"));
        let id = |s: &str| {
            let (p, n) = s.split_once('.').unwrap();
            p.len() <= 8 && (1..=5).contains(&n.len())
        };
        assert!(wires.iter().flatten().all(|s| id(s)), "後端只收這種名字");
        assert_eq!(q["parts"][2]["set"]["ohm"], 330.0);
    }

    #[test]
    fn 放零件_拉線_一個孔只插一支腳() {
        let mut l = Lab::new(sample_table());
        l.take("battery");
        assert_eq!(l.parts[0].place, Place::Desk(0), "電池放桌上");
        l.take("led_red");
        assert_eq!(l.hint(), "紅色 LED：點一個孔，插＋（長腳）");
        assert!(!tap(&mut l, h(3, 5)));
        assert!(!tap(&mut l, h(3, 6)), "太近");
        assert!(l.hint().contains("太近"));
        assert!(tap(&mut l, h(3, 8)));
        assert_eq!(l.picked().unwrap().id, "D1");
        // 拉線：點接頭，點孔
        let pin = l.parts[0].pin_at(0);
        assert!(!tap(&mut l, pin));
        assert_eq!(l.hint(), "從電池 的 + 拉線：點另一頭");
        assert!(!tap(&mut l, h(3, 5)), "長腳插著的孔");
        assert!(l.hint().contains("同一排的其他孔"));
        assert!(tap(&mut l, h(4, 5)));
        assert_eq!((l.wires.len(), l.wires[0].tint), (1, Tint::Plus));
        l.undo();
        assert!(l.wires.is_empty() && l.parts.len() == 2);
        // 拿掉電池：接在它身上的線一起收
        tap(&mut l, pin);
        tap(&mut l, h(4, 5));
        l.pick = Some(Pick::Part("B1".into()));
        l.remove();
        assert!(l.wires.is_empty() && l.ask().is_none(), "沒有電池不送");
    }

    #[test]
    fn 點開關就撥_晚回來的不蓋掉() {
        let mut l = Lab::first(sample_table());
        let (old, _) = l.ask().unwrap();
        let (a, b) = (
            l.part("S1").unwrap().pin_at(0),
            l.part("S1").unwrap().pin_at(1),
        );
        assert!(l.tap((a.0 + b.0) / 2., a.1, 0.6));
        assert!(l.part("S1").unwrap().on());
        let (rev, q) = l.ask().unwrap();
        assert_eq!(q["parts"][1]["set"]["on"], 1.0);
        let r: Reply = serde_json::from_value(json!({
            "pins": {"D1.A": "3", "bb.13T": "3"}, "nets": {"3": 2.048},
            "now": {"D1": {"v": 2.048, "i": 0.02096}, "B1": {"v": 8.964, "i": -0.02096}},
            "warnings": [{"part": "D1", "code": "too_much_current", "at_s": 0.1, "value": 0.59, "limit": 0.03, "unit": "A"}, 3]
        }))
        .unwrap();
        l.got(old, Ok(Reply::default()));
        assert!(l.reply.is_none(), "撥之前送的那次不要");
        l.got(rev, Ok(r));
        assert_eq!(l.glow("D1"), 1.);
        assert_eq!(l.volt(&Spot::Hole(Hole { row: 2, col: 13 })), Some(2.048));
        assert_eq!(
            l.facts(l.part("B1").unwrap())[1],
            ("流出電流", "21 mA".into())
        );
        assert!(l
            .warn("D1")
            .unwrap()
            .say()
            .starts_with("電流 590 mA，超過上限 30 mA"));
        assert!(l.seen().iter().any(|s| s.contains("警告")));
        l.got(
            rev,
            Err(Fault {
                message: "這個接法算不出來".into(),
                ..Fault::default()
            }),
        );
        assert!(
            l.reply.is_none() && l.glow("D1") == 0.,
            "沒算成不留舊的讀數"
        );
    }

    #[test]
    fn 旋鈕收在範圍裡_同一排會說() {
        let mut l = Lab::first(sample_table());
        l.pick = Some(Pick::Part("R1".into()));
        l.turn("ohm", 1e9);
        assert_eq!(l.part("R1").unwrap().set["ohm"], 1e7);
        l.turn("ohm", f64::NAN);
        l.turn("沒有", 1.);
        assert_eq!(l.part("R1").unwrap().set["ohm"], 1e7);
        l.take("resistor");
        tap(&mut l, h(2, 25));
        assert!(tap(&mut l, h(5, 25)));
        assert!(l.hint().contains("同一排"));
        assert_eq!(
            [
                si(0.02096, "A"),
                si(330., "Ω"),
                si(1500., "Ω"),
                si(8.964, "V"),
                si(0., "V")
            ],
            ["21 mA", "330 Ω", "1.5 kΩ", "8.96 V", "0 V"]
        );
    }

    #[test]
    fn 算不成的原因照後端寫的() {
        use crate::api::tests::{client, reply, serve_many};
        let busy = json!({"detail": {"code": "busy", "message": "撥太快了，等一下再試", "part": null, "key": null}}).to_string();
        let bad = json!({"detail": {"code": "range", "message": "阻值要在 0.1 到 10,000,000 Ω 之間", "part": "R1", "key": "ohm"}}).to_string();
        let (base, asked) = serve_many(vec![
            reply("422 Unprocessable Entity", "", bad.as_bytes()),
            reply("200 OK", "", br#"{"now": {"D1": {"v": 2, "i": 0.02}}}"#),
            reply("401 Unauthorized", "", b"{}"),
            reply("429 Too Many Requests", "", busy.as_bytes()),
            reply("503 Service Unavailable", "", busy.as_bytes()),
        ]);
        let c = client(&base);
        let f = c.lab_run(&json!({})).unwrap().unwrap_err();
        assert_eq!(
            (f.part.as_str(), f.message.starts_with("阻值")),
            ("R1", true)
        );
        assert_eq!(c.lab_run(&json!({})).unwrap().unwrap().now["D1"].v, 2.);
        assert!(matches!(c.lab_run(&json!({})), Err(ApiError::Unauthorized)));
        // 撥太快、正忙：畫面等一下自己再送，不說是接法的問題
        for _ in 0..2 {
            assert!(matches!(c.lab_run(&json!({})), Err(ApiError::Http(429))));
        }
        assert!(asked.join().unwrap()[0].contains("/api/v1/eda/bench"));
    }
}
