//! 文字：字型字串（makeFont）、量字（TextWidthCache 的規則）。
//! 量字交給畫圖層（GPUI、Android 各有自己的字型），算圖層只決定「拿什麼字串去量」。

pub const DEFAULT_FONT_FAMILY: &str =
    "-apple-system, BlinkMacSystemFont, 'Trebuchet MS', Roboto, Ubuntu, sans-serif";

/// makeFont
pub fn make_font(size: f64, family: &str, style: Option<&str>) -> String {
    let style = style.map(|s| format!("{s} ")).unwrap_or_default();
    format!(
        "{style}{}px {family}",
        crate::helpers::js::number_to_string(size)
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    pub width: f64,
    /// textBaseline = 'middle' 時的 actualBoundingBoxAscent／Descent
    pub ascent: f64,
    pub descent: f64,
}

/// 量字。`font` 是 make_font 的字串。
pub trait TextMeasurer {
    fn measure(&self, text: &str, font: &str) -> TextMetrics;
}

/// TextWidthCache._getMetrics：數字 2-9 換成 0 再量（同寬度的字串共用一次量測）。
fn cache_string(text: &str) -> String {
    text.chars()
        .map(|c| if ('2'..='9').contains(&c) { '0' } else { c })
        .collect()
}

pub fn measure_text(m: &dyn TextMeasurer, text: &str, font: &str) -> f64 {
    m.measure(&cache_string(text), font).width
}

/// 時間軸標籤用的量法：數字 1-9 換成 0（time-axis-view-renderer 的 optimizationReplacementRe）。
pub fn measure_text_1_9(m: &dyn TextMeasurer, text: &str, font: &str) -> f64 {
    let s: String = text
        .chars()
        .map(|c| if ('1'..='9').contains(&c) { '0' } else { c })
        .collect();
    m.measure(&s, font).width
}

pub fn y_mid_correction(m: &dyn TextMeasurer, text: &str, font: &str) -> f64 {
    let t = m.measure(&cache_string(text), font);
    (t.ascent - t.descent) / 2.0
}

/// 測試用：每個字寬 0.6 字級，ascent 0.75、descent 0.25（同 tools/lwc-oracle/lib/dom.ts）。
pub struct FixedWidthMeasurer;

impl TextMeasurer for FixedWidthMeasurer {
    fn measure(&self, text: &str, font: &str) -> TextMetrics {
        let size = font
            .split_whitespace()
            .find_map(|w| w.strip_suffix("px").and_then(|n| n.parse::<f64>().ok()))
            .unwrap_or(10.0);
        TextMetrics {
            width: text.chars().count() as f64 * size * 0.6,
            ascent: size * 0.75,
            descent: size * 0.25,
        }
    }
}
