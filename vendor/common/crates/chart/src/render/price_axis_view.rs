//! src/renderers/price-axis-view-renderer.ts（價格軸上的標籤：最新價、十字線價格）

use super::text::{measure_text, y_mid_correction, TextMeasurer};
use super::{Canvas, Scope, TextAlign, TextBaseline};
use crate::helpers::js::round;

/// PriceAxisViewRendererOptions
#[derive(Clone, Debug)]
pub struct RendererOptions {
    pub border_size: f64,
    pub tick_length: f64,
    pub font_size: f64,
    pub font: String,
    pub color: String,
    pub pane_background_color: String,
    pub padding_top: f64,
    pub padding_bottom: f64,
    pub padding_inner: f64,
    pub padding_outer: f64,
}

impl RendererOptions {
    /// PriceAxisRendererOptionsProvider.options
    pub fn new(font_size: f64, font_family: &str, text_color: &str, pane_background: &str) -> Self {
        let tick_length = 5.0;
        let padding_top = 2.5 / 12.0 * font_size;
        Self {
            border_size: 1.0,
            tick_length,
            font_size,
            font: super::text::make_font(font_size, font_family, None),
            color: text_color.into(),
            pane_background_color: pane_background.into(),
            padding_top,
            padding_bottom: padding_top,
            padding_inner: font_size / 12.0 * tick_length,
            padding_outer: font_size / 12.0 * tick_length,
        }
    }
}

/// PriceAxisViewRendererData＋CommonData
#[derive(Clone, Debug)]
pub struct LabelData {
    pub text: String,
    pub visible: bool,
    pub tick_visible: bool,
    pub move_text_to_invisible_tick: bool,
    pub color: String,
    pub border_visible: bool,
    pub separator_visible: bool,
    pub background: String,
    pub coordinate: f64,
    pub render_coordinate: Option<f64>,
    pub fixed_coordinate: Option<f64>,
    /// 十字線標籤額外的上下留白（2/12 字級）
    pub additional_padding_top: f64,
    pub additional_padding_bottom: f64,
}

impl LabelData {
    pub fn height(&self, o: &RendererOptions) -> f64 {
        if !self.visible {
            return 0.0;
        }
        o.font_size + o.padding_top + o.padding_bottom
    }
    pub fn render_coord(&self) -> f64 {
        self.fixed_coordinate
            .or(self.render_coordinate)
            .unwrap_or(self.coordinate)
    }
}

pub fn draw(
    ctx: &mut Canvas,
    scope: &Scope,
    media_width: f64,
    o: &RendererOptions,
    m: &dyn TextMeasurer,
    d: &LabelData,
    align: TextAlign,
) {
    if !d.visible || d.text.is_empty() {
        return;
    }
    let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    ctx.set_font(&o.font);
    let tick_size = if d.tick_visible || !d.move_text_to_invisible_tick {
        o.tick_length
    } else {
        0.0
    };
    let horz_border = if d.separator_visible {
        o.border_size
    } else {
        0.0
    };
    let text_mid_correction = y_mid_correction(m, &d.text, &o.font);
    let text_width = measure_text(m, &d.text, &o.font).ceil();
    let padding_top = o.padding_top + d.additional_padding_top;
    let padding_bottom = o.padding_bottom + d.additional_padding_bottom;
    let total_height = o.font_size + padding_top + padding_bottom;
    let total_width = o.border_size + o.padding_inner + o.padding_outer + text_width + tick_size;
    let tick_height_b = 1f64.max(vpr.floor());
    let mut total_height_b = round(total_height * vpr);
    if total_height_b % 2.0 != tick_height_b % 2.0 {
        total_height_b += 1.0;
    }
    let horz_border_b = if horz_border > 0.0 {
        1f64.max((horz_border * hpr).floor())
    } else {
        0.0
    };
    let total_width_b = round(total_width * hpr);
    let tick_size_b = round(tick_size * hpr);
    let y_mid = d.render_coord();
    let y_mid_b = round(y_mid * vpr) - (vpr * 0.5).floor();
    let y_top_b = (y_mid_b + tick_height_b / 2.0 - total_height_b / 2.0).floor();
    let y_bottom_b = y_top_b + total_height_b;
    let align_right = align == TextAlign::Right;
    let x_inside = if align_right {
        media_width - horz_border
    } else {
        horz_border
    };
    let x_inside_b = if align_right {
        scope.bitmap_width - horz_border_b
    } else {
        horz_border_b
    };
    let (x_outside_b, x_tick_b, x_text) = if align_right {
        (
            x_inside_b - total_width_b,
            x_inside_b - tick_size_b,
            x_inside - tick_size - o.padding_inner - horz_border,
        )
    } else {
        (
            x_inside_b + total_width_b,
            x_inside_b + tick_size_b,
            x_inside + tick_size + o.padding_inner,
        )
    };
    let radius = 2.0 * hpr;

    ctx.save();
    if align_right {
        ctx.draw_round_rect_with_border(
            x_outside_b,
            y_top_b,
            total_width_b,
            total_height_b,
            &d.background,
            horz_border_b,
            [radius, 0.0, 0.0, radius],
            &d.background,
        );
    } else {
        ctx.draw_round_rect_with_border(
            x_inside_b,
            y_top_b,
            total_width_b,
            total_height_b,
            &d.background,
            horz_border_b,
            [0.0, radius, radius, 0.0],
            &d.background,
        );
    }
    if d.tick_visible {
        ctx.set_fill_style(&d.color);
        ctx.fill_rect(x_inside_b, y_mid_b, x_tick_b - x_inside_b, tick_height_b);
    }
    if d.border_visible {
        ctx.set_fill_style(&o.pane_background_color);
        ctx.fill_rect(
            if align_right {
                scope.bitmap_width - horz_border_b
            } else {
                0.0
            },
            y_top_b,
            horz_border_b,
            y_bottom_b - y_top_b,
        );
    }
    ctx.restore();

    // useMediaCoordinateSpace：scale(pixel ratio) 後用 CSS 像素座標
    ctx.save();
    ctx.scale(hpr, vpr);
    ctx.set_font(&o.font);
    ctx.set_text_align(if align_right {
        TextAlign::Right
    } else {
        TextAlign::Left
    });
    ctx.set_text_baseline(TextBaseline::Middle);
    ctx.set_fill_style(&d.color);
    ctx.fill_text(
        &d.text,
        x_text,
        (y_top_b / vpr + y_bottom_b / vpr) / 2.0 + text_mid_correction,
    );
    ctx.restore();
}
