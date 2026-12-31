//! 把 e 的次方做成硬體（#1452，課 chip-ai-attn-01）：e^x 換成 2^(−n) × 2^(−f)，整數 n 往右移、
//! 小數 f 查折線。折線把 0 到 1 平均切 N 段，每段兩端都在 2^(−f) 上。
use super::inference::{index, saved, seen};
use super::noise::nearest;
use super::*;

const PIECES: [u32; 6] = [1, 2, 4, 8, 16, 32];
/// 畫曲線的點數：每種段數的端點都落在點上
const SAMPLES: u32 = 192;
const HEIGHT: f64 = 354.0;
const LEFT: f64 = 40.0;
const SIDE: f64 = 10.0;
/// 大圖的上下緣（2^(−f) 從 1 到 0.5）
const TOP: f64 = 28.0;
const BOTTOM: f64 = 194.0;
/// 誤差圖的上下緣（下緣是 0）
const ETOP: f64 = 270.0;
const EBOTTOM: f64 = 342.0;

fn real(f: f64) -> f64 {
    (-f).exp2()
}

/// 第幾段（0 起）
fn piece(f: f64, n: u32) -> u32 {
    ((f * f64::from(n)) as u32).min(n - 1)
}

fn line_of(f: f64, n: u32) -> f64 {
    let k = piece(f, n);
    let (a, b) = (f64::from(k) / f64::from(n), f64::from(k + 1) / f64::from(n));
    real(a) + (real(b) - real(a)) * (f - a) / (b - a)
}

/// 折線最大差多少：每一段裡曲線斜率等於折線斜率的那一點
fn worst(n: u32) -> f64 {
    let step = 1.0 / f64::from(n);
    (0..n)
        .map(|k| {
            let a = f64::from(k) * step;
            let slope = (real(a + step) - real(a)) / step;
            let at = -(-slope / std::f64::consts::LN_2).log2();
            line_of(at, n) - real(at)
        })
        .fold(0.0, f64::max)
}

