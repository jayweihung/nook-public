//! 換頻道，看它怎麼鎖住（#1452，課 chip-pll-01）：25 MHz 石英做 2.5 GHz，除數換成 101。
//! 每比一次相位算一步（40 ns），不用連續的式子，電阻太大才看得出越修越大。
use super::inference::{index, saved, seen};
use super::noise::nice;
use super::*;

const R: [(f64, &str); 9] = [
    (0.0, "0"),
    (1e3, "1k"),
    (3e3, "3k"),
    (7e3, "7k"),
    (14e3, "14k"),
    (28e3, "28k"),
    (100e3, "100k"),
    (400e3, "400k"),
    (700e3, "700k"),
];
const C: [(f64, &str); 5] = [
    (10.0, "10"),
    (30.0, "30"),
    (100.0, "100"),
    (300.0, "300"),
    (1000.0, "1000"),
];
const T: f64 = 40e-9;
const CURRENT: f64 = 100e-6;
const KV: f64 = 100e6;
const DIVIDE: f64 = 101.0;
/// 換頻道以後輸入端每秒差幾圈
const OFF: f64 = 25e6 / DIVIDE;
/// 60 µs
const STEPS: usize = 1500;
/// 還差超過這麼多 Hz 就還沒鎖住
const LOCKED: f64 = 2500.0;

const SIDE: f64 = 10.0;
const LEFT: f64 = 38.0;
const HEIGHT: f64 = 364.0;
/// 大圖的上下緣（±30 MHz）
const TOP: f64 = 80.0;
const BOTTOM: f64 = 226.0;
const FULL: f64 = 30.0;
/// 小圖的上下緣
const LOW_TOP: f64 = 260.0;
const LOW_BOTTOM: f64 = 336.0;

struct Run {
    /// 每一步輸出還差多少 MHz
    off: Vec<f64>,
    /// 每一步的相位差（圈）
    phase: Vec<f64>,
    /// 鎖住的時間（µs）
    locked: Option<f64>,
    lost: bool,
}

