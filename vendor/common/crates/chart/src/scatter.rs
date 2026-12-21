//! 散佈／泡泡圖：每筆資料一個圓點，兩軸都是數值（可以是 log），點的大小和顏色由呼叫端給。
//! 用在飆股特徵空間（網站 `pages/runners/RunnerFeatureSpace.tsx` 的 2D 版：x＝突破日量比（log）、y＝突破前 60 日漲幅、
//! 顏色＝最終漲幅）、每筆交易的 MAE／MFE 這類圖。網站是 plotly，這裡不是照 plotly 逐像素移植：邊界照網站手機版
//! （左 44、右 8、下 36）、格線和刻度字色照 usePlotlyTheme，刻度自己取 1／2／5 的整數倍。
//!
//! 座標都是 CSS 像素，原點在整張圖左上角。Prim 沒有旋轉的字，縱軸名稱橫著放在左上角（所以上面留 20）。
//! shortcut: 沒有框選縮放、色條圖例；點很多（上千）時 `hit` 是整批掃一次，夠用
use crate::helpers::color::parse_color;
use crate::helpers::js::{number_to_string, to_fixed};
use crate::render::text::{make_font, measure_text, TextMeasurer};
use crate::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};
use std::f64::consts::PI;

const SANS: &str = "\"Inter Variable\", system-ui, sans-serif";
const MONO: &str = "\"JetBrains Mono Variable\", \"Roboto Mono Variable\", monospace";
const M_L: f64 = 44.0;
const M_R: f64 = 8.0;
const M_T: f64 = 20.0;
const M_B: f64 = 36.0;
const TICK_FONT: f64 = 10.0;
/// 點不到圓上時，離圓邊多近還算點到
const HIT_SLOP: f64 = 4.0;
/// 提示框：12px 字、行高 16、內距左右 8 上下 4
const TIP_FONT: f64 = 12.0;
const TIP_LINE: f64 = 16.0;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ScatterAxis {
    pub title: String,
    /// log 軸：≤ 0 的點不畫
    pub log: bool,
    /// 刻度後面接的字（「%」）
    pub suffix: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScatterPoint {
    pub x: f64,
    pub y: f64,
    /// 半徑（px）
    pub r: f64,
    pub color: String,
}

/// 參考線（資料座標）
#[derive(Clone, Debug, PartialEq)]
pub enum Guide {
    /// x = 值 的直線
    X(f64),
    /// y = 值 的橫線
    Y(f64),
    /// y = x（MAE／MFE 圖的對角線）；兩軸都不是 log 才畫
    Diagonal,
}

pub struct Scatter {
    pub width: f64,
    pub height: f64,
    pub x: ScatterAxis,
    pub y: ScatterAxis,
    pub points: Vec<ScatterPoint>,
    pub guides: Vec<Guide>,
    pub dark: bool,
}

/// 色階：`stops` 是（0～1 的位置, 顏色）照位置排好，回 `t` 那裡的顏色（超出就貼邊）。
/// 飆股特徵空間：`t = log10(1 + 漲幅) / 1.8`，色階 teal → orange → red
pub fn scale_color(stops: &[(f64, &str)], t: f64) -> String {
    let rgba = |c: &str| parse_color(c).unwrap_or([0.0; 4]);
    let c = match stops.iter().position(|s| t < s.0) {
        Some(0) => rgba(stops[0].1),
        None => stops.last().map_or([0.0; 4], |s| rgba(s.1)),
        Some(i) => {
            let ((p0, c0), (p1, c1)) = (stops[i - 1], stops[i]);
            let (c0, c1, k) = (rgba(c0), rgba(c1), (t - p0) / (p1 - p0));
            std::array::from_fn(|j| c0[j] + (c1[j] - c0[j]) * k)
        }
    };
    format!(
        "rgba({},{},{},{})",
        c[0].round(),
        c[1].round(),
        c[2].round(),
        number_to_string(c[3])
    )
}

/// 一條軸算好的範圍和刻度（log 軸存的是 log10 後的值）
struct Scale {
    log: bool,
    lo: f64,
    hi: f64,
    /// 刻度（資料值）
    ticks: Vec<f64>,
}

impl Scale {
    fn new(values: impl Iterator<Item = f64>, log: bool) -> Self {
        let t = |v: f64| if log { v.log10() } else { v };
        let (mut lo, mut hi) = values
            .filter(|v| v.is_finite() && (!log || *v > 0.0))
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
                (a.min(t(v)), b.max(t(v)))
            });
        if lo > hi {
            (lo, hi) = (0.0, 1.0);
        }
        if lo == hi {
            (lo, hi) = (lo - 0.5, hi + 0.5);
        }
        // 兩頭各留 5%，點不會貼在框上
        let pad = (hi - lo) * 0.05;
        (lo, hi) = (lo - pad, hi + pad);
        let ticks = if log {
            // 每個十倍一格；不到兩個十倍時加 2、5 倍
            let mults: &[f64] = if hi - lo < 2.0 {
                &[1.0, 2.0, 5.0]
            } else {
                &[1.0]
            };
            ((lo.floor() as i32)..=(hi.ceil() as i32))
                .flat_map(|e| mults.iter().map(move |m| m * 10f64.powi(e)))
                .filter(|v| (lo..=hi).contains(&v.log10()))
                .collect()
        } else {
            // 大約 5 格，間隔取 1／2／5 × 10^n
            let raw = (hi - lo) / 5.0;
            let mag = 10f64.powf(raw.log10().floor());
            let step = [1.0, 2.0, 5.0, 10.0]
                .into_iter()
                .map(|m| m * mag)
                .find(|s| *s >= raw)
                .unwrap_or(mag * 10.0);
            let first = (lo / step).ceil() as i64;
            let last = (hi / step).floor() as i64;
            (first..=last).map(|k| k as f64 * step).collect()
        };
        Self { log, lo, hi, ticks }
    }

    /// 資料值 → 0～1（log 軸的 ≤ 0 回 None）
    fn frac(&self, v: f64) -> Option<f64> {
        if !v.is_finite() || (self.log && v <= 0.0) {
            return None;
        }
        let t = if self.log { v.log10() } else { v };
        Some((t - self.lo) / (self.hi - self.lo))
    }

    /// 刻度字：小數位照刻度間隔（間隔 0.5 印一位），log 軸照值本身
    fn label(&self, v: f64, suffix: &str) -> String {
        let step = if self.log || self.ticks.len() < 2 {
            v.abs()
        } else {
            self.ticks[1] - self.ticks[0]
        };
        let decimals = if step > 0.0 && step < 1.0 {
            (-step.log10().floor()) as usize
        } else {
            0
        };
        format!("{}{suffix}", to_fixed(v, decimals))
    }
}

