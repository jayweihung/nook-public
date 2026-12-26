//! 交叉熵（math-10）：−ln p 的曲線、8 根分數指定哪個字是對的、詞表大小和起始 loss。
use super::deriv::Axes;
use super::softmax::{self, Scores};
use super::*;

/// p 拉到這裡為止（0 的 loss 是無限大）
const P_LO: f64 = 0.001;
/// 曲線圖的 loss 上限（−ln 0.001 ＝ 6.9）
const L_HI: f64 = 7.0;
const VOCAB: [(u32, &str); 3] = [(27, "27 個字母"), (50257, "GPT-2"), (128256, "Llama 3")];
const ROW_H: f64 = 56.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Xent {
    scores: Scores,
    p: f64,
    y: usize,
    v: usize,
    /// 抓到第幾段的什麼
    grab: Option<(usize, usize)>,
}

fn plot_h(w: f64) -> f64 {
    (w * 0.7).min(280.0)
}

fn axes(w: f64) -> Axes {
    Axes::new(w, plot_h(w), (0.0, 1.0), (0.0, L_HI))
}

fn ln_v(i: usize) -> f64 {
    f64::from(VOCAB[i].0).ln()
}

impl Xent {
    pub(super) fn new(params: &Value) -> Option<Xent> {
        Some(Xent {
            scores: Scores::new(params)?,
            p: 0.25,
            y: 0,
            v: 0,
            grab: None,
        })
    }

    fn word(&self) -> &str {
        &self.scores.words[self.y]
    }

    fn loss(&self) -> f64 {
        softmax::lse(&self.scores.z) - self.scores.z[self.y]
    }

    fn draw_curve(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let a = axes(w);
        for l in [0.0, 2.0, 4.0, 6.0] {
            let y = a.at(0.0, l).1;
            segment(out, (a.left, y), (a.left + a.w, y), c.c.line, 1.0, false);
            text(out, num(l, 0), a.left - 6.0, y, c.c.muted, TextAlign::Right);
        }
        for p in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let x = a.at(p, 0.0).0;
            let below = a.top + a.h + 12.0;
            // 最右邊那個靠右寫
            let align = if p == 1.0 {
                TextAlign::Right
            } else {
                TextAlign::Center
            };
            text(out, num(p, 2), x, below, c.c.muted, align);
        }
        text(
            out,
            "直：loss　橫：正確字的機率 p",
            a.left + a.w,
            a.top + 4.0,
            c.c.muted,
            TextAlign::Right,
        );
        // 左邊很陡：點照對數排
        let pts: Vec<(f64, f64)> = (0..=120)
            .map(|i| {
                let p = P_LO.powf(1.0 - f64::from(i) / 120.0);
                (p, -p.ln())
            })
            .collect();
        a.path(out, &pts, c.c.accent, 2.5, false);
        let at = a.at(self.p, -self.p.ln());
        segment(out, at, (at.0, a.top + a.h), c.z, 1.0, true);
        segment(out, at, (a.left, at.1), c.z, 1.0, true);
        dot_at(out, at.0, at.1, 6.0, c.c.fg);
    }

    fn draw_vocab(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let full = w - 16.0 - 56.0;
        for (i, (v, name)) in VOCAB.iter().enumerate() {
            let y = 8.0 + ROW_H * i as f64;
            let on = i == self.v;
            let label = format!("{name}：V＝{v}");
            let color = if on { c.c.fg } else { c.c.muted };
            text(out, label, 8.0, y + 8.0, color, TextAlign::Left);
            let long = ln_v(i) / ln_v(VOCAB.len() - 1) * full;
            let tone = if on {
                c.z
            } else {
                mix(c.c.bg, c.c.accent, 0.55)
            };
            fill(out, 8.0, y + 20.0, long, 20.0, tone);
            text(
                out,
                num(ln_v(i), 2),
                16.0 + long,
                y + 30.0,
                color,
                TextAlign::Left,
            );
        }
    }
}

