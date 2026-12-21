//! 兩個小量表，照網站：
//! - `MiniGauge`：`components/charts/mini/MiniGauge.tsx`（每日報告的 Regime、期現價差、外資期 OI、VIX）：80×44 的半圓弧＋
//!   指針圓點（SVG），下面置中一行值、一行名稱（HTML）。
//! - `HeatGauge`：`components/ui/HeatGauge.tsx`（模擬交易、每日報告風險卡的投組 Heat）：一行「Heat  現在% / 上限%」、
//!   一條進度條，有就再加「此筆」和「無 SL 部位」兩行（全是 HTML）。
//! - `WinRateDonut`：`pages/portfolio/pnl/WinRateDonut.tsx`（已實現損益 KPI 列的勝率）：24×24 的圓環，從 12 點鐘順時針
//!   先畫贏（漲色）、接著輸（跌色），線寬 3、平頭（SVG circle＋dasharray，整個轉 -90°）。
//!
//! 座標都是 CSS 像素，原點在量表左上角。HTML 那部分網站沒有固定座標：行高照 Tailwind（text-xs 12/16px、
//! 10px 字繼承 body 行高 1.5），字放在那一行的正中間（baseline Middle）。
use crate::render::text::{make_font, measure_text, TextMeasurer};
use crate::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};
use std::f64::consts::PI;

const SANS: &str = "\"Inter Variable\", system-ui, sans-serif";
const MONO: &str = "\"JetBrains Mono Variable\", \"Roboto Mono Variable\", monospace";

/// 網站 index.css 的 :root（淺色）和 .dark 用到的色
struct Theme {
    /// destructive（超過上限）
    over: &'static str,
    warning: &'static str,
    foreground: &'static str,
    muted: &'static str,
    accent: &'static str,
    ghost: &'static str,
    surface: &'static str,
}

fn theme(dark: bool) -> Theme {
    if dark {
        Theme {
            over: "rgb(220, 40, 40)",
            warning: "#f59e0b",
            foreground: "rgb(250, 250, 250)",
            muted: "rgb(135, 135, 135)",
            accent: "#2dd4bf",
            ghost: "rgba(255, 255, 255, 0.04)",
            surface: "#0f0f11",
        }
    } else {
        Theme {
            over: "rgb(239, 67, 67)",
            warning: "#d97706",
            foreground: "rgb(9, 9, 11)",
            muted: "rgb(113, 113, 122)",
            accent: "#0d9488",
            ghost: "rgba(0, 0, 0, 0.03)",
            surface: "#ffffff",
        }
    }
}

fn text(s: String, x: f64, y: f64, size: f64, fam: &str, color: &str, align: TextAlign) -> Prim {
    Prim::Text {
        text: s,
        x,
        y,
        font: make_font(size, fam, None),
        color: color.into(),
        align,
        baseline: TextBaseline::Middle,
    }
}

pub struct MiniGauge {
    pub dark: bool,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    /// 弧下面那行：值照網站各自的格式（`3/5`、`+12`、`-1,234`、`18.5`），網站格式化的是夾在 min～max 之後的值
    pub text: String,
    /// 最下面那行名稱
    pub label: String,
}

impl MiniGauge {
    pub const WIDTH: f64 = 80.0;
    /// 弧 44＋值一行 16＋名稱一行 15
    pub const HEIGHT: f64 = 75.0;
    const CX: f64 = 40.0;
    const CY: f64 = 40.0;
    const R: f64 = 30.0;

