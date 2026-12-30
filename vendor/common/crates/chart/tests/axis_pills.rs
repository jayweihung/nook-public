//! 價格軸膠囊的值取畫面最右邊那根（網站 valueAtVisibleRight）。資料在這裡造，預期值手算。
use common_chart::chart::{
    AxisPill, Bar, Chart, ChartOptions, ColorPaint, Histogram, HistogramOptions, Line, LineOptions,
    PillValue, VolumeProfile, VpLevel, VpMode,
};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::{PathOp, Prim};

/// 粗體字的 Prim 就是膠囊上的價格
fn pill_values(frame: &common_chart::chart::Frame) -> Vec<String> {
    let mut v: Vec<String> = frame
        .overlay
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, font, .. } if font.starts_with("600 ") => Some(text.clone()),
            _ => None,
        })
        .collect();
    v.sort();
    v
}

fn chart30() -> Chart {
    let mut chart = Chart::new(
        ChartOptions::default(),
        Box::new(FixedWidthMeasurer),
        640.0,
        400.0,
    );
    chart.set_data(bars30());
    chart
}

/// 收盤 100、101…129
fn bars30() -> Vec<Bar> {
    (0..30)
        .map(|i| {
            let c = 100.0 + i as f64;
            Bar {
                time: HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap(),
                open: c,
                high: c + 1.0,
                low: c - 1.0,
                close: c,
                volume: 1.0,
            }
        })
        .collect()
}

#[test]
fn pills_follow_right_edge_bar() {
    let mut chart = chart30();
    chart.set_lines(vec![Line {
        values: (0..30)
            .map(|i| (i >= 10).then_some(200.5 + i as f64))
            .collect(),
        options: LineOptions::moving_average("#2196f3"),
    }]);
    let pill = |label: &str, value| AxisPill {
        label: label.into(),
        color: "#ff9800".into(),
        value,
        emphasis: false,
        outline_on: None,
        format: None,
    };
    chart.set_axis_pills(vec![
        pill("現價", PillValue::Close),
        pill("MA", PillValue::Line(0)),
        pill("昨收", PillValue::Fixed(150.0)),
        pill("沒這條", PillValue::Line(5)),
    ]);
    chart.fit_content();
    assert_eq!(pill_values(&chart.render()), ["129", "150", "229.5"]);
    // 捲回去：右緣是第 15 根
    chart.set_visible_logical_range(0.0, 14.5);
    assert_eq!(pill_values(&chart.render()), ["115", "150", "215.5"]);
    // 右緣在線的暖機期：網站找不到就用最後一筆
    chart.set_visible_logical_range(0.0, 5.5);
    assert_eq!(pill_values(&chart.render()), ["106", "150", "229.5"]);
    // 沒設膠囊就不畫
    chart.set_axis_pills(Vec::new());
    assert!(chart.render().overlay.is_empty());
}