fn run(r: f64, c_pf: f64) -> Run {
    let c = c_pf * 1e-12;
    let a = KV * CURRENT * r * T / DIVIDE;
    let b = KV * CURRENT * T * T / (DIVIDE * c);
    let (mut x, mut u) = (T * OFF, 0.0);
    let mut out = Run {
        off: vec![],
        phase: vec![],
        locked: None,
        lost: false,
    };
    let mut last = 0;
    for n in 0..=STEPS {
        if n > 0 {
            x += T * (OFF - u) - a * x;
        }
        u += b / T * x;
        let off = DIVIDE * (OFF - u) - DIVIDE * (a / T) * x;
        out.off.push(off / 1e6);
        out.phase.push(x);
        if x.abs() > 1.0 {
            out.lost = true;
            return out;
        }
        if off.abs() > LOCKED {
            last = n;
        }
    }
    out.locked = (last < STEPS).then(|| (last + 1) as f64 * T * 1e6);
    out
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pll {
    r: usize,
    c: usize,
    /// 上一次的 (R, C)，留一條淡線
    last: Option<(usize, usize)>,
    /// 最後動的是電容
    cap: bool,
}

impl Pll {
    pub(super) fn new(params: &Value) -> Self {
        let near = |v: &Value, steps: &[f64], or: usize| {
            let Some(v) = v.as_f64().filter(|v| v.is_finite()) else {
                return or;
            };
            let far = |i: &usize| (steps[*i].ln_1p() - v.max(0.0).ln_1p()).abs();
            (0..steps.len())
                .min_by(|a, b| far(a).total_cmp(&far(b)))
                .unwrap_or(or)
        };
        let ohms = params["r_k"].as_f64().map(|k| json!(k * 1e3));
        Self {
            r: near(&ohms.unwrap_or_default(), &R.map(|r| r.0), 0),
            c: near(&params["c_p"], &C.map(|c| c.0), 2),
            last: None,
            cap: false,
        }
    }

    fn pick(&mut self, r: usize, c: usize) {
        if (r, c) != (self.r, self.c) {
            self.last = Some((self.r, self.c));
            self.cap = c != self.c;
            (self.r, self.c) = (r, c);
        }
    }

    fn zeta(&self) -> f64 {
        R[self.r].0 / 2.0 * (KV * CURRENT * C[self.c].0 * 1e-12 / DIVIDE).sqrt()
    }

    fn sentence(&self, now: &Run) -> &'static str {
        let a = KV * CURRENT * R[self.r].0 * T / DIVIDE;
        if R[self.r].0 == 0.0 {
            return "沒有電阻：一直擺，不會停";
        }
        if now.lost || a >= 2.0 {
            return "每次修過頭，越修越大";
        }
        // 同一顆電容裡，沒有別的電阻更快
        let best = now.locked.is_some_and(|t| {
            R.iter()
                .all(|(r, _)| run(*r, C[self.c].0).locked.is_none_or(|o| o >= t))
        });
        if best {
            "停得最快"
        } else if self.zeta() < 0.7 {
            "擺幾下才停"
        } else {
            "爬得很慢"
        }
    }

    fn lock_text(now: &Run) -> String {
        match now.locked {
            _ if now.lost => "失鎖，這個式子不能用了".into(),
            Some(t) => format!("{t:.1} µs"),
            None => "60 µs 內沒有鎖住".into(),
        }
    }

    fn lines(&self) -> Vec<Line> {
        let now = run(R[self.r].0, C[self.c].0);
        let over = if now.lost {
            super::inference::BLANK.to_string()
        } else {
            let most = now.off.iter().copied().fold(0.0, f64::min);
            format!("{:.0}%", -most / (DIVIDE * OFF / 1e6) * 100.0)
        };
        vec![
            line("阻尼 ζ", format!("{:.2}", self.zeta()), Tone::Plain),
            line("最多衝過頭", over, Tone::Plain),
            line("多久鎖住", Self::lock_text(&now), Tone::Plain),
            line(
                "現在",
                self.sentence(&now),
                if now.lost { Tone::Bad } else { Tone::Plain },
            ),
        ]
    }

    fn blocks(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let gap = 6.0;
        let wide = ((w - 2.0 * SIDE - 5.0 * gap) / 6.0).min(80.0);
        let at = |i: usize| SIDE + i as f64 * (wide + gap);
        let names = [
            "石英",
            "比相位",
            "充放電",
            if self.cap { "R·[C]" } else { "[R]·C" },
            "振盪器",
            "÷101",
        ];
        for (i, name) in names.into_iter().enumerate() {
            let hot = i == 3;
            let edge = if hot { c.c.accent } else { c.c.muted };
            if hot {
                fill(out, at(i), 6.0, wide, 28.0, mix(c.c.bg, c.c.accent, 0.25));
            }
            frame_w(
                out,
                at(i),
                6.0,
                wide,
                28.0,
                edge,
                if hot { 2.0 } else { 1.0 },
            );
            text(
                out,
                name,
                at(i) + wide / 2.0,
                20.0,
                c.c.fg,
                TextAlign::Center,
            );
            if i < 5 {
                segment(
                    out,
                    (at(i) + wide, 20.0),
                    (at(i + 1), 20.0),
                    c.c.muted,
                    1.0,
                    false,
                );
            }
        }
        // 除完回到比相位
        let (from, to) = (at(5) + wide / 2.0, at(1) + wide / 2.0);
        for (a, b) in [
            ((from, 34.0), (from, 44.0)),
            ((from, 44.0), (to, 44.0)),
            ((to, 44.0), (to, 34.0)),
        ] {
            segment(out, a, b, c.c.muted, 1.0, false);
        }
    }

    fn charts(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let now = run(R[self.r].0, C[self.c].0);
        let x = |n: usize| LEFT + (w - LEFT - SIDE) * n as f64 / STEPS as f64;
        let y = |v: f64| (TOP + BOTTOM) / 2.0 - v.clamp(-FULL, FULL) / FULL * (BOTTOM - TOP) / 2.0;
        let path = |values: &[f64], y: &dyn Fn(f64) -> f64| {
            values
                .iter()
                .enumerate()
                .map(|(n, v)| match n {
                    0 => PathOp::MoveTo(x(n), y(*v)),
                    _ => PathOp::LineTo(x(n), y(*v)),
                })
                .collect::<Vec<_>>()
        };
        let stroke = |out: &mut Vec<Prim>, path, color, width| {
            out.push(Prim::Stroke {
                path,
                color: css(color),
                width,
                dash: vec![],
                cap: LineCap::Round,
            })
        };
        text(out, "輸出還差多少 MHz", SIDE, 62.0, c.c.fg, TextAlign::Left);
        for v in [20.0, 0.0, -20.0] {
            let color = if v == 0.0 {
                c.c.muted
            } else {
                mix(c.c.bg, c.c.line, 0.7)
            };
            segment(out, (LEFT, y(v)), (w - SIDE, y(v)), color, 1.0, false);
            text(
                out,
                format!("{v:.0}"),
                LEFT - 5.0,
                y(v),
                c.c.muted,
                TextAlign::Right,
            );
        }
        if let Some((r, cap)) = self.last {
            let before = run(R[r].0, C[cap].0);
            text(
                out,
                "淡線：上一次",
                w - SIDE,
                62.0,
                c.c.muted,
                TextAlign::Right,
            );
            stroke(out, path(&before.off, &y), mix(c.c.bg, c.c.fg, 0.35), 1.0);
        }
        stroke(out, path(&now.off, &y), c.c.accent, 1.5);
        if let Some(t) = now.locked {
            let at = LEFT + (w - LEFT - SIDE) * t / 60.0;
            segment(out, (at, TOP), (at, BOTTOM), c.z, 1.5, true);
            // 右邊放不下就寫在線的左邊
            let (dx, align) = if at > w - 100.0 {
                (-5.0, TextAlign::Right)
            } else {
                (5.0, TextAlign::Left)
            };
            text(
                out,
                format!("鎖住 {t:.1} µs"),
                at + dx,
                BOTTOM - 10.0,
                c.z,
                align,
            );
        }
        let most = now
            .phase
            .iter()
            .fold(0.0f64, |m, v| m.max(v.abs()))
            .clamp(0.01, 1.0);
        let full = nice(most);
        let low = |v: f64| {
            (LOW_TOP + LOW_BOTTOM) / 2.0
                - v.clamp(-full, full) / full * (LOW_BOTTOM - LOW_TOP) / 2.0
        };
        text(
            out,
            format!("相位差 x（圈），上下緣 ±{full}"),
            SIDE,
            245.0,
            c.c.fg,
            TextAlign::Left,
        );
        segment(
            out,
            (LEFT, low(0.0)),
            (w - SIDE, low(0.0)),
            c.c.muted,
            1.0,
            false,
        );
        stroke(out, path(&now.phase, &low), c.c.accent, 1.2);
        for (us, align) in [
            (0.0, TextAlign::Left),
            (30.0, TextAlign::Center),
            (60.0, TextAlign::Right),
        ] {
            text(
                out,
                if us == 60.0 {
                    "60 µs".to_string()
                } else {
                    format!("{us:.0}")
                },
                LEFT + (w - LEFT - SIDE) * us / 60.0,
                LOW_BOTTOM + 16.0,
                c.c.muted,
                align,
            );
        }
    }
}

