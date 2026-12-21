//! src/renderers/horizontal-line-renderer.ts

use super::{Canvas, LineCap, LineStyle, Scope};
use crate::helpers::js::round;

pub struct HorizontalLineData<'a> {
    pub y: f64,
    pub color: &'a str,
    pub line_width: f64,
    pub line_style: LineStyle,
}

pub fn draw(ctx: &mut Canvas, scope: &Scope, data: &HorizontalLineData) {
    let y = round(data.y * scope.vertical_pixel_ratio);
    if y < 0.0 || y > scope.bitmap_height {
        return;
    }
    ctx.save();
    ctx.set_line_cap(LineCap::Butt);
    ctx.set_stroke_style(data.color);
    ctx.set_line_width((data.line_width * scope.horizontal_pixel_ratio).floor());
    ctx.set_line_style(data.line_style);
    ctx.draw_horizontal_line(y, 0.0, scope.bitmap_width);
    ctx.restore();
}
