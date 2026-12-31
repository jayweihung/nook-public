//! 傳輸線（#1452，課 chip-rf-match-01）：50 Ω 的線，左邊訊號源（電阻 Rs）、右邊負載 RL，走到底要 1 ns。
//! 「送一個邊」看它來回彈、線尾電壓怎麼一階一階靠近分壓值；「送正弦波」看每個位置擺多大。
use super::inference::{press, seen};
use super::*;

const Z0: f64 = 50.0;
/// 斷開是無限大
const LOADS: [f64; 6] = [0.0, 25.0, 50.0, 100.0, 200.0, f64::INFINITY];
const SOURCES: [f64; 3] = [10.0, 50.0, 100.0];
const STEP: f64 = 0.25;
const END: f64 = 12.0;
/// 圖的左右緣和一張的高
const LEFT: f64 = 42.0;
const RIGHT: f64 = 14.0;
const PLOT: f64 = 120.0;
/// 圖上面的兩行標題、下面的一行刻度
const HEAD: f64 = 44.0;
const FOOT: f64 = 26.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line50 {
    rl: usize,
    rs: usize,
    sine: bool,
    /// 第幾個 0.25 ns
    at: usize,
}

/// 不認得的值夾到最近的那一檔
fn nearest(v: &Value, steps: &[f64], default: usize) -> usize {
    let Some(v) = v.as_f64() else { return default };
    let far = |i: &usize| (steps[*i].min(1e4) - v.min(1e4)).abs();
    (0..steps.len())
        .min_by(|a, b| far(a).total_cmp(&far(b)))
        .unwrap_or(default)
}

fn gamma(r: f64) -> f64 {
    if r.is_infinite() {
        1.0
    } else {
        (r - Z0) / (r + Z0)
    }
}

impl Line50 {
    pub(super) fn new(params: &Value) -> Self {
        let rl = &params["rl"];
        let open = matches!(rl.as_str(), Some("open" | "inf" | "斷開"));
        Self {
            rl: if open { 5 } else { nearest(rl, &LOADS, 3) },
            rs: nearest(&params["rs"], &SOURCES, 0),
            sine: params["mode"] == "sine" || params["mode"] == 1,
            at: 0,
        }
    }

    fn t(&self) -> f64 {
        self.at as f64 * STEP
    }

    /// (負載反射係數, 源端反射係數, 第一個邊多高)
    fn waves(&self) -> (f64, f64, f64) {
        let rs = SOURCES[self.rs];
        (gamma(LOADS[self.rl]), gamma(rs), Z0 / (rs + Z0))
    }

    /// 線上位置 x（0 源、1 負載）在 t ns 的電壓：到過這裡的每一道波加起來
    fn volt(&self, x: f64, t: f64) -> f64 {
        let (load, source, first) = self.waves();
        let (mut sum, mut amp, mut round) = (0.0, first, 0.0);
        while round + x <= t {
            sum += amp;
            if round + 2.0 - x <= t {
                sum += amp * load;
            }
            amp *= load * source;
            round += 2.0;
        }
        sum
    }

    /// 最後停在哪
    fn settled(&self) -> f64 {
        let (rl, rs) = (LOADS[self.rl], SOURCES[self.rs]);
        if rl.is_infinite() {
            1.0
        } else {
            rl / (rl + rs)
        }
    }

    /// 線上電壓的轉折處（邊走到哪），含兩端
    fn fronts(&self, t: f64) -> Vec<f64> {
        let mut xs = vec![0.0, 1.0];
        let mut round = 0.0;
        while round <= t {
            for x in [t - round, round + 2.0 - t] {
                if x > 0.0 && x < 1.0 {
                    xs.push(x);
                }
            }
            round += 2.0;
        }
        xs.sort_by(f64::total_cmp);
        xs.dedup();
        xs
    }

    /// 正弦波：位置 x 擺多大（入射波 0.5 V，線長一個波長）
    fn envelope(&self, x: f64) -> f64 {
        let g = gamma(LOADS[self.rl]);
        let turn = 4.0 * std::f64::consts::PI * (1.0 - x);
        0.5 * (1.0 + g * g + 2.0 * g * turn.cos()).max(0.0).sqrt()
    }

    /// 正弦波：位置 x 在 t ns 的值（1 GHz）
    fn instant(&self, x: f64, t: f64) -> f64 {
        let turn = 2.0 * std::f64::consts::PI;
        let g = gamma(LOADS[self.rl]);
        0.5 * ((turn * (t - x)).cos() + g * (turn * (t - 2.0 + x)).cos())
    }

