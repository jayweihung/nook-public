//! 量一個很小的電壓（#1452，課 chip-noise-01）：電阻的熱雜訊疊在正弦波上。電阻、頻寬越大雜訊越大，
//! 平均越多次越小（都是開根號），訊號不變。亂數是固定種子的 splitmix64，拉電阻、頻寬只是同一批放大縮小。
use super::inference::{index, press, saved, seen};
use super::*;

const R: [(f64, &str); 5] = [
    (100.0, "100 Ω"),
    (1e3, "1 kΩ"),
    (1e4, "10 kΩ"),
    (1e5, "100 kΩ"),
    (1e6, "1 MΩ"),
];
const BW: [(f64, &str); 4] = [
    (1e3, "1 kHz"),
    (1e4, "10 kHz"),
    (1e5, "100 kHz"),
    (1e6, "1 MHz"),
];
const AVG: [u32; 5] = [1, 4, 16, 64, 256];
const POINTS: usize = 200;
const BINS: usize = 21;
const BOLTZMANN: f64 = 1.380649e-23;
const KELVIN: f64 = 300.0;

const HEIGHT: f64 = 376.0;
const SIDE: f64 = 10.0;
/// 波形的中線、往上往下各多高
const WAVE_MID: f64 = 110.0;
const WAVE_HALF: f64 = 80.0;
/// 直方圖的底和最高
const BASE: f64 = 350.0;
const TALL: f64 = 112.0;

/// splitmix64 加 Box–Muller（一次用兩個亂數、只取 cos 那個）
pub(super) struct Rand(pub(super) u64);

