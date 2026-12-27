//! 只對回答那段算 loss（sft-1）：一筆資料切成 token，下面一排是右移一格的答案，算 loss 的才亮；
//! 再把三種遮法並排。例子是示意的切法，不用 `params`。
use super::*;

/// (名字, token, 題目有幾個)
const CASES: [(&str, &[&str], usize); 4] = [
    (
        "寫詩",
        &["寫", "春", "天", "花", "開", "鳥", "叫", "結尾"],
        3,
    ),
    (
        "翻譯",
        &["貓", "的", "英", "文", "是", "c", "at", "結尾"],
        5,
    ),
    ("算數", &["3", "＋", "4", "＝", "7", "結尾"], 4),
    // 課文先猜的那一筆：題目 2、回答 2、結尾。一開始停在 1，讓他自己拖
    ("代號", &["題1", "題2", "答1", "答2", "結尾"], 1),
];
/// 一格至少 44 寬，點得到
const CELL: f64 = 44.0;
const TALL: f64 = 34.0;
/// 一排：「看到」和「要猜」兩格
const BLOCK: f64 = 2.0 * TALL + 14.0;
const LABEL: f64 = 36.0;
const WAY: f64 = 62.0;
const WAYS: [&str; 3] = ["只遮題目（對）", "多遮一個", "沒遮"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Mask {
    case: usize,
    prompt: usize,
    /// 點到第幾格
    on: Option<usize>,
}

impl Mask {
    pub(super) fn new() -> Mask {
        Mask {
            case: 0,
            prompt: CASES[0].2,
            on: None,
        }
    }

    fn tokens(&self) -> &'static [&'static str] {
        CASES[self.case].1
    }

    /// 幾個位置：最後一個 token 後面沒東西可猜
    fn spots(&self) -> usize {
        self.tokens().len() - 1
    }

    /// 第 `i` 格要猜的是第 `i+1` 個 token；`way` 照 `WAYS`
    fn counted(&self, way: usize, i: usize) -> bool {
        match way {
            0 => i + 1 >= self.prompt,
            1 => i + 1 > self.prompt,
            _ => true,
        }
    }

    fn count(&self, way: usize) -> usize {
        (0..self.spots()).filter(|&i| self.counted(way, i)).count()
    }

    /// 放得下幾欄
    fn cols(w: f64) -> usize {
        (((w - LABEL) / CELL).floor() as usize).max(1)
    }

    fn rows(&self, w: f64) -> usize {
        self.spots().div_ceil(Self::cols(w))
    }

    fn hit(&self, w: f64, x: f64, y: f64) -> Option<usize> {
        if x < LABEL || y < 0.0 {
            return None;
        }
        let col = ((x - LABEL) / CELL) as usize;
        let i = (y / BLOCK) as usize * Self::cols(w) + col;
        (col < Self::cols(w) && i < self.spots()).then_some(i)
    }

    /// 一格：`lit` 亮底粗框，不亮寫「不算」
    fn target(
        &self,
        at: (f64, f64),
        width: f64,
        i: usize,
        lit: bool,
        c: &WaveColors,
        out: &mut Vec<Prim>,
    ) {
        let (x, y) = at;
        let cx = x + width / 2.0;
        let cy = y + TALL / 2.0;
        if lit {
            fill(out, x + 1.0, y, width - 2.0, TALL, mix(c.c.bg, c.z, 0.45));
            frame_w(out, x + 1.0, y, width - 2.0, TALL, c.z, 2.0);
            text(out, self.tokens()[i + 1], cx, cy, c.c.fg, TextAlign::Center);
        } else {
            frame(out, x + 1.0, y, width - 2.0, TALL, c.c.line);
            text(out, "不算", cx, cy, c.c.muted, TextAlign::Center);
        }
    }

    fn draw_row(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let cols = Self::cols(w);
        for row in 0..self.rows(w) {
            let top = row as f64 * BLOCK;
            text(
                out,
                "看到",
                0.0,
                top + TALL / 2.0,
                c.c.muted,
                TextAlign::Left,
            );
            let below = top + TALL + 4.0;
            text(
                out,
                "要猜",
                0.0,
                below + TALL / 2.0,
                c.c.muted,
                TextAlign::Left,
            );
            for col in 0..cols {
                let i = row * cols + col;
                if i >= self.spots() {
                    break;
                }
                let x = LABEL + col as f64 * CELL;
                // 題目、回答兩色；回答那格另外加框，不只靠顏色
                let answer = i >= self.prompt;
                let base = if answer { c.c.accent } else { c.c.muted };
                fill(out, x + 1.0, top, CELL - 2.0, TALL, mix(c.c.bg, base, 0.35));
                if answer {
                    frame(out, x + 1.0, top, CELL - 2.0, TALL, c.c.accent);
                }
                let mid = x + CELL / 2.0;
                text(
                    out,
                    self.tokens()[i],
                    mid,
                    top + TALL / 2.0,
                    c.c.fg,
                    TextAlign::Center,
                );
                self.target((x, below), CELL, i, self.counted(0, i), c, out);
                if self.on == Some(i) {
                    frame_w(
                        out,
                        x,
                        top - 1.0,
                        CELL,
                        below + TALL - top + 2.0,
                        c.c.fg,
                        2.0,
                    );
                }
            }
        }
        let y = self.rows(w) as f64 * BLOCK + 10.0;
        let said = format!("題目 {} 個（灰）　回答（有框）", self.prompt);
        text(out, said, 0.0, y, c.c.muted, TextAlign::Left);
    }

    fn draw_ways(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let width = ((w - 2.0) / self.spots() as f64).min(CELL);
        for (way, name) in WAYS.into_iter().enumerate() {
            let top = way as f64 * WAY;
            let said = format!("{name}：算 {} 格", self.count(way));
            text(out, said, 0.0, top + 9.0, c.c.fg, TextAlign::Left);
            for i in 0..self.spots() {
                let x = 1.0 + i as f64 * width;
                self.target((x, top + 20.0), width, i, self.counted(way, i), c, out);
            }
        }
    }

    /// 點到的那格在猜什麼
    fn guess(&self, i: usize) -> String {
        format!(
            "看到「{}」猜「{}」：{}",
            self.tokens()[..=i].concat(),
            self.tokens()[i + 1],
            if self.counted(0, i) { "算" } else { "不算" }
        )
    }
}

