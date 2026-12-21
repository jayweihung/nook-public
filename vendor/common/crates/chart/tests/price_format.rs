//! K 棒價格格式可以換（App 價格軸要千分位、不要 .00）：給了 `CandlestickOptions.price_format` 價格軸就用它。
use common_chart::chart::{Bar, Chart, ChartOptions, Theme};
use common_chart::formatters::Formatter;
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::Prim;

fn axis_texts(format: Option<Formatter>) -> Vec<String> {
    let mut o = ChartOptions::default();
    o.candlestick.price_format = format;
    let mut chart = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    chart.set_data(
        (0..30)
            .map(|i| {
                let c = 50_000.0 + 40.0 * i as f64;
                Bar {
                    time: HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap(),
                    open: c,
                    high: c + 20.0,
                    low: c - 20.0,
                    close: c,
                    volume: 1.0,
                }
            })
            .collect(),
    );
    chart
        .render()
        .price_axis
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn candle_price_format_overrides_axis_labels() {
    let def = axis_texts(None);
    assert!(def.iter().all(|t| t.ends_with(".00")), "{def:?}");
    let own = axis_texts(Some(Formatter::custom(1.0, |v| format!("<{v:.0}>"))));
    assert!(
        !own.is_empty() && own.iter().all(|t| t.starts_with('<') && !t.contains('.')),
        "{own:?}"
    );
}

/// 欣興那種：60 根從 484.5 漲到 1400（量價排行 K 線格 288×252）
fn wide_axis(o: ChartOptions) -> Vec<String> {
    let mut chart = Chart::new(o, Box::new(FixedWidthMeasurer), 288.0, 252.0);
    chart.set_data(
        (0..60)
            .map(|i| {
                let c = 484.5 + (1400.0 - 484.5) * i as f64 / 59.0;
                Bar {
                    time: HorzTime::Timestamp(1_767_225_600 + i * 86_400),
                    open: c,
                    high: c,
                    low: c,
                    close: c,
                    volume: 1.0,
                }
            })
            .collect(),
    );
    chart.set_visible_logical_range(-0.5, 59.5);
    chart
        .render()
        .price_axis
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn tickmarks_formatter_gets_whole_axis() {
    let mut o = ChartOptions::quarktech(Theme::Dark);
    // 逐值：≥ 500 整數、其他 1 位（App 照台股跳動）→ 同一軸混；整串：照最大的那個一起決定
    let dp = |v: f64| if v >= 500.0 { 0 } else { 1 };
    o.candlestick.price_format = Some(Formatter::custom_with_tickmarks(
        0.01,
        move |v| format!("{v:.*}", dp(v)),
        move |vs| {
            let d = dp(vs.iter().copied().fold(f64::MIN, f64::max));
            vs.iter().map(|v| format!("{v:.d$}")).collect()
        },
    ));
    let t = wide_axis(o);
    assert!(t.iter().any(|s| s.parse::<f64>().unwrap() < 500.0), "{t:?}");
    assert!(t.iter().all(|s| !s.contains('.')), "{t:?}");
}

#[test]
fn no_bottom_margin_marks_stops_at_data_low() {
    let site = wide_axis(ChartOptions::quarktech(Theme::Dark));
    let low = |t: &[String]| {
        t.iter()
            .map(|s| s.parse::<f64>().unwrap())
            .fold(f64::MAX, f64::min)
    };
    assert!(low(&site) < 484.5, "網站原樣標進量區 {site:?}");
    let mut o = ChartOptions::quarktech(Theme::Dark);
    o.right_price_scale.no_bottom_margin_marks = true;
    let app = wide_axis(o);
    assert!(low(&app) >= 484.5, "{app:?}");
}
