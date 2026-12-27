//! 贏了幾題才算真的贏（judge-1）：差不到 1.96 個標準誤就還不能說；「再考一次」用同樣的真實力重抽，
//! 看比較弱的那個會不會贏。抽籤是固定的，不用 `params`。
use super::sample::lot;
use super::*;

const RANGE_H: f64 = 176.0;
const EXAM_H: f64 = 156.0;
const PAD: f64 = 14.0;
/// 歷史格：一排幾次、留幾次
const PER_ROW: usize = 50;
const KEEP: usize = 100;
const EXAMS_MAX: u64 = 100_000;
const Z: f64 = 1.96;
const SEEDS: [u64; 2] = [0x1210_000a, 0x1210_000b];
const NAMES: [&str; 2] = ["舊版", "新版"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Winrate {
    n: u64,
    /// 甲、乙的真實通過率（百分比）
    p: [u64; 2],
    exams: u64,
    /// 甲贏、乙贏、平手
    tally: [u64; 3],
    /// 最近一次各對幾題
    last: Option<[u64; 2]>,
    /// 最近幾次的結果（`tally` 的索引），舊的在前
    seen: Vec<u8>,
}

impl Winrate {
    pub(super) fn new() -> Winrate {
        Winrate {
            n: 100,
            p: [50, 58],
            exams: 0,
            tally: [0; 3],
            last: None,
            seen: Vec::new(),
        }
    }

    fn rate(&self, i: usize) -> f64 {
        self.p[i] as f64 / 100.0
    }

    /// 兩個通過率相減的標準誤
    fn se_diff(&self) -> f64 {
        (0..2)
            .map(|i| self.rate(i) * (1.0 - self.rate(i)) / self.n as f64)
            .sum::<f64>()
            .sqrt()
    }

    /// 差幾個標準誤；標準誤是 0 → None
    fn sigmas(&self) -> Option<f64> {
        let se = self.se_diff();
        (se > 0.0).then(|| (self.rate(0) - self.rate(1)).abs() / se)
    }

    /// 每一段往兩邊多寬：各自的 95% 範圍（只是畫出來看；結論看差幾個標準誤）
    fn half(&self) -> [f64; 2] {
        std::array::from_fn(|i| Z * (self.rate(i) * (1.0 - self.rate(i)) / self.n as f64).sqrt())
    }

    /// 能不能說誰比較好：差 ÷ 差的標準誤要到 1.96
    fn unsure(&self) -> bool {
        let gap = (self.rate(0) - self.rate(1)).abs();
        gap == 0.0 || gap < Z * self.se_diff()
    }

    fn verdict(&self) -> String {
        if self.unsure() {
            "這樣還不能說誰比較好".into()
        } else {
            format!("{}比較好", NAMES[usize::from(self.p[1] > self.p[0])])
        }
    }

    fn exam(&mut self) {
        if self.exams >= EXAMS_MAX {
            return;
        }
        let k = self.exams;
        let got: [u64; 2] = std::array::from_fn(|i| {
            (0..self.n)
                .filter(|j| lot(SEEDS[i], k * 4096 + j) < self.rate(i))
                .count() as u64
        });
        let out = match got[0].cmp(&got[1]) {
            std::cmp::Ordering::Greater => 0,
            std::cmp::Ordering::Less => 1,
            std::cmp::Ordering::Equal => 2,
        };
        self.exams += 1;
        self.tally[out] += 1;
        self.last = Some(got);
        self.seen.push(out as u8);
        if self.seen.len() > KEEP {
            self.seen.remove(0);
        }
    }

    fn clear(&mut self) {
        self.exams = 0;
        self.tally = [0; 3];
        self.last = None;
        self.seen.clear();
    }

    /// 真實力比較弱的那個；一樣強 → None
    fn weaker(&self) -> Option<usize> {
        (self.p[0] != self.p[1]).then(|| usize::from(self.p[1] < self.p[0]))
    }

    fn tally_text(&self) -> String {
        match self.weaker() {
            Some(i) => format!(
                "{}（比較弱的）不輸 {} 次（贏 {}、平手 {}）",
                NAMES[i],
                self.tally[i] + self.tally[2],
                self.tally[i],
                self.tally[2]
            ),
            None => format!(
                "舊版贏 {}、新版贏 {}、平手 {}",
                self.tally[0], self.tally[1], self.tally[2]
            ),
        }
    }

    fn draw_range(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let x = |v: f64| PAD + v.clamp(0.0, 1.0) * (w - 2.0 * PAD);
        let half = self.half();
        let colors = [c.c.accent, c.z];
        for i in 0..2 {
            let top = i as f64 * 52.0;
            let said = format!("{}　通過 {}%", NAMES[i], self.p[i]);
            text(out, said, PAD, top + 12.0, colors[i], TextAlign::Left);
            let y = top + 34.0;
            segment(out, (x(0.0), y), (x(1.0), y), c.c.line, 1.0, false);
            let (lo, hi) = (x(self.rate(i) - half[i]), x(self.rate(i) + half[i]));
            segment(out, (lo, y), (hi, y), colors[i], 8.0, false);
            for end in [lo, hi] {
                segment(out, (end, y - 10.0), (end, y + 10.0), colors[i], 2.0, false);
            }
            dot_at(out, x(self.rate(i)), y, 6.0, c.c.fg);
        }
        for v in [0.0, 0.5, 1.0] {
            let said = format!("{}%", num(v * 100.0, 0));
            text(out, said, x(v), 116.0, c.c.muted, TextAlign::Center);
        }
        let color = if self.unsure() { c.x } else { c.c.fg };
        text(
            out,
            self.verdict(),
            w / 2.0,
            140.0,
            color,
            TextAlign::Center,
        );
        let said = "線段是各自的 95%；結論看差不差 1.96 個標準誤";
        text(out, said, w / 2.0, 162.0, c.c.muted, TextAlign::Center);
    }

    fn draw_exams(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let colors = [c.c.accent, c.z];
        for i in 0..2 {
            let top = i as f64 * 32.0 + 4.0;
            text(out, NAMES[i], 2.0, top + 10.0, colors[i], TextAlign::Left);
            let width = w - 128.0;
            frame(out, 40.0, top + 2.0, width, 16.0, c.c.line);
            let got = self.last.map(|g| g[i] as f64 / self.n as f64);
            if let Some(v) = got {
                fill(out, 40.0, top + 2.0, width * v, 16.0, colors[i]);
            }
            // 直線是真實力
            let x = 40.0 + width * self.rate(i);
            segment(out, (x, top - 1.0), (x, top + 21.0), c.c.fg, 2.0, true);
            let said = self
                .last
                .map_or("還沒考".into(), |g| format!("{}／{}", g[i], self.n));
            text(out, said, w - 2.0, top + 10.0, c.c.fg, TextAlign::Right);
        }
        let said = "每次考試：高的＝比較弱的贏，半高＝平手";
        text(out, said, 2.0, 80.0, c.c.muted, TextAlign::Left);
        let step = (w - 4.0) / PER_ROW as f64;
        for (k, &o) in self.seen.iter().enumerate() {
            let x = 2.0 + (k % PER_ROW) as f64 * step;
            let base = 116.0 + (k / PER_ROW) as f64 * 34.0;
            let (tall, color) = match (o, self.weaker()) {
                (2, _) => (13.0, c.c.muted),
                (o, Some(weak)) if usize::from(o) == weak => (26.0, c.x),
                (o, Some(_)) => (6.0, colors[usize::from(o)]),
                // 一樣強：誰贏都一樣高，只分顏色
                (o, None) => (20.0, colors[usize::from(o)]),
            };
            fill(out, x, base - tall, (step - 1.0).max(1.0), tall, color);
        }
    }
}

impl Panel for Winrate {
    fn parts(&self) -> Vec<Part> {
        let slide =
            |key: &str, label: &str, lo: f64, hi: f64, step: f64, v: u64, unit: &str| Knob::Slide {
                key: key.into(),
                label: label.into(),
                lo,
                hi,
                step,
                v: v as f64,
                text: format!("{v}{unit}"),
            };
        let press = |key: &str, label: &str| Knob::Press {
            key: key.into(),
            label: label.into(),
        };
        let gap = self.p[0].abs_diff(self.p[1]);
        let sigmas = self.sigmas().map_or("標準誤是 0，算不出幾個".into(), |s| {
            format!("{s:.2} 個")
        });
        let mut second = vec![line("考過", format!("{} 次", self.exams), Tone::Plain)];
        if self.exams > 0 {
            second.push(line("結果", self.tally_text(), Tone::Plain));
        }
        vec![
            Part {
                knobs: vec![
                    slide("n", "考幾題", 10.0, 2000.0, 10.0, self.n, " 題"),
                    slide("a", "舊版的通過率", 0.0, 100.0, 1.0, self.p[0], "%"),
                    slide("b", "新版的通過率", 0.0, 100.0, 1.0, self.p[1], "%"),
                ],
                lines: vec![
                    line("差", format!("{gap} 分"), Tone::Plain),
                    line("差幾個標準誤", sigmas, Tone::Plain),
                    line(
                        "結論",
                        self.verdict(),
                        if self.unsure() { Tone::Bad } else { Tone::Good },
                    ),
                ],
            },
            Part {
                knobs: vec![press("again", "再考一次"), press("many", "連考 100 次")],
                lines: second,
            },
        ]
    }

    fn height(&self, part: usize, _w: f64) -> f64 {
        match part {
            0 => RANGE_H,
            _ => EXAM_H,
        }
    }

    fn prims(&self, part: usize, w: f64, c: &WaveColors, _m: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = Vec::new();
        match part {
            0 => self.draw_range(w, c, &mut out),
            1 => self.draw_exams(w, c, &mut out),
            _ => {}
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        if !v.is_finite() {
            return;
        }
        let was = (self.n, self.p);
        match key {
            "n" => self.n = ((v / 10.0).round() * 10.0).clamp(10.0, 2000.0) as u64,
            "a" => self.p[0] = v.round().clamp(0.0, 100.0) as u64,
            "b" => self.p[1] = v.round().clamp(0.0, 100.0) as u64,
            "again" => self.exam(),
            "many" => (0..100).for_each(|_| self.exam()),
            _ => {}
        }
        // 題數或實力換了，之前考的不能算在一起
        if was != (self.n, self.p) {
            self.clear();
        }
    }

    fn save(&self) -> Value {
        json!({
            "n": self.n, "a": self.p[0], "b": self.p[1],
            "exams": self.exams, "tally": self.tally, "last": self.last, "seen": self.seen,
        })
    }

    fn load(&mut self, v: &Value) {
        for key in ["n", "a", "b"] {
            if let Some(x) = v[key].as_f64() {
                self.set(key, x);
            }
        }
        // 考過的紀錄整組對得起來才收
        let tally: Option<[u64; 3]> = serde_json::from_value(v["tally"].clone()).ok();
        let last: Option<[u64; 2]> = serde_json::from_value(v["last"].clone()).ok();
        let seen: Option<Vec<u8>> = serde_json::from_value(v["seen"].clone()).ok();
        let (Some(exams), Some(tally), Some(seen)) = (v["exams"].as_u64(), tally, seen) else {
            return;
        };
        let fits = exams <= EXAMS_MAX
            && tally.iter().try_fold(0u64, |s, &t| s.checked_add(t)) == Some(exams)
            && seen.len() as u64 == exams.min(KEEP as u64)
            && seen.iter().all(|&o| o < 3)
            && last.is_none_or(|g| g.iter().all(|&x| x <= self.n))
            && last.is_some() == (exams > 0);
        if fits {
            (self.exams, self.tally, self.last, self.seen) = (exams, tally, last, seen);
        }
    }

    fn seen(&self) -> Vec<String> {
        let gap = self
            .sigmas()
            .map_or("標準誤是 0".into(), |s| format!("{s:.2} 個標準誤"));
        let mut out = vec![format!(
            "{} 題，舊版 {}%、新版 {}%，差 {gap}：{}",
            self.n,
            self.p[0],
            self.p[1],
            self.verdict()
        )];
        out.push(match self.last {
            Some(g) => format!(
                "考了 {} 次，最近一次舊版 {}、新版 {}；{}",
                self.exams,
                g[0],
                g[1],
                self.tally_text()
            ),
            None => "還沒按再考一次".into(),
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clean;
    use super::*;

    fn new() -> Math {
        Math::new("winrate", &Value::Null).unwrap()
    }

    fn values(m: &Math, part: usize) -> Vec<String> {
        m.parts()[part]
            .lines
            .iter()
            .map(|l| l.value.clone())
            .collect()
    }

    #[test]
    fn quiz_numbers() {
        let mut m = new();
        m.set("n", 110.0);
        m.set("a", 60.0);
        m.set("b", 70.0);
        assert_eq!(values(&m, 0), ["10 分", "1.56 個", "這樣還不能說誰比較好"]);
        m.set("n", 440.0);
        assert_eq!(values(&m, 0), ["10 分", "3.13 個", "新版比較好"]);
        // 兩段 95% 範圍還重疊，但差已經超過 1.96 個
        m.set("n", 200.0);
        assert_eq!(values(&m, 0), ["10 分", "2.11 個", "新版比較好"]);
    }

    #[test]
    fn exams_add_up_and_reset_when_settings_change() {
        let mut m = new();
        m.set("many", 0.0);
        m.set("again", 0.0);
        assert_eq!(values(&m, 1)[0], "101 次");
        let saved = m.save();
        let tally: u64 = saved["tally"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap())
            .sum();
        assert_eq!(tally, 101);
        // 50% 對 58%、100 題：弱的偶爾會贏，但不是一半
        let weak = saved["tally"][0].as_u64().unwrap();
        assert!((3..30).contains(&weak), "{weak}");
        let mut n = new();
        n.load(&saved);
        assert_eq!(n.save(), saved);
        // 同樣的值再設一次不清掉
        n.set("a", 50.0);
        assert_eq!(n.save(), saved);
        n.set("a", 51.0);
        assert_eq!(values(&n, 1), ["0 次"]);
    }

    #[test]
    fn zero_spread_and_junk() {
        let mut m = new();
        m.set("a", 0.0);
        m.set("b", 100.0);
        assert_eq!(values(&m, 0)[1], "標準誤是 0，算不出幾個");
        assert_eq!(values(&m, 0)[2], "新版比較好");
        m.set("a", 100.0);
        assert_eq!(values(&m, 0)[2], "這樣還不能說誰比較好");
        m.set("again", 0.0);
        clean(&m, 2);
        let before = m.save();
        m.load(&json!({"exams": 5, "tally": [u64::MAX, 6, 0], "seen": [0, 0, 0, 0, 0]}));
        m.load(&json!({"exams": 1, "tally": [1, 0, 0], "seen": [9], "last": [1, 1]}));
        assert_eq!(m.save(), before);
    }
}