/// 量價分布畫在膠囊下面，價位跟膠囊用同一個價格軸換 y（同一個價位，長條中心 = 膠囊中心）
#[test]
fn volume_profile_under_pills_same_scale() {
    let mut chart = chart30();
    chart.set_volume_profile(Some(VolumeProfile {
        levels: vec![VpLevel {
            price: 115.0,
            total_volume: 10.0,
            buy_volume: 6.0,
            sell_volume: 4.0,
        }],
        mode: VpMode::Tick,
        up_color: "#ef5350".into(),
        down_color: "#26a69a".into(),
        accent_color: "#2962ff".into(),
    }));
    chart.set_axis_pills(vec![AxisPill {
        label: "POC".into(),
        color: "#ff9800".into(),
        value: PillValue::Fixed(115.0),
        emphasis: false,
        outline_on: None,
        format: None,
    }]);
    chart.fit_content();
    let f = chart.render();
    let layout = f.layout;
    let rects: Vec<(f64, f64, f64, f64)> = f
        .overlay
        .iter()
        .take_while(|p| matches!(p, Prim::Rect { .. }))
        .map(|p| match p {
            Prim::Rect { x, y, w, h, .. } => (*x, *y, *w, *h),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(rects.len(), 2, "{:?}", f.overlay);
    // 賣貼圖區右緣、買接在左邊；最大量就是這一條 → 兩條加起來 = 長條區寬（640 < 768 → 12%）
    let hw = layout.pane_width * 0.12;
    assert!((rects[0].0 + rects[0].2 - layout.pane_width).abs() < 1e-9);
    assert!(
        (rects[0].2 + rects[1].2 - hw).abs() < 1e-9,
        "{rects:?} {hw}"
    );
    let pill_y = f.overlay.iter().rev().find_map(|p| match p {
        Prim::Text { y, .. } => Some(*y),
        _ => None,
    });
    assert_eq!(Some(rects[0].1 + 6.0), pill_y);
}

/// 副圖 pane（set_times＋set_lines，沒有 K 棒）也畫線的膠囊；現價膠囊沒有 K 棒就不畫
#[test]
fn pills_on_pane_without_candles() {
    let mut chart = Chart::new(
        ChartOptions::default(),
        Box::new(FixedWidthMeasurer),
        640.0,
        200.0,
    );
    chart.set_times(
        (0..30)
            .map(|i| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap())
            .collect(),
    );
    chart.set_lines(vec![Line {
        values: (0..30).map(|i| Some(i as f64 - 10.5)).collect(),
        options: LineOptions::moving_average("#2196f3"),
    }]);
    chart.set_axis_pills(vec![
        AxisPill {
            label: "DIF".into(),
            color: "#2196f3".into(),
            value: PillValue::Line(0),
            emphasis: false,
            outline_on: None,
            format: None,
        },
        AxisPill {
            label: "現價".into(),
            color: "#ff9800".into(),
            value: PillValue::Close,
            emphasis: true,
            outline_on: None,
            format: None,
        },
    ]);
    chart.fit_content();
    assert_eq!(pill_values(&chart.render()), ["18.5"]);
    chart.set_visible_logical_range(0.0, 14.5);
    assert_eq!(pill_values(&chart.render()), ["4.5"]);
}

/// 掛在線上的價格線也算命中那條線（副圖的 0 軸）：線在 0 和 100，價格線 50 在圖區中間，
/// 圖區中間那段只有價格線命中得到
#[test]
fn price_line_on_line_hits_that_line() {
    use common_chart::chart::{PriceLine, Source};
    let build = |with_line: bool| {
        let mut chart = Chart::new(
            ChartOptions::default(),
            Box::new(FixedWidthMeasurer),
            640.0,
            300.0,
        );
        chart.set_times(
            (0..30)
                .map(|i| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap())
                .collect(),
        );
        chart.set_lines(
            [0.0, 100.0]
                .iter()
                .map(|&v| Line {
                    values: vec![Some(v); 30],
                    options: LineOptions::moving_average("#2196f3"),
                })
                .collect(),
        );
        if with_line {
            chart.set_price_lines(vec![PriceLine {
                price: 50.0,
                series: Source::Line(0),
                ..Default::default()
            }]);
        }
        chart.fit_content();
        chart.render();
        chart
    };
    let hits = |mut chart: Chart| -> Vec<Option<Source>> {
        (100..160)
            .map(|y| chart.hit_test(300.0, y as f64))
            .collect()
    };
    assert!(hits(build(true)).contains(&Some(Source::Line(0))));
    assert!(hits(build(false)).iter().all(Option::is_none));
}

/// 膠囊帶自己的格式（網站 fmt2 保留尾 0、fmt1、OBV 的 K／M）；沒給照預設（去尾 0）
#[test]
fn pill_format_per_pill() {
    use common_chart::formatters::Formatter;
    let mut chart = chart30();
    let pill = |label: &str, value, format| AxisPill {
        label: label.into(),
        color: "#ff9800".into(),
        value,
        emphasis: false,
        outline_on: None,
        format,
    };
    chart.set_axis_pills(vec![
        pill(
            "fmt2",
            PillValue::Fixed(24.7),
            Some(Formatter::price(2, 0.01)),
        ),
        pill(
            "fmt1",
            PillValue::Fixed(31.71),
            Some(Formatter::price(1, 0.1)),
        ),
        pill(
            "obv",
            PillValue::Fixed(5_803_395_328.0),
            Some(Formatter::custom(1.0, |v| format!("{:.2}B", v / 1e9))),
        ),
        pill("預設", PillValue::Fixed(24.7), None),
    ]);
    chart.fit_content();
    assert_eq!(
        pill_values(&chart.render()),
        ["24.7", "24.70", "31.7", "5.80B"]
    );
}

/// 左邊膠囊（網站 AxisPills `axis: 'left'`）：貼整張圖左緣往內 3px（overlay 從圖區左緣起算，所以是 3 − 左軸寬），
/// y 照那條線自己的價格軸（左軸）＝線在圖區畫到的最後一點
#[test]
fn left_pills_on_left_scale() {
    let mut opts = ChartOptions::default();
    opts.left_price_scale.visible = true;
    let mut chart = Chart::new(opts, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    chart.set_data(bars30());
    chart.set_lines(vec![Line {
        values: (0..30).map(|i| Some(i as f64 * 0.5 - 3.0)).collect(),
        options: LineOptions {
            left_scale: true,
            ..LineOptions::moving_average("#2196f3")
        },
    }]);
    let pill = |label: &str, value| AxisPill {
        label: label.into(),
        color: "#2196f3".into(),
        value,
        emphasis: false,
        outline_on: None,
        format: None,
    };
    chart.set_left_axis_pills(vec![pill("ROE", PillValue::Line(0))]);
    chart.set_axis_pills(vec![pill("右", PillValue::Line(0))]);
    chart.fit_content();
    let f = chart.render();
    let law = f.layout.left_axis_width;
    assert!(law > 0.0);
    let line_end = f
        .pane
        .iter()
        .find_map(|p| match p {
            Prim::Stroke { path, color, .. } if color == "#2196f3" => match path.last() {
                Some(common_chart::render::PathOp::LineTo(_, y)) => Some(*y),
                _ => None,
            },
            _ => None,
        })
        .expect("線");
    let pills: Vec<(f64, f64)> = f
        .overlay
        .iter()
        .filter_map(|p| match p {
            Prim::Fill { path, .. } => match path.first() {
                Some(common_chart::render::PathOp::RoundRect(x, y, ..)) => Some((*x, *y)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    // 先左後右；左右同一個值、各自去重疊，y 一樣
    assert_eq!(pills.len(), 2, "{:?}", f.overlay);
    assert_eq!(pills[0].0, 3.0 - law);
    assert!(pills[1].0 > f.layout.pane_width);
    assert_eq!(pills[0].1, pills[1].1);
    assert_eq!(pills[0].1 + 9.0, line_end);
    assert_eq!(pill_values(&f), ["11.5", "11.5"]);
}

/// 只有線、沒有 K 棒的圖（ETF 走勢、集保集中度）：畫線查詢不能 panic（first_bar 照時間點數，bars 是空的），
/// 畫線只畫在 K 棒圖上，所以都回 None
#[test]
fn drawing_queries_without_candles() {
    let mut chart = Chart::new(
        ChartOptions::default(),
        Box::new(FixedWidthMeasurer),
        640.0,
        300.0,
    );
    chart.set_times(
        (0..30)
            .map(|i| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap())
            .collect(),
    );
    chart.set_lines(vec![Line {
        values: (0..30).map(|i| Some(i as f64)).collect(),
        options: LineOptions::moving_average("#2196f3"),
    }]);
    chart.fit_content();
    chart.render();
    assert_eq!(chart.drawing_at(300.0, 150.0), None);
    assert_eq!(chart.drawing_handle_at(300.0, 150.0), None);
    assert!(chart.drawing_point_at(300.0, 150.0).is_none());
}

/// 跟膠囊上下重疊的刻度字不畫（膠囊比刻度字窄，疊著會露出半截）；其他刻度照畫
#[test]
fn ticks_under_pill_hidden() {
    let axis_texts = |c: &mut Chart| -> Vec<String> {
        c.render()
            .price_axis
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    let mut chart = chart30();
    chart.fit_content();
    let all = axis_texts(&mut chart);
    let tick = all
        .iter()
        .find(|t| t.parse::<f64>().is_ok_and(|v| v > 105.0 && v < 125.0))
        .expect("中間要有刻度")
        .clone();
    chart.set_axis_pills(vec![AxisPill {
        label: "現".into(),
        color: "#26a69a".into(),
        value: PillValue::Fixed(tick.parse().unwrap()),
        emphasis: true,
        outline_on: None,
        format: None,
    }]);
    let want: Vec<String> = all.iter().filter(|t| **t != tick).cloned().collect();
    assert_eq!(axis_texts(&mut chart), want);
}

fn fixed(label: &str, v: f64) -> AxisPill {
    AxisPill {
        label: label.into(),
        color: "#26a69a".into(),
        value: PillValue::Fixed(v),
        emphasis: false,
        outline_on: None,
        format: None,
    }
}

/// pills_in_axis：標題太長放不下價格軸那欄的，只寫價格、整顆待在價格軸裡
#[test]
fn pill_stays_in_axis_column() {
    let run = |in_axis: bool| {
        let o = ChartOptions {
            pills_in_axis: in_axis,
            ..Default::default()
        };
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
        c.set_data(bars30());
        c.fit_content();
        c.set_axis_pills(vec![fixed("偏貴 26.2 倍", 115.0)]);
        let f = c.render();
        let pane_w = f.layout.pane_width;
        let texts: Vec<(String, f64)> = f
            .overlay
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, x, .. } => Some((text.clone(), *x)),
                _ => None,
            })
            .collect();
        (pane_w, texts)
    };
    let (w, site) = run(false);
    assert!(site.iter().any(|(t, x)| t == "偏貴 26.2 倍" && *x < w));
    let (w, app) = run(true);
    assert_eq!(app.len(), 1, "{app:?}");
    assert_eq!(app[0].0, "115");
    // 左右留白 6：價格字從價格軸欄裡面開始
    assert!(app[0].1 >= w + 6.0, "{} < {w}", app[0].1);
}

/// pills_min_ticks：膠囊把刻度蓋到剩不到 3 個時，從清單後面拿掉膠囊，拿到剛好夠就停（多留一顆就不夠 3 個）
#[test]
fn pills_dropped_to_keep_ticks() {
    // take：只放清單前幾顆（None 全放）
    let run = |min: usize, take: Option<usize>| {
        let mut o = ChartOptions {
            pills_min_ticks: min,
            ..Default::default()
        };
        // 價格軸上只數刻度：最新價標籤（也是數字）關掉
        o.candlestick.last_value_visible = false;
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
        c.set_data(bars30());
        c.fit_content();
        let ticks: Vec<f64> = c
            .render()
            .price_axis
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => text.parse().ok(),
                _ => None,
            })
            .collect();
        // 每個刻度上都放一顆
        let n = take.unwrap_or(ticks.len());
        c.set_axis_pills(ticks.iter().take(n).map(|&v| fixed("壓", v)).collect());
        let f = c.render();
        let left = f
            .price_axis
            .iter()
            .filter(|p| matches!(p, Prim::Text { text, .. } if text.parse::<f64>().is_ok()))
            .count();
        let first = format!("{}", ticks[0]);
        let pv = pill_values(&f);
        (ticks.len(), left, pv.len(), pv.contains(&first))
    };
    let (n, left, pills, _) = run(0, None);
    assert!(n >= 5, "{n}");
    assert!(left < 3, "{left}");
    assert_eq!(pills, n);
    let (_, left, pills, first_kept) = run(3, None);
    assert!(left >= 3, "{left}");
    // 只拿掉後面的：還有膠囊，清單第一顆（最重要）還在
    assert!(pills > 0 && pills < n, "{pills}");
    assert!(first_kept);
    // 沒有多拿：前 pills+1 顆都放的話刻度就不到 3 個
    let (_, left, ..) = run(0, Some(pills + 1));
    assert!(left < 3, "{left}");
}

/// `pill_font_size: 11`：膠囊的字 11px（現價 12px），網站 10px
#[test]
fn pill_font_size_option() {
    let fonts = |fs: f64| {
        let o = ChartOptions {
            pill_font_size: fs,
            ..Default::default()
        };
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
        c.set_data(bars30());
        c.fit_content();
        c.set_axis_pills(vec![fixed("壓", 110.0)]);
        c.render()
            .overlay
            .iter()
            .filter_map(|p| match p {
                Prim::Text { font, .. } => Some(font.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(fonts(10.0).iter().all(|f| f.contains("10px")));
    let app = fonts(11.0);
    assert_eq!(app.len(), 2);
    assert!(app.iter().all(|f| f.contains("11px")), "{app:?}");
}

/// price_labels_inside：最上、最下會被切半的刻度字推進圖區，不是拿掉（矮的副圖拿掉會只剩一個 0）
#[test]
fn edge_price_labels_pushed_inside() {
    let run = |inside: bool| {
        let mut o = ChartOptions {
            price_labels_inside: inside,
            ..Default::default()
        };
        // 不留上下邊（截頂的副圖就是這樣）：最高 130、最低 99 的刻度貼在緣上
        o.right_price_scale.scale_margins_top = 0.0;
        o.right_price_scale.scale_margins_bottom = 0.0;
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
        c.set_data(bars30());
        c.fit_content();
        let f = c.render();
        let ph = f.layout.pane_height;
        let ys: Vec<f64> = f
            .price_axis
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, y, .. } if text.parse::<f64>().is_ok() => Some(*y),
                _ => None,
            })
            .collect();
        (ys, ph)
    };
    let (site, ph) = run(false);
    let (app, _) = run(true);
    assert_eq!(site.len(), app.len(), "一個都不拿掉");
    // 字高 12：中心至少離上下緣 6
    assert!(
        app.iter()
            .all(|&y| (6.0 - 1.0..=ph - 6.0 + 1.0).contains(&y)),
        "{app:?} {ph}"
    );
    assert!(
        site.iter().any(|&y| y < 5.0 || y > ph - 5.0),
        "這組資料要有貼邊的刻度：{site:?}"
    );
}

/// App 矮副圖（外資買賣超，圖區 72px）：照 lightweight-charts 的間距只排得出 0 一個刻度；min_tick_marks 3 時縮小間距排出 3 個
#[test]
fn short_pane_gets_min_tick_marks() {
    let run = |min: usize| {
        let mut o = ChartOptions::default();
        o.right_price_scale.min_tick_marks = min;
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 100.0);
        c.set_times(
            (0..60)
                .map(|i| HorzTime::Timestamp(1_600_000_000 + i * 86400))
                .collect(),
        );
        c.set_histograms(vec![Histogram {
            values: (0..60)
                .map(|i| Some(if i % 2 == 0 { 115000.0 } else { -110000.0 }))
                .collect(),
            colors: Vec::new(),
            options: HistogramOptions::default(),
        }]);
        c.fit_content();
        let f = c.render();
        f.price_axis
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, y, .. } => Some((text.clone(), *y)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let site = run(0);
    assert_eq!(
        site.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(),
        ["0.00"],
        "{site:?}"
    );
    let app = run(3);
    assert_eq!(
        app.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(),
        ["−100000.00", "0.00", "100000.00"],
        "{app:?}"
    );
    // 字高 12：間距至少 1.2 個字高
    assert!(
        app.windows(2).all(|w| (w[1].1 - w[0].1).abs() >= 14.0),
        "{app:?}"
    );
}

/// dropped_pills_in_pane：pills_min_ticks 拿掉的膠囊改畫在圖區右緣（標題照寫），價格軸照樣留 3 個刻度
#[test]
fn dropped_pills_drawn_in_pane() {
    let o = ChartOptions {
        pills_min_ticks: 3,
        dropped_pills_in_pane: true,
        ..Default::default()
    };
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    c.set_data(bars30());
    c.fit_content();
    let ticks: Vec<f64> = c
        .render()
        .price_axis
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => text.parse().ok(),
            _ => None,
        })
        .collect();
    c.set_axis_pills(ticks.iter().map(|&v| fixed("壓", v)).collect());
    let f = c.render();
    let left = f
        .price_axis
        .iter()
        .filter(|p| matches!(p, Prim::Text { text, .. } if text.parse::<f64>().is_ok()))
        .count();
    assert!(left >= 3, "{left}");
    // 每顆都畫出來（值、標題都在）
    assert_eq!(pill_values(&f).len(), ticks.len());
    let labels: Vec<f64> = f
        .overlay
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, x, .. } if text == "壓" => Some(*x),
            _ => None,
        })
        .collect();
    assert_eq!(labels.len(), ticks.len());
    // 有的在價格軸，有的在圖區裡
    let pw = f.layout.pane_width;
    assert!(
        labels.iter().any(|&x| x >= pw) && labels.iter().any(|&x| x < pw - 20.0),
        "{labels:?} {pw}"
    );
}

