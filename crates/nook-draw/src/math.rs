//! 數學課的互動圖（#1210）：算式、圖、旋鈕清單、旁邊的數字和字都在這裡，電腦和手機同一份。
//! App 只把旋鈕畫成滑桿／選單，把手指和滑鼠接進 `down`／`drag`／`up`／`set`。
//! 座標是圖自己的左上角起、CSS 像素；輸出 qt-chart 的 Prim。
use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};
use serde_json::{json, Value};

use crate::wave::{css, mix, WaveColors};

mod adam;
mod arch;
mod batch;
mod bigram;
mod bits;
mod budget;
mod cache;
mod chain;
mod clos;
mod confuse;
mod crc;
mod deriv;
mod descent;
mod dpo;
mod dram;
mod energy;
mod entropy;
mod eval;
mod expo;
mod eye;
mod faults;
mod gelu;
mod grad;
mod graph;
mod incast;
mod inference;
mod inflight;
mod latency;
mod line;
mod load;
mod loglog;
mod loops;
mod lora;
mod losses;
mod lowrank;
mod mask;
mod matmul;
mod mixdown;
mod noise;
mod ofdm;
mod passrate;
mod pll;
mod process;
mod ring;
mod sample;
mod scale;
mod sched;
mod shape;
mod shmoo;
mod softmax;
mod sweep;
mod system;
mod systolic;
mod tile;
mod transform;
mod wafer;
mod winrate;
mod xbar;
mod xent;
pub use inference::roof_chart;

/// 一段的旋鈕和旁邊的字
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub knobs: Vec<Knob>,
    pub lines: Vec<Line>,
}