impl Panel for Mask {
    fn parts(&self) -> Vec<Part> {
        let case = || Knob::Pick {
            key: "case".into(),
            label: "哪一筆".into(),
            options: CASES.iter().map(|k| k.0.to_string()).collect(),
            at: self.case,
        };
        // 兩段都能調（滑桿的 key 不能重複）
        let prompt = |key: &str| Knob::Slide {
            key: key.into(),
            label: "題目有幾個 token".into(),
            lo: 1.0,
            hi: self.spots() as f64,
            step: 1.0,
            v: self.prompt as f64,
            text: self.prompt.to_string(),
        };
        let spot = Knob::Slide {
            key: "on".into(),
            label: "看第幾格".into(),
            lo: 0.0,
            hi: self.spots() as f64,
            step: 1.0,
            v: self.on.map_or(0, |i| i + 1) as f64,
            text: self.on.map_or("沒選".into(), |i| (i + 1).to_string()),
        };
        let picked = match self.on {
            Some(i) => line(
                "這一格",
                self.guess(i),
                if self.counted(0, i) {
                    Tone::Good
                } else {
                    Tone::Plain
                },
            ),
            None => line("這一格", "點一格看它猜什麼", Tone::Plain),
        };
        let first = self.tokens()[self.prompt];
        let extra = self.prompt - 1;
        vec![
            Part {
                knobs: vec![case(), prompt("prompt"), spot],
                lines: vec![
                    line(
                        "算 loss",
                        format!("{} 格（共 {} 格）", self.count(0), self.spots()),
                        Tone::Plain,
                    ),
                    picked,
                ],
            },
            Part {
                knobs: vec![case(), prompt("prompt2")],
                lines: vec![
                    line("只遮題目", "回答每一個都學得到", Tone::Good),
                    line(
                        "多遮一個",
                        format!("回答第一個「{first}」學不到"),
                        Tone::Bad,
                    ),
                    line(
                        "沒遮",
                        if extra == 0 {
                            "題目只有 1 個，沒差".to_string()
                        } else {
                            format!("題目裡的 {extra} 格也在學")
                        },
                        if extra == 0 { Tone::Plain } else { Tone::Bad },
                    ),
                ],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        match part {
            0 => self.rows(w) as f64 * BLOCK + 22.0,
            _ => WAYS.len() as f64 * WAY,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_row(w, c, &mut out),
            1 => self.draw_ways(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, y: f64) {
        if part == 0 {
            if let Some(i) = self.hit(w, x, y) {
                self.on = Some(i);
            }
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        if !v.is_finite() {
            return;
        }
        let v = v.round().max(0.0) as usize;
        match key {
            "case" => {
                self.case = v.min(CASES.len() - 1);
                self.prompt = CASES[self.case].2;
                self.on = None;
            }
            "prompt" | "prompt2" => self.prompt = v.clamp(1, self.spots()),
            "on" => self.on = v.min(self.spots()).checked_sub(1),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"case": self.case, "prompt": self.prompt, "on": self.on.map_or(0, |i| i + 1)})
    }

    fn load(&mut self, v: &Value) {
        // case 先放：換例子會重設題目長度
        for key in ["case", "prompt", "on"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        let target: Vec<&str> = (0..self.spots())
            .map(|i| {
                if self.counted(0, i) {
                    self.tokens()[i + 1]
                } else {
                    "不算"
                }
            })
            .collect();
        let mut out = vec![
            format!(
                "{}：token [{}]，題目 {} 個",
                CASES[self.case].0,
                self.tokens().join("、"),
                self.prompt
            ),
            format!(
                "要猜那排 [{}]，算 loss {} 格",
                target.join("、"),
                self.count(0)
            ),
        ];
        if let Some(i) = self.on {
            out.push(self.guess(i));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    fn new() -> Math {
        Math::new("mask", &Value::Null).unwrap()
    }

    #[test]
    fn the_lesson_guess_is_dragged_not_shown() {
        let mut m = new();
        m.set("case", 3.0);
        assert_eq!(m.save()["prompt"], json!(1));
        // 第二段也有滑桿可以拖到課文的 2
        m.set("prompt2", 2.0);
        assert_eq!(m.parts()[1].lines[1].value, "回答第一個「答1」學不到");
        assert_eq!(m.seen()[1], "要猜那排 [不算、答1、答2、結尾]，算 loss 3 格");
    }

    #[test]
    fn three_ways_to_mask() {
        // [p1, p2, a1, a2, 結尾]、題目長 2 → [不算, a1, a2, 結尾]
        let m = Mask {
            case: 0,
            prompt: 2,
            on: None,
        };
        let lit: Vec<bool> = (0..4).map(|i| m.counted(0, i)).collect();
        assert_eq!(lit, [false, true, true, true]);
        let lit: Vec<bool> = (0..4).map(|i| m.counted(1, i)).collect();
        assert_eq!(lit, [false, false, true, true]);
        assert!((0..4).all(|i| m.counted(2, i)));
    }

    #[test]
    fn tap_wraps_to_the_next_row() {
        let mut m = new();
        // 330 寬一排 6 格，第 7 格在第二排第一個
        m.tap(0, 330.0, LABEL + 1.0, BLOCK + 1.0);
        assert_eq!(m.save()["on"], json!(7));
        assert_eq!(
            m.parts()[0].lines[1].value,
            "看到「寫春天花開鳥叫」猜「結尾」：算"
        );
        m.tap(0, 330.0, 5.0, 5.0);
        assert_eq!(m.save()["on"], json!(7));
    }

    #[test]
    fn length_follows_the_case_and_state_returns() {
        let mut m = new();
        m.set("prompt", 99.0);
        assert_eq!(m.save()["prompt"], json!(7));
        m.set("case", 2.0);
        assert_eq!(m.save()["prompt"], json!(4));
        m.set("prompt", 1.0);
        assert_eq!(m.parts()[1].lines[2].value, "題目只有 1 個，沒差");
        m.set("on", 2.0);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
        clean(&n, 2);
    }
}
