//! App：時間軸標籤超出左邊時推回畫面內（`time_labels_inside`）；網站原樣捲到某些位置會被切。
use common_chart::chart::{Bar, Chart, ChartOptions};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::{FixedWidthMeasurer, TextMeasurer};
use common_chart::render::Prim;

/// 捲到 from～from+100 時，時間軸上最左邊那個字的左緣
fn leftmost(inside: bool, from: f64) -> f64 {
    let o = ChartOptions {
        time_labels_inside: inside,
        ..Default::default()
    };
    let mut chart = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    let start = 1_767_225_600; // 2026-01-01
    chart.set_data(
        (0..200)
            .map(|i| Bar {
                time: HorzTime::Timestamp(start + i * 86_400),
                open: 100.0,
                high: 101.0,
                low: 99.0,
                close: 100.0,
                volume: 1.0,
            })
            .collect(),
    );
    chart.set_visible_logical_range(from, from + 100.0);
    chart
        .render()
        .time_axis
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, x, font, .. } => {
                Some(*x - FixedWidthMeasurer.measure(text, font).width / 2.0)
            }
            _ => None,
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn edge_label_pushed_inside() {
    let froms: Vec<f64> = (0..120).map(|k| 10.0 + k as f64 * 0.5).collect();
    assert!(
        froms.iter().any(|&f| leftmost(false, f) < 0.0),
        "網站原樣應該有被切的位置"
    );
    for f in froms {
        // lightweight-charts 推的時候先 floor 再 +0.5，最多差半個像素
        assert!(leftmost(true, f) > -0.5, "from {f}");
    }
}

/// 2025-12～2026-11 台股交易日（扣春節 2/12–2/20 等假日），2 月只有 12 根
fn bars() -> Vec<Bar> {
    // 2025-12-01 .. 2026-11-30 平日，扣 2026 假日（春節 2/12–2/20、2/27 等）
    let hol = [
        (1, 1),
        (2, 12),
        (2, 13),
        (2, 16),
        (2, 17),
        (2, 18),
        (2, 19),
        (2, 20),
        (2, 27),
        (4, 3),
        (4, 6),
        (5, 1),
        (6, 19),
        (9, 25),
        (10, 9),
    ];
    let mut v = vec![];
    let mut wd = 1; // 2025-12-01 是週一
    for (y, m, n) in [
        (2025, 12, 31),
        (2026, 1, 31),
        (2026, 2, 28),
        (2026, 3, 31),
        (2026, 4, 30),
        (2026, 5, 31),
        (2026, 6, 30),
        (2026, 7, 31),
        (2026, 8, 31),
        (2026, 9, 30),
        (2026, 10, 31),
        (2026, 11, 30),
    ] {
        for d in 1..=n {
            let skip = wd == 0 || wd == 6 || (y == 2026 && hol.contains(&(m, d)));
            wd = (wd + 1) % 7;
            if skip {
                continue;
            }
            v.push(Bar {
                time: HorzTime::BusinessDay {
                    year: y,
                    month: m,
                    day: d,
                },
                open: 1.0,
                high: 1.0,
                low: 1.0,
                close: 1.0,
                volume: 0.0,
            });
        }
    }
    v
}

/// 春節讓 3/2 的月刻度離 2/2 太近被丟掉：lightweight-charts 改補 3/5 的日刻度、印「5」；jay 定改印「Mar」
#[test]
fn first_tick_of_month_shows_month() {
    let mut c = Chart::new(
        ChartOptions::default(),
        Box::new(FixedWidthMeasurer),
        1400.0,
        400.0,
    );
    c.set_data(bars());
    c.fit_content();
    let t: Vec<String> = c
        .render()
        .time_axis
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        t,
        [
            "Dec", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "23",
            "2026"
        ]
    );
}
