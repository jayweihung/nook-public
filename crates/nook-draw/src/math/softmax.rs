//! softmax 和溫度（math-09）：拖 8 根分數看機率、全部加同一個數、分數大到溢位。
use super::*;

pub(super) const N: usize = 8;
/// 拖得到的分數範圍
pub(super) const LO: f64 = -5.0;
pub(super) const HI: f64 = 5.0;
const T_LO: f64 = 0.05;
const T_HI: f64 = 5.0;
const SHIFT: f64 = 100.0;
const BIG: f64 = 1000.0;

/// 分數長條的上緣和高度（中間是 0）
const TOP: f64 = 40.0;
const SCORE_H: f64 = 140.0;
/// 字那一行
pub(super) const WORDS_Y: f64 = TOP + SCORE_H + 24.0;
const PROB_BASE: f64 = WORDS_Y + 108.0;
const PROB_H: f64 = 76.0;
pub(super) const BARS_H: f64 = PROB_BASE + 10.0;
const SIDE: f64 = 8.0;

/// 8 個字和它們的分數；交叉熵那課也用這份
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Scores {
    pub(super) words: Vec<String>,
    pub(super) z: [f64; N],
    /// 要接下去的那句，當圖的標題；沒給就不寫
    prompt: Option<String>,
}

fn slot(w: f64) -> f64 {
    ((w - 2.0 * SIDE) / N as f64).max(1.0)
}

pub(super) fn middle(w: f64, i: usize) -> f64 {
    SIDE + slot(w) * (i as f64 + 0.5)
}

/// 分數 → 像素 y
fn level(z: f64) -> f64 {
    TOP + (HI - z) / (HI - LO) * SCORE_H
}

/// 像素 y → 分數（0.1 一格）
fn score_at(y: f64) -> f64 {
    let z = HI - (y - TOP) / SCORE_H * (HI - LO);
    (z * 10.0).round().clamp(LO * 10.0, HI * 10.0) / 10.0
}

/// 哪一欄
pub(super) fn column(w: f64, x: f64) -> Option<usize> {
    let i = ((x - SIDE) / slot(w)).floor();
    (0.0..N as f64).contains(&i).then_some(i as usize)
}

impl Scores {
    pub(super) fn new(params: &Value) -> Option<Scores> {
        let words: Vec<String> = params["words"]
            .as_array()?
            .iter()
            .map(|w| w.as_str().map(str::to_string))
            .collect::<Option<_>>()?;
        let z = eight(&params["logits"])?;
        let prompt = params["prompt"].as_str().map(str::to_string);
        (words.len() == N).then_some(Scores { words, z, prompt })
    }

    /// 抓在長條的頂端附近 → 第幾根
    pub(super) fn grab(&self, w: f64, x: f64, y: f64) -> Option<usize> {
        column(w, x).filter(|&i| (y - level(self.z[i])).abs() <= GRAB)
    }

    pub(super) fn drag(&mut self, i: usize, y: f64) {
        self.z[i] = score_at(y);
    }

    pub(super) fn load(&mut self, v: &Value) {
        if let Some(z) = eight(v) {
            self.z = z;
        }
    }

    /// 上面是分數（拖得動）、下面是機率；`on` 那根用 `color`
    pub(super) fn draw(
        &self,
        out: &mut Vec<Prim>,
        w: f64,
        p: &[f64],
        on: usize,
        color: u32,
        c: &WaveColors,
    ) {
        let zero = level(0.0);
        if let Some(prompt) = &self.prompt {
            let title = format!("「{prompt}」下一個字？");
            text(out, title, SIDE, 9.0, c.c.fg, TextAlign::Left);
        }
        segment(out, (SIDE, zero), (w - SIDE, zero), c.c.muted, 1.0, false);
        let wide = (slot(w) * 0.6).min(44.0);
        for (i, &z) in self.z.iter().enumerate() {
            let x = middle(w, i);
            let tone = if i == on {
                color
            } else {
                mix(c.c.bg, c.c.accent, 0.55)
            };
            let y = level(z);
            fill(
                out,
                x - wide / 2.0,
                y.min(zero),
                wide,
                (y - zero).abs(),
                tone,
            );
            fill(out, x - wide / 2.0, y - 2.0, wide, 4.0, c.c.fg);
            let above = if z < 0.0 { y + 12.0 } else { y - 11.0 };
            text(out, num(z, 1), x, above, c.c.fg, TextAlign::Center);
            text(
                out,
                self.words[i].as_str(),
                x,
                WORDS_Y,
                c.c.fg,
                TextAlign::Center,
            );
        }
        probabilities(out, w, p, PROB_BASE, PROB_H, on, color, c);
    }
}