    fn lines(&self) -> Vec<Line> {
        let g = gamma(LOADS[self.rl]);
        let size = g.abs();
        let s11 = if size < 1e-9 {
            "沒有反射".to_string()
        } else {
            format!("{} dB", num(20.0 * size.log10() + 0.0, 1))
        };
        let mut out = vec![
            line("反射係數", num(g, 3), Tone::Plain),
            line("S11", s11, Tone::Plain),
            line(
                "送到負載的功率",
                format!("{}%", num((1.0 - g * g) * 100.0, 1)),
                if size < 1e-9 { Tone::Good } else { Tone::Plain },
            ),
        ];
        if self.sine {
            let swr = if size > 1.0 - 1e-9 {
                "無限大".to_string()
            } else {
                num((1.0 + size) / (1.0 - size), 2)
            };
            out.push(line("駐波比", swr, Tone::Plain));
        }
        out
    }

    /// 一張圖：框、橫格線和左邊刻度。回傳 (值 → y)
    fn axes(
        out: &mut Vec<Prim>,
        w: f64,
        top: f64,
        (lo, hi): (f64, f64),
        ticks: &[f64],
        c: &WaveColors,
    ) -> impl Fn(f64) -> f64 {
        let y = move |v: f64| top + PLOT - (v - lo) / (hi - lo) * PLOT;
        let grid = mix(c.c.bg, c.c.fg, 0.14);
        for &v in ticks {
            segment(out, (LEFT, y(v)), (w - RIGHT, y(v)), grid, 1.0, false);
            text(
                out,
                num(v, 1),
                LEFT - 8.0,
                y(v),
                c.c.muted,
                TextAlign::Right,
            );
        }
        segment(out, (LEFT, top), (LEFT, top + PLOT), c.c.muted, 1.0, false);
        y
    }

    fn head(out: &mut Vec<Prim>, w: f64, top: f64, a: &str, b: String, c: &WaveColors) {
        text(out, a, w / 2.0, top + 12.0, c.c.fg, TextAlign::Center);
        text(out, b, w / 2.0, top + 30.0, c.c.muted, TextAlign::Center);
    }

    /// 橫軸是線上位置：兩端寫是誰
    fn ends(out: &mut Vec<Prim>, w: f64, y: f64, c: &WaveColors) {
        text(out, "訊號源", LEFT, y, c.c.muted, TextAlign::Left);
        text(out, "負載", w - RIGHT, y, c.c.muted, TextAlign::Right);
    }

    fn edge(&self, out: &mut Vec<Prim>, w: f64, c: &WaveColors) {
        let t = self.t();
        let at = |x: f64| LEFT + x * (w - RIGHT - LEFT);
        let going = if self.at == 0 {
            "還沒送出"
        } else if t % 2.0 == 0.0 {
            "邊剛回到訊號源"
        } else if t % 2.0 == 1.0 {
            "邊剛撞到負載"
        } else if t % 2.0 < 1.0 {
            "邊正往右走"
        } else {
            "邊正往左走"
        };
        let say = format!("t = {} ns，{going}", num(t, 2));
        Self::head(out, w, 0.0, "線上各位置的電壓（V）", say, c);
        let ticks = [0.0, 0.5, 1.0, 1.5, 2.0];
        let y = Self::axes(out, w, HEAD, (0.0, 2.0), &ticks, c);
        let xs = self.fronts(t);
        let mut last = None;
        for pair in xs.windows(2) {
            let v = y(self.volt((pair[0] + pair[1]) / 2.0, t));
            if let Some(before) = last {
                segment(
                    out,
                    (at(pair[0]), before),
                    (at(pair[0]), v),
                    c.c.accent,
                    2.5,
                    false,
                );
            }
            segment(
                out,
                (at(pair[0]), v),
                (at(pair[1]), v),
                c.c.accent,
                2.5,
                false,
            );
            last = Some(v);
        }
        Self::ends(out, w, HEAD + PLOT + 14.0, c);

        let top = HEAD + PLOT + FOOT;
        let settled = self.settled();
        let say = format!("虛線：最後停在 {} V", num(settled, 3));
        Self::head(out, w, top, "線尾電壓隨時間（V／ns）", say, c);
        let y = Self::axes(out, w, top + HEAD, (0.0, 2.0), &ticks, c);
        let at = |t: f64| LEFT + t / END * (w - RIGHT - LEFT);
        segment(
            out,
            (LEFT, y(settled)),
            (w - RIGHT, y(settled)),
            c.z,
            1.5,
            true,
        );
        // 只畫到現在：下一階是多少要按了才看得到。第 1、3、5… ns 邊到線尾
        let (mut from, mut v, mut arrive) = (0.0, 0.0, 1.0);
        while from < t || from == 0.0 {
            let to = f64::min(arrive, t);
            segment(
                out,
                (at(from), y(v)),
                (at(to), y(v)),
                c.c.accent,
                2.5,
                false,
            );
            if arrive > t {
                break;
            }
            let next = self.volt(1.0, arrive);
            segment(
                out,
                (at(arrive), y(v)),
                (at(arrive), y(next)),
                c.c.accent,
                2.5,
                false,
            );
            (from, v, arrive) = (arrive, next, arrive + 2.0);
        }
        for tick in [0, 2, 4, 6, 8, 10, 12] {
            let x = at(f64::from(tick));
            let y = top + HEAD + PLOT + 14.0;
            text(out, tick.to_string(), x, y, c.c.muted, TextAlign::Center);
        }
    }

