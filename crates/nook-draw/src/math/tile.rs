//! 切塊（#1452「記憶體瓶頸」那課）：n × n 的矩陣乘法照 b 切塊，看晶片裡要放多少、
//! 外面要搬多少、搬進來的每個數用幾次。數字照課裡給的 n、塊邊長、記憶體大小算。
use super::inference::{blank, index, press, seen, BLANK};
use super::*;

/// 晶片裡要同時放得下 A、B、C 各一塊
const BLOCKS: u64 = 3;
/// 一格比這小就不畫格線
const FINE: f64 = 4.0;
/// 寬到這樣，記憶體和搬的量放右邊
const WIDE: f64 = 600.0;
const LABELS: [&str; 3] = ["晶片裡要放", "一共要搬", "搬一次用幾次"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Tile {
    n: u64,
    sizes: Vec<u64>,
    sram: u64,
    at: usize,
    step: u64,
    show: bool,
}

impl Tile {
    pub(super) fn new(params: &Value) -> Option<Self> {
        let n = params["n"].as_u64().filter(|n| (1..=1024).contains(n))?;
        let sram = params["sram_words"].as_u64().filter(|&s| s > 0)?;
        // 切不整齊的塊邊長不收
        let sizes: Vec<u64> = (params["sizes"].as_array()?.iter())
            .filter_map(Value::as_u64)
            .filter(|&b| b > 0 && b <= n && n % b == 0)
            .collect();
        let at = sizes.iter().position(|&b| b >= 4).unwrap_or(0);
        (!sizes.is_empty()).then_some(Self {
            n,
            sizes,
            sram,
            at,
            step: 0,
            show: false,
        })
    }

    fn b(&self) -> u64 {
        self.sizes[self.at]
    }

    /// 一邊切成幾塊
    fn across(&self) -> u64 {
        self.n / self.b()
    }

    fn steps(&self) -> u64 {
        self.across().pow(3)
    }

    fn held(&self) -> u64 {
        BLOCKS * self.b() * self.b()
    }

    fn fits(&self) -> bool {
        self.held() <= self.sram
    }

    /// 走了 `step` 步搬了幾個數。放得下：每步搬 A、B 各一塊；放不下：每次乘法都重搬。
    /// C 那塊換一個 (I, J) 才搬一次
    fn moved(&self, step: u64) -> u64 {
        let b = self.b();
        let each = if self.fits() {
            2 * b * b
        } else {
            2 * b * b * b
        };
        each * step + b * b * step.div_ceil(self.across())
    }

    fn total(&self) -> u64 {
        self.moved(self.steps())
    }

    /// 不切（b = 1）要搬多少
    fn every_time(&self) -> u64 {
        2 * self.n.pow(3) + self.n.pow(2)
    }

    fn uses(&self) -> u64 {
        if self.fits() {
            self.b()
        } else {
            1
        }
    }

    /// 剛算完那一步的 (I, J, K)
    fn now(&self) -> Option<[u64; 3]> {
        let s = self.step.checked_sub(1)?;
        let n = self.across();
        Some([s / (n * n), s / n % n, s % n])
    }

    fn lines(&self) -> Vec<Line> {
        if !self.show {
            return blank(&LABELS);
        }
        let tone = if self.fits() { Tone::Good } else { Tone::Bad };
        let held = format!("{} 個數", num(self.held() as f64, 0));
        let total = format!("{} 個數", num(self.total() as f64, 0));
        vec![
            line(LABELS[0], held, tone),
            line(LABELS[1], total, tone),
            line(LABELS[2], format!("{} 次", self.uses()), tone),
        ]
    }

    /// 三個方塊；回下緣
    fn matrices(&self, out: &mut Vec<Prim>, w: f64, c: &WaveColors) -> f64 {
        let gap = 12.0;
        let side = ((w - 20.0 - 2.0 * gap) / 3.0).clamp(1.0, 120.0);
        let top = 26.0;
        let cell = side / self.across() as f64;
        let now = self.now();
        let parts = [
            ("A (I,K)", c.c.accent, now.map(|[i, _, k]| (i, k))),
            ("B (K,J)", c.z, now.map(|[_, j, k]| (k, j))),
            (
                "C (I,J)",
                mix(c.c.bg, c.c.fg, 0.6),
                now.map(|[i, j, _]| (i, j)),
            ),
        ];
        for (p, (name, color, block)) in parts.into_iter().enumerate() {
            let x = 10.0 + p as f64 * (side + gap);
            text(out, name, x + side / 2.0, 12.0, c.c.fg, TextAlign::Center);
            fill(out, x, top, side, side, mix(c.c.bg, c.c.fg, 0.08));
            if let Some((row, col)) = block {
                // 塊很小的時候也要看得到
                let big = cell.max(3.0);
                let (bx, by) = (x + col as f64 * cell, top + row as f64 * cell);
                let (bx, by) = (bx.min(x + side - big), by.min(top + side - big));
                fill(out, bx, by, big, big, color);
            }
            if cell >= FINE {
                for i in 1..self.across() {
                    let d = i as f64 * cell;
                    segment(out, (x + d, top), (x + d, top + side), c.c.line, 1.0, false);
                    segment(out, (x, top + d), (x + side, top + d), c.c.line, 1.0, false);
                }
            }
            frame(out, x, top, side, side, c.c.muted);
        }
        top + side
    }

    /// 晶片記憶體和搬的量，左上角 (x, y)、寬 `w`
    fn memory(&self, out: &mut Vec<Prim>, x: f64, y: f64, w: f64, c: &WaveColors) {
        let left = |out: &mut Vec<Prim>, s: String, y: f64, color| {
            text(out, s, x, y, color, TextAlign::Left);
        };
        left(out, "晶片裡的記憶體".into(), y, c.c.fg);
        // 整條是晶片放得下的量；三塊照順序往右排，超出去的切掉
        let top = y + 12.0;
        fill(out, x, top, w, 16.0, mix(c.c.bg, c.c.fg, 0.08));
        let each = w * (self.b() * self.b()) as f64 / self.sram as f64;
        let colors = [c.c.accent, c.z, mix(c.c.bg, c.c.fg, 0.6)];
        for (i, color) in colors.into_iter().enumerate() {
            let from = i as f64 * each;
            if from < w {
                let color = if self.fits() { color } else { c.x };
                fill(out, x + from, top, each.min(w - from), 16.0, color);
                if i > 0 {
                    segment(
                        out,
                        (x + from, top),
                        (x + from, top + 16.0),
                        c.c.bg,
                        2.0,
                        false,
                    );
                }
            }
        }
        frame(out, x, top, w, 16.0, c.c.muted);
        let room = num(self.sram as f64, 0);
        let (say, color) = match (self.show, self.fits()) {
            (true, true) => (
                format!("三塊 {} / {room} 個數", num(self.held() as f64, 0)),
                c.c.fg,
            ),
            (true, false) => (
                format!("放不下：三塊 {} > {room}", num(self.held() as f64, 0)),
                c.x,
            ),
            (false, true) => (format!("放得下（{room} 個數）"), c.c.fg),
            (false, false) => (format!("放不下（只有 {room} 個數）"), c.x),
        };
        left(out, say, y + 42.0, color);
        left(out, "從外面搬進來".into(), y + 68.0, c.c.fg);
        if !self.fits() {
            left(out, "放不下，等於每次都重搬".into(), y + 88.0, c.x);
        } else if !self.show {
            left(out, "先猜：比每次都搬少幾倍？".into(), y + 88.0, c.c.muted);
        }
        if self.show {
            let most = self.every_time() as f64;
            let rows = [
                (format!("切 {}", self.b()), self.total(), c.c.accent),
                ("不切".into(), self.every_time(), c.c.muted),
            ];
            for (i, (name, value, color)) in rows.into_iter().enumerate() {
                let at = y + 108.0 + i as f64 * 22.0;
                let room = 74.0;
                let len = (w - 48.0 - room).max(0.0) * value as f64 / most;
                left(out, name, at, c.c.fg);
                fill(out, x + 48.0, at - 6.0, len.max(1.0), 12.0, color);
                let tail = x + 48.0 + len + 6.0;
                text(out, num(value as f64, 0), tail, at, c.c.fg, TextAlign::Left);
            }
        }
        let done = num(self.step as f64, 0);
        let all = num(self.steps() as f64, 0);
        left(out, format!("走了 {done} / {all} 步"), y + 156.0, c.c.muted);
        let moved = if self.show {
            num(self.moved(self.step) as f64, 0)
        } else {
            BLANK.into()
        };
        left(out, format!("到現在搬了 {moved} 個數"), y + 176.0, c.c.fg);
    }
}

impl Panel for Tile {
    fn parts(&self) -> Vec<Part> {
        let slide = Knob::Slide {
            key: "b".into(),
            label: "塊的邊長 b".into(),
            lo: 0.0,
            hi: (self.sizes.len() - 1) as f64,
            step: 1.0,
            v: self.at as f64,
            text: self.b().to_string(),
        };
        vec![Part {
            knobs: vec![
                slide,
                press("next", "下一塊"),
                press("all", "走完"),
                press("show", "看數字"),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        let side = ((w - 44.0) / 3.0).clamp(1.0, 120.0);
        if w >= WIDE {
            200.0
        } else {
            26.0 + side + 24.0 + 188.0
        }
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        if w >= WIDE {
            let left = 404.0;
            self.matrices(&mut out, left, c);
            self.memory(&mut out, left + 6.0, 12.0, w - left - 16.0, c);
        } else {
            let bottom = self.matrices(&mut out, w, c);
            self.memory(&mut out, 10.0, bottom + 24.0, w - 20.0, c);
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "b" => {
                let at = index(v, self.sizes.len() - 1);
                if at != self.at {
                    (self.at, self.step) = (at, 0);
                }
            }
            "next" => self.step = (self.step + 1).min(self.steps()),
            "all" => self.step = self.steps(),
            "show" => self.show = true,
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"b": self.b(), "step": self.step, "show": self.show})
    }

    fn load(&mut self, v: &Value) {
        if let Some(at) = (v["b"].as_u64()).and_then(|b| self.sizes.iter().position(|&s| s == b)) {
            self.at = at;
            self.step = v["step"].as_u64().unwrap_or(0).min(self.steps());
        }
        self.show = v["show"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!(
                "{n}×{n} 矩陣乘法，切 b = {b}，晶片裡放得下 {sram} 個數{no}；走了 {s} / {all} 步",
                n = self.n,
                b = self.b(),
                sram = self.sram,
                no = if self.fits() {
                    ""
                } else {
                    "（三塊放不下，每次都重搬）"
                },
                s = self.step,
                all = self.steps(),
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

    fn params() -> Value {
        json!({"n":48,"sizes":[1,2,4,5,8,16,24],"sram_words":768})
    }

    fn at(b: u64) -> Tile {
        let mut t = Tile::new(&params()).unwrap();
        let i = t.sizes.iter().position(|&s| s == b).unwrap();
        t.set("b", i as f64);
        t
    }

    // mutation：C 每步都算、放不下照樣用 b 次 → 紅
    #[test]
    fn 一塊一塊加起來等於公式() {
        for (b, want) in [(4u64, 57_600u64), (8, 29_952), (16, 16_128)] {
            let t = at(b);
            assert_eq!(t.total(), want);
            assert_eq!(t.total(), 2 * 48u64.pow(3) / b + 48 * 48);
            // 走到底跟一步一步加一樣
            let mut walk = t.clone();
            let mut sum = 0;
            let mut before = 0;
            for _ in 0..t.steps() {
                walk.set("next", 1.0);
                sum += walk.moved(walk.step) - before;
                before = walk.moved(walk.step);
            }
            assert_eq!(sum, want);
            walk.set("next", 1.0);
            assert_eq!(walk.step, t.steps(), "走完就停");
        }
        let big = at(24);
        assert!(!big.fits());
        assert_eq!((big.total(), big.uses()), (223_488, 1));
        assert_eq!(big.total(), big.every_time());
        assert_eq!(at(1).total(), 223_488);
    }

    #[test]
    fn 切不整齊的不收() {
        assert_eq!(
            Tile::new(&params()).unwrap().sizes,
            [1, 2, 4, 8, 16, 24],
            "5 切不整齊"
        );
        assert!(Tile::new(&json!({"n":48,"sizes":[5,7],"sram_words":768})).is_none());
        assert!(Tile::new(&json!({"n":0,"sizes":[1],"sram_words":768})).is_none());
    }

    // mutation：數字沒蓋住、重開掉步數 → 紅
    #[test]
    fn 先蓋著_重開停在同一步() {
        let mut m = Math::new("tile", &params()).unwrap();
        let words = |m: &Math| -> Vec<String> {
            (m.prims(0, 360.0, &crate::chip_theme::WAVE, &Em).into_iter())
                .filter_map(|p| match p {
                    Prim::Text { text, .. } => Some(text),
                    _ => None,
                })
                .collect()
        };
        for _ in 0..3 {
            m.set("next", 1.0);
        }
        assert!(m.parts()[0].lines.iter().all(|l| l.value == BLANK));
        let hidden = words(&m);
        assert!(!hidden.iter().any(|s| s.contains("57,600")), "{hidden:?}");
        assert!(hidden.iter().any(|s| s == "走了 3 / 1728 步"), "{hidden:?}");
        m.set("show", 1.0);
        assert_eq!(m.parts()[0].lines[1].value, "57,600 個數");
        let mut again = Math::new("tile", &params()).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }

    // mutation：版面高度算少了、寬版右欄太窄 → 字出界或疊在一起就紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for b in [1, 4, 16, 24] {
            for show in [false, true] {
                for w in [328.0, 360.0, 640.0, 900.0] {
                    let mut t = at(b);
                    t.set("all", 1.0);
                    if show {
                        t.set("show", 1.0);
                    }
                    let h = t.height(0, w);
                    let out = t.prims(0, w, &crate::chip_theme::WAVE, &Em);
                    let areas: Vec<_> = (out.iter())
                        .filter_map(|p| match p {
                            Prim::Text {
                                text, x, y, align, ..
                            } => {
                                let wide = Em.measure(text, "").width;
                                let l = match align {
                                    TextAlign::Center => x - wide / 2.0,
                                    TextAlign::Right => x - wide,
                                    _ => *x,
                                };
                                Some((text, l, l + wide, y - FONT / 2.0, y + FONT / 2.0))
                            }
                            _ => None,
                        })
                        .collect();
                    for (i, a) in areas.iter().enumerate() {
                        let inside = a.1 >= 0.0 && a.2 <= w && a.3 >= 0.0 && a.4 <= h;
                        assert!(inside, "error {w} b={b} {} 出界 {a:?} 高 {h}", a.0);
                        for o in &areas[i + 1..] {
                            let hit = a.1 < o.2 && o.1 < a.2 && a.3 < o.4 && o.3 < a.4;
                            assert!(!hit, "error {w} b={b} {} 疊到 {}", a.0, o.0);
                        }
                    }
                }
            }
        }
    }
}
