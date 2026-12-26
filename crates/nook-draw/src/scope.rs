//! 示波器（#936）：輸入、輸出的電壓疊在同一張圖，橫的是時間（資料是 ns，軸照長短寫 ns、µs、ms）、直的是電壓；
//! 0、一半、電源三條虛線，量測的那段鋪一塊淡底。輸出 qt-chart 的 Prim（CSS 像素、pr=1）。
//! 只畫：量測後端量好、縮放和讀電壓在 core。
use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

use crate::stats::Colors;

/// 左邊寫電壓那一欄
pub const LEFT: f64 = 52.0;
/// 上面寫每條線名字和游標電壓那一條
const TOP: f64 = 24.0;
/// 下面時間軸
const BOTTOM: f64 = 20.0;
const RIGHT: f64 = 8.0;
const FONT_PX: f64 = 11.0;
const TICK_PX: f64 = 100.0;
/// 輸入照順序用的顏色（黃、青）
const INPUT: [u32; 2] = [0xe8c14a, 0x56c8d8];
/// 第二條輸出起用的顏色（紫、粉）；第一條是 accent 的綠
const OUTPUT: [u32; 2] = [0xa371e8, 0xe0588f];

pub struct Trace {
    pub name: String,
    pub input: bool,
    pub v: Vec<f64>,
    /// 游標那一刻的電壓
    pub at: Option<f64>,
}

pub struct Scope {
    pub t: Vec<f64>,
    pub traces: Vec<Trace>,
    pub vdd: f64,
    /// 拿來比的上一條輸出（時間、電壓），畫成淡線
    pub ghosts: Vec<(Vec<f64>, Vec<f64>)>,
    /// 他先猜的那條（#1194）：虛線，自己畫的點有圓點；頭尾是接上去的不畫點
    pub guess: Vec<(f64, f64)>,
}

/// 畫面現在的樣子
#[derive(Clone, Copy, Debug, Default)]
pub struct Look {
    pub win: (f64, f64),
    /// 選的量測量的那段
    pub band: Option<(f64, f64)>,
    pub cursor: Option<f64>,
    pub cursor2: Option<f64>,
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

fn font() -> String {
    make_font(FONT_PX, "sans-serif", None)
}

fn text(s: String, x: f64, y: f64, color: u32, align: TextAlign) -> Prim {
    Prim::Text {
        text: s,
        x,
        y,
        font: font(),
        color: css(color),
        align,
        baseline: TextBaseline::Alphabetic,
    }
}

fn stroke(path: Vec<PathOp>, color: u32, width: f64, dash: Vec<f64>) -> Prim {
    Prim::Stroke {
        path,
        color: css(color),
        width,
        dash,
        cap: LineCap::Butt,
    }
}

/// 畫圖區多寬（扣掉左邊電壓欄）
pub fn plot_w(w: f64) -> f64 {
    (w - LEFT - RIGHT).max(1.0)
}

/// 畫面 x 對到的時間；點在圖區外回 None
pub fn time_at(win: (f64, f64), w: f64, x: f64) -> Option<f64> {
    let k = (x - LEFT) / plot_w(w);
    (0.0..=1.0)
        .contains(&k)
        .then_some(win.0 + k * (win.1 - win.0))
}

/// 時間軸用哪個單位（時間都是 ns）：看的這段有多長。回 (單位字, 一個單位是幾 ns)
fn axis_unit(span_ns: f64) -> (&'static str, f64) {
    if span_ns >= 2e6 {
        ("ms", 1e6)
    } else if span_ns >= 2e3 {
        ("µs", 1e3)
    } else {
        ("ns", 1.)
    }
}

/// 刻度間距：1、2、5 × 10^k
fn tick_step(span: f64, plot: f64) -> f64 {
    let want = span / (plot / TICK_PX).max(1.0);
    let mag = 10f64.powf(want.log10().floor());
    let m = want / mag;
    mag * if m <= 1.5 {
        1.0
    } else if m <= 3.5 {
        2.0
    } else if m <= 7.5 {
        5.0
    } else {
        10.0
    }
}

/// 猜的那條的顏色：跟輸出、輸入都分得開
const GUESS: u32 = 0xf0a07a;

impl Scope {
    /// 圖上這一點是什麼時間、幾伏特（猜曲線用）；不在圖區裡是 None
    pub fn point_at(&self, win: (f64, f64), w: f64, h: f64, x: f64, y: f64) -> Option<(f64, f64)> {
        let (lo, hi) = self.volts();
        let k = (y - TOP) / (h - BOTTOM - TOP).max(1.0);
        let t = time_at(win, w, x)?;
        (0.0..=1.0).contains(&k).then_some((t, hi - k * (hi - lo)))
    }