/// 撥了也不變的對照數字：放在拉桿和式子下面，用字排（選得到、複製得了）
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub title: String,
    pub cols: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Knob {
    /// 對數的由這裡換算：`v` 是指數，`text` 是換算好要顯示的字
    Slide {
        key: String,
        label: String,
        lo: f64,
        hi: f64,
        step: f64,
        v: f64,
        text: String,
    },
    Pick {
        key: String,
        label: String,
        options: Vec<String>,
        at: usize,
    },
    Press {
        key: String,
        label: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub label: String,
    pub value: String,
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Good,
    Bad,
}

/// 一課一份，含撥過的狀態
#[derive(Clone, Debug, PartialEq)]
pub struct Math {
    kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Vector(Vector),
    Matmul(matmul::Matmul),
    Transform(transform::Transform),
    Shape(shape::Shape),
    Deriv(deriv::Deriv),
    Softmax(softmax::Softmax),
    Xent(xent::Xent),
    Bigram(bigram::Bigram),
    Grad(grad::Grad),
    Descent(descent::Descent),
    Graph(graph::Graph),
    Sample(sample::Sample),
    Gelu(gelu::Gelu),
    Load(load::Load),
    Losses(losses::Losses),
    Batch(batch::Batch),
    Entropy(entropy::Entropy),
    Sched(sched::Sched),
    Adam(adam::Adam),
    Dpo(dpo::Dpo),
    KvCache(inference::KvCache),
    Quant(inference::Quant),
    Roof(inference::Roof),
    Tile(tile::Tile),
    Systolic(systolic::Systolic),
    Line50(line::Line50),
    Xbar(Box<xbar::Xbar>),
    Latency(latency::Latency),
    Passrate(passrate::Passrate),
    Lowrank(lowrank::Lowrank),
    Winrate(winrate::Winrate),
    Mask(mask::Mask),
    Lora(lora::Lora),
    Confuse(confuse::Confuse),
    Norm(arch::Norm),
    Rope(arch::Rope),
    Glu(arch::Glu),
    Gqa(arch::Gqa),
    Budget(budget::Budget),
    Bits(bits::Bits),
    Loglog(loglog::Loglog),
    Scale(scale::Scale),
    Sweep(sweep::Sweep),
    Eval(eval::Eval),
    Noise(noise::Noise),
    Expo(expo::Expo),
    Loops(loops::Loops),
    Pll(pll::Pll),
    Dram(dram::Dram),
    Eye(eye::Eyes),
    Ring(ring::Ring),
    Chain(chain::Chain),
    System(system::System),
    Ofdm(ofdm::Ofdm),
    Cache(cache::Cache),
    Mixdown(mixdown::Mixdown),
    Incast(incast::Incast),
    Faults(faults::Faults),
    Shmoo(shmoo::Shmoo),
    Clos(clos::Clos),
    Wafer(wafer::Wafer),
    Energy(energy::Energy),
    Inflight(inflight::Inflight),
    Crc(crc::Crc),
    Process(process::Process),
    // 放堆上：不然 math 的 Kind 整個被它撐大
    Ablate(Box<arch::Ablate>),
}

/// 每一種互動都要會的事；說明見 `Math` 的同名函式
trait Panel {
    fn parts(&self) -> Vec<Part>;
    fn height(&self, part: usize, w: f64) -> f64;
    fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim>;
    fn table(&self) -> Option<Table> {
        None
    }
    fn tap(&mut self, _part: usize, _w: f64, _x: f64, _y: f64) {}
    fn down(&mut self, _part: usize, _w: f64, _x: f64, _y: f64) -> bool {
        false
    }
    fn drag(&mut self, _part: usize, _w: f64, _x: f64, _y: f64) {}
    fn up(&mut self) {}
    /// true＝正在播：畫面隔一下送一次 `set("tick")`，播完自己變 false
    fn playing(&self) -> bool {
        false
    }
    fn set(&mut self, key: &str, v: f64);
    fn save(&self) -> Value;
    fn load(&mut self, v: &Value);
    fn seen(&self) -> Vec<String>;
}

impl Math {
    /// 不認得、資料不夠 → None（App 照舊只顯示字）
    pub fn new(kind: &str, params: &Value) -> Option<Math> {
        let kind = match kind {
            "vector" => Kind::Vector(Vector::new(params)?),
            "matmul" => Kind::Matmul(matmul::Matmul::new()),
            "transform" => Kind::Transform(transform::Transform::new(params)?),
            "shape" => Kind::Shape(shape::Shape::new()),
            "deriv" => Kind::Deriv(deriv::Deriv::new()),
            "softmax" => Kind::Softmax(softmax::Softmax::new(params)?),
            "xent" => Kind::Xent(xent::Xent::new(params)?),
            "bigram" => Kind::Bigram(bigram::Bigram::new(params)?),
            "grad" => Kind::Grad(grad::Grad::new()),
            "descent" => Kind::Descent(descent::Descent::new()),
            "graph" => Kind::Graph(graph::Graph::new()),
            "sample" => Kind::Sample(sample::Sample::new()),
            "gelu" => Kind::Gelu(gelu::Gelu::new(params)),
            "load" => Kind::Load(load::Load::new()),
            "losses" => Kind::Losses(losses::Losses::new(params)?),
            "batch" => Kind::Batch(batch::Batch::new()),
            "entropy" => Kind::Entropy(entropy::Entropy::new()),
            "sched" => Kind::Sched(sched::Sched::new()),
            "adam" => Kind::Adam(adam::Adam::new()),
            "confuse" => Kind::Confuse(confuse::Confuse::new(params)?),
            "lora" => Kind::Lora(lora::Lora::new()),
            "mask" => Kind::Mask(mask::Mask::new()),
            "winrate" => Kind::Winrate(winrate::Winrate::new()),
            "lowrank" => Kind::Lowrank(lowrank::Lowrank::new(params)?),
            "passrate" => Kind::Passrate(passrate::Passrate::new(params)?),
            "dpo" => Kind::Dpo(dpo::Dpo::new(params)?),
            "kvcache" => Kind::KvCache(inference::KvCache::new(params)?),
            "quant" => Kind::Quant(inference::Quant::new(params)?),
            "roof" => Kind::Roof(inference::Roof::new(params)?),
            "tile" => Kind::Tile(tile::Tile::new(params)?),
            "systolic" => Kind::Systolic(systolic::Systolic::new(params)),
            "line" => Kind::Line50(line::Line50::new(params)),
            "xbar" => Kind::Xbar(Box::new(xbar::Xbar::new(params))),
            "latency" => Kind::Latency(latency::Latency::new(params)?),
            "norm" => Kind::Norm(arch::Norm::new(params)),
            "rope" => Kind::Rope(arch::Rope::new(params)),
            "glu" => Kind::Glu(arch::Glu::new(params)),
            "gqa" => Kind::Gqa(arch::Gqa::new(params)),
            "ablate" => Kind::Ablate(Box::new(arch::Ablate::new(params)?)),
            "budget" => Kind::Budget(budget::Budget::new(params)),
            "bits" => Kind::Bits(bits::Bits::new()),
            "loglog" => Kind::Loglog(loglog::Loglog::new(params)),
            "scale" => Kind::Scale(scale::Scale::new(params)?),
            "splitdoc" | "maskmean" | "strideeval" => Kind::Eval(eval::Eval::new(kind, params)?),
            "sweep" => Kind::Sweep(sweep::Sweep::new(params)?),
            "noise" => Kind::Noise(noise::Noise::new(params)),
            "process" => Kind::Process(process::Process::new(params)),
            "expo" => Kind::Expo(expo::Expo::new(params)),
            "loops" => Kind::Loops(loops::Loops::new(params)),
            "pll" => Kind::Pll(pll::Pll::new(params)),
            "dram" => Kind::Dram(dram::Dram::new(params)),
            "eye" => Kind::Eye(eye::Eyes::new(params)),
            "ring" => Kind::Ring(ring::Ring::new(params)),
            "chain" => Kind::Chain(chain::Chain::new(params)),
            "crc" => Kind::Crc(crc::Crc::new(params)),
            "system" => Kind::System(system::System::new(params)),
            "ofdm" => Kind::Ofdm(ofdm::Ofdm::new(params)),
            "cache" => Kind::Cache(cache::Cache::new(params)),
            "mixdown" => Kind::Mixdown(mixdown::Mixdown::new(params)),
            "incast" => Kind::Incast(incast::Incast::new(params)),
            "faults" => Kind::Faults(faults::Faults::new(params)),
            "shmoo" => Kind::Shmoo(shmoo::Shmoo::new(params)),
            "clos" => Kind::Clos(clos::Clos::new(params)),
            "wafer" => Kind::Wafer(wafer::Wafer::new(params)),
            "energy" => Kind::Energy(energy::Energy::new(params)),
            "inflight" => Kind::Inflight(inflight::Inflight::new(params)),
            _ => return None,
        };
        Some(Math { kind })
    }

    fn panel(&self) -> &dyn Panel {
        match &self.kind {
            Kind::Vector(p) => p,
            Kind::Matmul(p) => p,
            Kind::Transform(p) => p,
            Kind::Shape(p) => p,
            Kind::Deriv(p) => p,
            Kind::Softmax(p) => p,
            Kind::Xent(p) => p,
            Kind::Bigram(p) => p,
            Kind::Grad(p) => p,
            Kind::Descent(p) => p,
            Kind::Graph(p) => p,
            Kind::Sample(p) => p,
            Kind::Gelu(p) => p,
            Kind::Load(p) => p,
            Kind::Losses(p) => p,
            Kind::Batch(p) => p,
            Kind::Entropy(p) => p,
            Kind::Sched(p) => p,
            Kind::Adam(p) => p,
            Kind::Dpo(p) => p,
            Kind::KvCache(p) => p,
            Kind::Quant(p) => p,
            Kind::Roof(p) => p,
            Kind::Tile(p) => p,
            Kind::Systolic(p) => p,
            Kind::Line50(p) => p,
            Kind::Xbar(p) => p.as_ref(),
            Kind::Latency(p) => p,
            Kind::Passrate(p) => p,
            Kind::Lowrank(p) => p,
            Kind::Winrate(p) => p,
            Kind::Mask(p) => p,
            Kind::Lora(p) => p,
            Kind::Confuse(p) => p,
            Kind::Norm(p) => p,
            Kind::Rope(p) => p,
            Kind::Glu(p) => p,
            Kind::Gqa(p) => p,
            Kind::Budget(p) => p,
            Kind::Bits(p) => p,
            Kind::Loglog(p) => p,
            Kind::Scale(p) => p,
            Kind::Sweep(p) => p,
            Kind::Eval(p) => p,
            Kind::Noise(p) => p,
            Kind::Process(p) => p,
            Kind::Expo(p) => p,
            Kind::Loops(p) => p,
            Kind::Pll(p) => p,
            Kind::Dram(p) => p,
            Kind::Eye(p) => p,
            Kind::Ring(p) => p,
            Kind::Chain(p) => p,
            Kind::System(p) => p,
            Kind::Ofdm(p) => p,
            Kind::Cache(p) => p,
            Kind::Mixdown(p) => p,
            Kind::Incast(p) => p,
            Kind::Faults(p) => p,
            Kind::Shmoo(p) => p,
            Kind::Clos(p) => p,
            Kind::Wafer(p) => p,
            Kind::Energy(p) => p,
            Kind::Inflight(p) => p,
            Kind::Crc(p) => p,
            Kind::Ablate(p) => p.as_ref(),
        }
    }

    fn panel_mut(&mut self) -> &mut dyn Panel {
        match &mut self.kind {
            Kind::Vector(p) => p,
            Kind::Matmul(p) => p,
            Kind::Transform(p) => p,
            Kind::Shape(p) => p,
            Kind::Deriv(p) => p,
            Kind::Softmax(p) => p,
            Kind::Xent(p) => p,
            Kind::Bigram(p) => p,
            Kind::Grad(p) => p,
            Kind::Descent(p) => p,
            Kind::Graph(p) => p,
            Kind::Sample(p) => p,
            Kind::Gelu(p) => p,
            Kind::Load(p) => p,
            Kind::Losses(p) => p,
            Kind::Batch(p) => p,
            Kind::Entropy(p) => p,
            Kind::Sched(p) => p,
            Kind::Adam(p) => p,
            Kind::Dpo(p) => p,
            Kind::KvCache(p) => p,
            Kind::Quant(p) => p,
            Kind::Roof(p) => p,
            Kind::Tile(p) => p,
            Kind::Systolic(p) => p,
            Kind::Line50(p) => p,
            Kind::Xbar(p) => p.as_mut(),
            Kind::Latency(p) => p,
            Kind::Passrate(p) => p,
            Kind::Lowrank(p) => p,
            Kind::Winrate(p) => p,
            Kind::Mask(p) => p,
            Kind::Lora(p) => p,
            Kind::Confuse(p) => p,
            Kind::Norm(p) => p,
            Kind::Rope(p) => p,
            Kind::Glu(p) => p,
            Kind::Gqa(p) => p,
            Kind::Budget(p) => p,
            Kind::Bits(p) => p,
            Kind::Loglog(p) => p,
            Kind::Scale(p) => p,
            Kind::Sweep(p) => p,
            Kind::Eval(p) => p,
            Kind::Noise(p) => p,
            Kind::Process(p) => p,
            Kind::Expo(p) => p,
            Kind::Loops(p) => p,
            Kind::Pll(p) => p,
            Kind::Dram(p) => p,
            Kind::Eye(p) => p,
            Kind::Ring(p) => p,
            Kind::Chain(p) => p,
            Kind::System(p) => p,
            Kind::Ofdm(p) => p,
            Kind::Cache(p) => p,
            Kind::Mixdown(p) => p,
            Kind::Incast(p) => p,
            Kind::Faults(p) => p,
            Kind::Shmoo(p) => p,
            Kind::Clos(p) => p,
            Kind::Wafer(p) => p,
            Kind::Energy(p) => p,
            Kind::Inflight(p) => p,
            Kind::Crc(p) => p,
            Kind::Ablate(p) => p.as_mut(),
        }
    }

    /// 一段一個，順序同 params.steps
    pub fn parts(&self) -> Vec<Part> {
        let parts = self.panel().parts();
        // 參數順序寫反也編得過（預算圖的層數顯示成 48）：測試和測試版每次畫都核一次
        #[cfg(debug_assertions)]
        for k in parts.iter().flat_map(|p| &p.knobs) {
            if let Knob::Slide {
                key,
                lo,
                hi,
                v,
                step,
                ..
            } = k
            {
                let ok = lo <= hi && *v >= lo - step && *v <= hi + step && *step > 0.;
                assert!(ok, "滑桿 {key} 的值不在範圍裡：{lo}–{hi}，現在 {v}");
            }
        }
        parts
    }

    pub fn height(&self, part: usize, w: f64) -> f64 {
        self.panel().height(part, w)
    }

    pub fn table(&self) -> Option<Table> {
        self.panel().table()
    }

    pub fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        self.panel().prims(part, w, c, m)
    }

    /// 點一下（按下去沒拖就放開），例如選矩陣的一格；跟拖分開，手指從格子上開始捲頁面才捲得動
    pub fn tap(&mut self, part: usize, w: f64, x: f64, y: f64) {
        self.panel_mut().tap(part, w, x, y)
    }

    /// true＝抓到可以拖的東西，頁面不要跟著捲
    pub fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        self.panel_mut().down(part, w, x, y)
    }

    pub fn drag(&mut self, part: usize, w: f64, x: f64, y: f64) {
        self.panel_mut().drag(part, w, x, y)
    }

    pub fn up(&mut self) {
        self.panel_mut().up()
    }

    pub fn playing(&self) -> bool {
        self.panel().playing()
    }

    /// 滑桿、選第幾個、按鈕都走這支；超出範圍夾住
    pub fn set(&mut self, key: &str, v: f64) {
        if v.is_finite() {
            self.panel_mut().set(key, v)
        }
    }

    /// 關掉再開要在
    pub fn save(&self) -> Value {
        self.panel().save()
    }

    /// 壞的、舊的當沒有
    pub fn load(&mut self, v: &Value) {
        self.panel_mut().load(v)
    }

    /// 給 Natasha：現在撥成什麼、算出什麼，一行一件
    pub fn seen(&self) -> Vec<String> {
        self.panel().seen()
    }
}

