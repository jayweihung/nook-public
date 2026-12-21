//! src/formatters/volume-formatter.ts

use super::IPriceFormatter;
use crate::helpers::js;

#[derive(Clone, Debug)]
pub struct VolumeFormatter {
    precision: usize,
}

impl VolumeFormatter {
    pub fn new(precision: usize) -> Self {
        Self { precision }
    }

    pub fn format(&self, vol: f64) -> String {
        IPriceFormatter::format(self, vol)
    }

    fn format_number(&self, value: f64) -> String {
        let price_scale = 10f64.powi(self.precision as i32);
        let value = js::round(value * price_scale) / price_scale;
        let res = if (1e-15..1.0).contains(&value) {
            strip_trailing_zeros_and_dot(&js::to_fixed(value, self.precision))
        } else {
            js::number_to_string(value)
        };
        strip_zeros_after_nonzero_fraction(&res)
    }
}

impl IPriceFormatter for VolumeFormatter {
    fn format(&self, mut vol: f64) -> String {
        let mut sign = "";
        if vol < 0.0 {
            sign = "-";
            vol = -vol;
        }
        if vol < 995.0 {
            format!("{sign}{}", self.format_number(vol))
        } else if vol < 999995.0 {
            format!("{sign}{}K", self.format_number(vol / 1000.0))
        } else if vol < 999999995.0 {
            let vol = 1000.0 * js::round(vol / 1000.0);
            format!("{sign}{}M", self.format_number(vol / 1000000.0))
        } else {
            let vol = 1000000.0 * js::round(vol / 1000000.0);
            format!("{sign}{}B", self.format_number(vol / 1000000000.0))
        }
    }
}

/// `s.replace(/\.?0+$/, '')`
fn strip_trailing_zeros_and_dot(s: &str) -> String {
    let trimmed = s.trim_end_matches('0');
    if trimmed.len() == s.len() {
        return s.to_string();
    }
    trimmed.strip_suffix('.').unwrap_or(trimmed).to_string()
}

/// `s.replace(/(\.[1-9]*)0+$/, '$1')`：小數點後只有 1-9 再接一串 0 才去掉（"1.050" 不變）。
fn strip_zeros_after_nonzero_fraction(s: &str) -> String {
    let Some(dot) = s.find('.') else {
        return s.to_string();
    };
    let after = &s[dot + 1..];
    let nz = after
        .bytes()
        .take_while(|b| (b'1'..=b'9').contains(b))
        .count();
    let rest = &after[nz..];
    if !rest.is_empty() && rest.bytes().all(|b| b == b'0') {
        s[..dot + 1 + nz].to_string()
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 預期值照 JS 的 String.prototype.replace 對同一個 regex 的結果。
    #[test]
    fn regex_equivalents() {
        assert_eq!(strip_trailing_zeros_and_dot("0.500"), "0.5");
        assert_eq!(strip_trailing_zeros_and_dot("0.000"), "0");
        assert_eq!(strip_trailing_zeros_and_dot("0"), "");
        assert_eq!(strip_zeros_after_nonzero_fraction("1.50"), "1.5");
        assert_eq!(strip_zeros_after_nonzero_fraction("1.050"), "1.050");
        assert_eq!(strip_zeros_after_nonzero_fraction("100"), "100");
    }
}
