//! plugins/series-markers（createSeriesMarkers）：K 棒上下的箭頭、圓點、方塊和字。
//! 尺寸（utils.ts）、畫法（renderer.ts、series-markers-*.ts）。

use super::text::measure_text;
use super::text::TextMeasurer;
use super::{Canvas, Scope};
use crate::helpers::js::round;
use crate::helpers::mathex::{ceiled_even, ceiled_odd};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerShape {
    Circle,
    Square,
    ArrowUp,
    ArrowDown,
}

fn size(bar_spacing: f64, coeff: f64) -> f64 {
    ceiled_odd(bar_spacing.clamp(12.0, 30.0) * coeff)
}

/// shapeSize：形狀實際畫的大小
pub fn shape_size(shape: MarkerShape, original: f64) -> f64 {
    let coeff = match shape {
        MarkerShape::Circle => 0.8,
        MarkerShape::Square => 0.7,
        _ => 1.0,
    };
    ceiled_odd(original.max(12.0) * coeff)
}

/// calculateShapeHeight
pub fn shape_height(bar_spacing: f64) -> f64 {
    ceiled_even(size(bar_spacing, 1.0))
}

/// shapeMargin
pub fn shape_margin(bar_spacing: f64) -> f64 {
    size(bar_spacing, 0.1).max(3.0)
}

/// 算好位置的標記（SeriesMarkerRendererDataItem）；x、y、text_y 是 CSS 像素
#[derive(Clone, Debug)]
pub struct Item {
    pub x: f64,
    pub y: f64,
    pub size: f64,
    pub shape: MarkerShape,
    pub color: String,
    pub text: Option<(String, f64)>,
    /// 字的中心離 x 多遠（App 的 marker_text_spread 把靠邊的字往內推；lightweight-charts 一律 0）
    pub text_dx: f64,
}

/// SeriesMarkersRenderer._drawImpl
/// `text_bg`：(底色, 字級)，有給就在字底下先塗圓角底（App 用，lightweight-charts 沒有）
pub fn draw(
    ctx: &mut Canvas,
    scope: &Scope,
    font: &str,
    m: &dyn TextMeasurer,
    items: &[Item],
    text_bg: Option<(&str, f64)>,
) {
    let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    ctx.set_text_baseline(super::TextBaseline::Middle);
    ctx.set_font(font);
    for it in items {
        ctx.set_fill_style(&it.color);
        if let Some((text, ty)) = &it.text {
            let w = measure_text(m, text, font);
            ctx.save();
            ctx.scale(hpr, vpr);
            if let Some((bg, size)) = text_bg {
                ctx.set_fill_style(bg);
                ctx.begin_path();
                ctx.round_rect(
                    it.x + it.text_dx - w / 2.0 - 3.0,
                    ty - size / 2.0 - 2.0,
                    w + 6.0,
                    size + 4.0,
                    [3.0; 4],
                );
                ctx.fill();
                ctx.set_fill_style(&it.color);
            }
            ctx.fill_text(text, it.x + it.text_dx - w / 2.0, *ty);
            ctx.restore();
        }
        if it.size == 0.0 {
            continue;
        }
        let tick = 1f64.max(hpr.floor());
        let x = round(it.x * hpr) + (tick % 2.0) / 2.0;
        let y = it.y * vpr;
        match it.shape {
            MarkerShape::ArrowUp | MarkerShape::ArrowDown => {
                let up = it.shape == MarkerShape::ArrowUp;
                let half = (shape_size(MarkerShape::ArrowUp, it.size) - 1.0) / 2.0 * hpr;
                let half_base = (ceiled_odd(it.size / 2.0) - 1.0) / 2.0 * hpr;
                let tip = if up { y - half } else { y + half };
                let tail = if up { y + half } else { y - half };
                ctx.begin_path();
                ctx.move_to(x - half, y);
                ctx.line_to(x, tip);
                ctx.line_to(x + half, y);
                ctx.line_to(x + half_base, y);
                ctx.line_to(x + half_base, tail);
                ctx.line_to(x - half_base, tail);
                ctx.line_to(x - half_base, y);
                ctx.fill();
            }
            MarkerShape::Circle => {
                let half = (shape_size(MarkerShape::Circle, it.size) - 1.0) / 2.0;
                ctx.begin_path();
                ctx.arc(x, y, half * hpr, 0.0, 2.0 * std::f64::consts::PI, false);
                ctx.fill();
            }
            MarkerShape::Square => {
                let s = shape_size(MarkerShape::Square, it.size);
                let half = (s - 1.0) * hpr / 2.0;
                ctx.fill_rect(x - half, y - half, s * hpr, s * hpr);
            }
        }
    }
}