// ───── 共用 ─────

/// 抓得到的半徑（44×44 的點）
const GRAB: f64 = 22.0;
const FONT: f64 = 13.0;

/// 最多 `d` 位小數，尾巴的 0 去掉；不寫 -0；五位以上有千分位
fn num(v: f64, d: usize) -> String {
    let mut s = format!("{v:.d$}");
    if s.contains('.') {
        s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
    }
    if s == "-0" {
        s = "0".into();
    }
    let from = usize::from(s.starts_with('-'));
    let to = s.find('.').unwrap_or(s.len());
    if to - from > 4 {
        if let Ok(n) = s[from..to].parse::<u64>() {
            s.replace_range(from..to, &commas(n));
        }
    }
    s
}

/// 千分位：個數、步數、參數量都用這個，跟課文一樣
fn commas(v: impl TryInto<u64>) -> String {
    let s = v.try_into().unwrap_or(u64::MAX).to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn line(label: &str, value: impl Into<String>, tone: Tone) -> Line {
    Line {
        label: label.into(),
        value: value.into(),
        tone,
    }
}

fn text(out: &mut Vec<Prim>, s: impl Into<String>, x: f64, y: f64, color: u32, align: TextAlign) {
    out.push(Prim::Text {
        text: s.into(),
        x,
        y,
        font: make_font(FONT, "sans-serif", None),
        color: css(color),
        align,
        baseline: TextBaseline::Middle,
    });
}

fn segment(out: &mut Vec<Prim>, a: (f64, f64), b: (f64, f64), color: u32, width: f64, dash: bool) {
    out.push(Prim::Stroke {
        path: vec![PathOp::MoveTo(a.0, a.1), PathOp::LineTo(b.0, b.1)],
        color: css(color),
        width,
        dash: if dash { vec![5.0, 4.0] } else { Vec::new() },
        cap: LineCap::Round,
    });
}

/// 一列長條：字在左邊、長條同一條起點、數值接在尾端。`label_w` 是字那欄的寬，`frac` 0..=1
#[allow(clippy::too_many_arguments)]
fn meter(
    out: &mut Vec<Prim>,
    m: &dyn TextMeasurer,
    w: f64,
    y: f64,
    label: &str,
    value: &str,
    frac: f64,
    (label_color, bar_color, value_color): (u32, u32, u32),
    label_w: f64,
) {
    let x = 10.0 + label_w;
    let room = m.measure(value, &make_font(FONT, "sans-serif", None)).width;
    let len = (w - x - room - 16.0).max(0.0) * frac.clamp(0.0, 1.0);
    text(out, label, 10.0, y, label_color, TextAlign::Left);
    if len > 0.0 {
        fill(out, x, y - 6.0, len.max(1.0), 12.0, bar_color);
    }
    let gap = if len > 0.0 { 6.0 } else { 0.0 };
    text(out, value, x + len + gap, y, value_color, TextAlign::Left);
}

fn fill(out: &mut Vec<Prim>, x: f64, y: f64, w: f64, h: f64, color: u32) {
    out.push(Prim::Rect {
        x,
        y,
        w,
        h,
        color: css(color),
    });
}

fn frame(out: &mut Vec<Prim>, x: f64, y: f64, w: f64, h: f64, color: u32) {
    frame_w(out, x, y, w, h, color, 1.0);
}

fn frame_w(out: &mut Vec<Prim>, x: f64, y: f64, w: f64, h: f64, color: u32, width: f64) {
    out.push(Prim::Stroke {
        path: vec![PathOp::RoundRect(x, y, w, h, [3.0; 4]), PathOp::Close],
        color: css(color),
        width,
        dash: Vec::new(),
        cap: LineCap::Butt,
    });
}

fn dot_at(out: &mut Vec<Prim>, x: f64, y: f64, r: f64, color: u32) {
    out.push(Prim::Fill {
        path: vec![
            PathOp::MoveTo(x + r, y),
            PathOp::Arc(x, y, r, 0.0, std::f64::consts::TAU, false),
            PathOp::Close,
        ],
        color: css(color),
    });
}

/// 字放在 (x, at)；跟放過的字（左, 中線, 寬）疊到就上下找最近的空位
fn place(taken: &mut Vec<(f64, f64, f64)>, x: f64, at: f64, w: f64, lo: f64, hi: f64) -> f64 {
    let at = at.clamp(lo, hi.max(lo));
    let free = |y: f64| {
        (lo..=hi).contains(&y)
            && !taken
                .iter()
                .any(|&(tx, ty, tw)| x < tx + tw && tx < x + w && (y - ty).abs() < 15.0)
    };
    let y = [0.0, -1.0, 1.0, -2.0, 2.0, -3.0, 3.0]
        .iter()
        .map(|k| at + k * 15.0)
        .find(|&y| free(y))
        .unwrap_or(at);
    taken.push((x, y, w));
    y
}

/// 箭頭：線加三角形頭；長度 0 就畫一個點
fn arrow(
    out: &mut Vec<Prim>,
    from: (f64, f64),
    to: (f64, f64),
    color: u32,
    width: f64,
    dash: bool,
) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len = dx.hypot(dy);
    if len < 1.0 {
        dot_at(out, to.0, to.1, 4.0, color);
        return;
    }
    let (ux, uy) = (dx / len, dy / len);
    let head = len.min(11.0);
    let base = (to.0 - ux * head, to.1 - uy * head);
    segment(out, from, base, color, width, dash);
    out.push(Prim::Fill {
        path: vec![
            PathOp::MoveTo(to.0, to.1),
            PathOp::LineTo(base.0 - uy * head * 0.55, base.1 + ux * head * 0.55),
            PathOp::LineTo(base.0 + uy * head * 0.55, base.1 - ux * head * 0.55),
            PathOp::Close,
        ],
        color: css(color),
    });
}

