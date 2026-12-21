//! src/formatters/price-formatter.ts

use super::IPriceFormatter;
use crate::helpers::js;

/// `numberToStringWithLeadingZero`。length 要在 0..=16。
pub fn number_to_string_with_leading_zero(value: f64, length: usize) -> String {
    if !value.is_finite() {
        // TS 的 isNumber 對 NaN 回 false；Infinity 算數字但不會進來（價格是有限值）。
        return "n/a".into();
    }
    assert!(length <= 16, "invalid length");
    let s = js::number_to_string(value);
    if length == 0 {
        return s;
    }
    let padded = format!("0000000000000000{s}");
    padded[padded.len() - length..].to_string()
}

#[derive(Clone, Debug)]
pub struct PriceFormatter {
    price_scale: u32,
    min_move: f64,
    fractional_length: usize,
}

impl PriceFormatter {
    /// `1 / minMove`（存的 min_move 已乘上 price_scale）
    pub fn base(&self) -> f64 {
        self.price_scale as f64 / self.min_move
    }

    /// TS：`new PriceFormatter(priceScale = 100, minMove = 1)`；minMove 是 0 時當 1。
    pub fn new(price_scale: u32, min_move: f64) -> Self {
        let min_move = if min_move == 0.0 || min_move.is_nan() {
            1.0
        } else {
            min_move
        };
        let mut fractional_length = 0;
        if price_scale > 0 && min_move > 0.0 {
            let mut base = price_scale as f64;
            while base > 1.0 {
                base /= 10.0;
                fractional_length += 1;
            }
        }
        Self {
            price_scale,
            min_move,
            fractional_length,
        }
    }

    fn format_as_decimal(&self, price: f64) -> String {
        let base = self.price_scale as f64 / self.min_move;
        let mut int_part = price.floor();
        let frac_len = self.fractional_length;
        let mut frac_string = String::new();
        if base > 1.0 {
            let mut frac_part = js::parse(&js::to_fixed(
                js::round(price * base) - int_part * base,
                frac_len,
            ));
            if frac_part >= base {
                frac_part -= base;
                int_part += 1.0;
            }
            let v = js::parse(&js::to_fixed(frac_part, frac_len)) * self.min_move;
            frac_string = format!(".{}", number_to_string_with_leading_zero(v, frac_len));
        } else {
            int_part = js::round(price * base) / base;
            if frac_len > 0 {
                frac_string = format!(".{}", number_to_string_with_leading_zero(0.0, frac_len));
            }
        }
        js::to_fixed(int_part, 0) + &frac_string
    }
}

impl IPriceFormatter for PriceFormatter {
    fn format(&self, price: f64) -> String {
        // U+2212 跟 + 號一樣寬。
        let sign = if price < 0.0 { "\u{2212}" } else { "" };
        format!("{sign}{}", self.format_as_decimal(price.abs()))
    }
}

impl PriceFormatter {
    pub fn format(&self, price: f64) -> String {
        IPriceFormatter::format(self, price)
    }
}
