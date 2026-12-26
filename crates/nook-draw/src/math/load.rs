//! 把 GPT-2 124M 放進自己的模型（weights-1）：檔裡的名字對到哪個零件、要不要轉置、切幾塊；
//! 參數加起來剛好 124,439,808。
use super::*;

const VOCAB: u64 = 50_257;
const WIDTH: u64 = 768;
const CONTEXT: u64 = 1024;
const HIDDEN: u64 = 4 * WIDTH;
const LAYERS: u64 = 12;
const ROW: f64 = 44.0;
const BAR: f64 = 46.0;

struct Name {
    file: &'static str,
    part: &'static str,
    shape: &'static str,
    turn: &'static str,
    cut: &'static str,
}

const fn name(
    file: &'static str,
    part: &'static str,
    shape: &'static str,
    turn: &'static str,
    cut: &'static str,
) -> Name {
    Name {
        file,
        part,
        shape,
        turn,
        cut,
    }
}

const NO: &str = "不用";
const NAMES: [Name; 11] = [
    name("wte.weight", "詞嵌入", "50257×768", NO, "不切"),
    name("wpe.weight", "位置嵌入", "1024×768", NO, "不切"),
    name(
        "h.N.ln_1",
        "注意力前的 Norm",
        "weight 768、bias 768",
        NO,
        "不切",
    ),
    name(
        "h.N.attn.c_attn.weight",
        "q、k、v",
        "768×2304",
        "要：檔裡是［輸入, 輸出］",
        "轉置後切成 q、k、v 三塊，各 768×768",
    ),
    name(
        "h.N.attn.c_attn.bias",
        "q、k、v 的偏移",
        "2304",
        NO,
        "切成三段，各 768",
    ),
    name(
        "h.N.attn.c_proj",
        "注意力輸出",
        "weight 768×768、bias 768",
        "weight 要",
        "不切",
    ),
    name(
        "h.N.ln_2",
        "前饋前的 Norm",
        "weight 768、bias 768",
        NO,
        "不切",
    ),
    name(
        "h.N.mlp.c_fc",
        "前饋第一層",
        "weight 768×3072、bias 3072",
        "weight 要，變 3072×768",
        "不切",
    ),
    name(
        "h.N.mlp.c_proj",
        "前饋第二層",
        "weight 3072×768、bias 768",
        "weight 要，變 768×3072",
        "不切",
    ),
    name("ln_f", "最後的 Norm", "weight 768、bias 768", NO, "不切"),
    name("（檔裡沒有 lm_head）", "輸出層", "共用詞嵌入", NO, "不切"),
];

/// 名字、個數、怎麼算出來的
fn shares() -> [(&'static str, u64, &'static str); 5] {
    [
        ("詞嵌入", VOCAB * WIDTH, "50257×768"),
        ("位置嵌入", CONTEXT * WIDTH, "1024×768"),
        (
            "注意力（12 層）",
            LAYERS * (WIDTH * 3 * WIDTH + 3 * WIDTH + WIDTH * WIDTH + WIDTH),
            "每層 q、k、v 和輸出，含偏移",
        ),
        (
            "前饋（12 層）",
            LAYERS * (WIDTH * HIDDEN + HIDDEN + HIDDEN * WIDTH + WIDTH),
            "每層兩層線性，含偏移",
        ),
        (
            "LayerNorm",
            LAYERS * 4 * WIDTH + 2 * WIDTH,
            "每層兩個，最後再一個",
        ),
    ]
}

fn total() -> u64 {
    shares().iter().map(|s| s.1).sum()
}