/// 正方形座標平面：原點在中間，四邊到 ±ext
struct Plane {
    cx: f64,
    cy: f64,
    unit: f64,
    ext: f64,
}

impl Plane {
    fn new(w: f64, h: f64, ext: f64) -> Plane {
        Plane {
            cx: w / 2.0,
            cy: h / 2.0,
            unit: (w.min(h) / 2.0 - 16.0).max(1.0) / ext,
            ext,
        }
    }

    fn at(&self, p: [f64; 2]) -> (f64, f64) {
        (self.cx + p[0] * self.unit, self.cy - p[1] * self.unit)
    }

    fn back(&self, x: f64, y: f64) -> [f64; 2] {
        [(x - self.cx) / self.unit, (self.cy - y) / self.unit]
    }

    fn grid(&self, out: &mut Vec<Prim>, c: &WaveColors) {
        let step = (self.ext / 6.0).ceil().max(1.0);
        let n = (self.ext / step).floor() as i32;
        let faint = mix(c.c.bg, c.c.line, 0.7);
        for i in -n..=n {
            let v = f64::from(i) * step;
            let color = if i == 0 { c.c.muted } else { faint };
            segment(
                out,
                self.at([v, -self.ext]),
                self.at([v, self.ext]),
                color,
                1.0,
                false,
            );
            segment(
                out,
                self.at([-self.ext, v]),
                self.at([self.ext, v]),
                color,
                1.0,
                false,
            );
        }
        // 只標最外面那一格，看得出比例
        let edge = f64::from(n) * step;
        let (x, y) = self.at([edge, 0.0]);
        text(out, num(edge, 0), x, y + 10.0, c.c.muted, TextAlign::Center);
        let (x, y) = self.at([0.0, edge]);
        text(out, num(edge, 0), x - 5.0, y, c.c.muted, TextAlign::Right);
    }
}

/// 離 (x, y) 最近、抓得到的那一點
fn near(pts: &[(f64, f64)], x: f64, y: f64) -> Option<usize> {
    pts.iter()
        .enumerate()
        .map(|(i, p)| (i, (p.0 - x).hypot(p.1 - y)))
        .filter(|p| p.1 <= GRAB)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|p| p.0)
}

// ───── vector ─────

/// 箭頭尖端最遠拖到這裡
const REACH: f64 = 6.0;
/// 拖的時候吸到半格，拖得出垂直和零向量
const SNAP: f64 = 0.5;
const ROW: f64 = 26.0;
const HEAD: f64 = 24.0;

