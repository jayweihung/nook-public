//! src/model/price-tick-span-calculator.ts

use crate::helpers::mathex::{equal, greater_or_equal, is_base_decimal};

const TICK_SPAN_EPSILON: f64 = 1e-14;

pub struct PriceTickSpanCalculator {
    base: f64,
    integral_dividers: [f64; 3],
    fractional_dividers: Vec<f64>,
}

impl PriceTickSpanCalculator {
    pub fn new(base: f64, integral_dividers: [f64; 3]) -> Self {
        let fractional_dividers = if is_base_decimal(base) {
            vec![2.0, 2.5, 2.0]
        } else {
            let mut d = Vec::new();
            let mut rest = base;
            while rest != 1.0 {
                if rest % 2.0 == 0.0 {
                    d.push(2.0);
                    rest /= 2.0;
                } else if rest % 5.0 == 0.0 {
                    d.extend([2.0, 2.5]);
                    rest /= 5.0;
                } else {
                    panic!("unexpected base");
                }
                assert!(d.len() <= 100, "something wrong with base");
            }
            d
        };
        Self {
            base,
            integral_dividers,
            fractional_dividers,
        }
    }

    pub fn tick_span(&self, high: f64, low: f64, max_tick_span: f64) -> f64 {
        let min_movement = if self.base == 0.0 {
            0.0
        } else {
            1.0 / self.base
        };
        let mut span = 10f64.powf(0f64.max((high - low).log10().ceil()));
        let mut index = 0;
        let mut c = self.integral_dividers[0];
        loop {
            let larger_min_movement = greater_or_equal(span, min_movement, TICK_SPAN_EPSILON)
                && span > min_movement + TICK_SPAN_EPSILON;
            let larger_max_tick_span = greater_or_equal(span, max_tick_span * c, TICK_SPAN_EPSILON);
            let larger_1 = greater_or_equal(span, 1.0, TICK_SPAN_EPSILON);
            if !(larger_min_movement && larger_max_tick_span && larger_1) {
                break;
            }
            span /= c;
            index += 1;
            c = self.integral_dividers[index % 3];
        }
        if span <= min_movement + TICK_SPAN_EPSILON {
            span = min_movement;
        }
        span = span.max(1.0);
        if !self.fractional_dividers.is_empty() && equal(span, 1.0, TICK_SPAN_EPSILON) {
            index = 0;
            c = self.fractional_dividers[0];
            while greater_or_equal(span, max_tick_span * c, TICK_SPAN_EPSILON)
                && span > min_movement + TICK_SPAN_EPSILON
            {
                span /= c;
                index += 1;
                c = self.fractional_dividers[index % self.fractional_dividers.len()];
            }
        }
        span
    }
}