    pub fn render(&self) -> Vec<Prim> {
        let t = theme(self.dark);
        let v = self.value.max(self.min).min(self.max);
        let span = self.max - self.min;
        let ratio = (v - self.min) / if span == 0.0 { 1.0 } else { span };
        // 從左端（畫布角度 π）順時針經過頂端到右端（2π）
        let arc = |to: f64, color: &str| Prim::Stroke {
            path: vec![PathOp::Arc(Self::CX, Self::CY, Self::R, PI, to, false)],
            color: color.into(),
            width: 4.0,
            dash: vec![],
            cap: LineCap::Round,
        };
        let mut out = vec![arc(2.0 * PI, t.ghost)];
        if ratio > 0.0 {
            out.push(arc(PI + ratio * PI, t.accent));
        }
        let a = PI - ratio * PI;
        out.push(Prim::Fill {
            path: vec![PathOp::Arc(
                Self::CX + Self::R * a.cos(),
                Self::CY - Self::R * a.sin(),
                2.5,
                0.0,
                2.0 * PI,
                false,
            )],
            // 網站寫 fill="var(--foreground)"，那個變數是 hsl 的三個數不是顏色，瀏覽器畫成黑的；這裡用它本來要的前景色
            color: t.foreground.into(),
        });
        out.push(text(
            self.text.clone(),
            Self::CX,
            52.0,
            12.0,
            MONO,
            t.foreground,
            TextAlign::Center,
        ));
        out.push(text(
            self.label.clone(),
            Self::CX,
            67.5,
            10.0,
            SANS,
            t.muted,
            TextAlign::Center,
        ));
        out
    }
}

pub struct HeatGauge {
    /// 左上角標題；網站寫死 "Heat"，中文畫面傳「組合風險」
    pub label: String,
    pub dark: bool,
    pub width: f64,
    /// 現在的 Heat（%）
    pub current: f64,
    /// 上限（%）
    pub limit: f64,
    /// 這一筆會加多少（%）；Some 而且不是 0 才多一行
    pub delta: Option<f64>,
    /// 沒設停損的部位數、它們的成本佔權益幾 %；數量 > 0 才多一行
    pub uncontrolled: Option<(u32, Option<f64>)>,
}

impl HeatGauge {
    const LINE: f64 = 16.0;
    const GAP: f64 = 2.0;
    const BAR: f64 = 8.0;

    fn total(&self) -> f64 {
        self.current + self.delta.unwrap_or(0.0)
    }

    fn show_delta(&self) -> bool {
        self.delta.is_some_and(|d| d != 0.0)
    }

    fn show_uncontrolled(&self) -> bool {
        self.uncontrolled.is_some_and(|(n, _)| n > 0)
    }

    pub fn height(&self) -> f64 {
        let extra = [self.show_delta(), self.show_uncontrolled()]
            .iter()
            .filter(|&&b| b)
            .count() as f64;
        Self::LINE + Self::GAP + Self::BAR + extra * (Self::GAP + Self::LINE)
    }

