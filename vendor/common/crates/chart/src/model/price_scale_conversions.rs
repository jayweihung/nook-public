//! src/model/price-scale-conversions.ts

use super::price_range::PriceRange;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogFormula {
    pub logical_offset: f64,
    pub coord_offset: f64,
}

pub const DEF_LOG_FORMULA: LogFormula = LogFormula {
    logical_offset: 4.0,
    coord_offset: 0.0001,
};

pub fn from_percent(mut value: f64, base: f64) -> f64 {
    if base < 0.0 {
        value = -value;
    }
    (value / 100.0) * base + base
}

pub fn to_percent(value: f64, base: f64) -> f64 {
    let r = 100.0 * (value - base) / base;
    if base < 0.0 {
        -r
    } else {
        r
    }
}

pub fn to_percent_range(r: &PriceRange, base: f64) -> PriceRange {
    PriceRange::new(
        to_percent(r.min_value(), base),
        to_percent(r.max_value(), base),
    )
}

pub fn from_indexed_to_100(mut value: f64, base: f64) -> f64 {
    value -= 100.0;
    if base < 0.0 {
        value = -value;
    }
    (value / 100.0) * base + base
}

pub fn to_indexed_to_100(value: f64, base: f64) -> f64 {
    let r = 100.0 * (value - base) / base + 100.0;
    if base < 0.0 {
        -r
    } else {
        r
    }
}

pub fn to_indexed_to_100_range(r: &PriceRange, base: f64) -> PriceRange {
    PriceRange::new(
        to_indexed_to_100(r.min_value(), base),
        to_indexed_to_100(r.max_value(), base),
    )
}

pub fn to_log(price: f64, f: &LogFormula) -> f64 {
    let m = price.abs();
    if m < 1e-15 {
        return 0.0;
    }
    let res = (m + f.coord_offset).log10() + f.logical_offset;
    if price < 0.0 {
        -res
    } else {
        res
    }
}

pub fn from_log(logical: f64, f: &LogFormula) -> f64 {
    let m = logical.abs();
    if m < 1e-15 {
        return 0.0;
    }
    let res = 10f64.powf(m - f.logical_offset) - f.coord_offset;
    if logical < 0.0 {
        -res
    } else {
        res
    }
}

pub fn convert_price_range_to_log(r: &PriceRange, f: &LogFormula) -> PriceRange {
    PriceRange::new(to_log(r.min_value(), f), to_log(r.max_value(), f))
}

pub fn can_convert_price_range_from_log(r: Option<&PriceRange>, f: &LogFormula) -> bool {
    r.is_some_and(|r| {
        from_log(r.min_value(), f).is_finite() && from_log(r.max_value(), f).is_finite()
    })
}

pub fn convert_price_range_from_log(r: &PriceRange, f: &LogFormula) -> PriceRange {
    PriceRange::new(from_log(r.min_value(), f), from_log(r.max_value(), f))
}

pub fn log_formula_for_price_range(r: Option<&PriceRange>) -> LogFormula {
    let Some(r) = r else { return DEF_LOG_FORMULA };
    let diff = (r.max_value() - r.min_value()).abs();
    if diff >= 1.0 || diff < 1e-15 {
        return DEF_LOG_FORMULA;
    }
    let digits = diff.log10().abs().ceil();
    let logical_offset = DEF_LOG_FORMULA.logical_offset + digits;
    LogFormula {
        logical_offset,
        coord_offset: 1.0 / 10f64.powf(logical_offset),
    }
}
