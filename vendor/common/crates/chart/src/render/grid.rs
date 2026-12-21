//! src/renderers/grid-renderer.ts

use super::{Canvas, LineStyle, Scope};
use crate::helpers::js::round;

pub struct GridData<'a> {
    pub vert_lines_visible: bool,
    pub vert_lines_color: &'a str,
    pub vert_line_style: LineStyle,
    pub time_marks: &'a [f64],
    pub horz_lines_visible: bool,
    pub horz_lines_color: &'a str,
    pub horz_line_style: LineStyle,
    pub price_marks: &'a [f64],
}

pub fn draw(ctx: &mut Canvas, scope: &Scope, data: &GridData) {
    let lw = 1f64.max(scope.horizontal_pixel_ratio.floor());
    ctx.set_line_width(lw);
    ctx.stroke_in_pixel(|ctx| {
        if data.vert_lines_visible {
            ctx.set_stroke_style(data.vert_lines_color);
            ctx.set_line_style(data.vert_line_style);
            ctx.begin_path();
            for c in data.time_marks {
                let x = round(c * scope.horizontal_pixel_ratio);
                ctx.move_to(x, -lw);
                ctx.line_to(x, scope.bitmap_height + lw);
            }
            ctx.stroke();
        }
        if data.horz_lines_visible {
            ctx.set_stroke_style(data.horz_lines_color);
            ctx.set_line_style(data.horz_line_style);
            ctx.begin_path();
            for c in data.price_marks {
                let y = round(c * scope.vertical_pixel_ratio);
                ctx.move_to(-lw, y);
                ctx.line_to(scope.bitmap_width + lw, y);
            }
            ctx.stroke();
        }
    });
}