    pub fn render(&self, m: &dyn TextMeasurer) -> Vec<Prim> {
        let t = theme(self.dark);
        let (w, total, limit) = (self.width, self.total(), self.limit);
        let pct = if limit > 0.0 {
            (total / limit * 100.0).min(100.0)
        } else {
            0.0
        };
        // 網站（#5135 起不用漲跌色）：超過上限 destructive、到 80% 警告色、其他中性灰（字用前景色）
        let (bar, num) = if total >= limit {
            (t.over, t.over)
        } else if total >= limit * 0.8 {
            (t.warning, t.warning)
        } else {
            (t.muted, t.foreground)
        };
        let mono = make_font(12.0, MONO, None);
        let sans = make_font(12.0, SANS, None);
        let mid = Self::LINE / 2.0;
        let mut out = vec![text(
            self.label.clone(),
            0.0,
            mid,
            12.0,
            SANS,
            t.muted,
            TextAlign::Start,
        )];
        let tail = format!(" / {:.2}%", limit);
        out.push(text(
            tail.clone(),
            w,
            mid,
            12.0,
            MONO,
            t.muted,
            TextAlign::Right,
        ));
        out.push(text(
            format!("{:.2}%", total),
            w - measure_text(m, &tail, &mono),
            mid,
            12.0,
            MONO,
            num,
            TextAlign::Right,
        ));
        let y = Self::LINE + Self::GAP;
        let r = Self::BAR / 2.0;
        out.push(Prim::Fill {
            path: vec![PathOp::RoundRect(0.0, y, w, Self::BAR, [r; 4])],
            color: t.surface.into(),
        });
        let fw = w * pct / 100.0;
        if fw > 0.0 {
            let fr = r.min(fw / 2.0);
            out.push(Prim::Fill {
                path: vec![PathOp::RoundRect(0.0, y, fw, Self::BAR, [fr; 4])],
                color: bar.into(),
            });
        }
        let mut y = y + Self::BAR;
        if let Some(d) = self.delta.filter(|_| self.show_delta()) {
            y += Self::GAP;
            let s = format!(
                "+ 此筆 {}{:.2}% ▶ {:.2}%",
                if d > 0.0 { "+" } else { "" },
                d,
                total
            );
            out.push(text(s, 0.0, y + mid, 12.0, MONO, t.muted, TextAlign::Start));
            y += Self::LINE;
        }
        if let Some((n, pct)) = self.uncontrolled.filter(|_| self.show_uncontrolled()) {
            y += Self::GAP;
            let cy = y + mid;
            // lucide TriangleAlert（12px、線寬 1.5，24 格的圖示縮一半）：三角形外框＋驚嘆號
            let k = 0.5;
            let p = |x: f64, yy: f64| (x * k, cy - 6.0 + yy * k);
            let tri = [p(12.0, 3.0), p(22.0, 20.0), p(2.0, 20.0)];
            out.push(Prim::Stroke {
                path: vec![
                    PathOp::MoveTo(tri[0].0, tri[0].1),
                    PathOp::LineTo(tri[1].0, tri[1].1),
                    PathOp::LineTo(tri[2].0, tri[2].1),
                    PathOp::Close,
                ],
                color: t.warning.into(),
                width: 1.5 * k,
                dash: vec![],
                cap: LineCap::Round,
            });
            for (a, b) in [(9.0, 13.0), (17.0, 17.01)] {
                let (x0, y0) = p(12.0, a);
                let (_, y1) = p(12.0, b);
                out.push(Prim::Stroke {
                    path: vec![PathOp::MoveTo(x0, y0), PathOp::LineTo(x0, y1)],
                    color: t.warning.into(),
                    width: 1.5 * k,
                    dash: vec![],
                    cap: LineCap::Round,
                });
            }
            // 圖示後面每段隔 4px（gap-1）
            let mut x = 12.0 + 4.0;
            let mut parts = vec![
                (n.to_string(), MONO, &mono, t.warning),
                ("個無 SL 部位".into(), SANS, &sans, t.warning),
            ];
            let eq;
            if let Some(v) = pct.filter(|v| *v > 0.0) {
                eq = format!("({:.1}% equity)", v);
                parts.push((eq, MONO, &mono, t.muted));
            }
            parts.push(("未列入".into(), SANS, &sans, t.muted));
            for (s, fam, font, c) in parts {
                let tw = measure_text(m, &s, font);
                out.push(text(s, x, cy, 12.0, fam, c, TextAlign::Start));
                x += tw + 4.0;
            }
        }
        out
    }
}

/// 勝率小圓環（網站 WinRateDonut）。贏輸都是 0 不畫（網站 return null）
pub struct WinRateDonut {
    pub wins: u32,
    pub losses: u32,
    /// 網站預設 24、3
    pub size: f64,
    pub stroke_width: f64,
    pub dark: bool,
}

impl WinRateDonut {
    pub fn new(wins: u32, losses: u32, dark: bool) -> Self {
        Self {
            wins,
            losses,
            size: 24.0,
            stroke_width: 3.0,
            dark,
        }
    }

