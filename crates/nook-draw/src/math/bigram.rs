//! 二字模型（math-08）：數「後一個字」、照機率接龍、整句的機率連乘和 log 相加。
use std::collections::HashMap;

use super::softmax::percent;
use super::*;

/// 表的邊長
const TOP: usize = 8;
/// 選單裡最多幾個字（照出現次數）
const MENU: usize = 40;
const CORPUS: usize = 5000;
const SENTENCE: usize = 20;
const STEPS: usize = 60;
const TIMES: f64 = 400.0;
const HEAD: f64 = 22.0;
const ROW: f64 = 32.0;
const LABEL: f64 = 28.0;
const BAR: f64 = 24.0;
/// 長條最多幾列
const BARS: usize = 6;
/// 接龍一個字佔多寬
const CHAR: f64 = 20.0;
const CELL: f64 = 44.0;
const CELL_H: f64 = 52.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Bigram {
    /// 出現過的字，多的在前（一樣多照先出現的）
    chars: Vec<char>,
    count: HashMap<char, u32>,
    /// 字 → 後面接過的（字, 次數），多的在前
    next: HashMap<char, Vec<(char, u32)>>,
    total: u32,
    sentence: Vec<char>,
    sel: usize,
    /// 接了幾個字
    steps: usize,
    /// 第幾輪：同一輪抽出來的一定一樣
    run: u64,
    times: f64,
}