impl Panel for Xent {
    fn parts(&self) -> Vec<Part> {
        let p = softmax::softmax(&self.scores.z, 1.0);
        vec![
            Part {
                knobs: vec![Knob::Slide {
                    key: "p".into(),
                    label: "p".into(),
                    lo: P_LO,
                    hi: 1.0,
                    step: 0.001,
                    v: self.p,
                    text: num(self.p, 3),
                }],
                lines: vec![line("loss＝−ln p", num(-self.p.ln(), 3), Tone::Plain)],
            },
            Part {
                knobs: vec![Knob::Pick {
                    key: "y".into(),
                    label: "正確的字".into(),
                    options: self.scores.words.clone(),
                    at: self.y,
                }],
                lines: vec![
                    line(
                        &format!("「{}」的機率", self.word()),
                        num(p[self.y], 3),
                        Tone::Plain,
                    ),
                    line("loss", num(self.loss(), 3), Tone::Plain),
                ],
            },
            Part {
                knobs: vec![Knob::Pick {
                    key: "v".into(),
                    label: "詞表大小".into(),
                    options: VOCAB.iter().map(|v| v.0.to_string()).collect(),
                    at: self.v,
                }],
                lines: vec![
                    line(
                        "每個字都猜一樣",
                        format!("1/{}", VOCAB[self.v].0),
                        Tone::Plain,
                    ),
                    line("起始 loss＝ln V", num(ln_v(self.v), 2), Tone::Good),
                ],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 => plot_h(w),
            1 => softmax::BARS_H,
            _ => 8.0 + ROW_H * VOCAB.len() as f64,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_curve(w, c, &mut out),
            1 => {
                let p = softmax::softmax(&self.scores.z, 1.0);
                self.scores.draw(&mut out, w, &p, self.y, c.z, c);
            }
            2 => self.draw_vocab(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, y: f64) {
        match part {
            1 => {
                if let Some(i) = softmax::column(w, x) {
                    self.y = i;
                }
            }
            2 => {
                let i = ((y - 8.0) / ROW_H).floor();
                if (0.0..VOCAB.len() as f64).contains(&i) {
                    self.v = i as usize;
                }
            }
            _ => {}
        }
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        self.grab = match part {
            0 => {
                let at = axes(w).at(self.p, -self.p.ln());
                near(&[at], x, y).map(|_| (0, 0))
            }
            1 => self.scores.grab(w, x, y).map(|i| (1, i)),
            _ => None,
        };
        self.grab.is_some()
    }

    fn drag(&mut self, _part: usize, w: f64, x: f64, y: f64) {
        match self.grab {
            Some((0, _)) => self.set("p", (axes(w).back(x) * 1000.0).round() / 1000.0),
            Some((_, i)) => self.scores.drag(i, y),
            None => {}
        }
    }

    fn up(&mut self) {
        self.grab = None;
    }

    fn set(&mut self, key: &str, v: f64) {
        let pick = |n: usize| v.round().clamp(0.0, (n - 1) as f64) as usize;
        match key {
            "p" => self.p = v.clamp(P_LO, 1.0),
            "y" => self.y = pick(softmax::N),
            "v" => self.v = pick(VOCAB.len()),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({ "p": self.p, "y": self.y, "v": self.v, "z": self.scores.z })
    }

    fn load(&mut self, v: &Value) {
        for key in ["p", "y", "v"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        self.scores.load(&v["z"]);
    }

    fn seen(&self) -> Vec<String> {
        vec![
            format!("p={}，loss={}", num(self.p, 3), num(-self.p.ln(), 3)),
            format!(
                "正確的字「{}」，分數 {}，loss={}",
                self.word(),
                num(self.scores.z[self.y], 1),
                num(self.loss(), 3)
            ),
            format!(
                "詞表 {}，起始 loss={}",
                VOCAB[self.v].0,
                num(ln_v(self.v), 2)
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    fn new() -> Math {
        Math::new("xent", &softmax::tests::params()).unwrap()
    }

    fn value(m: &Math, part: usize, i: usize) -> String {
        m.parts()[part].lines[i].value.clone()
    }

    #[test]
    fn quiz_numbers() {
        let mut m = new();
        assert_eq!(value(&m, 0, 0), "1.386");
        m.set("v", 1.0);
        assert_eq!(value(&m, 2, 1), "10.82");
        m.set("v", 0.0);
        assert_eq!(value(&m, 2, 1), "3.3");
    }

    #[test]
    fn raising_the_right_score_lowers_loss() {
        let mut m = new();
        m.set("y", 2.0);
        let before: f64 = value(&m, 1, 1).parse().unwrap();
        let w = 330.0;
        // 第 3 根分數是 0：抓中線往上拖
        let x = softmax::middle(w, 2);
        let zero = (0..300)
            .map(f64::from)
            .find(|&y| m.down(1, w, x, y))
            .unwrap();
        m.drag(1, w, x, zero - 60.0);
        m.up();
        assert!(value(&m, 1, 1).parse::<f64>().unwrap() < before);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }

    #[test]
    fn drags_along_the_curve_and_stays_finite() {
        let mut m = new();
        let w = 330.0;
        let (x, y) = axes(w).at(0.25, -(0.25f64.ln()));
        assert!(m.down(0, w, x, y));
        m.drag(0, w, -100.0, 0.0);
        m.up();
        assert_eq!(value(&m, 0, 0), "6.908");
        for w in [330.0, 800.0] {
            for part in 0..3 {
                let p = m.prims(part, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                let all = format!("{p:?}");
                assert!(!all.contains("NaN") && !all.contains("inf"), "{all}");
            }
        }
    }
}
