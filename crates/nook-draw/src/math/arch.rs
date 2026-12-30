//! 第六批的現代架構圖。norm、rope、glu、gqa 照公式當場算；ablate 只放課文 rows 裡量到的數字。
use super::inference::{blank, index, message, pick, press, saved, seen, slide, BLANK};
use super::*;

const HIDDEN: &str = "先想一想，再動手比較";
const UNMEASURED: &str = "未量";
const EPS: f64 = 1e-5;

fn floats<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let a: [f64; N] = serde_json::from_value::<Vec<f64>>(v.clone())
        .ok()?
        .try_into()
        .ok()?;
    a.iter().all(|x| x.is_finite()).then_some(a)
}

/// params 沒給就用課表上的數字；給了但不是正整數也一樣
fn setting(v: &Value, default: u32) -> u32 {
    v.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0 && n <= 1 << 16)
        .unwrap_or(default)
}

fn list(v: &[f64]) -> String {
    v.iter().map(|&x| num(x, 2)).collect::<Vec<_>>().join("、")
}

fn label(out: &mut Vec<Prim>, s: impl Into<String>, x: f64, y: f64, color: u32) {
    text(out, s, x, y, color, TextAlign::Left);
}

// ───── RMSNorm ─────

const SCALES: [f64; 4] = [0.5, 1.0, 2.0, 4.0];
const SHIFT: f64 = 4.0;
const NORMS: [&str; 2] = ["LayerNorm", "RMSNorm"];
const NORM_LABELS: [&str; 3] = ["輸入", "輸出", "輸出的平均"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Norm {
    base: [f64; 4],
    shift: f64,
    scale: usize,
    kind: usize,
    shown: bool,
}

impl Norm {
    pub(super) fn new(params: &Value) -> Self {
        Self {
            base: floats(&params["x"]).unwrap_or([-2.0, -1.0, 1.0, 2.0]),
            shift: 0.0,
            scale: 1,
            kind: 0,
            shown: false,
        }
    }

    /// 平移後整列一起放大：兩種算法都不受放大影響，只有 RMSNorm 受平移影響
    fn input(&self) -> [f64; 4] {
        self.base.map(|x| SCALES[self.scale] * (x + self.shift))
    }

    fn output(&self) -> [f64; 4] {
        let x = self.input();
        let mean = x.iter().sum::<f64>() / 4.0;
        let from = if self.kind == 0 { mean } else { 0.0 };
        let rms = (x.iter().map(|v| (v - from).powi(2)).sum::<f64>() / 4.0 + EPS).sqrt();
        x.map(|v| (v - from) / rms)
    }

    fn bars(out: &mut Vec<Prim>, w: f64, mid: f64, values: [f64; 4], top: f64, c: &WaveColors) {
        const HALF: f64 = 28.0;
        let slot = (w - 20.0) / 4.0;
        segment(out, (10.0, mid), (w - 10.0, mid), c.c.line, 1.0, false);
        for (i, v) in values.into_iter().enumerate() {
            let x = 10.0 + (i as f64 + 0.5) * slot;
            let h = HALF * (v / top).clamp(-1.0, 1.0);
            if h != 0.0 {
                fill(out, x - 9.0, mid - h.max(0.0), 18.0, h.abs(), c.c.accent);
            }
            text(
                out,
                num(v, 2),
                x,
                mid + HALF + 12.0,
                c.c.fg,
                TextAlign::Center,
            );
        }
    }

    fn lines(&self) -> Vec<Line> {
        let out = self.output();
        let values = [
            list(&self.input()),
            list(&out),
            num(out.iter().sum::<f64>() / 4.0, 2),
        ];
        NORM_LABELS
            .iter()
            .zip(values)
            .map(|(l, v)| line(l, v, Tone::Plain))
            .collect()
    }

    fn heading(&self) -> String {
        format!(
            "平移 {}、放大 {} 倍、{}",
            num(self.shift, 0),
            SCALES[self.scale],
            NORMS[self.kind]
        )
    }
}

impl Panel for Norm {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            knobs: vec![
                Knob::Slide {
                    key: "shift".into(),
                    label: "整列平移".into(),
                    lo: -SHIFT,
                    hi: SHIFT,
                    step: 1.0,
                    v: self.shift,
                    text: num(self.shift, 0),
                },
                Knob::Pick {
                    key: "scale".into(),
                    label: "整列放大".into(),
                    options: SCALES.iter().map(|s| format!("{s} 倍")).collect(),
                    at: self.scale,
                },
                Knob::Pick {
                    key: "kind".into(),
                    label: "算法".into(),
                    options: NORMS.map(String::from).to_vec(),
                    at: self.kind,
                },
            ],
            lines: if self.shown {
                self.lines()
            } else {
                blank(&NORM_LABELS)
            },
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        212.0
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        if !self.shown {
            return message(w, self.height(part, w), c, HIDDEN);
        }
        // 放大 1 倍以內尺不變；再大就跟著最大那根走（尺固定在 4 倍的話，1 倍時矮到看不見）
        let most = |v: [f64; 4]| v.iter().fold(0.0_f64, |a, b| a.max(b.abs()));
        let top = (most(self.base) + SHIFT).max(most(self.input()));
        let mut out = vec![];
        label(&mut out, "輸入", 10.0, 14.0, c.c.muted);
        Self::bars(&mut out, w, 54.0, self.input(), top.max(1.0), c);
        label(
            &mut out,
            format!("{} 之後", NORMS[self.kind]),
            10.0,
            120.0,
            c.c.muted,
        );
        Self::bars(&mut out, w, 160.0, self.output(), 2.0, c);
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "shift" => self.shift = v.round().clamp(-SHIFT, SHIFT),
            "scale" => self.scale = index(v, SCALES.len() - 1),
            "kind" => self.kind = index(v, NORMS.len() - 1),
            _ => return,
        }
        self.shown = true;
    }

    fn save(&self) -> Value {
        json!({"shift":self.shift,"scale":self.scale,"kind":self.kind,"shown":self.shown})
    }

    fn load(&mut self, v: &Value) {
        self.shift = v["shift"]
            .as_f64()
            .map_or(0.0, |s| s.round().clamp(-SHIFT, SHIFT));
        self.scale = saved(v, "scale", 1, SCALES.len() - 1);
        self.kind = saved(v, "kind", 0, NORMS.len() - 1);
        self.shown = v["shown"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        seen(self.heading(), self.parts())
    }
}

