//! 類別軸（履約價 OI、季節性月份、資金流向、R 倍數、殖利率曲線）：照網站 OptionsOIDistribution／SeasonalityChart 的作法，
//! 每個類別給一個假的日期（2000-01-01 起一天一格），時間軸刻度和十字線改印類別名。長條、線照常用 `set_histograms`／`set_lines`。
//!
//! ```ignore
//! let (times, ticks, crosshair) = category_axis(labels);
//! opts.time_scale.tick_mark_formatter = Some(ticks);
//! opts.time_formatter = Some(crosshair);
//! chart.set_times(times);
//! ```
//! 刻度照 lightweight-charts 挑（月初優先、太擠就跳著標）：預設每個刻度留 8 個字寬，要每格都標就把
//! `time_scale.tick_mark_max_character_length` 設成最長的類別名字數。
//! 類別超過 31 個（跨假月初）或不要第一格粗體：`opts.time_scale.uniform_tick_marks = true`，刻度就從第一格起每 N 格標一個、都不粗體
//! （N 照格寬和 `tick_mark_max_character_length`）。
use std::sync::Arc;

use crate::model::horz_scale_time::{days_from_civil, HorzTime, TickMarkFormatter, TimeFormatter};

/// (每個類別的時間點, 刻度格式, 十字線格式)
pub fn category_axis(labels: Vec<String>) -> (Vec<HorzTime>, TickMarkFormatter, TimeFormatter) {
    let base = days_from_civil(2000, 1, 1) * 86400;
    let times = (0..labels.len() as i64)
        .map(|i| HorzTime::Timestamp(base + i * 86400))
        .collect();
    let labels = Arc::new(labels);
    let label = move |t: &HorzTime| {
        usize::try_from((t.timestamp() - base).div_euclid(86400))
            .ok()
            .and_then(|i| labels.get(i).cloned())
    };
    let tick = label.clone();
    (
        times,
        TickMarkFormatter(Arc::new(move |t, _| tick(t))),
        TimeFormatter(Arc::new(move |t| label(t).unwrap_or_default())),
    )
}
