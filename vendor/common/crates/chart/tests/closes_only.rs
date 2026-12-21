//! 只有收盤價的資料（港股指數正式站只給 {t,c}，qt-core 補成 o=h=l=c）畫成收盤線，不畫一排橫線 K 棒（#143）
use common_chart::chart::{Bar, Chart, ChartOptions, Theme};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::Prim;

fn pane(flat: bool) -> (Vec<Prim>, ChartOptions) {
    let o = ChartOptions::quarktech(Theme::Dark);
    let mut c = Chart::new(o.clone(), Box::new(FixedWidthMeasurer), 640.0, 400.0);
    let day = |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
    c.set_data(
        (0..8)
            .map(|i| {
                let close = 100.0 + (i % 3) as f64;
                let d = if flat { 0.0 } else { 2.0 };
                Bar {
                    time: day(i),
                    open: close - d / 2.0,
                    high: close + d,
                    low: close - d,
                    close,
                    volume: 0.0,
                }
            })
            .collect(),
    );
    c.fit_content();
    (c.render().pane, o)
}

fn candle_rects(p: &[Prim], o: &ChartOptions) -> usize {
    let k = &o.candlestick;
    p.iter()
        .filter(|p| matches!(p, Prim::Rect { color, .. } if *color == k.up_color || *color == k.down_color))
        .count()
}

fn close_line(p: &[Prim], o: &ChartOptions) -> bool {
    p.iter().any(|p| matches!(p, Prim::Stroke { path, color, .. } if path.len() >= 8 && *color == o.text_color))
}

#[test]
fn close_only_bars_draw_as_a_line() {
    let (p, o) = pane(true);
    assert_eq!(candle_rects(&p, &o), 0);
    assert!(close_line(&p, &o));
    // 一般 K 棒照畫
    let (p, o) = pane(false);
    assert!(candle_rects(&p, &o) > 0);
    assert!(!close_line(&p, &o));
}
