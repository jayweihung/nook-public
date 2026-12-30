//! 網站 `shared/AxisPills.tsx`：右側價格軸上的膠囊（標題＋價格；漲跌停、昨收、均線、現價…）。
//! 網站用 DOM 疊在圖上，lightweight-charts 沒有這個，所以沒有 oracle，預期值是照網站的樣式手算的。
//! 樣式：高 18、左右留白 6（px-1.5）、標題和價格間隔 4（gap-1）、圓角 6（rounded-md）、離圖右邊 3；
//! 字是等寬 10px（標題 90% 不透明、價格 600 粗），emphasis（現價）11px 全部 600 粗、外面 1px 白框 70%。
//! shortcut: 沒畫 shadow-sm 的陰影、文字用 baseline middle 對齊膠囊中線（DOM 是 flex 置中），要像素級一樣時再對

use super::text::{make_font, measure_text, TextMeasurer};
use super::{Canvas, Scope, TextAlign, TextBaseline};
use crate::helpers::color::parse_color;
use crate::helpers::js::{number_to_string, to_fixed};

pub const PILL_H: f64 = 18.0;
/// 相鄰膠囊中心最少隔多遠
pub const MIN_GAP: f64 = 19.0;
pub const RIGHT_INSET: f64 = 3.0;
/// 左軸膠囊（網站 AxisPills `axis: 'left'`）離整張圖左緣
pub(crate) const LEFT_INSET: f64 = 3.0;
const PAD_X: f64 = 6.0;
const GAP: f64 = 4.0;
const RADIUS: f64 = 6.0;
/// 網站 index.css 的 --font-mono
pub const MONO_FONT: &str = "'JetBrains Mono Variable', 'Roboto Mono Variable', monospace";

/// 一顆要畫的膠囊；y 是圖區座標（CSS 像素）的中心
#[derive(Clone, Debug, PartialEq)]
pub struct Pill {
    pub y: f64,
    pub label: String,
    pub text: String,
    pub color: String,
    pub emphasis: bool,
    pub outline_on: Option<String>,
    /// 細框膠囊的字色；None＝跟框同色（`color`）
    pub ink: Option<String>,
}

/// 去重疊（AxisPills 的 deOverlap）：照 y 排，往下推到至少隔 MIN_GAP、不超過上緣，
/// 再從下往上拉回、不超過下緣。h 是圖區高，0 表示不夾；`top` 是上緣留給資訊列的高（網站 0）。
pub fn de_overlap(pills: &mut [Pill], top: f64, h: f64) {
    pills.sort_by(|a, b| a.y.total_cmp(&b.y));
    let (top, bottom) = if h > 0.0 {
        (top + MIN_GAP / 2.0, h - MIN_GAP / 2.0)
    } else {
        (f64::NEG_INFINITY, f64::INFINITY)
    };
    let n = pills.len();
    for i in 0..n {
        let min = if i == 0 {
            top
        } else {
            pills[i - 1].y + MIN_GAP
        };
        if pills[i].y < min {
            pills[i].y = min;
        }
    }
    for i in (0..n).rev() {
        let max = if i == n - 1 {
            bottom
        } else {
            pills[i + 1].y - MIN_GAP
        };
        if pills[i].y > max {
            pills[i].y = max;
        }
    }
}

/// pickTextColor：亮底黑字、暗底白字。看得懂 `parse_color` 認得的寫法（#rrggbb、rgba()…）；
/// 看不懂、或半透明到底色看得比它多（不知道底色）就白字
pub fn text_color(color: &str) -> &'static str {
    let Some([r, g, b, a]) = parse_color(color) else {
        return "#ffffff";
    };
    let lum = (0.299 * r + 0.587 * g + 0.114 * b) / 255.0;
    // 0.6：藍 #60a5fa（0.604）用黑字，白字對比只有 2.5（網站 pickTextColor 一起改）
    if lum > 0.6 && a >= 0.5 {
        "#0a0a0a"
    } else {
        "#ffffff"
    }
}

/// fmtAxisPrice：最多兩位小數、去掉尾巴的 0（"2770"、"2391.12"）
pub fn format_price(v: f64) -> String {
    if !v.is_finite() {
        return String::new();
    }
    number_to_string(to_fixed(v, 2).parse().unwrap_or(v))
}

