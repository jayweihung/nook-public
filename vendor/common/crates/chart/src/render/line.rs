//! src/renderers/line-renderer-base.ts、line-renderer.ts、walk-line.ts（LineType.Simple、單色）、draw-series-point-markers.ts、
//! area-renderer-base.ts、area-renderer.ts（面積圖的填色）

use super::{dash_pattern, Canvas, LineCap, LineStyle, Scope};

#[derive(Clone, Copy, Debug)]
pub struct LinePoint {
    pub x: f64,
    pub y: f64,
}

pub struct LineData<'a> {
    /// 只放可見範圍（含左右各多一個點）
    pub items: &'a [LinePoint],
    /// 每個點的顏色（跟 items 對齊）；空的就整條 `color`
    pub colors: Vec<&'a str>,
    /// LineType.WithSteps：先橫再直
    pub steps: bool,
    pub color: &'a str,
    pub line_width: f64,
    pub line_style: LineStyle,
    pub bar_width: f64,
    /// 每個點畫實心圓的半徑（pointMarkersVisible）；None 不畫
    pub point_markers_radius: Option<f64>,
    /// 基線圖：線用基線上下兩色（color 不用）
    pub baseline: Option<&'a Baseline<'a>>,
}

/// 基線圖的基線（media y）和顏色（BaselineStyleOptions）
pub struct Baseline<'a> {
    pub y: f64,
    pub top_line_color: &'a str,
    pub bottom_line_color: &'a str,
    pub top_fill_color1: &'a str,
    pub top_fill_color2: &'a str,
    pub bottom_fill_color1: &'a str,
    pub bottom_fill_color2: &'a str,
}

impl Baseline<'_> {
    /// GradientStyleCache：基線在畫布高的哪裡（0～1），漸層從畫布頂到底
    fn ratio(&self, scope: &Scope) -> f64 {
        let mult = if self.y != 0.0 {
            scope.vertical_pixel_ratio
        } else {
            1.0
        };
        (self.y * mult / scope.bitmap_height).clamp(0.0, 1.0)
    }
}

pub fn draw(ctx: &mut Canvas, scope: &Scope, d: &LineData) {
    if d.items.is_empty() {
        return;
    }
    let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    ctx.save();
    ctx.set_line_cap(LineCap::Butt);
    ctx.set_line_width(d.line_width * vpr);
    ctx.set_line_dash(dash_pattern(d.line_style, d.line_width * vpr));
    // walkLine
    let first = d.items[0];
    ctx.begin_path();
    if d.items.len() < 2 {
        let half = d.bar_width / 2.0;
        ctx.move_to((first.x - half) * hpr, first.y * vpr);
        ctx.line_to((first.x + half) * hpr, first.y * vpr);
    } else {
        ctx.move_to(first.x * hpr, first.y * vpr);
        // 換色（changeStyle）：用舊色收掉，從這點起新的一段。直線先畫到這點再換；階梯先畫橫的、換色後再畫一次橫的和直的
        let mut style = d.colors.first().copied();
        let mut style_from = 0;
        for (i, w) in d.items.windows(2).enumerate() {
            let (prev, p) = (w[0], w[1]);
            let c = d.colors.get(i + 1).copied();
            if d.steps {
                ctx.line_to(p.x * hpr, prev.y * vpr);
                if c != style {
                    finish(ctx, scope, d, style);
                    ctx.begin_path();
                    (style, style_from) = (c, i + 1);
                    ctx.line_to(p.x * hpr, prev.y * vpr);
                }
                ctx.line_to(p.x * hpr, p.y * vpr);
            } else {
                ctx.line_to(p.x * hpr, p.y * vpr);
                if c != style {
                    finish(ctx, scope, d, style);
                    ctx.begin_path();
                    ctx.move_to(p.x * hpr, p.y * vpr);
                    (style, style_from) = (c, i + 1);
                }
            }
        }
        // 最後一段只有起點就不畫（階梯線照畫）
        if style_from != d.items.len() - 1 || d.steps {
            finish(ctx, scope, d, style);
        }
        draw_point_markers(ctx, scope, d);
        ctx.restore();
        return;
    }
    finish(ctx, scope, d, d.colors.first().copied());
    draw_point_markers(ctx, scope, d);
    ctx.restore();
}

