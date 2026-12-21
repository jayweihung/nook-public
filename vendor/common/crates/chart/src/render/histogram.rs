//! src/renderers/histogram-renderer.ts

use super::{Canvas, Scope};
use crate::helpers::js::round;

const SHOW_SPACING_MINIMAL_BAR_WIDTH: f64 = 1.0;
const ALIGN_TO_MINIMAL_WIDTH_LIMIT: f64 = 4.0;

#[derive(Clone, Debug)]
pub struct HistogramItem {
    /// 時間點索引
    pub time: i64,
    pub x: f64,
    pub y: f64,
    pub color: String,
}

pub struct HistogramData<'a> {
    /// 只放可見範圍（含左右各多一根）
    pub items: &'a [HistogramItem],
    pub bar_spacing: f64,
    pub histogram_base: f64,
}

struct Column {
    left: f64,
    right: f64,
    rounded_center: f64,
    center: f64,
    time: i64,
}

fn columns(data: &HistogramData, pr: f64) -> Vec<Column> {
    let spacing = if (data.bar_spacing * pr).ceil() <= SHOW_SPACING_MINIMAL_BAR_WIDTH {
        0.0
    } else {
        1f64.max(pr.floor())
    };
    let column_width = round(data.bar_spacing * pr) - spacing;
    let mut cols: Vec<Column> = data
        .items
        .iter()
        .map(|item| {
            let x = round(item.x * pr);
            let (left, right) = if column_width % 2.0 != 0.0 {
                let half = (column_width - 1.0) / 2.0;
                (x - half, x + half)
            } else {
                let half = column_width / 2.0;
                (x - half, x + half - 1.0)
            };
            Column {
                left,
                right,
                rounded_center: x,
                center: item.x * pr,
                time: item.time,
            }
        })
        .collect();
    for i in 1..cols.len() {
        if cols[i].time != cols[i - 1].time + 1 {
            continue;
        }
        if cols[i].left - cols[i - 1].right != spacing + 1.0 {
            if cols[i - 1].rounded_center > cols[i - 1].center {
                cols[i - 1].right = cols[i].left - spacing - 1.0;
            } else {
                cols[i].left = cols[i - 1].right + spacing + 1.0;
            }
        }
    }
    let mut min_width = (data.bar_spacing * pr).ceil();
    for c in cols.iter_mut() {
        if c.right < c.left {
            c.right = c.left;
        }
        min_width = min_width.min(c.right - c.left + 1.0);
    }
    if spacing > 0.0 && min_width < ALIGN_TO_MINIMAL_WIDTH_LIMIT {
        for c in cols.iter_mut() {
            if c.right - c.left + 1.0 > min_width {
                if c.rounded_center > c.center {
                    c.right -= 1.0;
                } else {
                    c.left += 1.0;
                }
            }
        }
    }
    cols
}

pub fn draw(ctx: &mut Canvas, scope: &Scope, data: &HistogramData) {
    if data.items.is_empty() {
        return;
    }
    let cols = columns(data, scope.horizontal_pixel_ratio);
    let vpr = scope.vertical_pixel_ratio;
    let tick_width = 1f64.max(vpr.floor());
    let base = round(data.histogram_base * vpr);
    let top_base = base - (tick_width / 2.0).floor();
    let bottom_base = top_base + tick_width;
    for (item, c) in data.items.iter().zip(&cols) {
        let y = round(item.y * vpr);
        ctx.set_fill_style(&item.color);
        let (top, bottom) = if y <= top_base {
            (y, bottom_base)
        } else {
            (top_base, y - (tick_width / 2.0).floor() + tick_width)
        };
        ctx.fill_rect(c.left, top, c.right - c.left + 1.0, bottom - top);
    }
}
