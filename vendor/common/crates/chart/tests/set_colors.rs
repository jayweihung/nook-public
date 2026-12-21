//! App 換主題：開著的圖 set_colors 之後軸字、格線、軸線、底色都換新色，舊色不再出現（#545）
use common_chart::chart::{Bar, Chart, ChartOptions, Theme};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::FixedWidthMeasurer;

#[test]
fn set_colors_repaints_axes_grid_and_borders() {
    let o = ChartOptions::quarktech(Theme::Dark);
    let mut c = Chart::new(o.clone(), Box::new(FixedWidthMeasurer), 640.0, 400.0);
    let day = |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
    c.set_data(
        (0..8)
            .map(|i| Bar {
                time: day(i),
                open: 100.0,
                high: 102.0 + i as f64,
                low: 98.0,
                close: 101.0,
                volume: 0.0,
            })
            .collect(),
    );
    c.fit_content();
    let old = [
        o.text_color.clone(),
        o.grid_horz.color.clone(),
        o.time_scale.border_color.clone(),
    ];
    let before = format!("{:?}", c.render());
    for s in &old {
        assert!(before.contains(&format!("{s:?}")), "建圖時就有 {s}");
    }

    let new = ["#010203", "#040506", "#070809", "#0a0b0c"];
    c.set_colors(new[0], new[1], new[2], new[3]);
    let after = format!("{:?}", c.render());
    for s in new {
        assert!(after.contains(&format!("{s:?}")), "換色後要有 {s}");
    }
    for s in &old {
        assert!(!after.contains(&format!("{s:?}")), "換色後不該還有舊色 {s}");
    }
}

/// 量柱色跟 K 棒分開設：set_up_down_colors 不再蓋掉量柱色，set_volume_colors 只換量柱（#545 行動 11）
#[test]
fn volume_colors_apart_from_candles() {
    let mut c = Chart::new(
        ChartOptions::quarktech(Theme::Dark),
        Box::new(FixedWidthMeasurer),
        640.0,
        400.0,
    );
    let day = |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
    c.set_data(
        (0..8)
            .map(|i| Bar {
                time: day(i),
                open: 100.0,
                high: 103.0,
                low: 98.0,
                close: if i % 2 == 0 { 102.0 } else { 99.0 },
                volume: 1000.0 + i as f64,
            })
            .collect(),
    );
    c.fit_content();
    let (vu, vd) = ("rgba(1, 2, 3, 0.5)", "rgba(4, 5, 6, 0.5)");
    c.set_volume_colors(vu, vd);
    c.set_up_down_colors("#0c0d0e", "#0f1011");
    let f = format!("{:?}", c.render());
    for s in [vu, vd, "#0c0d0e", "#0f1011"] {
        assert!(f.contains(&format!("{s:?}")), "要有 {s}");
    }
}