/// 一排機率長條，`base` 是底線
#[allow(clippy::too_many_arguments)]
fn probabilities(
    out: &mut Vec<Prim>,
    w: f64,
    p: &[f64],
    base: f64,
    height: f64,
    on: usize,
    color: u32,
    c: &WaveColors,
) {
    segment(out, (SIDE, base), (w - SIDE, base), c.c.line, 1.0, false);
    let wide = (slot(w) * 0.6).min(44.0);
    for (i, &p) in p.iter().enumerate() {
        let x = middle(w, i);
        let h = p * height;
        let tone = if i == on {
            color
        } else {
            mix(c.c.bg, c.c.accent, 0.55)
        };
        fill(out, x - wide / 2.0, base - h, wide, h, tone);
        text(
            out,
            percent(p),
            x,
            base - h - 10.0,
            c.c.muted,
            TextAlign::Center,
        );
    }
}

/// 窄欄放得下：10% 以上不寫小數
pub(super) fn percent(p: f64) -> String {
    let v = p * 100.0;
    if v > 0.0 && v < 0.1 {
        // 寫「<0.1%」的話，手機上相鄰兩欄的字會黏在一起
        "≈0%".into()
    } else {
        format!("{}%", num(v, if v < 10.0 { 1 } else { 0 }))
    }
}

pub(super) fn eight(v: &Value) -> Option<[f64; N]> {
    let a: Vec<f64> = v
        .as_array()?
        .iter()
        .map(|x| x.as_f64().filter(|x| x.is_finite()))
        .collect::<Option<_>>()?;
    Some(<[f64; N]>::try_from(a).ok()?.map(|x| x.clamp(LO, HI)))
}

fn top(z: &[f64]) -> f64 {
    z.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}

/// 穩定版：log Σ eᶻ，先減掉最大值
pub(super) fn lse(z: &[f64]) -> f64 {
    let m = top(z);
    m + z.iter().map(|x| (x - m).exp()).sum::<f64>().ln()
}

pub(super) fn softmax(z: &[f64], t: f64) -> Vec<f64> {
    let z: Vec<f64> = z.iter().map(|x| x / t).collect();
    let all = lse(&z);
    z.iter().map(|x| (x - all).exp()).collect()
}