/// 一顆膠囊的寬（不含現價外面那 1px 白框）；價格軸要讓出多寬給膠囊時用
pub fn pill_width(label: &str, text: &str, emphasis: bool, m: &dyn TextMeasurer) -> f64 {
    pill_width_sized(label, text, emphasis, 10.0, m)
}

/// 同 `pill_width`，字級另給（`ChartOptions.pill_font_size`；現價再大 1px）
pub fn pill_width_sized(
    label: &str,
    text: &str,
    emphasis: bool,
    font_size: f64,
    m: &dyn TextMeasurer,
) -> f64 {
    let size = font_size + if emphasis { 1.0 } else { 0.0 };
    let label_font = make_font(size, MONO_FONT, emphasis.then_some("600"));
    let value_font = make_font(size, MONO_FONT, Some("600"));
    let gap = if label.is_empty() || text.is_empty() {
        0.0
    } else {
        GAP
    };
    PAD_X * 2.0 + measure_text(m, label, &label_font) + gap + measure_text(m, text, &value_font)
}

/// 畫在整張圖寬（含價格軸）× 圖區高的那層，`width` 是右緣的 x；`left_edge` 有值時膠囊改貼這個 x（整張圖左緣）
pub fn draw(
    ctx: &mut Canvas,
    scope: &Scope,
    width: f64,
    left_edge: Option<f64>,
    pills: &[Pill],
    m: &dyn TextMeasurer,
) {
    draw_sized(ctx, scope, width, left_edge, pills, m, 10.0);
}

