//! App 分時圖（電腦版 4a）：只有線、沒有 K 棒的圖上畫大單（atPrice）和分價量；量 pane 截頂。資料在這裡造，預期值手算。
use common_chart::chart::{
    Chart, ChartOptions, Histogram, HistogramOptions, Line, LineOptions, MarkerPosition,
    SeriesMarker,
};
use common_chart::formatters::Formatter;
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::markers::MarkerShape;
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::volume_profile::{VolumeProfile, VpLevel, VpMode};
use common_chart::render::{PathOp, Prim};

const N: usize = 55;

fn times() -> Vec<HorzTime> {
    // 09:00 起每 5 分，到 13:30
    (0..N)
        .map(|i| HorzTime::Timestamp(1_796_115_600 + i as i64 * 300))
        .collect()
}

/// 只有一條價格線（前 30 根有值，後面留白）的分時圖
fn price_chart() -> Chart {
    let mut c = Chart::new(
        ChartOptions::default(),
        Box::new(FixedWidthMeasurer),
        640.0,
        400.0,
    );
    c.set_times(times());
    c.set_lines(vec![Line {
        values: (0..N)
            .map(|i| (i < 30).then_some(100.0 + (i % 5) as f64))
            .collect(),
        options: LineOptions::moving_average("#3b82f6"),
    }]);
    c.fit_content();
    c
}

#[test]
fn at_price_marker_drawn_without_candles() {
    let mut c = price_chart();
    c.set_markers(vec![SeriesMarker {
        time: times()[10],
        position: MarkerPosition::AtPriceMiddle(102.0),
        shape: MarkerShape::Circle,
        color: "#f59e0b".into(),
        text: "880".into(),
        size: 1.0,
    }]);
    let f = c.render();
    let text_y = f.pane.iter().find_map(|p| match p {
        Prim::Text { text, y, .. } if text == "880" => Some(*y),
        _ => None,
    });
    assert!(text_y.is_some(), "沒有 K 棒也要畫 atPrice 標記的字");
    // 在價格線 102 那個高度附近（圖高 400，100–104 撐開，102 大約在中間）
    let y = text_y.unwrap();
    assert!(y > 120.0 && y < 260.0, "{y}");
}

#[test]
fn volume_profile_drawn_without_candles() {
    let mut c = price_chart();
    c.set_volume_profile(Some(VolumeProfile {
        levels: [100.0, 102.0, 104.0]
            .map(|price| VpLevel {
                price,
                total_volume: 10.0,
                buy_volume: 6.0,
                sell_volume: 4.0,
            })
            .into(),
        mode: VpMode::Tick,
        up_color: "#ef5350".into(),
        down_color: "#26a69a".into(),
        accent_color: "#f59e0b".into(),
    }));
    assert!(!c.render().overlay.is_empty(), "沒有 K 棒也要畫分價量");
}

/// 量 pane：開盤 5000、收盤 3000，其他 100–200（第 3 大 200 → 上限 260）
fn volume_pane(label: Option<&str>) -> Vec<Prim> {
    let o = ChartOptions {
        spike_label: label.map(String::from),
        ..Default::default()
    };
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 160.0);
    c.set_times(times());
    let vol: Vec<Option<f64>> = (0..N)
        .map(|i| match i {
            0 => Some(5000.0),
            54 => Some(3000.0),
            7 => Some(200.0),
            _ => Some(100.0 + (i % 3) as f64 * 20.0),
        })
        .collect();
    let opts = HistogramOptions {
        color: "#ef5350".into(),
        price_format: Formatter::price(0, 1.0),
        ..Default::default()
    };
    c.set_histograms(vec![
        Histogram {
            values: vol.clone(),
            colors: Vec::new(),
            options: opts.clone(),
        },
        // 內盤蓋在上面，開盤那根也超過上限
        Histogram {
            values: vol.iter().map(|v| v.map(|v| v * 0.4)).collect(),
            colors: Vec::new(),
            options: HistogramOptions {
                color: "#26a69a".into(),
                ..opts
            },
        },
    ]);
    c.fit_content();
    c.render().pane
}

