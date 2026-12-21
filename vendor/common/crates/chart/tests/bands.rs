//! App 的兩線間填色（`set_bands`，一目雲、比較圖四分位帶；網站沒有）。資料在這裡造，預期值手算。
use common_chart::chart::{Band, Chart, ChartOptions, Line, LineOptions};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::{PathOp, Prim};

#[test]
fn band_splits_at_crossing_and_gaps() {
    let mut c = Chart::new(
        ChartOptions::default(),
        Box::new(FixedWidthMeasurer),
        640.0,
        400.0,
    );
    let day = |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
    c.set_times((0..9).map(day).collect());
    // 上面那條 101 → 99（第 2、3 根之間交叉）；下面那條 100，第 5 根沒有值
    let a = [101.0, 101.0, 101.0, 99.0, 99.0, 99.0, 99.0, 99.0, 99.0];
    let line = |v: Vec<Option<f64>>| Line {
        values: v,
        options: LineOptions::moving_average("#888"),
    };
    c.set_lines(vec![
        line(a.iter().map(|&v| Some(v)).collect()),
        line((0..9).map(|i| (i != 5).then_some(100.0)).collect()),
    ]);
    c.set_bands(vec![Band {
        upper: 0,
        lower: 1,
        color: "red".into(),
        color_below: Some("green".into()),
    }]);
    c.fit_content();
    let f = c.render();
    let fills: Vec<(&str, &Vec<PathOp>)> = f
        .pane
        .iter()
        .filter_map(|p| match p {
            Prim::Fill { color, path } => Some((color.as_str(), path)),
            _ => None,
        })
        .collect();
    // 交叉前紅、交叉後到缺值前綠、缺值後再一塊綠
    assert_eq!(
        fills.iter().map(|f| f.0).collect::<Vec<_>>(),
        ["red", "green", "green"]
    );
    // 第一塊：上 0、1、2、交叉點，下 交叉點、2、1、0 → 8 點；交叉點 x 在第 2、3 根正中間
    let xs: Vec<f64> = fills[0]
        .1
        .iter()
        .filter_map(|op| match *op {
            PathOp::MoveTo(x, _) | PathOp::LineTo(x, _) => Some(x),
            _ => None,
        })
        .collect();
    assert_eq!(xs.len(), 8, "{:?}", fills[0].1);
    let ts = c.time_scale();
    let mid = (ts.index_to_coordinate(2) + ts.index_to_coordinate(3)) / 2.0;
    assert!((xs[3] - mid).abs() < 1e-9, "{} vs {mid}", xs[3]);
}

/// 一目雲：先行帶畫到最後一根 K 棒之後的留白（後端補的 26 個未來日期），雲也一起往右延伸
#[test]
fn cloud_extends_into_whitespace_after_last_bar() {
    let mut c = Chart::new(
        ChartOptions::default(),
        Box::new(FixedWidthMeasurer),
        640.0,
        400.0,
    );
    let day = |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
    // 6 根 K 棒＋4 格留白
    let bars = (0..6)
        .map(|i| common_chart::chart::Bar {
            time: day(i),
            open: 100.0,
            high: 102.0,
            low: 98.0,
            close: 100.0,
            volume: 0.0,
        })
        .collect();
    c.set_data_with_whitespace(bars, (6..10).map(day).collect());
    let line = |v: f64| Line {
        values: vec![Some(v); 10],
        options: LineOptions::moving_average("#888"),
    };
    c.set_lines(vec![line(103.0), line(97.0)]);
    c.set_bands(vec![Band {
        upper: 0,
        lower: 1,
        color: "red".into(),
        color_below: Some("green".into()),
    }]);
    c.fit_content();
    let f = c.render();
    let max_x = f
        .pane
        .iter()
        .filter_map(|p| match p {
            Prim::Fill { path, .. } => path
                .iter()
                .filter_map(|op| match *op {
                    PathOp::MoveTo(x, _) | PathOp::LineTo(x, _) => Some(x),
                    _ => None,
                })
                .reduce(f64::max),
            _ => None,
        })
        .reduce(f64::max)
        .expect("要有雲");
    let ts = c.time_scale();
    // 填到最後一格留白（第 9 格），不是停在最後一根 K 棒（第 5 根）
    assert!(
        (max_x - ts.index_to_coordinate(9)).abs() < 1e-9,
        "{max_x} vs {}",
        ts.index_to_coordinate(9)
    );
}

/// 往右捲到只剩先行帶的留白（第一根看得到的時間點後面沒有 K 棒）：畫圖、游標命中都不能越界，線照畫
#[test]
fn scrolled_past_last_bar_into_whitespace_does_not_panic() {
    let mut c = Chart::new(
        ChartOptions {
            volume: Some(common_chart::chart::VolumeOptions {
                up_color: "up".into(),
                down_color: "down".into(),
                flat_color: None,
                scale_margin_top: 0.8,
                scale_margin_bottom: 0.0,
            }),
            ..ChartOptions::default()
        },
        Box::new(FixedWidthMeasurer),
        640.0,
        400.0,
    );
    let day = |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
    let bars = (0..6)
        .map(|i| common_chart::chart::Bar {
            time: day(i),
            open: 100.0,
            high: 102.0,
            low: 98.0,
            close: 100.0,
            volume: 10.0,
        })
        .collect();
    c.set_data_with_whitespace(bars, (6..20).map(day).collect());
    c.set_lines(vec![Line {
        values: vec![Some(103.0); 20],
        options: LineOptions::moving_average("#888"),
    }]);
    c.set_visible_logical_range(10.0, 19.0);
    let f = c.render();
    assert!(
        f.pane.iter().any(|p| matches!(p, Prim::Stroke { .. })),
        "先行帶的線要照畫"
    );
    c.hit_test(320.0, 200.0);
}
