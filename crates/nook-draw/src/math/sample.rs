//! 取樣（math-13）：0–1 的尺切成一段一段、拖 u 看落在哪個字；溫度、top-k、top-p 砍掉哪些。
use super::softmax::percent;
use super::*;

/// 一組字和原本的機率，由大到小排好（示意數字）
struct Set {
    name: &'static str,
    prompt: &'static str,
    words: &'static [&'static str],
    p: &'static [f64],
}

const SETS: [Set; 3] = [
    Set {
        name: "三個字",
        prompt: "我想吃",
        words: &["飯", "麵", "餃子"],
        p: &[0.5, 0.3, 0.2],
    },
    Set {
        name: "有把握",
        prompt: "床前明月",
        words: &["光", "亮", "色", "照", "白", "下"],
        p: &[0.9, 0.04, 0.03, 0.015, 0.01, 0.005],
    },
    Set {
        name: "沒把握",
        prompt: "今天我想",
        words: &["吃", "去", "看", "睡", "買", "寫"],
        p: &[0.22, 0.2, 0.18, 0.15, 0.13, 0.12],
    },
];
const T_LO: f64 = 0.1;
const T_HI: f64 = 5.0;
const P_LO: f64 = 0.05;
const K_MAX: usize = 6;
const MANY: u64 = 1000;
/// 抽 1000 用的固定種子
const SEED: u64 = 1210;
const U_HI: f64 = 0.999;
const SIDE: f64 = 10.0;
/// 尺的上緣和高
const RULE_Y: f64 = 50.0;
const RULE_H: f64 = 44.0;
const ROW: f64 = 22.0;
const ROWS_Y: f64 = 134.0;
const BAR_BASE: f64 = 150.0;
const BAR_H: f64 = 110.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Sample {
    set: usize,
    u: f64,
    temp: f64,
    k: usize,
    p: f64,
    /// 按過幾次「抽 1」
    drawn: u64,
    /// 按過「抽 1000」
    many: bool,
    grab: bool,
}

