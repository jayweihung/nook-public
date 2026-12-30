//! 波德圖（#1452，`kind=ac`）：上增益、下相位，共用一條對數頻率軸；截止頻率標一條直線和兩個點。
//! 掛在 [`crate::scope::Scope`] 上，電腦版和手機同一份。只畫：數字都是後端 ngspice 算的。

use nook_core::scope::{hz, Load};
use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

use crate::scope::{plot_w, Look, LEFT};
use crate::stats::Colors;

const TOP: f64 = 24.0;
const BOTTOM: f64 = 20.0;
/// 兩格中間放「相位」兩個字
const GAP: f64 = 22.0;
const PHASE: u32 = 0x56c8d8;
/// 增益軸最低畫到這裡：短路那種整條掉到很下面
const FLOOR_DB: f64 = -100.0;

#[derive(Default)]
pub struct Curve {
    /// log10(Hz)
    pub x: Vec<f64>,
    pub gain: Vec<f64>,
    pub phase: Vec<f64>,
}

pub struct Bode {
    pub now: Curve,
    /// 上一格，畫成淡線
    pub before: Option<Curve>,
    /// 截止那一點：log10(Hz)、增益、相位
    pub cut: Option<(f64, f64, f64)>,
    /// 每十倍頻掉多少（後端量的）
    pub slope: Option<f64>,
}

impl Curve {
    pub fn of(l: &Load) -> Self {
        Self {
            x: l.freq_hz.iter().map(|f| f.log10()).collect(),
            gain: l.gain_db.clone(),
            phase: l.phase_deg.clone(),
        }
    }
}

fn css(c: u32) -> String {
    format!("#{:06x}", c & 0xff_ffff)
}

/// a → b 走 t（0–1）
fn mix(a: u32, b: u32, t: f64) -> u32 {
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as f64;
    [16, 8, 0].iter().fold(0, |acc, &s| {
        acc | (((ch(a, s) + (ch(b, s) - ch(a, s)) * t).round() as u32) << s)
    })
}

fn text(s: String, x: f64, y: f64, color: u32, align: TextAlign) -> Prim {
    Prim::Text {
        text: s,
        x,
        y,
        font: make_font(11.0, "sans-serif", None),
        color: css(color),
        align,
        baseline: TextBaseline::Alphabetic,
    }
}

fn line(a: (f64, f64), b: (f64, f64), color: u32, dash: Vec<f64>) -> Prim {
    Prim::Stroke {
        path: vec![PathOp::MoveTo(a.0, a.1), PathOp::LineTo(b.0, b.1)],
        color: css(color),
        width: 1.0,
        dash,
        cap: LineCap::Butt,
    }
}

/// 一格的上下和刻度
struct Pane {
    top: f64,
    bottom: f64,
    lo: f64,
    hi: f64,
}

impl Pane {
    /// 照資料取整到 `step`；格子太密就把間隔加倍
    fn new<'a>(top: f64, bottom: f64, v: impl Iterator<Item = &'a f64>, step: f64) -> (Self, f64) {
        let (lo, hi) = v.fold((0f64, 0f64), |(a, b), &v| (a.min(v), b.max(v)));
        let lo = lo.max(FLOOR_DB.min(-360.0 * f64::from(step == 45.0)));
        let mut step = step;
        while (hi - lo) / step * 16.0 > bottom - top {
            step *= 2.0;
        }
        let (lo, hi) = ((lo / step).floor() * step, (hi / step).ceil() * step);
        let pad = step * 0.25;
        let pane = Pane {
            top,
            bottom,
            lo: if lo < hi { lo } else { hi - step } - pad,
            hi: hi + pad,
        };
        (pane, step)
    }

    fn y(&self, v: f64) -> f64 {
        let v = v.clamp(self.lo, self.hi);
        self.top + (self.hi - v) / (self.hi - self.lo) * (self.bottom - self.top)
    }
}

