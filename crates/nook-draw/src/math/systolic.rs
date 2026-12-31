//! 脈動陣列（#1452，課 chip-ai-array-01）：N × N 格，a 從左邊進往右傳、b 從上面進往下傳，
//! c 留在格子裡累加。第 i 列、第 j 行晚 i、j 拍餵，所以格 (i, j) 在第 i + j + k 拍做 a[i][k] × b[k][j]。
use super::inference::{press, seen};
use super::*;

const SIDES: [u64; 2] = [2, 4];
const LENGTHS: [u64; 3] = [2, 4, 8];
/// 左邊、上面各看得到幾拍以後要進來的數
const QUEUE: usize = 3;
const SLOT_W: f64 = 22.0;
const SLOT_H: f64 = 18.0;
/// 格子左緣、上緣（左右置中之前）
const LEFT: f64 = 10.0 + QUEUE as f64 * SLOT_W + 6.0;
const TOP: f64 = 28.0 + QUEUE as f64 * SLOT_H + 6.0;
const CELL: f64 = 72.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Systolic {
    n: usize,
    k: usize,
    /// 只餵一個向量：b 只有最左邊那一行
    vector: bool,
    /// 走了幾拍
    step: usize,
}

/// 不認得的值夾到最近的那一檔
fn snap(v: &Value, steps: &[u64]) -> usize {
    let v = v.as_f64().unwrap_or(0.0);
    let near = |s: &&u64| (**s as f64 - v).abs();
    let step = steps.iter().min_by(|a, b| near(a).total_cmp(&near(b)));
    step.copied().unwrap_or(2) as usize
}

impl Systolic {
    pub(super) fn new(params: &Value) -> Self {
        Self {
            n: snap(&params["n"], &SIDES),
            k: snap(&params["k"], &LENGTHS),
            vector: false,
            step: 0,
        }
    }

    /// 固定寫死的 1–9。N = 2、K = 2 是 [[1,2],[3,4]] 和 [[5,6],[7,8]]
    fn a(&self, i: usize, k: usize) -> u32 {
        ((i * self.k + k) % 9 + 1) as u32
    }

    fn b(&self, k: usize, j: usize) -> u32 {
        ((k * self.n + j + 4) % 9 + 1) as u32
    }

    /// b 有幾行
    fn columns(&self) -> usize {
        if self.vector {
            1
        } else {
            self.n
        }
    }

    /// 右下角（向量是最左一行的最下面）做完是第幾拍
    fn beats(&self) -> usize {
        self.k + self.n + self.columns() - 2
    }

    /// 第 `t` 拍（從 0 數）格 (i, j) 在乘第幾個
    fn busy(&self, t: usize, i: usize, j: usize) -> Option<usize> {
        let k = t.checked_sub(i + j)?;
        (j < self.columns() && k < self.k).then_some(k)
    }

    /// 走了 `step` 拍以後格 (i, j) 累到多少
    fn c(&self, step: usize, i: usize, j: usize) -> u32 {
        (0..step)
            .filter_map(|t| self.busy(t, i, j))
            .map(|k| self.a(i, k) * self.b(k, j))
            .sum()
    }

    /// 走了 `step` 拍一共乘了幾次
    fn done(&self, step: usize) -> usize {
        (0..step)
            .map(|t| {
                (0..self.n * self.n)
                    .filter(|x| self.busy(t, x / self.n, x % self.n).is_some())
                    .count()
            })
            .sum()
    }

    fn lines(&self) -> Vec<Line> {
        let total = self.beats();
        let now = self.done(self.step) - self.done(self.step.saturating_sub(1));
        let cells = self.n * self.n * self.step;
        let share = self.done(self.step) as f64 / cells.max(1) as f64;
        let mut out = vec![
            line("拍", format!("{} / {total}", self.step), Tone::Plain),
            line("這一拍在動", format!("{now} 格"), Tone::Plain),
            line(
                "到現在忙",
                format!("{}%", num(share * 100.0, 0)),
                Tone::Plain,
            ),
        ];
        if self.step == total {
            let (k, n) = (self.k, self.n);
            let sum = if self.vector {
                format!("K + N − 1 = {k} + {n} − 1 = {total} 拍")
            } else {
                format!("K + 2N − 2 = {k} + {} − 2 = {total} 拍", 2 * n)
            };
            out.push(line("做完了", sum, Tone::Good));
        }
        out
    }

    /// 一格寬、整張圖往右挪多少
    fn size(&self, w: f64) -> (f64, f64) {
        let cell = ((w - LEFT - 10.0) / self.n as f64).clamp(1.0, CELL);
        let off = ((w - LEFT - cell * self.n as f64 - 10.0) / 2.0).max(0.0);
        (cell, off)
    }
}