    pub fn render(&self) -> Vec<Prim> {
        let total = self.wins + self.losses;
        if total == 0 {
            return Vec::new();
        }
        // index.css --up-color／--down-color（淺色 :root、深色 .dark）
        let (up, down) = if self.dark {
            ("#ef5350", "#26a69a")
        } else {
            ("#dc2626", "#16a34a")
        };
        let c = self.size / 2.0;
        let r = (self.size - self.stroke_width) / 2.0;
        let top = -PI / 2.0;
        let split = top + 2.0 * PI * self.wins as f64 / total as f64;
        // 網站先畫輸、再畫贏；長度 0 的那段 SVG 不會畫出東西
        [
            (split, top + 2.0 * PI, down, self.losses),
            (top, split, up, self.wins),
        ]
        .into_iter()
        .filter(|s| s.3 > 0)
        .map(|(from, to, color, _)| Prim::Stroke {
            path: vec![PathOp::Arc(c, c, r, from, to, false)],
            color: color.into(),
            width: self.stroke_width,
            dash: vec![],
            cap: LineCap::Butt,
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::FixedWidthMeasurer;

    fn arc_end(p: &Prim) -> (f64, f64) {
        match p {
            Prim::Stroke { path, .. } | Prim::Fill { path, .. } => match path[0] {
                PathOp::Arc(cx, cy, r, _, a1, _) => (cx + r * a1.cos(), cy + r * a1.sin()),
                _ => panic!("不是弧"),
            },
            _ => panic!("不是線"),
        }
    }

    fn circle_center(p: &Prim) -> (f64, f64) {
        match p {
            Prim::Fill { path, .. } => match path[0] {
                PathOp::Arc(x, y, ..) => (x, y),
                _ => panic!(),
            },
            _ => panic!(),
        }
    }

    fn texts(ps: &[Prim]) -> Vec<(String, f64, f64, String)> {
        ps.iter()
            .filter_map(|p| match p {
                Prim::Text {
                    text, x, y, color, ..
                } => Some((text.clone(), *x, *y, color.clone())),
                _ => None,
            })
            .collect()
    }

    fn near(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn mini_gauge_quarter_and_clamp() {
        // VIX 20 在 10～50：1/4 → 值弧終點、指針在左上 45°：(40 − 30·cos45°, 40 − 30·sin45°)
        let g = MiniGauge {
            dark: false,
            value: 20.0,
            min: 10.0,
            max: 50.0,
            text: "20.0".into(),
            label: "VIX".into(),
        };
        let ps = g.render();
        assert_eq!(ps.len(), 5);
        let h = 30.0 * std::f64::consts::FRAC_1_SQRT_2;
        assert!(near(arc_end(&ps[0]), (70.0, 40.0)));
        assert!(near(arc_end(&ps[1]), (40.0 - h, 40.0 - h)));
        assert!(near(circle_center(&ps[2]), (40.0 - h, 40.0 - h)));
        assert!(
            matches!(&ps[1], Prim::Stroke { color, width, cap: LineCap::Round, .. } if color == "#0d9488" && *width == 4.0)
        );
        assert_eq!(texts(&ps)[0].0, "20.0");
        assert_eq!((texts(&ps)[1].1, texts(&ps)[1].2), (40.0, 67.5));
        // 超出上限夾到右端；在下限時沒有值弧
        let hi = MiniGauge { value: 80.0, ..g };
        assert!(near(circle_center(&hi.render()[2]), (70.0, 40.0)));
        let lo = MiniGauge { value: 0.0, ..hi };
        let ps = lo.render();
        assert_eq!(ps.len(), 4);
        assert!(near(circle_center(&ps[1]), (10.0, 40.0)));
    }

    /// 標題預設 Heat（網站），中文畫面可以換
    #[test]
    fn heat_gauge_label_is_swappable() {
        let m = FixedWidthMeasurer;
        let mut g = HeatGauge {
            label: "Heat".into(),
            dark: false,
            width: 200.0,
            current: 1.0,
            limit: 6.0,
            delta: None,
            uncontrolled: None,
        };
        assert_eq!(texts(&g.render(&m))[0].0, "Heat");
        g.label = "組合風險".into();
        assert_eq!(texts(&g.render(&m))[0].0, "組合風險");
    }

    #[test]
    fn heat_gauge_levels_and_rows() {
        let m = FixedWidthMeasurer;
        // 4.5 / 6：75% → 灰條、字前景色；寬 200 → 條寬 150
        let g = HeatGauge {
            label: "Heat".into(),
            dark: false,
            width: 200.0,
            current: 4.5,
            limit: 6.0,
            delta: None,
            uncontrolled: None,
        };
        let ps = g.render(&m);
        assert_eq!(g.height(), 26.0);
        let t = texts(&ps);
        // " / 6.00%" 8 字 × 7.2 = 57.6 → 數字右緣在 142.4
        assert_eq!(
            t[1],
            (" / 6.00%".into(), 200.0, 8.0, "rgb(113, 113, 122)".into())
        );
        assert_eq!(t[2].0, "4.50%");
        assert!((t[2].1 - 142.4).abs() < 1e-9 && t[2].3 == "rgb(9, 9, 11)");
        assert!(
            matches!(&ps[4], Prim::Fill { path, color } if color == "rgb(113, 113, 122)" && path[0] == PathOp::RoundRect(0.0, 18.0, 150.0, 8.0, [4.0; 4]))
        );
        // 加這筆 0.5 → 5.0 / 6 = 83% → 警告色；多一行
        let g = HeatGauge {
            label: "Heat".into(),
            delta: Some(0.5),
            ..g
        };
        let t = texts(&g.render(&m));
        assert_eq!(t[2], ("5.00%".into(), 142.4, 8.0, "#d97706".into()));
        assert_eq!(
            t[3],
            (
                "+ 此筆 +0.50% ▶ 5.00%".into(),
                0.0,
                36.0,
                "rgb(113, 113, 122)".into()
            )
        );
        assert_eq!(g.height(), 44.0);
        // 超過上限：destructive、條封頂 100%；無 SL 那行在最下面
        let g = HeatGauge {
            label: "Heat".into(),
            current: 7.0,
            delta: Some(0.0),
            uncontrolled: Some((2, Some(12.34))),
            ..g
        };
        let ps = g.render(&m);
        assert!(
            matches!(&ps[4], Prim::Fill { path, color } if color == "rgb(239, 67, 67)" && path[0] == PathOp::RoundRect(0.0, 18.0, 200.0, 8.0, [4.0; 4]))
        );
        let t = texts(&ps);
        assert_eq!(g.height(), 44.0);
        let row: Vec<(&str, f64, f64)> = t[3..]
            .iter()
            .map(|(s, x, y, _)| (s.as_str(), *x, *y))
            .collect();
        // 2 → 16；個無 SL 部位（8 字 × 7.2）→ 16 + 7.2 + 4 = 27.2 → 27.2 + 57.6 + 4 = 88.8 → (12.3% equity) 14 字 100.8 → 193.6
        assert_eq!(row[0], ("2", 16.0, 36.0));
        assert!((row[1].1 - 27.2).abs() < 1e-9 && row[1].0 == "個無 SL 部位");
        assert!((row[2].1 - 88.8).abs() < 1e-9 && row[2].0 == "(12.3% equity)");
        assert!((row[3].1 - 193.6).abs() < 1e-9 && row[3].0 == "未列入");
        // equity 0% 不寫那段
        let z = HeatGauge {
            label: "Heat".into(),
            uncontrolled: Some((1, Some(0.0))),
            ..g
        };
        let t = texts(&z.render(&m));
        let row: Vec<&str> = t[3..].iter().map(|r| r.0.as_str()).collect();
        assert_eq!(row, ["1", "個無 SL 部位", "未列入"]);
        // 上限 0：沒有條
        let g = HeatGauge {
            label: "Heat".into(),
            limit: 0.0,
            uncontrolled: None,
            ..g
        };
        assert_eq!(
            g.render(&m)
                .iter()
                .filter(|p| matches!(p, Prim::Fill { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn win_rate_donut_arcs() {
        let arcs = |d: &WinRateDonut| -> Vec<(f64, f64, f64, String)> {
            d.render()
                .into_iter()
                .map(|p| match p {
                    Prim::Stroke { path, color, .. } => match path[..] {
                        [PathOp::Arc(_, _, r, a0, a1, false)] => (r, a0, a1, color),
                        _ => panic!("{path:?}"),
                    },
                    _ => panic!("{p:?}"),
                })
                .collect()
        };
        // 3 勝 1 敗：贏從 12 點（-π/2）順時針到 9 點（π），輸接著到回 12 點（3π/2）；半徑 (24−3)/2
        let d = WinRateDonut::new(3, 1, true);
        assert_eq!(
            arcs(&d),
            [
                (10.5, PI, 1.5 * PI, "#26a69a".to_string()),
                (10.5, -0.5 * PI, PI, "#ef5350".to_string()),
            ]
        );
        assert_eq!(
            arcs(&WinRateDonut::new(2, 0, false)),
            [(10.5, -0.5 * PI, 1.5 * PI, "#dc2626".to_string())]
        );
        assert!(WinRateDonut::new(0, 0, true).render().is_empty());
    }
}