/// 天真版：直接算 eᶻ；加起來存不下 → None
fn naive(z: &[f64]) -> Option<Vec<f64>> {
    let e: Vec<f64> = z.iter().map(|x| x.exp()).collect();
    let sum: f64 = e.iter().sum();
    sum.is_finite().then(|| e.iter().map(|x| x / sum).collect())
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Softmax {
    scores: Scores,
    sel: usize,
    temp: f64,
    shift: f64,
    /// 第三段第一根拉到多大
    big: f64,
    grab: Option<usize>,
}

impl Softmax {
    pub(super) fn new(params: &Value) -> Option<Softmax> {
        Some(Softmax {
            scores: Scores::new(params)?,
            sel: 0,
            temp: 1.0,
            shift: 0.0,
            big: 10.0,
            grab: None,
        })
    }

    fn word(&self, i: usize) -> &str {
        &self.scores.words[i]
    }

    fn shifted(&self) -> Vec<f64> {
        self.scores.z.iter().map(|z| z + self.shift).collect()
    }

    fn stretched(&self) -> Vec<f64> {
        let mut z = self.scores.z.to_vec();
        z[0] = self.big;
        z
    }

    fn draw_shifted(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let z = self.shifted();
        let lo = z.iter().copied().fold(0.0f64, f64::min);
        let hi = top(&z).max(0.0);
        // 高度跟著分數自己縮放：看得出大家一起上移、差距沒變
        let unit = 90.0 / (hi - lo).max(1.0);
        let zero = 22.0 + hi * unit;
        let wide = (slot(w) * 0.6).min(44.0);
        segment(out, (SIDE, zero), (w - SIDE, zero), c.c.muted, 1.0, false);
        for (i, &v) in z.iter().enumerate() {
            let x = middle(w, i);
            let y = zero - v * unit;
            let tone = mix(c.c.bg, c.c.accent, 0.55);
            fill(
                out,
                x - wide / 2.0,
                y.min(zero),
                wide,
                (y - zero).abs(),
                tone,
            );
            let above = if v < 0.0 { y + 11.0 } else { y - 10.0 };
            let digits = if v.abs() < 10.0 { 1 } else { 0 };
            text(out, num(v, digits), x, above, c.c.fg, TextAlign::Center);
            text(out, self.word(i), x, 140.0, c.c.fg, TextAlign::Center);
        }
        let p = softmax(&z, 1.0);
        probabilities(out, w, &p, 250.0, PROB_H, N, c.c.accent, c);
    }

    fn draw_big(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let z = self.stretched();
        text(out, "天真版", SIDE, 14.0, c.c.fg, TextAlign::Left);
        match naive(&z) {
            Some(p) => probabilities(out, w, &p, 100.0, 60.0, 0, c.c.accent, c),
            None => text(out, "溢位，算不出來", w / 2.0, 64.0, c.x, TextAlign::Center),
        }
        text(
            out,
            "穩定版（先減掉最大值）",
            SIDE,
            122.0,
            c.c.fg,
            TextAlign::Left,
        );
        let p = softmax(&z, 1.0);
        probabilities(out, w, &p, 208.0, 60.0, 0, c.c.accent, c);
        for i in 0..N {
            text(
                out,
                self.word(i),
                middle(w, i),
                224.0,
                c.c.fg,
                TextAlign::Center,
            );
        }
    }
}

impl Panel for Softmax {
    fn parts(&self) -> Vec<Part> {
        let z = &self.scores.z;
        let p = softmax(z, self.temp);
        let first = vec![
            line("選到", self.word(self.sel), Tone::Plain),
            line("分數", num(z[self.sel], 1), Tone::Plain),
            line("機率", num(p[self.sel], 3), Tone::Plain),
            line("全部加起來", num(p.iter().sum(), 3), Tone::Plain),
        ];
        let before = softmax(z, 1.0)[self.sel];
        let after = softmax(&self.shifted(), 1.0)[self.sel];
        let second = vec![
            line("每個分數都加", num(self.shift, 0), Tone::Plain),
            line(
                &format!("「{}」沒加之前", self.word(self.sel)),
                num(before, 3),
                Tone::Plain,
            ),
            line("加了之後", num(after, 3), Tone::Good),
        ];
        let big = self.stretched();
        let third = vec![
            match naive(&big) {
                Some(p) => line("天真版第一根", num(p[0], 3), Tone::Plain),
                None => line("天真版", "溢位，算不出來", Tone::Bad),
            },
            line("穩定版第一根", num(softmax(&big, 1.0)[0], 3), Tone::Good),
            line("log-sum-exp", num(lse(&big), 3), Tone::Plain),
        ];
        vec![
            Part {
                knobs: vec![
                    Knob::Slide {
                        key: "val".into(),
                        label: format!("「{}」的分數", self.word(self.sel)),
                        lo: LO,
                        hi: HI,
                        step: 0.1,
                        v: z[self.sel],
                        text: num(z[self.sel], 1),
                    },
                    Knob::Slide {
                        key: "temp".into(),
                        label: "溫度".into(),
                        lo: T_LO.log10(),
                        hi: T_HI.log10(),
                        step: 0.01,
                        v: self.temp.log10(),
                        text: num(self.temp, 2),
                    },
                ],
                lines: first,
            },
            Part {
                knobs: vec![Knob::Slide {
                    key: "shift".into(),
                    label: "全部加".into(),
                    lo: 0.0,
                    hi: SHIFT,
                    step: 1.0,
                    v: self.shift,
                    text: num(self.shift, 0),
                }],
                lines: second,
            },
            Part {
                knobs: vec![Knob::Slide {
                    key: "big".into(),
                    label: format!("「{}」拉到", self.word(0)),
                    lo: 0.0,
                    hi: BIG,
                    step: 10.0,
                    v: self.big,
                    text: num(self.big, 0),
                }],
                lines: third,
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            0 => BARS_H,
            1 => 260.0,
            _ => 236.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => {
                let p = softmax(&self.scores.z, self.temp);
                self.scores.draw(&mut out, w, &p, self.sel, c.z, c);
            }
            1 => self.draw_shifted(w, c, &mut out),
            2 => self.draw_big(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn tap(&mut self, part: usize, w: f64, x: f64, _y: f64) {
        if part == 0 {
            if let Some(i) = column(w, x) {
                self.sel = i;
            }
        }
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        self.grab = (part == 0).then(|| self.scores.grab(w, x, y)).flatten();
        if let Some(i) = self.grab {
            self.sel = i;
        }
        self.grab.is_some()
    }

    fn drag(&mut self, _part: usize, _w: f64, _x: f64, y: f64) {
        if let Some(i) = self.grab {
            self.scores.drag(i, y);
        }
    }

    fn up(&mut self) {
        self.grab = None;
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "val" => self.scores.z[self.sel] = v.clamp(LO, HI),
            // 指數換回溫度，兩位小數：撥得出剛好的 0.5 和 1
            "temp" => {
                let t = 10f64.powf(v.clamp(T_LO.log10(), T_HI.log10()));
                self.temp = (t * 100.0).round() / 100.0;
            }
            "shift" => self.shift = v.clamp(0.0, SHIFT).round(),
            "big" => self.big = v.clamp(0.0, BIG).round(),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "z": self.scores.z, "sel": self.sel, "temp": self.temp,
            "shift": self.shift, "big": self.big,
        })
    }

    fn load(&mut self, v: &Value) {
        self.scores.load(&v["z"]);
        if let Some(i) = v["sel"].as_u64().filter(|&i| i < N as u64) {
            self.sel = i as usize;
        }
        for key in ["shift", "big"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        if let Some(t) = v["temp"].as_f64().filter(|&t| t > 0.0) {
            self.set("temp", t.log10());
        }
    }

    fn seen(&self) -> Vec<String> {
        let p = softmax(&self.scores.z, self.temp);
        let all: Vec<String> = (0..N)
            .map(|i| {
                format!(
                    "{} {}→{}",
                    self.word(i),
                    num(self.scores.z[i], 1),
                    num(p[i], 3)
                )
            })
            .collect();
        vec![
            format!("溫度 {}；分數→機率：{}", num(self.temp, 2), all.join("、")),
            format!("全部加 {}，機率不變", num(self.shift, 0)),
            format!(
                "「{}」拉到 {}：天真版{}，穩定版正常",
                self.word(0),
                num(self.big, 0),
                if naive(&self.stretched()).is_some() {
                    "還算得出來"
                } else {
                    "溢位"
                }
            ),
        ]
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    pub(in super::super) fn params() -> Value {
        json!({
            "words": ["飯", "麵", "書", "車", "花", "魚", "雨", "的"],
            "logits": [2.0, 1.0, 0.0, -1.0, -2.0, 0.5, -0.5, 1.5],
        })
    }

    fn new() -> Math {
        Math::new("softmax", &params()).unwrap()
    }

    #[test]
    fn quiz_numbers() {
        assert_eq!(num(softmax(&[2.0, 1.0, 0.0], 1.0)[0], 3), "0.665");
        assert_eq!(num(softmax(&[2.0, 1.0, 0.0], 0.5)[0], 3), "0.867");
        assert_eq!(num(lse(&[1000.0, 1000.0]), 3), "1000.693");
        assert!(naive(&[1000.0, 1000.0]).is_none());
    }

    #[test]
    fn lesson_data() {
        let params = json!({
            "words": ["好", "熱", "冷", "糟", "棒", "怪", "甜", "貓"],
            "logits": [3.0, 2.2, 1.8, 1.0, 0.6, 0.0, -1.0, -2.0],
            "prompt": "今天天氣很",
        });
        let m = Math::new("softmax", &params).unwrap();
        assert_eq!(m.parts()[0].lines[2].value, "0.487");
        let p = m.prims(0, 330.0, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
        assert!(format!("{p:?}").contains("「今天天氣很」下一個字？"));
        let mut x = Math::new("xent", &params).unwrap();
        assert_eq!(x.parts()[1].lines[1].value, "0.719");
        x.set("y", 7.0);
        assert_eq!(x.parts()[1].lines[1].value, "5.719");
    }

    #[test]
    fn needs_eight_words_and_scores() {
        assert!(Math::new("softmax", &Value::Null).is_none());
        let short = json!({"words": ["a"], "logits": [1.0]});
        assert!(Math::new("softmax", &short).is_none());
    }

    #[test]
    fn drag_tap_and_temperature() {
        let mut m = new();
        let w = 330.0;
        // 第 2 根的頂端往上拖到底；長條以外不抓
        assert!(!m.down(0, w, middle(w, 1), PROB_BASE - 5.0));
        assert!(m.down(0, w, middle(w, 1), level(1.0) + 10.0));
        m.drag(0, w, 0.0, -50.0);
        m.up();
        assert_eq!(m.parts()[0].lines[1].value, "5");
        m.tap(0, w, middle(w, 3), WORDS_Y);
        assert_eq!(m.parts()[0].lines[0].value, "車");
        m.set("temp", -0.301);
        let Knob::Slide { text, .. } = &m.parts()[0].knobs[1] else {
            panic!("不是滑桿");
        };
        assert_eq!(text, "0.5");
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }

    #[test]
    fn shift_keeps_probability_and_big_overflows_in_words() {
        let mut m = new();
        m.set("shift", 100.0);
        let l = m.parts()[1].lines.clone();
        assert_eq!(l[1].value, l[2].value);
        m.set("big", 1000.0);
        assert_eq!(m.parts()[2].lines[0].value, "溢位，算不出來");
        assert_eq!(m.parts()[2].lines[1].value, "1");
        for w in [330.0, 800.0] {
            for part in 0..3 {
                let p = m.prims(part, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                let all = format!("{p:?}");
                assert!(!all.contains("NaN") && !all.contains("inf"), "{all}");
            }
        }
    }
}
