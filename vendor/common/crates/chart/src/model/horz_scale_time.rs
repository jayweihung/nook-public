//! src/model/horz-scale-behavior-time/*：時間的表示、刻度權重、刻度文字。

/// lightweight-charts 的 Time：UNIX 秒，或 'YYYY-MM-DD'（BusinessDay，當作 UTC 午夜）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HorzTime {
    Timestamp(i64),
    BusinessDay { year: i32, month: u32, day: u32 },
}

impl HorzTime {
    /// convertStringToBusinessDay：只接受 'YYYY-MM-DD'。
    pub fn parse_business_day(s: &str) -> Option<HorzTime> {
        let mut it = s.split('-');
        let (y, m, d) = (it.next()?, it.next()?, it.next()?);
        if it.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
            return None;
        }
        Some(HorzTime::BusinessDay {
            year: y.parse().ok()?,
            month: m.parse().ok()?,
            day: d.parse().ok()?,
        })
    }

    /// 後端 /api/v1/chart/bars 的 `t`，畫成台灣時間：
    /// 'YYYY-MM-DD'（日 K）→ 交易日；'YYYY-MM-DDTHH:MM[:SS][Z|±HH:MM]'（分 K，沒寫時區當 +08:00）
    /// → 台灣當地時分當作 UTC 的秒數（lightweight-charts 用 UTC 顯示，等於網站「UNIX 秒加 8 小時」）。
    pub fn parse_api(t: &str) -> Option<HorzTime> {
        let Some((date, rest)) = t.split_once('T') else {
            return Self::parse_business_day(t);
        };
        let HorzTime::BusinessDay { year, month, day } = Self::parse_business_day(date)? else {
            return None;
        };
        let (clock, offset_secs) = if let Some(c) = rest.strip_suffix('Z') {
            (c, 0)
        } else if let Some(i) = rest.rfind(['+', '-']) {
            let (c, off) = rest.split_at(i);
            let sign = if off.starts_with('-') { -1 } else { 1 };
            let (oh, om) = off[1..].split_once(':')?;
            (
                c,
                sign * (oh.parse::<i64>().ok()? * 3600 + om.parse::<i64>().ok()? * 60),
            )
        } else {
            (rest, TAIWAN_OFFSET_SECS)
        };
        let mut it = clock.split(':');
        let h: i64 = it.next()?.parse().ok()?;
        let m: i64 = it.next()?.parse().ok()?;
        let sec: i64 = it
            .next()
            .map(|v| v.split('.').next().unwrap_or("0").parse().ok())
            .unwrap_or(Some(0))?;
        let utc = days_from_civil(year, month, day) * 86400 + h * 3600 + m * 60 + sec - offset_secs;
        Some(HorzTime::Timestamp(utc + TAIWAN_OFFSET_SECS))
    }

    /// 排序和換算座標用的秒數（key）。
    pub fn timestamp(&self) -> i64 {
        match *self {
            HorzTime::Timestamp(t) => t,
            HorzTime::BusinessDay { year, month, day } => days_from_civil(year, month, day) * 86400,
        }
    }
}

/// 台灣 UTC+8（沒有日光節約）。
pub const TAIWAN_OFFSET_SECS: i64 = 8 * 3600;

/// 1970-01-01 起算的日數（proleptic Gregorian，同 Date.UTC）。
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// UTC 的 (年, 月 1-12, 日, 時, 分, 秒)。
pub fn civil_from_timestamp(ts: i64) -> (i32, u32, u32, u32, u32, u32) {
    let days = ts.div_euclid(86400);
    let secs = ts.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400 + if m <= 2 { 1 } else { 0 }) as i32;
    (
        y,
        m,
        d,
        (secs / 3600) as u32,
        (secs % 3600 / 60) as u32,
        (secs % 60) as u32,
    )
}

