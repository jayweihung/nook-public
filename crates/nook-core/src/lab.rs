//! 虛擬實驗桌（#1452）：麵包板上放零件、接線、撥開關，送後端當場算，電表讀數和警告都是算出來的。
//! 放哪個孔、點到什麼、怎麼變成接線、讀數怎麼寫都在這裡，電腦、手機同一份；畫在 `nook_draw::lab`。
//! 零件表（腳名、範圍、上限）從後端拿，這裡不另抄一份；只有「長什麼樣子、放板上還是桌上」是這裡的。
//! 座標一格是 2.54 mm（麵包板的孔距），x 往右、y 往下。

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::{check, lenient, ApiError, Client, Result};
use crate::journey::or_default;
use crate::llm::map::home;
use crate::natasha::{ChipAt, NO_FILE};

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
    /// 一次算多久：最短、最長、沒說時用的（秒）
    #[serde(deserialize_with = "or_default")]
    pub span_s: Vec<f64>,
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
    /// 旋鈕上寫的字；後端的波形那個帶著「0 正弦、1 方波」，這裡值直接寫名字就不用
    pub fn name(&self) -> &str {
        if self.key == "shape" {
            "波形"
        } else {
            &self.title
        }
    }

    /// 撥得到的值，小到大：範圍大的照市售的 E12 跳，額定功率、稽納是買得到的那幾種，
    /// 0 到 1 的每 5%，其他每 0.5 一格；頭、尾和預設值一定撥得到
    pub fn stops(&self) -> Vec<f64> {
        const E12: [f64; 12] = [1., 1.2, 1.5, 1.8, 2.2, 2.7, 3.3, 3.9, 4.7, 5.6, 6.8, 8.2];
        const VZ: [f64; 25] = [
            2.4, 2.7, 3., 3.3, 3.6, 3.9, 4.3, 4.7, 5.1, 5.6, 6.2, 6.8, 7.5, 8.2, 9.1, 10., 11.,
            12., 13., 15., 16., 18., 20., 22., 24.,
        ];
        const WATT: [f64; 8] = [0.125, 0.25, 0.5, 1., 2., 3., 5., 10.];
        let all: Vec<f64> = match self.key.as_str() {
            "on" => vec![0., 1.],
            "watt" => WATT.to_vec(),
            "vz" => VZ.to_vec(),
            "shape" => vec![0., 1., 2.],
            // 要給得出很小的訊號、很小的限流
            "vpp" | "limit" => [0., 0.01, 0.02, 0.05, 0.1, 0.2]
                .into_iter()
                .chain((1..=(self.max * 2.).floor() as i64).map(|n| n as f64 / 2.))
                .collect(),
            _ if self.min > 0. && self.max / self.min >= 1000. => {
                let (a, b) = (self.min.log10().floor(), self.max.log10().ceil());
                (a as i32..=b as i32)
                    .flat_map(|e| E12.iter().map(move |m| m * 10f64.powi(e)))
                    .collect()
            }
            _ => {
                let n = if self.max - self.min > 1. { 2. } else { 20. };
                let mut l: Vec<f64> = ((self.min * n).ceil() as i64
                    ..=(self.max * n).floor() as i64)
                    .take(1000)
                    .map(|i| i as f64 / n)
                    .chain([self.min, self.max, self.init])
                    .collect();
                l.sort_by(f64::total_cmp);
                l.dedup();
                l
            }
        };
        // 10 的次方乘出來會差一點點，邊上的不要因此掉了
        let (lo, hi) = (
            self.min - self.min.abs() * 1e-9,
            self.max + self.max.abs() * 1e-9,
        );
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
        if self.key == "shape" {
            return SHAPE[(v.max(0.).round() as usize).min(2)].into();
        }
        match self.unit.as_str() {
            "" if self.max <= 1. => format!("{:.0}%", v * 100.),
            "µF" => farads(v),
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
const KNOWN: [(&str, &str, bool, &str); 17] = [
    ("battery", "B", true, ""),
    ("voltmeter", "V", true, ""),
    ("ammeter", "A", true, ""),
    ("switch", "S", false, "一支腳"),
    ("resistor", "R", false, "一支腳"),
    ("capacitor", "C", false, "＋（長腳）"),
    ("led_red", "D", false, "＋（長腳）"),
    ("diode", "D", false, "沒有橫線的那一端"),
    ("rectifier", "D", false, "沒有橫線的那一端"),
    ("zener", "D", false, "沒有橫線的那一端"),
    ("inductor", "L", false, "一支腳"),
    ("supply", "U", true, ""),
    ("signal", "G", true, ""),
    ("scope", "O", true, ""),
    // 三隻腳：點最左邊那支的孔，另外兩支插右邊兩個孔（標示那面朝自己）
    ("pot", "P", false, "最左邊那支腳"),
    ("npn", "Q", false, "最左邊那支腳（平的那面朝自己）"),
    ("nmos", "M", false, "最左邊那支腳（平的那面朝自己）"),
];
/// 三隻腳的零件，隔壁兩支差一格
const THREE: usize = 3;

fn known(kind: &str) -> Option<&'static (&'static str, &'static str, bool, &'static str)> {
    KNOWN.iter().find(|k| k.0 == kind)
}

/// 會供電的
fn gives(kind: &str) -> bool {
    matches!(kind, "battery" | "supply" | "signal")
}

/// 訊號產生器的波形，照後端的 0、1、2
const SHAPE: [&str; 3] = ["正弦波", "方波", "三角波"];
/// 桌上有訊號產生器時，一次看幾個週期；後端最多算 100 個，留一點
const CYCLES: f64 = 10.;
const MAX_CYCLES: f64 = 99.;
/// 後端說這樣還是算不完（零件多、轉折多，事先估不準）：每次縮成幾成再送，最多幾次
const SHORTER: f64 = 0.7;
const MAX_CUT: i32 = 5;

/// 桌上的東西有幾個接頭
fn plugs(kind: &str) -> usize {
    if kind == "scope" {
        3
    } else {
        2
    }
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

    /// 課裡寫的孔：`c5`；上面的長排是 `+5`、`-5`（下面那兩排後端還不收）
    fn parse(s: &str) -> Option<Hole> {
        let row = match s.chars().next()? {
            '+' => 0,
            '-' => 1,
            c @ 'a'..='j' => c as u8 - b'a' + 2,
            _ => return None,
        };
        let n = s[1..]
            .strip_prefix(|c: char| c.is_ascii_digit())
            .map(|_| &s[1..])?;
        let col = n.parse().ok().filter(|c| (1..=COLS).contains(c))?;
        Some(Hole { row, col })
    }

    /// `c5`、`上面的＋排`
    pub fn name(self) -> String {
        match self.row {
            0 => "上面的＋排".into(),
            1 => "上面的−排".into(),
            r @ 2..=11 => format!("{}{}", char::from(b'a' + r - 2), self.col),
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
    /// 每支腳插在哪個孔（照零件表的腳序）；兩支或三支
    Board(Vec<Hole>),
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
            Place::Board(h) => h.get(pin).or(h.last()).map_or((0., 0.), |h| h.at()),
            Place::Desk(n) => {
                let (x, y) = desk_at(*n);
                let at = match plugs(&self.kind) {
                    3 => [1.8, 4.5, 7.2][pin.min(2)],
                    _ => [2.5, 6.5][pin.min(1)],
                };
                (x + at, y + 1.)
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

/// 課擺好的桌子要做到的一件事：哪個零件的電壓（v）、電流（i）或示波器量到的（`ch1.vpp`）落在範圍裡，正負都算
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Task {
    pub say: String,
    part: String,
    read: String,
    min: f64,
    max: f64,
    /// 做到過就一直打勾，之後再改桌子也不收回
    #[serde(skip)]
    pub done: bool,
}

/// 課裡寫的那張桌子（`build.params`）
#[derive(Deserialize)]
struct Setup {
    parts: Vec<SetPart>,
    #[serde(default)]
    wires: Vec<[String; 2]>,
    #[serde(default)]
    tasks: Vec<Task>,
    /// 這張桌子一次看多久（秒）
    #[serde(default)]
    span_s: Option<f64>,
}

#[derive(Deserialize)]
struct SetPart {
    id: String,
    kind: String,
    /// 每支腳插在哪個孔；放桌上的（電池、電表）不寫
    at: Option<Vec<String>>,
    #[serde(default)]
    set: BTreeMap<String, f64>,
}

/// 從哪一課打開的
#[derive(Clone, Debug, PartialEq)]
pub struct Course {
    pub key: String,
    pub title: String,
    pub params: Value,
}

/// 課的桌子和他自己的桌子換著放：開課時自己的收起來，離開就擺回去；同一課再進來還是上次的樣子
#[derive(Debug, Default)]
pub struct Shelf {
    pub course: Option<Course>,
    /// 這課的桌子這版擺不出來（零件還不認得）：桌上是空的，只剩返回
    pub bad: bool,
    own: Option<Lab>,
    past: Option<(String, Lab)>,
}

impl Shelf {
    /// 開一課的桌子；零件表還沒到就先記著，等 [`Shelf::loaded`]
    pub fn open(&mut self, lab: &mut Option<Lab>, c: Course) {
        self.leave(lab);
        if let Some(own) = lab.take() {
            let past = self.past.take().filter(|p| p.0 == c.key).map(|p| p.1);
            *lab = past.or_else(|| Lab::course(own.table.clone(), &c.params));
            self.bad = lab.is_none();
            self.own = Some(own);
        }
        self.course = Some(c);
    }

    /// 零件表到了：第一次就擺好，重拿的不動桌上的
    pub fn loaded(&mut self, lab: &mut Option<Lab>, table: Table) {
        if lab.is_some() || self.own.is_some() {
            return;
        }
        *lab = Some(Lab::first(table));
        if let Some(c) = self.course.take() {
            self.open(lab, c);
        }
    }

    /// 回到這課一開始的樣子；做到過的任務不收回
    pub fn again(&mut self, lab: &mut Option<Lab>) {
        let (Some(c), Some(b)) = (&self.course, lab) else {
            return;
        };
        if let Some(mut new) = Lab::course(b.table.clone(), &c.params) {
            for (t, was) in new.tasks.iter_mut().zip(&b.tasks) {
                t.done = was.done;
            }
            *b = new;
        }
    }

    pub fn leave(&mut self, lab: &mut Option<Lab>) {
        let c = self.course.take();
        self.bad = false;
        if let Some(own) = self.own.take() {
            self.past = c.zip(lab.replace(own)).map(|(c, l)| (c.key, l));
        }
    }

    /// 課頁上的任務做到了哪幾件；這課的桌子還沒開過是空的
    pub fn done(&self, lab: Option<&Lab>, key: &str) -> Vec<bool> {
        let now = (self.course.as_ref().filter(|c| c.key == key)).and(lab);
        let past = self.past.as_ref().filter(|p| p.0 == key).map(|p| &p.1);
        now.or(past)
            .map_or(vec![], |l| l.tasks.iter().map(|t| t.done).collect())
    }

    /// 從課來的桌子：問 Natasha 算那一課的（跟課頁同一串），她照課帶任務和題目
    pub fn at(&self) -> Option<ChipAt> {
        let c = self.course.as_ref()?;
        Some(ChipAt {
            design: home(&c.key).into(),
            file: NO_FILE.into(),
            lesson: Some(c.key.clone()),
            ..ChipAt::default()
        })
    }

    /// 給 Natasha：這是哪一課的桌子
    pub fn seen(&self) -> Option<String> {
        let c = self.course.as_ref()?;
        Some(format!("這張桌子是課「{}」擺好的", c.title))
    }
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
    #[serde(deserialize_with = "or_default")]
    pub scopes: HashMap<String, Scope>,
}

/// 示波器這次抓到的：兩個通道同一排時間
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Scope {
    pub t: Vec<f64>,
    #[serde(deserialize_with = "or_default")]
    pub ch1: Trace,
    #[serde(deserialize_with = "or_default")]
    pub ch2: Trace,
}

/// 一個通道：每一刻幾伏，和最後兩個整週期量到的。直流沒有週期，`hz` 是空的
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Trace {
    pub v: Vec<f64>,
    pub vpp: Option<f64>,
    pub rms: Option<f64>,
    pub avg: Option<f64>,
    pub hz: Option<f64>,
}

impl Scope {
    /// 任務和畫面看的那個數：`ch1.vpp`
    pub fn get(&self, read: &str) -> Option<f64> {
        let (ch, what) = read.split_once('.')?;
        let c = match ch {
            "ch1" => &self.ch1,
            "ch2" => &self.ch2,
            _ => return None,
        };
        match what {
            "vpp" => c.vpp,
            "rms" => c.rms,
            "avg" => c.avg,
            "hz" => c.hz,
            _ => None,
        }
    }
}

/// 任務看得了的讀數
fn readable(read: &str) -> bool {
    let ch = |r: &str| matches!(r, "vpp" | "rms" | "avg" | "hz");
    matches!(read, "v" | "i")
        || (read.split_once('.')).is_some_and(|(c, r)| matches!(c, "ch1" | "ch2") && ch(r))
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
        let is = |c: char| self.part.starts_with(c);
        match self.code.as_str() {
            "too_much_current" if is('P') => format!(
                "碳膜那一段電流 {v}，超過上限 {l}：中間那支腳太靠近一端，會燒掉。轉回來一點，或再串一顆電阻"
            ),
            "too_much_current" => {
                format!("電流 {v}，超過上限 {l}：真的會燒掉。串一顆電阻，或把阻值調大")
            }
            "reverse_voltage" if is('Q') => format!(
                "射極比基極高 {v}，超過上限 {l}：看腳的順序有沒有插反"
            ),
            "over_voltage" => format!("電壓 {v}，超過它耐得住的 {l}：會被打穿。電壓降低，或換耐壓高的"),
            "current_limit" => format!(
                "電源到了限流 {l}，電壓被拉低：電路要的電流比你設的多。先查有沒有短路，再調高限流"
            ),
            "floating_gate" => "閘極沒接，電壓不知道是多少，可能自己導通。接一顆大電阻到 −".into(),
            "reverse_voltage" => format!("接反了：逆向 {v}，超過上限 {l}。兩支腳對調"),
            "too_hot" => {
                format!("發熱 {v}，這顆只撐得住 {l}：會燙到燒掉。阻值調大，或換瓦數大的")
            }
            "fuse_blown" => {
                format!("電流 {v}，保險絲 {l} 會斷：電流檔要串在路上，不能直接跨在電池兩端")
            }
            "ground_clip" => "這台的 GND 通大地，跟另一台儀器的 GND 本來就是通的。兩個夾在不同點，中間的電路就被短路了：改夾同一點".into(),
            "short_circuit" => {
                format!("電源短路，流出 {v}：＋和−之間沒有東西擋著電流，先拔掉一條線")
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

/// 電容，給的是 µF：`100 pF`、`4.7 µF`。[`si`] 把 1 奈以下當雜訊寫成 0，電容要寫得出皮法拉
pub fn farads(uf: f64) -> String {
    if uf < 1e-3 {
        si(uf * 1e6, "pF")
    } else {
        si(uf * 1e-6, "F")
    }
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
    /// 這一課要做到的；自己的桌子是空的
    pub tasks: Vec<Task>,
    /// 課寫的一次看多久；沒寫照訊號的頻率抓
    span: Option<f64>,
    /// 後端說一次算不完、這個接法已經自己縮短幾次
    cut: i32,
    undo: Vec<(Vec<Part>, Vec<Wire>)>,
    /// 接法改一次換一個號碼（[`fresh`]）：晚回來的那次不蓋掉
    rev: u64,
    /// 上一次轉的是哪個零件的哪個旋鈕、那時的 rev
    turned: (String, String, u64),
}

/// 零件的代號，跟後端收的同一種：英文字母開頭，最多 8 個英文字母或數字
fn is_id(s: &str) -> bool {
    s.len() <= 8
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// 每張桌子共用、不重複的號碼：換桌子時，上一張送去算的答案不會對上新的這張
fn fresh() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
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
            rev: fresh(),
            ..Lab::default()
        }
    }

    /// 接好的第一個電路：電池、開關、330 Ω、LED，開關還沒接通
    pub fn first(table: Table) -> Lab {
        let mut l = Lab::new(table);
        let h = |row, col| Hole { row, col };
        for (kind, legs) in [
            ("battery", None),
            ("switch", Some(vec![h(4, 5), h(4, 8)])),
            ("resistor", Some(vec![h(3, 8), h(3, 13)])),
            ("led_red", Some(vec![h(4, 13), h(4, 15)])),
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

    /// 課裡寫的那張桌子。零件不認得、孔寫錯、線接不到、值超出範圍，整張不要。
    /// 任務看的零件可以還不在桌上（要他自己加的電表），線也可以直接接零件的腳：跟後端收的一樣
    pub fn course(table: Table, params: &Value) -> Option<Lab> {
        let set = Setup::deserialize(params).ok()?;
        let mut l = Lab::new(table);
        let hole = |s: &String| Hole::parse(s);
        for p in &set.parts {
            let k = l.kind(&p.kind)?.clone();
            let (_, _, desk, _) = known(&k.kind)?;
            let legs = match &p.at {
                Some(at) => Some(at.iter().map(hole).collect::<Option<Vec<_>>>()?),
                None => None,
            };
            if *desk == legs.is_some() || l.part(&p.id).is_some() {
                return None;
            }
            if let Some(h) = &legs {
                let twice = |i: usize| h[..i].contains(&h[i]);
                if h.len() != k.pins.len() || (0..h.len()).any(|i| twice(i) || l.taken(h[i])) {
                    return None;
                }
            }
            l.put(&k, legs);
            let new = l.parts.last_mut()?;
            new.id.clone_from(&p.id);
            for (key, v) in &p.set {
                let k = k.set.iter().find(|k| k.key == *key)?;
                if !(k.min..=k.max).contains(v) {
                    return None;
                }
                new.set.insert(key.clone(), *v);
            }
        }
        for [a, b] in &set.wires {
            let spot = |s: &String| match s.split_once('.') {
                Some((id, pin)) => {
                    let p = l.part(id)?;
                    let n = l.kind(&p.kind)?.pins.iter().position(|x| x == pin)?;
                    Some(Spot::Pin(id.into(), n))
                }
                None => hole(s).filter(|h| !l.taken(*h)).map(Spot::Hole),
            };
            let (a, b) = (spot(a)?, spot(b)?);
            if a == b {
                return None;
            }
            l.join(a, b);
        }
        let ok = |t: &Task| is_id(&t.part) && readable(&t.read) && t.min <= t.max;
        if !set.tasks.iter().all(ok) {
            return None;
        }
        l.tasks = set.tasks;
        l.span = set.span_s;
        (l.undo, l.pick) = (vec![], None);
        Some(l)
    }

    pub fn kind(&self, kind: &str) -> Option<&Kind> {
        self.table.parts.iter().find(|k| k.kind == kind)
    }

    /// 零件盒：後端有、這版也會畫的
    pub fn tray(&self) -> impl Iterator<Item = &Kind> {
        (self.table.parts.iter()).filter(|k| match known(&k.kind) {
            Some((_, _, true, _)) => k.pins.len() == plugs(&k.kind),
            Some(_) => matches!(k.pins.len(), 2 | THREE),
            None => false,
        })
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
        self.rev = fresh();
        self.fault = None;
        self.cut = 0;
    }

    /// 接法、旋鈕動一次就換：變了才要重算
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

    fn put(&mut self, k: &Kind, legs: Option<Vec<Hole>>) {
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
            .flat_map(|x| {
                (0..plugs(&x.kind)).map(move |n| (near(x.pin_at(n), p), Spot::Pin(x.id.clone(), n)))
            })
            .filter(|(d, _)| *d <= tol.max(1.2))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        pin.map(|(_, s)| s)
            .or_else(|| self.hole_near(p, tol).map(Spot::Hole))
    }

    fn body_at(&self, p: (f64, f64)) -> Option<&Part> {
        (self.parts.iter().rev()).find(|x| match &x.place {
            Place::Board(l) => {
                let (Some(a), Some(b)) = (l.first(), l.last()) else {
                    return false;
                };
                off(p, a.at(), b.at()) < 0.9 && l.iter().all(|h| near(p, h.at()) > 0.6)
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
            Spot::Pin(id, n) => *n == 0 && self.part(id).is_some_and(|p| gives(&p.kind)),
        };
        let minus = |s: &Spot| match s {
            Spot::Hole(h) => matches!(h.row, 1 | 13),
            Spot::Pin(id, n) => {
                (self.part(id)).is_some_and(|p| p.kind != "ammeter" && *n + 1 == plugs(&p.kind))
            }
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
        if let Some(k) = self.kind(&kind).filter(|k| k.pins.len() == THREE).cloned() {
            return self.tap_three(k, h);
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
                    self.put(&k, Some(vec![a, h]));
                    if a.strip() == h.strip() {
                        self.oops =
                            Some("兩支腳插在同一排，等於用線把它跨過去，電流不會走它".into());
                    }
                }
            }
        }
    }

    /// 三隻腳的點一次就放好：點的是最左邊那支，右邊兩個孔也要空著
    fn tap_three(&mut self, k: Kind, h: Hole) {
        let legs: Vec<_> = (0..THREE as u8)
            .map(|n| Hole {
                row: h.row,
                col: h.col + n,
            })
            .collect();
        let long = matches!(h.row, 0 | 1 | 12 | 13);
        let why = if long {
            Some("三支腳要插在 a–j 那幾列，＋−長排整條是通的，會全部接在一起".into())
        } else if h.col as usize + THREE - 1 > COLS as usize {
            Some("右邊放不下另外兩支腳，往左一點".into())
        } else {
            (legs.iter().find(|h| self.taken(**h)))
                .map(|h| format!("{} 插了東西，三支腳要連著三個空的孔", h.name()))
        };
        if why.is_some() {
            (self.oops, self.tool) = (why, Tool::Place(k.kind, None));
            return;
        }
        self.put(&k, Some(legs));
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

    /// 選著的零件轉半圈：兩支腳對調，三支的左右對調、中間不動
    pub fn swap(&mut self) {
        let Some(id) = self.picked().map(|p| p.id.clone()) else {
            return;
        };
        self.save();
        for p in self.parts.iter_mut().filter(|p| p.id == id) {
            if let Place::Board(l) = &mut p.place {
                l.reverse();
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

    /// 手上沒拿東西時，桌上哪個零件超過上限；點著的那個零件旁邊已經寫了，不重複
    fn alarm(&self) -> Option<String> {
        let picked = self.picked().map(|p| &p.id);
        let w = (self.reply.as_ref()?.warnings.iter())
            .find(|w| self.tool == Tool::Idle && Some(&w.part) != picked)?;
        Some(format!("{}：{}", self.title(self.part(&w.part)?), w.say()))
    }

    /// 上面那行是在警告：做不到，或有零件超過上限
    pub fn loud(&self) -> bool {
        self.oops.is_some() || self.alarm().is_some()
    }

    /// 上面那行：做不到的原因、超過上限的零件，或手上拿著東西時接著點哪裡
    pub fn hint(&self) -> String {
        if let Some(s) = self.oops.clone().or_else(|| self.alarm()) {
            return s;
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
            Tool::Idle if !self.powered() => "桌上還沒有電池、電源或訊號產生器，沒有電".into(),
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
        self.parts.iter().any(|p| gives(&p.kind))
    }

    /// 要送去算的；桌上沒有會供電的就不送。號碼交回 [`Lab::got`]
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
                Place::Board(l) => l.clone(),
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
        let mut ask = json!({"parts": parts, "wires": wires});
        if let Some(s) = self.span() {
            ask["span_s"] = s.into();
        }
        Some((self.rev, ask))
    }

    /// 一次看多久：課寫的，不然看最慢那個訊號的十個週期；轉快了就縮短，不超過後端算得了的。
    /// 沒有訊號產生器、課也沒寫就不送，照後端的
    fn span(&self) -> Option<f64> {
        let hz = || {
            (self.parts.iter())
                .filter(|p| p.kind == "signal")
                .filter_map(|p| p.set.get("hz").copied())
        };
        let (slow, fast) = (hz().fold(f64::INFINITY, f64::min), hz().fold(0., f64::max));
        let want = self.span.or((fast > 0.).then(|| CYCLES / slow))?;
        let want = if fast > 0. {
            want.min(MAX_CYCLES / fast)
        } else {
            want
        };
        let want = want * SHORTER.powi(self.cut);
        match self.table.span_s[..] {
            [lo, hi, ..] if lo <= hi => Some(want.clamp(lo, hi)),
            _ => Some(want),
        }
    }

    /// 算好了；接法又改過的那次不要。沒算成時上一次的讀數收掉，免得看成現在的。
    /// 回 true：時間太長算不完，已經縮短，請馬上再送一次（畫面上沒有地方讓他縮）
    pub fn got(&mut self, rev: u64, got: std::result::Result<Reply, Fault>) -> bool {
        if rev != self.rev {
            return false;
        }
        let long = got.as_ref().is_err_and(|f| f.code == "too_fast");
        if long && self.cut < MAX_CUT && self.span().is_some() {
            self.cut += 1;
            return true;
        }
        match got {
            Ok(r) => {
                // 照順序一次一件：撥旋鈕時路過後面那件的範圍不算
                if let Some(t) = self.tasks.iter_mut().find(|t| !t.done) {
                    let now = r.now.get(&t.part);
                    let x = match &*t.read {
                        "v" => now.map(|n| n.v),
                        "i" => now.map(|n| n.i),
                        ch => r.scopes.get(&t.part).and_then(|s| s.get(ch)),
                    };
                    t.done = x.is_some_and(|x| (t.min..=t.max).contains(&x.abs()));
                }
                (self.reply, self.fault) = (Some(r), None);
            }
            Err(f) => (self.reply, self.fault) = (None, Some(f)),
        }
        false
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

    /// 示波器這次抓到的波形
    pub fn scope(&self, id: &str) -> Option<&Scope> {
        self.reply.as_ref()?.scopes.get(id)
    }

    /// 大波形圖畫哪一台：選著的那台，沒選就第一台；撥別的零件時也看得到波形跟著變
    pub fn screen(&self) -> Option<&Scope> {
        let p = (self.picked().filter(|p| p.kind == "scope"))
            .or_else(|| self.parts.iter().find(|p| p.kind == "scope"))?;
        self.scope(&p.id)
    }

    /// 訊號一直在變時，每個零件排在一起的那些數要先說清楚是哪一刻的
    pub fn moment(&self) -> Option<&'static str> {
        let on = |k: &str| self.parts.iter().any(|p| p.kind == k);
        (self.reply.is_some() && on("signal")).then_some(
            "訊號一直在變：示波器是量整個波形，其他零件是最後那一刻的數字。要看怎麼變，把示波器接過去",
        )
    }

    /// 選著的零件現在怎麼了：跨壓、電流、功率；示波器是量到的那幾個數
    pub fn facts(&self, p: &Part) -> Vec<(&'static str, String)> {
        if p.kind == "scope" {
            let Some(s) = self.scope(&p.id) else {
                return vec![];
            };
            return ([("CH1 峰對峰", "ch1.vpp", "V"), ("CH1 頻率", "ch1.hz", "Hz")].into_iter())
                .chain([("CH1 有效值", "ch1.rms", "V"), ("CH1 平均", "ch1.avg", "V")])
                .chain([("CH2 峰對峰", "ch2.vpp", "V"), ("CH2 頻率", "ch2.hz", "Hz")])
                .chain([("CH2 有效值", "ch2.rms", "V"), ("CH2 平均", "ch2.avg", "V")])
                .filter_map(|(say, read, unit)| Some((say, si(s.get(read)?, unit))))
                .collect();
        }
        let Some(n) = self.now(&p.id) else {
            return vec![];
        };
        // 電池、電源是流出來的，寫成正的
        let (across, say, i) = match p.kind.as_str() {
            "signal" => ("這一刻的電壓", "這一刻流出的電流", -n.i),
            k if gives(k) => ("兩端電壓", "流出電流", -n.i),
            "npn" => ("C 到 E 的電壓", "C 的電流", n.i),
            "nmos" => ("D 到 S 的電壓", "D 的電流", n.i),
            // 訊號一直在變，算的是最後那一刻
            _ if self.parts.iter().any(|p| p.kind == "signal") => {
                ("這一刻的電壓", "這一刻的電流", n.i)
            }
            _ => ("兩端電壓", "電流", n.i),
        };
        vec![
            (across, si(n.v, "V")),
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
        for t in &self.tasks {
            let at = if t.done { "做到了" } else { "還沒做到" };
            out.push(format!("這一課要做的：{}（{at}）", t.say));
        }
        for p in &self.parts {
            let mut s = self.title(p);
            for k in self.kind(&p.kind).map_or(&[][..], |k| &k.set) {
                let v = p.set.get(&k.key).copied().unwrap_or(k.init);
                s += &match k.key.as_str() {
                    "on" => format!("，{}", if v > 0.5 { "接通" } else { "斷開" }),
                    "shape" => format!("，{}", k.say(v)),
                    _ => format!("，{} {v} {}", k.title, k.unit),
                };
            }
            if let (Place::Board(l), Some(k)) = (&p.place, self.kind(&p.kind)) {
                let at = |(pin, h): (&String, &Hole)| format!("{pin} 腳在 {}", h.name());
                let at: Vec<_> = k.pins.iter().zip(l).map(at).collect();
                s += &format!("，{}", at.join("、"));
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

    /// 正式站 `/eda/bench` 的零件表（2026-12-31 抓的）
    fn real_table() -> Table {
        serde_json::from_str(include_str!("../tests/data/bench-parts.json")).unwrap()
    }

    #[test]
    fn 正式站每個旋鈕都撥得細() {
        let t = real_table();
        assert!(t.parts.len() > 12);
        for (p, k) in (t.parts.iter()).flat_map(|p| p.set.iter().map(move |k| (&p.kind, k))) {
            let (s, name) = (k.stops(), format!("{p}.{}：{:?}", k.key, k.stops()));
            assert!(s.windows(2).all(|w| w[0] < w[1]), "{name}");
            let has = |v: f64| s.iter().any(|x| (x - v).abs() <= v.abs() * 1e-6);
            assert!(has(k.init), "預設值撥走要回得來 {name}");
            assert!(has(k.max), "撥得到底 {name}");
            assert!(has(k.min) || k.key == "watt", "撥得到頭 {name}");
            assert!(
                s.len() >= 20 || ["on", "shape", "watt", "limit"].contains(&&*k.key),
                "{name}"
            );
        }
        let k = |kind: &str, key: &str| {
            let k = t.parts.iter().find(|k| k.kind == kind).unwrap();
            k.set.iter().find(|k| k.key == key).unwrap().clone()
        };
        let pos = k("pot", "pos");
        assert_eq!(pos.stops().len(), 21);
        assert_eq!(pos.say(pos.stops()[7]), "35%");
        assert!(k("zener", "vz").stops().contains(&3.3));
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
        // 沒點到那顆也看得到為什麼；點著它時旁邊已經寫了；拿著零件時先說怎麼放
        l.pick = Some(Pick::Part("B1".into()));
        assert!(l.loud() && l.hint().contains("D1：電流 590 mA，超過上限"));
        l.pick = Some(Pick::Part("D1".into()));
        assert!(!l.loud() && l.hint().starts_with("點一個空的孔"));
        l.pick = None;
        l.tool = Tool::Place("resistor".into(), None);
        assert!(!l.loud());
        l.tool = Tool::Idle;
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

    // mutation：三隻腳的也叫他「兩支腳對調」、沒接的閘極印「0 超過上限 0」 → 照做會更錯
    #[test]
    fn 新零件的警告說得出要做什麼() {
        let say = |part: &str, code: &str, value: f64, limit: f64, unit: &str| {
            let w: Warn = serde_json::from_value(
                json!({"part": part, "code": code, "value": value, "limit": limit, "unit": unit}),
            )
            .unwrap();
            w.say()
        };
        let q = say("Q1", "reverse_voltage", 8., 6., "V");
        assert!(q.contains("射極") && !q.contains("兩支腳"), "{q}");
        assert!(say("D1", "reverse_voltage", 8., 5., "V").contains("兩支腳對調"));
        assert!(say("P1", "too_much_current", 0.05, 0.01, "A").contains("碳膜"));
        assert!(say("C1", "over_voltage", 30., 25., "V").contains("30 V"));
        assert!(say("U1", "current_limit", 0.1, 0.1, "A").contains("限流 100 mA"));
        let g = say("M1", "floating_gate", 0., 0., "");
        assert!(!g.contains('0'), "{g}");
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

    fn led() -> Value {
        serde_json::json!({
            "parts": [
                {"id": "B1", "kind": "battery", "set": {"v": 9}},
                {"id": "R1", "kind": "resistor", "at": ["c3", "c8"], "set": {"ohm": 1000}},
                {"id": "D1", "kind": "led_red", "at": ["d8", "d10"]},
            ],
            "wires": [["B1.+", "+5"], ["+3", "a3"]],
            "tasks": [{"say": "LED 調到 5 到 10 mA", "part": "D1", "read": "i", "min": 0.005, "max": 0.01}],
        })
    }

    fn reply(i: f64) -> std::result::Result<Reply, Fault> {
        Ok(serde_json::from_value(serde_json::json!({"now": {"D1": {"v": 2., "i": i}}})).unwrap())
    }

    // mutation：長排的列對錯、欄沒擋 → 孔不對
    #[test]
    fn 課裡寫的孔() {
        let at = |s: &str| Hole::parse(s).map(|h| (h.row, h.col));
        for (s, want) in [
            ("a5", Some((2, 5))),
            ("j30", Some((11, 30))),
            ("+5", Some((0, 5))),
            ("-5", Some((1, 5))),
            ("B+5", None),
            ("a0", None),
            ("a31", None),
            ("k5", None),
            ("5a", None),
            ("+", None),
            ("", None),
            ("é5", None),
            ("a+5", None),
        ] {
            assert_eq!(at(s), want, "{s}");
        }
        // 板上的孔名字念回來是同一個
        for row in 2..12 {
            let h = Hole { row, col: 7 };
            assert_eq!(Hole::parse(&h.name()), Some(h));
        }
    }

    // mutation：不看範圍、不擋占用、任務不查零件 → 寫壞的課也擺出來
    #[test]
    fn 課的桌子_寫壞的整張不要() {
        let ok = Lab::course(sample_table(), &led()).unwrap();
        assert_eq!((ok.parts.len(), ok.wires.len()), (3, 2));
        assert_eq!(ok.part("R1").unwrap().set["ohm"], 1000.);
        assert!(!ok.can_undo() && ok.pick.is_none(), "擺好的不能復原成空的");
        let bad = |path: &str, v: Value| {
            let mut c = led();
            *c.pointer_mut(path).unwrap() = v;
            assert!(Lab::course(sample_table(), &c).is_none(), "{path}");
        };
        bad("/parts/1/kind", "laser".into());
        bad("/parts/1/id", "B1".into());
        bad("/parts/1/set", serde_json::json!({"ohm": -1}));
        bad("/parts/1/set", serde_json::json!({"volt": 1}));
        bad("/parts/1/at", serde_json::json!(["c3", "c3"]));
        bad("/parts/1/at", Value::Null);
        bad("/parts/2/at", serde_json::json!(["c8", "d10"]));
        bad("/wires/0/0", "B1.x".into());
        bad("/wires/0/0", "R1.9".into());
        bad("/wires/0/0", "R9.1".into());
        bad("/wires/0/1", "c3".into());
        bad("/tasks/0/part", "9D".into());
        bad("/tasks/0/part", "".into());
        bad("/tasks/0/part", "ABCDEFGHI".into());
        bad("/tasks/0/read", "w".into());
        bad("/tasks/0/min", 1.into());
        bad("/parts", Value::Null);
    }

    // mutation：任務的零件要先在桌上、線不能接零件的腳 → 後端收得下的課，App 打不開
    fn three() -> Table {
        let mut t = sample_table();
        t.parts.extend(
            serde_json::from_value::<Vec<Kind>>(json!([
                {"kind": "npn", "title": "NPN 電晶體", "pins": ["E", "B", "C"]},
                {"kind": "supply", "title": "可調電源", "pins": ["+", "-"], "set": [
                    {"key": "v", "title": "電壓", "unit": "V", "min": 0, "max": 30, "init": 5}]}]))
            .unwrap(),
        );
        t
    }

    // mutation：放的時候不看右邊兩個孔 → 疊在別的腳上；送出去少一支腳 → 電晶體懸空
    #[test]
    fn 三隻腳的點一次就放好() {
        let mut l = Lab::new(three());
        assert!(l.tray().any(|k| k.kind == "npn"));
        let at = |row, col| Hole { row, col }.at();
        l.take("supply");
        l.take("npn");
        let (x, y) = at(3, 29);
        assert!(!l.tap(x, y, 0.5), "右邊放不下");
        assert!(l.hint().contains("往左"));
        let (x, y) = at(0, 5);
        assert!(!l.tap(x, y, 0.5) && l.hint().contains("長排"));
        let (x, y) = at(3, 10);
        assert!(l.tap(x, y, 0.5));
        let q = l.part("Q1").unwrap().clone();
        assert_eq!((q.pin_at(0), q.pin_at(2)), (at(3, 10), at(3, 12)));
        // 中間那支佔著的孔不能再插
        l.take("npn");
        let (x, y) = at(3, 9);
        assert!(!l.tap(x, y, 0.5) && l.hint().contains("b10"));
        l.cancel();
        let (_, ask) = l.ask().expect("可調電源也是電");
        let wires = ask["wires"].to_string();
        for w in [
            r#"["Q1.E","bb.10T"]"#,
            r#"["Q1.B","bb.11T"]"#,
            r#"["Q1.C","bb.12T"]"#,
        ] {
            assert!(wires.contains(w), "{wires}");
        }
        l.pick = Some(Pick::Part("Q1".into()));
        l.swap();
        let q = l.part("Q1").unwrap();
        assert_eq!(
            (q.pin_at(0), q.pin_at(1)),
            (at(3, 12), at(3, 11)),
            "左右對調，中間不動"
        );
        assert!(l
            .seen()
            .iter()
            .any(|s| s.contains("E 腳在 b12、B 腳在 b11、C 腳在 b10")));
        // 課裡少寫一支腳就整張不要
        let desk = |at: Value| {
            Lab::course(
                three(),
                &json!({"parts": [{"id": "Q1", "kind": "npn", "at": at}]}),
            )
        };
        assert!(desk(json!(["b3", "b4", "b5"])).is_some());
        assert!(desk(json!(["b3", "b4"])).is_none() && desk(json!(["b3", "b4", "b4"])).is_none());
    }

    #[test]
    fn 後端收的桌子這裡也擺得出來() {
        let mut c = led();
        c["tasks"][0] =
            serde_json::json!({"say": "量電池", "part": "V1", "read": "v", "min": 6, "max": 9.1});
        c["wires"][1] = serde_json::json!(["+3", "R1.1"]);
        let mut l = Lab::course(sample_table(), &c).unwrap();
        let sent = l.ask().unwrap().1["wires"].to_string();
        assert!(sent.contains(r#"["bb.TP","R1.1"]"#), "{sent}");
        let volt = |v: f64| {
            let r = serde_json::json!({"now": {"V1": {"v": v, "i": 0.}}});
            Ok(serde_json::from_value(r).unwrap())
        };
        l.got(l.rev, reply(0.007));
        assert!(!l.tasks[0].done, "電表還沒放");
        l.take("voltmeter");
        assert!(l.part("V1").is_some(), "他放的第一個電壓表就是課說的那個");
        l.got(l.rev, volt(9.));
        assert!(l.tasks[0].done);
    }

    // mutation：每張桌子各自從頭數 → 上一張的答案讓新的這張誤打勾
    #[test]
    fn 換桌子前送出的答案不算() {
        let c = |key: &str| Course {
            key: key.into(),
            title: String::new(),
            params: led(),
        };
        let (mut s, mut lab) = (Shelf::default(), Some(Lab::first(sample_table())));
        let mut sent = vec![lab.as_ref().unwrap().rev];
        let mut late = |lab: &mut Option<Lab>, say: &str| {
            let l = lab.as_mut().unwrap();
            for rev in &sent {
                l.got(*rev, reply(0.007));
            }
            assert!(
                l.reply.is_none() && l.tasks.iter().all(|t| !t.done),
                "{say}"
            );
            sent.push(l.rev);
        };
        s.open(&mut lab, c("a"));
        late(&mut lab, "開課");
        s.open(&mut lab, c("b"));
        late(&mut lab, "換課");
        s.again(&mut lab);
        late(&mut lab, "從頭");
        s.leave(&mut lab);
        let own = lab.as_mut().unwrap();
        for rev in &sent[1..] {
            own.got(*rev, reply(0.007));
        }
        assert!(own.reply.is_none(), "回到自己的桌子");
    }

    // mutation：不照順序、不取絕對值、離開範圍就收回、舊答案也算 → 勾錯
    #[test]
    fn 任務讀數到了打勾_做到過就留著() {
        let mut l = Lab::course(sample_table(), &led()).unwrap();
        let mut go = |i: f64| {
            let rev = l.rev;
            l.got(rev, reply(i));
            l.tasks[0].done
        };
        assert!(!go(0.0049) && !go(0.0101) && go(-0.007) && go(0.));
        // 從小調到大：路過第二件的範圍不算，做完第一件再回來才算
        let mut c = led();
        let next = serde_json::json!({"say": "一半", "part": "D1", "read": "i", "min": 0.003, "max": 0.004});
        c["tasks"].as_array_mut().unwrap().push(next);
        let mut l = Lab::course(sample_table(), &c).unwrap();
        for (i, want) in [
            (0.0035, [false, false]),
            (0.007, [true, false]),
            (0.0035, [true, true]),
        ] {
            l.got(l.rev, reply(i));
            assert_eq!([l.tasks[0].done, l.tasks[1].done], want, "{i}");
        }
        let mut l = Lab::course(sample_table(), &led()).unwrap();
        l.got(l.rev + 1, reply(0.007));
        assert!(!l.tasks[0].done, "別次的答案");
    }

    // mutation：開課不收自己的、離開不擺回、重來的號碼倒退 → 他的桌子不見或舊答案算進來
    #[test]
    fn 課的桌子不蓋掉他自己的() {
        let c = |key: &str, params: Value| Course {
            key: key.into(),
            title: "發光二極體".into(),
            params,
        };
        let mut own = Lab::first(sample_table());
        own.clear();
        let (mut s, mut lab) = (Shelf::default(), Some(own));
        s.open(&mut lab, c("a", led()));
        assert_eq!(lab.as_ref().unwrap().parts.len(), 3);
        assert_eq!(s.done(lab.as_ref(), "a"), [false]);
        assert!(s.done(lab.as_ref(), "b").is_empty());
        let l = lab.as_mut().unwrap();
        let rev = l.rev;
        l.got(rev, reply(0.007));
        l.clear();
        // 離開：自己的回來；課頁還看得到做到了；再進來是剛剛的樣子
        s.leave(&mut lab);
        assert!(lab.as_ref().unwrap().tasks.is_empty() && s.seen().is_none());
        assert_eq!(s.done(lab.as_ref(), "a"), [true]);
        s.open(&mut lab, c("a", led()));
        assert!(lab.as_ref().unwrap().parts.is_empty());
        let rev = lab.as_ref().unwrap().rev;
        s.again(&mut lab);
        let l = lab.as_ref().unwrap();
        assert!(l.parts.len() == 3 && l.tasks[0].done && l.rev > rev);
        // 課裡直接換一課：自己的還在
        s.open(
            &mut lab,
            c(
                "b",
                serde_json::json!({"parts": [{"id": "X", "kind": "laser"}]}),
            ),
        );
        assert!(s.bad && lab.is_none(), "擺不出來就空著");
        s.loaded(&mut lab, sample_table());
        assert!(lab.is_none());
        s.leave(&mut lab);
        assert!(!s.bad && lab.as_ref().unwrap().tasks.is_empty());
        // 零件表晚到：先記著，到了就擺
        let (mut s, mut lab) = (Shelf::default(), None);
        s.open(&mut lab, c("a", led()));
        s.loaded(&mut lab, sample_table());
        assert_eq!(lab.as_ref().unwrap().tasks.len(), 1);
        s.leave(&mut lab);
        assert_eq!(lab.unwrap().parts, Lab::first(sample_table()).parts);
    }

    /// 有訊號產生器、示波器的桌子
    fn wave_table() -> Table {
        let knob = |key: &str, title: &str, unit: &str, min: f64, max: f64, init: f64| json!({"key": key, "title": title, "unit": unit, "min": min, "max": max, "init": init});
        let mut t = sample_table();
        let more: Vec<Kind> = serde_json::from_value(json!([
            {"kind": "signal", "title": "訊號產生器", "pins": ["OUT", "GND"], "set": [
                knob("shape", "波形（0 正弦、1 方波、2 三角）", "", 0., 2., 0.),
                knob("hz", "頻率", "Hz", 0.1, 1e6, 1000.),
                knob("vpp", "峰對峰", "V", 0., 20., 2.),
                knob("offset", "往上移", "V", -10., 10., 0.)]},
            {"kind": "scope", "title": "示波器", "pins": ["CH1", "CH2", "GND"], "set": []}
        ]))
        .unwrap();
        t.parts.extend(more);
        t.span_s = vec![1e-6, 10., 0.1];
        t
    }

    #[test]
    fn 訊號產生器和示波器_接頭_旋鈕_時間() {
        let mut l = Lab::new(wave_table());
        assert_eq!(l.tray().filter(|k| k.pins.len() == 3).count(), 1);
        l.take("signal");
        l.take("scope");
        assert!(l.part("G1").is_some() && l.part("O1").is_some());
        // 三個接頭都點得到、各在各的地方
        let pins: Vec<_> = (0..3).map(|n| l.part("O1").unwrap().pin_at(n)).collect();
        for (n, p) in pins.iter().enumerate() {
            assert_eq!(l.spot_near(*p, 0.6), Some(Spot::Pin("O1".into(), n)));
        }
        let out = l.part("G1").unwrap().pin_at(0);
        assert!(!tap(&mut l, out) && tap(&mut l, pins[0]));
        assert_eq!(l.wires[0].tint, Tint::Plus);
        let gnd = l.part("G1").unwrap().pin_at(1);
        tap(&mut l, gnd);
        tap(&mut l, pins[2]);
        assert_eq!(l.wires[1].tint, Tint::Minus);
        let (_, ask) = l.ask().unwrap();
        assert_eq!(
            ask["wires"],
            json!([["G1.OUT", "O1.CH1"], ["G1.GND", "O1.GND"]])
        );
        assert_eq!(ask["span_s"], json!(0.01), "1 kHz 看十個週期");
        // 頻率轉到底：不超過後端的一百個週期，也不短過後端的下限
        l.pick = Some(Pick::Part("G1".into()));
        for (hz, want) in [(1e6, 1e-5), (0.1, 10.)] {
            l.turn("hz", hz);
            let got = l.ask().unwrap().1["span_s"].as_f64().unwrap();
            assert!((got - want).abs() < want * 1e-9, "{hz} Hz：{got}");
        }
        l.span = Some(0.1);
        l.turn("hz", 10_000.);
        let got = l.ask().unwrap().1["span_s"].as_f64().unwrap();
        assert!(got * 10_000. < 100., "課寫的太長就縮短：{got}");
        // 後端說還是算不完：自己縮短再送，試到底才說；動過旋鈕就從頭算
        let long = || Fault {
            code: "too_fast".into(),
            message: "時間拉太長了".into(),
            ..Fault::default()
        };
        let mut last = got;
        for _ in 0..MAX_CUT {
            assert!(l.got(l.rev(), Err(long())) && l.fault.is_none());
            let now = l.ask().unwrap().1["span_s"].as_f64().unwrap();
            assert!(now < last * 0.8, "{now} 要比 {last} 短");
            last = now;
        }
        assert!(!l.got(l.rev(), Err(long())) && l.fault.is_some());
        l.turn("hz", 5_000.);
        l.turn("hz", 10_000.);
        assert_eq!(l.ask().unwrap().1["span_s"].as_f64(), Some(got));
        // 旋鈕
        let k = l.kind("signal").unwrap();
        assert_eq!(k.set[0].stops(), [0., 1., 2.]);
        assert_eq!((k.set[0].name(), &*k.set[0].say(1.)), ("波形", "方波"));
        assert!(
            k.set[2].stops().starts_with(&[0., 0.01, 0.02]) && k.set[2].stops().ends_with(&[20.])
        );
        // 沒有訊號產生器、課沒寫：不送，照後端的
        assert!(Lab::first(wave_table())
            .ask()
            .unwrap()
            .1
            .get("span_s")
            .is_none());
    }

    #[test]
    fn 示波器的讀數_任務_接地夾() {
        let params = json!({"span_s": 0.005,
            "parts": [{"id": "G1", "kind": "signal"}, {"id": "O1", "kind": "scope"}],
            "wires": [["G1.OUT", "O1.CH1"], ["G1.GND", "O1.GND"]],
            "tasks": [{"say": "把峰對峰調到 2 V", "part": "O1", "read": "ch1.vpp", "min": 1.9, "max": 2.1}]});
        let mut l = Lab::course(wave_table(), &params).unwrap();
        let (rev, ask) = l.ask().unwrap();
        assert_eq!(ask["span_s"], json!(0.005));
        let reply: Reply = serde_json::from_value(json!({
            "now": {"G1": {"v": 0.3, "i": -0.001}, "O1": {"v": 0, "i": 0}},
            "scopes": {"O1": {"t": [0, 0.001], "ch1": {"v": [0, 1], "vpp": 1.997, "rms": 0.7, "avg": 0, "hz": 1000},
                "ch2": {"v": [0, 0], "vpp": 0, "rms": 0, "avg": 0, "hz": null}}},
            "warnings": [{"part": "O1", "code": "ground_clip", "value": 0, "limit": 0, "unit": ""}]}))
        .unwrap();
        l.got(rev, Ok(reply));
        assert!(l.tasks[0].done);
        let f = l.facts(l.part("O1").unwrap());
        assert_eq!(
            f[..2],
            [("CH1 峰對峰", "2 V".into()), ("CH1 頻率", "1 kHz".into())]
        );
        assert!(f.iter().all(|x| x.0 != "CH2 頻率"), "直流沒有頻率：{f:?}");
        let say = l.warn("O1").unwrap().say();
        assert!(say.contains("夾同一點") && !say.contains("0 "), "{say}");
        assert!(l.facts(l.part("G1").unwrap())[0].0.contains("這一刻"));
        assert!(l.moment().is_some_and(|s| s.contains("最後那一刻")));
        // 選著產生器在撥也看得到波形；拿掉示波器就沒有
        l.pick = Some(Pick::Part("G1".into()));
        assert_eq!(l.screen().unwrap().ch1.vpp, Some(1.997));
        l.pick = Some(Pick::Part("O1".into()));
        l.remove();
        assert!(l.screen().is_none());
        // 不認得的讀數整張不要
        let mut bad = params.clone();
        bad["tasks"][0]["read"] = "ch3.vpp".into();
        assert!(Lab::course(wave_table(), &bad).is_none());
    }
}