#[derive(Clone, Debug, PartialEq)]
struct Vector {
    a: [f64; 2],
    b: [f64; 2],
    /// 「只拉長 a」的指數：倍數是 10 的幾次方
    stretch: f64,
    words: Vec<(String, Vec<f64>)>,
    /// 字嵌入壓成 2D 的位置（不減平均：原點不動，方向才有意義）
    flat: Vec<[f64; 2]>,
    query: usize,
    by_cos: bool,
    grab: Option<usize>,
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// 餘弦；有一邊長度 0 → None
fn cos(a: &[f64], b: &[f64]) -> Option<f64> {
    let len = dot(a, a).sqrt() * dot(b, b).sqrt();
    (len > 0.0).then(|| (dot(a, b) / len).clamp(-1.0, 1.0))
}

fn degrees(a: [f64; 2], b: [f64; 2]) -> Option<f64> {
    cos(&a, &b)?;
    let cross = a[0] * b[1] - a[1] * b[0];
    Some(cross.abs().atan2(dot(&a, &b)).to_degrees())
}

/// 前兩個主方向（冪迭代，起點固定，每次算的結果一樣）
fn flatten(words: &[(String, Vec<f64>)]) -> Vec<[f64; 2]> {
    let n = words[0].1.len();
    let mut axes: Vec<Vec<f64>> = Vec::new();
    for k in 0..2 {
        let mut v: Vec<f64> = (0..n)
            .map(|i| if k == 1 && i % 2 == 1 { -1.0 } else { 1.0 })
            .collect();
        for _ in 0..200 {
            let mut next = vec![0.0; n];
            for (_, w) in words {
                let s = dot(w, &v);
                next.iter_mut().zip(w).for_each(|(o, x)| *o += s * x);
            }
            for axis in &axes {
                let s = dot(&next, axis);
                next.iter_mut().zip(axis).for_each(|(o, x)| *o -= s * x);
            }
            let len = dot(&next, &next).sqrt();
            if len < 1e-9 {
                next = vec![0.0; n];
                v = next;
                break;
            }
            v = next.into_iter().map(|x| x / len).collect();
        }
        if v.iter().sum::<f64>() < 0.0 {
            v.iter_mut().for_each(|x| *x = -*x);
        }
        axes.push(v);
    }
    words
        .iter()
        .map(|(_, w)| [dot(w, &axes[0]), dot(w, &axes[1])])
        .collect()
}

fn pair(v: &Value) -> Option<[f64; 2]> {
    match v.as_array()?.as_slice() {
        [x, y] => {
            let (x, y) = (x.as_f64()?, y.as_f64()?);
            (x.is_finite() && y.is_finite())
                .then(|| [x.clamp(-REACH, REACH), y.clamp(-REACH, REACH)])
        }
        _ => None,
    }
}

impl Vector {
    fn new(params: &Value) -> Option<Vector> {
        let words = params["words"]
            .as_array()?
            .iter()
            .map(|w| {
                let v = w["v"]
                    .as_array()?
                    .iter()
                    .map(|x| x.as_f64().filter(|x| x.abs() <= 1e6))
                    .collect::<Option<Vec<_>>>()?;
                Some((w["w"].as_str()?.to_string(), v))
            })
            .collect::<Option<Vec<_>>>()?;
        let n = words.first()?.1.len();
        if !(2..=12).contains(&words.len()) || n < 2 || words.iter().any(|w| w.1.len() != n) {
            return None;
        }
        let flat = flatten(&words);
        Some(Vector {
            a: [3.0, 4.0],
            b: [4.0, 3.0],
            stretch: 0.0,
            words,
            flat,
            query: 0,
            by_cos: false,
            grab: None,
        })
    }

    fn factor(&self) -> f64 {
        10f64.powf(self.stretch)
    }

    fn stretched(&self) -> [f64; 2] {
        let k = self.factor();
        [self.a[0] * k, self.a[1] * k]
    }

    /// 其他字照分數由高到低；餘弦算不出來的排最後
    fn ranking(&self) -> Vec<(usize, Option<f64>)> {
        let q = &self.words[self.query].1;
        let mut r: Vec<(usize, Option<f64>)> = (0..self.words.len())
            .filter(|&i| i != self.query)
            .map(|i| {
                let v = &self.words[i].1;
                let s = if self.by_cos {
                    cos(q, v)
                } else {
                    Some(dot(q, v))
                };
                (i, s)
            })
            .collect();
        let key = |s: Option<f64>| s.unwrap_or(f64::NEG_INFINITY);
        r.sort_by(|x, y| key(y.1).total_cmp(&key(x.1)));
        r
    }

    fn score(&self, s: Option<f64>) -> String {
        match s {
            Some(s) => num(s, if self.by_cos { 3 } else { 2 }),
            None => "無法算".into(),
        }
    }

    /// `k` 倍的 a 跟 b。點積是先算再乘：垂直拉長後還是剛好 0，不留浮點誤差
    fn measures(&self, k: f64) -> Vec<Line> {
        let a = [self.a[0] * k, self.a[1] * k];
        let d = dot(&self.a, &self.b) * k;
        let right = d == 0.0 && cos(&a, &self.b).is_some();
        let undefined = || line("", "無法算（零向量）", Tone::Bad);
        let angle = match degrees(a, self.b) {
            Some(t) => line("夾角", format!("{}°", num(t, 2)), Tone::Plain),
            None => Line {
                label: "夾角".into(),
                ..undefined()
            },
        };
        let cosine = match cos(&a, &self.b) {
            Some(c) => line("餘弦", num(c, 3), Tone::Plain),
            None => Line {
                label: "餘弦".into(),
                ..undefined()
            },
        };
        vec![
            line("‖a‖", num(a[0].hypot(a[1]), 2), Tone::Plain),
            line("‖b‖", num(self.b[0].hypot(self.b[1]), 2), Tone::Plain),
            if right {
                line("點積 a·b", "0（垂直）", Tone::Good)
            } else {
                line("點積 a·b", num(d, 2), Tone::Plain)
            },
            angle,
            cosine,
        ]
    }

    fn map_h(w: f64) -> f64 {
        (w * 0.75).min(280.0)
    }

    fn plane(&self, part: usize, w: f64) -> Plane {
        let ext = if part == 1 {
            let a = self.stretched();
            [a[0], a[1], self.b[0], self.b[1]]
                .iter()
                .fold(REACH, |m, v| m.max((v.abs() * 1.1).ceil()))
        } else {
            REACH
        };
        Plane::new(w, self.height(part, w), ext)
    }