fn texts(p: &[Prim]) -> Vec<String> {
    p.iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn volume_spikes_capped_and_biggest_labelled() {
    let site = volume_pane(None);
    assert!(texts(&site).is_empty());
    let app = volume_pane(Some(" 張 ↑"));
    // 只標最大那根（開盤 5000），收盤 3000 也截頂但不標
    assert_eq!(texts(&app), ["5000 張 ↑"]);
    // 截頂的頂上 0–3px 一小段（跟下面主體隔 2px）：開盤、收盤兩根 × 外盤；內盤開盤 2000 也超過 260
    let tops = app
        .iter()
        .filter(|p| matches!(p, Prim::Rect { y, h, .. } if *y == 0.0 && *h < 4.0))
        .count();
    assert_eq!(tops, 4, "{app:?}");
    // 第 3 大（第 7 根 200）：沒截頂時被 5000 壓扁，截頂後撐到上限附近。外盤柱子照時間順序畫（截頂的頂上那段在後面）
    let bar7 = |p: &[Prim]| {
        p.iter()
            .filter_map(|p| match p {
                Prim::Rect { h, color, .. } if color == "#ef5350" => Some(*h),
                _ => None,
            })
            .nth(7)
            .unwrap()
    };
    assert!(bar7(&site) < 10.0, "{}", bar7(&site));
    assert!(bar7(&app) > 60.0, "{}", bar7(&app));
}

/// C11：第二組（內盤）沒有一根超過上限時也要照常畫，不能整組不見
#[test]
fn uncapped_histogram_still_drawn() {
    let mut c = Chart::new(
        ChartOptions {
            spike_label: Some(" 張 ↑".into()),
            ..Default::default()
        },
        Box::new(FixedWidthMeasurer),
        640.0,
        160.0,
    );
    c.set_times(times());
    let opts = HistogramOptions {
        color: "#ef5350".into(),
        ..Default::default()
    };
    // 外盤開盤 5000 截頂；內盤全是 50（上限 = 第 3 大 100 × 1.3 = 130，沒超過）
    c.set_histograms(vec![
        Histogram {
            values: (0..N)
                .map(|i| Some(if i == 0 { 5000.0 } else { 100.0 }))
                .collect(),
            colors: Vec::new(),
            options: opts.clone(),
        },
        Histogram {
            values: vec![Some(50.0); N],
            colors: Vec::new(),
            options: HistogramOptions {
                color: "#26a69a".into(),
                ..opts
            },
        },
    ]);
    c.fit_content();
    let green = c
        .render()
        .pane
        .iter()
        .filter(|p| matches!(p, Prim::Rect { color, .. } if color == "#26a69a"))
        .count();
    assert_eq!(green, N);
}

/// 副圖外資買賣超：一根特別大的賣超（-5000）截底、標「-5000 張 ↓」，其他柱子不被壓扁
#[test]
fn negative_spike_capped_at_bottom() {
    let run = |label: Option<&str>| {
        let mut c = Chart::new(
            ChartOptions {
                spike_label: label.map(String::from),
                ..Default::default()
            },
            Box::new(FixedWidthMeasurer),
            640.0,
            160.0,
        );
        c.set_times(times());
        c.set_histograms(vec![Histogram {
            values: (0..N)
                .map(|i| {
                    Some(if i == 20 {
                        -5000.0
                    } else if i % 2 == 0 {
                        100.0
                    } else {
                        -100.0
                    })
                })
                .collect(),
            colors: Vec::new(),
            options: HistogramOptions {
                color: "#26a69a".into(),
                price_format: Formatter::price(0, 1.0),
                ..Default::default()
            },
        }]);
        c.fit_content();
        let f = c.render();
        let ph = f.layout.pane_height;
        let pane = f.pane;
        // 第 0 根（+100）的柱高
        let h0 = pane
            .iter()
            .find_map(|p| match p {
                Prim::Rect { h, color, .. } if color == "#26a69a" => Some(h.abs()),
                _ => None,
            })
            .unwrap();
        (h0, texts(&pane), pane, ph)
    };
    let (site_h, site_t, _, _) = run(None);
    assert!(site_t.is_empty());
    let (app_h, app_t, pane, ph) = run(Some(" 張 ↑"));
    assert_eq!(app_t, ["−5000 張 ↓"]);
    assert!(site_h < 5.0 && app_h > 20.0, "{site_h} {app_h}");
    // 底緣那一小段（圖區底往上 2px 起、不到 4px），跟主體隔開
    assert!(pane
        .iter()
        .any(|p| matches!(p, Prim::Rect { y, h, .. } if *y >= ph - 3.0 && *h < 4.0)));
}

/// spike_label_all：超過上限的兩根都標；相鄰兩根的字不疊在一起
#[test]
fn every_capped_bar_labelled() {
    let run = |all: bool, second: usize| {
        let o = ChartOptions {
            spike_label: Some(" 張 ↑".into()),
            spike_label_all: all,
            ..Default::default()
        };
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 160.0);
        c.set_times(times());
        c.set_histograms(vec![Histogram {
            values: (0..N)
                .map(|i| {
                    Some(match i {
                        20 => 5000.0,
                        _ if i == second => 3000.0,
                        30 => -4000.0,
                        _ if i % 2 == 0 => 100.0,
                        _ => -100.0,
                    })
                })
                .collect(),
            colors: Vec::new(),
            options: HistogramOptions {
                price_format: Formatter::price(0, 1.0),
                ..Default::default()
            },
        }]);
        c.fit_content();
        let pane = c.render().pane;
        let centers: Vec<f64> = (0..N as i64)
            .map(|i| c.time_scale().index_to_coordinate(i))
            .collect();
        let texts = pane
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, x, y, .. } => Some((text.clone(), *x, *y)),
                _ => None,
            })
            .collect::<Vec<_>>();
        (texts, centers)
    };
    let names = |v: &[(String, f64, f64)]| v.iter().map(|t| t.0.clone()).collect::<Vec<_>>();
    assert_eq!(names(&run(false, 21).0), ["5000 張 ↑", "−4000 張 ↓"]);
    for second in [19, 21, 45] {
        let (v, centers) = run(true, second);
        assert_eq!(
            names(&v),
            ["5000 張 ↑", "3000 張 ↑", "−4000 張 ↓"],
            "{second}"
        );
        // 字不壓在另一根被截的柱子上（640 寬、55 根，一根約 10px；字寬 57.6）：
        // 離柱子中心的距離，字在右邊的起點要在那根右邊、在左邊的終點要在那根左邊
        for (_, x, _) in &v[..2] {
            for i in [20, second] {
                let cx = centers[i];
                assert!(*x > cx || x + 57.6 < cx, "{second} {i} {x} {cx}");
            }
        }
        // 8 個字，FixedWidthMeasurer 字級 12 一字 7.2px、共 57.6；字高 12 × 1.2
        let (a, b) = (&v[0], &v[1]);
        assert!(
            (a.1 - b.1).abs() >= 57.0 || (a.2 - b.2).abs() >= 14.0,
            "{second} {v:?}"
        );
    }
}