    fn standing(&self, out: &mut Vec<Prim>, w: f64, c: &WaveColors) {
        let at = |x: f64| LEFT + x * (w - RIGHT - LEFT);
        let say = format!("外框是擺幅，細線是 t = {} ns 的波形", num(self.t(), 2));
        Self::head(out, w, 0.0, "線上各位置擺多大（V）", say, c);
        let ticks = [-1.0, -0.5, 0.0, 0.5, 1.0];
        let y = Self::axes(out, w, HEAD, (-1.0, 1.0), &ticks, c);
        let curve = |out: &mut Vec<Prim>, f: &dyn Fn(f64) -> f64, color, width| {
            let n = 96;
            for i in 0..n {
                let (a, b) = (f64::from(i) / 96.0, f64::from(i + 1) / 96.0);
                let (p, q) = ((at(a), y(f(a))), (at(b), y(f(b))));
                segment(out, p, q, color, width, false);
            }
        };
        let faint = mix(c.c.bg, c.c.accent, 0.55);
        curve(out, &|x| self.instant(x, self.t()), faint, 1.5);
        curve(out, &|x| self.envelope(x), c.c.accent, 2.5);
        curve(out, &|x| -self.envelope(x), c.c.accent, 2.5);
        Self::ends(out, w, HEAD + PLOT + 14.0, c);
    }
}