/// TickMarkWeight
pub mod weight {
    pub const LESS_THAN_SECOND: u32 = 0;
    pub const SECOND: u32 = 10;
    pub const MINUTE1: u32 = 20;
    pub const MINUTE5: u32 = 21;
    pub const MINUTE30: u32 = 22;
    pub const HOUR1: u32 = 30;
    pub const HOUR3: u32 = 31;
    pub const HOUR6: u32 = 32;
    pub const HOUR12: u32 = 33;
    pub const DAY: u32 = 50;
    pub const MONTH: u32 = 60;
    pub const YEAR: u32 = 70;
}

/// timeScale.tickMarkFormatter：回 None 照預設（defaultTickMarkFormatter）。網站基本面季度圖、季節性圖
#[derive(Clone)]
pub struct TickMarkFormatter(pub std::sync::Arc<TickMarkFn>);

type TickMarkFn = dyn Fn(&HorzTime, TickMarkType) -> Option<String> + Send + Sync;

/// localization.timeFormatter：十字線時間標籤
#[derive(Clone)]
pub struct TimeFormatter(pub std::sync::Arc<dyn Fn(&HorzTime) -> String + Send + Sync>);

impl std::fmt::Debug for TickMarkFormatter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TickMarkFormatter")
    }
}

impl std::fmt::Debug for TimeFormatter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TimeFormatter")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickMarkType {
    Year,
    Month,
    DayOfMonth,
    Time,
    TimeWithSeconds,
}

const INTRADAY_DIVISORS: [(i64, u32); 8] = [
    (1_000, weight::SECOND),
    (60_000, weight::MINUTE1),
    (300_000, weight::MINUTE5),
    (1_800_000, weight::MINUTE30),
    (3_600_000, weight::HOUR1),
    (10_800_000, weight::HOUR3),
    (21_600_000, weight::HOUR6),
    (43_200_000, weight::HOUR12),
];

/// weightByTime（毫秒）
fn weight_by_time(cur_ms: i64, prev_ms: i64) -> u32 {
    let (cy, cm, cd, ..) = civil_from_timestamp(cur_ms.div_euclid(1000));
    let (py, pm, pd, ..) = civil_from_timestamp(prev_ms.div_euclid(1000));
    if cy != py {
        return weight::YEAR;
    } else if cm != pm {
        return weight::MONTH;
    } else if cd != pd {
        return weight::DAY;
    }
    for &(div, w) in INTRADAY_DIVISORS.iter().rev() {
        if prev_ms.div_euclid(div) != cur_ms.div_euclid(div) {
            return w;
        }
    }
    weight::LESS_THAN_SECOND
}

/// 時間軸上的一個點。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimeScalePoint {
    pub time: HorzTime,
    pub weight: u32,
}

/// fillWeightsForPoints
pub fn fill_weights_for_points(points: &mut [TimeScalePoint], start_index: usize) {
    if points.is_empty() {
        return;
    }
    let mut prev_time: Option<i64> = if start_index == 0 {
        None
    } else {
        Some(points[start_index - 1].time.timestamp())
    };
    let mut total_time_diff: f64 = 0.0;
    for point in points.iter_mut().skip(start_index) {
        let cur = point.time.timestamp();
        if let Some(p) = prev_time {
            point.weight = weight_by_time(cur * 1000, p * 1000);
        }
        // JS：`prevTime || current`（prevTime 是 0 時也用 current）
        let p = match prev_time {
            Some(p) if p != 0 => p,
            _ => cur,
        };
        total_time_diff += (cur - p) as f64;
        prev_time = Some(cur);
    }
    if start_index == 0 && points.len() > 1 {
        let avg = (total_time_diff / (points.len() - 1) as f64).ceil() as i64;
        let first = points[0].time.timestamp();
        points[0].weight = weight_by_time(first * 1000, (first - avg) * 1000);
    }
}