/// 固定種子的亂數：[0, 1)
fn roll(run: u64, step: usize) -> f64 {
    // splitmix64
    let mut x = (run << 32 | step as u64).wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

fn letters(v: &Value, cap: usize) -> Option<Vec<char>> {
    Some(
        v.as_str()?
            .chars()
            .filter(|c| !c.is_whitespace())
            .take(cap)
            .collect(),
    )
}

impl Bigram {
    pub(super) fn new(params: &Value) -> Option<Bigram> {
        let corpus = letters(&params["corpus"], CORPUS)?;
        let sentence = letters(&params["sentence"], SENTENCE)?;
        if corpus.len() < 2 || sentence.len() < 2 {
            return None;
        }
        let mut chars = Vec::new();
        let mut count: HashMap<char, u32> = HashMap::new();
        for &c in &corpus {
            let n = count.entry(c).or_insert(0);
            if *n == 0 {
                chars.push(c);
            }
            *n += 1;
        }
        let mut next: HashMap<char, Vec<(char, u32)>> = HashMap::new();
        for p in corpus.windows(2) {
            let after = next.entry(p[0]).or_default();
            match after.iter_mut().find(|a| a.0 == p[1]) {
                Some(a) => a.1 += 1,
                None => after.push((p[1], 1)),
            }
        }
        // 穩定排序：一樣多的照先出現的
        chars.sort_by_key(|c| std::cmp::Reverse(count[c]));
        next.values_mut()
            .for_each(|a| a.sort_by_key(|a| std::cmp::Reverse(a.1)));
        // 一開始選最常見的「字」，不是標點
        let sel = chars.iter().position(|c| c.is_alphanumeric()).unwrap_or(0);
        Some(Bigram {
            chars,
            count,
            next,
            total: corpus.len() as u32,
            sentence,
            sel,
            steps: 0,
            run: 0,
            times: 1.0,
        })
    }

    fn after(&self, c: char) -> &[(char, u32)] {
        self.next.get(&c).map_or(&[], Vec::as_slice)
    }

    fn pairs(&self, a: char, b: char) -> u32 {
        self.after(a).iter().find(|x| x.0 == b).map_or(0, |x| x.1)
    }

    /// 後面接得到字的次數（語料最後那個字少一次）
    fn followed(&self, c: char) -> u32 {
        self.after(c).iter().map(|a| a.1).sum()
    }

    /// P(b｜a)
    fn given(&self, a: char, b: char) -> f64 {
        match self.followed(a) {
            0 => 0.0,
            n => f64::from(self.pairs(a, b)) / f64::from(n),
        }
    }

    /// 接龍到現在的整串
    fn chain(&self) -> Vec<char> {
        let mut out = vec![self.chars[self.sel]];
        for step in 0..self.steps {
            let last = out[out.len() - 1];
            let mut left = roll(self.run, step) * f64::from(self.followed(last));
            let pick = self.after(last).iter().find(|a| {
                left -= f64::from(a.1);
                left < 0.0
            });
            // 語料最後那個字後面沒東西：從開頭那個字再來
            out.push(pick.map_or(self.chars[self.sel], |a| a.0));
        }
        out
    }

    /// 句子每個字的條件機率；第一個字用它在全部裡的比例
    fn steps_p(&self) -> Vec<f64> {
        let first = self.count.get(&self.sentence[0]).copied().unwrap_or(0);
        std::iter::once(f64::from(first) / f64::from(self.total))
            .chain(self.sentence.windows(2).map(|p| self.given(p[0], p[1])))
            .collect()
    }

    /// (連乘, log 相加)；有一步是 0 → log 沒有。
    /// 重複時下一遍的第一個字接在上一遍句尾後面，照表算。
    fn whole(&self) -> (f64, Option<f64>) {
        let once = self.steps_p();
        let mut again = once.clone();
        again[0] = self.given(self.sentence[self.sentence.len() - 1], self.sentence[0]);
        let times = self.times as usize;
        let all = || {
            once.iter()
                .chain((1..times).flat_map(|_| again.iter()))
                .copied()
        };
        let product = all().fold(1.0f64, |a, b| a * b);
        let log = all()
            .all(|p| p > 0.0)
            .then(|| all().map(f64::ln).sum::<f64>());
        (product, log)
    }

    fn product_text(&self) -> String {
        let (product, log) = self.whole();
        match log {
            None => "0（有一步沒出現過）".into(),
            Some(_) if product == 0.0 => "變成 0（太小存不下）".into(),
            Some(_) if product < 1e-3 => format!("{product:.2e}"),
            Some(_) => num(product, 4),
        }
    }

    fn log_text(&self) -> String {
        self.whole()
            .1
            .map_or("沒有（0 取不了 log）".into(), |l| num(l, 3))
    }

    /// `c` 後面接什麼的長條；`mark` 那個字用強調色
    fn bars(
        &self,
        out: &mut Vec<Prim>,
        w: f64,
        top: f64,
        c: char,
        mark: Option<char>,
        colors: &WaveColors,
    ) {
        let n = self.followed(c);
        text(
            out,
            format!("「{c}」後面接過 {n} 次："),
            8.0,
            top + 10.0,
            colors.c.fg,
            TextAlign::Left,
        );
        let all = self.after(c);
        let mut shown: Vec<(char, u32)> = all.iter().take(BARS).copied().collect();
        // 抽到的字排在後面時，換掉最後一列讓它看得到
        if let Some(m) = mark.filter(|m| !shown.iter().any(|a| a.0 == *m)) {
            if let Some(found) = all.iter().find(|a| a.0 == m) {
                *shown.last_mut().expect("找得到就不是空的") = *found;
            }
        }
        let full = (w - 16.0 - LABEL - 110.0).max(1.0);
        for (i, (next, k)) in shown.iter().enumerate() {
            let y = top + 22.0 + BAR * i as f64;
            let p = f64::from(*k) / f64::from(n);
            let tone = if mark == Some(*next) {
                colors.z
            } else {
                mix(colors.c.bg, colors.c.accent, 0.55)
            };
            text(
                out,
                next.to_string(),
                8.0,
                y + BAR / 2.0,
                colors.c.fg,
                TextAlign::Left,
            );
            fill(out, 8.0 + LABEL, y + 4.0, p * full, BAR - 8.0, tone);
            text(
                out,
                format!("{k}/{n}＝{}", num(p, 2)),
                14.0 + LABEL + p * full,
                y + BAR / 2.0,
                colors.c.muted,
                TextAlign::Left,
            );
        }
        if all.len() > shown.len() {
            text(
                out,
                format!("還有 {} 個字", all.len() - shown.len()),
                8.0,
                top + 32.0 + BAR * BARS as f64,
                colors.c.muted,
                TextAlign::Left,
            );
        }
    }

    fn side(&self) -> usize {
        self.chars.len().min(TOP)
    }

    fn table_h(&self) -> f64 {
        HEAD * 2.0 + ROW * self.side() as f64
    }

    fn draw_table(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let side = self.side();
        let cell = (w - 16.0 - LABEL) / side as f64;
        let max = self.chars[..side]
            .iter()
            .flat_map(|&a| self.chars[..side].iter().map(move |&b| (a, b)))
            .map(|(a, b)| self.pairs(a, b))
            .max()
            .unwrap_or(0)
            .max(1);
        text(
            out,
            "直：前一個字　橫：後一個字　格裡是次數",
            8.0,
            HEAD / 2.0,
            c.c.muted,
            TextAlign::Left,
        );
        for (i, &a) in self.chars[..side].iter().enumerate() {
            let x = 8.0 + LABEL + cell * i as f64;
            text(
                out,
                a.to_string(),
                x + cell / 2.0,
                HEAD * 1.5,
                c.c.fg,
                TextAlign::Center,
            );
            let y = HEAD * 2.0 + ROW * i as f64;
            text(
                out,
                a.to_string(),
                8.0,
                y + ROW / 2.0,
                c.c.fg,
                TextAlign::Left,
            );
            for (j, &b) in self.chars[..side].iter().enumerate() {
                let n = self.pairs(a, b);
                let x = 8.0 + LABEL + cell * j as f64;
                let heat = 0.7 * f64::from(n) / f64::from(max);
                fill(
                    out,
                    x + 1.0,
                    y + 1.0,
                    cell - 2.0,
                    ROW - 2.0,
                    mix(c.c.bg, c.c.accent, 0.08 + heat),
                );
                if n > 0 {
                    text(
                        out,
                        n.to_string(),
                        x + cell / 2.0,
                        y + ROW / 2.0,
                        c.c.fg,
                        TextAlign::Center,
                    );
                }
            }
        }
        if self.sel < side {
            let y = HEAD * 2.0 + ROW * self.sel as f64;
            frame_w(out, 4.0, y, w - 8.0, ROW, c.z, 2.0);
        }
    }

    fn per_line(w: f64, each: f64) -> usize {
        (((w - 16.0) / each) as usize).max(1)
    }

    /// 接龍最長時佔幾行
    fn chain_h(w: f64) -> f64 {
        12.0 + 26.0 * (STEPS + 1).div_ceil(Self::per_line(w, CHAR)) as f64
    }

    fn draw_chain(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let chain = self.chain();
        let per = Self::per_line(w, CHAR);
        for (i, ch) in chain.iter().enumerate() {
            let x = 8.0 + CHAR * ((i % per) as f64 + 0.5);
            let y = 18.0 + 26.0 * (i / per) as f64;
            let last = i + 1 == chain.len() && i > 0;
            let color = if last { c.z } else { c.c.fg };
            text(out, ch.to_string(), x, y, color, TextAlign::Center);
        }
        let n = chain.len();
        let (from, mark) = if n > 1 {
            (chain[n - 2], Some(chain[n - 1]))
        } else {
            (chain[0], None)
        };
        self.bars(out, w, Self::chain_h(w), from, mark, c);
    }

    fn sentence_h(&self, w: f64) -> f64 {
        CELL_H * self.sentence.len().div_ceil(Self::per_line(w, CELL)) as f64 + 70.0
    }

    fn draw_sentence(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let per = Self::per_line(w, CELL);
        let p = self.steps_p();
        for (i, (ch, p)) in self.sentence.iter().zip(&p).enumerate() {
            let x = 8.0 + CELL * (i % per) as f64;
            let y = CELL_H * (i / per) as f64 + 4.0;
            frame(out, x + 2.0, y, CELL - 4.0, CELL_H - 6.0, c.c.line);
            let mid = x + CELL / 2.0;
            text(
                out,
                ch.to_string(),
                mid,
                y + 13.0,
                c.c.fg,
                TextAlign::Center,
            );
            let color = if *p > 0.0 { c.c.muted } else { c.x };
            text(out, percent(*p), mid, y + 33.0, color, TextAlign::Center);
        }
        let y = self.sentence_h(w) - 58.0;
        let gone = self.whole().0 == 0.0;
        let color = if gone { c.x } else { c.c.fg };
        let product = format!("連乘：{}", self.product_text());
        text(out, product, 8.0, y + 12.0, color, TextAlign::Left);
        let log = format!("log 相加：{}", self.log_text());
        text(out, log, 8.0, y + 38.0, c.c.accent, TextAlign::Left);
    }
}

impl Panel for Bigram {
    fn parts(&self) -> Vec<Part> {
        let c = self.chars[self.sel];
        let first = self.after(c).first().map_or("沒有".to_string(), |a| {
            format!("{}（{}）", a.0, num(self.given(c, a.0), 3))
        });
        let chain = self.chain();
        let menu = self.chars.len().min(MENU).max(self.sel + 1);
        vec![
            Part {
                knobs: vec![Knob::Pick {
                    key: "ch".into(),
                    label: "前一個字".into(),
                    options: self.chars[..menu].iter().map(char::to_string).collect(),
                    at: self.sel,
                }],
                lines: vec![
                    line(
                        &format!("「{c}」出現"),
                        format!("{} 次", self.count[&c]),
                        Tone::Plain,
                    ),
                    line("最常接", first, Tone::Plain),
                ],
            },
            Part {
                knobs: vec![
                    Knob::Press {
                        key: "next".into(),
                        label: "接一個字".into(),
                    },
                    Knob::Press {
                        key: "again".into(),
                        label: "重來".into(),
                    },
                ],
                lines: vec![line(
                    "接出來的",
                    chain.iter().collect::<String>(),
                    Tone::Plain,
                )],
            },
            Part {
                knobs: vec![Knob::Slide {
                    key: "times".into(),
                    label: "句子重複".into(),
                    lo: 1.0,
                    hi: TIMES,
                    step: 1.0,
                    v: self.times,
                    text: format!("{} 次", num(self.times, 0)),
                }],
                lines: vec![
                    line(
                        "字數",
                        num(self.times * self.sentence.len() as f64, 0),
                        Tone::Plain,
                    ),
                    line(
                        "連乘",
                        self.product_text(),
                        if self.whole().0 == 0.0 {
                            Tone::Bad
                        } else {
                            Tone::Plain
                        },
                    ),
                    line("log 相加", self.log_text(), Tone::Good),
                ],
            },
        ]
    }

    fn height(&self, part: usize, w: f64) -> f64 {
        let bars = 40.0 + BAR * BARS as f64;
        match part {
            0 => self.table_h() + 10.0 + bars,
            1 => Self::chain_h(w) + bars,
            _ => self.sentence_h(w),
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => {
                self.draw_table(w, c, &mut out);
                let top = self.table_h() + 10.0;
                self.bars(&mut out, w, top, self.chars[self.sel], None, c);
            }
            1 => self.draw_chain(w, c, &mut out),
            2 => self.draw_sentence(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn tap(&mut self, part: usize, _w: f64, _x: f64, y: f64) {
        let row = ((y - HEAD * 2.0) / ROW).floor();
        if part == 0 && row >= 0.0 && (row as usize) < self.side() {
            self.set("ch", row);
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "ch" => {
                let sel = v.round().clamp(0.0, (self.chars.len() - 1) as f64) as usize;
                if sel != self.sel {
                    self.sel = sel;
                    self.steps = 0;
                }
            }
            "next" => self.steps = (self.steps + 1).min(STEPS),
            "again" => {
                self.steps = 0;
                self.run = (self.run + 1) % 1000;
            }
            "times" => self.times = v.round().clamp(1.0, TIMES),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        // 記字不記第幾個：短文改版了也不會指到別的字
        json!({
            "ch": self.chars[self.sel].to_string(), "steps": self.steps,
            "run": self.run, "times": self.times,
        })
    }

    fn load(&mut self, v: &Value) {
        if let Some(i) = v["ch"]
            .as_str()
            .and_then(|s| self.chars.iter().position(|c| s.starts_with(*c)))
        {
            self.sel = i;
        }
        if let Some(n) = v["steps"].as_u64() {
            self.steps = (n as usize).min(STEPS);
        }
        if let Some(run) = v["run"].as_u64() {
            self.run = run % 1000;
        }
        if let Some(t) = v["times"].as_f64() {
            self.set("times", t);
        }
    }

    fn seen(&self) -> Vec<String> {
        let c = self.chars[self.sel];
        let after: Vec<String> = self
            .after(c)
            .iter()
            .take(BARS)
            .map(|a| format!("{} {}", a.0, a.1))
            .collect();
        vec![
            format!("「{c}」後面接過：{}", after.join("、")),
            format!("接龍：{}", self.chain().iter().collect::<String>()),
            format!(
                "「{}」重複 {} 次：連乘 {}，log 相加 {}",
                self.sentence.iter().collect::<String>(),
                num(self.times, 0),
                self.product_text(),
                self.log_text()
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    fn new() -> Math {
        let corpus = format!("{}{}", "我愛".repeat(4), "我他".repeat(6));
        Math::new("bigram", &json!({"corpus": corpus, "sentence": "我愛我"})).unwrap()
    }

    fn value(m: &Math, part: usize, i: usize) -> String {
        m.parts()[part].lines[i].value.clone()
    }

    fn draws(m: &Math) {
        for w in [330.0, 800.0] {
            for part in 0..3 {
                let p = m.prims(part, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                let all = format!("{p:?}");
                assert!(!all.contains("NaN") && !all.contains("inf"), "{all}");
            }
        }
    }

    #[test]
    fn counts_give_the_lesson_probability() {
        let m = new();
        assert_eq!(value(&m, 0, 0), "10 次");
        assert_eq!(value(&m, 0, 1), "他（0.6）");
        // P(我)=10/20、P(愛|我)=0.4、P(我|愛)=1
        assert_eq!(value(&m, 2, 1), "0.2");
        assert_eq!(value(&m, 2, 2), "-1.609");
        draws(&m);
    }

    #[test]
    fn lesson_data() {
        let corpus = "床前明月光，疑是地上霜。舉頭望明月，低頭思故鄉。春眠不覺曉，處處聞啼鳥。\
                      夜來風雨聲，花落知多少。人閑桂花落，夜靜春山空。月出驚山鳥，時鳴春澗中。\
                      空山不見人，但聞人語響。返景入深林，復照青苔上。千山鳥飛絕，萬徑人蹤滅。\
                      孤舟蓑笠翁，獨釣寒江雪。";
        let params = json!({"corpus": corpus, "sentence": "舉頭望明月，低頭思故鄉。"});
        let mut m = Math::new("bigram", &params).unwrap();
        assert_eq!(value(&m, 2, 2), "-9.575");
        // 第 107 遍連乘才變 0
        m.set("times", 106.0);
        assert_ne!(value(&m, 2, 1), "變成 0（太小存不下）");
        m.set("times", 107.0);
        assert_eq!(value(&m, 2, 1), "變成 0（太小存不下）");
        assert_eq!(m.parts()[2].lines[1].tone, Tone::Bad);
        let log: f64 = value(&m, 2, 2).parse().unwrap();
        assert!((log + 750.0).abs() < 0.5, "{log}");
        draws(&m);
    }

    #[test]
    fn chain_is_fixed_and_saved() {
        let mut m = new();
        for _ in 0..80 {
            m.set("next", 0.0);
        }
        let first = value(&m, 1, 0);
        assert_eq!(first.chars().count(), STEPS + 1);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(value(&n, 1, 0), first);
        m.set("again", 0.0);
        assert_eq!(value(&m, 1, 0), "我");
        draws(&n);
    }

    #[test]
    fn unseen_step_and_tapping_a_row() {
        let mut m =
            Math::new("bigram", &json!({"corpus": "甲乙甲丙", "sentence": "乙丙"})).unwrap();
        assert_eq!(value(&m, 2, 1), "0（有一步沒出現過）");
        assert_eq!(value(&m, 2, 2), "沒有（0 取不了 log）");
        m.tap(0, 330.0, 100.0, HEAD * 2.0 + ROW * 2.5);
        assert_eq!(value(&m, 0, 1), "沒有");
        draws(&m);
    }
}
