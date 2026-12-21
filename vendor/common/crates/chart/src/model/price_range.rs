//! src/model/price-range-impl.ts

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PriceRange {
    min: f64,
    max: f64,
}

fn finite_or(method: fn(f64, f64) -> f64, a: f64, b: f64, fallback: f64) -> f64 {
    match (a.is_finite(), b.is_finite()) {
        (true, true) => method(a, b),
        (false, false) => fallback,
        (true, false) => a,
        (false, true) => b,
    }
}

/// JS Math.min/Math.max（有 NaN 就回 NaN）。
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

impl PriceRange {
    pub fn new(min: f64, max: f64) -> Self {
        Self { min, max }
    }
    pub fn min_value(&self) -> f64 {
        self.min
    }
    pub fn max_value(&self) -> f64 {
        self.max
    }
    pub fn length(&self) -> f64 {
        self.max - self.min
    }
    pub fn is_empty(&self) -> bool {
        self.max == self.min || self.max.is_nan() || self.min.is_nan()
    }
    pub fn merge(&self, other: &PriceRange) -> PriceRange {
        PriceRange::new(
            finite_or(js_min, self.min, other.min, f64::NEG_INFINITY),
            finite_or(js_max, self.max, other.max, f64::INFINITY),
        )
    }
    pub fn scale_around_center(&mut self, coeff: f64) {
        if coeff.is_nan() {
            return;
        }
        let delta = self.max - self.min;
        if delta == 0.0 {
            return;
        }
        let center = (self.max + self.min) * 0.5;
        let max_delta = (self.max - center) * coeff;
        let min_delta = (self.min - center) * coeff;
        self.max = center + max_delta;
        self.min = center + min_delta;
    }
    pub fn shift(&mut self, delta: f64) {
        if delta.is_nan() {
            return;
        }
        self.max += delta;
        self.min += delta;
    }
}