// ───── RoPE ─────

const FAR: usize = 127;
const STEP: usize = 10;
const ROPE_LABELS: [&str; 4] = ["位置差 m−n", "這一組每格轉", "這一組點積", "整支點積"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Rope {
    q: [f64; 4],
    k: [f64; 4],
    base: f64,
    m: usize,
    n: usize,
    pair: usize,
    shown: bool,
}

impl Rope {
    pub(super) fn new(params: &Value) -> Self {
        Self {
            q: floats(&params["q"]).unwrap_or([1.0, 0.5, -0.3, 0.8]),
            k: floats(&params["k"]).unwrap_or([0.2, -0.4, 0.9, 0.1]),
            base: params["base"]
                .as_f64()
                .filter(|b| b.is_finite() && *b > 1.0)
                .unwrap_or(10000.0),
            m: 5,
            n: 2,
            pair: 0,
            shown: false,
        }
    }

    /// 第幾組每往後一格轉幾弧度（4 維、兩組）
    fn theta(&self, pair: usize) -> f64 {
        self.base.powf(-(pair as f64) / 2.0)
    }

    fn turned(&self, v: &[f64; 4], pos: usize, pair: usize) -> (f64, f64) {
        let (sin, cos) = (pos as f64 * self.theta(pair)).sin_cos();
        let (a, b) = (v[2 * pair], v[2 * pair + 1]);
        (a * cos - b * sin, a * sin + b * cos)
    }

    fn dot(&self, pair: usize) -> f64 {
        let q = self.turned(&self.q, self.m, pair);
        let k = self.turned(&self.k, self.n, pair);
        q.0 * k.0 + q.1 * k.1
    }

    fn lines(&self) -> Vec<Line> {
        let values = [
            (self.m as i64 - self.n as i64).to_string(),
            format!("{} 弧度", num(self.theta(self.pair), 4)),
            num(self.dot(self.pair), 6),
            num(self.dot(0) + self.dot(1), 6),
        ];
        ROPE_LABELS
            .iter()
            .zip(values)
            .map(|(l, v)| line(l, v, Tone::Plain))
            .collect()
    }

    fn heading(&self) -> String {
        format!("q 在位置 {}、k 在位置 {}", self.m, self.n)
    }
}

impl Panel for Rope {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            knobs: vec![
                slide("m", "q 的位置 m", 0, FAR, self.m),
                slide("n", "k 的位置 n", 0, FAR, self.n),
                press("together", "一起往後移 10"),
                Knob::Pick {
                    key: "pair".into(),
                    label: "看哪一組".into(),
                    options: vec!["第 1 組".into(), "第 2 組".into()],
                    at: self.pair,
                },
            ],
            lines: if self.shown {
                self.lines()
            } else {
                blank(&ROPE_LABELS)
            },
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        220.0
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        if !self.shown {
            return message(w, self.height(part, w), c, HIDDEN);
        }
        let mut out = vec![];
        label(&mut out, self.heading(), 10.0, 14.0, c.c.muted);
        label(&mut out, "q", 10.0, 34.0, c.c.accent);
        label(&mut out, "k", 34.0, 34.0, c.z);
        label(&mut out, "虛線：轉之前", 58.0, 34.0, c.c.muted);
        let (cx, cy, r) = (w / 2.0, 122.0, 84.0_f64.min(w / 2.0 - 12.0));
        segment(&mut out, (cx - r, cy), (cx + r, cy), c.c.line, 1.0, false);
        segment(&mut out, (cx, cy - r), (cx, cy + r), c.c.line, 1.0, false);
        let len = |v: &[f64; 4]| v[2 * self.pair].hypot(v[2 * self.pair + 1]);
        let longest = len(&self.q).max(len(&self.k)).max(1e-9);
        for (v, pos, color) in [(&self.q, self.m, c.c.accent), (&self.k, self.n, c.z)] {
            // 淡的虛線是沒轉之前
            for (at, ink, width, dash) in [(0, c.c.muted, 1.0, true), (pos, color, 3.0, false)] {
                let (x, y) = self.turned(v, at, self.pair);
                let end = (cx + x / longest * r, cy - y / longest * r);
                segment(&mut out, (cx, cy), end, ink, width, dash);
                if !dash {
                    dot_at(&mut out, end.0, end.1, 4.0, color);
                }
            }
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "m" => self.m = index(v, FAR),
            "n" => self.n = index(v, FAR),
            "pair" => self.pair = index(v, 1),
            // 兩個都動得了才動，位置差不變
            "together" => {
                let by = STEP.min(FAR - self.m.max(self.n));
                self.m += by;
                self.n += by;
            }
            _ => return,
        }
        self.shown = true;
    }

    fn save(&self) -> Value {
        json!({"m":self.m,"n":self.n,"pair":self.pair,"shown":self.shown})
    }

    fn load(&mut self, v: &Value) {
        self.m = saved(v, "m", 5, FAR);
        self.n = saved(v, "n", 2, FAR);
        self.pair = saved(v, "pair", 0, 1);
        self.shown = v["shown"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        seen(self.heading(), self.parts())
    }
}

// ───── SwiGLU ─────

const XS: f64 = 4.0;
const WIDTHS: usize = 6;
const GLU_LABELS: [&str; 4] = ["GELU", "閘 SiLU(x)", "值 x", "SwiGLU（閘×值）"];
const SIZE_LABELS: [&str; 2] = ["GELU 4 倍的參數", "SwiGLU 的參數"];

fn gelu(x: f64) -> f64 {
    // tanh 近似，畫圖夠準
    0.5 * x * (1.0 + ((2.0 / std::f64::consts::PI).sqrt() * (x + 0.044715 * x.powi(3))).tanh())
}

type Curve = fn(f64) -> f64;

fn silu(x: f64) -> f64 {
    x / (1.0 + (-x).exp())
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Glu {
    d: u32,
    x: f64,
    width: usize,
    curve: bool,
    size: bool,
}

impl Glu {
    pub(super) fn new(params: &Value) -> Self {
        Self {
            d: setting(&params["d"], 128),
            x: 1.0,
            width: 0,
            curve: false,
            size: false,
        }
    }

    /// 寬度倍數：2 到 4，每格三分之一
    fn times(&self) -> f64 {
        2.0 + self.width as f64 / 3.0
    }

    /// 兩層的權重數（不算 bias）：GELU 兩個矩陣、SwiGLU 三個
    fn sizes(&self) -> [u64; 2] {
        let d2 = u64::from(self.d).pow(2);
        [8 * d2, d2 * (6 + self.width as u64)]
    }

    fn curve_lines(&self) -> Vec<Line> {
        let x = self.x;
        GLU_LABELS
            .iter()
            .zip([gelu(x), silu(x), x, silu(x) * x])
            .map(|(l, v)| line(l, num(v, 3), Tone::Plain))
            .collect()
    }

    fn size_lines(&self) -> Vec<Line> {
        SIZE_LABELS
            .iter()
            .zip(self.sizes())
            .map(|(l, v)| line(l, commas(v), Tone::Plain))
            .collect()
    }

    fn heading(&self) -> String {
        format!(
            "x＝{}；寬度倍數 {}；d＝{}",
            num(self.x, 1),
            num(self.times(), 2),
            self.d
        )
    }

    fn plot(&self, w: f64, c: &WaveColors) -> Vec<Prim> {
        let (left, right, top, bottom) = (34.0, w - 12.0, 52.0, 188.0);
        let (lo, hi) = (-4.0, 16.0);
        let px = |x: f64| left + (right - left) * (x + XS) / (2.0 * XS);
        let py = |y: f64| bottom - (bottom - top) * (y - lo) / (hi - lo);
        let mut out = vec![];
        label(&mut out, "GELU", 10.0, 14.0, c.z);
        label(&mut out, "SwiGLU", 66.0, 14.0, c.c.accent);
        label(&mut out, "虛線：閘和值", 10.0, 34.0, c.c.muted);
        for y in [0.0, 16.0] {
            segment(
                &mut out,
                (left, py(y)),
                (right, py(y)),
                c.c.line,
                1.0,
                false,
            );
            text(
                &mut out,
                num(y, 0),
                left - 5.0,
                py(y),
                c.c.muted,
                TextAlign::Right,
            );
        }
        let curves: [(Curve, u32, f64, bool); 4] = [
            (silu, c.c.muted, 1.0, true),
            (|x| x, c.c.muted, 1.0, true),
            (gelu, c.z, 2.0, false),
            (|x| silu(x) * x, c.c.accent, 2.5, false),
        ];
        for (f, color, width, dash) in curves {
            let at = |i: u32| {
                let x = -XS + 2.0 * XS * f64::from(i) / 64.0;
                (px(x), py(f(x)))
            };
            for i in 0..64 {
                // 虛線隔段畫：一小段裡排不下 dash 樣式
                if !dash || i % 2 == 0 {
                    segment(&mut out, at(i), at(i + 1), color, width, false);
                }
            }
        }
        let x = px(self.x);
        segment(&mut out, (x, top), (x, bottom), c.c.muted, 1.0, true);
        dot_at(&mut out, x, py(gelu(self.x)), 3.5, c.z);
        dot_at(&mut out, x, py(silu(self.x) * self.x), 3.5, c.c.accent);
        text(
            &mut out,
            format!("x＝{}", num(self.x, 1)),
            x.clamp(left + 24.0, right - 24.0),
            bottom + 14.0,
            c.c.fg,
            TextAlign::Center,
        );
        out
    }
}

impl Panel for Glu {
    fn parts(&self) -> Vec<Part> {
        vec![
            Part {
                knobs: vec![Knob::Slide {
                    key: "x".into(),
                    label: "輸入 x".into(),
                    lo: -XS,
                    hi: XS,
                    step: 0.5,
                    v: self.x,
                    text: num(self.x, 1),
                }],
                lines: if self.curve {
                    self.curve_lines()
                } else {
                    blank(&GLU_LABELS)
                },
            },
            Part {
                knobs: vec![Knob::Slide {
                    key: "width".into(),
                    label: "SwiGLU 寬度倍數".into(),
                    lo: 0.0,
                    hi: WIDTHS as f64,
                    step: 1.0,
                    v: self.width as f64,
                    text: num(self.times(), 2),
                }],
                lines: if self.size {
                    self.size_lines()
                } else {
                    blank(&SIZE_LABELS)
                },
            },
        ]
    }

    fn height(&self, part: usize, _: f64) -> f64 {
        if part == 0 {
            212.0
        } else {
            72.0
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        match part {
            0 if self.curve => self.plot(w, c),
            1 if self.size => {
                let mut out = vec![];
                let sizes = self.sizes();
                // 滿格固定在撥得到的最大值（4 倍的 SwiGLU）
                let max = 12.0 * f64::from(self.d).powi(2);
                let names = ["GELU".into(), format!("SwiGLU {}", num(self.times(), 2))];
                for (i, (name, color)) in names.iter().zip([c.z, c.c.accent]).enumerate() {
                    meter(
                        &mut out,
                        m,
                        w,
                        22.0 + i as f64 * 28.0,
                        name,
                        &commas(sizes[i]),
                        sizes[i] as f64 / max,
                        (c.c.fg, color, c.c.fg),
                        96.0,
                    );
                }
                out
            }
            _ => message(w, self.height(part, w), c, HIDDEN),
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "x" => {
                self.x = (v * 2.0).round().clamp(-2.0 * XS, 2.0 * XS) / 2.0;
                self.curve = true;
            }
            "width" => {
                self.width = index(v, WIDTHS);
                self.size = true;
            }
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"x":self.x,"width":self.width,"curve":self.curve,"size":self.size})
    }

    fn load(&mut self, v: &Value) {
        self.x = v["x"]
            .as_f64()
            .map_or(1.0, |x| (x * 2.0).round().clamp(-2.0 * XS, 2.0 * XS) / 2.0);
        self.width = saved(v, "width", 0, WIDTHS);
        self.curve = v["curve"].as_bool().unwrap_or(false);
        self.size = v["size"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        seen(self.heading(), self.parts())
    }
}

// ───── GQA ─────

const KV_HEADS: [u32; 4] = [6, 3, 2, 1];
const LENGTHS: [u32; 3] = [64, 256, 1024];
const GQA_LABELS: [&str; 3] = ["每個 token 的 KV", "整段 KV 快取", "每層注意力分數"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Gqa {
    layers: u32,
    head_dim: u32,
    bytes: u32,
    kv: usize,
    length: usize,
    shown: bool,
}

impl Gqa {
    pub(super) fn new(params: &Value) -> Self {
        Self {
            layers: setting(&params["layers"], 6),
            head_dim: setting(&params["head_dim"], 48),
            bytes: setting(&params["bytes"], 2),
            kv: 0,
            length: 1,
            shown: false,
        }
    }

    /// K、V 兩份 × 層 × KV 頭 × 每頭寬 × 每數位元組
    fn per_token(&self, kv: u32) -> u64 {
        [self.layers, kv, self.head_dim, self.bytes]
            .into_iter()
            .fold(2, |a, b| a.saturating_mul(u64::from(b)))
    }

    fn total(&self) -> u64 {
        self.per_token(KV_HEADS[self.kv])
            .saturating_mul(u64::from(LENGTHS[self.length]))
    }

    fn lines(&self) -> Vec<Line> {
        let len = u64::from(LENGTHS[self.length]);
        let values = [
            format!("{} 位元組", commas(self.per_token(KV_HEADS[self.kv]))),
            format!("{} KiB", num(self.total() as f64 / 1024.0, 1)),
            format!("{} 個", commas(u64::from(KV_HEADS[0]) * len * len)),
        ];
        GQA_LABELS
            .iter()
            .zip(values)
            .map(|(l, v)| line(l, v, Tone::Plain))
            .collect()
    }

    fn heading(&self) -> String {
        format!(
            "{} 個查詢頭、{} 個 KV 頭、長度 {}",
            KV_HEADS[0], KV_HEADS[self.kv], LENGTHS[self.length]
        )
    }
}

impl Panel for Gqa {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            knobs: vec![
                pick("kv", "KV 頭數", &KV_HEADS, self.kv),
                pick("length", "長度", &LENGTHS, self.length),
            ],
            lines: if self.shown {
                self.lines()
            } else {
                blank(&GQA_LABELS)
            },
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        184.0
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        if !self.shown {
            return message(w, self.height(part, w), c, HIDDEN);
        }
        let mut out = vec![];
        let groups = KV_HEADS[self.kv];
        let each = KV_HEADS[0] / groups;
        let slot = (w - 20.0) / f64::from(KV_HEADS[0]);
        label(&mut out, "查詢頭 Q", 10.0, 14.0, c.c.muted);
        label(&mut out, "共用的 K、V", 10.0, 128.0, c.c.muted);
        for g in 0..groups {
            // 組和組用兩色輪流，相鄰的分得開
            let color = if g % 2 == 0 { c.c.accent } else { c.z };
            let from = 10.0 + f64::from(g * each) * slot;
            let width = f64::from(each) * slot;
            let mid = from + width / 2.0;
            frame_w(&mut out, from + 3.0, 86.0, width - 6.0, 28.0, color, 2.0);
            text(
                &mut out,
                format!("KV{g}"),
                mid,
                100.0,
                c.c.fg,
                TextAlign::Center,
            );
            for h in g * each..(g + 1) * each {
                let x = 10.0 + (f64::from(h) + 0.5) * slot;
                frame_w(
                    &mut out,
                    x - slot / 2.0 + 3.0,
                    28.0,
                    slot - 6.0,
                    28.0,
                    color,
                    2.0,
                );
                text(
                    &mut out,
                    format!("Q{h}"),
                    x,
                    42.0,
                    c.c.fg,
                    TextAlign::Center,
                );
                segment(&mut out, (x, 56.0), (mid, 86.0), color, 1.5, false);
            }
        }
        // 滿格是每個查詢頭各有一份（6 個 KV 頭）
        meter(
            &mut out,
            m,
            w,
            162.0,
            "快取",
            &format!("{} KiB", num(self.total() as f64 / 1024.0, 1)),
            f64::from(groups) / f64::from(KV_HEADS[0]),
            (c.c.fg, c.c.accent, c.c.fg),
            40.0,
        );
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "kv" => self.kv = index(v, KV_HEADS.len() - 1),
            "length" => self.length = index(v, LENGTHS.len() - 1),
            _ => return,
        }
        self.shown = true;
    }

    fn save(&self) -> Value {
        json!({"kv":self.kv,"length":self.length,"shown":self.shown})
    }

    fn load(&mut self, v: &Value) {
        self.kv = saved(v, "kv", 0, KV_HEADS.len() - 1);
        self.length = saved(v, "length", 1, LENGTHS.len() - 1);
        self.shown = v["shown"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        seen(self.heading(), self.parts())
    }
}

// ───── 消融 ─────

const ABLATE_LABELS: [&str; 4] = ["你猜", "基準的 loss", "換了之後的 loss", "量的結果"];
const LONG: [u32; 3] = [1, 2, 4];
const LONG_NAMES: [&str; 2] = ["學的位置", "RoPE"];

#[derive(Clone, Debug, PartialEq)]
struct Run {
    key: String,
    label: String,
    loss: Option<Vec<f64>>,
    /// 差距超不超過雜訊：後端判，App 不自己算
    clear: Option<bool>,
}

/// 一格長度量到什麼：數字、「不能跑」這類字，或沒量
#[derive(Clone, Debug, PartialEq)]
enum Cell {
    Loss(f64),
    Note(String),
}

impl Cell {
    fn parse(v: &Value) -> Self {
        match v.as_f64().filter(|x| x.is_finite() && *x >= 0.0) {
            Some(x) => Cell::Loss(x),
            None => Cell::Note(v.as_str().unwrap_or(UNMEASURED).into()),
        }
    }

    fn text(&self) -> String {
        match self {
            Cell::Loss(x) => num(*x, 4),
            Cell::Note(s) => s.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ablate {
    base: Run,
    changes: Vec<Run>,
    long: [[Cell; 2]; 3],
    at: usize,
    guesses: Vec<Option<bool>>,
    show_long: bool,
}

impl Ablate {
    pub(super) fn new(params: &Value) -> Option<Self> {
        let mut base = None;
        let mut changes: Vec<Run> = vec![];
        for row in params["rows"].as_array()? {
            let key = row["key"].as_str()?.to_owned();
            let run = Run {
                label: row["label"].as_str()?.to_owned(),
                loss: serde_json::from_value::<Vec<f64>>(row["loss"].clone())
                    .ok()
                    .filter(|l| !l.is_empty() && l.iter().all(|x| x.is_finite())),
                clear: row["clear"].as_bool(),
                key,
            };
            if run.key == "base" {
                base = Some(run);
            } else {
                changes.push(run);
            }
        }
        let long = LONG.map(|times| {
            let row = params["long"]
                .as_array()
                .and_then(|a| a.iter().find(|r| r["times"] == times));
            ["learned", "rope"].map(|key| Cell::parse(row.map_or(&Value::Null, |r| &r[key])))
        });
        let guesses = vec![None; changes.len()];
        (!changes.is_empty()).then_some(Self {
            base: base?,
            changes,
            long,
            at: 0,
            guesses,
            show_long: false,
        })
    }

    fn losses(run: &Run) -> String {
        run.loss.as_ref().map_or_else(
            || UNMEASURED.into(),
            |l| l.iter().map(|&x| num(x, 4)).collect::<Vec<_>>().join("、"),
        )
    }

    fn verdict(&self) -> &'static str {
        let run = &self.changes[self.at];
        match (&run.loss, &self.base.loss, run.clear) {
            (Some(_), Some(_), Some(true)) => "看得出",
            (Some(_), Some(_), Some(false)) => "看不出",
            _ => UNMEASURED,
        }
    }

    fn guessed_lines(&self, guess: bool) -> Vec<Line> {
        let said = if guess { "看得出" } else { "看不出" };
        let result = self.verdict();
        let tone = match result {
            UNMEASURED => Tone::Plain,
            r if r == said => Tone::Good,
            _ => Tone::Bad,
        };
        vec![
            line(ABLATE_LABELS[0], said, Tone::Plain),
            line(ABLATE_LABELS[1], Self::losses(&self.base), Tone::Plain),
            line(
                ABLATE_LABELS[2],
                Self::losses(&self.changes[self.at]),
                Tone::Plain,
            ),
            line(ABLATE_LABELS[3], result, tone),
        ]
    }

    fn long_lines(&self) -> Vec<Line> {
        LONG.iter()
            .zip(&self.long)
            .map(|(times, [learned, rope])| {
                line(
                    &format!("長度 {times} 倍"),
                    format!("學的 {}・RoPE {}", learned.text(), rope.text()),
                    Tone::Plain,
                )
            })
            .collect()
    }

    /// 雜訊範圍（基準幾顆種子的最小到最大）和每顆的點。沒猜之前只畫基準。
    fn seeds(&self, w: f64, c: &WaveColors) -> Vec<Prim> {
        let mut out = vec![];
        let Some(base) = &self.base.loss else {
            return message(w, 116.0, c, "基準還沒量");
        };
        // 尺只照看得到的點：沒猜過的也算進去的話，兩端數字會透露有哪一種差很多
        let seen =
            (self.changes.iter().zip(&self.guesses)).filter_map(|(run, guess)| guess.map(|_| run));
        let all = std::iter::once(&self.base)
            .chain(seen)
            .filter_map(|r| r.loss.as_ref())
            .flatten()
            .copied();
        let (mut lo, mut hi) = all.fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)));
        let pad = ((hi - lo) * 0.1).max(0.01);
        (lo, hi) = (lo - pad, hi + pad);
        let (left, right) = (14.0, w - 14.0);
        let px = |x: f64| left + (right - left) * (x - lo) / (hi - lo);
        let low = base.iter().copied().fold(f64::MAX, f64::min);
        let high = base.iter().copied().fold(f64::MIN, f64::max);
        label(&mut out, "灰底：基準自己的雜訊範圍", 10.0, 14.0, c.c.muted);
        fill(
            &mut out,
            px(low),
            26.0,
            (px(high) - px(low)).max(2.0),
            68.0,
            mix(c.c.bg, c.c.muted, 0.22),
        );
        let run = &self.changes[self.at];
        let guessed = self.guesses[self.at].is_some();
        let rows = [
            (&self.base.label, Some(base), c.c.muted, 40.0),
            (
                &run.label,
                run.loss.as_ref().filter(|_| guessed),
                c.c.accent,
                74.0,
            ),
        ];
        for (name, loss, color, y) in rows {
            label(&mut out, name.as_str(), 10.0, y - 6.0, c.c.fg);
            segment(
                &mut out,
                (left, y + 10.0),
                (right, y + 10.0),
                c.c.line,
                1.0,
                false,
            );
            match loss {
                Some(loss) => {
                    for &x in loss {
                        dot_at(&mut out, px(x), y + 10.0, 4.0, color);
                    }
                }
                None => text(
                    &mut out,
                    if guessed {
                        UNMEASURED
                    } else {
                        "猜了才看得到"
                    },
                    right,
                    y - 6.0,
                    c.c.muted,
                    TextAlign::Right,
                ),
            }
        }
        for (x, align, at) in [(lo, TextAlign::Left, left), (hi, TextAlign::Right, right)] {
            text(&mut out, num(x, 4), at, 106.0, c.c.muted, align);
        }
        text(
            &mut out,
            "loss",
            w / 2.0,
            106.0,
            c.c.muted,
            TextAlign::Center,
        );
        out
    }

    fn lengths(&self, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let max = self
            .long
            .iter()
            .flatten()
            .fold(0.0_f64, |a, cell| match cell {
                Cell::Loss(x) => a.max(*x),
                Cell::Note(_) => a,
            });
        for (i, (times, cells)) in LONG.iter().zip(&self.long).enumerate() {
            let top = 14.0 + i as f64 * 62.0;
            label(&mut out, format!("長度 {times} 倍"), 10.0, top, c.c.muted);
            for (j, (cell, color)) in cells.iter().zip([c.z, c.c.accent]).enumerate() {
                let frac = match cell {
                    Cell::Loss(x) if max > 0.0 => x / max,
                    _ => 0.0,
                };
                meter(
                    &mut out,
                    m,
                    w,
                    top + 20.0 + j as f64 * 18.0,
                    LONG_NAMES[j],
                    &cell.text(),
                    frac,
                    (c.c.fg, color, c.c.fg),
                    66.0,
                );
            }
        }
        out
    }
}

impl Panel for Ablate {
    fn parts(&self) -> Vec<Part> {
        vec![
            Part {
                knobs: vec![
                    Knob::Pick {
                        key: "change".into(),
                        label: "換哪一樣".into(),
                        options: self.changes.iter().map(|r| r.label.clone()).collect(),
                        at: self.at,
                    },
                    press("see", "猜看得出"),
                    press("unsee", "猜看不出"),
                ],
                lines: self.guesses[self.at]
                    .map_or_else(|| blank(&ABLATE_LABELS), |g| self.guessed_lines(g)),
            },
            Part {
                knobs: vec![press("show_long", "看更長的長度")],
                lines: if self.show_long {
                    self.long_lines()
                } else {
                    blank(&["長度 1 倍", "長度 2 倍", "長度 4 倍"])
                },
            },
        ]
    }

    fn height(&self, part: usize, _: f64) -> f64 {
        if part == 0 {
            116.0
        } else {
            196.0
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        match part {
            0 => self.seeds(w, c),
            1 if self.show_long => self.lengths(w, c, m),
            _ => message(w, self.height(part, w), c, HIDDEN),
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "change" => self.at = index(v, self.changes.len() - 1),
            "see" => self.guesses[self.at] = Some(true),
            "unsee" => self.guesses[self.at] = Some(false),
            "show_long" => self.show_long = true,
            _ => {}
        }
    }

    fn save(&self) -> Value {
        // 用 key 記，課文換順序、加一種也不會記到別種上
        let guesses: serde_json::Map<String, Value> = self
            .changes
            .iter()
            .zip(&self.guesses)
            .filter_map(|(r, g)| g.map(|g| (r.key.clone(), g.into())))
            .collect();
        json!({"change":self.changes[self.at].key,"guesses":guesses,"show_long":self.show_long})
    }

    fn load(&mut self, v: &Value) {
        self.at = (self.changes.iter())
            .position(|r| v["change"] == r.key.as_str())
            .unwrap_or(0);
        for (run, guess) in self.changes.iter().zip(&mut self.guesses) {
            *guess = v["guesses"][&run.key].as_bool();
        }
        self.show_long = v["show_long"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        let mut out = seen(
            format!("看的是「{}」", self.changes[self.at].label),
            self.parts(),
        );
        out.retain(|line| !line.ends_with(BLANK));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(kind: &str, params: &Value, parts: usize) -> Math {
        let m = Math::new(kind, params).unwrap();
        // 一打開不露答案
        assert!(m
            .parts()
            .iter()
            .flat_map(|p| &p.lines)
            .all(|l| l.value == BLANK));
        assert_eq!(m.seen().len(), 1);
        super::super::tests::clean(&m, parts);
        m
    }

    fn shown(kind: &str, params: &Value, parts: usize, m: &Math) {
        super::super::tests::clean(m, parts);
        let mut again = Math::new(kind, params).unwrap();
        again.load(&m.save());
        assert_eq!(&again, m);
    }

    fn value(m: &Math, part: usize, line: usize) -> String {
        m.parts()[part].lines[line].value.clone()
    }

    #[test]
    fn norm_layer_ignores_shift_rms_does_not_and_both_ignore_scale() {
        let mut m = fresh("norm", &json!({}), 1);
        m.set("scale", 1.0);
        let flat = value(&m, 0, 1);
        m.set("shift", 3.0);
        assert_eq!(value(&m, 0, 1), flat);
        m.set("kind", 1.0);
        let shifted = value(&m, 0, 1);
        assert_ne!(shifted, flat);
        m.set("scale", 3.0);
        assert_eq!(value(&m, 0, 1), shifted);
        shown("norm", &json!({}), 1, &m);
    }

    #[test]
    fn rope_dot_depends_only_on_distance() {
        let mut m = fresh("rope", &json!({}), 1);
        for (a, b) in [(5, 2), (13, 10), (103, 100)] {
            m.set("m", a as f64);
            m.set("n", b as f64);
            assert_eq!(value(&m, 0, 3), "-0.282971", "({a},{b})");
        }
        m.set("m", 125.0);
        m.set("together", 1.0);
        assert_eq!(value(&m, 0, 0), "25");
        shown("rope", &json!({}), 1, &m);
    }

    #[test]
    fn swiglu_matches_gelu_size_at_eight_thirds() {
        let mut m = fresh("glu", &json!({"d":128}), 2);
        m.set("x", 1.0);
        assert_eq!(value(&m, 0, 3), "0.731");
        assert_eq!(value(&m, 1, 0), BLANK);
        m.set("width", 2.0);
        assert_eq!(value(&m, 1, 0), value(&m, 1, 1));
        m.set("width", 6.0);
        assert_eq!(value(&m, 1, 1), "196,608");
        shown("glu", &json!({"d":128}), 2, &m);
    }

    #[test]
    fn gqa_saves_cache_not_scores() {
        let mut m = fresh("gqa", &json!({}), 1);
        m.set("kv", 0.0);
        assert_eq!(value(&m, 0, 0), "6,912 位元組");
        let scores = value(&m, 0, 2);
        m.set("kv", 2.0);
        assert_eq!(value(&m, 0, 0), "2,304 位元組");
        assert_eq!(value(&m, 0, 2), scores);
        m.set("kv", 3.0);
        shown("gqa", &json!({}), 1, &m);
    }

    #[test]
    fn ablate_reveals_after_a_guess_and_never_invents() {
        let params = json!({"rows":[
            {"key":"base","label":"基準","loss":[2.1,2.12,2.11]},
            {"key":"rms","label":"RMSNorm","loss":[2.11,2.1,2.115],"clear":false},
            {"key":"all","label":"全部換","loss":null}
        ],"long":[{"times":1,"learned":2.1,"rope":2.09},{"times":2,"learned":"不能跑","rope":2.4}]});
        let mut m = fresh("ablate", &params, 2);
        // 沒猜之前：只有基準三顆點，尺也不被別種撐開
        let drawn = |m: &Math| {
            let c = &crate::chip_theme::WAVE;
            let p = m.prims(0, 330.0, c, &qt_chart::render::text::FixedWidthMeasurer);
            let dots = p.iter().filter(|p| matches!(p, Prim::Fill { .. })).count();
            (dots, format!("{p:?}").contains("\"2.13\""))
        };
        assert_eq!(drawn(&m), (3, true));
        m.set("see", 1.0);
        assert_eq!(drawn(&m).0, 6);
        assert_eq!(value(&m, 0, 3), "看不出");
        assert_eq!(value(&m, 0, 2), "2.11、2.1、2.115");
        m.set("change", 1.0);
        assert_eq!(value(&m, 0, 3), BLANK);
        m.set("unsee", 1.0);
        assert_eq!(value(&m, 0, 2), UNMEASURED);
        assert_eq!(value(&m, 0, 3), UNMEASURED);
        m.set("show_long", 1.0);
        assert_eq!(value(&m, 1, 1), "學的 不能跑・RoPE 2.4");
        assert_eq!(value(&m, 1, 2), "學的 未量・RoPE 未量");
        shown("ablate", &params, 2, &m);
        assert!(Math::new("ablate", &json!({"rows":[]})).is_none());
    }
}
