//! 訓練前先算（spec-1）：參數量照 GPT-2（綁嵌入、帶 bias）。權重、梯度各 4N、AdamW 8N（byte），只有
//! 「全部 BF16」減半；暫存和輸出層的分數是近似式，係數讀 build.params，量到的高水位另外列。
use super::inference::{index, saved, slide};
use super::*;

const PRECISIONS: [&str; 3] = ["FP32", "BF16（autocast）", "全部 BF16"];
const PARTS: [&str; 6] = ["權重", "梯度", "AdamW", "副本", "暫存", "分數"];
const GIB: f64 = (1u64 << 30) as f64;
const HEIGHT: f64 = 214.0;
const ROW: f64 = 22.0;

/// 一組設定（旋鈕上的，或量過的一列）
#[derive(Clone, Copy, Debug, PartialEq)]
struct Config {
    vocab: u64,
    layers: u64,
    width: u64,
    batch: u64,
    seq: u64,
    precision: usize,
}

fn precision(v: &Value) -> usize {
    match v.as_str() {
        Some("autocast") => 1,
        Some("bf16") => 2,
        _ => 0,
    }
}

/// 太長的名字截掉要看得出來
fn short(name: &str) -> String {
    match name.char_indices().nth(12) {
        Some((at, _)) => format!("{}…", &name[..at]),
        None => name.into(),
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Measured {
    name: String,
    config: Config,
    peak_mib: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Budget {
    ctx: u64,
    limit_gib: f64,
    tokens: f64,
    tflops: Option<f64>,
    /// 混合精度和全部 BF16：每層每字存幾個寬度那麼多的數
    act_per_layer: f64,
    act_per_layer_fp32: f64,
    /// 只有 autocast：權重另外轉一份 BF16 給運算用
    cast_copy_bytes: f64,
    logit_bytes: f64,
    measured: Vec<Measured>,
    now: Config,
}

impl Budget {
    pub(super) fn new(params: &Value) -> Self {
        let pos = |v: &Value| v.as_f64().filter(|v| v.is_finite() && *v > 0.0);
        let int = |v: &Value, d: u64| pos(v).map_or(d, |v| v.min(1e7) as u64);
        let measured = params["measured"]
            .as_array()
            .into_iter()
            .flatten()
            .take(16)
            .filter_map(|r| {
                let get = |k: &str| pos(&r[k]).map(|v| v.min(1e7) as u64);
                let config = Config {
                    vocab: get("vocab")?,
                    layers: get("layers")?,
                    width: get("width")?,
                    batch: get("batch")?,
                    seq: get("seq")?,
                    precision: precision(&r["precision"]),
                };
                Some(Measured {
                    name: short(r["name"].as_str().unwrap_or_default()),
                    config,
                    peak_mib: pos(&r["peak_mib"]),
                })
            })
            .collect();
        let start = &params["start"];
        let act = pos(&params["act_per_layer"]);
        Self {
            ctx: int(&params["ctx"], 1024),
            limit_gib: pos(&params["limit_gib"]).unwrap_or(16.0),
            tokens: pos(&params["tokens"]).unwrap_or(1e9),
            tflops: pos(&params["tflops"]),
            act_per_layer: act.unwrap_or(20.0),
            act_per_layer_fp32: pos(&params["act_per_layer_fp32"]).or(act).unwrap_or(17.0),
            cast_copy_bytes: pos(&params["cast_copy_bytes"]).unwrap_or(2.0),
            logit_bytes: pos(&params["logit_bytes"]).unwrap_or(12.0),
            measured,
            now: Config {
                vocab: int(&params["vocab"], 50_257),
                layers: int(&start["layers"], 12).min(48),
                width: int(&start["width"], 768).clamp(64, 4096),
                batch: int(&start["batch"], 8).min(128),
                seq: int(&start["seq"], 1024).clamp(64, 8192),
                precision: precision(&start["precision"]),
            },
        }
    }

    fn count(&self, k: Config) -> u64 {
        let d = k.width;
        // 一層：注意力 4d²+4d、前饋 8d²+5d、兩個 LayerNorm 4d
        k.vocab * d + self.ctx * d + k.layers * (12 * d * d + 13 * d) + 2 * d
    }

    fn params(&self) -> u64 {
        self.count(self.now)
    }

    /// 順序同 `PARTS`，單位 GiB
    fn blocks(&self, k: Config) -> [f64; 6] {
        let half = if k.precision == 2 { 0.5 } else { 1.0 };
        let n = self.count(k) as f64;
        let weights = n * 4.0 * half / GIB;
        let (each, bytes) = match k.precision {
            0 => (self.act_per_layer_fp32, 4.0),
            _ => (self.act_per_layer, 2.0),
        };
        let copy = match k.precision {
            1 => n * self.cast_copy_bytes / GIB,
            _ => 0.0,
        };
        let tokens = (k.batch * k.seq) as f64;
        let acts = tokens * (k.layers * k.width) as f64 * each * bytes / GIB;
        let logits = tokens * k.vocab as f64 * self.logit_bytes / GIB;
        [weights, weights, 2.0 * weights, copy, acts, logits]
    }

    fn gib(&self) -> [f64; 6] {
        self.blocks(self.now)
    }

    fn total(&self) -> f64 {
        self.gib().iter().sum()
    }

    fn biggest(&self) -> usize {
        let g = self.gib();
        (0..g.len())
            .max_by(|&a, &b| g[a].total_cmp(&g[b]))
            .unwrap_or(0)
    }

    fn time(&self) -> String {
        let Some(t) = self.tflops else {
            return "未量".into();
        };
        let s = 6.0 * self.params() as f64 * self.tokens / (t * 1e12);
        if s < 3600.0 {
            format!("{} 分", num(s / 60.0, 1))
        } else if s < 86_400.0 * 2.0 {
            format!("{} 小時", num(s / 3600.0, 1))
        } else {
            format!("{} 天", num(s / 86_400.0, 1))
        }
    }

    fn readout(&self) -> Vec<Line> {
        let total = self.total();
        let over = total > self.limit_gib;
        vec![
            line("參數量", commas(self.params()), Tone::Plain),
            line(
                "合計",
                format!(
                    "{} GiB／{} GiB{}",
                    num(total, 2),
                    num(self.limit_gib, 0),
                    if over { "，放不下" } else { "" }
                ),
                if over { Tone::Bad } else { Tone::Good },
            ),
            line("佔最多的", PARTS[self.biggest()], Tone::Plain),
            line("訓練時間", self.time(), Tone::Plain),
        ]
    }

    /// 量過的幾組（照名字併）：名字、[autocast, FP32] 各自的「算的／量到的」
    fn rows(&self) -> Vec<(String, [Option<String>; 2])> {
        let mut out: Vec<(String, [Option<String>; 2])> = vec![];
        for r in &self.measured {
            let k = r.config;
            let name = match r.name.starts_with("GPT-2") {
                true => r.name.clone(),
                false => format!("{} {} 層 {}", r.name, k.layers, commas(k.width))
                    .trim()
                    .into(),
            };
            let at = out.iter().position(|o| o.0 == name).unwrap_or_else(|| {
                out.push((name, [None, None]));
                out.len() - 1
            });
            let sum: f64 = self.blocks(k).iter().sum();
            let real = r
                .peak_mib
                .map_or_else(|| "放不下".into(), |v| num(v / 1024.0, 2));
            out[at].1[usize::from(k.precision == 0)] = Some(format!("{}／{real}", num(sum, 2)));
        }
        out
    }
}

impl Panel for Budget {
    fn parts(&self) -> Vec<Part> {
        let n = |v: u64| v as usize;
        let k = self.now;
        vec![Part {
            knobs: vec![
                slide("layers", "層數", 1, 48, n(k.layers)),
                Knob::Slide {
                    key: "width".into(),
                    label: "寬度".into(),
                    lo: 64.0,
                    hi: 4096.0,
                    step: 64.0,
                    v: k.width as f64,
                    text: commas(k.width),
                },
                slide("batch", "批次", 1, 128, n(k.batch)),
                Knob::Slide {
                    key: "seq".into(),
                    label: "序列長度".into(),
                    lo: 64.0,
                    hi: 8192.0,
                    step: 64.0,
                    v: k.seq as f64,
                    text: commas(k.seq),
                },
                Knob::Pick {
                    key: "precision".into(),
                    label: "精度".into(),
                    options: PRECISIONS.map(String::from).to_vec(),
                    at: k.precision,
                },
            ],
            lines: self.readout(),
        }]
    }

    fn height(&self, _part: usize, _w: f64) -> f64 {
        match self.rows().len() {
            0 => HEIGHT,
            n => HEIGHT + 56.0 + ROW * n as f64,
        }
    }

    fn prims(&self, _part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let g = self.gib();
        let total = self.total();
        // 長條的尺：放得下的時候照顯示卡的大小，爆掉照合計
        let axis = total.max(self.limit_gib);
        for (i, (label, v)) in PARTS.iter().zip(g).enumerate() {
            meter(
                &mut out,
                m,
                w,
                14.0 + i as f64 * 24.0,
                label,
                &format!("{} GiB", num(v, 2)),
                v / axis,
                (c.c.fg, if i >= 4 { c.z } else { c.c.accent }, c.c.fg),
                68.0,
            );
        }
        // 疊起來跟顯示卡比
        let (x0, span, y) = (10.0, w - 20.0, 170.0);
        let mut x = x0;
        for (i, v) in g.iter().enumerate() {
            let len = span * v / axis;
            let color = match i {
                4 => c.z,
                5 => mix(c.c.bg, c.z, 0.55),
                _ => mix(c.c.bg, c.c.accent, [1.0, 0.8, 0.6, 0.4][i]),
            };
            fill(&mut out, x, y, len, 14.0, color);
            x += len;
        }
        frame(&mut out, x0, y, span * self.limit_gib / axis, 14.0, c.c.fg);
        let over = total > self.limit_gib;
        text(
            &mut out,
            format!(
                "框是顯示卡的 {} GiB{}",
                num(self.limit_gib, 0),
                if over { "，超出的放不下" } else { "" }
            ),
            x0,
            y + 30.0,
            if over { c.z } else { c.c.muted },
            TextAlign::Left,
        );
        let rows = self.rows();
        if !rows.is_empty() {
            let (auto, full) = (w - 102.0, w - 10.0);
            let head = HEIGHT + 8.0;
            text(
                &mut out,
                "量過的（GiB）：算的／量到的",
                10.0,
                head,
                c.c.muted,
                TextAlign::Left,
            );
            let y = head + ROW;
            text(&mut out, "autocast", auto, y, c.c.muted, TextAlign::Right);
            text(&mut out, "FP32", full, y, c.c.muted, TextAlign::Right);
            for (i, (name, cells)) in rows.into_iter().enumerate() {
                let y = head + ROW * (i + 2) as f64;
                text(&mut out, name, 10.0, y, c.c.fg, TextAlign::Left);
                for (cell, x) in cells.into_iter().zip([auto, full]) {
                    let cell = cell.unwrap_or_else(|| "未量".into());
                    text(&mut out, cell, x, y, c.c.fg, TextAlign::Right);
                }
            }
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        let int = |lo: u64, hi: u64, step: u64| {
            ((v / step as f64).round().max(0.0) as u64 * step).clamp(lo, hi)
        };
        match key {
            "layers" => self.now.layers = int(1, 48, 1),
            "width" => self.now.width = int(64, 4096, 64),
            "batch" => self.now.batch = int(1, 128, 1),
            "seq" => self.now.seq = int(64, 8192, 64),
            "precision" => self.now.precision = index(v, 2),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        let k = self.now;
        json!({"layers": k.layers, "width": k.width, "batch": k.batch,
               "seq": k.seq, "precision": k.precision})
    }

    fn load(&mut self, v: &Value) {
        for key in ["layers", "width", "batch", "seq"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        self.now.precision = saved(v, "precision", 0, 2);
    }

    fn seen(&self) -> Vec<String> {
        let k = self.now;
        let mut out = vec![format!(
            "{} 層、寬 {}、批次 {}、長度 {}、{}",
            k.layers,
            commas(k.width),
            k.batch,
            commas(k.seq),
            PRECISIONS[k.precision]
        )];
        out.extend(
            PARTS
                .iter()
                .zip(self.gib())
                .map(|(p, v)| format!("{p} {} GiB", num(v, 2))),
        );
        out.extend(
            self.readout()
                .iter()
                .map(|l| format!("{} {}", l.label, l.value)),
        );
        out.extend(self.rows().into_iter().map(|(name, cells)| {
            let [auto, full] = cells.map(|c| c.unwrap_or_else(|| "未量".into()));
            format!("{name}（GiB，算的／量到的）：autocast {auto}、FP32 {full}")
        }));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：沒綁嵌入、autocast 漏掉副本或動到權重三塊、兩種精度用同一個暫存係數 → 紅
    #[test]
    fn gpt2_批八_跟定案的數字一樣() {
        let v2 = json!({"act_per_layer": 20, "act_per_layer_fp32": 17, "cast_copy_bytes": 2,
            "logit_bytes": 12, "start": {"batch": 8, "precision": "fp32"}});
        let mut b = Budget::new(&v2);
        assert_eq!(b.params(), 124_439_808);
        let two = |b: &Budget| b.gib().map(|v| num(v, 2));
        assert_eq!(two(&b), ["0.46", "0.46", "0.93", "0", "4.78", "4.6"]);
        assert_eq!(num(b.total(), 2), "11.24");
        b.set("precision", 1.0);
        assert_eq!(two(&b), ["0.46", "0.46", "0.93", "0.23", "2.81", "4.6"]);
        assert_eq!(num(b.total(), 2), "9.5");
        b.set("precision", 2.0);
        assert_eq!(two(&b), ["0.23", "0.23", "0.46", "0", "2.81", "4.6"]);
        assert_eq!(num(b.total(), 2), "8.34");
        b.set("batch", 1.0);
        let one = |b: &mut Budget, p: f64| {
            b.set("precision", p);
            num(b.total(), 2)
        };
        assert_eq!(
            (one(&mut b, 0.0), one(&mut b, 1.0)),
            ("3.03".into(), "3.01".into())
        );
        assert_eq!(b.readout()[3].value, "未量");
        b.set("batch", 128.0);
        b.set("seq", 8192.0);
        assert_eq!(b.readout()[1].tone, Tone::Bad);
        let row = |name: &str, precision: &str, peak: Value| {
            json!({"name": name, "layers": 4, "width": 192, "batch": 64, "seq": 256, "vocab": 68,
                   "precision": precision, "peak_mib": peak})
        };
        let params = json!({"tflops": 100, "measured": [
            row("A", "autocast", json!(589)), row("A", "fp32", json!(894)),
            row("GPT-2 批 4", "fp32", Value::Null)]});
        let mut m = Math::new("budget", &params).unwrap();
        let seen = m.seen();
        assert!(seen.iter().any(|l| l.starts_with("A 4 層 192")
            && l.contains("／0.58、FP32")
            && l.ends_with("／0.87")));
        assert!(seen.iter().any(|l| l.starts_with("GPT-2 批 4")
            && l.contains("autocast 未量")
            && l.ends_with("／放不下")));
        assert_eq!(short("GPT-2 124M"), "GPT-2 124M");
        assert_eq!(
            short("一二三四五六七八九十甲乙丙"),
            "一二三四五六七八九十甲乙…"
        );
        super::super::tests::clean(&m, 1);
        m.set("layers", 48.0);
        m.set("width", 4096.0);
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("budget", &params).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }
}
