//! 籌碼頁「單一分點逐日」（App）：沒有 K 棒，右軸淨買超直方圖（逐根紅綠）＋左軸收盤線。資料在這裡造。
use common_chart::chart::{Chart, ChartOptions, Histogram, HistogramOptions, Line, LineOptions};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::Prim;

#[test]
fn histogram_right_close_line_left() {
    let mut o = ChartOptions::default();
    o.left_price_scale.visible = true;
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 300.0);
    let n = 20;
    c.set_times(
        (0..n)
            .map(|i| HorzTime::Timestamp(1_767_225_600 + i as i64 * 86400))
            .collect(),
    );
    let net: Vec<Option<f64>> = (0..n)
        .map(|i| Some(if i % 2 == 0 { 500.0 } else { -300.0 }))
        .collect();
    c.set_histograms(vec![Histogram {
        colors: net
            .iter()
            .map(|v| {
                Some(
                    if v.unwrap() >= 0.0 {
                        "#ef5350"
                    } else {
                        "#26a69a"
                    }
                    .to_string(),
                )
            })
            .collect(),
        values: net,
        options: HistogramOptions::default(),
    }]);
    c.set_lines(vec![Line {
        values: (0..n).map(|i| Some(1000.0 + i as f64)).collect(),
        options: LineOptions {
            left_scale: true,
            ..LineOptions::moving_average("#888")
        },
    }]);
    c.fit_content();
    let f = c.render();
    let rects = |color: &str| {
        f.pane
            .iter()
            .filter(|p| matches!(p, Prim::Rect { color: c, .. } if c == color))
            .count()
    };
    assert_eq!((rects("#ef5350"), rects("#26a69a")), (10, 10));
    let texts = |p: &[Prim]| {
        p.iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let right = texts(&f.price_axis);
    let left = texts(&f.left_axis);
    // 右軸有負的（淨賣超），左軸是 1000 上下的收盤
    assert!(
        right
            .iter()
            .any(|t| t.starts_with('−') || t.starts_with('-')),
        "{right:?}"
    );
    assert!(left.iter().all(|t| t.starts_with("10")), "{left:?}");
    assert!(!left.is_empty());
}
