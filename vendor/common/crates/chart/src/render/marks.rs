//! src/renderers/marks-renderer.ts（十字線在線上的圓點）

use super::{Canvas, Scope};
use crate::helpers::js::round;

pub struct MarkData<'a> {
    pub x: f64,
    pub y: f64,
    pub line_color: &'a str,
    pub back_color: &'a str,
    pub radius: f64,
    pub line_width: f64,
}

pub fn draw(ctx: &mut Canvas, scope: &Scope, d: &MarkData) {
    let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    let tick_width = 1f64.max(hpr.floor());
    let correction = (tick_width % 2.0) / 2.0;
    let one = |ctx: &mut Canvas, radius_media: f64| {
        ctx.begin_path();
        let cx = round(d.x * hpr) + correction;
        let cy = d.y * vpr;
        ctx.move_to(cx, cy);
        ctx.arc(
            cx,
            cy,
            radius_media * vpr + correction,
            0.0,
            std::f64::consts::PI * 2.0,
            false,
        );
        ctx.fill();
    };
    ctx.save();
    if d.line_width > 0.0 {
        ctx.set_fill_style(d.back_color);
        one(ctx, d.radius + d.line_width);
    }
    ctx.set_fill_style(d.line_color);
    one(ctx, d.radius);
    ctx.restore();
}