/// set_pane_pills：固定畫在圖區，沒開 dropped_pills_in_pane 也畫；價格怎麼拖都不算軸寬、軸上的刻度一個不少
#[test]
fn pane_pills_stay_in_pane_and_take_no_axis_width() {
    let mut c = chart30();
    c.set_axis_pills(vec![fixed("現", 120.0)]);
    let ticks = |c: &mut Chart| {
        c.render()
            .price_axis
            .iter()
            .filter(|p| matches!(p, Prim::Text { text, .. } if text.parse::<f64>().is_ok()))
            .count()
    };
    let (width, before) = (c.pills_axis_width(false), ticks(&mut c));
    for v in [105.0, 120.0, 128.0] {
        c.set_pane_pills(vec![fixed("停損 −36,000（−3.0%）", v)]);
        assert_eq!(c.pills_axis_width(false), width, "{v}");
        let f = c.render();
        let x = f
            .overlay
            .iter()
            .find_map(|p| match p {
                Prim::Text { text, x, .. } if text.starts_with("停損") => Some(*x),
                _ => None,
            })
            .expect("畫出來");
        assert!(x < f.layout.pane_width, "{x} {}", f.layout.pane_width);
        assert_eq!(pill_values(&f).len(), 2);
    }
    // 120 那裡跟現價同價位時刻度本來就被軸上的現價蓋住；圖區的膠囊不再多蓋
    c.set_pane_pills(vec![fixed("停損", 105.0)]);
    assert_eq!(ticks(&mut c), before);
    c.set_pane_pills(Vec::new());
    assert_eq!(pill_values(&c.render()).len(), 1);
}