    /// 字嵌入圖上每個字的像素位置，和原點
    fn map(&self, w: f64) -> (Vec<(f64, f64)>, (f64, f64)) {
        let (mut lo, mut hi) = ([0.0f64; 2], [0.0f64; 2]);
        for p in &self.flat {
            for i in 0..2 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let h = Self::map_h(w);
        // 右邊多留一點給字
        let (pw, ph) = ((w - 60.0).max(1.0), (h - 40.0).max(1.0));
        // 兩軸同一個比例，圖上的角度才不會歪
        let unit = (pw / (hi[0] - lo[0]).max(1e-9)).min(ph / (hi[1] - lo[1]).max(1e-9));
        let ox = 20.0 + (pw - (hi[0] - lo[0]) * unit) / 2.0 - lo[0] * unit;
        let oy = 20.0 + (ph - (hi[1] - lo[1]) * unit) / 2.0 + hi[1] * unit;
        let pts = self
            .flat
            .iter()
            .map(|p| (ox + p[0] * unit, oy - p[1] * unit))
            .collect();
        (pts, (ox, oy))
    }

    fn draw_plane(
        &self,
        part: usize,
        w: f64,
        c: &WaveColors,
        m: &dyn TextMeasurer,
        out: &mut Vec<Prim>,
    ) {
        let p = self.plane(part, w);
        p.grid(out, c);
        let origin = p.at([0.0, 0.0]);
        let a = if part == 1 { self.stretched() } else { self.a };
        let (ca, cb) = (c.c.accent, c.z);
        arrow(out, origin, p.at(self.b), cb, 3.0, false);
        arrow(out, origin, p.at(a), ca, 3.0, false);
        // 原本的 a 畫在最上面，拉長後才看得到
        if part == 1 {
            arrow(out, origin, p.at(self.a), c.c.fg, 1.5, true);
        }
        // 垂直：原點畫直角記號
        if dot(&self.a, &self.b) == 0.0 && cos(&a, &self.b).is_some() {
            let side = 14.0;
            let dir = |v: [f64; 2]| {
                let l = v[0].hypot(v[1]);
                (v[0] / l * side, -v[1] / l * side)
            };
            let (u, v) = (dir(a), dir(self.b));
            out.push(Prim::Stroke {
                path: vec![
                    PathOp::MoveTo(origin.0 + u.0, origin.1 + u.1),
                    PathOp::LineTo(origin.0 + u.0 + v.0, origin.1 + u.1 + v.1),
                    PathOp::LineTo(origin.0 + v.0, origin.1 + v.1),
                ],
                color: css(c.c.fg),
                width: 1.5,
                dash: Vec::new(),
                cap: LineCap::Butt,
            });
        }
        let h = self.height(part, w);
        let name_a = if part == 1 {
            format!("a×{}", num(self.factor(), 2))
        } else {
            "a".into()
        };
        for (v, name, color) in [(a, name_a, ca), (self.b, "b".to_string(), cb)] {
            let (x, y) = p.at(v);
            if part == 0 {
                // 拖得到的提示圈
                out.push(Prim::Stroke {
                    path: vec![
                        PathOp::MoveTo(x + 9.0, y),
                        PathOp::Arc(x, y, 9.0, 0.0, std::f64::consts::TAU, false),
                        PathOp::Close,
                    ],
                    color: css(color),
                    width: 1.5,
                    dash: Vec::new(),
                    cap: LineCap::Butt,
                });
            }
            let label = format!("{name} ({}, {})", num(v[0], 1), num(v[1], 1));
            // 字往外側放（不壓在箭身上）；a 在尖端上面、b 在下面，兩支靠很近也分得開
            let dy = if name == "b" { 14.0 } else { -16.0 };
            let tw = m
                .measure(&label, &make_font(FONT, "sans-serif", None))
                .width;
            let left = if v[0] >= 0.0 { x } else { x - tw };
            let left = left.min(w - tw - 4.0).max(4.0);
            let y = (y + dy).clamp(9.0, h - 9.0);
            text(out, label, left, y, color, TextAlign::Left);
        }
    }

    fn draw_words(&self, w: f64, c: &WaveColors, m: &dyn TextMeasurer, out: &mut Vec<Prim>) {
        let (pts, origin) = self.map(w);
        let h = Self::map_h(w);
        segment(
            out,
            (4.0, origin.1),
            (w - 4.0, origin.1),
            c.c.line,
            1.0,
            false,
        );
        segment(
            out,
            (origin.0, 4.0),
            (origin.0, h - 4.0),
            c.c.line,
            1.0,
            false,
        );
        let font = make_font(FONT, "sans-serif", None);
        // 查詢的箭頭最後畫（在最上面）、字先占位置
        let mut order: Vec<usize> = (0..pts.len()).filter(|&i| i != self.query).collect();
        order.insert(0, self.query);
        let mut taken = Vec::new();
        for &i in order.iter().rev() {
            let (color, width) = if i == self.query {
                (c.c.accent, 3.0)
            } else {
                (c.c.muted, 1.5)
            };
            arrow(out, origin, pts[i], color, width, false);
        }
        for &i in &order {
            let name = if i == self.query {
                format!("查：{}", self.words[i].0)
            } else {
                self.words[i].0.clone()
            };
            let tw = m.measure(&name, &font).width;
            let x = (pts[i].0 + 5.0).min(w - tw - 2.0).max(2.0);
            let y = place(&mut taken, x, pts[i].1, tw, 9.0, h - 9.0);
            let color = if i == self.query { c.c.accent } else { c.c.fg };
            text(out, name, x, y, color, TextAlign::Left);
        }
        // 排名表
        let top = h + HEAD / 2.0;
        let title = format!(
            "跟「{}」{}排（{} 維算的）",
            self.words[self.query].0,
            if self.by_cos {
                "照餘弦"
            } else {
                "照點積"
            },
            self.words[0].1.len()
        );
        text(out, title, 4.0, top, c.c.muted, TextAlign::Left);
        let rank = self.ranking();
        let max = rank
            .iter()
            .filter_map(|r| r.1)
            .fold(0.0f64, |m, v| m.max(v.abs()));
        let (left, right) = (52.0, w - 62.0);
        for (n, &(i, s)) in rank.iter().enumerate() {
            let y = h + HEAD + ROW * n as f64 + ROW / 2.0;
            let name = format!("{}. {}", n + 1, self.words[i].0);
            text(out, name, 4.0, y, c.c.fg, TextAlign::Left);
            if let Some(s) = s.filter(|_| max > 0.0) {
                out.push(Prim::Rect {
                    x: left,
                    y: y - 7.0,
                    w: ((right - left) * s.abs() / max).max(1.0),
                    h: 14.0,
                    color: css(mix(c.c.bg, if s < 0.0 { c.x } else { c.c.accent }, 0.7)),
                });
            }
            text(out, self.score(s), w - 4.0, y, c.c.fg, TextAlign::Right);
        }
    }
}

impl Panel for Vector {
    fn parts(&self) -> Vec<Part> {
        let names: Vec<String> = self.words.iter().map(|w| w.0.clone()).collect();
        let first = self
            .ranking()
            .first()
            .map(|&(i, s)| format!("{}（{}）", self.words[i].0, self.score(s)));
        vec![
            Part {
                knobs: Vec::new(),
                lines: self.measures(1.0),
            },
            Part {
                knobs: vec![Knob::Slide {
                    key: "stretch".into(),
                    label: "只拉長 a".into(),
                    lo: -1.0,
                    hi: 1.0,
                    step: 0.05,
                    v: self.stretch,
                    text: format!("×{}", num(self.factor(), 2)),
                }],
                lines: self.measures(self.factor()),
            },
            Part {
                knobs: vec![
                    Knob::Pick {
                        key: "query".into(),
                        label: "查詢".into(),
                        options: names,
                        at: self.query,
                    },
                    Knob::Pick {
                        key: "by".into(),
                        label: "排法".into(),
                        options: vec!["照點積".into(), "照餘弦".into()],
                        at: usize::from(self.by_cos),
                    },
                ],
                lines: vec![line("第一名", first.unwrap_or_default(), Tone::Plain)],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 => w.min(380.0),
            1 => w.min(320.0),
            2 => Self::map_h(w) + HEAD + ROW * (self.words.len() - 1) as f64 + 6.0,
            _ => 0.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 | 1 => self.draw_plane(part, w, c, m, &mut out),
            2 => self.draw_words(w, c, m, &mut out),
            _ => {}
        }
        out
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, y: f64) {
        if part != 2 {
            return;
        }
        if let Some(i) = near(&self.map(w).0, x, y) {
            self.query = i;
        }
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        if part != 0 {
            return false;
        }
        let p = self.plane(0, w);
        self.grab = near(&[p.at(self.a), p.at(self.b)], x, y);
        self.grab.is_some()
    }

    fn drag(&mut self, part: usize, w: f64, x: f64, y: f64) {
        let Some(i) = self
            .grab
            .filter(|_| part == 0 && x.is_finite() && y.is_finite())
        else {
            return;
        };
        let v = self
            .plane(0, w)
            .back(x, y)
            .map(|v| ((v / SNAP).round() * SNAP).clamp(-REACH, REACH));
        if i == 0 {
            self.a = v;
        } else {
            self.b = v;
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "stretch" => self.stretch = v.clamp(-1.0, 1.0),
            "query" => self.query = (v.max(0.0) as usize).min(self.words.len() - 1),
            "by" => self.by_cos = v >= 0.5,
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "a": self.a,
            "b": self.b,
            "stretch": self.stretch,
            "query": self.query,
            "by": u8::from(self.by_cos),
        })
    }