impl Panel for Systolic {
    fn parts(&self) -> Vec<Part> {
        let at = |v: usize, steps: &[u64]| steps.iter().position(|&s| s == v as u64).unwrap_or(0);
        let choose = |key: &str, label: &str, options: Vec<String>, at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options,
            at,
        };
        let names = |steps: &[u64]| steps.iter().map(u64::to_string).collect();
        vec![Part {
            knobs: vec![
                press("next", "下一拍"),
                press("back", "退一拍"),
                press("reset", "從頭"),
                choose("n", "陣列 N", names(&SIDES), at(self.n, &SIDES)),
                choose("k", "一次餵多長 K", names(&LENGTHS), at(self.k, &LENGTHS)),
                choose(
                    "vector",
                    "餵什麼",
                    vec!["整個矩陣".into(), "只餵一個向量".into()],
                    usize::from(self.vector),
                ),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        TOP + self.size(w).0 * self.n as f64 + 10.0
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let (cell, off) = self.size(w);
        let (left, n) = (off + LEFT, self.n);
        text(
            &mut out,
            "a 從左往右傳，b 從上往下傳",
            w / 2.0,
            12.0,
            c.c.muted,
            TextAlign::Center,
        );
        // 排隊的數：離格子第 d 格的，再過 d 拍才進來
        for d in 0..QUEUE {
            let beat = self.step + d;
            for i in 0..n {
                let at = (i, beat.checked_sub(i).filter(|&k| k < self.k));
                if let (i, Some(k)) = at {
                    let x = left - 6.0 - (d as f64 + 0.5) * SLOT_W;
                    let y = TOP + (i as f64 + 0.5) * cell;
                    let v = self.a(i, k).to_string();
                    text(&mut out, v, x, y, c.c.accent, TextAlign::Center);
                }
            }
            for j in 0..self.columns() {
                if let Some(k) = beat.checked_sub(j).filter(|&k| k < self.k) {
                    let x = left + (j as f64 + 0.5) * cell;
                    let y = TOP - 6.0 - (d as f64 + 0.5) * SLOT_H;
                    let v = self.b(k, j).to_string();
                    text(&mut out, v, x, y, c.z, TextAlign::Center);
                }
            }
        }
        let beat = self.step.checked_sub(1);
        for i in 0..n {
            for j in 0..n {
                let (x, y) = (left + j as f64 * cell, TOP + i as f64 * cell);
                let (x, y, side) = (x + 2.0, y + 2.0, (cell - 4.0).max(1.0));
                if j >= self.columns() {
                    let edge = mix(c.c.bg, c.c.fg, 0.2);
                    frame(&mut out, x, y, side, side, edge);
                    continue;
                }
                let now = beat.and_then(|t| self.busy(t, i, j));
                let (mid, value) = (x + side / 2.0, self.c(self.step, i, j).to_string());
                if let Some(k) = now {
                    fill(&mut out, x, y, side, side, c.c.accent);
                    let times = format!("{}×{}", self.a(i, k), self.b(k, j));
                    let at = y + side * 0.3;
                    text(&mut out, times, mid, at, c.c.bg, TextAlign::Center);
                    let at = y + side * 0.72;
                    text(&mut out, value, mid, at, c.c.bg, TextAlign::Center);
                } else {
                    frame(&mut out, x, y, side, side, c.c.muted);
                    let at = y + side / 2.0;
                    text(&mut out, value, mid, at, c.c.fg, TextAlign::Center);
                }
            }
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        let before = (self.n, self.k, self.vector);
        match key {
            "next" => self.step = (self.step + 1).min(self.beats()),
            "back" => self.step = self.step.saturating_sub(1),
            "reset" => self.step = 0,
            "n" => self.n = SIDES[inference::index(v, SIDES.len() - 1)] as usize,
            "k" => self.k = LENGTHS[inference::index(v, LENGTHS.len() - 1)] as usize,
            "vector" => self.vector = v.round() >= 1.0,
            _ => {}
        }
        if before != (self.n, self.k, self.vector) {
            self.step = 0;
        }
    }

    fn save(&self) -> Value {
        json!({"n": self.n, "k": self.k, "vector": self.vector, "step": self.step})
    }

    fn load(&mut self, v: &Value) {
        if v["n"].is_u64() && v["k"].is_u64() {
            (self.n, self.k) = (snap(&v["n"], &SIDES), snap(&v["k"], &LENGTHS));
            self.vector = v["vector"].as_bool().unwrap_or(false);
            let step = v["step"].as_u64().unwrap_or(0);
            self.step = step.min(self.beats() as u64) as usize;
        }
    }

    fn seen(&self) -> Vec<String> {
        let feed = if self.vector {
            "只餵一個向量"
        } else {
            "整個矩陣"
        };
        seen(
            format!(
                "{n}×{n} 脈動陣列，一次餵 {k} 長，{feed}",
                n = self.n,
                k = self.k
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Em;
    impl TextMeasurer for Em {
        fn measure(&self, s: &str, _: &str) -> qt_chart::render::text::TextMetrics {
            let w: f64 = (s.chars())
                .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
                .sum();
            qt_chart::render::text::TextMetrics {
                width: w * FONT,
                ascent: 9.0,
                descent: 3.0,
            }
        }
    }

    fn each() -> Vec<Systolic> {
        let mut out = vec![];
        for n in SIDES {
            for k in LENGTHS {
                for vector in [false, true] {
                    let mut s = Systolic::new(&json!({"n": n, "k": k}));
                    s.vector = vector;
                    out.push(s);
                }
            }
        }
        out
    }

    // mutation：晚餵的拍數錯、總拍數少一拍 → 有一格的和跟直接乘不一樣
    #[test]
    fn 走完等於直接乘() {
        for s in each() {
            let t = s.beats();
            for i in 0..s.n {
                for j in 0..s.columns() {
                    let want: u32 = (0..s.k).map(|k| s.a(i, k) * s.b(k, j)).sum();
                    assert_eq!(s.c(t, i, j), want);
                    assert_eq!(s.c(t + 5, i, j), want, "做完就不再加");
                }
            }
            // 少一拍就還沒做完
            assert!(s.done(t - 1) < s.done(t));
            assert_eq!(s.done(t), s.n * s.columns() * s.k);
            if s.vector {
                assert_eq!(t, s.k + s.n - 1);
                assert!((0..t).all(|b| s.done(b + 1) - s.done(b) <= s.n));
            } else {
                assert_eq!(t, s.k + 2 * s.n - 2);
            }
        }
        let small = Systolic::new(&json!({"n": 2, "k": 2}));
        let c: Vec<u32> = (0..4).map(|x| small.c(4, x / 2, x % 2)).collect();
        assert_eq!((small.beats(), c), (4, vec![19, 22, 43, 50]));
    }

    #[test]
    fn 四乘四餵四長忙四成() {
        let mut m = Math::new("systolic", &json!({"n": 4, "k": 4})).unwrap();
        for _ in 0..20 {
            m.set("next", 1.0);
        }
        let lines = &m.parts()[0].lines;
        assert_eq!(lines[0].value, "10 / 10");
        assert_eq!(lines[2].value, "40%");
        assert_eq!(lines[3].value, "K + 2N − 2 = 4 + 8 − 2 = 10 拍");
        m.set("back", 1.0);
        assert_eq!(m.parts()[0].lines[0].value, "9 / 10");
        let mut again = Math::new("systolic", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
        m.set("k", 2.0);
        assert_eq!(m.parts()[0].lines[0].value, "0 / 14", "換長度從頭");
    }

    #[test]
    fn 不認得的值夾到那幾檔() {
        let s = Systolic::new(&json!({"n": 16, "k": 7}));
        assert_eq!((s.n, s.k), (4, 8));
        let s = Systolic::new(&json!({"n": -1, "k": "x"}));
        assert_eq!((s.n, s.k), (2, 2));
    }

    // mutation：窄螢幕 4×4 放不下、排隊的數疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for mut s in each() {
            for step in 0..=s.beats() {
                s.step = step;
                for w in [328.0, 360.0, 800.0] {
                    let h = s.height(0, w);
                    let out = s.prims(0, w, &crate::chip_theme::WAVE, &Em);
                    let areas: Vec<_> = (out.iter())
                        .filter_map(|p| match p {
                            Prim::Text {
                                text, x, y, align, ..
                            } => {
                                let wide = Em.measure(text, "").width;
                                let l = match align {
                                    TextAlign::Center => x - wide / 2.0,
                                    _ => *x,
                                };
                                Some((text, l, l + wide, y - FONT / 2.0, y + FONT / 2.0))
                            }
                            _ => None,
                        })
                        .collect();
                    for (i, a) in areas.iter().enumerate() {
                        let inside = a.1 >= 0.0 && a.2 <= w && a.3 >= 0.0 && a.4 <= h;
                        assert!(inside, "error {w} {} 出界 {a:?} 高 {h}", a.0);
                        for o in &areas[i + 1..] {
                            let hit = a.1 < o.2 && o.1 < a.2 && a.3 < o.4 && o.3 < a.4;
                            assert!(!hit, "error {w} {} 疊到 {}", a.0, o.0);
                        }
                    }
                }
            }
        }
    }
}