/// 第 `i` 個籤，0 到 1；同一個 `i` 永遠一樣（splitmix64）
pub(super) fn lot(seed: u64, i: u64) -> f64 {
    let mut z = seed.wrapping_add((i + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

/// 溫度 → top-k → top-p，回重新分配過的機率；砍掉的是 0
fn kept(base: &[f64], temp: f64, k: usize, top_p: f64) -> Vec<f64> {
    // 在對數上除溫度、先減最大值：溫度再低也不會全部變 0
    let logs: Vec<f64> = base.iter().map(|x| x.ln() / temp).collect();
    let max = logs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mut out: Vec<f64> = logs.iter().map(|x| (x - max).exp()).collect();
    out.iter_mut().skip(k.max(1)).for_each(|x| *x = 0.0);
    let all: f64 = out.iter().sum();
    out.iter_mut().for_each(|x| *x /= all);
    let mut sum = 0.0;
    for x in out.iter_mut() {
        // top-p 1 是不砍：低溫時尾巴小到加不出差別，也還在
        if top_p < 1.0 && sum >= top_p - 1e-9 {
            *x = 0.0;
        }
        sum += *x;
    }
    let all: f64 = out.iter().sum();
    out.iter_mut().for_each(|x| *x /= all);
    out
}

/// u 落在哪一段
fn pick(p: &[f64], u: f64) -> usize {
    let mut sum = 0.0;
    for (i, &x) in p.iter().enumerate() {
        sum += x;
        if x > 0.0 && u < sum {
            return i;
        }
    }
    p.iter().rposition(|&x| x > 0.0).unwrap_or(0)
}

/// u 寫到三位，無條件捨去（0.9996 不寫成 1）
fn shown(u: f64) -> String {
    num((u * 1000.0 + 1e-6).floor() / 1000.0, 3)
}

impl Sample {
    pub(super) fn new() -> Sample {
        Sample {
            set: 0,
            u: 0.3, // 不放 0.65、0.9：課文和第一題就在問那兩個
            temp: 1.0,
            k: K_MAX,
            p: 1.0,
            drawn: 0,
            many: false,
            grab: false,
        }
    }

    fn data(&self) -> &'static Set {
        &SETS[self.set]
    }

    fn k(&self) -> usize {
        self.k.min(self.data().p.len())
    }

    fn probs(&self) -> Vec<f64> {
        kept(self.data().p, self.temp, self.k(), self.p)
    }

    /// 第 `i` 段的起訖
    fn span(p: &[f64], i: usize) -> (f64, f64) {
        let lo: f64 = p[..i].iter().sum();
        (lo, lo + p[i])
    }

    /// 抽 1000 次各中幾次
    fn counts(&self) -> Vec<u64> {
        let p = self.probs();
        let mut n = vec![0u64; p.len()];
        (0..MANY).for_each(|i| n[pick(&p, lot(SEED, i))] += 1);
        n
    }

    /// 最後一次「抽 1」中的字
    fn last(&self) -> Option<usize> {
        let i = self.drawn.checked_sub(1)?;
        Some(pick(&self.probs(), lot(SEED + 1, i)))
    }

    fn kept_text(&self, p: &[f64]) -> String {
        let words = self.data().words;
        (0..p.len())
            .filter(|&i| p[i] > 0.0)
            .map(|i| format!("{} {}", words[i], num(p[i], 3)))
            .collect::<Vec<_>>()
            .join("、")
    }

    fn draw_rule(&self, w: f64, c: &WaveColors, m: &dyn TextMeasurer, out: &mut Vec<Prim>) {
        let set = self.data();
        let p = self.probs();
        let on = pick(&p, self.u);
        let wide = w - 2.0 * SIDE;
        let title = format!("「{}」下一個字？拖尺上的 u", set.prompt);
        text(out, title, SIDE, 10.0, c.c.fg, TextAlign::Left);
        let font = make_font(FONT, "sans-serif", None);
        for i in (0..p.len()).filter(|&i| p[i] > 0.0) {
            let (lo, hi) = Sample::span(&p, i);
            let (x, seg) = (SIDE + lo * wide, (hi - lo) * wide);
            let tone = if i == on {
                mix(c.c.bg, c.c.accent, 0.7)
            } else {
                mix(c.c.bg, c.c.accent, if i % 2 == 0 { 0.3 } else { 0.18 })
            };
            fill(out, x, RULE_Y, seg, RULE_H, tone);
            frame(out, x, RULE_Y, seg, RULE_H, c.c.muted);
            // 放得下才寫在段裡；窄段的字在下面那幾列看得到
            let word = set.words[i];
            if m.measure(word, &font).width + 6.0 <= seg {
                let mid = x + seg / 2.0;
                text(
                    out,
                    word,
                    mid,
                    RULE_Y + RULE_H / 2.0,
                    c.c.fg,
                    TextAlign::Center,
                );
            }
        }
        for (v, at) in [(0.0, TextAlign::Left), (1.0, TextAlign::Right)] {
            let x = SIDE + v * wide;
            text(out, num(v, 0), x, RULE_Y + RULE_H + 12.0, c.c.muted, at);
        }
        let x = SIDE + self.u * wide;
        segment(
            out,
            (x, RULE_Y - 8.0),
            (x, RULE_Y + RULE_H + 4.0),
            c.x,
            2.5,
            false,
        );
        dot_at(out, x, RULE_Y - 9.0, 6.0, c.x);
        let label = x.clamp(SIDE + 26.0, w - SIDE - 26.0);
        let u = format!("u={}", shown(self.u));
        text(out, u, label, RULE_Y - 22.0, c.x, TextAlign::Center);
        if !self.many {
            let hint = "按「抽 1000 次」看各中幾次";
            text(out, hint, SIDE, ROWS_Y, c.c.muted, TextAlign::Left);
            return;
        }
        let counts = self.counts();
        for (row, i) in (0..p.len()).filter(|&i| p[i] > 0.0).enumerate() {
            let y = ROWS_Y + ROW * row as f64;
            text(out, set.words[i], SIDE, y, c.c.fg, TextAlign::Left);
            let (from, room) = (SIDE + 34.0, (wide - 34.0 - 92.0).max(1.0));
            let len = room * counts[i] as f64 / MANY as f64;
            fill(out, from, y - 7.0, len, 14.0, mix(c.c.bg, c.c.accent, 0.6));
            let said = format!("{} 次", counts[i]);
            text(out, said, from + len + 6.0, y, c.c.fg, TextAlign::Left);
        }
    }

    /// 外框是原本的機率，實心是調完留下的
    fn draw_cut(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let set = self.data();
        let p = self.probs();
        let n = set.p.len();
        let slot = (w - 2.0 * SIDE) / n as f64;
        let wide = (slot * 0.6).min(48.0);
        text(
            out,
            "框＝原本　實心＝調完",
            SIDE,
            10.0,
            c.c.muted,
            TextAlign::Left,
        );
        segment(
            out,
            (SIDE, BAR_BASE),
            (w - SIDE, BAR_BASE),
            c.c.line,
            1.0,
            false,
        );
        for i in 0..n {
            let x = SIDE + slot * (i as f64 + 0.5);
            let was = set.p[i] * BAR_H;
            let now = p[i] * BAR_H;
            let cut = p[i] == 0.0;
            let edge = if cut { c.c.line } else { c.c.muted };
            fill(
                out,
                x - wide / 2.0,
                BAR_BASE - now,
                wide,
                now,
                mix(c.c.bg, c.c.accent, 0.6),
            );
            if cut {
                fill(
                    out,
                    x - wide / 2.0,
                    BAR_BASE - was,
                    wide,
                    was,
                    mix(c.c.bg, c.c.line, 0.8),
                );
            }
            frame(out, x - wide / 2.0, BAR_BASE - was, wide, was, edge);
            let said = if cut { "砍掉".into() } else { percent(p[i]) };
            let tone = if cut { c.c.muted } else { c.c.fg };
            let top = BAR_BASE - was.max(now) - 10.0;
            text(out, said, x, top, tone, TextAlign::Center);
            text(
                out,
                set.words[i],
                x,
                BAR_BASE + 14.0,
                tone,
                TextAlign::Center,
            );
        }
    }
}

impl Panel for Sample {
    fn parts(&self) -> Vec<Part> {
        let set = self.data();
        let p = self.probs();
        let on = pick(&p, self.u);
        let (lo, hi) = Sample::span(&p, on);
        let mut first = vec![
            line("u 落在", set.words[on], Tone::Good),
            line(
                "這個字占",
                format!("{} 到 {}", num(lo, 3), num(hi, 3)),
                Tone::Plain,
            ),
        ];
        if let Some(i) = self.last() {
            let value = format!("第 {} 次抽到 {}", self.drawn, set.words[i]);
            first.push(line("抽 1", value, Tone::Plain));
        }
        let left = p.iter().filter(|&&x| x > 0.0).count();
        let second = vec![
            line("留下", format!("{left} 個（共 {}）", p.len()), Tone::Plain),
            line("調完的機率", self.kept_text(&p), Tone::Plain),
        ];
        let press = |key: &str, label: &str| Knob::Press {
            key: key.into(),
            label: label.into(),
        };
        vec![
            Part {
                knobs: vec![
                    Knob::Slide {
                        key: "u".into(),
                        label: "u".into(),
                        lo: 0.0,
                        hi: U_HI,
                        step: 0.001,
                        v: self.u,
                        text: shown(self.u),
                    },
                    press("one", "抽 1 次"),
                    press("many", "抽 1000 次"),
                    press("again", "重來"),
                ],
                lines: first,
            },
            Part {
                knobs: vec![
                    Knob::Pick {
                        key: "set".into(),
                        label: "哪一組".into(),
                        options: SETS.iter().map(|s| s.name.into()).collect(),
                        at: self.set,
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
                    Knob::Slide {
                        key: "k".into(),
                        label: "top-k".into(),
                        lo: 1.0,
                        hi: set.p.len() as f64,
                        step: 1.0,
                        v: self.k() as f64,
                        text: self.k().to_string(),
                    },
                    Knob::Slide {
                        key: "p".into(),
                        label: "top-p".into(),
                        lo: P_LO,
                        hi: 1.0,
                        step: 0.01,
                        v: self.p,
                        text: num(self.p, 2),
                    },
                ],
                lines: second,
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            0 => ROWS_Y + ROW * K_MAX as f64,
            _ => BAR_BASE + 28.0,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_rule(w, c, m, &mut out),
            1 => self.draw_cut(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn down(&mut self, part: usize, w: f64, x: f64, y: f64) -> bool {
        self.grab = part == 0 && (RULE_Y + RULE_H / 2.0 - y).abs() <= RULE_H / 2.0 + GRAB / 2.0;
        self.drag(part, w, x, y);
        self.grab
    }

    fn drag(&mut self, _part: usize, w: f64, x: f64, _y: f64) {
        if self.grab {
            self.set("u", (x - SIDE) / (w - 2.0 * SIDE).max(1.0));
        }
    }

    fn up(&mut self) {
        self.grab = false;
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "u" => self.u = ((v * 1000.0).round() / 1000.0).clamp(0.0, U_HI),
            "set" => self.set = (v.max(0.0) as usize).min(SETS.len() - 1),
            // 兩位小數：撥得出剛好的 0.5 和 1
            "temp" => {
                let t = 10f64.powf(v.clamp(T_LO.log10(), T_HI.log10()));
                self.temp = (t * 100.0).round() / 100.0;
            }
            "k" => self.k = v.round().clamp(1.0, K_MAX as f64) as usize,
            "p" => self.p = ((v * 100.0).round() / 100.0).clamp(P_LO, 1.0),
            // 抽到的籤原樣放到尺上：捨位會跨過分界，兩行就對不起來
            "one" => {
                self.drawn = (self.drawn + 1).min(100_000);
                self.u = lot(SEED + 1, self.drawn - 1);
            }
            "many" => self.many = true,
            "again" => (self.drawn, self.many) = (0, false),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "set": self.set, "u": self.u, "temp": self.temp, "k": self.k, "p": self.p,
            "drawn": self.drawn, "many": self.many,
        })
    }

    fn load(&mut self, v: &Value) {
        // 抽出來的 u 不只三位小數，不走 `set` 捨位
        if let Some(u) = v["u"].as_f64().filter(|u| (0.0..1.0).contains(u)) {
            self.u = u;
        }
        for key in ["set", "k", "p"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        if let Some(t) = v["temp"].as_f64().filter(|&t| t > 0.0) {
            self.set("temp", t.log10());
        }
        self.drawn = v["drawn"].as_u64().unwrap_or(0).min(100_000);
        self.many = v["many"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        let p = self.probs();
        let mut out = vec![
            format!(
                "「{}」那組，溫度 {}、top-k {}、top-p {}；調完的機率：{}",
                self.data().prompt,
                num(self.temp, 2),
                self.k(),
                num(self.p, 2),
                self.kept_text(&p)
            ),
            format!(
                "u＝{} 落在「{}」",
                num(self.u, 2),
                self.data().words[pick(&p, self.u)]
            ),
        ];
        if self.many {
            let n = self.counts();
            let said: Vec<String> = (0..n.len())
                .filter(|&i| n[i] > 0)
                .map(|i| format!("{} {} 次", self.data().words[i], n[i]))
                .collect();
            out.push(format!("抽 1000 次：{}", said.join("、")));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    fn new() -> Math {
        Math::new("sample", &Value::Null).unwrap()
    }

    #[test]
    fn drawn_word_is_the_word_under_u() {
        let mut m = new();
        m.set("set", 1.0);
        for _ in 0..300 {
            m.set("one", 0.0);
            let lines = &m.parts()[0].lines;
            assert!(lines[2]
                .value
                .ends_with(&format!("抽到 {}", lines[0].value)));
            let mut n = new();
            n.load(&m.save());
            assert_eq!(n.save(), m.save());
        }
    }

    #[test]
    fn lesson_numbers() {
        let mut m = new();
        assert_eq!(m.parts()[0].lines[0].value, "飯"); // 一打開不先寫出題目的答案
        m.set("u", 0.65);
        assert_eq!(m.parts()[0].lines[0].value, "麵");
        m.set("p", 0.75);
        assert_eq!(m.parts()[1].lines[0].value, "2 個（共 3）");
        assert_eq!(m.parts()[1].lines[1].value, "飯 0.625、麵 0.375");
    }

    #[test]
    fn draws_are_fixed_and_cut_words_never_win() {
        let mut m = new();
        m.set("k", 2.0);
        m.set("many", 0.0);
        let seen = m.seen();
        assert!(!seen[2].contains("餃子"), "{seen:?}");
        m.set("one", 0.0);
        let first = m.parts()[0].lines[2].value.clone();
        m.set("again", 0.0);
        m.set("one", 0.0);
        assert_eq!(m.parts()[0].lines[2].value, first);
        let mut n = new();
        n.load(&m.save());
        assert_eq!(n.save(), m.save());
    }

    #[test]
    fn lowest_temperature_and_drag_stay_in_range() {
        let mut m = new();
        m.set("set", 1.0);
        m.set("temp", -9.0);
        assert_eq!(m.parts()[1].lines[0].value, "6 個（共 6）");
        assert!(m.down(0, 330.0, -50.0, RULE_Y + 10.0));
        m.drag(0, 330.0, 9999.0, 0.0);
        m.up();
        assert_eq!(m.save()["u"], json!(0.999));
        assert!(!m.down(0, 330.0, 100.0, ROWS_Y + 40.0));
        m.set("many", 0.0);
        clean(&m, 2);
    }
}