/// 同 `draw`，字級另給（現價再大 1px）
pub fn draw_sized(
    ctx: &mut Canvas,
    scope: &Scope,
    width: f64,
    left_edge: Option<f64>,
    pills: &[Pill],
    m: &dyn TextMeasurer,
    font_size: f64,
) {
    ctx.save();
    ctx.scale(scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    ctx.set_text_align(TextAlign::Left);
    ctx.set_text_baseline(TextBaseline::Middle);
    for p in pills {
        let size = font_size + if p.emphasis { 1.0 } else { 0.0 };
        let label_font = make_font(size, MONO_FONT, p.emphasis.then_some("600"));
        let value_font = make_font(size, MONO_FONT, Some("600"));
        let lw = measure_text(m, &p.label, &label_font);
        let w = pill_width_sized(&p.label, &p.text, p.emphasis, font_size, m);
        let left = left_edge.map_or(width - RIGHT_INSET - w, |x| x + LEFT_INSET);
        let top = p.y - PILL_H / 2.0;
        if p.emphasis {
            ctx.set_fill_style("rgba(255, 255, 255, 0.7)");
            ctx.begin_path();
            ctx.round_rect(
                left - 1.0,
                top - 1.0,
                w + 2.0,
                PILL_H + 2.0,
                [RADIUS + 1.0; 4],
            );
            ctx.fill();
        }
        if let Some(bg) = &p.outline_on {
            // 細框：背景色蓋住後面的線，1px 框和字都用它的顏色（只有現價是實心，一眼先找到它）
            ctx.set_fill_style(bg);
            ctx.begin_path();
            ctx.round_rect(left + 0.5, top + 0.5, w - 1.0, PILL_H - 1.0, [RADIUS; 4]);
            ctx.fill();
            ctx.set_stroke_style(&p.color);
            ctx.set_line_width(1.0);
            ctx.stroke();
            ctx.set_font(&label_font);
            ctx.set_fill_style(p.ink.as_ref().unwrap_or(&p.color));
            if !p.label.is_empty() {
                ctx.fill_text(&p.label, left + PAD_X, p.y);
            }
            ctx.set_font(&value_font);
            // 只寫名字的（text 空）不送空字串
            if !p.text.is_empty() {
                let gap = if p.label.is_empty() { 0.0 } else { GAP };
                ctx.fill_text(&p.text, left + PAD_X + lw + gap, p.y);
            }
            continue;
        }
        ctx.set_fill_style(&p.color);
        ctx.begin_path();
        ctx.round_rect(left, top, w, PILL_H, [RADIUS; 4]);
        ctx.fill();
        let fg = text_color(&p.color);
        ctx.set_font(&label_font);
        ctx.set_fill_style(if fg == "#ffffff" {
            "rgba(255, 255, 255, 0.9)"
        } else {
            "rgba(10, 10, 10, 0.9)"
        });
        if !p.label.is_empty() {
            ctx.fill_text(&p.label, left + PAD_X, p.y);
        }
        ctx.set_font(&value_font);
        ctx.set_fill_style(fg);
        // 只寫名字的（text 空）不送空字串
        if !p.text.is_empty() {
            let gap = if p.label.is_empty() { 0.0 } else { GAP };
            ctx.fill_text(&p.text, left + PAD_X + lw + gap, p.y);
        }
    }
    ctx.restore();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::FixedWidthMeasurer;
    use crate::render::{PathOp, Prim};

    fn pill(y: f64) -> Pill {
        Pill {
            y,
            label: "漲停".into(),
            text: "824".into(),
            color: "#ef5350".into(),
            emphasis: false,
            outline_on: None,
            ink: None,
        }
    }
    fn ys(p: &[Pill]) -> Vec<f64> {
        p.iter().map(|p| p.y).collect()
    }

    #[test]
    fn de_overlap_pushes_apart_and_clamps() {
        let mut p: Vec<Pill> = [100.0, 105.0, 300.0, 5.0, 395.0].map(pill).into();
        de_overlap(&mut p, 0.0, 400.0);
        assert_eq!(ys(&p), [9.5, 100.0, 119.0, 300.0, 390.5]);
        // 擠在下緣：往上疊
        let mut p: Vec<Pill> = [395.0, 396.0, 397.0].map(pill).into();
        de_overlap(&mut p, 0.0, 400.0);
        assert_eq!(ys(&p), [352.5, 371.5, 390.5]);
        // 上緣留 16 給資訊列：最上面那顆不進那一行
        let mut p: Vec<Pill> = [0.0, 50.0].map(pill).into();
        de_overlap(&mut p, 16.0, 400.0);
        assert_eq!(ys(&p), [25.5, 50.0]);
    }

    #[test]
    fn text_color_and_format() {
        assert_eq!(text_color("#ffffff"), "#0a0a0a");
        assert_eq!(text_color("#ffeb3b"), "#0a0a0a");
        assert_eq!(text_color("#ef5350"), "#ffffff");
        assert_eq!(text_color("#60a5fa"), "#0a0a0a");
        assert_eq!(text_color("rgba(1, 2, 3, 0.5)"), "#ffffff");
        // rgba 也照亮度挑（淺灰底以前一律白字，看不到）
        assert_eq!(text_color("rgba(226, 232, 240, 1)"), "#0a0a0a");
        assert_eq!(text_color("rgb(30, 41, 59)"), "#ffffff");
        assert_eq!(text_color("rgba(226, 232, 240, 0.15)"), "#ffffff");
        assert_eq!(text_color("#fff"), "#0a0a0a");
        assert_eq!(text_color("不是顏色"), "#ffffff");
        assert_eq!(format_price(2770.0), "2770");
        assert_eq!(format_price(2391.12), "2391.12");
        assert_eq!(format_price(85.5), "85.5");
        assert_eq!(format_price(0.1 + 0.2), "0.3");
    }

    fn rect(p: &Prim) -> (f64, f64, f64, f64, f64, String) {
        match p {
            Prim::Fill { path, color } => match path[..] {
                [PathOp::RoundRect(x, y, w, h, r)] => (x, y, w, h, r[0], color.clone()),
                _ => panic!("{path:?}"),
            },
            _ => panic!("{p:?}"),
        }
    }
    fn text(p: &Prim) -> (String, f64, f64, String, String) {
        match p {
            Prim::Text {
                text,
                x,
                y,
                font,
                color,
                ..
            } => (text.clone(), *x, *y, font.clone(), color.clone()),
            _ => panic!("{p:?}"),
        }
    }

    #[test]
    fn outline_pill_is_bg_fill_colored_frame_and_text() {
        let scope = Scope {
            bitmap_width: 640.0,
            bitmap_height: 400.0,
            horizontal_pixel_ratio: 1.0,
            vertical_pixel_ratio: 1.0,
        };
        let mut ctx = Canvas::default();
        let p = Pill {
            color: "#e1a832".into(),
            outline_on: Some("#111318".into()),
            ..pill(100.0)
        };
        draw(&mut ctx, &scope, 640.0, None, &[p], &FixedWidthMeasurer);
        assert_eq!(rect(&ctx.prims[0]).5, "#111318");
        assert!(
            matches!(&ctx.prims[1], Prim::Stroke { color, width, .. } if color == "#e1a832" && *width == 1.0)
        );
        assert_eq!(text(&ctx.prims[2]).4, "#e1a832");
        assert_eq!(text(&ctx.prims[3]).4, "#e1a832");
        assert_eq!(ctx.prims.len(), 4);
    }

    #[test]
    fn draw_matches_site_style() {
        // 等寬量字：每字 0.6 字級。標題 2 字 × 6 = 12、價格 3 字 × 6 = 18，寬 6+12+4+18+6 = 46，右緣 640-3
        let scope = Scope {
            bitmap_width: 640.0,
            bitmap_height: 400.0,
            horizontal_pixel_ratio: 1.0,
            vertical_pixel_ratio: 1.0,
        };
        let mut ctx = Canvas::default();
        draw(
            &mut ctx,
            &scope,
            640.0,
            None,
            &[pill(100.0)],
            &FixedWidthMeasurer,
        );
        let mono = MONO_FONT;
        assert_eq!(ctx.prims.len(), 3);
        assert_eq!(
            rect(&ctx.prims[0]),
            (591.0, 91.0, 46.0, 18.0, 6.0, "#ef5350".into())
        );
        assert_eq!(
            text(&ctx.prims[1]),
            (
                "漲停".into(),
                597.0,
                100.0,
                format!("10px {mono}"),
                "rgba(255, 255, 255, 0.9)".into()
            )
        );
        assert_eq!(
            text(&ctx.prims[2]),
            (
                "824".into(),
                613.0,
                100.0,
                format!("600 10px {mono}"),
                "#ffffff".into()
            )
        );

        // 現價（emphasis）、Retina：11px，2×6.6 + 3×6.6，寬 49；外框大 1px；座標 ×2
        let scope = Scope {
            bitmap_width: 1280.0,
            bitmap_height: 800.0,
            horizontal_pixel_ratio: 2.0,
            vertical_pixel_ratio: 2.0,
        };
        let mut ctx = Canvas::default();
        let p = Pill {
            emphasis: true,
            outline_on: None,
            color: "#ffeb3b".into(),
            ..pill(100.0)
        };
        draw(&mut ctx, &scope, 640.0, None, &[p], &FixedWidthMeasurer);
        assert_eq!(ctx.prims.len(), 4);
        let close = |a: (f64, f64, f64, f64, f64, String), b: [f64; 5]| {
            [a.0, a.1, a.2, a.3, a.4]
                .iter()
                .zip(b)
                .all(|(x, y)| (x - y).abs() < 1e-9)
        };
        let ring = rect(&ctx.prims[0]);
        assert!(
            close(ring.clone(), [1174.0, 180.0, 102.0, 40.0, 14.0])
                && ring.5 == "rgba(255, 255, 255, 0.7)",
            "{ring:?}"
        );
        let body = rect(&ctx.prims[1]);
        assert!(
            close(body.clone(), [1176.0, 182.0, 98.0, 36.0, 12.0]),
            "{body:?}"
        );
        let (_, x, y, font, color) = text(&ctx.prims[1 + 1]);
        assert!((x - 1188.0).abs() < 1e-9 && y == 200.0, "{x} {y}");
        assert_eq!(
            (font, color),
            (format!("600 11px {mono}"), "rgba(10, 10, 10, 0.9)".into())
        );
        let (_, x, _, _, color) = text(&ctx.prims[3]);
        assert!((x - (1188.0 + 2.0 * (13.2 + 4.0))).abs() < 1e-9, "{x}");
        assert_eq!(color, "#0a0a0a");
    }
}