    /// 電壓軸的上下：0 到電源，過衝也放得下，兩邊各留一點
    fn volts(&self) -> (f64, f64) {
        let ghosts = self.ghosts.iter().map(|g| &g.1);
        let all = self.traces.iter().map(|t| &t.v).chain(ghosts).flatten();
        let (lo, hi) = all.fold((0f64, self.vdd), |(a, b), &v| (a.min(v), b.max(v)));
        let pad = (hi - lo) * 0.06;
        (lo - pad, hi + pad)
    }

    /// 畫面這段的線：窗外的不畫，左右邊各補到剛好切在邊上；同一個像素裡只留最高最低
    fn path(t: &[f64], v: &[f64], look: &Look, w: f64, y: impl Fn(f64) -> f64) -> Vec<PathOp> {
        let (a, b) = look.win;
        let n = t.len().min(v.len());
        let t = &t[..n];
        let x = |t: f64| LEFT + (t - a) / (b - a) * plot_w(w);
        // 兩點中間照直線算
        let at = |i: usize, s: f64| {
            let k = (s - t[i - 1]) / (t[i] - t[i - 1]);
            v[i - 1] + (v[i] - v[i - 1]) * k
        };
        let (from, to) = (
            t.partition_point(|s| *s < a),
            t.partition_point(|s| *s <= b),
        );
        let mut pts: Vec<(f64, f64)> = vec![];
        if from > 0 && from < n {
            pts.push((LEFT, y(at(from, a))));
        }
        // 同一個像素裡：進來的、最低、最高、出去的，超過四個點就換掉中間的
        let mut col: Vec<(f64, f64)> = vec![];
        let flush = |col: &mut Vec<(f64, f64)>, pts: &mut Vec<(f64, f64)>| {
            if col.len() > 4 {
                let by = |a: &&(f64, f64), b: &&(f64, f64)| a.1.total_cmp(&b.1);
                let lo = *col.iter().min_by(by).unwrap_or(&col[0]);
                let hi = *col.iter().max_by(by).unwrap_or(&col[0]);
                let (first, last) = (col[0], col[col.len() - 1]);
                *col = vec![first, lo, hi, last];
            }
            pts.append(col);
        };
        for i in from..to {
            let p = (x(t[i]), y(v[i]));
            if col.first().is_some_and(|c| c.0.floor() != p.0.floor()) {
                flush(&mut col, &mut pts);
            }
            col.push(p);
        }
        flush(&mut col, &mut pts);
        if to > 0 && to < n {
            pts.push((x(b), y(at(to, b))));
        }
        (pts.into_iter().enumerate())
            .map(|(i, (x, y))| {
                if i == 0 {
                    PathOp::MoveTo(x, y)
                } else {
                    PathOp::LineTo(x, y)
                }
            })
            .collect()
    }

    fn color(&self, i: usize, c: &Colors) -> u32 {
        let input = self.traces[i].input;
        let nth = self.traces[..i].iter().filter(|t| t.input == input).count();
        if input {
            INPUT[nth % INPUT.len()]
        } else if nth == 0 {
            c.accent
        } else {
            OUTPUT[(nth - 1) % OUTPUT.len()]
        }
    }