impl Bode {
    pub fn prims(
        &self,
        look: &Look,
        w: f64,
        h: f64,
        c: &Colors,
        m: &dyn TextMeasurer,
    ) -> Vec<Prim> {
        let (a, b) = look.win;
        let foot = h - BOTTOM;
        if b <= a || foot - TOP < GAP + 40.0 || w <= LEFT + 40.0 {
            return vec![];
        }
        let edge = LEFT + plot_w(w);
        let x = |v: f64| LEFT + (v - a) / (b - a) * plot_w(w);
        let split = TOP + (foot - TOP - GAP) * 0.55;
        let all = |f: fn(&Curve) -> &Vec<f64>| {
            (std::iter::once(&self.now).chain(&self.before)).flat_map(move |c| f(c).iter())
        };
        let (gain, gs) = Pane::new(TOP, split, all(|c| &c.gain), 10.0);
        let (phase, ps) = Pane::new(split + GAP, foot, all(|c| &c.phase), 45.0);
        let mut out = vec![];
        // 頻率：每十倍一條亮的、寫字；中間 2–9 淡的
        for d in a.floor() as i32..=b.ceil() as i32 {
            for k in 1..10 {
                let at = f64::from(d) + f64::from(k).log10();
                if at < a - 1e-9 || at > b + 1e-9 {
                    continue;
                }
                let color = mix(c.bg, c.line, if k == 1 { 0.9 } else { 0.35 });
                for p in [&gain, &phase] {
                    out.push(line((x(at), p.top), (x(at), p.bottom), color, vec![]));
                }
                if k == 1 {
                    let s = hz(10f64.powi(d));
                    let half = m.measure(&s, &make_font(11.0, "sans-serif", None)).width / 2.0;
                    // 太窄放不下這個字就不寫（clamp 的下限大過上限會 panic）
                    if plot_w(w) >= 2.0 * half {
                        let at = x(at).clamp(LEFT + half, edge - half);
                        out.push(text(s, at, h - 6.0, c.muted, TextAlign::Center));
                    }
                }
            }
        }
        for (p, step, unit) in [(&gain, gs, " dB"), (&phase, ps, "°")] {
            let mut v = ((p.lo / step).ceil()) * step;
            while v <= p.hi {
                out.push(line((LEFT, p.y(v)), (edge, p.y(v)), c.line, vec![4.0, 4.0]));
                let s = format!("{v:.0}{unit}");
                out.push(text(s, LEFT - 6.0, p.y(v) + 4.0, c.muted, TextAlign::Right));
                v += step;
            }
        }
        let path = |xs: &[f64], v: &[f64], p: &Pane, color: u32| Prim::Stroke {
            path: (xs.iter().zip(v).enumerate())
                .map(|(i, (&at, &v))| {
                    let (x, y) = (x(at), p.y(v));
                    if i == 0 {
                        PathOp::MoveTo(x, y)
                    } else {
                        PathOp::LineTo(x, y)
                    }
                })
                .collect(),
            color: css(color),
            width: 1.75,
            dash: vec![],
            cap: LineCap::Butt,
        };
        if let Some(o) = &self.before {
            out.push(path(&o.x, &o.gain, &gain, mix(c.bg, c.accent, 0.45)));
            out.push(path(&o.x, &o.phase, &phase, mix(c.bg, PHASE, 0.45)));
        }
        out.push(path(&self.now.x, &self.now.gain, &gain, c.accent));
        out.push(path(&self.now.x, &self.now.phase, &phase, PHASE));
        let wide = |s: &str| m.measure(s, &make_font(11.0, "sans-serif", None)).width;
        // 上面那一排三段字：增益靠左、每十倍頻靠右、截止跟著線走但不壓到兩邊
        let (mut lo, mut hi) = (LEFT, edge);
        if LEFT + wide("增益") <= edge {
            out.push(text(
                "增益".into(),
                LEFT,
                TOP - 8.0,
                c.accent,
                TextAlign::Left,
            ));
            lo += wide("增益") + 8.0;
        }
        if let Some(s) = self.slope {
            let s = format!("每十倍頻 {s:.0} dB");
            let need = wide(&s);
            if lo + need <= hi {
                out.push(text(s, hi, TOP - 8.0, c.muted, TextAlign::Right));
                hi -= need + 8.0;
            }
        }
        out.push(text(
            "相位".into(),
            LEFT,
            split + GAP - 6.0,
            PHASE,
            TextAlign::Left,
        ));
        if let Some((at, g, ph)) = self.cut.filter(|c| (a..=b).contains(&c.0)) {
            let px = x(at);
            out.push(line((px, TOP), (px, foot), c.fg, vec![]));
            let cut = format!("截止 {}", hz(10f64.powf(at)));
            let need = wide(&cut);
            if lo + need <= hi {
                let left = if px + 8.0 + need <= hi {
                    px + 8.0
                } else {
                    px - 8.0 - need
                };
                let left = left.clamp(lo, hi - need);
                out.push(text(cut, left, TOP - 8.0, c.fg, TextAlign::Left));
            }
            // 寫在線的右邊，放不下換左邊
            let mut tag = |s: String, y: f64| {
                let left = px + 8.0 + wide(&s) > edge;
                let (tx, align) = if left {
                    (px - 8.0, TextAlign::Right)
                } else {
                    (px + 8.0, TextAlign::Left)
                };
                out.push(text(s, tx, y, c.fg, align));
            };
            tag(format!("{g:.1} dB"), gain.y(g) - 5.0);
            tag(format!("{ph:.0}°"), phase.y(ph) - 5.0);
            for y in [gain.y(g), phase.y(ph)] {
                out.push(Prim::Rect {
                    x: px - 3.0,
                    y: y - 3.0,
                    w: 6.0,
                    h: 6.0,
                    color: css(c.fg),
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::of_sweep;
    use nook_core::sweep::{Spec, Sweep};
    use qt_chart::render::text::TextMeasurer;
    use serde_json::json;

    /// 照 RC 低通的公式做的一課：R 兩格，第三格電容短路（沒有截止頻率）
    fn lowpass() -> Sweep {
        let run = |i: usize, r: f64| {
            let fc = 1.0 / (2.0 * std::f64::consts::PI * r * 100e-9);
            let f: Vec<f64> = (0..=100)
                .map(|k| 10f64.powf(1.0 + f64::from(k) / 20.0))
                .collect();
            json!({"at": [i], "freq_hz": f,
                   "gain_db": f.iter().map(|f| -10.0 * (1.0 + (f / fc).powi(2)).log10()).collect::<Vec<_>>(),
                   "phase_deg": f.iter().map(|f| -(f / fc).atan().to_degrees()).collect::<Vec<_>>(),
                   "measure": {"f3db_hz": fc, "phase_at_f3db_deg": -45.0, "slope_db_dec": -20.0},
                   "marks": [{"kind": "f3db", "f": fc, "gain_db": -3.01, "phase_deg": -45.0}]})
        };
        let spec: Spec = serde_json::from_value(json!({
            "kind": "ac", "temp_c": 27, "cell": "RC 低通",
            "knobs": [{"key": "r", "name": "電阻", "unit": "Ω", "values": [1000, 10000], "start": 0}],
            "runs": [run(0, 1000.0), run(1, 10000.0)]
        }))
        .unwrap();
        Sweep::new(spec).expect("沒有 vdd 也要開得起來")
    }

    struct Ruler;
    impl TextMeasurer for Ruler {
        fn measure(&self, s: &str, _: &str) -> qt_chart::render::text::TextMetrics {
            qt_chart::render::text::TextMetrics {
                width: s.chars().count() as f64 * 7.0,
                ascent: 8.0,
                descent: 3.0,
            }
        }
    }

    fn words(s: &Sweep, w: f64, h: f64) -> Vec<(String, f64, f64)> {
        let (view, look) = of_sweep(s, None).unwrap();
        (view.prims(&look, w, h, &crate::chip_theme::COLORS, &Ruler))
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, x, y, .. } => Some((text, x, y)),
                _ => None,
            })
            .collect()
    }

    // mutation：軸不是對數、截止點沒換成 log、撥旋鈕後沒留上一格 → 這裡會不一樣
    #[test]
    fn 兩格共用對數軸() {
        let mut s = lowpass();
        assert!(!s.can_guess() && s.first().is_none());
        assert!(!s.setup().contains('電'), "沒有電源可寫：{}", s.setup());
        let t = words(&s, 600.0, 400.0);
        let at = |w: &str| {
            t.iter()
                .find(|x| x.0 == w)
                .unwrap_or_else(|| panic!("缺 {w}"))
        };
        // 每十倍一樣寬
        // 頭尾的字會往內靠，拿中間的比
        let gap = at("1 kHz").1 - at("100 Hz").1;
        assert!((at("10 kHz").1 - at("1 kHz").1 - gap).abs() < 6.0);
        for w in [
            "截止 1.59 kHz",
            "-3.0 dB",
            "-45°",
            "每十倍頻 -20 dB",
            "增益",
            "相位",
        ] {
            at(w);
        }
        let rows = s.rows();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].now, "1.59 kHz");
        assert!(s.set(0, 1));
        assert!(
            s.say(None).ends_with("截止頻率從 1.59 kHz 變 159 Hz"),
            "{}",
            s.say(None)
        );
        let (view, _) = of_sweep(&s, None).unwrap();
        assert!(view.bode.unwrap().before.is_some());
        // 窄、矮都不畫出界，太小就不畫
        for (w, h) in [(280.0, 200.0), (360.0, 300.0)] {
            for (word, x, y) in words(&s, w, h) {
                assert!(
                    (0.0..=w).contains(&x) && (0.0..=h).contains(&y),
                    "{word} {x} {y}"
                );
            }
        }
        assert!(words(&s, 300.0, 60.0).is_empty());
    }