impl Scatter {
    fn scales(&self) -> (Scale, Scale) {
        (
            Scale::new(self.points.iter().map(|p| p.x), self.x.log),
            Scale::new(self.points.iter().map(|p| p.y), self.y.log),
        )
    }

    /// 圖區（x, y, w, h）
    pub fn plot_rect(&self) -> (f64, f64, f64, f64) {
        (
            M_L,
            M_T,
            (self.width - M_L - M_R).max(0.0),
            (self.height - M_T - M_B).max(0.0),
        )
    }

    /// 每個點的圓心；log 軸上 ≤ 0 的是 None
    pub fn positions(&self) -> Vec<Option<(f64, f64)>> {
        let (sx, sy) = self.scales();
        let (l, t, w, h) = self.plot_rect();
        self.points
            .iter()
            .map(|p| Some((l + sx.frac(p.x)? * w, t + h - sy.frac(p.y)? * h)))
            .collect()
    }

    /// 點到哪一點：圓內或離圓邊 4px 內，疊在一起時取圓心最近的
    pub fn hit(&self, x: f64, y: f64) -> Option<usize> {
        self.positions()
            .into_iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let (cx, cy) = c?;
                let d = (x - cx).hypot(y - cy);
                (d <= self.points[i].r + HIT_SLOP).then_some((i, d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    pub fn render(&self) -> Vec<Prim> {
        let (grid, zero, tick, guide) = if self.dark {
            (
                "rgba(255,255,255,0.04)",
                "rgba(255,255,255,0.08)",
                "#71717a",
                "rgba(255,255,255,0.3)",
            )
        } else {
            (
                "rgba(0,0,0,0.03)",
                "rgba(0,0,0,0.07)",
                "#a1a1aa",
                "rgba(0,0,0,0.3)",
            )
        };
        let (sx, sy) = self.scales();
        let (l, t, w, h) = self.plot_rect();
        let px = |v: f64| sx.frac(v).map(|f| l + f * w);
        let py = |v: f64| sy.frac(v).map(|f| t + h - f * h);
        let line = |x0: f64, y0: f64, x1: f64, y1: f64, color: &str, dash: Vec<f64>| Prim::Stroke {
            path: vec![PathOp::MoveTo(x0, y0), PathOp::LineTo(x1, y1)],
            color: color.into(),
            width: 1.0,
            dash,
            cap: LineCap::Butt,
        };
        let label = |s: String, x: f64, y: f64, fam: &str, align: TextAlign| Prim::Text {
            text: s,
            x,
            y,
            font: make_font(TICK_FONT, fam, None),
            color: tick.into(),
            align,
            baseline: TextBaseline::Middle,
        };
        let mut out = Vec::new();
        // 格線（0 那條深一點）和刻度字
        for &v in &sx.ticks {
            let Some(x) = px(v) else { continue };
            let c = if v == 0.0 { zero } else { grid };
            out.push(line(x, t, x, t + h, c, vec![]));
            out.push(label(
                sx.label(v, &self.x.suffix),
                x,
                t + h + 10.0,
                MONO,
                TextAlign::Center,
            ));
        }
        for &v in &sy.ticks {
            let Some(y) = py(v) else { continue };
            let c = if v == 0.0 { zero } else { grid };
            out.push(line(l, y, l + w, y, c, vec![]));
            out.push(label(
                sy.label(v, &self.y.suffix),
                l - 4.0,
                y,
                MONO,
                TextAlign::Right,
            ));
        }
        if !self.x.title.is_empty() {
            let (x, y) = (l + w / 2.0, t + h + 26.0);
            out.push(label(self.x.title.clone(), x, y, SANS, TextAlign::Center));
        }
        if !self.y.title.is_empty() {
            out.push(label(self.y.title.clone(), 0.0, 8.0, SANS, TextAlign::Left));
        }
        for g in &self.guides {
            let ends = match g {
                Guide::X(v) => px(*v).map(|x| (x, t, x, t + h)),
                Guide::Y(v) => py(*v).map(|y| (l, y, l + w, y)),
                Guide::Diagonal if !sx.log && !sy.log => {
                    // 兩軸都看得到的那一段
                    let (a, b) = (sx.lo.max(sy.lo), sx.hi.min(sy.hi));
                    (a < b)
                        .then(|| Some((px(a)?, py(a)?, px(b)?, py(b)?)))
                        .flatten()
                }
                Guide::Diagonal => None,
            };
            if let Some((x0, y0, x1, y1)) = ends {
                out.push(line(x0, y0, x1, y1, guide, vec![4.0, 4.0]));
            }
        }
        for (p, c) in self.points.iter().zip(self.positions()) {
            if let Some((cx, cy)) = c {
                out.push(Prim::Fill {
                    path: vec![PathOp::Arc(cx, cy, p.r, 0.0, 2.0 * PI, false)],
                    color: p.color.clone(),
                });
            }
        }
        out
    }

    /// 第 `i` 點的提示：點外面一圈＋一個框，`lines` 一行一行印（呼叫端排好字）。框放點的右上，超出就翻到左邊、往下夾
    pub fn hover(&self, m: &dyn TextMeasurer, i: usize, lines: &[String]) -> Vec<Prim> {
        let Some(Some((cx, cy))) = self.positions().get(i).copied() else {
            return Vec::new();
        };
        let (fg, bg, border) = if self.dark {
            (
                "rgb(250, 250, 250)",
                "rgba(15, 15, 17, 0.95)",
                "rgba(255, 255, 255, 0.15)",
            )
        } else {
            (
                "rgb(9, 9, 11)",
                "rgba(255, 255, 255, 0.95)",
                "rgba(0, 0, 0, 0.13)",
            )
        };
        let r = self.points[i].r;
        let mut out = vec![Prim::Stroke {
            path: vec![PathOp::Arc(cx, cy, r + 2.0, 0.0, 2.0 * PI, false)],
            color: fg.into(),
            width: 1.5,
            dash: vec![],
            cap: LineCap::Butt,
        }];
        if lines.is_empty() {
            return out;
        }
        let font = make_font(TIP_FONT, SANS, None);
        let text_w = lines
            .iter()
            .map(|s| measure_text(m, s, &font))
            .fold(0.0, f64::max);
        let (bw, bh) = (text_w + 16.0, lines.len() as f64 * TIP_LINE + 8.0);
        let gap = r + 8.0;
        let bx = if cx + gap + bw <= self.width {
            cx + gap
        } else {
            (cx - gap - bw).max(0.0)
        };
        let by = (cy - gap - bh).clamp(0.0, (self.height - bh).max(0.0));
        out.push(Prim::Fill {
            path: vec![PathOp::RoundRect(bx, by, bw, bh, [4.0; 4])],
            color: bg.into(),
        });
        out.push(Prim::Stroke {
            path: vec![PathOp::RoundRect(
                bx + 0.5,
                by + 0.5,
                bw - 1.0,
                bh - 1.0,
                [4.0; 4],
            )],
            color: border.into(),
            width: 1.0,
            dash: vec![],
            cap: LineCap::Butt,
        });
        for (k, s) in lines.iter().enumerate() {
            out.push(Prim::Text {
                text: s.clone(),
                x: bx + 8.0,
                y: by + 4.0 + (k as f64 + 0.5) * TIP_LINE,
                font: font.clone(),
                color: fg.into(),
                align: TextAlign::Left,
                baseline: TextBaseline::Middle,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::FixedWidthMeasurer;

    fn pt(x: f64, y: f64) -> ScatterPoint {
        ScatterPoint {
            x,
            y,
            r: 4.0,
            color: "c".into(),
        }
    }

    fn chart(points: Vec<ScatterPoint>, log_x: bool) -> Scatter {
        Scatter {
            width: 252.0,
            height: 156.0,
            x: ScatterAxis {
                title: "量比".into(),
                log: log_x,
                suffix: String::new(),
            },
            y: ScatterAxis {
                title: "漲幅".into(),
                log: false,
                suffix: "%".into(),
            },
            points,
            guides: vec![],
            dark: true,
        }
    }

    fn texts(out: &[Prim]) -> Vec<(&str, f64, f64)> {
        out.iter()
            .filter_map(|p| match p {
                Prim::Text { text, x, y, .. } => Some((text.as_str(), *x, *y)),
                _ => None,
            })
            .collect()
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn linear_axes_pad_five_percent_and_tick_at_round_steps() {
        // 圖區 200×100，從 (44, 20)。x 0～100 → 留 5% 是 -5～105；y 0～50 → -2.5～52.5
        let c = chart(vec![pt(0.0, 0.0), pt(100.0, 50.0), pt(50.0, 25.0)], false);
        let pos = c.positions();
        assert!(close(
            pos[0].unwrap(),
            (44.0 + 200.0 * 5.0 / 110.0, 120.0 - 100.0 * 2.5 / 55.0)
        ));
        assert!(close(pos[2].unwrap(), (144.0, 70.0)));
        let out = c.render();
        let t = texts(&out);
        let labels: Vec<_> = t.iter().map(|x| x.0).collect();
        // x 間隔 110/5 = 22 → 取 50；y 間隔 11 → 取 20
        assert_eq!(
            labels,
            ["0", "50", "100", "0%", "20%", "40%", "量比", "漲幅"]
        );
        assert_eq!((t[1].1, t[1].2), (144.0, 130.0));
        assert_eq!(t[6], ("量比", 144.0, 146.0));
        // 0 的格線比其他深
        let colors: Vec<_> = out
            .iter()
            .filter_map(|p| match p {
                Prim::Stroke { color, .. } => Some(color.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(colors[0], "rgba(255,255,255,0.08)");
        assert_eq!(colors[1], "rgba(255,255,255,0.04)");
        let dots = out
            .iter()
            .filter(|p| matches!(p, Prim::Fill { .. }))
            .count();
        assert_eq!(dots, 3);
    }

    #[test]
    fn log_axis_spaces_decades_evenly_and_skips_non_positive() {
        let c = chart(
            vec![pt(1.0, 0.0), pt(10.0, 1.0), pt(100.0, 2.0), pt(0.0, 3.0)],
            true,
        );
        let pos = c.positions();
        assert!(pos[3].is_none());
        let (a, b, d) = (pos[0].unwrap().0, pos[1].unwrap().0, pos[2].unwrap().0);
        assert!((b - a - (d - b)).abs() < 1e-9 && b > a);
        // log 範圍 0～2 留 5%：-0.1～2.1，跨兩個十倍以上 → 只標 1、10、100
        let out = c.render();
        let labels: Vec<_> = texts(&out).iter().map(|x| x.0).collect();
        assert_eq!(labels[..3], ["1", "10", "100"]);
        assert_eq!(
            out.iter()
                .filter(|p| matches!(p, Prim::Fill { .. }))
                .count(),
            3
        );
        // 不到兩個十倍：加 2、5 倍，小於 1 的印小數
        let c = chart(vec![pt(0.5, 0.0), pt(4.0, 1.0)], true);
        let out = c.render();
        let labels: Vec<_> = texts(&out).iter().map(|x| x.0).collect();
        // 範圍到 log10(4) 再多 5%，不到 5
        assert_eq!(labels[..4], ["0.5", "1", "2", "0.0%"][..]);
    }

    #[test]
    fn hit_takes_nearest_within_radius_plus_slop() {
        let c = chart(vec![pt(0.0, 0.0), pt(100.0, 50.0), pt(50.0, 25.0)], false);
        assert_eq!(c.hit(144.0, 70.0), Some(2));
        assert_eq!(c.hit(144.0 + 7.9, 70.0), Some(2)); // 半徑 4＋4
        assert_eq!(c.hit(144.0 + 8.1, 70.0), None);
        // 兩點疊在一起：取圓心近的
        let c = chart(
            vec![
                pt(0.0, 0.0),
                pt(100.0, 50.0),
                pt(50.0, 25.0),
                pt(52.0, 25.0),
            ],
            false,
        );
        let p3 = c.positions()[3].unwrap();
        assert_eq!(c.hit(p3.0 + 1.0, p3.1), Some(3));
        assert_eq!(c.hit(144.0 - 1.0, 70.0), Some(2));
    }

    #[test]
    fn guides_use_data_coordinates() {
        let mut c = chart(vec![pt(0.0, 0.0), pt(100.0, 50.0)], false);
        c.guides = vec![Guide::X(50.0), Guide::Y(25.0), Guide::Diagonal];
        let dashed: Vec<_> = c
            .render()
            .into_iter()
            .filter_map(|p| match p {
                Prim::Stroke { path, dash, .. } if !dash.is_empty() => Some(path),
                _ => None,
            })
            .collect();
        assert_eq!(
            dashed[0],
            vec![PathOp::MoveTo(144.0, 20.0), PathOp::LineTo(144.0, 120.0)]
        );
        assert_eq!(
            dashed[1],
            vec![PathOp::MoveTo(44.0, 70.0), PathOp::LineTo(244.0, 70.0)]
        );
        // 對角線只畫兩軸都看得到的 -2.5～52.5
        let (PathOp::MoveTo(x0, y0), PathOp::LineTo(x1, y1)) = (dashed[2][0], dashed[2][1]) else {
            panic!()
        };
        assert!(close((x0, y0), (44.0 + 200.0 * 2.5 / 110.0, 120.0)));
        assert!(close((x1, y1), (44.0 + 200.0 * 57.5 / 110.0, 20.0)));
        // log 軸不畫對角線
        // （log 後的 x 範圍和 y 範圍有重疊的正數區間，沒擋掉就會畫出一條沒意義的線）
        let mut c = chart(vec![pt(1.0, 2.0), pt(100000.0, 4.0)], true);
        c.guides = vec![Guide::Diagonal];
        assert!(!c
            .render()
            .iter()
            .any(|p| matches!(p, Prim::Stroke { dash, .. } if !dash.is_empty())));
    }

    #[test]
    fn hover_box_flips_left_when_it_would_overflow() {
        let c = chart(vec![pt(0.0, 0.0), pt(100.0, 50.0), pt(50.0, 25.0)], false);
        let lines = vec!["2330 台積電".to_string(), "漲幅 +120%".to_string()];
        // 最寬 8 字 × 7.2 = 57.6 → 框寬 73.6、高 40
        let boxes = |i: usize| -> (f64, f64) {
            c.hover(&FixedWidthMeasurer, i, &lines)
                .iter()
                .find_map(|p| match p {
                    Prim::Fill { path, .. } => match path[0] {
                        PathOp::RoundRect(x, y, ..) => Some((x, y)),
                        _ => None,
                    },
                    _ => None,
                })
                .unwrap()
        };
        assert!(close(boxes(2), (144.0 + 12.0, 70.0 - 12.0 - 40.0)));
        // 右上角那點：右邊放不下翻左邊，上面夾在 0
        let p1 = c.positions()[1].unwrap();
        assert!(close(boxes(1), (p1.0 - 12.0 - 73.6, 0.0)));
        let t = c.hover(&FixedWidthMeasurer, 2, &lines);
        assert_eq!(
            texts(&t)[1],
            ("漲幅 +120%", 164.0, 70.0 - 52.0 + 4.0 + 24.0)
        );
        assert!(c.hover(&FixedWidthMeasurer, 9, &lines).is_empty());
    }

    #[test]
    fn scale_color_interpolates_between_stops() {
        let stops = [(0.0, "#000000"), (0.5, "#646464"), (1.0, "#ffffff")];
        assert_eq!(scale_color(&stops, 0.25), "rgba(50,50,50,1)");
        assert_eq!(scale_color(&stops, -1.0), "rgba(0,0,0,1)");
        assert_eq!(scale_color(&stops, 2.0), "rgba(255,255,255,1)");
    }
}