/// 最左、最右緊鄰兩根都截頂：兩根都標，字不出圖
#[test]
fn capped_labels_stay_in_pane_at_edges() {
    for (a, b) in [(0, 1), (1, 0), (N - 1, N - 2), (N - 2, N - 1)] {
        let o = ChartOptions {
            spike_label: Some(" 張 ↑".into()),
            spike_label_all: true,
            ..Default::default()
        };
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 160.0);
        c.set_times(times());
        c.set_histograms(vec![Histogram {
            values: (0..N)
                .map(|i| {
                    Some(if i == a {
                        5000.0
                    } else if i == b {
                        3000.0
                    } else {
                        100.0
                    })
                })
                .collect(),
            colors: Vec::new(),
            options: HistogramOptions {
                price_format: Formatter::price(0, 1.0),
                ..Default::default()
            },
        }]);
        c.fit_content();
        let f = c.render();
        let xs: Vec<f64> = f
            .pane
            .iter()
            .filter_map(|p| match p {
                Prim::Text { x, .. } => Some(*x),
                _ => None,
            })
            .collect();
        assert_eq!(xs.len(), 2, "{a} {b}");
        let pw = f.layout.pane_width;
        assert!(
            xs.iter().all(|x| *x >= 0.0 && x + 57.6 <= pw),
            "{a} {b} {xs:?} {pw}"
        );
    }
}