/// finishStyledArea：基線圖用上下兩色的漸層，其他用這段的顏色
fn finish(ctx: &mut Canvas, scope: &Scope, d: &LineData, style: Option<&str>) {
    if let Some(b) = d.baseline {
        let r = b.ratio(scope);
        let (t, bo) = (b.top_line_color, b.bottom_line_color);
        ctx.stroke_vertical_gradient(
            0.0,
            scope.bitmap_height,
            &[(0.0, t), (r, t), (r, bo), (1.0, bo)],
        );
    } else {
        ctx.set_stroke_style(style.unwrap_or(d.color));
        ctx.stroke();
    }
}

/// drawSeriesPointMarkers：從右往左，x 對齊像素
fn draw_point_markers(ctx: &mut Canvas, scope: &Scope, d: &LineData) {
    let hpr = scope.horizontal_pixel_ratio;
    let vpr = scope.vertical_pixel_ratio;
    if let Some(r) = d.point_markers_radius {
        let tick_width = 1f64.max(hpr.floor());
        let correction = (tick_width % 2.0) / 2.0;
        let radius = r * vpr + correction;
        ctx.begin_path();
        ctx.set_fill_style(d.color);
        for p in d.items.iter().rev() {
            let (cx, cy) = ((p.x * hpr).round() + correction, p.y * vpr);
            ctx.move_to(cx, cy);
            ctx.arc(cx, cy, radius, 0.0, std::f64::consts::TAU, false);
        }
        ctx.fill();
    }
}

/// PaneRendererArea（relativeGradient 沒搬）：線和 base 之間（線下到圖區底；invertFilledArea 時 base = 0，填到圖區頂）的漸層，
/// 漸層從畫布頂（0）到底（bitmap 高）。線另外用 `draw` 畫
/// `base` 是收邊的 media y（× pixel ratio 換點陣）
pub fn draw_area(
    ctx: &mut Canvas,
    scope: &Scope,
    d: &LineData,
    base: f64,
    top_color: &str,
    bottom_color: &str,
) {
    let stops = [(0.0, top_color), (1.0, bottom_color)];
    fill_under(ctx, scope, d, base, &stops);
}

/// PaneRendererBaselineArea：線和基線之間填色，基線上 topFill1→2、下 bottomFill1→2，在基線硬切換
pub fn draw_baseline_area(ctx: &mut Canvas, scope: &Scope, d: &LineData, b: &Baseline) {
    let r = b.ratio(scope);
    let stops = [
        (0.0, b.top_fill_color1),
        (r, b.top_fill_color2),
        (r, b.bottom_fill_color1),
        (1.0, b.bottom_fill_color2),
    ];
    fill_under(ctx, scope, d, b.y, &stops);
}

/// PaneRendererAreaBase：沿線走、再到 base（media y）收邊，用畫布頂到底的垂直漸層填
fn fill_under(ctx: &mut Canvas, scope: &Scope, d: &LineData, base: f64, stops: &[(f64, &str)]) {
    if d.items.is_empty() {
        return;
    }
    let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    let base = base * vpr;
    let first = d.items[0];
    let (x0, x1) = if d.items.len() < 2 {
        (first.x - d.bar_width / 2.0, first.x + d.bar_width / 2.0)
    } else {
        (first.x, d.items[d.items.len() - 1].x)
    };
    ctx.begin_path();
    if d.items.len() < 2 {
        ctx.move_to(x0 * hpr, first.y * vpr);
        ctx.line_to(x1 * hpr, first.y * vpr);
    } else {
        ctx.move_to(first.x * hpr, first.y * vpr);
        for p in &d.items[1..] {
            ctx.line_to(p.x * hpr, p.y * vpr);
        }
    }
    // finishStyledArea
    ctx.line_to(x1 * hpr, base);
    ctx.line_to(x0 * hpr, base);
    ctx.close_path();
    ctx.fill_vertical_gradient(0.0, scope.bitmap_height, stops);
}