    pub fn prims(
        &self,
        look: &Look,
        w: f64,
        h: f64,
        c: &Colors,
        m: &dyn TextMeasurer,
    ) -> Vec<Prim> {
        let (a, b) = look.win;
        let bottom = h - BOTTOM;
        if b <= a || bottom <= TOP || w <= LEFT + RIGHT {
            return vec![];
        }
        let (lo, hi) = self.volts();
        let y = |v: f64| TOP + (hi - v) / (hi - lo) * (bottom - TOP);
        let x = |t: f64| LEFT + (t - a) / (b - a) * plot_w(w);
        let edge = LEFT + plot_w(w);
        let mut out = vec![];
        if let Some((t0, t1)) = look.band {
            let (x0, x1) = (x(t0).clamp(LEFT, edge), x(t1).clamp(LEFT, edge));
            if x1 > x0 {
                out.push(Prim::Rect {
                    x: x0,
                    y: TOP,
                    w: x1 - x0,
                    h: bottom - TOP,
                    color: css(mix(c.bg, c.accent, 0.18)),
                });
            }
        }
        // 時間刻度：照看的這段多長寫 ns、µs、ms（555 一段長到幾十 ms）
        let (unit, per) = axis_unit(b - a);
        let step = tick_step((b - a) / per, plot_w(w));
        let digits = (-step.log10().floor()).max(0.0) as usize;
        let first = (a / per / step).ceil();
        for k in 0..((b - a) / per / step) as usize + 2 {
            let t = (first + k as f64) * step;
            if t * per > b {
                break;
            }
            let x = x(t * per);
            out.push(Prim::Rect {
                x: x - 0.5,
                y: TOP,
                w: 1.0,
                h: bottom - TOP,
                color: css(mix(c.bg, c.line, 0.6)),
            });
            if x + 30.0 <= w {
                out.push(text(
                    format!("{t:.digits$}"),
                    x + 3.0,
                    h - 6.0,
                    c.muted,
                    TextAlign::Left,
                ));
            }
        }
        out.push(text(unit.into(), 6.0, h - 6.0, c.muted, TextAlign::Left));
        // 0、一半、電源
        for v in [0.0, self.vdd / 2.0, self.vdd] {
            let y = y(v);
            out.push(stroke(
                vec![PathOp::MoveTo(LEFT, y), PathOp::LineTo(edge, y)],
                c.line,
                1.0,
                vec![4.0, 4.0],
            ));
            out.push(text(
                format!("{v:.2} V"),
                LEFT - 6.0,
                y + 4.0,
                c.muted,
                TextAlign::Right,
            ));
        }
        for (t, v) in &self.ghosts {
            let p = Self::path(t, v, look, w, y);
            out.push(stroke(p, mix(c.bg, c.accent, 0.45), 1.5, vec![]));
        }
        // 輸出最後畫，蓋在輸入上面
        for input in [true, false] {
            for (i, t) in self.traces.iter().enumerate() {
                if t.input == input {
                    let p = Self::path(&self.t, &t.v, look, w, y);
                    out.push(stroke(p, self.color(i, c), 1.75, vec![]));
                }
            }
        }
        if self.guess.len() > 1 {
            let (t, v): (Vec<f64>, Vec<f64>) = self.guess.iter().copied().unzip();
            let p = Self::path(&t, &v, look, w, y);
            out.push(stroke(p, GUESS, 2.0, vec![6.0, 4.0]));
            for (t, v) in self.guess.iter().filter(|p| p.0 > a && p.0 < b) {
                out.push(Prim::Rect {
                    x: x(*t) - 2.5,
                    y: y(*v) - 2.5,
                    w: 5.0,
                    h: 5.0,
                    color: css(GUESS),
                });
            }
        }
        for (t, dash) in [(look.cursor, vec![]), (look.cursor2, vec![3.0, 3.0])] {
            let Some(t) = t.filter(|t| (a..=b).contains(t)) else {
                continue;
            };
            let x = x(t);
            out.push(stroke(
                vec![PathOp::MoveTo(x, TOP), PathOp::LineTo(x, bottom)],
                c.fg,
                1.0,
                dash,
            ));
        }
        // 上面一排：名字，放了游標帶那一刻的電壓；放不下就不寫後面的
        let f = font();
        let mut at = LEFT;
        for (i, t) in self.traces.iter().enumerate() {
            let kind = if t.input { "輸入" } else { "輸出" };
            let s = match t.at {
                Some(v) => format!("{kind} {} {v:.2} V", t.name),
                None => format!("{kind} {}", t.name),
            };
            let tw = m.measure(&s, &f).width;
            if at + tw > w {
                break;
            }
            out.push(text(s, at, TOP - 9.0, self.color(i, c), TextAlign::Left));
            at += tw + 18.0;
        }
        for (s, on, color) in [
            (
                "淡線：上一格",
                !self.ghosts.is_empty(),
                mix(c.bg, c.accent, 0.6),
            ),
            ("虛線：你猜的", self.guess.len() > 1, GUESS),
        ] {
            let tw = m.measure(s, &f).width;
            if on && at + tw <= w {
                out.push(text(s.into(), at, TOP - 9.0, color, TextAlign::Left));
                at += tw + 18.0;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：上下顛倒、漏掉左邊留給字的寬 → 點這裡、線畫在別處；不擋圖外 → 點到圖例也放一點
    #[test]
    fn 點在圖上_畫出來就在那裡() {
        let s = Scope {
            guess: vec![(0.25, 0.4), (0.75, 1.2)],
            ..scope(vec![0., 1.], vec![0., 1.8])
        };
        let look = Look {
            win: (0., 1.),
            ..Default::default()
        };
        let prims = s.prims(&look, 400., 240., &C, &crate::wiki_chart::EstMeasurer);
        let dots: Vec<(f64, f64)> = (prims.iter())
            .filter_map(|p| match p {
                Prim::Rect { x, y, w, h, color } if *color == css(GUESS) => {
                    Some((x + w / 2., y + h / 2.))
                }
                _ => None,
            })
            .collect();
        assert_eq!(dots.len(), 2);
        for ((x, y), (t, v)) in dots.into_iter().zip(&s.guess) {
            let (a, b) = s.point_at(look.win, 400., 240., x, y).unwrap();
            assert!((a - t).abs() < 1e-6 && (b - v).abs() < 1e-6, "{a} {b}");
        }
        assert!(s.point_at(look.win, 400., 240., 200., 2.).is_none());
    }
    use qt_chart::render::text::FixedWidthMeasurer;

    const C: Colors = crate::chip_theme::COLORS;

    fn scope(t: Vec<f64>, v: Vec<f64>) -> Scope {
        Scope {
            t,
            vdd: 1.8,
            ghosts: vec![],
            guess: vec![],
            traces: vec![Trace {
                name: "Y".into(),
                input: false,
                v,
                at: Some(0.9),
            }],
        }
    }

    fn line(p: &[Prim]) -> Vec<(f64, f64)> {
        (p.iter())
            .find_map(|p| match p {
                Prim::Stroke { path, dash, .. } if dash.is_empty() => Some(path),
                _ => None,
            })
            .unwrap()
            .iter()
            .map(|o| match o {
                PathOp::MoveTo(x, y) | PathOp::LineTo(x, y) => (*x, *y),
                _ => unreachable!(),
            })
            .collect()
    }

    fn look(a: f64, b: f64) -> Look {
        Look {
            win: (a, b),
            ..Default::default()
        }
    }

    #[test]
    fn 兩條輸出不同色() {
        let mut s = scope(vec![0.0, 10.0], vec![0.0, 1.8]);
        s.traces.push(Trace {
            name: "C".into(),
            input: false,
            v: vec![0.6, 1.2],
            at: None,
        });
        let c = &C;
        assert_eq!(s.color(0, c), c.accent);
        assert_eq!(s.color(1, c), OUTPUT[0]);
    }

    // mutation：放大到兩個取樣點中間時沒補邊 → 一條線都沒有
    #[test]
    fn 放大到兩點中間也有線() {
        let s = scope(vec![0., 1., 2.], vec![0., 1.8, 1.8]);
        let l = line(&s.prims(&look(0.4, 0.6), 500., 300., &C, &FixedWidthMeasurer));
        assert_eq!(l.len(), 2);
        assert!((l[0].0 - LEFT).abs() < 1e-6 && (l[1].0 - (LEFT + plot_w(500.))).abs() < 1e-6);
        assert!(l[0].1 > l[1].1, "往上走，y 變小");
    }

    // mutation：只留第一個點 → 尖峰不見
    #[test]
    fn 點很多時尖峰還在() {
        let n = 50_000;
        let t: Vec<f64> = (0..n).map(|i| i as f64).collect();
        let mut v = vec![0.0; n];
        v[25_003] = 1.8;
        let s = scope(t, v);
        let l = line(&s.prims(
            &look(0., n as f64 - 1.),
            500.,
            300.,
            &C,
            &FixedWidthMeasurer,
        ));
        assert!(l.len() <= 4 * 501, "{}", l.len());
        let (top, low) = l
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
        assert!(low - top > 200., "尖峰還在");
        assert!(
            l.windows(2).all(|p| p[1].0 >= p[0].0 - 1.0),
            "不往回畫超過一個像素"
        );
    }

    // mutation：電壓軸沒算淡線 → 過衝的淡線跑到圖外；畫在上面 → 第一條就是現在的
    #[test]
    fn 淡線在底下_放得下() {
        let mut s = scope(vec![0., 1.], vec![0., 1.8]);
        s.ghosts = vec![(vec![0., 1.], vec![0., 3.])];
        let p = s.prims(&look(0., 1.), 500., 300., &C, &FixedWidthMeasurer);
        let g = line(&p);
        assert!(g[1].1 >= TOP, "{g:?}");
        let n = (p.iter())
            .filter(|p| matches!(p, Prim::Stroke { dash, .. } if dash.is_empty()))
            .count();
        assert_eq!(n, 2);
        assert!(line(&p)[1].1 < p_y(&p), "淡線先畫");
    }

    /// 最後一條實線的終點多高
    fn p_y(p: &[Prim]) -> f64 {
        let rev: Vec<Prim> = p.iter().rev().cloned().collect();
        line(&rev)[1].1
    }

    fn words(p: &[Prim]) -> Vec<String> {
        (p.iter())
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    // mutation：單位寫死 ns → 555 的 23 ms 寫成 23000000 ns；刻度沒除單位 → 字是 5000000
    #[test]
    fn 時間軸照長短換單位() {
        let s = scope(vec![0., 2.3e7], vec![0., 1.8]);
        let w = words(&s.prims(&look(0., 2.3e7), 500., 300., &C, &FixedWidthMeasurer));
        assert!(
            w.contains(&"ms".to_string()) && w.contains(&"10".to_string()),
            "{w:?}"
        );
        let w = words(&s.prims(&look(0., 1.5e4), 500., 300., &C, &FixedWidthMeasurer));
        assert!(
            w.contains(&"µs".to_string()) && w.contains(&"10".to_string()),
            "{w:?}"
        );
        let w = words(&s.prims(&look(0., 3.), 500., 300., &C, &FixedWidthMeasurer));
        assert!(w.contains(&"ns".to_string()), "{w:?}");
    }

    #[test]
    fn 點的位置換時間() {
        assert_eq!(time_at((1., 3.), 500., LEFT), Some(1.));
        assert_eq!(time_at((1., 3.), 500., LEFT + plot_w(500.) / 2.), Some(2.));
        assert_eq!(time_at((1., 3.), 500., 3.), None);
    }

    #[test]
    fn 太小或沒資料不當掉() {
        let s = scope(vec![], vec![]);
        for (w, h) in [(0., 0.), (20., 300.), (500., 10.), (500., 300.)] {
            s.prims(&look(0., 1.), w, h, &C, &FixedWidthMeasurer);
        }
        assert!(s
            .prims(&look(1., 1.), 500., 300., &C, &FixedWidthMeasurer)
            .is_empty());
    }
}