/// 截頂的數字不放到 App 疊的圖例底下（set_pill_keepout）：2330 外資副圖左半邊那根，字被圖例蓋掉
#[test]
fn capped_label_avoids_keepout() {
    let run = |keep: Vec<[f64; 4]>| {
        let mut c = Chart::new(
            ChartOptions {
                spike_label: Some(" 張 ↑".into()),
                ..Default::default()
            },
            Box::new(FixedWidthMeasurer),
            640.0,
            160.0,
        );
        c.set_times(times());
        c.set_histograms(vec![Histogram {
            values: (0..N)
                .map(|i| Some(if i == 10 { 5000.0 } else { 100.0 }))
                .collect(),
            colors: Vec::new(),
            options: HistogramOptions {
                price_format: Formatter::price(0, 1.0),
                ..Default::default()
            },
        }]);
        c.set_pill_keepout(keep);
        c.fit_content();
        c.render()
            .pane
            .iter()
            .find_map(|p| match p {
                Prim::Text { y, .. } => Some(*y),
                _ => None,
            })
            .unwrap()
    };
    assert!(run(Vec::new()) < 20.0);
    // 圖例佔左上 300×19：字（高 14.4）整個在它下面
    let y = run(vec![[0.0, 0.0, 300.0, 19.0]]);
    assert!(y - 7.2 >= 19.0, "{y}");
}

/// 副圖上緣留出資訊列的高度：最高的柱子不進去；預設照 scale_margins_top；截頂的小段、數字也在下面
#[test]
fn min_top_px_keeps_bars_below_legend() {
    let run = |px: f64, spike: f64| {
        let mut o = ChartOptions {
            spike_label: Some(" 張 ↑".into()),
            ..Default::default()
        };
        o.right_price_scale.scale_margins_top = 0.05;
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 160.0);
        c.set_times(times());
        c.set_histograms(vec![Histogram {
            values: (0..N)
                .map(|i| Some(if i == 10 { spike } else { 100.0 }))
                .collect(),
            colors: Vec::new(),
            options: HistogramOptions {
                color: "#ef5350".into(),
                price_format: Formatter::price(0, 1.0),
                ..Default::default()
            },
        }]);
        c.set_min_top_px(px);
        c.fit_content();
        let pane = c.render().pane;
        let top = pane
            .iter()
            .filter_map(|p| match p {
                Prim::Rect { y, h, color, .. } if color == "#ef5350" => Some(y.min(y + h)),
                _ => None,
            })
            .fold(f64::INFINITY, f64::min);
        let text_y = pane.iter().find_map(|p| match p {
            Prim::Text { y, .. } => Some(*y),
            _ => None,
        });
        (top, text_y, texts(&pane))
    };
    assert!(run(0.0, 100.0).0 < 12.0);
    let top = run(22.0, 100.0).0;
    assert!((21.0..=24.0).contains(&top), "{top}");
    let (top, y, t) = run(0.0, 5000.0);
    assert_eq!((top, t), (0.0, vec!["5000 張 ↑".to_string()]));
    assert!(y.unwrap() < 20.0);
    let (top, y, t) = run(22.0, 5000.0);
    assert_eq!((top, t), (22.0, vec!["5000 張 ↑".to_string()]));
    // 字高 14.4：整個在資訊列下面
    assert!(y.unwrap() - 7.2 >= 22.0, "{y:?}");
}