pub fn weight_to_tick_mark_type(w: u32, time_visible: bool, seconds_visible: bool) -> TickMarkType {
    match w {
        weight::LESS_THAN_SECOND | weight::SECOND => {
            if time_visible {
                if seconds_visible {
                    TickMarkType::TimeWithSeconds
                } else {
                    TickMarkType::Time
                }
            } else {
                TickMarkType::DayOfMonth
            }
        }
        weight::MINUTE1..=weight::HOUR12 => {
            if time_visible {
                TickMarkType::Time
            } else {
                TickMarkType::DayOfMonth
            }
        }
        weight::DAY => TickMarkType::DayOfMonth,
        weight::MONTH => TickMarkType::Month,
        _ => TickMarkType::Year,
    }
}

/// defaultTickMarkFormatter 用的 Intl 語系。只做 App 會用到的兩個；結果對照 node 的 ICU。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Locale {
    #[default]
    EnUs,
    ZhTw,
}

const EN_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// defaultTickMarkFormatter（timeZone: 'UTC'）。
pub fn default_tick_mark_formatter(time: &HorzTime, ty: TickMarkType, locale: Locale) -> String {
    let (y, m, d, hh, mm, ss) = civil_from_timestamp(time.timestamp());
    match (ty, locale) {
        (TickMarkType::Year, Locale::EnUs) => format!("{y}"),
        (TickMarkType::Year, Locale::ZhTw) => format!("{y}年"),
        (TickMarkType::Month, Locale::EnUs) => EN_MONTHS[m as usize - 1].to_string(),
        (TickMarkType::Month, Locale::ZhTw) => format!("{m}月"),
        (TickMarkType::DayOfMonth, Locale::EnUs) => format!("{d}"),
        (TickMarkType::DayOfMonth, Locale::ZhTw) => format!("{d}日"),
        (TickMarkType::Time, _) => format!("{hh:02}:{mm:02}"),
        (TickMarkType::TimeWithSeconds, _) => format!("{hh:02}:{mm:02}:{ss:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 預期值：node 的 Date.UTC 和（ICU）toLocaleString 的結果。
    #[test]
    fn civil_round_trip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2026, 11, 30) * 86400, 1_795_996_800);
        assert_eq!(
            civil_from_timestamp(1_795_996_800 + 9 * 3600 + 30 * 60 + 7),
            (2026, 11, 30, 9, 30, 7)
        );
        assert_eq!(civil_from_timestamp(-1), (1969, 12, 31, 23, 59, 59));
    }

    // 預期值：node 的 Date.parse(t)/1000 + 8*3600（網站加 8 小時的做法）、Date.UTC(2026,10,27)/1000
    #[test]
    fn parse_api_time() {
        assert_eq!(
            HorzTime::parse_api("2026-11-27T09:01:00+08:00"),
            Some(HorzTime::Timestamp(1795770060))
        );
        assert_eq!(
            HorzTime::parse_api("2026-11-27T13:30+08:00"),
            Some(HorzTime::Timestamp(1795786200))
        );
        assert_eq!(
            HorzTime::parse_api("2026-11-27T01:01:00Z"),
            Some(HorzTime::Timestamp(1795770060))
        );
        assert_eq!(
            HorzTime::parse_api("2026-11-27T09:01:30"),
            Some(HorzTime::Timestamp(1795770090))
        );
        assert_eq!(
            HorzTime::parse_api("2026-11-27").map(|t| t.timestamp()),
            Some(1795737600)
        );
        assert_eq!(HorzTime::parse_api("11/27"), None);
    }

    #[test]
    fn tick_labels() {
        let t = HorzTime::Timestamp(days_from_civil(2026, 1, 5) * 86400 + 7);
        assert_eq!(
            default_tick_mark_formatter(&t, TickMarkType::Time, Locale::EnUs),
            "00:00"
        );
        assert_eq!(
            default_tick_mark_formatter(&t, TickMarkType::TimeWithSeconds, Locale::ZhTw),
            "00:00:07"
        );
        assert_eq!(
            default_tick_mark_formatter(&t, TickMarkType::Month, Locale::ZhTw),
            "1月"
        );
        assert_eq!(
            default_tick_mark_formatter(&t, TickMarkType::DayOfMonth, Locale::ZhTw),
            "5日"
        );
    }
}