/// 移進圖區的膠囊不蓋最新幾根：沿著自己的價位往左，停在第一個不碰到 K 棒的位置；前面沒東西的留在價格軸旁邊
#[test]
fn in_pane_pill_slides_off_latest_bars() {
    let o = ChartOptions {
        pills_min_ticks: 100,
        dropped_pills_in_pane: true,
        ..Default::default()
    };
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    // 前 40 根在 100 附近，最後 20 根在 120 附近
    c.set_data(
        (0..60)
            .map(|i| {
                let v = if i < 40 { 100.0 } else { 120.0 };
                Bar {
                    time: HorzTime::Timestamp(1_600_000_000 + i * 86400),
                    open: v,
                    high: v + 2.0,
                    low: v - 2.0,
                    close: v,
                    volume: 0.0,
                }
            })
            .collect(),
    );
    c.fit_content();
    // pills_min_ticks 100：刻度再多也不夠，全部移進圖區
    c.set_axis_pills(vec![fixed("撞", 120.0), fixed("空", 110.0)]);
    let f = c.render();
    let x_of = |label: &str| {
        f.overlay
            .iter()
            .find_map(|p| match p {
                Prim::Text { text, x, .. } if text == label => Some(*x),
                _ => None,
            })
            .unwrap()
    };
    let pw = f.layout.pane_width;
    let bar40 = c.time_scale().index_to_coordinate(40);
    assert!(x_of("撞") < bar40 - 20.0, "{} {bar40}", x_of("撞"));
    // 不會滑到最左邊：停在第一個空位
    assert!(x_of("撞") > bar40 - 100.0, "{} {bar40}", x_of("撞"));
    assert!(x_of("空") > pw - 100.0, "{} {pw}", x_of("空"));
}

/// 移進圖區的膠囊：最遠到圖寬一半、不進 App 的保留區、原位還空著就不動；軸寬查詢放得下標題
#[test]
fn in_pane_pill_limits() {
    let chart = |low: i64| {
        let o = ChartOptions {
            pills_min_ticks: 100,
            dropped_pills_in_pane: true,
            ..Default::default()
        };
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
        // 前 low 根在 100 附近，後面在 120 附近
        c.set_data(
            (0..60)
                .map(|i| {
                    let v = if i < low { 100.0 } else { 120.0 };
                    Bar {
                        time: HorzTime::Timestamp(1_600_000_000 + i * 86400),
                        open: v,
                        high: v + 2.0,
                        low: v - 2.0,
                        close: v,
                        volume: 0.0,
                    }
                })
                .collect(),
        );
        c.fit_content();
        c
    };
    let x_of = |c: &mut Chart| {
        c.render()
            .overlay
            .iter()
            .find_map(|p| match p {
                Prim::Text { text, x, .. } if text == "撞" => Some(*x),
                _ => None,
            })
            .unwrap()
    };
    // 只有最左邊 10 根那段空著：超過一半，不滑過去，留在價格軸旁邊
    let mut c = chart(10);
    c.set_axis_pills(vec![fixed("撞", 120.0)]);
    let x = x_of(&mut c);
    let pw = c.layout().pane_width;
    assert!(x > pw - 100.0, "{x} {pw}");
    // 標題＋數字放得下：離右緣 3＋左右留白 12＋間隔 4＋字
    let need = c.pills_axis_width(false);
    assert!(need > pw - x && need < 100.0, "{need} {x} {pw}");
    assert_eq!(c.pills_axis_width(true), 0.0);

    // 右邊都空著時在軸旁；軸旁給保留區就讓開
    let mut c = chart(60);
    c.set_axis_pills(vec![fixed("撞", 101.0)]);
    c.set_axis_pills(vec![fixed("撞", 103.0)]);
    c.set_pill_keepout(vec![[pw - 60.0, 0.0, pw, 400.0]]);
    let x = x_of(&mut c);
    assert!(x < pw - 60.0, "{x} {pw}");
    // 保留區拿掉：原位還空著就不動
    c.set_pill_keepout(Vec::new());
    assert_eq!(x_of(&mut c), x);
}