fn commas(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn percent(v: u64) -> String {
    let p = v as f64 * 100.0 / total() as f64;
    if p < 0.1 {
        "不到 0.1%".into()
    } else {
        format!("{}%", num(p, 1))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Load {
    /// 點到哪一列；一開始哪列都沒點
    row: Option<usize>,
    /// 點過的列才寫它放進哪裡：課文先問 768×2304 是什麼
    opened: [bool; NAMES.len()],
    part: usize,
}

impl Load {
    pub(super) fn new() -> Load {
        Load {
            row: None,
            opened: [false; NAMES.len()],
            part: 0,
        }
    }

    fn open(&mut self, i: usize) {
        self.row = Some(i);
        self.opened[i] = true;
    }

    fn draw_names(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        for (i, n) in NAMES.iter().enumerate() {
            let y = i as f64 * ROW;
            let on = self.row == Some(i);
            if on {
                fill(
                    out,
                    0.0,
                    y + 2.0,
                    w,
                    ROW - 4.0,
                    mix(c.c.bg, c.c.accent, 0.3),
                );
            }
            let tone = if on { c.c.accent } else { c.c.line };
            frame_w(
                out,
                1.0,
                y + 2.0,
                w - 2.0,
                ROW - 4.0,
                tone,
                if on { 2.5 } else { 1.0 },
            );
            text(out, n.file, 8.0, y + 15.0, c.c.muted, TextAlign::Left);
            let said = format!("→ {}", if self.opened[i] { n.part } else { "？" });
            text(out, said, w - 8.0, y + 30.0, c.c.fg, TextAlign::Right);
        }
    }

    fn draw_shares(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let top = shares().iter().map(|s| s.1).max().unwrap_or(1) as f64;
        for (i, (label, n, _)) in shares().iter().enumerate() {
            let y = i as f64 * BAR;
            let on = i == self.part;
            let tone = if on { c.c.accent } else { c.c.muted };
            text(out, *label, 0.0, y + 9.0, c.c.fg, TextAlign::Left);
            text(out, percent(*n), w, y + 9.0, c.c.fg, TextAlign::Right);
            // 再小也看得到一條
            let len = (w * *n as f64 / top).max(3.0);
            fill(out, 0.0, y + 20.0, len, 18.0, tone);
        }
        let said = format!("加起來 {}", commas(total()));
        let y = shares().len() as f64 * BAR + 12.0;
        text(out, said, 0.0, y, c.c.fg, TextAlign::Left);
    }
}

impl Panel for Load {
    fn parts(&self) -> Vec<Part> {
        let names = match self.row.map(|i| &NAMES[i]) {
            Some(n) => vec![
                line("檔裡的名字", n.file, Tone::Plain),
                line("放進", n.part, Tone::Good),
                line("形狀", n.shape, Tone::Plain),
                line(
                    "轉置",
                    n.turn,
                    if n.turn == NO {
                        Tone::Plain
                    } else {
                        Tone::Good
                    },
                ),
                line("切", n.cut, Tone::Plain),
            ],
            None => vec![line("名字對照", "點一列看它放進哪裡", Tone::Plain)],
        };
        let (label, count, how) = shares()[self.part];
        vec![
            Part {
                knobs: Vec::new(),
                lines: names,
            },
            Part {
                knobs: vec![Knob::Pick {
                    key: "part".into(),
                    label: "看哪一塊".into(),
                    options: shares().iter().map(|s| s.0.to_string()).collect(),
                    at: self.part,
                }],
                lines: vec![
                    line(label, commas(count), Tone::Good),
                    line("佔", percent(count), Tone::Plain),
                    line("怎麼來的", how, Tone::Plain),
                    line("總和", commas(total()), Tone::Plain),
                ],
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            0 => NAMES.len() as f64 * ROW,
            _ => shares().len() as f64 * BAR + 24.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_names(w, c, &mut out),
            1 => self.draw_shares(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn tap(&mut self, part: usize, _w: f64, _x: f64, y: f64) {
        if y < 0.0 {
            return;
        }
        let at = |h: f64| (y / h) as usize;
        match part {
            0 if at(ROW) < NAMES.len() => self.open(at(ROW)),
            1 if at(BAR) < shares().len() => self.part = at(BAR),
            _ => {}
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        let v = v.round().max(0.0) as usize;
        match key {
            "row" => self.open(v.min(NAMES.len() - 1)),
            "part" => self.part = v.min(shares().len() - 1),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        let opened: Vec<usize> = (0..NAMES.len()).filter(|&i| self.opened[i]).collect();
        json!({"row": self.row, "opened": opened, "part": self.part})
    }

    fn load(&mut self, v: &Value) {
        for i in v["opened"].as_array().into_iter().flatten() {
            if let Some(i) = i.as_u64().filter(|&i| i < NAMES.len() as u64) {
                self.opened[i as usize] = true;
            }
        }
        for key in ["row", "part"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        let (label, count, _) = shares()[self.part];
        let names = match self.row.map(|i| &NAMES[i]) {
            Some(n) => format!(
                "名字對照停在 {} → {}：形狀 {}，轉置{}，{}",
                n.file, n.part, n.shape, n.turn, n.cut
            ),
            None => "名字對照還沒點任何一列".to_string(),
        };
        vec![
            names,
            format!(
                "參數看的是{label}：{}（{}），總和 {}",
                commas(count),
                percent(count),
                commas(total())
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    #[test]
    fn parameters_add_up() {
        assert_eq!(commas(total()), "124,439,808");
        // 詞表佔三成一
        assert_eq!(percent(shares()[0].1), "31%");
    }

    #[test]
    fn tap_a_row_and_state_returns() {
        let mut m = Math::new("load", &Value::Null).unwrap();
        // 打開時看不到答案
        let all = format!("{:?}{:?}", m.parts(), m.seen());
        let c = &crate::chip_theme::WAVE;
        let drawn = format!(
            "{:?}",
            m.prims(0, 330.0, c, &qt_chart::render::text::FixedWidthMeasurer)
        );
        assert!(!all.contains("q、k、v 三") && !drawn.contains("q、k、v"));
        m.tap(0, 330.0, 5.0, ROW * 3.5);
        assert_eq!(m.parts()[0].lines[1].value, "q、k、v");
        m.tap(0, 330.0, 5.0, ROW * 7.5);
        assert_eq!(m.parts()[0].lines[1].value, "前饋第一層");
        m.tap(1, 330.0, 5.0, BAR * 4.5);
        clean(&m, 2);
        let mut n = Math::new("load", &Value::Null).unwrap();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }
}
