//! src/formatters/format-date.ts、date-formatter.ts、time-formatter.ts、date-time-formatter.ts
//! （十字線的時間標籤用）。時間一律用 UTC 的年月日時分秒（lightweight-charts 同）。

use super::number_to_string_with_leading_zero as n2s;
use crate::model::horz_scale_time::{civil_from_timestamp, Locale};

const EN_LONG: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const EN_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// formatDate：依序把 yyyy、yy、MMMM、MMM、MM、dd 全部換掉（跟 TS 一樣一個接一個 replace）。
pub fn format_date(ts: i64, format: &str, locale: Locale) -> String {
    let (y, m, d, ..) = civil_from_timestamp(ts);
    let month_name = |long: bool| match locale {
        Locale::EnUs => (if long { EN_LONG } else { EN_SHORT })[m as usize - 1].to_string(),
        Locale::ZhTw => format!("{m}月"),
    };
    format
        .replace("yyyy", &n2s(y as f64, 4))
        .replace("yy", &n2s((y % 100) as f64, 2))
        .replace("MMMM", &month_name(true))
        .replace("MMM", &month_name(false))
        .replace("MM", &n2s(m as f64, 2))
        .replace("dd", &n2s(d as f64, 2))
}

/// TimeFormatter（'%h:%m:%s'、'%h:%m'）
pub fn format_time(ts: i64, format: &str) -> String {
    let (_, _, _, h, mi, s) = civil_from_timestamp(ts);
    format
        .replacen("%h", &n2s(h as f64, 2), 1)
        .replacen("%m", &n2s(mi as f64, 2), 1)
        .replacen("%s", &n2s(s as f64, 2), 1)
}

/// HorzScaleBehaviorTime.formatHorzItem：timeVisible 時是「日期   時間」（中間三個空白）。
pub fn format_horz_item(
    ts: i64,
    date_format: &str,
    locale: Locale,
    time_visible: bool,
    seconds_visible: bool,
) -> String {
    let date = format_date(ts, date_format, locale);
    if time_visible {
        format!(
            "{date}   {}",
            format_time(ts, if seconds_visible { "%h:%m:%s" } else { "%h:%m" })
        )
    } else {
        date
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 預期值照抄 lightweight-charts tests/unittests/formatters.spec.ts、format-date.spec.ts
    #[test]
    fn lwc_unittests() {
        assert_eq!(
            format_date(1516147200, "yyyy-MM-dd", Locale::EnUs),
            "2018-01-17"
        );
        assert_eq!(
            format_date(1516147200, "dd-MM-yyyy", Locale::EnUs),
            "17-01-2018"
        );
        assert_eq!(format_time(1538381512, "%h:%m:%s"), "08:11:52");
        assert_eq!(format_time(1538381512, "%h-%m-%s"), "08-11-52");
        assert_eq!(
            format!(
                "{} {}",
                format_date(1538381512, "yyyy-MM-dd", Locale::EnUs),
                format_time(1538381512, "%h:%m:%s")
            ),
            "2018-10-01 08:11:52"
        );
    }
}