/// 整排都蓋得到 K 棒時（手機橫屏的支撐、關口）：圖中間只少蓋幾根不值得滑過去，留在價格軸附近
#[test]
fn in_pane_pill_stays_near_axis_when_nothing_is_clean() {
    let o = ChartOptions {
        pills_min_ticks: 100,
        dropped_pills_in_pane: true,
        ..Default::default()
    };
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    // 每根都跨過 120，只有中間三根（第 32～34 根）在下面
    c.set_data(
        (0..60)
            .map(|i| {
                let v = if (32..35).contains(&i) { 100.0 } else { 120.0 };
                Bar {
                    time: HorzTime::Timestamp(1_600_000_000 + i * 86400),
                    open: v,
                    high: v + 2.0,
                    low: v - 2.0,
                    close: v,
                    volume: 0.0,
                }
            })
            .collect(),
    );
    c.fit_content();
    c.set_axis_pills(vec![fixed("撞", 120.0)]);
    let f = c.render();
    let x = f
        .overlay
        .iter()
        .find_map(|p| match p {
            Prim::Text { text, x, .. } if text == "撞" => Some(*x),
            _ => None,
        })
        .unwrap();
    let pw = f.layout.pane_width;
    assert!(x > pw - 100.0, "{x} {pw}");
}

/// 左軸也能設最小寬
#[test]
fn left_axis_min_width() {
    let mut o = ChartOptions::default();
    o.left_price_scale.visible = true;
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    c.set_data(bars30());
    c.set_left_axis_min_width(120.0);
    c.fit_content();
    assert_eq!(c.render().layout.left_axis_width, 120.0);
}

/// 1101 投信副圖：最上面的「1萬」貼著上一塊外資的「−5萬」。上緣留給資訊列（set_min_top_px）時，離緣不到一個字高的刻度不標
#[test]
fn no_tick_at_top_edge_above_legend_row() {
    let run = |top: f64| {
        let mut o = ChartOptions {
            price_labels_inside: true,
            ..Default::default()
        };
        o.right_price_scale.scale_margins_top = 0.25;
        o.right_price_scale.scale_margins_bottom = 0.05;
        o.right_price_scale.min_tick_marks = 3;
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 136.0);
        c.set_times(
            (0..60)
                .map(|i| HorzTime::Timestamp(1_600_000_000 + i * 86400))
                .collect(),
        );
        c.set_histograms(vec![Histogram {
            values: (0..60)
                .map(|i| Some(if i % 2 == 0 { 6500.0 } else { -7200.0 }))
                .collect(),
            colors: Vec::new(),
            options: HistogramOptions::default(),
        }]);
        c.set_min_top_px(top);
        c.fit_content();
        c.render()
            .price_axis
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, y, .. } => Some((text.clone(), *y)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let names = |v: &[(String, f64)]| v.iter().map(|t| t.0.clone()).collect::<Vec<_>>();
    // 上緣留白一樣是 25%（大於 20px），只差有沒有設資訊列
    let (site, app) = (run(0.0), run(20.0));
    assert_eq!(
        names(&site),
        ["−5000.00", "0.00", "5000.00", "10000.00"],
        "{site:?}"
    );
    assert_eq!(names(&app), ["−5000.00", "0.00", "5000.00"], "{app:?}");
}

/// `PillValue::LineLast`：那條線最後一個有值的點，捲回歷史也不變（TradingView 指標標籤）；`Line` 跟著右緣走
#[test]
fn line_last_pill_ignores_scroll() {
    let mut chart = Chart::new(
        ChartOptions::default(),
        Box::new(FixedWidthMeasurer),
        640.0,
        200.0,
    );
    chart.set_times(
        (0..30)
            .map(|i| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap())
            .collect(),
    );
    // 最後兩點沒有值：最後一個有值的是第 27 點 = 16.5
    chart.set_lines(vec![Line {
        values: (0..30)
            .map(|i| (i < 28).then_some(i as f64 - 10.5))
            .collect(),
        options: LineOptions::moving_average("#2196f3"),
    }]);
    let pill = |value| AxisPill {
        label: "VWAP".into(),
        color: "#2196f3".into(),
        value,
        emphasis: false,
        outline_on: None,
        format: None,
    };
    chart.set_axis_pills(vec![pill(PillValue::LineLast(0))]);
    chart.fit_content();
    assert_eq!(pill_values(&chart.render()), ["16.5"]);
    chart.set_visible_logical_range(0.0, 14.5);
    assert_eq!(pill_values(&chart.render()), ["16.5"]);
    chart.set_axis_pills(vec![pill(PillValue::Line(0))]);
    assert_eq!(pill_values(&chart.render()), ["4.5"]);
    // 沒這條線：不畫
    chart.set_axis_pills(vec![pill(PillValue::LineLast(3))]);
    assert!(pill_values(&chart.render()).is_empty());
}