/// 三位有效數字
fn three(v: f64) -> String {
    if v <= 0.0 {
        return "0".into();
    }
    let digits = (2.0 - v.log10().floor()).max(0.0) as usize;
    format!("{v:.digits$}")
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Expo {
    x: f64,
    pieces: usize,
    /// 上一次選的段數，誤差圖留一條淡線
    last: Option<usize>,
}

impl Expo {
    pub(super) fn new(params: &Value) -> Self {
        let x = params["x"]
            .as_f64()
            .filter(|v| v.is_finite())
            .unwrap_or(-2.5);
        Self {
            x: x.clamp(-10.0, 0.0),
            pieces: nearest(&params["pieces"], &PIECES.map(f64::from), 2),
            last: None,
        }
    }

    /// (整數 n, 小數 f)
    fn split(&self) -> (u32, f64) {
        let t = -self.x / std::f64::consts::LN_2;
        (t.floor() as u32, t - t.floor())
    }

    fn pick(&mut self, at: usize) {
        if at != self.pieces {
            self.last = Some(self.pieces);
            self.pieces = at;
        }
    }

    fn signed(&self) -> String {
        let sign = if self.x < 0.0 { "−" } else { "" };
        format!("{sign}{:.2}", self.x.abs())
    }

    fn lines(&self) -> Vec<Line> {
        let (n, f) = self.split();
        let pieces = PIECES[self.pieces];
        let shift = (-f64::from(n)).exp2();
        let (hard, truth) = (shift * line_of(f, pieces), shift * real(f));
        let off = (hard - truth) / truth * 100.0;
        let off = match off {
            o if o < 1e-9 => "一樣".to_string(),
            o if o < 0.01 => "差不到 0.01%".to_string(),
            o => format!("差 {o:.2}%"),
        };
        let mut out = vec![
            line("整數 n", format!("往右移 {n} 格"), Tone::Plain),
            line(
                "小數 f",
                format!("{f:.3}，查第 {} 段", piece(f, pieces) + 1),
                Tone::Plain,
            ),
            line(
                "合起來",
                format!("硬體 {}，真的 {}，{off}", three(hard), three(truth)),
                Tone::Plain,
            ),
            line("折線最大誤差", three(worst(pieces)), Tone::Plain),
            line("要存", format!("{} 個端點", pieces + 1), Tone::Plain),
        ];
        if worst(pieces) < (-14f64).exp2() {
            out.push(line(
                "跟 14 位元比",
                "誤差已經比 14 位元的一格還小",
                Tone::Good,
            ));
        }
        out
    }

    fn curves(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let n = PIECES[self.pieces];
        let x = |f: f64| LEFT + (w - LEFT - SIDE) * f;
        let y = |v: f64| TOP + (1.0 - v) / 0.5 * (BOTTOM - TOP);
        text(out, "細線：真的", LEFT, 12.0, c.c.fg, TextAlign::Left);
        text(
            out,
            format!("折線：{n} 段"),
            w - SIDE,
            12.0,
            c.c.accent,
            TextAlign::Right,
        );
        for v in [1.0, 0.75, 0.5] {
            segment(
                out,
                (LEFT, y(v)),
                (w - SIDE, y(v)),
                mix(c.c.bg, c.c.line, 0.7),
                1.0,
                false,
            );
            let name = if v == 0.75 {
                "0.75"
            } else if v > 0.75 {
                "1"
            } else {
                "0.5"
            };
            text(out, name, LEFT - 4.0, y(v), c.c.muted, TextAlign::Right);
        }
        let path = |points: u32, value: &dyn Fn(f64) -> f64| {
            (0..=points)
                .map(|i| {
                    let f = f64::from(i) / f64::from(points);
                    match i {
                        0 => PathOp::MoveTo(x(f), y(value(f))),
                        _ => PathOp::LineTo(x(f), y(value(f))),
                    }
                })
                .collect::<Vec<_>>()
        };
        for (path, color, width) in [
            (path(n, &real), c.c.accent, 2.5),
            (path(SAMPLES, &real), c.c.fg, 1.0),
        ] {
            out.push(Prim::Stroke {
                path,
                color: css(color),
                width,
                dash: vec![],
                cap: LineCap::Round,
            });
        }
        for k in 0..=n {
            let f = f64::from(k) / f64::from(n);
            dot_at(out, x(f), y(real(f)), 2.5, c.c.accent);
        }
        let (_, f) = self.split();
        segment(out, (x(f), TOP), (x(f), BOTTOM), c.z, 1.5, true);
        dot_at(out, x(f), y(real(f)), 3.5, c.z);
        let under = BOTTOM + 14.0;
        text(out, "0", LEFT, under, c.c.muted, TextAlign::Left);
        text(out, "1", w - SIDE, under, c.c.muted, TextAlign::Right);
        text(
            out,
            format!("f＝{f:.3}　真 {:.4}　折 {:.4}", real(f), line_of(f, n)),
            (LEFT + w - SIDE) / 2.0,
            under,
            c.z,
            TextAlign::Center,
        );
    }

    fn errors(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let n = PIECES[self.pieces];
        let now = worst(n);
        let before = self.last.map(|i| worst(PIECES[i]));
        let most = before.map_or(now, |b| b.max(now));
        let x = |f: f64| LEFT + (w - LEFT - SIDE) * f;
        let y = |v: f64| EBOTTOM - v / most * (EBOTTOM - ETOP);
        text(
            out,
            format!("誤差（折線減真的）最大 {}", three(now)),
            SIDE,
            232.0,
            c.c.fg,
            TextAlign::Left,
        );
        if let Some(b) = before {
            text(
                out,
                format!("淡線：上一次的最大 {}", three(b)),
                SIDE,
                250.0,
                c.c.muted,
                TextAlign::Left,
            );
            let faint = mix(c.c.bg, c.c.fg, 0.4);
            segment(out, (LEFT, y(b)), (w - SIDE, y(b)), faint, 1.0, false);
        }
        segment(
            out,
            (LEFT, y(now)),
            (w - SIDE, y(now)),
            c.c.accent,
            1.0,
            true,
        );
        segment(
            out,
            (LEFT, EBOTTOM),
            (w - SIDE, EBOTTOM),
            c.c.muted,
            1.0,
            false,
        );
        let path = (0..=SAMPLES)
            .map(|i| {
                let f = f64::from(i) / f64::from(SAMPLES);
                let v = y((line_of(f, n) - real(f)).max(0.0));
                match i {
                    0 => PathOp::MoveTo(x(f), v),
                    _ => PathOp::LineTo(x(f), v),
                }
            })
            .collect();
        out.push(Prim::Stroke {
            path,
            color: css(c.c.accent),
            width: 1.5,
            dash: vec![],
            cap: LineCap::Round,
        });
        let (_, f) = self.split();
        segment(out, (x(f), ETOP), (x(f), EBOTTOM), c.z, 1.5, true);
    }
}

impl Panel for Expo {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            knobs: vec![
                Knob::Slide {
                    key: "x".into(),
                    label: "x".into(),
                    lo: -10.0,
                    hi: 0.0,
                    step: 0.05,
                    v: self.x,
                    text: self.signed(),
                },
                Knob::Pick {
                    key: "pieces".into(),
                    label: "段數".into(),
                    options: PIECES.iter().map(u32::to_string).collect(),
                    at: self.pieces,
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
        self.curves(w, c, &mut out);
        self.errors(w, c, &mut out);
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "x" => self.x = v.clamp(-10.0, 0.0),
            "pieces" => self.pick(index(v, PIECES.len() - 1)),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"x": self.x, "pieces": self.pieces, "last": self.last})
    }

    fn load(&mut self, v: &Value) {
        if let Some(x) = v["x"].as_f64() {
            self.x = x.clamp(-10.0, 0.0);
        }
        self.pieces = saved(v, "pieces", self.pieces, PIECES.len() - 1);
        self.last = v["last"]
            .as_u64()
            .map(|i| (i as usize).min(PIECES.len() - 1));
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!("x＝{}、{} 段", self.signed(), PIECES[self.pieces]),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    // mutation：折線端點、段數切法、最大誤差寫錯 → 對不上課文的數字
    #[test]
    fn 最大誤差跟課文一樣() {
        let got: Vec<String> = PIECES.iter().map(|&n| three(worst(n))).collect();
        assert_eq!(
            got,
            [
                "0.0430",
                "0.0127",
                "0.00344",
                "0.000899",
                "0.000230",
                "0.0000580"
            ]
        );
        let e = Expo::new(&json!({"x": -2.5}));
        let (n, f) = e.split();
        assert_eq!(n, 3);
        assert!(((-f64::from(n)).exp2() * real(f) - (-2.5f64).exp()).abs() < 1e-12);
    }

    // mutation：超出範圍沒夾住、14 位元那句出現在 16 段、重開掉了上一次的淡線 → 紅
    #[test]
    fn 參數夾住_32_段才說比_14_位元小_重開接回() {
        let e = Expo::new(&json!({"x": 5, "pieces": 100}));
        assert_eq!((e.x, PIECES[e.pieces]), (0.0, 32));
        let mut m = Math::new("expo", &json!({})).unwrap();
        m.set("pieces", 4.0);
        assert_eq!(m.parts()[0].lines.len(), 5);
        m.set("pieces", 5.0);
        assert_eq!(m.parts()[0].lines.len(), 6);
        m.set("x", -10.0);
        assert_eq!(m.parts()[0].lines[0].value, "往右移 14 格");
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("expo", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        let mut e = Expo::new(&json!({"x": -10, "pieces": 1}));
        for at in [0.0, 5.0, 2.0] {
            e.set("pieces", at);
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