    fn load(&mut self, v: &Value) {
        if let Some(a) = pair(&v["a"]) {
            self.a = a;
        }
        if let Some(b) = pair(&v["b"]) {
            self.b = b;
        }
        for key in ["stretch", "query", "by"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        let say = |k: f64| {
            self.measures(k)
                .iter()
                .map(|l| format!("{} {}", l.label, l.value))
                .collect::<Vec<_>>()
                .join("、")
        };
        let at = |v: [f64; 2]| format!("({}, {})", num(v[0], 2), num(v[1], 2));
        let rank: Vec<String> = self
            .ranking()
            .into_iter()
            .map(|(i, s)| format!("{} {}", self.words[i].0, self.score(s)))
            .collect();
        vec![
            format!("箭頭 a={}、b={}：{}", at(self.a), at(self.b), say(1.0)),
            format!(
                "只拉長 a ×{}：{}",
                num(self.factor(), 2),
                say(self.factor())
            ),
            format!(
                "查「{}」{}排：{}",
                self.words[self.query].0,
                if self.by_cos {
                    "照餘弦"
                } else {
                    "照點積"
                },
                rank.join("、")
            ),
        ]
    }

    fn up(&mut self) {
        self.grab = None;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    /// 畫面上（旋鈕、旁邊、圖裡）和給 Natasha 的字：一串數字超過 `max` 位沒有千分位的
    fn bare(m: &Math, max: usize) -> Vec<String> {
        let mut all = m.seen();
        for (i, p) in m.parts().into_iter().enumerate() {
            all.extend(
                p.lines
                    .into_iter()
                    .map(|l| format!("{}：{}", l.label, l.value)),
            );
            all.extend(p.knobs.into_iter().filter_map(|k| match k {
                Knob::Slide { label, text, .. } => Some(format!("{label}：{text}")),
                _ => None,
            }));
            let prims = m.prims(i, 330.0, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
            all.extend(prims.into_iter().filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text),
                _ => None,
            }));
        }
        // 小數點後面的不算
        let long = |s: &String| {
            let (mut n, mut dot) = (0, false);
            s.chars().any(|c| {
                n = if c.is_ascii_digit() { n + 1 } else { 0 };
                dot = c == '.' || dot && c.is_ascii_digit();
                n > max && !dot
            })
        };
        all.into_iter().filter(long).collect()
    }

    /// 每種互動圖，旋鈕推到頭：大的數字都有千分位，跟課文一樣（#1210）
    #[test]
    fn big_numbers_have_commas() {
        let kinds = "matmul shape deriv grad descent graph sample gelu load batch entropy sched adam lora mask winrate lowrank passrate dpo budget bits loglog";
        for kind in kinds.split(' ') {
            let mut m = Math::new(kind, &Value::Null).unwrap();
            assert_eq!(bare(&m, 4), [""; 0], "{kind}");
            for part in 0..m.parts().len() {
                for at in 0..m.parts()[part].knobs.len() {
                    for end in [false, true] {
                        let Some(k) = m.parts()[part].knobs.get(at).cloned() else {
                            continue;
                        };
                        let (key, v) = match k {
                            Knob::Slide { key, lo, hi, .. } => (key, if end { hi } else { lo }),
                            Knob::Pick { key, options, .. } => {
                                (key, if end { options.len() as f64 - 1.0 } else { 0.0 })
                            }
                            Knob::Press { key, .. } => (key, 1.0),
                        };
                        m.set(&key, v);
                        assert_eq!(bare(&m, 4), [""; 0], "{kind} {key}={v}");
                    }
                }
            }
        }
    }

    /// 手機到寬螢幕每一段都畫得出來、字裡沒有 inf／NaN
    /// 圖上的字都在框裡、兩兩不疊
    pub(super) fn apart(out: &[Prim], w: f64, h: f64) {
        let areas: Vec<_> = (out.iter())
            .filter_map(|p| match p {
                Prim::Text {
                    text, x, y, align, ..
                } => {
                    let wide: f64 = (text.chars())
                        .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
                        .sum::<f64>()
                        * FONT;
                    let l = match align {
                        TextAlign::Center => x - wide / 2.0,
                        TextAlign::Right => x - wide,
                        _ => *x,
                    };
                    Some((text, l, l + wide, y - FONT / 2.0, y + FONT / 2.0))
                }
                _ => None,
            })
            .collect();
        for (i, a) in areas.iter().enumerate() {
            let inside = a.1 >= 0.0 && a.2 <= w && a.3 >= 0.0 && a.4 <= h;
            assert!(inside, "{w} {} 出界 {a:?}", a.0);
            for o in &areas[i + 1..] {
                let hit = a.1 < o.2 && o.1 < a.2 && a.3 < o.4 && o.3 < a.4;
                assert!(!hit, "{w} {} 疊到 {}", a.0, o.0);
            }
        }
    }

    /// 看樣子用：把一種互動畫成 <資料夾>/<名字>.svg，名字開頭是 light 就用淺色
    pub(super) fn sample(dir: &std::ffi::OsStr, name: &str, s: &dyn Panel, w: f64) {
        use qt_chart::render::svg::{svg, Layer};
        let light = WaveColors {
            c: crate::stats::Colors {
                bg: 0xfcfaf6,
                fg: 0x2c2a27,
                muted: 0x77726a,
                line: 0xe4ded3,
                accent: 0x8f5a2b,
            },
            ..crate::chip_theme::WAVE
        };
        let theme = if name.starts_with("light") {
            light
        } else {
            crate::chip_theme::WAVE
        };
        let (p, h) = (s.prims(0, w, &theme, &FixedWidthMeasurer), s.height(0, w));
        let layer = Layer {
            origin: (0.0, 0.0),
            clip: (0.0, 0.0, w, h),
            prims: &p,
        };
        let image = svg(w, h, 1.0, &css(theme.c.bg), &[layer]);
        std::fs::write(std::path::Path::new(dir).join(format!("{name}.svg")), image).unwrap();
    }