/// pills_keep_alternate_ticks：三顆膠囊擠在中間三個相鄰刻度上，從清單後面拿掉到相鄰兩個刻度不會都被蓋（現價附近看得出一格多少）
#[test]
fn pills_keep_alternate_ticks_visible() {
    let run = |alternate: bool| {
        let o = ChartOptions {
            pills_keep_alternate_ticks: alternate,
            ..Default::default()
        };
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
        c.set_data(bars30());
        c.fit_content();
        let axis = |f: &common_chart::chart::Frame| -> Vec<String> {
            f.price_axis
                .iter()
                .filter_map(|p| match p {
                    Prim::Text { text, .. } if text.parse::<f64>().is_ok() => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        let ticks = axis(&c.render());
        let m = ticks.len() / 2;
        let v = |i: usize| ticks[i].parse::<f64>().unwrap();
        // 清單順序＝重要性：中間那顆最重要
        c.set_axis_pills(vec![
            fixed("現", v(m)),
            fixed("壓", v(m - 1)),
            fixed("撐", v(m + 1)),
        ]);
        let f = c.render();
        (ticks.clone(), m, axis(&f), pill_values(&f))
    };
    let (ticks, m, shown, pills) = run(false);
    assert!(ticks.len() >= 5, "{ticks:?}");
    assert_eq!(pills.len(), 3);
    for t in &ticks[m - 1..=m + 1] {
        assert!(!shown.contains(t), "{shown:?}");
    }
    let (_, _, shown, pills) = run(true);
    // 拿掉「撐」還是兩個相鄰被蓋，再拿掉「壓」：只剩現價那顆，上下的刻度都看得到
    assert_eq!(pills.len(), 1, "{pills:?}");
    assert_eq!(
        pills[0].parse::<f64>().unwrap(),
        ticks[m].parse::<f64>().unwrap()
    );
    assert!(
        shown.contains(&ticks[m - 1]) && shown.contains(&ticks[m + 1]),
        "{shown:?}"
    );
}

/// 刻度字跟膠囊上下差不到「半顆膠囊 9 ＋ 半個字高 6」＝15px 才算被蓋到（不畫）：差 14 不畫、差 16 照畫
#[test]
fn tick_hidden_only_within_half_pill_plus_half_font() {
    use common_chart::chart::Source;
    let shown = |dy: f64| {
        let mut o = ChartOptions::default();
        o.candlestick.last_value_visible = false;
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
        c.set_data(bars30());
        c.fit_content();
        c.render();
        let y = c.series_price_to_y(Source::Candles, 112.0).unwrap();
        let v = c.series_y_to_price(Source::Candles, y + dy).unwrap();
        c.set_axis_pills(vec![fixed("壓", v)]);
        c.render()
            .price_axis
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text == "112.00"))
    };
    assert!(shown(40.0));
    assert!(!shown(14.0));
    assert!(shown(16.0));
}

/// 移進圖區的膠囊寧可蓋幾根 K 棒，也不蓋型態字（字被蓋就看不到是什麼型態；K 棒蓋一點還看得出走勢）。
/// 60 根都在 120 附近，只有第 38～44 根掉到 116（空檔放不下整顆膠囊），第 41 根在 120 標「十字星」
#[test]
fn in_pane_pill_avoids_marker_text_over_bars() {
    use common_chart::chart::{MarkerPosition, SeriesMarker};
    use common_chart::render::markers::MarkerShape;
    let o = ChartOptions {
        pills_min_ticks: 100,
        dropped_pills_in_pane: true,
        ..Default::default()
    };
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    let t = |i: i64| HorzTime::Timestamp(1_600_000_000 + i * 86400);
    c.set_data(
        (0..60)
            .map(|i| {
                let v = if (38..=44).contains(&i) { 116.0 } else { 120.0 };
                Bar {
                    time: t(i),
                    open: v,
                    high: v + 1.0,
                    low: v - 1.0,
                    close: v,
                    volume: 0.0,
                }
            })
            .collect(),
    );
    c.fit_content();
    c.set_markers(vec![SeriesMarker {
        time: t(41),
        position: MarkerPosition::AtPriceMiddle(120.0),
        shape: MarkerShape::Circle,
        color: "#fff".into(),
        text: "十字星".into(),
        size: 1.0,
    }]);
    c.set_axis_pills(vec![fixed("撞", 120.0)]);
    let f = c.render();
    let mx = c.time_scale().index_to_coordinate(41);
    let pill = f
        .overlay
        .iter()
        .find_map(|p| match p {
            Prim::Fill { path, .. } => match path[..] {
                [common_chart::render::PathOp::RoundRect(x, _, w, ..)] => Some((x, x + w)),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    // 圓點約 ±6、「十字星」三個字約 ±18（照 FixedWidthMeasurer）：膠囊整顆在它們外面
    assert!(pill.1 < mx - 18.0 || pill.0 > mx + 10.0, "{pill:?} {mx}");
}

/// 價位落在下面量柱那段的膠囊夾到量柱區上緣以上，不蓋到量柱（12/14 電腦版委託線截圖）
#[test]
fn pill_in_volume_area_clamps_above_volume() {
    use common_chart::chart::VolumeOptions;
    let o = ChartOptions {
        pills_min_ticks: 100,
        dropped_pills_in_pane: true,
        // 量柱畫在圖區下面兩成
        volume: Some(VolumeOptions {
            up_color: "up".into(),
            down_color: "down".into(),
            flat_color: None,
            scale_margin_top: 0.8,
            scale_margin_bottom: 0.0,
        }),
        ..Default::default()
    };
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    // K 棒都在 120 附近（上面）；第 35～44 根沒量，其他量都一樣大
    c.set_data(
        (0..60)
            .map(|i| Bar {
                time: HorzTime::Timestamp(1_600_000_000 + i * 86400),
                open: 120.0,
                high: 121.0,
                low: 119.0,
                close: 120.0,
                volume: if (35..=44).contains(&i) { 0.0 } else { 1000.0 },
            })
            .collect(),
    );
    c.fit_content();
    let f = c.render();
    // 最下面那個刻度：膠囊放上去會蓋到它，被移進圖區；它在圖區下面兩成，是量柱那段
    let (v, y) = f
        .price_axis
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, y, .. } => text.parse::<f64>().ok().map(|v| (v, *y)),
            _ => None,
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    assert!(y > f.layout.pane_height * 0.8, "{y}");
    c.set_axis_pills(vec![fixed("撞", v)]);
    let f = c.render();
    let y = f
        .overlay
        .iter()
        .find_map(|p| match p {
            Prim::Text { text, y, .. } if text == "撞" => Some(*y),
            _ => None,
        })
        .unwrap();
    let vol_top = f.layout.pane_height * 0.8;
    assert!(y < vol_top, "{y} 畫進量柱區（上緣 {vol_top}）");
}

/// 移進圖區的膠囊：同一價位的委託框把右半邊佔滿，就再往左找到框外面，不蓋字（12/14 電腦版：昨收／開盤疊在委託框上）
#[test]
fn in_pane_pill_goes_past_wide_trade_boxes() {
    use common_chart::chart::{Source, TradeLine};
    let o = ChartOptions {
        pills_min_ticks: 100,
        dropped_pills_in_pane: true,
        ..Default::default()
    };
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    c.set_data(
        (0..60)
            .map(|i| Bar {
                time: HorzTime::Timestamp(1_600_000_000 + i * 86400),
                open: 100.0,
                high: 102.0,
                low: 98.0,
                close: 100.0,
                volume: 0.0,
            })
            .collect(),
    );
    c.fit_content();
    // 50 個字 330 + 12 = 342 寬，右緣離圖區右邊 8：比圖寬一半還寬
    c.set_trade_lines(
        vec![TradeLine {
            price: 110.0,
            color: "#111111".into(),
            dashed: true,
            text: "X".repeat(50),
            quantity: String::new(),
            actions: vec![],
            alert: false,
            handle: false,
            series: Source::Candles,
        }],
        "s",
    );
    c.set_axis_pills(vec![fixed("昨", 110.0)]);
    let f = c.render();
    let pw = f.layout.pane_width;
    let box_left = pw - 8.0 - 342.0;
    assert!(box_left < pw / 2.0);
    let x = f
        .overlay
        .iter()
        .find_map(|p| match p {
            Prim::Text { text, x, .. } if text == "昨" => Some(*x),
            _ => None,
        })
        .unwrap();
    assert!(x < box_left, "{x} 蓋到委託框（左緣 {box_left}）");
}

/// 手機基本面三率那格（12/18 截圖）：圖區 55px、上緣 16 留給資訊列、三條線尾膠囊。
/// 三顆上下排不下：不再被推出圖區頂切一半，排不下的畫進圖區；每顆都在資訊列下面、圖區裡；刻度字也不進資訊列那一行
#[test]
fn pills_stay_below_legend_row_in_short_pane() {
    let o = ChartOptions {
        dropped_pills_in_pane: true,
        ..Default::default()
    };
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 360.0, 55.0 + 26.0);
    c.set_times(
        (0..30)
            .map(|i| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap())
            .collect(),
    );
    let flat = |v: f64| Line {
        values: vec![Some(v); 30],
        options: LineOptions::moving_average("#2196f3"),
    };
    c.set_lines(vec![flat(46.3), flat(16.8), flat(16.1)]);
    let pill = |label: &str, i| AxisPill {
        label: label.into(),
        color: "#2196f3".into(),
        value: PillValue::Line(i),
        emphasis: false,
        outline_on: None,
        format: None,
    };
    c.set_axis_pills(vec![pill("毛利", 0), pill("淨利", 1), pill("營益", 2)]);
    c.set_min_top_px(16.0);
    c.fit_content();
    let f = c.render();
    let h = f.layout.pane_height;
    let at: Vec<(f64, f64)> = (f.overlay.iter())
        .filter_map(|p| match p {
            Prim::Text { x, y, font, .. } if font.starts_with("600 ") => Some((*x, *y)),
            _ => None,
        })
        .collect();
    assert_eq!(at.len(), 3, "{at:?}");
    assert!(
        at.iter().all(|&(_, y)| y - 9.0 >= 16.0 && y + 9.0 <= h),
        "{at:?} h={h}"
    );
    // 上下疊到的就左右錯開（並排，不壓在一起）
    for (i, a) in at.iter().enumerate() {
        for b in &at[i + 1..] {
            assert!(
                (a.1 - b.1).abs() >= 18.0 || (a.0 - b.0).abs() >= 40.0,
                "{at:?}"
            );
        }
    }
    let ticks: Vec<f64> = (f.price_axis.iter())
        .filter_map(|p| match p {
            Prim::Text { y, .. } => Some(*y),
            _ => None,
        })
        .collect();
    assert!(ticks.iter().all(|&y| y >= 16.0), "{ticks:?}");
}

/// 電腦版 4 宮格的 MACD／KD（圖區約 50px、值寫在資訊列）：第二顆膠囊放不進軸時不畫進圖區蓋最新的線
#[test]
fn hidden_dropped_pills_stay_out_of_short_pane() {
    let o = ChartOptions {
        dropped_pills_in_pane: true,
        hide_dropped_pills: true,
        ..Default::default()
    };
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 360.0, 40.0 + 26.0);
    c.set_times(
        (0..30)
            .map(|i| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap())
            .collect(),
    );
    let flat = |v: f64| Line {
        values: vec![Some(v); 30],
        options: LineOptions::moving_average("#2196f3"),
    };
    c.set_lines(vec![flat(-0.5), flat(-0.47)]);
    let pill = |label: &str, i| AxisPill {
        label: label.into(),
        color: "#2196f3".into(),
        value: PillValue::Line(i),
        emphasis: false,
        outline_on: None,
        format: None,
    };
    c.set_axis_pills(vec![pill("DIF", 0), pill("DEA", 1)]);
    c.set_min_top_px(20.0);
    c.fit_content();
    let f = c.render();
    let pw = f.layout.pane_width;
    let labels: Vec<(&str, f64)> = (f.overlay.iter())
        .filter_map(|p| match p {
            Prim::Text { text, x, .. } if text == "DIF" || text == "DEA" => {
                Some((text.as_str(), *x))
            }
            _ => None,
        })
        .collect();
    assert_eq!(labels.len(), 1, "{labels:?}");
    assert!(labels[0].0 == "DIF" && labels[0].1 >= pw, "{labels:?} {pw}");
}

/// 建圖時膠囊排不下會移進圖區；改成固定貼軸後全部回到軸上
#[test]
fn pill_thinning_can_be_turned_off_after_build() {
    let o = ChartOptions {
        dropped_pills_in_pane: true,
        pills_min_ticks: 50,
        ..Default::default()
    };
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 360.0, 300.0);
    c.set_times(
        (0..30)
            .map(|i| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap())
            .collect(),
    );
    c.set_lines(vec![Line {
        values: (0..30).map(|i| Some(f64::from(i))).collect(),
        options: LineOptions::moving_average("#2196f3"),
    }]);
    c.set_axis_pills(vec![fixed("昨收", 10.0)]);
    c.fit_content();
    let in_axis = |c: &mut Chart| {
        let f = c.render();
        let pw = f.layout.pane_width;
        (f.overlay.iter().chain(&f.price_axis_top))
            .find_map(|p| match p {
                Prim::Text { text, x, .. } if text == "昨收" => Some(*x >= pw),
                _ => None,
            })
            .expect("昨收 那顆要畫得出來")
    };
    assert!(!in_axis(&mut c));
    c.set_pill_thinning(0, false);
    assert!(in_axis(&mut c));
}

