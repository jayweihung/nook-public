//! 把眼睛撐開（#1452，課 chip-serdes-01）：轉折在 1 GHz 的線（像 RC），位元送越快前一個越走不完。
//! 固定種子送 420 個符號、丟掉前 20 個，眼高、眼寬、看錯幾個都從這 400 個量。
use super::inference::{index, saved, seen};
use super::noise::Rand;
use super::*;

const RATES: [u32; 8] = [1, 2, 4, 5, 8, 10, 16, 20];
/// 線的轉折（GHz）
const CORNER: f64 = 1.0;
const SKIP: usize = 20;
const COUNT: usize = 400;
/// 下面那張畫幾個符號
const SHOWN: usize = 16;

const SIDE: f64 = 10.0;
const HEIGHT: f64 = 396.0;
/// 眼圖的上下緣和直軸最大值
const TOP: f64 = 24.0;
const BOTTOM: f64 = 224.0;
const FULL: f64 = 1.15;
const LOW_TOP: f64 = 270.0;
const LOW_BOTTOM: f64 = 370.0;

struct Symbol {
    /// 第幾種電壓
    level: usize,
    /// 線頭送的值
    sent: f64,
    /// 線尾在這個符號開頭、結尾的值
    from: f64,
    to: f64,
}

struct Link {
    /// 一個符號時間是幾個時間常數
    x: f64,
    /// 線尾理想的那幾個電壓
    levels: Vec<f64>,
    all: Vec<Symbol>,
}

struct Eye {
    height: f64,
    width: f64,
    wrong: usize,
    /// 最小那個眼的中線，和它左右兩邊過線的時刻（符號為單位）
    middle: f64,
    edges: (f64, f64),
}

impl Link {
    fn new(rate: u32, eq: bool, four: bool) -> Self {
        let bits = if four { 2.0 } else { 1.0 };
        let x = std::f64::consts::TAU * CORNER * bits / f64::from(rate);
        let c = (-x).exp();
        let ideal: &[f64] = if four {
            &[-1.0, -1.0 / 3.0, 1.0 / 3.0, 1.0]
        } else {
            &[-1.0, 1.0]
        };
        // 線尾的電壓整個縮成這麼多（前面的位元是亂的，平均起來剩這樣），分界跟著縮
        let scale = if eq { (1.0 - c) / (1.0 + c) } else { 1.0 - c };
        let mut rand = Rand(1);
        let (mut before, mut y) = (0.0, 0.0);
        let all = (0..SKIP + COUNT)
            .map(|_| {
                let level = (rand.next() % ideal.len() as u64) as usize;
                let a = ideal[level];
                let sent = if eq { (a - c * before) / (1.0 + c) } else { a };
                let (from, to) = (y, sent + (y - sent) * c);
                (before, y) = (a, to);
                Symbol {
                    level,
                    sent,
                    from,
                    to,
                }
            })
            .collect();
        Self {
            x,
            levels: ideal.iter().map(|a| a * scale).collect(),
            all,
        }
    }

    fn counted(&self) -> &[Symbol] {
        &self.all[SKIP..]
    }

    /// 相鄰兩個電壓中間那條分界
    fn lines(&self) -> Vec<f64> {
        self.levels
            .windows(2)
            .map(|p| (p[0] + p[1]) / 2.0)
            .collect()
    }

    fn measure(&self) -> Eye {
        let wrong = self
            .counted()
            .iter()
            .filter(|s| self.lines().iter().filter(|l| s.to > **l).count() != s.level)
            .count();
        let mut out = Eye {
            height: f64::INFINITY,
            width: 1.0,
            wrong,
            middle: 0.0,
            edges: (0.0, 1.0),
        };
        for (i, line) in self.lines().into_iter().enumerate() {
            let of = |level: usize| {
                self.counted()
                    .iter()
                    .filter(move |s| s.level == level)
                    .map(|s| s.to)
            };
            let height =
                of(i + 1).fold(f64::INFINITY, f64::min) - of(i).fold(f64::NEG_INFINITY, f64::max);
            // 過這條線的時刻：最早和最晚
            let (early, late) = self
                .counted()
                .iter()
                .filter(|s| (s.from - line) * (s.to - line) < 0.0)
                .map(|s| -((line - s.sent) / (s.from - s.sent)).ln() / self.x)
                .fold((1.0f64, 0.0f64), |(a, b), t| (a.min(t), b.max(t)));
            out.width = out.width.min((1.0 - (late - early).max(0.0)).max(0.0));
            if height < out.height {
                (out.height, out.middle, out.edges) = (height, line, (late, 1.0 + early));
            }
        }
        if out.height <= 0.0 {
            out.width = 0.0;
        }
        out
    }
}