impl Rand {
    pub(super) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn gauss(&mut self) -> f64 {
        const SPAN: f64 = (1u64 << 53) as f64;
        let u = ((self.next() >> 11) + 1) as f64 / SPAN;
        let v = (self.next() >> 11) as f64 / SPAN;
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}

fn rms(v: &[f64]) -> f64 {
    (v.iter().map(|x| x * x).sum::<f64>() / v.len() as f64).sqrt()
}

/// 不小於 `v` 的 1、2、5×10ᵏ
pub(super) fn nice(v: f64) -> f64 {
    let unit = 10f64.powf(v.log10().floor());
    let k = [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .find(|k| k * unit >= v * (1.0 - 1e-9))
        .unwrap_or(10.0);
    k * unit
}

/// 不認得的值取最近的一檔（照倍數比）
pub(super) fn nearest(v: &Value, steps: &[f64], or: usize) -> usize {
    let Some(v) = v.as_f64().filter(|v| v.is_finite() && *v > 0.0) else {
        return or;
    };
    let far = |i: &usize| (steps[*i] / v).ln().abs();
    (0..steps.len())
        .min_by(|a, b| far(a).total_cmp(&far(b)))
        .unwrap_or(or)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Noise {
    r: usize,
    bw: usize,
    avg: usize,
    /// 正弦波的最高點，µV
    amp: f64,
    seed: u64,
}

/// 一次量到的：真的訊號、量到的減真的（都是 µV）
struct Shot {
    signal: Vec<f64>,
    error: Vec<f64>,
}

impl Noise {
    pub(super) fn new(params: &Value) -> Self {
        Self {
            r: nearest(&params["r"], &R.map(|r| r.0), 2),
            bw: nearest(&params["bw"], &BW.map(|b| b.0), 2),
            avg: nearest(&params["avg"], &AVG.map(f64::from), 0),
            amp: params["signal_uv"]
                .as_f64()
                .filter(|v| v.is_finite())
                .unwrap_or(2.0)
                .clamp(0.0, 1000.0),
            seed: 1,
        }
    }

    /// 量一次的雜訊，µV
    fn one(&self) -> f64 {
        (4.0 * BOLTZMANN * KELVIN * R[self.r].0 * BW[self.bw].0).sqrt() * 1e6
    }

    /// 平均以後算的雜訊
    fn expected(&self) -> f64 {
        self.one() / f64::from(AVG[self.avg]).sqrt()
    }

    fn shot(&self) -> Shot {
        let (mut rand, n, sd) = (Rand(self.seed), AVG[self.avg], self.one());
        let error = (0..POINTS)
            .map(|_| (0..n).map(|_| rand.gauss()).sum::<f64>() / f64::from(n) * sd)
            .collect();
        let signal = (0..POINTS)
            .map(|i| self.amp * (std::f64::consts::TAU * 2.0 * i as f64 / POINTS as f64).sin())
            .collect();
        Shot { signal, error }
    }

    fn lines(&self, shot: &Shot) -> Vec<Line> {
        let uv = |v: f64| format!("{} µV", num(v, 3));
        let signal = rms(&shot.signal);
        let snr = if signal > 0.0 {
            format!("{} dB", num(20.0 * (signal / self.expected()).log10(), 1))
        } else {
            "沒有訊號".into()
        };
        vec![
            line("算的雜訊", uv(self.expected()), Tone::Plain),
            line("這 200 點量到的雜訊", uv(rms(&shot.error)), Tone::Plain),
            line("訊號", uv(signal), Tone::Plain),
            line("訊噪比", snr, Tone::Plain),
        ]
    }

    fn wave(&self, shot: &Shot, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let got: Vec<f64> = (shot.signal.iter().zip(&shot.error))
            .map(|(s, e)| s + e)
            .collect();
        let most = (got.iter().chain(&shot.signal)).fold(0.0f64, |m, v| m.max(v.abs()));
        let grid = nice(most.max(1e-9) / 4.0);
        text(
            out,
            format!("一格 {} µV", num(grid, 3)),
            SIDE,
            12.0,
            c.c.fg,
            TextAlign::Left,
        );
        text(
            out,
            "虛線：真的　實線：量到的",
            w - SIDE,
            12.0,
            c.c.muted,
            TextAlign::Right,
        );
        let y = |v: f64| WAVE_MID - v / (4.0 * grid) * WAVE_HALF;
        for k in -4..=4 {
            let at = y(f64::from(k) * grid);
            let color = if k == 0 {
                c.c.muted
            } else {
                mix(c.c.bg, c.c.line, 0.7)
            };
            segment(out, (SIDE, at), (w - SIDE, at), color, 1.0, false);
        }
        let x = |i: usize| SIDE + (w - 2.0 * SIDE) * i as f64 / (POINTS - 1) as f64;
        // 量到的在下面，真的虛線疊上去才看得到
        for (values, color, width, dash) in [
            (&got, c.c.accent, 1.2, vec![]),
            (&shot.signal, c.c.fg, 2.0, vec![5.0, 4.0]),
        ] {
            let path = (values.iter().enumerate())
                .map(|(i, v)| match i {
                    0 => PathOp::MoveTo(x(i), y(*v)),
                    _ => PathOp::LineTo(x(i), y(*v)),
                })
                .collect();
            out.push(Prim::Stroke {
                path,
                color: css(color),
                width,
                dash,
                cap: LineCap::Round,
            });
        }
    }

    fn histogram(&self, shot: &Shot, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let sd = self.expected();
        // 橫軸固定是正負四倍算的雜訊，超出的算進最邊那格
        let bin = 8.0 * sd / BINS as f64;
        let mut count = [0usize; BINS];
        for e in &shot.error {
            let i = ((e + 4.0 * sd) / bin).floor().clamp(0.0, (BINS - 1) as f64);
            count[i as usize] += 1;
        }
        let bell = |e: f64| {
            let z = e / sd;
            POINTS as f64 * bin * (-z * z / 2.0).exp() / (sd * std::f64::consts::TAU.sqrt())
        };
        let top = (count.iter().copied().max().unwrap_or(0) as f64).max(bell(0.0)) * 1.05;
        let x = |e: f64| SIDE + (w - 2.0 * SIDE) * (e + 4.0 * sd) / (8.0 * sd);
        let y = |n: f64| BASE - TALL * n / top;
        text(
            out,
            "量到的減真的，各有幾點",
            SIDE,
            212.0,
            c.c.fg,
            TextAlign::Left,
        );
        let slot = (w - 2.0 * SIDE) / BINS as f64;
        for (i, &n) in count.iter().enumerate() {
            if n > 0 {
                let at = SIDE + slot * i as f64 + 1.0;
                let high = BASE - y(n as f64);
                fill(
                    out,
                    at,
                    y(n as f64),
                    slot - 2.0,
                    high,
                    mix(c.c.bg, c.c.accent, 0.6),
                );
            }
        }
        segment(out, (SIDE, BASE), (w - SIDE, BASE), c.c.muted, 1.0, false);
        let path = (0..=80)
            .map(|i| {
                let e = -4.0 * sd + 8.0 * sd * f64::from(i) / 80.0;
                match i {
                    0 => PathOp::MoveTo(x(e), y(bell(e))),
                    _ => PathOp::LineTo(x(e), y(bell(e))),
                }
            })
            .collect();
        out.push(Prim::Stroke {
            path,
            color: css(c.c.fg),
            width: 1.5,
            dash: vec![],
            cap: LineCap::Round,
        });
        for (side, sign) in [(-1.0, "−"), (1.0, "＋")] {
            let at = x(side * sd);
            segment(out, (at, BASE - TALL), (at, BASE), c.z, 1.5, true);
            text(
                out,
                format!("{sign}{}", num(sd, 3)),
                at,
                BASE + 14.0,
                c.z,
                TextAlign::Center,
            );
        }
        text(
            out,
            "µV",
            w - SIDE,
            BASE + 14.0,
            c.c.muted,
            TextAlign::Right,
        );
    }
}

impl Panel for Noise {
    fn parts(&self) -> Vec<Part> {
        let slide = |key: &str, label: &str, at: usize, steps: usize, say: String| Knob::Slide {
            key: key.into(),
            label: label.into(),
            lo: 0.0,
            hi: (steps - 1) as f64,
            step: 1.0,
            v: at as f64,
            text: say,
        };
        vec![Part {
            knobs: vec![
                slide("r", "電阻", self.r, R.len(), R[self.r].1.into()),
                slide("bw", "頻寬", self.bw, BW.len(), BW[self.bw].1.into()),
                slide(
                    "avg",
                    "平均",
                    self.avg,
                    AVG.len(),
                    format!("{} 次", AVG[self.avg]),
                ),
                press("again", "再量一次"),
            ],
            lines: self.lines(&self.shot()),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        HEIGHT
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let shot = self.shot();
        self.wave(&shot, w, c, &mut out);
        self.histogram(&shot, w, c, &mut out);
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "r" => self.r = index(v, R.len() - 1),
            "bw" => self.bw = index(v, BW.len() - 1),
            "avg" => self.avg = index(v, AVG.len() - 1),
            "again" => self.seed = self.seed.saturating_add(1),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"r": self.r, "bw": self.bw, "avg": self.avg, "seed": self.seed})
    }

    fn load(&mut self, v: &Value) {
        self.r = saved(v, "r", self.r, R.len() - 1);
        self.bw = saved(v, "bw", self.bw, BW.len() - 1);
        self.avg = saved(v, "avg", self.avg, AVG.len() - 1);
        if let Some(seed) = v["seed"].as_u64().filter(|s| *s > 0) {
            self.seed = seed;
        }
    }

    fn seen(&self) -> Vec<String> {
        seen(
            format!(
                "電阻 {}、頻寬 {}、平均 {} 次",
                R[self.r].1, BW[self.bw].1, AVG[self.avg]
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：亂數取法、Box–Muller、平均、k 或 T 寫錯 → 對不上參考程式（ref.txt）
    #[test]
    fn 跟參考程式的數字一樣() {
        let mut rand = Rand(1);
        let first: Vec<f64> = (0..3).map(|_| (rand.gauss() * 1e6).round() / 1e6).collect();
        assert_eq!(first, [-0.02825, -0.22792, 0.103091]);
        for (r, bw, avg, calc, got, snr) in [
            (1e4, 1e5, 1, "4.070", "4.179", "-9.2"),
            (1e4, 1e5, 4, "2.035", "2.080", "-3.2"),
            (1e4, 1e5, 64, "0.509", "0.585", "8.9"),
            (1e4, 1e5, 256, "0.254", "0.247", "14.9"),
            (1e6, 1e5, 1, "40.704", "41.794", "-29.2"),
            (1e4, 1e3, 1, "0.407", "0.418", "10.8"),
            (100.0, 1e5, 1, "0.407", "0.418", "10.8"),
            (1e6, 1e6, 1, "128.716", "132.164", "-39.2"),
        ] {
            let n = Noise::new(&json!({"r": r, "bw": bw, "avg": avg}));
            let shot = n.shot();
            let db = 20.0 * (rms(&shot.signal) / n.expected()).log10();
            assert_eq!(format!("{:.3}", n.expected()), calc);
            assert_eq!(format!("{:.3}", rms(&shot.error)), got, "{r} {bw} {avg}");
            assert_eq!(format!("{db:.1}"), snr);
        }
    }

    #[test]
    fn 參數取最近的一檔_撥過記得住_沒訊號不寫無限大() {
        let n = Noise::new(&json!({"r": 30_000, "bw": 7, "avg": 100, "signal_uv": 5000}));
        assert_eq!((n.r, n.bw, n.avg, n.amp), (2, 0, 3, 1000.0));
        let mut m = Math::new("noise", &json!({"signal_uv": 0})).unwrap();
        assert_eq!(m.parts()[0].lines[3].value, "沒有訊號");
        super::super::tests::clean(&m, 1);
        let before = m.parts()[0].lines[1].value.clone();
        m.set("again", 1.0);
        assert_ne!(m.parts()[0].lines[1].value, before);
        m.set("r", 4.0);
        m.set("bw", 3.0);
        m.set("avg", 4.0);
        let mut again = Math::new("noise", &json!({"signal_uv": 0})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }

    // mutation：窄螢幕出界、兩個 ±σ 的字疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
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
        let mut n = Noise::new(&json!({"signal_uv": 1000}));
        for (r, bw) in [(0.0, 0.0), (4.0, 3.0), (2.0, 2.0)] {
            n.set("r", r);
            n.set("bw", bw);
            for w in [328.0, 800.0] {
                let out = n.prims(0, w, &crate::chip_theme::WAVE, &Em);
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