    /// 字寬照中文 11、英數 6 估
    struct Wide;
    impl TextMeasurer for Wide {
        fn measure(&self, s: &str, _: &str) -> qt_chart::render::text::TextMetrics {
            qt_chart::render::text::TextMetrics {
                width: s
                    .chars()
                    .map(|c| if c.is_ascii() { 6.0 } else { 11.0 })
                    .sum(),
                ascent: 8.0,
                descent: 3.0,
            }
        }
    }

    // mutation：截止那個字不避開兩邊、太窄時 clamp 照做 → 紅
    #[test]
    fn 上面那排字不互疊_太窄不當掉() {
        let curve = || Curve {
            x: vec![1.0, 6.0],
            gain: vec![0.0, -40.0],
            phase: vec![0.0, -90.0],
        };
        let look = Look {
            win: (1.0, 6.0),
            ..of_sweep(&lowpass(), None).unwrap().1
        };
        for k in 0..=50 {
            let at = 1.0 + f64::from(k) / 10.0;
            let b = Bode {
                now: curve(),
                before: None,
                cut: Some((at, -3.0, -45.0)),
                slope: Some(-20.0),
            };
            let draw = |w| b.prims(&look, w, 300.0, &crate::chip_theme::COLORS, &Wide);
            for w in 1..360 {
                draw(f64::from(w));
            }
            for w in 360..=900 {
                let mut row: Vec<(f64, f64, String)> = draw(f64::from(w))
                    .into_iter()
                    .filter_map(|p| match p {
                        Prim::Text {
                            text, x, y, align, ..
                        } if y == TOP - 8.0 => {
                            let n = Wide.measure(&text, "").width;
                            let left = match align {
                                TextAlign::Right => x - n,
                                TextAlign::Center => x - n / 2.0,
                                _ => x,
                            };
                            Some((left, left + n, text))
                        }
                        _ => None,
                    })
                    .collect();
                row.sort_by(|a, b| a.0.total_cmp(&b.0));
                assert_eq!(row.len(), 3, "寬 {w}、截止 10^{at}：{row:?}");
                assert!(
                    row.windows(2).all(|p| p[0].1 <= p[1].0),
                    "寬 {w}、截止 10^{at}：{row:?}"
                );
            }
        }
    }
}
