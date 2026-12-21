//! App 比較圖：百分比軸上每條線換算 % 的起算值（`line_percent_base`），膠囊、圖例照它換算才跟軸一致。資料在這裡造。
use common_chart::chart::{Chart, ChartOptions, Line, LineOptions};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::model::price_scale::PriceScaleMode;
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::Prim;

#[test]
fn percent_base_is_first_visible_value() {
    let mut o = ChartOptions::default();
    o.right_price_scale.mode = PriceScaleMode::Percentage;
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 340.0);
    let day = |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
    c.set_times((0..30).map(day).collect());
    let line = |v: Vec<Option<f64>>| Line {
        values: v,
        options: LineOptions::moving_average("#888"),
    };
    c.set_lines(vec![
        line((0..30).map(|i| Some(100.0 + i as f64)).collect()),
        // 第二條前 15 根沒有值
        line(
            (0..30)
                .map(|i| (i >= 15).then_some(4000.0 + i as f64))
                .collect(),
        ),
    ]);
    c.set_visible_logical_range(10.0, 29.0);
    c.render();
    // 畫面從第 10 根起：第一條 110；第二條第一個有值的是第 15 根 4015
    assert_eq!(c.line_percent_base(0), Some(110.0));
    assert_eq!(c.line_percent_base(1), Some(4015.0));
    assert_eq!(c.line_percent_base(2), None);
}

/// 比較圖刻度只剩一個（App 回報）：圖先在很矮的高度畫過，之後只改高（寬不變）時圖區高度沒跟著變
#[test]
fn height_only_resize_relayouts() {
    let axis = |sizes: &[(f64, f64)]| {
        let mut c = Chart::new(
            ChartOptions::default(),
            Box::new(FixedWidthMeasurer),
            0.0,
            0.0,
        );
        let day = |i: usize| HorzTime::Timestamp(1_767_225_600 + i as i64 * 86400);
        c.set_times((0..60).map(day).collect());
        c.set_lines(vec![Line {
            values: (0..60).map(|i| Some(100.0 + i as f64)).collect(),
            options: LineOptions::moving_average("#888"),
        }]);
        c.fit_content();
        let mut f = None;
        for &(w, h) in sizes {
            c.resize(w, h);
            f = Some(c.render());
        }
        f.unwrap()
            .price_axis
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let fresh = axis(&[(640.0, 340.0)]);
    assert!(fresh.len() > 4, "{fresh:?}");
    assert_eq!(axis(&[(640.0, 40.0), (640.0, 340.0)]), fresh);
}

/// K 棒圖的百分比也從畫面第一根算起（Series.firstValue）：捲到第 10 根起，最後一根 129 對 110 是 17.27%
#[test]
fn candle_percent_base_is_first_visible_bar() {
    let mut o = ChartOptions::default();
    o.right_price_scale.mode = PriceScaleMode::Percentage;
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 340.0);
    let day = |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
    c.set_data(
        (0..30)
            .map(|i| {
                let v = 100.0 + i as f64;
                common_chart::chart::Bar {
                    time: day(i),
                    open: v,
                    high: v,
                    low: v,
                    close: v,
                    volume: 0.0,
                }
            })
            .collect(),
    );
    c.set_visible_logical_range(10.0, 29.0);
    let f = c.render();
    let texts: Vec<&str> = f
        .price_axis
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(texts.contains(&"17.27%"), "{texts:?}");
}
