//! 網站的畫線工具（frontend/app/src/components/charts/drawing/primitives/*.ts）：
//! lightweight-charts 的 series primitive，掛在 K 棒上、畫在圖區（bitmap 座標）。網站設字級用點陣 px（11*hpr）；
//! Prim 的字級是 CSS px（畫的那邊再乘像素比），所以這裡寫 CSS 的數字，不乘 hpr。
//! 答案是 oracle 把網站這些檔（tools/lwc-oracle/site/drawing）掛上去錄下來的 canvas。

use std::f64::consts::{PI, TAU};

use super::text::TextMeasurer;
use super::{Canvas, Scope, TextAlign, TextBaseline};
use crate::helpers::js::{round, to_fixed};
use crate::model::horz_scale_time::HorzTime;

/// 網站 types.ts 的 DrawingToolType
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawingKind {
    Trendline,
    Horizontal,
    Fib,
    Rectangle,
    Channel,
    Ray,
    ExtendedLine,
    Vertical,
    PriceRange,
    TextLabel,
    Arrow,
    FibExtension,
    Ellipse,
    /// 多單、空單部位（TradingView Long/Short Position；網站沒有，App 先加，網站不認得的 type 不畫不壞）：
    /// 點是進場、停利、停損；停利那點的時間是右緣
    LongPosition,
    ShortPosition,
}

impl DrawingKind {
    /// `/api/drawings` 存的 type 字串
    pub fn from_site(s: &str) -> Option<Self> {
        use DrawingKind::*;
        Some(match s {
            "trendline" => Trendline,
            "horizontal" => Horizontal,
            "fib" => Fib,
            "rectangle" => Rectangle,
            "channel" => Channel,
            "ray" => Ray,
            "extended_line" => ExtendedLine,
            "vertical" => Vertical,
            "price_range" => PriceRange,
            "text_label" => TextLabel,
            "arrow" => Arrow,
            "fib_extension" => FibExtension,
            "ellipse" => Ellipse,
            "long_position" => LongPosition,
            "short_position" => ShortPosition,
            _ => return None,
        })
    }
    /// 網站 createPrimitiveFromPoints 要幾個點，不夠就不畫
    fn points_needed(self) -> usize {
        use DrawingKind::*;
        match self {
            Horizontal | Vertical | TextLabel => 1,
            Channel | FibExtension | LongPosition | ShortPosition => 3,
            _ => 2,
        }
    }
}