impl Panel for Line50 {
    fn parts(&self) -> Vec<Part> {
        let choose = |key: &str, label: &str, options: &[&str], at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options: options.iter().map(|s| (*s).to_string()).collect(),
            at,
        };
        let loads = ["短路", "25 Ω", "50 Ω", "100 Ω", "200 Ω", "斷開"];
        let mut knobs = vec![
            choose(
                "mode",
                "看法",
                &["送一個邊", "送正弦波"],
                usize::from(self.sine),
            ),
            choose("rl", "負載 RL", &loads, self.rl),
        ];
        // 正弦波那一種當作源端配好，Rs 不起作用
        if !self.sine {
            knobs.push(choose(
                "rs",
                "源電阻 Rs",
                &["10 Ω", "50 Ω", "100 Ω"],
                self.rs,
            ));
        }
        knobs.extend([
            press("next", "下一步"),
            press("back", "退一步"),
            press("reset", "從頭"),
            Knob::Slide {
                key: "t".into(),
                label: "時間".into(),
                lo: 0.0,
                hi: END,
                step: STEP,
                v: self.t(),
                text: format!("{} ns", num(self.t(), 2)),
            },
        ]);
        vec![Part {
            knobs,
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        let one = HEAD + PLOT + FOOT;
        if self.sine {
            one
        } else {
            2.0 * one
        }
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        if self.sine {
            self.standing(&mut out, w, c);
        } else {
            self.edge(&mut out, w, c);
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        let last = (END / STEP) as usize;
        let before = (self.rl, self.rs, self.sine);
        match key {
            "next" => self.at = (self.at + 1).min(last),
            "back" => self.at = self.at.saturating_sub(1),
            "reset" => self.at = 0,
            "t" => self.at = (v / STEP).round().clamp(0.0, last as f64) as usize,
            "mode" => self.sine = v.round() >= 1.0,
            "rl" => self.rl = inference::index(v, LOADS.len() - 1),
            "rs" => self.rs = inference::index(v, SOURCES.len() - 1),
            _ => {}
        }
        if before != (self.rl, self.rs, self.sine) {
            self.at = 0;
        }
    }

    fn save(&self) -> Value {
        json!({"rl": self.rl, "rs": self.rs, "sine": self.sine, "at": self.at})
    }

    fn load(&mut self, v: &Value) {
        if let (Some(rl), Some(rs)) = (v["rl"].as_u64(), v["rs"].as_u64()) {
            self.rl = (rl as usize).min(LOADS.len() - 1);
            self.rs = (rs as usize).min(SOURCES.len() - 1);
            self.sine = v["sine"].as_bool().unwrap_or(false);
            let at = v["at"].as_u64().unwrap_or(0);
            self.at = at.min((END / STEP) as u64) as usize;
        }
    }

    fn seen(&self) -> Vec<String> {
        let kind = if self.sine {
            "送正弦波"
        } else {
            "送一個邊"
        };
        let rl = LOADS[self.rl];
        let rl = if rl.is_infinite() {
            "斷開".to_string()
        } else {
            format!("{} Ω", num(rl, 0))
        };
        seen(
            format!(
                "50 Ω 傳輸線，{kind}，RL {rl}，Rs {} Ω",
                num(SOURCES[self.rs], 0)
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

    fn of(rs: f64, rl: Value) -> Line50 {
        Line50::new(&json!({"rs": rs, "rl": rl}))
    }

    fn ends(s: &Line50) -> Vec<f64> {
        (0..4)
            .map(|k| (s.volt(1.0, f64::from(2 * k + 1)) * 1000.0).round() / 1000.0)
            .collect()
    }

    // mutation：反射忘了乘源端、到達時間錯、線尾忘了加反射波 → 數字不對
    #[test]
    fn 線尾每次到達後的值() {
        assert_eq!(ends(&of(10.0, json!("open"))), [1.667, 0.556, 1.296, 0.802]);
        assert_eq!(ends(&of(50.0, json!("open"))), [1.0; 4]);
        assert_eq!(ends(&of(10.0, json!(100)))[..3], [1.111, 0.864, 0.919]);
        assert_eq!(ends(&of(50.0, json!(50))), [0.5; 4]);
        assert_eq!(of(10.0, json!("open")).volt(1.0, 0.75), 0.0);
    }

    #[test]
    fn 很久以後每個位置都停在分壓值() {
        for rs in SOURCES {
            for rl in LOADS {
                let mut s = of(rs, json!(50));
                s.rl = LOADS.iter().position(|&v| v == rl).unwrap();
                let (load, source, first) = s.waves();
                // 兩個方向的波全部加起來是上限
                let most = first * (1.0 + load.abs()) / (1.0 - (load * source).abs());
                for i in 0..=20 {
                    let x = f64::from(i) / 20.0;
                    assert!(
                        (s.volt(x, 80.0) - s.settled()).abs() < 1e-6,
                        "{rs} {rl} {x}"
                    );
                    for k in 0..=48 {
                        let v = s.volt(x, f64::from(k) * STEP);
                        assert!(v.abs() <= most + 1e-9);
                    }
                }
            }
        }
    }

    #[test]
    fn 不配的讀數() {
        let say = |rl: f64, sine: bool| {
            let mut s = of(10.0, json!(rl));
            s.sine = sine;
            s.lines().into_iter().map(|l| l.value).collect::<Vec<_>>()
        };
        assert_eq!(say(25.0, true), ["-0.333", "-9.5 dB", "88.9%", "2"]);
        assert_eq!(say(100.0, true), ["0.333", "-9.5 dB", "88.9%", "2"]);
        assert_eq!(say(200.0, true), ["0.6", "-4.4 dB", "64%", "4"]);
        assert_eq!(say(0.0, true), ["-1", "0 dB", "0%", "無限大"]);
        assert_eq!(say(50.0, false), ["0", "沒有反射", "100%"]);
    }

    // 配好包絡是平的；不配時最高和最低的比就是駐波比
    #[test]
    fn 包絡線() {
        for (rl, swr) in [(50.0, 1.0), (100.0, 2.0), (200.0, 4.0)] {
            let s = of(50.0, json!(rl));
            let all: Vec<f64> = (0..=400)
                .map(|i| s.envelope(f64::from(i) / 400.0))
                .collect();
            let hi = all.iter().copied().fold(0.0, f64::max);
            let lo = all.iter().copied().fold(9.0, f64::min);
            assert!((hi / lo - swr).abs() < 1e-3, "{rl} {}", hi / lo);
            for i in 0..=40 {
                let (x, t) = (f64::from(i) / 40.0, f64::from(i) * 0.07);
                assert!(s.instant(x, t).abs() <= s.envelope(x) + 1e-9);
            }
        }
    }

    #[test]
    fn 參數夾到那幾檔_撥過記得住() {
        let s = of(70.0, json!(160));
        assert_eq!((SOURCES[s.rs], LOADS[s.rl]), (50.0, 200.0));
        let s = Line50::new(&json!({"rl": 1e9, "rs": "x"}));
        assert_eq!((LOADS[s.rl], SOURCES[s.rs]), (f64::INFINITY, 10.0));
        let mut m = Math::new("line", &json!({"mode": "sine"})).unwrap();
        m.set("next", 1.0);
        let mut again = Math::new("line", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
        m.set("rl", 0.0);
        assert!(matches!(&m.parts()[0].knobs[5], Knob::Slide { v, .. } if *v == 0.0));
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for rl in 0..LOADS.len() {
            for (sine, at) in [(false, 0), (false, 7), (false, 48), (true, 3)] {
                let mut s = of(10.0, json!(50));
                (s.rl, s.sine, s.at) = (rl, sine, at);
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