impl Panel for Pll {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            knobs: vec![
                Knob::Pick {
                    key: "r".into(),
                    label: "電阻 R（Ω）".into(),
                    options: R.iter().map(|r| r.1.into()).collect(),
                    at: self.r,
                },
                Knob::Pick {
                    key: "c".into(),
                    label: "電容 C（pF）".into(),
                    options: C.iter().map(|c| c.1.into()).collect(),
                    at: self.c,
                },
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        HEIGHT
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        self.blocks(w, c, &mut out);
        self.charts(w, c, &mut out);
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "r" => self.pick(index(v, R.len() - 1), self.c),
            "c" => self.pick(self.r, index(v, C.len() - 1)),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"r": self.r, "c": self.c, "last": self.last, "cap": self.cap})
    }

    fn load(&mut self, v: &Value) {
        self.r = saved(v, "r", self.r, R.len() - 1);
        self.c = saved(v, "c", self.c, C.len() - 1);
        self.last = serde_json::from_value::<(usize, usize)>(v["last"].clone())
            .ok()
            .map(|(r, c)| (r.min(R.len() - 1), c.min(C.len() - 1)));
        self.cap = v["cap"].as_bool().unwrap_or(false);
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!("R {}Ω、C {} pF", R[self.r].1, C[self.c].1),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    // mutation：a、b、步進順序、鎖住的算法寫錯 → 對不上規格的表
    #[test]
    fn 跟規格的表一樣() {
        let row = |r: f64, c: f64| {
            let run = run(r, c);
            let most = run.phase.iter().fold(0.0f64, |m, v| m.max(v.abs()));
            (format!("{most:.3}"), Pll::lock_text(&run))
        };
        let no = "60 µs 內沒有鎖住";
        for (r, x, lock) in [
            (0.0, "0.249", no),
            (1e3, "0.231", no),
            (7e3, "0.159", "26.4 µs"),
            (14e3, "0.115", "13.0 µs"),
            (28e3, "0.073", "18.3 µs"),
            (100e3, "0.024", "46.0 µs"),
        ] {
            assert_eq!(row(r, 100.0), (x.into(), lock.into()), "{r}");
        }
        assert!(run(700e3, 100.0).lost);
        for (c, lock) in [
            (10.0, "12.3 µs"),
            (30.0, "12.9 µs"),
            (100.0, "13.0 µs"),
            (300.0, "27.2 µs"),
            (1000.0, no),
        ] {
            assert_eq!(row(14e3, c).1, lock, "{c}");
        }
    }

    // mutation：那句話分錯類、參數沒取最近、重開掉了上一次 → 紅
    #[test]
    fn 那句話跟著換_重開接回() {
        let p = Pll::new(&json!({"r_k": 12, "c_p": 5000}));
        assert_eq!((p.r, p.c), (4, 4));
        let mut m = Math::new("pll", &json!({})).unwrap();
        let say = |m: &Math| m.parts()[0].lines[3].value.clone();
        assert_eq!(say(&m), "沒有電阻：一直擺，不會停");
        for (r, want) in [
            (3.0, "擺幾下才停"),
            (4.0, "停得最快"),
            (6.0, "爬得很慢"),
            (7.0, "爬得很慢"),
            (8.0, "每次修過頭，越修越大"),
        ] {
            m.set("r", r);
            assert_eq!(say(&m), want, "{r}");
        }
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("pll", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for (r, c) in [(0, 2), (4, 2), (6, 2), (8, 2), (4, 4), (3, 2)] {
            let mut p = Pll::new(&json!({}));
            p.pick(r, c);
            for w in [328.0, 800.0] {
                let out = p.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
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
                    assert!(inside, "{r} {c} {w} {} 出界 {a:?}", a.0);
                    for o in &areas[i + 1..] {
                        let hit = a.1 < o.2 && o.1 < a.2 && a.3 < o.4 && o.3 < a.4;
                        assert!(!hit, "{r} {c} {w} {} 疊到 {}", a.0, o.0);
                    }
                }
            }
        }
    }
}