/// 網站存的點：time 是日線的 'YYYY-MM-DD' 或分時圖的 epoch 秒字串（String(param.time)）
#[derive(Clone, Debug, PartialEq)]
pub struct DrawingPoint {
    pub time: String,
    pub price: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DrawingStyle {
    pub color: String,
    pub line_width: f64,
    /// lineStyle 'dashed'
    pub dashed: bool,
    /// text_label 的字（沒有或空字串畫 'Label'）
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    pub kind: DrawingKind,
    pub points: Vec<DrawingPoint>,
    pub style: DrawingStyle,
}

/// 網站 utils.ts safeTimeToCoordinate 的「時間字串 → 要找的 K 棒時間」：
/// 數字字串先當 epoch（分時圖），再換成那天的日期（日線）；其他當 'YYYY-MM-DD'。
pub fn time_candidates(time: &str) -> Vec<HorzTime> {
    let numeric = {
        let (int, frac) = time.split_once('.').unwrap_or((time, "0"));
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        digits(int) && digits(frac)
    };
    if !numeric {
        return HorzTime::parse_business_day(time).into_iter().collect();
    }
    let num: f64 = time.parse().unwrap_or(f64::NAN);
    let mut out = Vec::new();
    if num.fract() == 0.0 {
        out.push(HorzTime::Timestamp(num as i64));
    }
    // epochToDateStr：秒或毫秒都換成 UTC 那天
    let secs = if num < 1e12 { num } else { num / 1000.0 };
    let (year, month, day, ..) =
        crate::model::horz_scale_time::civil_from_timestamp(secs.floor() as i64);
    out.push(HorzTime::BusinessDay { year, month, day });
    out
}

/// utils.ts computeLineExtension：從 (x1,y1) 經過 (x2,y2) 延伸到畫布邊（backward 是反方向）
pub fn line_extension(
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    w: f64,
    h: f64,
    backward: bool,
) -> (f64, f64) {
    let (mut dx, mut dy) = (x2 - x1, y2 - y1);
    if dx.abs() < 0.001 && dy.abs() < 0.001 {
        return (x2, y2);
    }
    if backward {
        (dx, dy) = (-dx, -dy);
    }
    let mut t = f64::INFINITY;
    if dx.abs() > 0.001 {
        for c in [(w - x1) / dx, -x1 / dx] {
            if c > 0.0 {
                t = t.min(c);
            }
        }
    }
    if dy.abs() > 0.001 {
        for c in [(h - y1) / dy, -y1 / dy] {
            if c > 0.0 {
                t = t.min(c);
            }
        }
    }
    if t == f64::INFINITY {
        return (x2, y2);
    }
    ((x1 + t * dx).clamp(0.0, w), (y1 + t * dy).clamp(0.0, h))
}

const FIB_LEVELS: [(f64, &str); 7] = [
    (0.0, "#787b86"),
    (0.236, "#f44336"),
    (0.382, "#ff9800"),
    (0.5, "#4caf50"),
    (0.618, "#089981"),
    (0.786, "#2196f3"),
    (1.0, "#787b86"),
];
const FIB_EXT_LEVELS: [(f64, &str); 6] = [
    (0.0, "#787b86"),
    (0.618, "#089981"),
    (1.0, "#2196f3"),
    (1.618, "#ff9800"),
    (2.618, "#f44336"),
    (4.236, "#9c27b0"),
];

/// 'YYYY-MM-DD' 相差幾天；不是日期（分時圖的 epoch 字串）時網站算出 NaN
fn days_between(a: &str, b: &str) -> f64 {
    match (
        HorzTime::parse_business_day(a),
        HorzTime::parse_business_day(b),
    ) {
        (Some(a), Some(b)) => round((b.timestamp() - a.timestamp()) as f64 / 86400.0),
        _ => f64::NAN,
    }
}

fn js_num(v: f64) -> String {
    if v.is_nan() {
        "NaN".into()
    } else {
        format!("{v}")
    }
}

/// 畫一條。x(time)、y(price) 回 media 座標，時間不在 K 棒上回 None（timeToCoordinate 的 null）。
/// `pnl`＝(賺, 賠) 的顏色（App 的漲跌色），多空部位用
pub fn draw(
    ctx: &mut Canvas,
    scope: &Scope,
    m: &dyn TextMeasurer,
    d: &Drawing,
    x: &dyn Fn(&str) -> Option<f64>,
    y: &dyn Fn(f64) -> Option<f64>,
    pnl: (&str, &str),
) {
    if d.points.len() < d.kind.points_needed() {
        return;
    }
    ctx.save();
    draw_inner(ctx, scope, m, d, x, y, pnl);
    ctx.restore();
}

fn draw_inner(
    ctx: &mut Canvas,
    scope: &Scope,
    m: &dyn TextMeasurer,
    d: &Drawing,
    x: &dyn Fn(&str) -> Option<f64>,
    y: &dyn Fn(f64) -> Option<f64>,
    (profit, loss): (&str, &str),
) {
    use DrawingKind::*;
    let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    let (bw, bh) = (scope.bitmap_width, scope.bitmap_height);
    let s = &d.style;
    let p = &d.points;
    let xy = |i: usize| Some((x(&p[i].time)?, y(p[i].price)?));
    let handle = |ctx: &mut Canvas, x: f64, y: f64| {
        ctx.begin_path();
        ctx.arc(x, y, 4.0 * hpr, 0.0, TAU, false);
        ctx.fill();
    };
    let line_style = |ctx: &mut Canvas| {
        ctx.set_stroke_style(&s.color);
        ctx.set_line_width(s.line_width * hpr);
        if s.dashed {
            ctx.set_line_dash(vec![6.0 * hpr, 4.0 * hpr]);
        }
    };
    let segment = |ctx: &mut Canvas, a: (f64, f64), b: (f64, f64)| {
        ctx.begin_path();
        ctx.move_to(a.0, a.1);
        ctx.line_to(b.0, b.1);
        ctx.stroke();
    };
    let two = || Some((xy(0)?, xy(1)?));

    match d.kind {
        Trendline | Ray | ExtendedLine | Arrow => {
            let Some(((x1, y1), (x2, y2))) = two() else {
                return;
            };
            let (a, b) = ((x1 * hpr, y1 * vpr), (x2 * hpr, y2 * vpr));
            let (from, to) = match d.kind {
                Ray => (a, line_extension(a.0, a.1, b.0, b.1, bw, bh, false)),
                ExtendedLine => (
                    line_extension(a.0, a.1, b.0, b.1, bw, bh, true),
                    line_extension(a.0, a.1, b.0, b.1, bw, bh, false),
                ),
                _ => (a, b),
            };
            line_style(ctx);
            segment(ctx, from, to);
            ctx.set_line_dash(vec![]);
            if d.kind == Arrow {
                let (len, head) = (12.0 * hpr, PI / 6.0);
                let angle = ((y2 - y1) * vpr).atan2((x2 - x1) * hpr);
                ctx.begin_path();
                for a in [angle - head, angle + head] {
                    ctx.move_to(b.0, b.1);
                    ctx.line_to(b.0 - len * a.cos(), b.1 - len * a.sin());
                }
                ctx.stroke();
            }
            ctx.set_fill_style(&s.color);
            handle(ctx, a.0, a.1);
            handle(ctx, b.0, b.1);
        }
        Horizontal => {
            let Some(py) = y(p[0].price) else {
                return;
            };
            line_style(ctx);
            segment(ctx, (0.0, py * vpr), (bw, py * vpr));
            ctx.set_line_dash(vec![]);
            ctx.set_font("11px monospace");
            ctx.set_fill_style(&s.color);
            ctx.set_text_align(TextAlign::Right);
            ctx.fill_text(&to_fixed(p[0].price, 2), bw - 4.0 * hpr, (py - 4.0) * vpr);
        }
        Vertical => {
            let Some(px) = x(&p[0].time) else {
                return;
            };
            let sx = px * hpr;
            line_style(ctx);
            segment(ctx, (sx, 0.0), (sx, bh));
            ctx.set_line_dash(vec![]);
            ctx.set_font("10px monospace");
            ctx.set_fill_style(&s.color);
            ctx.set_text_align(TextAlign::Center);
            ctx.fill_text(&p[0].time, sx, 14.0 * vpr);
            handle(ctx, sx, bh / 2.0);
        }
        Rectangle | PriceRange => {
            let Some(((x1, y1), (x2, y2))) = two() else {
                return;
            };
            let (left, top) = (x1.min(x2) * hpr, y1.min(y2) * vpr);
            let (w, h) = ((x2 - x1).abs() * hpr, (y2 - y1).abs() * vpr);
            if d.kind == Rectangle {
                ctx.set_fill_style(&s.color);
                ctx.set_global_alpha(0.1);
                ctx.fill_rect(left, top, w, h);
                ctx.set_global_alpha(1.0);
                line_style(ctx);
                ctx.stroke_rect(left, top, w, h);
                ctx.set_line_dash(vec![]);
                return;
            }
            let diff = p[1].price - p[0].price;
            let up = diff >= 0.0;
            let (color, fill) = if up {
                ("#089981", "rgba(8, 153, 129, 0.1)")
            } else {
                ("#f44336", "rgba(244, 67, 54, 0.1)")
            };
            ctx.set_fill_style(fill);
            ctx.fill_rect(left, top, w, h);
            ctx.set_stroke_style(color);
            ctx.set_line_width(hpr);
            ctx.stroke_rect(left, top, w, h);
            let sign = if up { "+" } else { "" };
            let label = format!(
                "{sign}{} ({sign}{}%) | {}天",
                to_fixed(diff, 2),
                to_fixed(diff / p[0].price * 100.0, 2),
                js_num(days_between(&p[0].time, &p[1].time).abs())
            );
            ctx.set_font("bold 11px monospace");
            ctx.set_fill_style(color);
            ctx.set_text_align(TextAlign::Center);
            ctx.set_text_baseline(TextBaseline::Middle);
            ctx.fill_text(&label, (x1 + x2) / 2.0 * hpr, (y1 + y2) / 2.0 * vpr);
            handle(ctx, x1 * hpr, y1 * vpr);
            handle(ctx, x2 * hpr, y2 * vpr);
        }
        LongPosition | ShortPosition => {
            let (Some(((x1, ye), (x2, yt))), Some(ys)) = (two(), y(p[2].price)) else {
                return;
            };
            let (e, t, sl) = (p[0].price, p[1].price, p[2].price);
            // 賺幾 %、賠幾 %（照多空換方向；停利停損放反邊就是負的賺）
            let dir = if d.kind == LongPosition { 1.0 } else { -1.0 };
            let (gain, lose) = (dir * (t - e) / e * 100.0, dir * (sl - e) / e * 100.0);
            let (left, w) = (x1.min(x2) * hpr, ((x2 - x1).abs() * hpr).max(2.0 * hpr));
            let pct = |v: f64| format!("{}{}%", if v > 0.0 { "+" } else { "" }, to_fixed(v, 2));
            ctx.set_font("11px monospace");
            ctx.set_text_align(TextAlign::Left);
            ctx.set_text_baseline(TextBaseline::Middle);
            for (edge, color, label) in [
                (yt, profit, format!("停利 {} {}", to_fixed(t, 2), pct(gain))),
                (ys, loss, format!("停損 {} {}", to_fixed(sl, 2), pct(lose))),
            ] {
                ctx.set_fill_style(color);
                ctx.set_global_alpha(0.15);
                ctx.fill_rect(left, ye.min(edge) * vpr, w, (edge - ye).abs() * vpr);
                ctx.set_global_alpha(1.0);
                // 字寫在框的外緣裡面一點（框太矮就貼著外緣）
                let inward = if edge < ye { 1.0 } else { -1.0 };
                let off = (10.0f64).min((edge - ye).abs() / 2.0);
                ctx.fill_text(&label, left + 4.0 * hpr, (edge + inward * off) * vpr);
            }
            line_style(ctx);
            segment(ctx, (left, ye * vpr), (left + w, ye * vpr));
            ctx.set_line_dash(vec![]);
            let rr = if lose < 0.0 && gain > 0.0 {
                to_fixed(gain / -lose, 2)
            } else {
                "—".into()
            };
            ctx.set_fill_style(&s.color);
            ctx.set_text_baseline(TextBaseline::Bottom);
            let side = if d.kind == LongPosition { "多" } else { "空" };
            ctx.fill_text(
                &format!("{side} 進場 {} 風報比 {rr}", to_fixed(e, 2)),
                left + 4.0 * hpr,
                (ye - 3.0) * vpr,
            );
            for i in 0..3 {
                if let Some((hx, hy)) = xy(i) {
                    handle(ctx, hx * hpr, hy * vpr);
                }
            }
        }
        Ellipse => {
            let Some(((cx, cy), (ex, ey))) = two() else {
                return;
            };
            let (rx, ry) = ((ex - cx).abs() * hpr, (ey - cy).abs() * vpr);
            ctx.begin_path();
            ctx.ellipse(cx * hpr, cy * vpr, rx, ry, 0.0, 0.0, TAU, false);
            ctx.set_fill_style(&s.color);
            ctx.set_global_alpha(0.1);
            ctx.fill();
            ctx.set_global_alpha(1.0);
            ctx.begin_path();
            ctx.ellipse(cx * hpr, cy * vpr, rx, ry, 0.0, 0.0, TAU, false);
            line_style(ctx);
            ctx.stroke();
            ctx.set_line_dash(vec![]);
            handle(ctx, cx * hpr, cy * vpr);
            handle(ctx, ex * hpr, ey * vpr);
        }
        Channel => {
            let Some(((x1, y1), (x2, y2))) = two() else {
                return;
            };
            let offset = p[2].price - p[0].price;
            let (Some(y1b), Some(y2b)) = (y(p[0].price + offset), y(p[1].price + offset)) else {
                return;
            };
            line_style(ctx);
            segment(ctx, (x1 * hpr, y1 * vpr), (x2 * hpr, y2 * vpr));
            segment(ctx, (x1 * hpr, y1b * vpr), (x2 * hpr, y2b * vpr));
            ctx.set_line_dash(vec![]);
            ctx.set_fill_style(&s.color);
            ctx.set_global_alpha(0.08);
            ctx.begin_path();
            ctx.move_to(x1 * hpr, y1 * vpr);
            ctx.line_to(x2 * hpr, y2 * vpr);
            ctx.line_to(x2 * hpr, y2b * vpr);
            ctx.line_to(x1 * hpr, y1b * vpr);
            ctx.close_path();
            ctx.fill();
            ctx.set_global_alpha(1.0);
        }
        TextLabel => {
            let Some((px, py)) = xy(0) else {
                return;
            };
            let text = s
                .text
                .as_deref()
                .filter(|t| !t.is_empty())
                .unwrap_or("Label");
            // 字級是 CSS px（Prim 的字級給畫的那邊再乘像素比）；框是點陣座標，量出來的寬要乘 hpr
            let font = "12px monospace";
            ctx.set_font(font);
            let fs = 12.0 * hpr;
            let pad = 4.0 * hpr;
            let (box_w, box_h) = (
                m.measure(text, font).width * hpr + pad * 2.0,
                fs + pad * 2.0,
            );
            let (px, py) = (px * hpr, py * vpr);
            ctx.set_fill_style(&s.color);
            ctx.set_global_alpha(0.15);
            ctx.fill_rect(px - pad, py - box_h + pad, box_w, box_h);
            ctx.set_global_alpha(1.0);
            ctx.set_text_align(TextAlign::Left);
            ctx.set_text_baseline(TextBaseline::Bottom);
            ctx.fill_text(text, px, py);
            handle(ctx, px, py);
        }
        Fib => {
            let high = p[0].price.max(p[1].price);
            let range = high - p[0].price.min(p[1].price);
            if range == 0.0 {
                return;
            }
            let (Some(x1), Some(x2)) = (x(&p[0].time), x(&p[1].time)) else {
                return;
            };
            let (left, right) = (x1.min(x2), x1.max(x2));
            for (i, &(level, color)) in FIB_LEVELS.iter().enumerate() {
                let price = high - range * level;
                let Some(ly) = y(price) else {
                    continue;
                };
                ctx.set_stroke_style(color);
                ctx.set_line_width(hpr);
                ctx.set_global_alpha(0.8);
                segment(ctx, (left * hpr, ly * vpr), (right * hpr, ly * vpr));
                ctx.set_global_alpha(1.0);
                if let Some(&(next, _)) = FIB_LEVELS.get(i + 1) {
                    if let Some(ny) = y(high - range * next) {
                        ctx.set_fill_style(color);
                        ctx.set_global_alpha(0.05);
                        ctx.fill_rect(left * hpr, ly * vpr, (right - left) * hpr, (ny - ly) * vpr);
                        ctx.set_global_alpha(1.0);
                    }
                }
                fib_label(
                    ctx,
                    color,
                    level,
                    price,
                    (left + 4.0) * hpr,
                    (ly - 3.0) * vpr,
                );
            }
        }
        FibExtension => {
            let Some(x3) = x(&p[2].time) else {
                return;
            };
            let (left, right) = (x3 * hpr, bw);
            let trend = p[1].price - p[0].price;
            for (i, &(level, color)) in FIB_EXT_LEVELS.iter().enumerate() {
                let price = p[2].price + trend * level;
                let Some(ly) = y(price) else {
                    continue;
                };
                ctx.set_stroke_style(color);
                ctx.set_line_width(hpr);
                segment(ctx, (left, ly * vpr), (right, ly * vpr));
                if let Some(&(next, _)) = FIB_EXT_LEVELS.get(i + 1) {
                    if let Some(ny) = y(p[2].price + trend * next) {
                        ctx.set_fill_style(color);
                        ctx.set_global_alpha(0.05);
                        ctx.fill_rect(left, ly * vpr, right - left, (ny - ly) * vpr);
                        ctx.set_global_alpha(1.0);
                    }
                }
                fib_label(
                    ctx,
                    color,
                    level,
                    price,
                    left + 4.0 * hpr,
                    ly * vpr - 4.0 * vpr,
                );
            }
            ctx.set_fill_style(&s.color);
            for i in 0..3 {
                if let Some((hx, hy)) = xy(i) {
                    handle(ctx, hx * hpr, hy * vpr);
                }
            }
        }
    }
}

fn fib_label(ctx: &mut Canvas, color: &str, level: f64, price: f64, x: f64, y: f64) {
    ctx.set_font("10px monospace");
    ctx.set_fill_style(color);
    ctx.set_text_align(TextAlign::Left);
    let text = format!("{}% ({})", to_fixed(level * 100.0, 1), to_fixed(price, 2));
    ctx.fill_text(&text, x, y);
}

/// 網站 useDrawingManager handleClick：點下去離哪一條的控制點（存的點）不到 15px，就選到那條（先畫的優先）。
/// 回傳（第幾條, 第幾個點）；拖曳控制點也用這個（網站沒有拖曳，同一套規則）。座標都是 media（CSS 像素）。
pub fn hit_test(
    drawings: &[Drawing],
    px: f64,
    py: f64,
    x: &dyn Fn(&str) -> Option<f64>,
    y: &dyn Fn(f64) -> Option<f64>,
) -> Option<(usize, usize)> {
    drawings.iter().enumerate().find_map(|(i, d)| {
        let k = d
            .points
            .iter()
            .position(|p| match (x(&p.time), y(p.price)) {
                (Some(hx), Some(hy)) => (px - hx).hypot(py - hy) < 15.0,
                _ => false,
            })?;
        Some((i, k))
    })
}

/// mouseToPoint 存的 time：String(param.time)，日線 'YYYY-MM-DD'、分時圖 epoch 秒
pub fn site_time(t: HorzTime) -> String {
    match t {
        HorzTime::Timestamp(s) => s.to_string(),
        HorzTime::BusinessDay { year, month, day } => format!("{year:04}-{month:02}-{day:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_candidates_like_site() {
        // 分時圖：先當 epoch 秒，再當那天的日期
        assert_eq!(
            time_candidates("1795000000"),
            vec![
                HorzTime::Timestamp(1795000000),
                HorzTime::BusinessDay {
                    year: 2026,
                    month: 11,
                    day: 18
                }
            ]
        );
        // 毫秒也換成那天
        assert_eq!(
            time_candidates("1795000000000"),
            vec![
                HorzTime::Timestamp(1795000000000),
                HorzTime::BusinessDay {
                    year: 2026,
                    month: 11,
                    day: 18
                }
            ]
        );
        assert_eq!(
            time_candidates("2026-11-03"),
            vec![HorzTime::BusinessDay {
                year: 2026,
                month: 11,
                day: 3
            }]
        );
        assert!(time_candidates("2026-11-3").is_empty());
        assert!(time_candidates("abc").is_empty());
    }

    /// 多單：停利框在上（賺色）、停損框在下（賠色），字寫幾 %、風報比；空單反過來
    #[test]
    fn long_and_short_position_boxes_and_labels() {
        use crate::render::text::FixedWidthMeasurer;
        use crate::render::Prim;
        let run = |kind: DrawingKind, t: f64, sl: f64| {
            let d = Drawing {
                kind,
                points: [("a", 50.0), ("b", t), ("a", sl)]
                    .map(|(time, price)| DrawingPoint {
                        time: time.into(),
                        price,
                    })
                    .to_vec(),
                style: DrawingStyle {
                    color: "blue".into(),
                    line_width: 1.0,
                    dashed: false,
                    text: None,
                },
            };
            let mut ctx = Canvas::default();
            let scope = Scope {
                bitmap_width: 400.0,
                bitmap_height: 400.0,
                horizontal_pixel_ratio: 1.0,
                vertical_pixel_ratio: 1.0,
            };
            let x = |s: &str| Some(if s == "a" { 100.0 } else { 300.0 });
            let y = |p: f64| Some(400.0 - p * 4.0);
            draw(
                &mut ctx,
                &scope,
                &FixedWidthMeasurer,
                &d,
                &x,
                &y,
                ("#00ff00", "#ff0000"),
            );
            let texts: Vec<String> = (ctx.prims.iter())
                .filter_map(|p| {
                    if let Prim::Text { text, .. } = p {
                        Some(text.clone())
                    } else {
                        None
                    }
                })
                .collect();
            let rect = |c: &str| {
                (ctx.prims.iter()).find_map(|p| match p {
                    Prim::Rect { x, y, w, h, color } if color.starts_with(c) => {
                        Some((*x, *y, *w, *h))
                    }
                    _ => None,
                })
            };
            (
                texts,
                rect("rgba(0, 255, 0, 0.15)"),
                rect("rgba(255, 0, 0, 0.15)"),
            )
        };
        let (texts, up, down) = run(DrawingKind::LongPosition, 55.0, 47.5);
        assert_eq!(
            texts,
            [
                "停利 55.00 +10.00%",
                "停損 47.50 -5.00%",
                "多 進場 50.00 風報比 2.00"
            ]
        );
        // y：50→200、55→180、47.5→210
        assert_eq!(up, Some((100.0, 180.0, 200.0, 20.0)));
        assert_eq!(down, Some((100.0, 200.0, 200.0, 10.0)));
        let (texts, ..) = run(DrawingKind::ShortPosition, 45.0, 52.5);
        assert_eq!(
            texts,
            [
                "停利 45.00 +10.00%",
                "停損 52.50 -5.00%",
                "空 進場 50.00 風報比 2.00"
            ]
        );
        // 停利放錯邊：賺是負的、風報比寫 —
        let (texts, ..) = run(DrawingKind::LongPosition, 45.0, 47.5);
        assert_eq!(texts[2], "多 進場 50.00 風報比 —");
        assert_eq!(
            DrawingKind::from_site("short_position"),
            Some(DrawingKind::ShortPosition)
        );
    }

    #[test]
    fn site_time_round_trips() {
        let d = HorzTime::BusinessDay {
            year: 2026,
            month: 3,
            day: 5,
        };
        assert_eq!(site_time(d), "2026-03-05");
        assert_eq!(site_time(HorzTime::Timestamp(1795000000)), "1795000000");
        assert_eq!(time_candidates(&site_time(d)), vec![d]);
    }

    #[test]
    fn hit_test_first_within_15px() {
        let pt = |t: &str, price: f64| DrawingPoint {
            time: t.into(),
            price,
        };
        let style = DrawingStyle {
            color: "#000".into(),
            line_width: 1.0,
            dashed: false,
            text: None,
        };
        let ds = vec![
            Drawing {
                kind: DrawingKind::Trendline,
                points: vec![pt("a", 10.0), pt("b", 20.0)],
                style: style.clone(),
            },
            Drawing {
                kind: DrawingKind::Horizontal,
                points: vec![pt("b", 21.0)],
                style,
            },
        ];
        // a → x 100、b → x 200；y = price × 10
        let x = |t: &str| match t {
            "a" => Some(100.0),
            "b" => Some(200.0),
            _ => None,
        };
        let y = |p: f64| Some(p * 10.0);
        assert_eq!(hit_test(&ds, 110.0, 105.0, &x, &y), Some((0, 0)));
        // (200, 205) 離第一條的 b (200, 200) 5px：先畫的優先
        assert_eq!(hit_test(&ds, 200.0, 205.0, &x, &y), Some((0, 1)));
        // (200, 214) 離 b 14px（第一條）
        assert_eq!(hit_test(&ds, 200.0, 214.0, &x, &y), Some((0, 1)));
        // (200, 216)：第一條 16px，第二條 (200, 210) 6px
        assert_eq!(hit_test(&ds, 200.0, 216.0, &x, &y), Some((1, 0)));
        assert_eq!(hit_test(&ds, 200.0, 226.0, &x, &y), None);
    }
}
