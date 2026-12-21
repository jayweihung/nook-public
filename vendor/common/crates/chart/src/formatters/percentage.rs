//! src/formatters/percentage-formatter.ts

use super::{IPriceFormatter, PriceFormatter};

#[derive(Clone, Debug)]
pub struct PercentageFormatter(PriceFormatter);

impl PercentageFormatter {
    pub fn new(price_scale: u32) -> Self {
        Self(PriceFormatter::new(price_scale, 1.0))
    }

    pub fn format(&self, price: f64) -> String {
        IPriceFormatter::format(self, price)
    }
}

impl IPriceFormatter for PercentageFormatter {
    fn format(&self, price: f64) -> String {
        format!("{}%", self.0.format(price))
    }
}