/// 十字線價格框碰到膠囊時鋪滿整條軸寬（框比膠囊窄，只蓋一半會缺第一個字）；沒碰到的不動。
/// 照 App 的透明圖底測：蓋的顏色要是不透明的
#[test]
fn crosshair_label_covers_the_pill_it_touches() {
    let mut options = ChartOptions::quarktech(common_chart::chart::Theme::Dark);
    // 價格標籤只有電腦版開
    options.crosshair.horz_line.label_visible = true;
    let mut chart = Chart::new(options, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    chart.set_data(bars30());
    chart.set_axis_pills(vec![AxisPill {
        label: "很長很長的名字".into(),
        color: "#ff9800".into(),
        value: PillValue::Fixed(115.0),
        emphasis: false,
        outline_on: None,
        format: None,
    }]);
    // 吸附模式會把 y 拉到游標那根的收盤
    chart.set_crosshair_mode(common_chart::chart::CrosshairMode::Normal);
    chart.fit_content();
    chart.render();
    let y_of = |chart: &Chart, price: f64| {
        chart
            .series_price_to_y(common_chart::chart::Source::Candles, price)
            .unwrap()
    };
    // (上緣, 下緣, 顏色)：從軸左緣鋪起的那塊
    let cover = |chart: &mut Chart, y: f64| {
        chart.set_crosshair_position(100.0, y);
        chart.render().price_axis_top.iter().find_map(|p| match p {
            Prim::Rect {
                x, y, w, h, color, ..
            } if *x == 0.0 && *w > 20.0 && *h > 10.0 => Some((*y, *y + *h, color.clone())),
            _ => None,
        })
    };
    let pill_y = y_of(&chart, 115.0);
    // 差半顆：整顆膠囊（中心上下 8.5＋白框 1）都要在蓋住的範圍裡
    for dy in [-9.0, 0.0, 9.0] {
        let (top, bottom, color) = cover(&mut chart, pill_y + dy).unwrap();
        assert!(
            top <= pill_y - 9.0 && bottom >= pill_y + 9.0,
            "{dy}: {top}..{bottom}"
        );
        assert!(color.starts_with("rgb("), "{color}");
    }
    let far = y_of(&chart, 105.0);
    assert_eq!(cover(&mut chart, far), None);
}

/// `set_line_paint`：線、膠囊、`paint` 拿到同一個結果；K 棒漲跌色不經過；拿掉函式就是原色
#[test]
fn line_paint_covers_lines_and_pills_not_candle_colors() {
    let mut chart = chart30();
    chart.set_lines(vec![Line {
        values: (0..30).map(|i| Some(105.0 + i as f64)).collect(),
        options: LineOptions::moving_average("#d0d4da"),
    }]);
    chart.set_axis_pills(vec![AxisPill {
        label: "中位".into(),
        color: "#d0d4da".into(),
        value: PillValue::Line(0),
        emphasis: false,
        outline_on: None,
        format: None,
    }]);
    chart.fit_content();
    let colors = |chart: &mut Chart| {
        let f = chart.render();
        let line = f.pane.iter().filter_map(|p| match p {
            Prim::Stroke { color, .. } => Some(color.clone()),
            _ => None,
        });
        let pill = f.overlay.iter().filter_map(|p| match p {
            Prim::Fill { color, .. } => Some(color.clone()),
            _ => None,
        });
        (line.collect::<Vec<_>>(), pill.collect::<Vec<_>>())
    };
    let has = |v: &[String], c: &str| v.iter().any(|x| x == c);
    chart.set_line_paint(Some(std::sync::Arc::new(|_: &str| "#123456".to_string())));
    let (line, pill) = colors(&mut chart);
    assert!(has(&line, "#123456") && !has(&line, "#d0d4da"), "{line:?}");
    assert!(has(&pill, "#123456"), "{pill:?}");
    assert_eq!(chart.paint("#d0d4da"), "#123456");
    let up = ChartOptions::default().candlestick.up_color;
    assert_eq!(chart.paint(&up), up);
    chart.set_line_paint(None);
    let (line, pill) = colors(&mut chart);
    assert!(has(&line, "#d0d4da") && has(&pill, "#d0d4da"));
}

/// `set_text_paint`：只換細框膠囊的字；框照線色。沒給就跟框同色
#[test]
fn text_paint_only_changes_outline_pill_text() {
    let mut chart = chart30();
    chart.set_axis_pills(vec![AxisPill {
        label: "最貴".into(),
        color: "#d0d4da".into(),
        value: PillValue::Fixed(115.0),
        emphasis: false,
        outline_on: Some("#ffffff".into()),
        format: None,
    }]);
    chart.fit_content();
    // (框色, 兩段字的顏色)
    let colors = |chart: &mut Chart| {
        let f = chart.render();
        let frame = f.overlay.iter().find_map(|p| match p {
            Prim::Stroke { color, .. } => Some(color.clone()),
            _ => None,
        });
        let text: Vec<String> = f
            .overlay
            .iter()
            .filter_map(|p| match p {
                Prim::Text { color, .. } => Some(color.clone()),
                _ => None,
            })
            .collect();
        (frame.unwrap(), text)
    };
    let paint =
        |c: &'static str| Some(std::sync::Arc::new(move |_: &str| c.to_string()) as ColorPaint);
    chart.set_line_paint(paint("#888888"));
    assert_eq!(
        colors(&mut chart),
        ("#888888".into(), vec!["#888888".into(); 2])
    );
    chart.set_text_paint(paint("#333333"));
    assert_eq!(
        colors(&mut chart),
        ("#888888".into(), vec!["#333333".into(); 2])
    );
}

/// 名牌固定一欄：往回拖之後每顆左緣一樣、不重疊、只寫名字，線停在欄的左邊、各有一條接線；
/// 放不下時 emphasis 的先留。關掉就跟以前一樣
#[test]
fn pane_pill_column_aligns_names_and_keeps_lines_out() {
    let chart = |height: f64| {
        let mut chart = Chart::new(
            ChartOptions::default(),
            Box::new(FixedWidthMeasurer),
            640.0,
            height,
        );
        chart.set_data(bars30());
        chart.set_lines(
            (0..6)
                .map(|k| Line {
                    values: (0..30).map(|i| Some((100 + i + k) as f64)).collect(),
                    options: LineOptions {
                        last_value_visible: false,
                        ..LineOptions::moving_average("#123456")
                    },
                })
                .collect(),
        );
        chart.set_pane_pills(
            (0..6)
                .map(|k| AxisPill {
                    label: format!("名{k}"),
                    color: "#123456".into(),
                    value: PillValue::Line(k),
                    emphasis: k == 5,
                    outline_on: None,
                    format: None,
                })
                .collect(),
        );
        chart.set_pane_pill_column(90.0);
        // 右緣在第 15 根附近：後面還有資料
        chart.set_visible_logical_range(0.0, 15.0);
        chart
    };
    // (字, x, y)；名字開頭的那些
    let names = |f: &common_chart::chart::Frame| -> Vec<(String, f64, f64)> {
        f.pane
            .iter()
            .chain(&f.overlay)
            .filter_map(|p| match p {
                Prim::Text { text, x, y, .. } if text.starts_with('名') => {
                    Some((text.clone(), *x, *y))
                }
                _ => None,
            })
            .collect()
    };
    let mut c = chart(400.0);
    let f = c.render();
    let edge = f.layout.pane_width - 90.0;
    let n = names(&f);
    assert_eq!(n.len(), 6);
    assert!(n.iter().all(|a| a.1 == n[0].1 && a.1 > edge), "{n:?}");
    let mut ys: Vec<f64> = n.iter().map(|a| a.2).collect();
    ys.sort_by(f64::total_cmp);
    assert!(ys.windows(2).all(|w| w[1] - w[0] >= 18.0), "{ys:?}");
    // 只寫名字：膠囊上沒有任何價格
    assert!(
        pill_values(&f).iter().all(|t| t.starts_with('名')),
        "{:?}",
        pill_values(&f)
    );
    // 線停在欄左緣；接線的終點在欄裡
    let mut leaders = 0;
    for p in f.pane.iter().chain(&f.overlay) {
        let Prim::Stroke { path, color, .. } = p else {
            continue;
        };
        if color != "#123456" {
            continue;
        }
        let xs: Vec<f64> = path
            .iter()
            .filter_map(|op| match op {
                PathOp::MoveTo(x, _) | PathOp::LineTo(x, _) => Some(*x),
                _ => None,
            })
            .collect();
        if xs.len() == 2 && xs[1] > edge {
            leaders += 1;
            assert!(xs[0] <= edge, "{xs:?}");
        } else {
            assert!(xs.iter().all(|&x| x <= edge + 0.5), "{xs:?}");
        }
    }
    assert_eq!(leaders, 6);
    // 矮到放不下 6 顆：emphasis 的（最後一個）一定留
    let short = names(&chart(100.0).render());
    assert!(
        short.len() < 6 && short.iter().any(|a| a.0 == "名5"),
        "{short:?}"
    );
    // 關掉：時間軸回到整個圖區
    c.set_pane_pill_column(0.0);
    let f = c.render();
    assert!(pill_values(&f).iter().any(|t| t.parse::<f64>().is_ok()));
}
