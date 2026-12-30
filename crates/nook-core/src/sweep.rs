//! 改數值馬上看（#1147）：負載、電阻、電晶體大小每一種組合，模擬機都先用 ngspice 算好跟範例放在一起；
//! 這裡只管現在撥到哪一格、上一格是哪個、差多少。電腦、手機同一份。
//! 只有一個電阻配一個電容、每一格都對得上的才能拖到中間的值（[`live`]）；其他的不補沒算的組合。

mod guess;
mod live;

pub use guess::Guess;

use std::collections::HashMap;

use serde::Deserialize;

use crate::api::lenient;
use crate::journey::or_default;
use crate::scope::{self, Load, Measure};

/// 範例的 `sweep`
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Spec {
    pub cell: String,
    pub vdd: f64,
    pub corner: String,
    pub temp_c: f64,
    /// 電路的種類：`astable` 是會自己跳的（555），量測表換一份；沒寫是邏輯閘、電阻電容那種
    pub kind: String,
    #[serde(deserialize_with = "lenient")]
    pub knobs: Vec<Knob>,
    #[serde(deserialize_with = "lenient")]
    pub runs: Vec<Run>,
    /// 量測表哪幾項有手算的公式
    #[serde(deserialize_with = "lenient")]
    pub hand: Vec<Formula>,
}

/// 手算用的公式：`key` 是量測的欄位名（`ripple_v`）
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Formula {
    pub key: String,
    pub formula: String,
    /// 出自哪裡：`尼曼第 2 章式 2.9`
    pub source: String,
}

