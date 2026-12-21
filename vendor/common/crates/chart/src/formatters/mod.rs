//! 移植 lightweight-charts src/formatters（price、volume、percentage）。

pub mod date;
mod percentage;
mod price;
mod volume;

pub use percentage::PercentageFormatter;
pub use price::{number_to_string_with_leading_zero, PriceFormatter};
pub use volume::VolumeFormatter;

use std::fmt;
use std::sync::Arc;

/// lightweight-charts 的 IPriceFormatter。
pub trait IPriceFormatter {
    fn format(&self, price: f64) -> String;

    fn format_tickmarks(&self, prices: &[f64]) -> Vec<String> {
        prices.iter().map(|p| self.format(*p)).collect()
    }
}

/// 數列的格式器（lightweight-charts series 的 priceFormat：price、volume、percent、custom）。
#[derive(Clone, Debug)]
pub enum Formatter {
    Price(PriceFormatter),
    Volume(VolumeFormatter),
    Percentage(PercentageFormatter),
    Custom(CustomFormatter),
}

/// priceFormat `{ type: 'custom', formatter, minMove, tickmarksFormatter }`：文字由呼叫端的函式決定（網站副圖的「萬／億」「%」）。
/// 價格軸刻度有 tickmarks 就整串一次給它（整軸同一精度），沒有就每個刻度各自呼叫 format。
type TickmarksFn = Arc<dyn Fn(&[f64]) -> Vec<String> + Send + Sync>;

#[derive(Clone)]
pub struct CustomFormatter {
    format: Arc<dyn Fn(f64) -> String + Send + Sync>,
    tickmarks: Option<TickmarksFn>,
    min_move: f64,
}

impl fmt::Debug for CustomFormatter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CustomFormatter")
            .field("min_move", &self.min_move)
            .finish_non_exhaustive()
    }
}

impl Formatter {
    /// priceFormat `{ type: 'price', precision, minMove }`（series.ts _recreateFormatter）。
    pub fn price(precision: u32, min_move: f64) -> Self {
        let price_scale = 10f64.powi(precision as i32);
        Formatter::Price(PriceFormatter::new(
            price_scale as u32,
            min_move * price_scale,
        ))
    }

    pub fn volume(precision: usize) -> Self {
        Formatter::Volume(VolumeFormatter::new(precision))
    }

    pub fn percentage(price_scale: u32) -> Self {
        Formatter::Percentage(PercentageFormatter::new(price_scale))
    }

    /// `{ type: 'custom', formatter, minMove }`
    pub fn custom(min_move: f64, format: impl Fn(f64) -> String + Send + Sync + 'static) -> Self {
        Formatter::Custom(CustomFormatter {
            format: Arc::new(format),
            tickmarks: None,
            min_move,
        })
    }

    /// custom 再加 `tickmarksFormatter`：價格軸刻度整串給 `tickmarks`（回同樣個數），十字線、最新價還是用 `format`
    pub fn custom_with_tickmarks(
        min_move: f64,
        format: impl Fn(f64) -> String + Send + Sync + 'static,
        tickmarks: impl Fn(&[f64]) -> Vec<String> + Send + Sync + 'static,
    ) -> Self {
        Formatter::Custom(CustomFormatter {
            format: Arc::new(format),
            tickmarks: Some(Arc::new(tickmarks)),
            min_move,
        })
    }

    /// series.ts `base()`：`1 / minMove`（刻度間距和自動縮放用）
    pub fn base(&self) -> f64 {
        match self {
            Formatter::Price(f) => f.base(),
            Formatter::Custom(f) => 1.0 / f.min_move,
            // shortcut: volume／percent 的 minMove 沒開放設定，用預設 0.01；要設時加參數
            Formatter::Volume(_) | Formatter::Percentage(_) => 100.0,
        }
    }
}

impl IPriceFormatter for Formatter {
    fn format(&self, price: f64) -> String {
        match self {
            Formatter::Price(f) => f.format(price),
            Formatter::Volume(f) => f.format(price),
            Formatter::Percentage(f) => f.format(price),
            Formatter::Custom(f) => (f.format)(price),
        }
    }

    fn format_tickmarks(&self, prices: &[f64]) -> Vec<String> {
        match self {
            Formatter::Custom(CustomFormatter {
                tickmarks: Some(t), ..
            }) => t(prices),
            _ => prices.iter().map(|p| self.format(*p)).collect(),
        }
    }
}
