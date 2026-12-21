//! src/renderers/candlesticks-renderer.ts、optimal-bar-width.ts

use super::{Canvas, Scope};

#[derive(Clone, Debug)]
pub struct CandlestickItem {
    pub x: f64,
    pub open_y: f64,
    pub high_y: f64,
    pub low_y: f64,
    pub close_y: f64,
    pub bar_color: String,
    pub border_color: String,
    pub wick_color: String,
}

pub struct CandlesticksData<'a> {
    pub bars: &'a [CandlestickItem],
    pub bar_spacing: f64,
    pub wick_visible: bool,
    pub border_visible: bool,
}

const BAR_BORDER_WIDTH: f64 = 1.0;

pub fn optimal_bar_width(bar_spacing: f64, pixel_ratio: f64) -> f64 {
    (bar_spacing * 0.3 * pixel_ratio).floor()
}

pub fn optimal_candlestick_width(bar_spacing: f64, pixel_ratio: f64) -> f64 {
    if (2.5..=4.0).contains(&bar_spacing) {
        return (3.0 * pixel_ratio).floor();
    }
    let coeff = 1.0 - 0.2 * (bar_spacing.max(4.0) - 4.0).atan() / (std::f64::consts::PI * 0.5);
    let res = (bar_spacing * coeff * pixel_ratio).floor();
    let scaled = (bar_spacing * pixel_ratio).floor();
    pixel_ratio.floor().max(res.min(scaled))
}

fn border_width(bar_width: f64, pr: f64) -> f64 {
    let mut bw = (BAR_BORDER_WIDTH * pr).floor();
    if bar_width <= 2.0 * bw {
        bw = ((bar_width - 1.0) * 0.5).floor();
    }
    let res = pr.floor().max(bw);
    if bar_width <= res * 2.0 {
        return pr.floor().max((BAR_BORDER_WIDTH * pr).floor());
    }
    res
}

/// `bars` 只放可見範圍內的 K 棒（visibleRange 已經切好）。
pub fn draw(ctx: &mut Canvas, scope: &Scope, data: &CandlesticksData) {
    if data.bars.is_empty() {
        return;
    }
    let hpr = scope.horizontal_pixel_ratio;
    let mut bar_width = optimal_candlestick_width(data.bar_spacing, hpr);
    if bar_width >= 2.0 {
        let wick_width = hpr.floor();
        if wick_width % 2.0 != bar_width % 2.0 {
            bar_width -= 1.0;
        }
    }
    if data.wick_visible {
        draw_wicks(ctx, scope, data, bar_width);
    }
    if data.border_visible {
        draw_border(ctx, scope, data, bar_width);
    }
    let bw = border_width(bar_width, hpr);
    if !data.border_visible || bar_width > bw * 2.0 {
        draw_candles(ctx, scope, data, bar_width);
    }
}

use crate::helpers::js::round;

fn draw_wicks(ctx: &mut Canvas, scope: &Scope, data: &CandlesticksData, bar_width: f64) {
    let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    let mut prev_color = "";
    let mut wick_width = hpr.floor().min((data.bar_spacing * hpr).floor());
    wick_width = hpr.floor().max(wick_width.min(bar_width));
    let wick_offset = (wick_width * 0.5).floor();
    let mut prev_edge: Option<f64> = None;
    for bar in data.bars {
        if bar.wick_color != prev_color {
            ctx.set_fill_style(&bar.wick_color);
            prev_color = &bar.wick_color;
        }
        let top = round(bar.open_y.min(bar.close_y) * vpr);
        let bottom = round(bar.open_y.max(bar.close_y) * vpr);
        let high = round(bar.high_y * vpr);
        let low = round(bar.low_y * vpr);
        let scaled_x = round(hpr * bar.x);
        let mut left = scaled_x - wick_offset;
        let right = left + wick_width - 1.0;
        if let Some(pe) = prev_edge {
            left = (pe + 1.0).max(left);
            left = left.min(right);
        }
        let width = right - left + 1.0;
        ctx.fill_rect(left, high, width, top - high);
        ctx.fill_rect(left, bottom + 1.0, width, low - bottom);
        prev_edge = Some(right);
    }
}

fn draw_border(ctx: &mut Canvas, scope: &Scope, data: &CandlesticksData, bar_width: f64) {
    let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    let mut prev_color = "";
    let bw = border_width(bar_width, hpr);
    let mut prev_edge: Option<f64> = None;
    for bar in data.bars {
        if bar.border_color != prev_color {
            ctx.set_fill_style(&bar.border_color);
            prev_color = &bar.border_color;
        }
        let mut left = round(bar.x * hpr) - (bar_width * 0.5).floor();
        let right = left + bar_width - 1.0;
        let top = round(bar.open_y.min(bar.close_y) * vpr);
        let bottom = round(bar.open_y.max(bar.close_y) * vpr);
        if let Some(pe) = prev_edge {
            left = (pe + 1.0).max(left);
            left = left.min(right);
        }
        if data.bar_spacing * hpr > 2.0 * bw {
            ctx.fill_rect_inner_border(left, top, right - left + 1.0, bottom - top + 1.0, bw);
        } else {
            ctx.fill_rect(left, top, right - left + 1.0, bottom - top + 1.0);
        }
        prev_edge = Some(right);
    }
}

fn draw_candles(ctx: &mut Canvas, scope: &Scope, data: &CandlesticksData, bar_width: f64) {
    let (hpr, vpr) = (scope.horizontal_pixel_ratio, scope.vertical_pixel_ratio);
    let mut prev_color = "";
    let bw = border_width(bar_width, hpr);
    for bar in data.bars {
        let mut top = round(bar.open_y.min(bar.close_y) * vpr);
        let mut bottom = round(bar.open_y.max(bar.close_y) * vpr);
        let mut left = round(bar.x * hpr) - (bar_width * 0.5).floor();
        let mut right = left + bar_width - 1.0;
        if bar.bar_color != prev_color {
            ctx.set_fill_style(&bar.bar_color);
            prev_color = &bar.bar_color;
        }
        if data.border_visible {
            left += bw;
            top += bw;
            right -= bw;
            bottom -= bw;
        }
        if top > bottom {
            continue;
        }
        ctx.fill_rect(left, top, right - left + 1.0, bottom - top + 1.0);
    }
}