/// 一組旋鈕的手算值，後端算好的
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Worked {
    pub v: Option<f64>,
    /// 代進去的樣子：`12÷(2×60×100×470µ)`
    pub with: String,
    /// 這一組（像壞掉的電路）的公式跟整課的不一樣時才有；整課那份的出處就不適用
    #[serde(deserialize_with = "crate::journey::or_default")]
    pub formula: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Knob {
    pub key: String,
    pub name: String,
    pub unit: String,
    pub values: Vec<f64>,
    /// 一開始在第幾格
    pub start: usize,
    /// 這個旋鈕是什麼、為什麼會變
    pub why: String,
    /// 每一格叫什麼（「哪裡壞了」：正常、D3 斷路…）：有就寫它，不寫數值
    pub labels: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Run {
    /// 每個旋鈕在第幾格
    pub at: Vec<usize>,
    /// 手算值；公式不適用的（壞掉那幾組）沒有那個 key
    #[serde(deserialize_with = "or_default")]
    pub hand: HashMap<String, Worked>,
    #[serde(flatten)]
    pub curve: Load,
    /// 電路圖動畫的資料（#1452）：只有電路課有
    pub anim: Option<crate::anim::Anim>,
}

impl Knob {
    /// 寫在畫面上的值：`5 fF`、`20 kΩ`
    pub fn text(&self, i: usize) -> String {
        if let Some(l) = self.labels.get(i) {
            return l.clone();
        }
        self.values.get(i).map_or("—".into(), |v| self.say(*v))
    }

    /// 任何一個值，三位有效數字
    fn say(&self, v: f64) -> String {
        let (v, unit) = match self.unit.as_str() {
            "Ω" if v >= 1000. => (v / 1000., "kΩ"),
            "fF" if v >= 1000. => (v / 1000., "pF"),
            u => (v, u),
        };
        let v = if self.values.contains(&v) {
            v
        } else {
            round3(v)
        };
        format!("{v} {unit}").trim_end().to_string()
    }
}

/// 三位有效數字
fn round3(v: f64) -> f64 {
    if v == 0. {
        return 0.;
    }
    let k = 10f64.powi(2 - v.abs().log10().floor() as i32);
    (v * k).round() / k
}

impl Spec {
    /// 旋鈕讀得懂、有曲線才給開（每次畫分頁列都會問，不逐點核）
    pub fn ok(&self) -> bool {
        let k = &self.knobs;
        !k.is_empty()
            && !self.runs.is_empty()
            // 頻率響應沒有電源可寫（舊 App 看到 vdd 會放一顆按了沒反應的鈕）
            && (self.kind == "ac" || self.vdd.is_finite() && self.vdd > 0.)
            && (k.iter())
                .all(|k| k.start < k.values.len() && k.values.iter().all(|v| v.is_finite()))
    }
}

impl Spec {
    /// 這個組合算過、曲線讀得懂
    pub fn has(&self, at: &[usize]) -> bool {
        (self.runs.iter()).any(|r| r.at == at && r.curve.sound())
    }
}

/// 量測表的一列
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: &'static str,
    pub name: &'static str,
    /// 怎麼量的
    pub how: &'static str,
    pub now: String,
    pub before: Option<String>,
    /// 手算的對照；沒有公式、公式不適用、答案蓋著時沒有
    pub hand: Option<Hand>,
}

/// 量測表一列的手算對照
#[derive(Clone, Debug, PartialEq)]
pub struct Hand {
    /// `手算 2.13 V，多 38%`
    pub say: String,
    /// 公式、代進去的數字、出處，一行一個
    pub how: Vec<String>,
}

/// 撥到哪：每個旋鈕在第幾格；拖到兩格中間的另外記值，曲線是 App 算的
#[derive(Clone, Debug, Default, PartialEq)]
struct Place {
    at: Vec<usize>,
    free: Vec<Option<f64>>,
    live: Option<Load>,
}

impl Place {
    fn start(spec: &Spec) -> Self {
        Self::grid(spec.knobs.iter().map(|k| k.start).collect())
    }

    fn grid(at: Vec<usize>) -> Self {
        Self {
            free: vec![None; at.len()],
            at,
            live: None,
        }
    }

    fn vals(&self, spec: &Spec) -> Vec<f64> {
        (spec.knobs.iter().enumerate())
            .map(|(k, x)| self.free[k].unwrap_or(x.values[self.at[k]]))
            .collect()
    }

    fn text(&self, spec: &Spec, k: usize) -> String {
        let x = &spec.knobs[k];
        self.free[k].map_or_else(|| x.text(self.at[k]), |v| x.say(v))
    }

    fn same(&self, o: &Self) -> bool {
        self.at == o.at && self.free == o.free
    }
}

/// 開著的一份：撥到哪、上一格、在猜的那條
#[derive(Clone, Debug)]
pub struct Sweep {
    spec: Spec,
    here: Place,
    /// 一開始、或題目擺好的那組：跟它不一樣就是他自己撥的
    home: Place,
    was: Option<Place>,
    rc: Option<live::Rc>,
    guess: Option<Guess>,
    /// 手還按著在拖：按下去那時的位置，放開才算換了一次
    held: Option<Place>,
}

impl Sweep {
    /// 旋鈕或曲線讀不懂的不給開
    pub fn new(mut spec: Spec) -> Option<Self> {
        spec.runs.retain(|r| r.curve.sound());
        spec.ok().then(|| Self {
            here: Place::start(&spec),
            home: Place::start(&spec),
            rc: live::Rc::of(&spec),
            spec,
            was: None,
            guess: None,
            held: None,
        })
    }

    pub fn spec(&self) -> &Spec {
        &self.spec
    }

    /// 量測表的列：key、名字、怎麼量的
    pub fn table(&self) -> &'static [(&'static str, &'static str, &'static str)] {
        scope::rows(&self.spec.kind)
    }

    /// 條件一行；電阻電容那種沒有元件、製程的就不寫
    pub fn setup(&self) -> String {
        let s = &self.spec;
        let corner = if s.corner.is_empty() {
            String::new()
        } else {
            format!("製程 {}", s.corner)
        };
        let all = [
            s.cell.clone(),
            if s.kind == "ac" {
                String::new()
            } else {
                format!("電源 {} V", s.vdd)
            },
            corner,
            format!("{} °C", s.temp_c),
        ];
        let some: Vec<String> = all.into_iter().filter(|x| !x.is_empty()).collect();
        some.join(" · ")
    }

    /// 第 k 個旋鈕在第幾格；拖在兩格中間時是比較近的那格
    pub fn at(&self, k: usize) -> usize {
        self.here.at.get(k).copied().unwrap_or(0)
    }

    /// 剛好停在這一格（中間的值哪一格都不算）
    pub fn on(&self, k: usize, i: usize) -> bool {
        self.at(k) == i && self.here.free.get(k).is_some_and(Option::is_none)
    }

    /// 旋鈕可以拖到中間的值
    pub fn smooth(&self) -> bool {
        self.rc.is_some()
    }

    /// 第 k 個旋鈕現在的值，寫在畫面上的
    pub fn text(&self, k: usize) -> String {
        if k < self.here.at.len() {
            self.here.text(&self.spec, k)
        } else {
            "—".into()
        }
    }

    /// 拉桿在哪（0–1）：值差很多倍，照倍數分
    pub fn slide(&self, k: usize) -> f64 {
        let v = &self.spec.knobs[k].values;
        let (a, b) = (v[0], v[v.len() - 1]);
        (self.here.vals(&self.spec)[k] / a).ln() / (b / a).ln()
    }

    fn curve(&self, at: &[usize]) -> Option<&Load> {
        (self.spec.runs.iter())
            .find(|r| r.at == at)
            .map(|r| &r.curve)
    }

    fn of<'a>(&'a self, p: &'a Place) -> Option<&'a Load> {
        if p.free.iter().any(Option::is_some) {
            return p.live.as_ref();
        }
        self.curve(&p.at)
    }

    /// 現在這一格的曲線；這個組合沒有算、還在猜是 None
    pub fn now(&self) -> Option<&Load> {
        (!self.covered()).then(|| self.of(&self.here)).flatten()
    }

    /// 現在這一格的動畫資料
    pub fn anim(&self) -> Option<&crate::anim::Anim> {
        (self.spec.runs.iter())
            .find(|r| r.at == self.here.at)
            .filter(|_| !self.covered())
            .and_then(|r| r.anim.as_ref())
    }

    /// 畫面打底用的曲線：蓋著的時候是上一格的，只拿它的輸入那條，輸出不畫（換我猜）
    pub fn base(&self) -> Option<&Load> {
        if self.covered() {
            self.before()
        } else {
            self.now()
        }
    }

    /// 上一格的曲線（留成淡線）
    pub fn before(&self) -> Option<&Load> {
        self.of(self.was.as_ref()?)
    }

    /// 要換地方了：現在這格留成上一格。沒算過的、還沒看過答案的不留
    fn leave(&mut self, from: Place) {
        if self.of(&from).is_some() && !self.covered() {
            self.was = Some(from);
        }
        if let Some(g) = self.guess.as_mut().filter(|g| g.shown) {
            *g = Guess::default();
        }
    }

    /// 撥一個旋鈕；沒動、沒那一格回 false
    pub fn set(&mut self, k: usize, i: usize) -> bool {
        let Some(knob) = self.spec.knobs.get(k) else {
            return false;
        };
        if i >= knob.values.len() || self.on(k, i) {
            return false;
        }
        self.held = None;
        self.leave(self.here.clone());
        (self.here.at[k], self.here.free[k]) = (i, None);
        self.fill();
        true
    }

    /// 拖拉桿到 `x`（0–1）；拖一路只算換一次，放開叫 [`Self::drop_knob`]。靠近有答案的那格就停在那格
    pub fn drag(&mut self, k: usize, x: f64) -> bool {
        if !self.smooth() || k >= self.spec.knobs.len() || !x.is_finite() {
            return false;
        }
        let v = &self.spec.knobs[k].values;
        let val = v[0] * (v[v.len() - 1] / v[0]).powf(x.clamp(0., 1.));
        let far = |a: &f64| (a / val).ln().abs();
        let i = (0..v.len())
            .min_by(|a, b| far(&v[*a]).total_cmp(&far(&v[*b])))
            .unwrap_or(0);
        let free = (far(&v[i]) > 0.03).then(|| round3(val));
        if self.here.at[k] == i && self.here.free[k] == free {
            return false;
        }
        if self.held.is_none() {
            self.held = Some(self.here.clone());
            self.leave(self.here.clone());
        }
        (self.here.at[k], self.here.free[k]) = (i, free);
        self.fill();
        true
    }

    pub fn drop_knob(&mut self) {
        self.held = None;
    }

    /// 停在中間的值：把那條曲線算出來
    fn fill(&mut self) {
        let free = self.here.free.iter().any(Option::is_some);
        self.here.live = free
            .then(|| {
                let like = self.spec.runs.first()?;
                let vals = self.here.vals(&self.spec);
                self.rc?.curve(&vals, &like.curve, self.spec.vdd)
            })
            .flatten();
    }

    /// 動手題：直接擺到 `at` 這一組，`from`（題目說的原本那組）留成淡線；題目沒說原本就不比，免得跟解說打架。沒算過的不動
    pub fn show(&mut self, from: Option<&[usize]>, at: Option<&[usize]>) {
        self.reset();
        self.guess = None;
        let from = from.filter(|a| self.spec.has(a));
        if let Some(from) = from {
            self.here = Place::grid(from.to_vec());
        }
        if let Some(at) = at.filter(|a| self.spec.has(a) && **a != self.here.at) {
            let was = std::mem::replace(&mut self.here, Place::grid(at.to_vec()));
            self.was = from.map(|_| was);
        }
        self.home = self.here.clone();
    }

    /// 回到一開始的樣子；在猜的從頭猜
    pub fn reset(&mut self) {
        self.here = Place::start(&self.spec);
        self.home = self.here.clone();
        (self.was, self.held) = (None, None);
        if let Some(g) = &mut self.guess {
            *g = Guess::default();
        }
    }

    pub fn moved(&self) -> bool {
        !self.here.same(&Place::start(&self.spec))
    }

    /// 他自己撥過、或猜著畫了線（只在記憶體裡）；題目擺的不算
    pub fn touched(&self) -> bool {
        !self.here.same(&self.home) || self.guess.as_ref().is_some_and(|g| !g.pts.is_empty())
    }

    // ---- 先猜再看 ----

    /// 開、關「先猜再看」；關掉就直接看到真的
    pub fn guessing(&mut self, on: bool) {
        self.guess = (on && self.frame().is_some()).then(Guess::default);
    }

    pub fn is_guessing(&self) -> bool {
        self.guess.is_some()
    }

    /// 這個範例猜得了：輸入有跳、輸出會跟著過一半
    pub fn can_guess(&self) -> bool {
        self.frame().is_some()
    }

    /// 新的曲線蓋著：撥過了、還沒按看答案
    pub fn covered(&self) -> bool {
        let moved = || self.was.as_ref().is_some_and(|w| !w.same(&self.here));
        self.guess.as_ref().is_some_and(|g| !g.shown) && moved()
    }

    /// 畫了兩點以上才看得到答案
    pub fn can_open(&self) -> bool {
        self.covered() && self.guess.as_ref().is_some_and(|g| g.pts.len() > 1)
    }

    pub fn open(&mut self) {
        if self.can_open() {
            self.guess.iter_mut().for_each(|g| g.shown = true);
        }
    }

    /// 在圖上點一下、或拖著畫：這一刻猜幾伏特
    pub fn draw(&mut self, t: f64, v: f64) -> bool {
        let Some((_, win, _)) = self.frame().filter(|_| self.covered()) else {
            return false;
        };
        if !(t.is_finite() && v.is_finite()) || t < win.0 || t > win.1 {
            return false;
        }
        let v = v.clamp(0., self.spec.vdd);
        if let Some(g) = &mut self.guess {
            g.put(t, v, (win.1 - win.0) / 60.);
        }
        true
    }

    /// 擦掉重畫
    pub fn wipe(&mut self) {
        if let Some(g) = self.guess.as_mut().filter(|g| !g.shown) {
            g.pts.clear();
        }
    }

    /// 猜的那條，給畫圖的；沒畫是空的
    pub fn drawn(&self) -> Vec<(f64, f64)> {
        let (Some(g), Some((edge, win, up))) = (&self.guess, self.frame()) else {
            return vec![];
        };
        g.line(win, edge, if up { 0. } else { self.spec.vdd })
    }

    /// 猜的時候看哪一段：輸入跳的那一刻、整段時間、輸出往上還是往下。
    /// 時間照「只動撥過的那個旋鈕」最慢的那格抓，看不出這次是哪格
    fn frame(&self) -> Option<(f64, (f64, f64), bool)> {
        // 整流是一直重複的波、頻率響應沒有時間，都沒有「跳一下」可以猜
        if self.sine() {
            return None;
        }
        let vdd = self.spec.vdd;
        let first = |l: &Load| {
            let sig = |i: bool| l.signals.iter().find(|s| s.input == i);
            let (a, y) = (sig(true)?, sig(false)?);
            let no = f64::NEG_INFINITY;
            let hit = |v: &[f64], up, from| live::cross(&l.t, v, vdd / 2., up, from);
            let edge = [hit(&a.v, true, no), hit(&a.v, false, no)];
            let edge = edge.into_iter().flatten().reduce(f64::min)?;
            let (up, down) = (hit(&y.v, true, edge), hit(&y.v, false, edge));
            let up = up.unwrap_or(f64::INFINITY) < down.unwrap_or(f64::INFINITY);
            let k = if up { 0.9 } else { 0.1 };
            let end = live::cross(&l.t, &y.v, vdd * k, up, edge)?;
            Some((edge, end, up))
        };
        let base = self.was.as_ref().unwrap_or(&self.here);
        let turned: Vec<bool> = (0..self.here.at.len())
            .map(|k| self.here.at[k] != base.at[k] || self.here.free[k] != base.free[k])
            .collect();
        let any = turned.contains(&true);
        let near = |r: &&Run| {
            let same = |k: usize| any && turned[k] || r.at[k] == self.here.at[k];
            r.at.len() == turned.len() && (0..turned.len()).all(same)
        };
        let (edge, _, up) = first(self.of(base).or_else(|| self.curve(&base.at))?)?;
        let ends = (self.spec.runs.iter().filter(near)).filter_map(|r| Some(first(&r.curve)?.1));
        let span = ends.reduce(f64::max)? - edge;
        (span > 0.).then_some((edge, (edge - span * 0.08, edge + span * 1.1), up))
    }

    /// 兩條線一起看的時間：長的那條看得完
    pub fn range(&self) -> Option<(f64, f64)> {
        let all = [self.now(), self.before()].into_iter().flatten();
        all.filter_map(Load::range)
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// 畫面看哪一段：選了量測就放大到量的那段（兩條線的都放得下），沒選、沒量到的看整段
    pub fn win(&self, key: Option<&str>) -> Option<(f64, f64)> {
        if self.is_guessing() {
            return self.frame().map(|f| f.1);
        }
        let all = self.range()?;
        let marks = [self.now(), self.before()].into_iter().flatten();
        let m = key.and_then(|k| {
            (marks.filter_map(|l| l.span(k))).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        });
        Some(m.map_or(all, |(a, b)| scope::around(a, b, all)))
    }

    /// 題目在講的那一項（後端的 `sweep_row`，`rise_ps` 這種）；沒寫、沒量到的照剛打開那樣挑
    pub fn pick(&self, row: &str) -> Option<&'static str> {
        let row = scope::row_key(row);
        let l = self.now()?;
        (self.table().iter().map(|r| r.0))
            .find(|k| *k == row && l.measure.get(k).is_some())
            .or_else(|| self.first())
    }

    /// 剛打開先放大到最早發生的那一項：整段裡看不出差多少
    pub fn first(&self) -> Option<&'static str> {
        // 整流、頻率響應先看整段；要看哪一項自己點那一列
        if self.sine() {
            return None;
        }
        let l = self.now()?;
        let mark = |k: &'static str| Some((k, l.mark(k)?.t0));
        (self.table().iter().filter_map(|r| mark(r.0)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|m| m.0)
    }

    /// 穩態的正弦（整流、頻率響應）：不是看一次切換有多快
    fn sine(&self) -> bool {
        matches!(self.spec.kind.as_str(), "rectifier" | "ac")
    }

    /// 點量測表的一列會不會把曲線放大到量的那段（頻率響應只會亮起來）
    pub fn zooms(&self) -> bool {
        self.spec.kind != "ac"
    }

    /// 「問 Natasha 為什麼」送的那句
    pub fn ask(&self, pick: Option<&str>) -> String {
        let how = "先用生活裡的比喻講，再說電路裡真的發生什麼事，最後說設計晶片的人會怎麼處理。";
        match (self.turned(), self.now()) {
            (Some(_), Some(_)) => format!("我撥了{}。為什麼會這樣？{how}", self.say(pick)),
            _ if self.spec.kind == "rectifier" => {
                format!("這幾個旋鈕各會讓輸出的漣波和二極體電流怎麼變？{how}")
            }
            _ if self.spec.kind == "ac" => {
                format!("這幾個旋鈕各會讓截止頻率和低頻的增益怎麼變？{how}")
            }
            _ => format!("這幾個旋鈕各會讓電路怎麼變快變慢？{how}"),
        }
    }

    /// 變了什麼：`負載 5 fF → 20 fF`
    fn turned(&self) -> Option<String> {
        let (s, was) = (&self.spec, self.was.as_ref()?);
        let v: Vec<String> = (s.knobs.iter().enumerate())
            .map(|(i, k)| (k, was.text(s, i), self.here.text(s, i)))
            .filter(|(_, a, b)| a != b)
            .map(|(k, a, b)| format!("{} {a} → {b}", k.name))
            .collect();
        (!v.is_empty()).then(|| v.join("、"))
    }

    /// 量測表的一列：現在、上一格；兩格都沒量到的列不寫
    pub fn rows(&self) -> Vec<Row> {
        let (now, was) = (self.now(), self.before());
        let text = |l: Option<&Load>, k| l.map(|l| l.measure.text(k)).filter(|s| s != "—");
        (self.table().iter())
            .filter_map(|&(key, name, how)| {
                let (a, before) = (text(now, key), text(was, key));
                // 整流、頻率響應壞掉的那幾組量不到的項目後端就不給：現在這格沒有，整列不寫
                let listed = a.is_some() || (before.is_some() && !self.sine());
                listed.then(|| Row {
                    key,
                    name,
                    how,
                    now: a.unwrap_or(if self.covered() { "？" } else { "—" }.into()),
                    before,
                    hand: self.hand(key),
                })
            })
            .collect()
    }

    /// 現在這格的手算值：差幾成是跟模擬量到的比
    fn hand(&self, key: &str) -> Option<Hand> {
        let mine = |k: &str| k.trim_end_matches("_v").trim_end_matches("_a") == key;
        let sim = self.now()?.measure.get(key)?;
        // 停在兩格中間的沒有手算值
        if self.here.live.is_some() {
            return None;
        }
        let run = (self.spec.runs.iter()).find(|r| r.at == self.here.at)?;
        let (_, w) = run.hand.iter().find(|(k, _)| mine(k))?;
        let v = w.v.filter(|v| v.is_finite())?;
        let f = self.spec.hand.iter().find(|f| mine(&f.key))?;
        let off = match (v / sim - 1.) * 100. {
            p if !p.is_finite() => String::new(),
            p if p.abs() < 0.5 => "，跟模擬一樣".into(),
            p if p > 0. => format!("，多 {p:.0}%"),
            p => format!("，少 {:.0}%", -p),
        };
        let (formula, source) = match w.formula.trim() {
            "" => (f.formula.as_str(), f.source.trim()),
            own => (own, ""),
        };
        let how = [
            formula.to_owned(),
            match w.with.trim() {
                "" => String::new(),
                with => format!("＝ {with} ＝ {}", Measure::say(key, v)),
            },
            match source {
                "" => String::new(),
                s => format!("出處：{s}"),
            },
        ];
        Some(Hand {
            say: format!("手算 {}{off}", Measure::say(key, v)),
            how: how.into_iter().filter(|s| !s.trim().is_empty()).collect(),
        })
    }

    /// 差多少寫成一句：講放大的那一項，沒選就講差最多倍的；沒撥過寫怎麼玩
    pub fn say(&self, pick: Option<&str>) -> String {
        if let Some(g) = &self.guess {
            let Some(turned) = self.turned() else {
                return "先撥一個旋鈕；新的曲線先蓋著，換你猜".into();
            };
            if !g.shown {
                return match g.pts.len() {
                    0 => format!("{turned}：你猜曲線會怎麼變？在圖上點幾下，或直接畫一條"),
                    1 => "再多點幾下，畫完整一點".into(),
                    _ => "畫好了就看答案，還可以再改".into(),
                };
            }
            if let (Some(l), Some((edge, _, up))) = (self.of(&self.here), self.frame()) {
                return Guess::judge(&self.drawn(), l, self.spec.vdd, edge, up);
            }
        }
        if self.now().is_none() {
            return "這個組合沒有算，換一格看看".into();
        }
        let Some(turned) = self.turned() else {
            return "撥旋鈕，曲線會馬上變；上一條留成淡線給你比".into();
        };
        let (Some(a), Some(b)) = (self.before(), self.now()) else {
            return turned;
        };
        // 整流、頻率響應沒有快慢：講點著的那一項（沒點講漣波／截止頻率）從多少變多少
        if self.sine() {
            let main = if self.spec.kind == "ac" {
                "f3db"
            } else {
                "ripple"
            };
            let key = pick.unwrap_or(main);
            let has = |l: &Load| l.measure.get(key).is_some();
            let row = (self.table().iter()).find(|r| r.0 == key && has(a) && has(b));
            return match row {
                Some((k, name, _)) => format!(
                    "{turned}：{name}從 {} 變 {}",
                    a.measure.text(k),
                    b.measure.text(k)
                ),
                None => turned,
            };
        }
        let best = (self.table().iter())
            .filter(|(k, ..)| Measure::slow_key(k))
            .filter_map(|(k, name, _)| {
                let (x, y) = (a.measure.get(k)?, b.measure.get(k)?);
                (x > 0. && y > 0.).then(|| ((y / x).ln().abs(), *k, *name, y / x))
            })
            .max_by(|p, q| {
                ((Some(p.1) == pick).cmp(&(Some(q.1) == pick))).then(p.0.total_cmp(&q.0))
            });
        match best {
            None => turned,
            Some((d, ..)) if d < 0.01 => format!("{turned}：快慢幾乎沒變"),
            Some((d, k, name, r)) => format!(
                "{turned}：{name}從 {} 變 {}，{}",
                a.measure.text(k),
                b.measure.text(k),
                match (r > 1., d < 0.18) {
                    // 差不到兩成寫幾倍會變「1.0 倍」，改寫百分比
                    (true, true) => format!("慢了 {:.0}%", (r - 1.) * 100.),
                    (true, _) => format!("慢了 {r:.1} 倍"),
                    (_, true) => format!("快了 {:.0}%", (1. / r - 1.) * 100.),
                    _ => format!("快了 {:.1} 倍", 1. / r),
                }
            ),
        }
    }

    /// 這條曲線哪來的，寫在畫面上
    pub fn from(&self) -> &'static str {
        if self.here.live.is_some() {
            "中間的值是 App 用充放電的式子算的，式子跟每一格 ngspice 的答案都對過"
        } else if self.spec.kind == "astable" {
            "這一格是模擬機用 555 的簡化行為模型先算好的，不是用公式估的"
        } else {
            "這一格是 ngspice 先算好的，不是用公式估的"
        }
    }

    /// 給 Natasha 的：條件、每個旋鈕撥到哪、現在和上一格的量測
    pub fn tell(&self, max: usize) -> String {
        let s = &self.spec;
        let mut out = format!("改數值馬上看（{}）：{}\n", self.from(), self.setup());
        let place = |p: &Place| -> String {
            let v: Vec<String> = (s.knobs.iter().enumerate())
                .map(|(i, k)| format!("{} {}", k.name, p.text(s, i)))
                .collect();
            v.join("、")
        };
        let list = |l: &Load| -> String {
            let v: Vec<String> = (self.table().iter())
                .filter(|(k, ..)| l.measure.get(k).is_some())
                .map(|(k, name, _)| format!("{name} {}", l.measure.text(k)))
                .collect();
            v.join("、")
        };
        out += &format!("他現在撥到：{}\n", place(&self.here));
        if self.covered() {
            out += "他在玩「先猜再看」，新的曲線還蓋著：不要說出答案或數字，只幫他想會變快還是變慢、為什麼\n";
        }
        if self.guess.as_ref().is_some_and(|g| g.shown) {
            out += &format!("他先猜了一條，看過答案了：{}\n", self.say(None));
        }
        out += &match self.now() {
            Some(l) => format!("量到：{}\n", list(l)),
            None if self.covered() => String::new(),
            None => "這個組合沒有算\n".into(),
        };
        if let (Some(w), Some(l)) = (&self.was, self.before()) {
            out += &format!("上一格是：{}\n量到：{}\n", place(w), list(l));
        }
        out.chars().take(max).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(at: [usize; 2], fall: f64, end: f64) -> serde_json::Value {
        json!({"at": at, "t": [0, end],
               "signals": [{"name": "A", "input": true, "v": [0, 1.8]},
                           {"name": "Y", "input": false, "v": [1.8, 0]}],
               "measure": {"delay_fall_ps": fall, "fall_ps": 20, "vmax": 1.8},
               "marks": []})
    }

    fn sweep() -> Sweep {
        let v = json!({
            "cell": "inv", "vdd": 1.8, "corner": "tt", "temp_c": 27,
            "knobs": [
                {"key": "load_ff", "name": "負載", "unit": "fF", "values": [1, 5, 20], "start": 1},
                {"key": "r_ohm", "name": "走線電阻", "unit": "Ω", "values": [0, 5000], "start": 0}
            ],
            "runs": [run([0, 0], 20., 1.), run([1, 0], 30., 1.), run([2, 0], 90., 2.),
                     run([2, 1], 90.1, 2.), {"at": [0, 1], "t": [0, 0], "signals": []}, {"at": "x"}]
        });
        Sweep::new(serde_json::from_value(v).unwrap()).unwrap()
    }

    // mutation：撥了不記上一格 → 淡線沒有；倍數寫反 → 「快了」
    #[test]
    fn 撥一格_跟上一格比() {
        let mut s = sweep();
        assert!(s.before().is_none() && !s.moved());
        assert!(!s.set(0, 1), "沒動不算");
        assert!(!s.set(0, 3) && !s.set(9, 0));
        assert!(!s.touched() && s.set(0, 2) && s.moved() && s.touched());
        assert_eq!(s.range(), Some((0., 2.)));
        assert_eq!(
            s.say(None),
            "負載 5 fF → 20 fF：往下的延遲從 30.0 ps 變 90.0 ps，慢了 3.0 倍"
        );
        assert!(s
            .ask(None)
            .starts_with("我撥了負載 5 fF → 20 fF：往下的延遲"));
        assert!(s.set(0, 0));
        assert!(s.say(None).ends_with("快了 4.5 倍"), "{}", s.say(None));
        let r = s.rows();
        assert_eq!(r.len(), 3, "沒量到的列不寫");
        assert_eq!(
            (r[0].now.as_str(), r[0].before.as_deref()),
            ("20.0 ps", Some("90.0 ps"))
        );
        s.reset();
        assert!(!s.moved() && !s.touched() && s.before().is_none());
    }

    // mutation：不留一開始那組 → 答完看不出差在哪；沒算過的照擺 → 整張空的
    #[test]
    fn 答完擺到那一組_原本的留成淡線() {
        let mut s = sweep();
        s.set(0, 0);
        s.show(None, Some(&[2, 0]));
        assert_eq!((s.at(0), s.at(1)), (2, 0));
        assert!(s.moved() && !s.touched(), "題目擺的不算他撥的");
        assert!(s.before().is_none(), "題目沒說原本是哪組：不拿一開始的來比");
        s.show(Some(&[2, 0]), Some(&[1, 0]));
        assert!(
            s.say(None).starts_with("負載 20 fF → 5 fF："),
            "照題目說的原本比"
        );
        s.show(Some(&[2, 0]), None);
        assert!(s.at(0) == 2 && s.before().is_none(), "還沒答：擺在原本那組");
        s.show(Some(&[9]), Some(&[0, 1]));
        assert!(!s.moved() && s.before().is_none(), "沒算過的不擺");
        assert_eq!(s.pick("fall_ps"), Some("fall"), "題目講哪一項就看哪一項");
        assert_eq!((s.pick(""), s.pick("rise_ps")), (s.first(), s.first()));
    }

    #[test]
    fn 沒算的組合說清楚_不留成上一格() {
        let mut s = sweep();
        assert!(s.set(1, 1));
        assert!(s.now().is_none() && s.say(None).contains("沒有算"));
        assert!(s.set(0, 2), "從沒算的那格再撥");
        assert_eq!(
            s.say(None),
            "負載 5 fF → 20 fF、走線電阻 0 Ω → 5 kΩ：往下的延遲從 30.0 ps 變 90.1 ps，慢了 3.0 倍"
        );
        assert!(s.set(1, 0));
        assert!(s.say(None).ends_with("快慢幾乎沒變"));
        // 差一點點寫百分比，不寫「1.0 倍」
        for (from, to, want) in [
            (14.8, 15.5, "慢了 5%"),
            (15.5, 14.8, "快了 5%"),
            (10., 12., "慢了 1.2 倍"),
        ] {
            let mut s = sweep();
            for (i, ps) in [(1, from), (2, to)] {
                let r = json!({"at": [i, 0], "t": [0, 1], "signals": [], "measure": {"delay_fall_ps": ps}});
                let l: Load = serde_json::from_value(r).unwrap();
                let old = s.spec.runs.iter_mut().find(|r| r.at == [i, 0]).unwrap();
                old.curve.measure = l.measure;
            }
            assert!(s.set(0, 2));
            assert!(s.say(None).ends_with(want), "{}", s.say(None));
        }
    }

    // mutation：只看現在這條的那段 → 上一條比較慢的那段跑出畫面
    #[test]
    fn 放大到兩條都看得到() {
        let mut s = sweep();
        assert_eq!((s.first(), s.win(Some("fall"))), (None, Some((0., 1.))));
        for (r, t1) in s.spec.runs.iter_mut().zip([0.2, 0.3, 0.9, 0.9]) {
            r.curve.marks = vec![scope::Mark {
                kind: "fall".into(),
                t0: 0.1,
                t1,
                ..Default::default()
            }];
        }
        assert_eq!(s.first(), Some("fall"));
        s.set(0, 2);
        s.set(0, 0);
        let (a, b) = s.win(Some("fall")).unwrap();
        assert!(a <= 0.1 && (0.9..=2.).contains(&b), "{a} {b}");
        assert_eq!(s.win(None), Some((0., 2.)));
    }

    /// PR 6902 的 555（會自己跳，kind astable，36 格，最長 23 ms）
    fn t555() -> Sweep {
        let s = include_str!("../tests/data/timer-555.json");
        Sweep::new(serde_json::from_str(s).unwrap()).unwrap()
    }

    // mutation：kind 沒讀 → 表是延遲、上升那份，一列都沒有；頻率算成越大越慢 → 「快了」寫成「慢了」
    #[test]
    fn 會自己跳的_量測換一份表() {
        let mut s = t555();
        assert_eq!(s.spec.runs.len(), 36);
        assert!(
            !s.can_guess() && !s.smooth(),
            "沒有輸入、不是電阻配 fF 電容：不猜、不拖"
        );
        assert!(s.from().contains("行為模型"));
        assert!(s.setup().starts_with("timer555"));
        let r = s.rows();
        let names: Vec<&str> = r.iter().map(|r| r.name).collect();
        assert_eq!(
            names,
            [
                "頻率",
                "週期",
                "1 的時間",
                "0 的時間",
                "1 占幾成",
                "第一段 1",
                "電容最高",
                "電容最低"
            ]
        );
        let now: Vec<&str> = r.iter().map(|r| r.now.as_str()).collect();
        assert_eq!(
            now,
            ["6.8 kHz", "147 µs", "76.2 µs", "70.9 µs", "51.8%", "121 µs", "3.33 V", "1.67 V"]
        );
        assert_eq!(s.pick("freq_hz"), Some("freq"), "題目的 sweep_row 去掉單位");
        assert_eq!(s.pick("duty_pct"), Some("duty"));
        let (a, b) = s.win(Some("period")).unwrap();
        assert!(
            a < 191728.6 && b > 338850.3 && b - a < 455800.,
            "看一個 1 加一個 0：{a} {b}"
        );
        assert!(s.set(2, 2));
        assert_eq!(
            s.say(Some("period")),
            "電容 10 nF → 100 nF：週期從 147 µs 變 1.47 ms，慢了 10.0 倍"
        );
        assert!(s.tell(9999).contains("頻率 680 Hz"));
        s.show(None, Some(&[2, 3, 2]));
        assert_eq!(s.range().map(|r| r.1), Some(2.285e7));
        assert_eq!(scope::time(2.285e7), "22.9 ms");
        assert_eq!(scope::time(1500.), "1.5 µs");
    }

    /// 正式站那份（ngspice 算的 16 格）
    fn rc() -> Sweep {
        let s = include_str!("../tests/data/rc-charge.json");
        Sweep::new(serde_json::from_str(s).unwrap()).unwrap()
    }

    // mutation：τ 少一個 0、輸入當成一下子跳 → 跟 ngspice 對不上，整個不給拖
    #[test]
    fn 拖到中間的值_跟模擬機的答案對得上() {
        let s = rc();
        assert!(s.smooth());
        for r in &s.spec.runs {
            let vals = Place::grid(r.at.clone()).vals(&s.spec);
            let l = (s.rc.unwrap())
                .curve(&vals, &s.spec.runs[0].curve, 1.8)
                .unwrap();
            assert!(l.sound());
            for (k, ..) in scope::ROWS {
                let (a, b) = (l.measure.get(k).unwrap(), r.curve.measure.get(k).unwrap());
                assert!(
                    (a - b).abs() <= (b * 0.01).max(0.2),
                    "{:?} {k} {a} {b}",
                    r.at
                );
            }
        }
        let mut bad = s.spec.clone();
        bad.runs[7].curve.signals[1].v[20] += 0.1;
        assert!(!Sweep::new(bad).unwrap().smooth(), "差一格就不開");
        let mut s = sweep();
        assert!(!s.smooth() && !s.drag(0, 0.5));
    }

    // mutation：拖一路每動一下都記上一格 → 淡線一直跟著跑
    #[test]
    fn 拖拉桿_淡線留在按下去那格() {
        let mut s = rc();
        assert_eq!(
            (s.text(0), s.slide(0).max(0.69) < 0.71),
            ("5 kΩ".into(), true)
        );
        assert!(s.drag(0, 0.8) && s.drag(0, 0.85) && s.drag(0, 0.9));
        assert_eq!(s.text(0), "7.94 kΩ");
        assert!(!s.on(0, 3) && s.moved() && s.before() == s.curve(&[2, 2]));
        assert!(
            s.say(None).starts_with("電阻 5 kΩ → 7.94 kΩ："),
            "{}",
            s.say(None)
        );
        assert!(s.from().starts_with("中間的值"));
        s.drop_knob();
        assert!(s.set(1, 3), "電阻留在中間，電容撥一格");
        assert!(s.now().is_some() && s.on(1, 3) && s.text(0) == "7.94 kΩ");
        assert!(s.before().is_some_and(|b| b.load_ff == 50.));
        assert!(s.drag(0, 1.0) && s.on(0, 3), "拖到底就是那格");
        assert!(s.from().starts_with("這一格是 ngspice"));
        assert_eq!(s.now(), s.curve(&[3, 3]));
    }

    // mutation：蓋著時量測、曲線、給 Natasha 的先露出來 → 不用猜了
    #[test]
    fn 先猜再看_猜之前什麼都不露() {
        let mut s = rc();
        s.guessing(true);
        assert!(!s.covered() && s.say(None).starts_with("先撥一個旋鈕"));
        assert!(!s.draw(0.5, 1.), "還沒撥沒東西好猜");
        assert!(s.set(0, 3));
        assert!(s.covered() && s.now().is_none() && s.before().is_some());
        assert!(s.rows().iter().all(|r| r.now == "？" && r.before.is_some()));
        let t = s.tell(9999);
        assert!(
            t.contains("不要說出答案") && !t.contains("這個組合沒有算"),
            "{t}"
        );
        assert!(!t.contains("346.8"), "答案不能給：{t}");
        assert!(!s.can_open());
        let win = s.win(Some("rise")).unwrap();
        assert!(s.draw(0.4, 0.5) && s.draw(0.571, 0.9) && s.draw(1.4, 1.7));
        assert!(!s.draw(win.1 + 1., 1.));
        assert!(s.set(1, 1), "還沒看就再撥：上一格還是看過的那格");
        assert!(s.before() == s.curve(&[2, 2]));
        s.set(1, 2);
        s.open();
        assert!(s.now().is_some() && !s.covered());
        assert!(
            s.say(None).starts_with("到一半：你猜 346 ps，真的 347 ps"),
            "{}",
            s.say(None)
        );
        assert!(
            s.set(0, 0) && s.covered() && s.drawn().is_empty(),
            "再撥就是下一題"
        );
        s.guessing(false);
        assert!(s.now().is_some());
    }

    #[test]
    fn 猜得準不準講得對() {
        let mut s = rc();
        s.guessing(true);
        s.set(0, 3);
        s.draw(0.3, 1.0);
        s.draw(0.6, 1.8);
        s.open();
        assert!(s.say(None).contains("比你想的慢"), "{}", s.say(None));
        s.set(0, 2);
        s.draw(0.5, 0.2);
        s.draw(1.0, 0.4);
        s.open();
        assert!(
            s.say(None).starts_with("你畫的沒有過一半"),
            "{}",
            s.say(None)
        );
    }

    #[test]
    fn 讀不懂的不開() {
        let ok = sweep().spec;
        for f in [
            |s: &mut Spec| s.knobs.clear(),
            |s: &mut Spec| s.runs.clear(),
            |s: &mut Spec| s.vdd = 0.,
            |s: &mut Spec| s.knobs[0].start = 3,
        ] {
            let mut s = ok.clone();
            f(&mut s);
            assert!(Sweep::new(s).is_none());
        }
        assert_eq!(sweep().spec.runs.len(), 4, "壞的曲線拿掉");
    }

    #[test]
    fn 量測表帶手算的對照() {
        let run = |c: usize, sim: f64, hand: serde_json::Value| {
            serde_json::json!({"at": [c], "t": [0., 1.], "hand": hand,
                "signals": [{"name": "vS", "input": true, "v": [0., 1.]}, {"name": "vO", "v": [0., 1.]}],
                "measure": {"ripple_v": sim, "vavg_v": 11.}})
        };
        let spec: Spec = serde_json::from_value(serde_json::json!({
            "vdd": 13.4, "kind": "rectifier",
            "knobs": [{"key": "c", "values": [1., 2., 3., 4.], "start": 0}],
            "hand": [{"key": "ripple_v", "formula": "Vr ＝ VM ÷ (2×f×R×C)", "source": "尼曼式 2.9"}],
            "runs": [
                run(0, 1.537, serde_json::json!({"ripple_v": {"v": 2.128, "with": "12÷(2×60×100×470µ)"}})),
                run(1, 2., serde_json::json!({"ripple_v": {"v": 1.999, "with": ""}})),
                run(2, 2., serde_json::Value::Null),
                run(3, 3.1, serde_json::json!({"ripple_v": {"v": 4.255, "with": "12÷(60×100×470µ)", "formula": "Vr ＝ VM ÷ (f×R×C)"}})),
            ],
        }))
        .unwrap();
        let mut s = Sweep::new(spec).unwrap();
        let hand = |s: &Sweep, k| s.rows().into_iter().find(|r| r.key == k).unwrap().hand;
        let h = hand(&s, "ripple").unwrap();
        assert_eq!(h.say, "手算 2.13 V，多 38%");
        assert_eq!(
            h.how,
            [
                "Vr ＝ VM ÷ (2×f×R×C)",
                "＝ 12÷(2×60×100×470µ) ＝ 2.13 V",
                "出處：尼曼式 2.9"
            ]
        );
        assert_eq!(hand(&s, "vavg"), None, "沒有公式的");
        s.set(0, 1);
        let h = hand(&s, "ripple").unwrap();
        assert_eq!(
            (h.say.as_str(), h.how.len()),
            ("手算 2.00 V，跟模擬一樣", 2)
        );
        s.set(0, 2);
        assert_eq!(hand(&s, "ripple"), None, "這組公式不適用");
        s.set(0, 3);
        let how = hand(&s, "ripple").unwrap().how;
        assert_eq!(
            how,
            ["Vr ＝ VM ÷ (f×R×C)", "＝ 12÷(60×100×470µ) ＝ 4.25 V"],
            "這一組自己的公式"
        );
    }

    #[test]
    fn 給_natasha_的() {
        let mut s = sweep();
        s.set(0, 2);
        let t = s.tell(9999);
        assert!(t.contains("他現在撥到：負載 20 fF、走線電阻 0 Ω"), "{t}");
        assert!(t.contains("上一格是：負載 5 fF") && t.contains("往下的延遲 30.0 ps"));
        assert_eq!(s.tell(5).chars().count(), 5);
        assert_eq!(s.setup(), "inv · 電源 1.8 V · 製程 tt · 27 °C");
        (s.spec.cell, s.spec.corner) = Default::default();
        assert_eq!(s.setup(), "電源 1.8 V · 27 °C");
    }
}