/// 2330 外資、投信副圖：截頂的數字畫在淨額線後面、有底色；沒超過上限的不畫成截頂；淨額線把軸撐開、整根看得到的也不算
#[test]
fn spike_labels_on_top_and_only_real_spikes() {
    // 第 10 根 5000；第 40 根 near（第 3 大 1000 → 上限 1300）；其他 1000 或 100
    let run = |near: f64, net: f64| {
        let mut o = ChartOptions {
            spike_label: Some(" 張 ↑".into()),
            spike_label_all: true,
            marker_text_background: Some("#131722".into()),
            ..Default::default()
        };
        // 上緣只留 set_min_top_px 那 20px，不然 1290 離門檻太遠
        o.right_price_scale.scale_margins_top = 0.0;
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 160.0);
        c.set_times(times());
        c.set_histograms(vec![Histogram {
            values: (0..N)
                .map(|i| {
                    Some(match i {
                        10 => 5000.0,
                        40 => near,
                        20 => 1000.0,
                        _ => 100.0,
                    })
                })
                .collect(),
            colors: Vec::new(),
            options: HistogramOptions {
                color: "#ef5350".into(),
                price_format: Formatter::price(0, 1.0),
                ..Default::default()
            },
        }]);
        c.set_lines(vec![Line {
            values: (0..N)
                .map(|i| Some(if i == 30 { net } else { 50.0 }))
                .collect(),
            options: LineOptions::moving_average("#facc15"),
        }]);
        c.set_min_top_px(20.0);
        c.fit_content();
        c.render().pane
    };
    let stubs = |p: &[Prim]| {
        p.iter()
            .filter(|p| matches!(p, Prim::Rect { y, h, color, .. } if color == "#ef5350" && *y == 20.0 && *h < 4.0))
            .count()
    };
    // 第 3 大是 1000、第 2 大 1290：上限 1300，1290 離上緣不到 5px 但沒超過
    let pane = run(1290.0, 50.0);
    assert_eq!(texts(&pane), ["5000 張 ↑"]);
    assert_eq!(stubs(&pane), 1);
    let at = |f: &dyn Fn(&Prim) -> bool| pane.iter().rposition(f).unwrap();
    let text = at(&|p| matches!(p, Prim::Text { .. }));
    let line = at(&|p| matches!(p, Prim::Stroke { color, .. } if color == "#facc15"));
    let bg = at(&|p| matches!(p, Prim::Fill { color, .. } if color == "#131722"));
    assert!(line < bg && bg < text, "{line} {bg} {text}");
    // 兩根都超過：都截、都標
    let pane = run(3000.0, 50.0);
    assert_eq!((texts(&pane).len(), stubs(&pane)), (2, 2));
    // 淨額 6000 把軸撐開：5000 整根看得到，不截也不標
    let pane = run(100.0, 6000.0);
    assert_eq!((texts(&pane).len(), stubs(&pane)), (0, 0));
}

/// 2330 外資、投信副圖：買的截頂數字留在 0 軸上方、賣的留在下方，就算那一側柱子比較密
#[test]
fn spike_label_stays_on_its_side_of_zero() {
    let mut o = ChartOptions {
        spike_label: Some(" 張 ↑".into()),
        ..Default::default()
    };
    o.right_price_scale.scale_margins_top = 0.0;
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 160.0);
    c.set_times(times());
    // 買：每根都高，字放哪都會壓到；賣：三根大的，其他幾乎沒有（上限 3900），0 軸下面很空
    let hist = |v: Vec<Option<f64>>| Histogram {
        values: v,
        colors: Vec::new(),
        options: HistogramOptions {
            price_format: Formatter::price(0, 1.0),
            ..Default::default()
        },
    };
    c.set_histograms(vec![
        hist(
            (0..N)
                .map(|i| Some(if i == 20 { 5000.0 } else { 900.0 }))
                .collect(),
        ),
        hist(
            (0..N)
                .map(|i| {
                    Some(match i {
                        40 => -5000.0,
                        45 | 50 => -3000.0,
                        _ => -10.0,
                    })
                })
                .collect(),
        ),
    ]);
    c.fit_content();
    let pane = c.render().pane;
    let zero = c.series_price_to_y(common_chart::chart::Source::Histogram(0), 0.0);
    let zero = zero.expect("0 軸");
    let y = |t: &str| {
        pane.iter()
            .find_map(|p| match p {
                Prim::Text { text, y, .. } if text == t => Some(*y),
                _ => None,
            })
            .unwrap()
    };
    assert!(y("5000 張 ↑") + 7.2 <= zero, "{} {zero}", y("5000 張 ↑"));
    assert!(y("−5000 張 ↓") - 7.2 >= zero, "{} {zero}", y("−5000 張 ↓"));
}