    pub(super) fn clean(m: &Math, parts: usize) {
        assert_eq!(m.parts().len(), parts);
        assert_eq!(bare(m, 4), [""; 0]);
        for w in [330.0, 800.0] {
            for part in 0..parts {
                let c = &crate::chip_theme::WAVE;
                let p = m.prims(part, w, c, &FixedWidthMeasurer);
                let all = format!("{p:?}");
                assert!(
                    !p.is_empty() && !all.contains("NaN") && !all.contains("inf"),
                    "{all}"
                );
            }
        }
    }

    /// 跟課裡 math-01 的 words 同一組示意數字
    fn lesson() -> Math {
        let words = [
            ("貓", [2, 1, 0, 1, 0, 0, 1, 0]),
            ("狗", [2, 1, 1, 1, 0, 0, 0, 0]),
            ("魚", [1, 0, 0, 1, 0, 0, 2, 1]),
            ("車", [0, 0, 2, 0, 2, 1, 0, 0]),
            ("船", [0, 0, 1, 0, 2, 0, 1, 2]),
            ("的", [3, 3, 3, 3, 3, 3, 3, 3]),
        ];
        let words: Vec<Value> = words.iter().map(|(w, v)| json!({"w": w, "v": v})).collect();
        Math::new("vector", &json!({ "words": words })).unwrap()
    }

    fn values(m: &Math, part: usize) -> Vec<String> {
        m.parts()[part]
            .lines
            .iter()
            .map(|l| l.value.clone())
            .collect()
    }

    fn texts(m: &Math, part: usize, w: f64) -> Vec<String> {
        let c = &crate::chip_theme::WAVE;
        let prims = m.prims(part, w, c, &FixedWidthMeasurer);
        let all = format!("{prims:?}");
        assert!(!all.contains("NaN") && !all.contains("inf"), "{all}");
        prims
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    fn drag_to(m: &mut Math, w: f64, from: [f64; 2], to: [f64; 2]) {
        let p = Plane::new(w, m.height(0, w), REACH);
        let (x, y) = p.at(from);
        assert!(m.down(0, w, x + 10.0, y - 10.0));
        let (x, y) = p.at(to);
        m.drag(0, w, x + 1.0, y + 1.0);
        m.up();
    }

    #[test]
    fn quiz_numbers() {
        let mut m = lesson();
        assert_eq!(values(&m, 0), ["5", "5", "24", "16.26°", "0.96"]);
        m.set("stretch", 1.0);
        assert_eq!(values(&m, 1), ["50", "5", "240", "16.26°", "0.96"]);
        m.set("stretch", -9.0);
        assert_eq!(values(&m, 1)[2], "2.4");
    }

    #[test]
    fn drag_to_perpendicular_and_zero() {
        let mut m = lesson();
        drag_to(&mut m, 330.0, [4.0, 3.0], [-4.0, 3.0]);
        assert_eq!(values(&m, 0)[2], "0（垂直）");
        assert_eq!(m.parts()[0].lines[2].tone, Tone::Good);
        drag_to(&mut m, 330.0, [-4.0, 3.0], [0.0, 0.0]);
        assert_eq!(values(&m, 0)[2], "0");
        assert_eq!(values(&m, 0)[3], "無法算（零向量）");
        assert_eq!(values(&m, 0)[4], "無法算（零向量）");
        texts(&m, 0, 330.0);
        texts(&m, 1, 330.0);
        // 沒抓到箭頭：不動、讓頁面捲
        assert!(!m.down(0, 330.0, 2.0, 2.0));
    }

    #[test]
    fn stretching_keeps_every_right_angle() {
        let mut m = lesson();
        let halves: Vec<f64> = (-12..=12).map(|i| f64::from(i) * 0.5).collect();
        for (&ax, &ay) in halves
            .iter()
            .flat_map(|x| halves.iter().map(move |y| (x, y)))
        {
            // 跟 a 垂直、長度相同的那兩支
            for b in [[-ay, ax], [ay, -ax]] {
                if ax == 0.0 && ay == 0.0 {
                    continue;
                }
                m.load(&json!({"a": [ax, ay], "b": b}));
                for step in -20..=20 {
                    m.set("stretch", f64::from(step) * 0.05);
                    assert_eq!(values(&m, 1)[2], "0（垂直）", "{ax} {ay} {b:?} {step}");
                }
            }
        }
    }

    #[test]
    fn dot_and_cosine_rank_differently() {
        let mut m = lesson();
        assert_eq!(values(&m, 2), ["的（15）"]);
        m.set("by", 1.0);
        assert_eq!(values(&m, 2), ["狗（0.857）"]);
        assert!(m.seen()[2].starts_with("查「貓」照餘弦排：狗 0.857"));
        // 點圖上的字當查詢
        let Kind::Vector(v) = &m.kind else {
            panic!("不是向量");
        };
        let (x, y) = v.map(330.0).0[3];
        m.tap(2, 330.0, x, y);
        assert!(texts(&m, 2, 330.0).contains(&"查：車".to_string()));
    }

    #[test]
    fn keeps_state_and_ignores_junk() {
        let mut m = lesson();
        drag_to(&mut m, 480.0, [3.0, 4.0], [1.0, -2.0]);
        m.set("stretch", 0.5);
        m.set("query", 99.0);
        m.set("by", 1.0);
        let mut n = lesson();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
        n.load(&json!({"a": "x", "b": [1], "query": null}));
        n.load(&Value::Null);
        n.set("stretch", f64::NAN);
        assert_eq!(n.save(), m.save());
    }

    #[test]
    fn not_enough_data_is_none() {
        assert!(Math::new("vector", &json!({})).is_none());
        assert!(Math::new("vector", &json!({"words": []})).is_none());
        let uneven = json!({"words": [{"w": "a", "v": [1, 2]}, {"w": "b", "v": [1]}]});
        assert!(Math::new("vector", &uneven).is_none());
        assert!(Math::new("nope", &json!({})).is_none());
    }

    #[test]
    fn zero_word_and_every_width() {
        let zero = json!({"words": [{"w": "a", "v": [0, 0]}, {"w": "b", "v": [0, 0]}]});
        let mut m = Math::new("vector", &zero).unwrap();
        m.set("by", 1.0);
        assert_eq!(values(&m, 2), ["b（無法算）"]);
        for w in [330.0, 800.0] {
            for part in 0..3 {
                texts(&m, part, w);
                texts(&lesson(), part, w);
            }
        }
    }
}