fn signed(v: f64) -> String {
    format!("{v:.3}").replace('-', "−")
}

fn rgba(color: u32, alpha: f64) -> String {
    let [_, r, g, b] = color.to_be_bytes();
    format!("rgba({r}, {g}, {b}, {alpha:.3})")
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Eyes {
    rate: usize,
    eq: bool,
    four: bool,
    /// 上一次的 (速率, 等化, 四種電壓)
    last: Option<(usize, bool, bool)>,
}

impl Eyes {
    pub(super) fn new(params: &Value) -> Self {
        let rate = params["rate"].as_f64().unwrap_or(5.0);
        let far = |i: &usize| (f64::from(RATES[*i]) - rate).abs();
        Self {
            rate: (0..RATES.len())
                .min_by(|a, b| far(a).total_cmp(&far(b)))
                .unwrap_or(3),
            eq: params["eq"].as_bool().unwrap_or(false),
            four: params["levels"].as_u64() == Some(4),
            last: None,
        }
    }

    fn link(&self) -> Link {
        Link::new(RATES[self.rate], self.eq, self.four)
    }

    fn pick(&mut self, rate: usize, eq: bool, four: bool) {
        let was = (self.rate, self.eq, self.four);
        if was != (rate, eq, four) {
            self.last = Some(was);
            (self.rate, self.eq, self.four) = (rate, eq, four);
        }
    }

    fn name((rate, eq, four): (usize, bool, bool)) -> String {
        format!(
            "{} Gb/s、{}電壓{}",
            RATES[rate],
            if four { "四種" } else { "兩種" },
            if eq { "、等化" } else { "" }
        )
    }

    fn height_text(height: f64) -> String {
        if height > 0.0 {
            signed(height)
        } else {
            format!("閉著（{}）", signed(height))
        }
    }

    fn lines(&self) -> Vec<Line> {
        let now = self.link().measure();
        let mut out = vec![
            line("眼高", Self::height_text(now.height), Tone::Plain),
            line("眼寬", signed(now.width), Tone::Plain),
            line(
                "看錯",
                format!("{} 個（{COUNT} 個裡）", now.wrong),
                if now.wrong > 0 {
                    Tone::Bad
                } else {
                    Tone::Plain
                },
            ),
        ];
        if let Some(last) = self.last {
            let was = Link::new(RATES[last.0], last.1, last.2).measure();
            out.push(line(
                "上一次",
                format!(
                    "{}：眼高 {}、眼寬 {}、看錯 {} 個",
                    Self::name(last),
                    Self::height_text(was.height),
                    signed(was.width),
                    was.wrong
                ),
                Tone::Plain,
            ));
        }
        out
    }

    fn eye(&self, link: &Link, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let x = |t: f64| SIDE + (w - 2.0 * SIDE) * t / 2.0;
        let y = |v: f64| (TOP + BOTTOM) / 2.0 - v / FULL * (BOTTOM - TOP) / 2.0;
        text(
            out,
            "眼圖（橫軸兩個符號時間）",
            SIDE,
            12.0,
            c.c.fg,
            TextAlign::Left,
        );
        // 幾乎一樣的軌跡併成一條，疊越多越不透明
        let mut traces = std::collections::BTreeMap::<[i64; 3], (usize, usize)>::new();
        for i in SKIP..link.all.len() - 1 {
            let (a, b) = (&link.all[i], &link.all[i + 1]);
            let key = [a.from, a.sent, b.sent].map(|v| (v * 40.0).round() as i64);
            traces.entry(key).or_insert((i, 0)).1 += 1;
        }
        for (first, count) in traces.into_values() {
            let mut path = vec![];
            for (half, s) in link.all[first..first + 2].iter().enumerate() {
                for k in 0..=24 {
                    let t = f64::from(k) / 24.0;
                    let v = s.sent + (s.from - s.sent) * (-t * link.x).exp();
                    let at = (x(half as f64 + t), y(v));
                    path.push(match path.len() {
                        0 => PathOp::MoveTo(at.0, at.1),
                        _ => PathOp::LineTo(at.0, at.1),
                    });
                }
            }
            out.push(Prim::Stroke {
                path,
                color: rgba(c.c.accent, 1.0 - 0.88f64.powi(count as i32)),
                width: 1.0,
                dash: vec![],
                cap: LineCap::Round,
            });
        }
        let now = link.measure();
        if now.height > 0.0 {
            let at = x(1.0);
            let (top, bottom) = (
                y(now.middle + now.height / 2.0),
                y(now.middle - now.height / 2.0),
            );
            // 等化沒做、兩種電壓時中線就在 0；四種電壓標最小那個眼
            segment(out, (at, top), (at, bottom), c.z, 2.0, false);
            let level = y(now.middle);
            let (left, right) = (x(now.edges.0), x(now.edges.1));
            segment(out, (left, level), (right, level), c.z, 2.0, false);
            for (a, b) in [(at - 5.0, top), (at - 5.0, bottom)] {
                segment(out, (a, b), (a + 10.0, b), c.z, 2.0, false);
            }
        } else {
            text(
                out,
                "看不出 0 和 1",
                w / 2.0,
                BOTTOM + 2.0,
                c.x,
                TextAlign::Center,
            );
        }
    }

    fn wave(&self, link: &Link, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let x = |n: f64| SIDE + (w - 2.0 * SIDE) * n / SHOWN as f64;
        let y = |v: f64| (LOW_TOP + LOW_BOTTOM) / 2.0 - v / FULL * (LOW_BOTTOM - LOW_TOP) / 2.0;
        text(
            out,
            "虛線：送的　實線：收到的　紅點：看錯",
            SIDE,
            254.0,
            c.c.fg,
            TextAlign::Left,
        );
        let part = &link.counted()[..SHOWN];
        let (mut sent, mut got) = (vec![], vec![]);
        for (n, s) in part.iter().enumerate() {
            let n = n as f64;
            sent.push(if sent.is_empty() {
                PathOp::MoveTo(x(n), y(s.sent))
            } else {
                PathOp::LineTo(x(n), y(s.sent))
            });
            sent.push(PathOp::LineTo(x(n + 1.0), y(s.sent)));
            for k in 0..=8 {
                let t = f64::from(k) / 8.0;
                let v = s.sent + (s.from - s.sent) * (-t * link.x).exp();
                got.push(if got.is_empty() {
                    PathOp::MoveTo(x(n + t), y(v))
                } else {
                    PathOp::LineTo(x(n + t), y(v))
                });
            }
        }
        for (path, color, dash) in [(sent, c.c.muted, vec![4.0, 3.0]), (got, c.c.accent, vec![])] {
            out.push(Prim::Stroke {
                path,
                color: css(color),
                width: 1.5,
                dash,
                cap: LineCap::Butt,
            });
        }
        let lines = link.lines();
        for (n, s) in part.iter().enumerate() {
            let read = lines.iter().filter(|l| s.to > **l).count();
            let color = if read == s.level { c.c.fg } else { c.x };
            dot_at(out, x(n as f64 + 1.0) - 1.0, y(s.to), 3.0, color);
        }
    }
}

impl Panel for Eyes {
    fn parts(&self) -> Vec<Part> {
        let pick = |key: &str, label: &str, options: Vec<String>, at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options,
            at,
        };
        vec![Part {
            knobs: vec![
                pick(
                    "rate",
                    "速率 Gb/s",
                    RATES.iter().map(u32::to_string).collect(),
                    self.rate,
                ),
                pick(
                    "eq",
                    "送的時候先扣掉上一個",
                    vec!["關".into(), "開".into()],
                    usize::from(self.eq),
                ),
                pick(
                    "levels",
                    "電壓種類",
                    vec!["兩種電壓".into(), "四種電壓".into()],
                    usize::from(self.four),
                ),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        HEIGHT
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let link = self.link();
        self.eye(&link, w, c, &mut out);
        self.wave(&link, w, c, &mut out);
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "rate" => self.pick(index(v, RATES.len() - 1), self.eq, self.four),
            "eq" => self.pick(self.rate, index(v, 1) == 1, self.four),
            "levels" => self.pick(self.rate, self.eq, index(v, 1) == 1),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"rate": self.rate, "eq": self.eq, "four": self.four, "last": self.last})
    }

    fn load(&mut self, v: &Value) {
        self.rate = saved(v, "rate", self.rate, RATES.len() - 1);
        self.eq = v["eq"].as_bool().unwrap_or(self.eq);
        self.four = v["four"].as_bool().unwrap_or(self.four);
        self.last = serde_json::from_value::<(usize, bool, bool)>(v["last"].clone())
            .ok()
            .map(|(r, eq, four)| (r.min(RATES.len() - 1), eq, four));
    }

    fn seen(&self) -> Vec<String> {
        seen(Self::name((self.rate, self.eq, self.four)), self.parts())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    // mutation：等化的式子、四種電壓、線的時間常數寫錯 → 量到的離最壞情形的式子太遠
    #[test]
    fn 量到的跟最壞情形的式子很接近_只會大一點() {
        for rate in RATES {
            for (eq, four) in [(false, false), (true, false), (false, true), (true, true)] {
                let bits = if four { 2.0 } else { 1.0 };
                let x = std::f64::consts::TAU * bits / f64::from(rate);
                let c = (-x).exp();
                let worst = match (eq, four) {
                    (false, false) => 2.0 * (1.0 - 2.0 * c),
                    (true, false) => 2.0 * (1.0 - c) / (1.0 + c),
                    (false, true) => 2.0 / 3.0 * (1.0 - 4.0 * c),
                    (true, true) => 2.0 / 3.0 * (1.0 - c) / (1.0 + c),
                };
                let got = Link::new(rate, eq, four).measure();
                assert!(
                    got.height >= worst - 1e-9 && (worst <= 0.0 || got.height - worst < 0.08),
                    "{rate} {eq} {four}: {} {worst}",
                    got.height
                );
                assert!(
                    got.wrong == 0 || worst <= 0.0,
                    "{rate} {eq} {four}: {} {} {worst}",
                    got.wrong,
                    got.height
                );
                if eq && !four {
                    assert!((got.width - 1.0).abs() < 1e-6, "{rate}: {}", got.width);
                }
                if !eq && !four && worst > 0.0 {
                    let wide = 1.0 + (1.0 - c).ln() / x;
                    assert!(
                        got.width >= wide - 1e-9 && got.width - wide < 0.05,
                        "{rate}: {} {wide}",
                        got.width
                    );
                }
            }
        }
    }

    // mutation：閉著的眼還寫眼寬、換選項沒留上一次、重開掉了選項 → 紅
    #[test]
    fn 閉著寫閉著_換選項留上一次_重開接回() {
        let e = Eyes::new(&json!({"rate": 9.4, "levels": 4, "eq": true}));
        assert_eq!((RATES[e.rate], e.eq, e.four), (10, true, true));
        let mut m = Math::new("eye", &json!({})).unwrap();
        assert_eq!(m.parts()[0].lines.len(), 3);
        m.set("rate", 5.0);
        let lines = &m.parts()[0].lines;
        assert!(lines[0].value.starts_with("閉著（−"), "{}", lines[0].value);
        assert_eq!(lines[1].value, "0.000");
        assert!(lines[3].value.starts_with("5 Gb/s、兩種電壓："));
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("eye", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for rate in [0, 5, 7] {
            let mut e = Eyes::new(&json!({}));
            e.rate = rate;
            for w in [328.0, 800.0] {
                let out = e.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                let areas: Vec<_> = (out.iter())
                    .filter_map(|p| match p {
                        Prim::Text {
                            text, x, y, align, ..
                        } => {
                            let wide: f64 = (text.chars())
                                .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
                                .sum::<f64>()
                                * FONT;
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
                    let inside = a.1 >= 0.0 && a.2 <= w && a.3 >= 0.0 && a.4 <= HEIGHT;
                    assert!(inside, "{w} {} 出界 {a:?}", a.0);
                    for o in &areas[i + 1..] {
                        let hit = a.1 < o.2 && o.1 < a.2 && a.3 < o.4 && o.3 < a.4;
                        assert!(!hit, "{w} {} 疊到 {}", a.0, o.0);
                    }
                }
            }
        }
    }
}