/// 2002 中鋼 6/18：外資單向大買，淨額線自己把軸撐開、截頂失效。spike_net：線跟柱子同一組上下限、在緣上切平、值寫在數字後面
#[test]
fn net_line_capped_with_bars() {
    // 第 30 根 買 36.5 萬、賣 4.5 萬、淨 32 萬；其他買 1 萬、賣 1 萬、淨 0
    let run = |net: bool| {
        let o = ChartOptions {
            spike_label: Some(" 張 ↑".into()),
            spike_label_all: true,
            spike_net: net.then(|| (0, " 淨 ".into())),
            ..Default::default()
        };
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 160.0);
        c.set_times(times());
        let hist = |spike: f64, rest: f64, color: &str| Histogram {
            values: (0..N)
                .map(|i| Some(if i == 30 { spike } else { rest }))
                .collect(),
            colors: Vec::new(),
            options: HistogramOptions {
                color: color.into(),
                price_format: Formatter::price(0, 1.0),
                ..Default::default()
            },
        };
        c.set_histograms(vec![
            hist(365000.0, 10000.0, "#ef5350"),
            hist(-10000.0, -10000.0, "#26a69a"),
        ]);
        c.set_lines(vec![Line {
            values: (0..N)
                .map(|i| Some(if i == 30 { 320000.0 } else { 0.0 }))
                .collect(),
            options: LineOptions::moving_average("#facc15"),
        }]);
        c.set_min_top_px(20.0);
        c.fit_content();
        c.render().pane
    };
    // 一般的買柱有多高
    let normal = |p: &[Prim]| {
        p.iter()
            .filter_map(|p| match p {
                // 截頂那一小段貼在 20px，不算
                Prim::Rect { y, h, color, .. } if color == "#ef5350" && *y > 20.0 => Some(*h),
                _ => None,
            })
            .fold(f64::INFINITY, f64::min)
    };
    let line_ys = |p: &[Prim]| -> Vec<f64> {
        p.iter()
            .filter_map(|p| match p {
                Prim::Stroke { path, color, .. } if color == "#facc15" => Some(path.clone()),
                _ => None,
            })
            .flatten()
            .filter_map(|op| match op {
                PathOp::MoveTo(_, y) | PathOp::LineTo(_, y) => Some(y),
                _ => None,
            })
            .collect()
    };
    let (old, new) = (run(false), run(true));
    assert!(normal(&old) < 6.0, "沒設：被淨額線壓扁 {}", normal(&old));
    assert!(normal(&new) > 30.0, "{}", normal(&new));
    assert_eq!(texts(&new), ["365000 張 ↑ 淨 320000"]);
    let ys = line_ys(&new);
    let min = ys.iter().copied().fold(f64::INFINITY, f64::min);
    // 切平在資訊列（20px）下面，跨過的地方有兩個交點＋那天的點
    assert!((20.0..22.0).contains(&min), "{min} {ys:?}");
    assert_eq!(ys.iter().filter(|y| **y == min).count(), 3, "{ys:?}");
}

/// 矮副圖（80px）兩根極端值都在最左、數字後面又加了淨額：值小的那根擠不下就不標，不跨 0 軸、不跟另一邊疊；夠高（108px）照樣兩根都標
#[test]
fn crowded_short_pane_labels_only_biggest() {
    let run = |h: f64| {
        let mut o = ChartOptions {
            spike_label: Some(" 張 ↑".into()),
            spike_label_all: true,
            spike_net: Some((0, " 淨 ".into())),
            ..Default::default()
        };
        o.right_price_scale.scale_margins_top = 0.05;
        o.right_price_scale.scale_margins_bottom = 0.05;
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, h + 28.0);
        c.set_times(times());
        let hist = |s: f64| Histogram {
            values: (0..N)
                .map(|i| {
                    Some(
                        s * match i {
                            1 => 8000.0,
                            2 => 9000.0,
                            _ => 100.0,
                        },
                    )
                })
                .collect(),
            colors: Vec::new(),
            options: HistogramOptions {
                price_format: Formatter::price(0, 1.0),
                ..Default::default()
            },
        };
        c.set_histograms(vec![hist(1.0), hist(-1.0)]);
        c.set_lines(vec![Line {
            values: vec![Some(5.0); N],
            options: LineOptions::moving_average("#facc15"),
        }]);
        c.set_min_top_px(20.0);
        c.fit_content();
        texts(&c.render().pane)
    };
    assert_eq!(run(80.0), ["9000 張 ↑ 淨 5", "−9000 張 ↓ 淨 5"]);
    assert_eq!(
        run(108.0),
        [
            "9000 張 ↑ 淨 5",
            "8000 張 ↑ 淨 5",
            "−9000 張 ↓ 淨 5",
            "−8000 張 ↓ 淨 5"
        ]
    );
}
