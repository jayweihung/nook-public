//! src/model/price-tick-mark-builder.ts

use super::price_scale::{PriceMark, PriceScale, PriceScaleMode};
use super::price_scale_conversions::convert_price_range_from_log;
use super::price_tick_span_calculator::PriceTickSpanCalculator;

fn tick_mark_height(ps: &PriceScale) -> f64 {
    (ps.font_size() * ps.options().tick_mark_density).ceil()
}

pub fn tick_span(ps: &PriceScale, high: f64, low: f64) -> f64 {
    tick_span_h(ps, high, low, tick_mark_height(ps))
}

fn tick_span_h(ps: &PriceScale, high: f64, low: f64, mark_h: f64) -> f64 {
    assert!(high >= low, "high < low");
    let max_tick_span = (high - low) * mark_h / ps.height();
    let base = ps.mark_base();
    [[2.0, 2.5, 2.0], [2.0, 2.0, 2.5], [2.5, 2.0, 2.0]]
        .into_iter()
        .map(|d| PriceTickSpanCalculator::new(base, d).tick_span(high, low, max_tick_span))
        .fold(f64::INFINITY, f64::min)
}

pub fn build(ps: &PriceScale) -> Vec<PriceMark> {
    if ps.first_value().is_none() {
        return Vec::new();
    }
    let scale_height = ps.height();
    let bottom = ps.coordinate_to_logical(scale_height - 1.0);
    let top = ps.coordinate_to_logical(0.0);
    let extra = if ps.options().entire_text_only {
        ps.font_size() / 2.0
    } else {
        0.0
    };
    // App 副圖上緣留給資訊列（set_min_top_px）：那裡沒有資料，離緣不到一個字高的刻度不標，
    // 不然會貼住上一塊最下面的刻度字；放在這裡排，少掉的 min_tick_marks 會補
    // 字的上半截也不進資訊列那一行（手機的資訊列一路寫到價格軸上，月營收那格的 500 撞字，12/18）
    let min_coord = if ps.min_top_px() > 0.0 {
        extra
            .max(ps.font_size())
            .max(ps.min_top_px() + ps.font_size() / 2.0)
    } else {
        extra
    };
    let max_coord = scale_height - 1.0 - extra;
    let high = bottom.max(top);
    let low = bottom.min(top);
    if high == low {
        return Vec::new();
    }
    let mut mark_h = tick_mark_height(ps);
    let mut span = tick_span_h(ps, high, low, mark_h);
    let mut marks = update_marks(ps, span, high, low, min_coord, max_coord, mark_h);
    while marks.len() < ps.options().min_tick_marks && mark_h > ps.font_size() * 1.2 {
        mark_h = (mark_h * 0.8).max(ps.font_size() * 1.2);
        span = tick_span_h(ps, high, low, mark_h);
        marks = update_marks(ps, span, high, low, min_coord, max_coord, mark_h);
    }
    if ps.has_visible_edge_marks() && should_apply_edge_marks(ps, span, low, high) {
        let padding = ps.edge_marks_padding();
        apply_edge_marks(
            ps,
            &mut marks,
            span,
            min_coord,
            max_coord,
            padding,
            padding * 2.0,
        );
    }
    if ps.options().no_negative_marks && ps.options().mode == PriceScaleMode::Normal {
        marks.retain(|m| m.logical >= 0.0);
    }
    if ps.options().no_bottom_margin_marks {
        let limit = scale_height * (1.0 - ps.options().scale_margins_bottom);
        marks.retain(|m| m.coord <= limit);
    }
    let logicals: Vec<f64> = marks.iter().map(|m| m.logical).collect();
    for (m, l) in marks.iter_mut().zip(ps.format_logical_tickmarks(&logicals)) {
        m.label = l;
    }
    marks
}

fn update_marks(
    ps: &PriceScale,
    mut span: f64,
    high: f64,
    low: f64,
    min_coord: f64,
    max_coord: f64,
    mark_h: f64,
) -> Vec<PriceMark> {
    let mut marks = Vec::new();
    let mut m = high % span;
    if m < 0.0 {
        m += span;
    }
    let sign = if high >= low { 1.0 } else { -1.0 };
    let mut prev: Option<f64> = None;
    let mut logical = high - m;
    while logical > low {
        let coord = ps.logical_to_coordinate(logical);
        let skip = prev.is_some_and(|p| (coord - p).abs() < mark_h)
            || coord < min_coord
            || coord > max_coord;
        if !skip {
            marks.push(PriceMark {
                coord,
                label: String::new(),
                logical,
            });
            prev = Some(coord);
            if ps.is_log() {
                span = tick_span_h(ps, logical * sign, low, mark_h);
            }
        }
        logical -= span;
    }
    marks
}

fn apply_edge_marks(
    ps: &PriceScale,
    marks: &mut Vec<PriceMark>,
    span: f64,
    min_coord: f64,
    max_coord: f64,
    min_padding: f64,
    max_padding: f64,
) {
    let top = boundary_mark(ps, min_coord, min_padding, max_padding);
    let bottom = boundary_mark(ps, max_coord, -max_padding, -min_padding);
    let span_px = ps.logical_to_coordinate(0.0) - ps.logical_to_coordinate(span);
    if !marks.is_empty() && marks[0].coord - top.coord < span_px / 2.0 {
        marks.remove(0);
    }
    if !marks.is_empty() && bottom.coord - marks[marks.len() - 1].coord < span_px / 2.0 {
        marks.pop();
    }
    marks.insert(0, top);
    marks.push(bottom);
}

fn boundary_mark(ps: &PriceScale, coord: f64, min_padding: f64, max_padding: f64) -> PriceMark {
    let avg = (min_padding + max_padding) / 2.0;
    let v1 = ps.coordinate_to_logical(coord + min_padding);
    let v2 = ps.coordinate_to_logical(coord + max_padding);
    let value_span = tick_span(ps, v1.max(v2), v1.min(v2)).max(0.1);
    let value = ps.coordinate_to_logical(coord + avg);
    let rounded = value - (value % value_span);
    PriceMark {
        coord: ps.logical_to_coordinate(rounded),
        label: ps.format_logical(rounded),
        logical: rounded,
    }
}

fn should_apply_edge_marks(ps: &PriceScale, span: f64, low: f64, high: f64) -> bool {
    let mut r = ps.price_range().expect("price range");
    if ps.is_log() {
        r = convert_price_range_from_log(&r, &ps.log_formula());
    }
    r.min_value() - low < span && high - r.max_value() < span
}
