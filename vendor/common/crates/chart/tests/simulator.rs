//! App 模擬器（電腦版 17c，網站 MergedChart）：拖價格線（價格 ↔ y、游標下的線）、風險報酬區、只看候選價的自動縮放、
//! 副圖 setHeight。資料在這裡造，預期值手算。
use common_chart::chart::{
    Bar, Chart, ChartOptions, CrosshairMode, PriceLine, RrZone, Source, TimeBand,
};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::Prim;
use common_chart::stack::ChartStack;

/// 上下不留白、沒有量；K 棒 400–600
fn chart() -> Chart {
    let mut o = ChartOptions {
        volume: None,
        ..Default::default()
    };
    o.right_price_scale.scale_margins_top = 0.0;
    o.right_price_scale.scale_margins_bottom = 0.0;
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    c.set_data(
        (0..40)
            .map(|i| Bar {
                time: HorzTime::Timestamp(1_767_225_600 + i * 86400),
                open: 500.0,
                high: 600.0,
                low: 400.0,
                close: 500.0,
                volume: 0.0,
            })
            .collect(),
    );
    c.fit_content();
    c
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1.0
}

#[test]
fn autoscale_only_candidate_prices() {
    let mut c = chart();
    c.render();
    let h = c.layout().pane_height;
    // 照資料：150 在 400–600 外面，畫面下方
    assert!(c.series_price_to_y(Source::Candles, 150.0).unwrap() > h);
    // 只看 100、200：上緣 200、下緣 100，150 在正中間
    c.set_autoscale_prices(vec![120.0, 200.0, 100.0]);
    c.render();
    let y = |p| c.series_price_to_y(Source::Candles, p).unwrap();
    assert!(near(y(200.0), 0.0), "{}", y(200.0));
    assert!(near(y(150.0), h / 2.0), "{} {h}", y(150.0));
    assert!(near(y(180.0), h * 0.2), "{}", y(180.0));
    let p = c.series_y_to_price(Source::Candles, h / 2.0).unwrap();
    assert!((p - 150.0).abs() < 0.5, "{p}");
}

#[test]
fn price_line_under_cursor() {
    let mut c = chart();
    c.set_autoscale_prices(vec![100.0, 200.0]);
    c.set_price_lines(
        [120.0, 180.0]
            .map(|price| PriceLine {
                price,
                ..Default::default()
            })
            .into(),
    );
    c.render();
    let y180 = c.layout().pane_height * 0.2;
    assert_eq!(c.price_line_at(y180 + 5.0, 6.0), Some(1));
    assert_eq!(c.price_line_at(y180 - 5.0, 6.0), Some(1));
    assert_eq!(c.price_line_at(y180 + 8.0, 6.0), None);
    assert_eq!(c.price_line_at(c.layout().pane_height * 0.8, 6.0), Some(0));
}

#[test]
fn rr_zone_up_color_to_target_down_color_to_stop() {
    let mut c = chart();
    // 台股紅漲綠跌：停利紅、停損綠
    c.set_up_down_colors("#ef4444", "#22c55e");
    c.set_autoscale_prices(vec![100.0, 200.0]);
    c.set_rr_zone(Some(RrZone {
        entry: 150.0,
        stop: Some(120.0),
        target: Some(180.0),
        series: Source::Candles,
    }));
    let f = c.render();
    let h = f.layout.pane_height;
    let rects: Vec<(f64, f64, f64, f64, String)> = f
        .overlay
        .iter()
        .filter_map(|p| match p {
            Prim::Rect { x, y, w, h, color } => Some((*x, *y, *w, *h, color.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(rects.len(), 2, "{rects:?}");
    // 停損：150（中間）到 120（往下 0.3 高）；停利：180（0.2 高）到 150
    let (x, y, w, rh, color) = &rects[0];
    assert_eq!((*x, color.as_str()), (0.0, "rgba(34, 197, 94, 0.12)"));
    assert!(near(*y, h / 2.0) && near(*rh, h * 0.3), "{y} {rh} {h}");
    assert_eq!(*w, f.layout.pane_width + f.layout.price_axis_width);
    let (_, y, _, rh, color) = &rects[1];
    assert_eq!(color, "rgba(239, 68, 68, 0.12)");
    assert!(near(*y, h * 0.2) && near(*rh, h * 0.3), "{y} {rh} {h}");
    // 清掉就沒有
    c.set_rr_zone(None);
    assert!(!c
        .render()
        .overlay
        .iter()
        .any(|p| matches!(p, Prim::Rect { .. })));
}

#[test]
fn set_pane_height_then_resize_keeps_ratio() {
    let mut st = ChartStack::new(chart(), 640.0, 600.0);
    st.add_pane(chart(), 1.0);
    st.render();
    let hs = |st: &ChartStack| {
        (
            st.pane(0).layout().pane_height,
            st.pane(1).layout().pane_height,
        )
    };
    let (a, b) = hs(&st);
    // 主圖 2：副圖 1
    assert!(near(a, 2.0 * b), "{a} {b}");
    st.set_pane_height(1, 100.0);
    st.render();
    let (a2, b2) = hs(&st);
    assert!(near(b2, 100.0), "{b2}");
    assert!(near(a2, a + b - 100.0), "{a2}");
    // 之後照比例：總高變兩倍左右，副圖跟著變
    st.resize(640.0, 1200.0);
    st.render();
    let (a3, b3) = hs(&st);
    assert!(near(b3, 100.0 / (a + b) * (a3 + b3)), "{a3} {b3}");
    assert!(b3 > 190.0, "{b3}");
    // 夾住：不能比 30 小
    st.set_pane_height(1, 5.0);
    st.render();
    assert!(near(hs(&st).1, 30.0), "{:?}", hs(&st));
}

/// 副圖分隔線拖高度（LWC PaneSeparator，layout.panes.enableResize）
#[test]
fn drag_separator_resizes_two_panes() {
    let mut st = ChartStack::new(chart(), 640.0, 600.0);
    st.add_pane(chart(), 1.0);
    st.add_pane(chart(), 1.0);
    st.render();
    let h = |st: &ChartStack, i: usize| st.pane(i).layout().pane_height;
    let (a, b, c) = (h(&st, 0), h(&st, 1), h(&st, 2));
    // 第一條分隔線在主圖下面：線上 4px 到線下 4px 都算
    let sep = a;
    assert_eq!(st.separator_at(sep - 4.0), Some(0));
    assert_eq!(st.separator_at(sep + 4.0), Some(0));
    assert_eq!(st.separator_at(sep - 5.0), None);
    assert_eq!(st.separator_at(a + 1.0 + b), Some(1));
    // 往上拖 50px：主圖少 50、第一個副圖多 50，第二個副圖不變
    st.separator_drag_start(0, sep);
    st.separator_drag_move(sep - 50.0);
    st.separator_drag_end();
    st.render();
    assert!((h(&st, 0) - (a - 50.0)).abs() <= 1.0, "{}", h(&st, 0));
    assert!((h(&st, 1) - (b + 50.0)).abs() <= 1.0, "{}", h(&st, 1));
    assert!((h(&st, 2) - c).abs() <= 1.0, "{}", h(&st, 2));
    // 往下拖過頭：副圖最少 30
    let sep = h(&st, 0);
    st.separator_drag_start(0, sep);
    st.separator_drag_move(sep + 1000.0);
    st.render();
    assert!((h(&st, 1) - 30.0).abs() <= 1.0, "{}", h(&st, 1));
    // 放開後再 move 不動
    st.separator_drag_end();
    st.separator_drag_move(0.0);
    st.render();
    assert!((h(&st, 1) - 30.0).abs() <= 1.0, "{}", h(&st, 1));
}

#[test]
fn time_band_spans_bar_centers_full_pane_height() {
    let day = |i: i64| HorzTime::Timestamp(1_767_225_600 + i * 86400);
    let mut c = chart();
    // 第二條的起點在第 30、31 根中間（取右邊那根）、終點比最後一根晚（取最後一根）；第三條只有一天，寬 2
    c.set_time_bands(vec![
        TimeBand {
            from: day(20),
            to: day(10),
            color: "band-a".into(),
        },
        TimeBand {
            from: HorzTime::Timestamp(1_767_225_600 + 30 * 86400 + 3600),
            to: day(99),
            color: "band-b".into(),
        },
        TimeBand {
            from: day(5),
            to: day(5),
            color: "band-c".into(),
        },
    ]);
    let f = c.render();
    let x = |i: i64| c.time_scale().index_to_coordinate(i);
    let band = |name: &str| {
        f.pane
            .iter()
            .find_map(|p| match p {
                Prim::Rect { x, y, w, h, color } if color == name => Some((*x, *y, *w, *h)),
                _ => None,
            })
            .unwrap()
    };
    let h = f.layout.pane_height;
    assert!(x(20) - x(10) > 100.0);
    assert_eq!(band("band-a"), (x(10), 0.0, x(20) - x(10), h));
    assert_eq!(band("band-b"), (x(31), 0.0, x(39) - x(31), h));
    assert_eq!(band("band-c"), (x(5), 0.0, 2.0, h));
    // 色帶頂上的字：寬的那條置中寫；只有 2px 寬的放不下，寫在帶子左邊、右緣離帶子 3px
    let (mid, x5) = ((x(10) + x(20)) / 2.0, x(5));
    c.set_time_band_labels(vec!["-19.2%".into(), String::new(), "-3.0%".into()]);
    let texts: Vec<(String, f64)> = (c.render().pane.iter())
        .filter_map(|p| match p {
            Prim::Text { text, x, .. } if text.ends_with('%') => Some((text.clone(), *x)),
            _ => None,
        })
        .collect();
    // 字比預設小 1（11px）；FixedWidthMeasurer 每字 0.6 × 字級
    let (w19, w3) = (6.0 * 11.0 * 0.6, 5.0 * 11.0 * 0.6);
    assert_eq!(
        texts,
        [
            ("-19.2%".to_string(), mid - w19 / 2.0),
            ("-3.0%".to_string(), x5 - 3.0 - w3)
        ]
    );
    // 上緣留給 App 的資訊列（set_min_top_px）：字從那下面寫，不跟左上角那行疊
    let ys = |c: &mut Chart| -> Vec<f64> {
        (c.render().pane.iter())
            .filter_map(|p| match p {
                Prim::Text { text, y, .. } if text.ends_with('%') => Some(*y),
                _ => None,
            })
            .collect()
    };
    let y0 = ys(&mut c)[0];
    c.set_min_top_px(16.0);
    assert_eq!(ys(&mut c)[0], y0 + 16.0);
    c.set_time_bands(vec![]);
    assert!(!c
        .render()
        .pane
        .iter()
        .any(|p| matches!(p, Prim::Rect { color, .. } if color.starts_with("band"))));
}

/// 副圖換位置（LWC pane.moveTo）：高度跟著 pane 走，時間軸還是只有最下面那張畫
#[test]
fn move_pane_reorders_sub_panes_and_keeps_their_heights() {
    let mut st = ChartStack::new(chart(), 640.0, 700.0);
    for (title, stretch) in [("a", 1.0), ("b", 2.0), ("c", 1.0)] {
        let mut c = chart();
        c.set_price_lines(vec![PriceLine {
            price: 500.0,
            title: title.into(),
            ..Default::default()
        }]);
        st.add_pane(c, stretch);
    }
    st.render();
    let h = |st: &ChartStack, i: usize| st.pane(i).layout().pane_height;
    let (main, a, b, c) = (h(&st, 0), h(&st, 1), h(&st, 2), h(&st, 3));
    assert!(near(b, 2.0 * a), "{a} {b}");
    assert_eq!(st.pane_at(main + 5.0), 1);
    assert_eq!(st.pane_at(main + 1.0 + a + 1.0 + b + 5.0), 3);
    // 主圖不能動、不能被擠開；沒動、編號超出都不做
    for (from, to) in [(0, 2), (2, 0), (2, 2), (4, 1), (1, 4)] {
        assert!(!st.move_pane(from, to), "{from} {to}");
    }
    // c（3）拖到 a（1）前面：main c a b
    assert!(st.move_pane(3, 1));
    let f = st.render();
    // 每個副圖的價格線標題是它的名字
    let order = |f: &common_chart::stack::StackFrame| -> Vec<String> {
        f.panes[1..]
            .iter()
            .map(|p| {
                p.frame
                    .pane
                    .iter()
                    .find_map(|x| match x {
                        Prim::Text { text, .. } if ["a", "b", "c"].contains(&text.as_str()) => {
                            Some(text.clone())
                        }
                        _ => None,
                    })
                    .unwrap()
            })
            .collect()
    };
    assert_eq!(order(&f), ["c", "a", "b"]);
    assert!(near(h(&st, 0), main));
    assert!(
        near(h(&st, 1), c) && near(h(&st, 2), a),
        "{} {}",
        h(&st, 1),
        h(&st, 2)
    );
    // 最下面現在是 b：高度是 b 的（最後一張吃剩下的），時間軸只有它畫
    assert!(near(h(&st, 3), b), "{}", h(&st, 3));
    let has_axis: Vec<bool> = f
        .panes
        .iter()
        .map(|p| !p.frame.time_axis.is_empty())
        .collect();
    assert_eq!(has_axis, [false, false, false, true]);
    // 往下移：c 從 1 到 3 → main a b c
    assert!(st.move_pane(1, 3));
    assert_eq!(order(&st.render()), ["a", "b", "c"]);
}

/// 圖例點掉一條線（LWC 的 series visible=false）：App 把那條的值全設成 None、留在原位（編號不變）——
/// 不畫、也不算進自動縮放
#[test]
fn line_with_no_values_is_not_drawn_and_does_not_affect_autoscale() {
    use common_chart::chart::{Line, LineOptions};
    let line = |v: Option<f64>| Line {
        values: vec![v; 40],
        options: LineOptions::moving_average("hidden-line"),
    };
    let drawn = |f: &common_chart::chart::Frame| {
        f.pane
            .iter()
            .any(|p| matches!(p, Prim::Stroke { color, .. } if color == "hidden-line"))
    };
    let mut c = chart();
    c.render();
    let y0 = c.series_price_to_y(Source::Candles, 500.0).unwrap();
    c.set_lines(vec![line(Some(1000.0))]);
    assert!(drawn(&c.render()));
    assert!(c.series_price_to_y(Source::Candles, 500.0).unwrap() > y0 + 50.0);
    c.set_lines(vec![line(None)]);
    assert!(!drawn(&c.render()));
    assert_eq!(c.series_price_to_y(Source::Candles, 500.0).unwrap(), y0);
}

/// 圖上的交易線：橫線＋右邊一組框（數量、文字、按鈕）；價位很近的往左排開；跑出畫面的貼邊加箭頭
#[test]
fn trade_lines_layout_hit_and_draw() {
    use common_chart::chart::{TradeLine, TradeLinePart};
    let line = |price: f64, color: &str, text: &str| TradeLine {
        price,
        color: color.into(),
        dashed: true,
        text: text.into(),
        quantity: String::new(),
        actions: vec![],
        alert: false,
        handle: false,
        series: Source::Candles,
    };
    let mut c = chart();
    c.set_trade_lines(
        vec![
            TradeLine {
                dashed: false,
                quantity: "2".into(),
                actions: vec!["x".into()],
                ..line(500.0, "#ef5350", "BUY 2")
            },
            line(501.0, "#26a69a", "SL"),
            line(1000.0, "#2dd4bf", "TP"),
        ],
        "surface",
    );
    let f = c.render();
    let (pw, h) = (f.layout.pane_width, f.layout.pane_height);
    let ya = c.series_price_to_y(Source::Candles, 500.0).unwrap();
    let yb = c.series_price_to_y(Source::Candles, 501.0).unwrap();
    assert!(ya - yb > 1.0 && ya - yb < 3.0, "{ya} {yb}");
    // 字每個 6.6px、左右各留 6、最窄 20：數量「2」20、「BUY 2」45、「x」20；框距 2、按鈕前面隔 10 → 一組寬 97，右緣離圖區右邊 8
    let a_left = pw - 8.0 - 97.0;
    assert_eq!(
        c.trade_line_at(a_left + 1.0, ya),
        Some((0, TradeLinePart::Quantity))
    );
    assert_eq!(
        c.trade_line_at(a_left + 22.0 + 1.0, ya + 9.0),
        Some((0, TradeLinePart::Text))
    );
    assert_eq!(
        c.trade_line_at(pw - 8.0 - 1.0, ya - 9.0),
        Some((0, TradeLinePart::Action(0)))
    );
    // 按鈕離文字框 10px：文字框右緣之後、按鈕左緣（右邊數來 20）之前都是縫
    assert_eq!(
        c.trade_line_at(pw - 8.0 - 20.0 - 1.0, ya),
        Some((0, TradeLinePart::Line))
    );
    assert_eq!(
        c.trade_line_at(pw - 8.0 - 20.0 - 9.0, ya),
        Some((0, TradeLinePart::Line))
    );
    assert_eq!(
        c.trade_line_at(pw - 8.0 - 20.0 - 11.0, ya),
        Some((0, TradeLinePart::Text))
    );
    // 框外（右邊留白、兩框中間的縫）算點到線
    assert_eq!(
        c.trade_line_at(pw - 4.0, ya),
        Some((0, TradeLinePart::Line))
    );
    // 停損線只差 2px：框排到第一組左邊 6px（「SL」寬 25.2），線還在自己的價位
    let b_right = a_left - 6.0;
    assert_eq!(
        c.trade_line_at(b_right - 1.0, yb),
        Some((1, TradeLinePart::Text))
    );
    assert_eq!(
        c.trade_line_at(b_right - 25.2 + 0.1, yb),
        Some((1, TradeLinePart::Text))
    );
    assert_eq!(
        c.trade_line_at(b_right + 1.0, yb),
        Some((1, TradeLinePart::Line))
    );
    // 線：7px 內最近的那條
    assert_eq!(
        c.trade_line_at(10.0, ya + 0.5),
        Some((0, TradeLinePart::Line))
    );
    assert_eq!(
        c.trade_line_at(10.0, yb - 6.9),
        Some((1, TradeLinePart::Line))
    );
    assert_eq!(c.trade_line_at(10.0, ya + 7.5), None);
    // 1000 在畫面上方：沒有線，框貼上緣（中心 y 10）、不用讓開別人
    assert_eq!(
        c.trade_line_at(pw - 10.0, 19.9),
        Some((2, TradeLinePart::Text))
    );
    assert_eq!(c.trade_line_at(10.0, 0.0), None);
    assert!(h > 300.0);

    let strokes: Vec<_> = f
        .overlay
        .iter()
        .filter_map(|p| match p {
            Prim::Stroke {
                path, color, dash, ..
            } if path.len() == 2 => Some((path.clone(), color.as_str(), dash.clone())),
            _ => None,
        })
        .collect();
    use common_chart::render::PathOp;
    assert_eq!(
        strokes,
        vec![
            (
                vec![
                    PathOp::MoveTo(0.0, ya.floor() + 0.5),
                    PathOp::LineTo(pw, ya.floor() + 0.5)
                ],
                "#ef5350",
                vec![]
            ),
            (
                vec![
                    PathOp::MoveTo(0.0, yb.floor() + 0.5),
                    PathOp::LineTo(pw, yb.floor() + 0.5)
                ],
                "#26a69a",
                vec![4.0, 3.0]
            ),
        ]
    );
    let texts: Vec<_> = f
        .overlay
        .iter()
        .filter_map(|p| match p {
            Prim::Text {
                text, x, y, color, ..
            } => Some((text.as_str(), *x, *y, color.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), 5);
    // 數量框實心、白字；其他是 surface 底、字用線的顏色
    assert_eq!(texts[0], ("2", a_left + 10.0, ya, "#ffffff"));
    assert_eq!((texts[1].0, texts[1].3), ("BUY 2", "#ef5350"));
    assert!(near(texts[1].1, a_left + 22.0 + 22.5));
    assert_eq!(texts[2].0, "x");
    assert_eq!((texts[3].0, texts[3].2), ("SL", yb));
    assert_eq!(
        (texts[4].0, texts[4].2, texts[4].3),
        ("▲ TP", 10.0, "#2dd4bf")
    );
    // 框的 1px 邊是實線（不沿用上一條線的虛線）
    let borders: Vec<_> = f
        .overlay
        .iter()
        .filter_map(|p| match p {
            Prim::Stroke { path, dash, .. } if path.len() == 1 => Some(dash.is_empty()),
            _ => None,
        })
        .collect();
    assert_eq!(borders, [true; 4]);
    let fills: Vec<_> = f
        .overlay
        .iter()
        .filter_map(|p| match p {
            Prim::Fill { color, .. } => Some(color.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        fills,
        ["#ef5350", "surface", "surface", "surface", "surface"]
    );

    // 離得遠的不用讓：550 的框一樣貼右；300 在畫面下方，框貼下緣、箭頭朝下
    c.set_trade_lines(
        vec![
            line(500.0, "a", "AAAA"),
            line(550.0, "b", "BB"),
            line(300.0, "c", "CC"),
        ],
        "surface",
    );
    let y550 = c.series_price_to_y(Source::Candles, 550.0).unwrap();
    assert_eq!(
        c.trade_line_at(pw - 9.0, y550),
        Some((1, TradeLinePart::Text))
    );
    assert_eq!(
        c.trade_line_at(pw - 9.0, h - 0.5),
        Some((2, TradeLinePart::Text))
    );
    assert!(c
        .render()
        .overlay
        .iter()
        .any(|p| matches!(p, Prim::Text { text, y, .. } if text == "▼ CC" && *y == h - 10.0)));

    // A 和 B 差 11px、B 和 C 差 11px、A 和 C 差 22px：B 讓 A；C 跟 A 不疊，貼右就不會碰到已經在左邊的 B
    let at = |dy: f64| c.series_y_to_price(Source::Candles, ya - dy).unwrap();
    let (pb, pc) = (at(11.0), at(22.5));
    c.set_trade_lines(
        vec![
            line(500.0, "a", "AAAA"),
            line(pb, "b", "BB"),
            line(pc, "c", "CC"),
        ],
        "surface",
    );
    assert_eq!(
        c.trade_line_at(pw - 9.0, ya - 22.5),
        Some((2, TradeLinePart::Text))
    );
    assert_eq!(
        c.trade_line_at(pw - 9.0, ya - 11.0 - 6.0),
        Some((2, TradeLinePart::Text))
    );
    assert_eq!(
        c.trade_line_at(pw - 9.0, ya - 5.0),
        Some((0, TradeLinePart::Text))
    );
    // B 的框在 A 的左邊（「AAAA」寬 38.4）
    assert_eq!(
        c.trade_line_at(pw - 8.0 - 38.4 - 6.0 - 1.0, ya - 11.0),
        Some((1, TradeLinePart::Text))
    );

    // 要人注意的單：文字框實心、字前面加「! 」（跑出畫面的箭頭在更前面）
    c.set_trade_lines(
        vec![
            TradeLine {
                alert: true,
                ..line(500.0, "#f59e0b", "LATE")
            },
            TradeLine {
                alert: true,
                ..line(1000.0, "#f59e0b", "NO")
            },
        ],
        "surface",
    );
    let o = c.render().overlay;
    let texts: Vec<_> = o
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, color, .. } => Some((text.as_str(), color.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(texts, [("! LATE", "#0a0a0a"), ("▲ ! NO", "#0a0a0a")]);
    assert!(o
        .iter()
        .all(|p| !matches!(p, Prim::Fill { color, .. } if color == "surface")));
    // 「! LATE」6 個字：39.6 + 12 = 51.6 寬
    assert_eq!(
        c.trade_line_at(pw - 8.0 - 51.0, ya),
        Some((0, TradeLinePart::Text))
    );
    assert_eq!(
        c.trade_line_at(pw - 8.0 - 52.0, ya),
        Some((0, TradeLinePart::Line))
    );

    // 可以拖的線：最前面多一顆「↕」（寬 20），點它算點到線
    c.set_trade_lines(
        vec![TradeLine {
            handle: true,
            ..line(500.0, "#ef5350", "AB")
        }],
        "surface",
    );
    // 「AB」25.2 寬；↕ 在它左邊隔 2
    let grip_left = pw - 8.0 - 25.2 - 2.0 - 20.0;
    assert_eq!(
        c.trade_line_at(grip_left + 1.0, ya - 9.0),
        Some((0, TradeLinePart::Line))
    );
    assert_eq!(c.trade_line_at(grip_left - 1.0, ya - 9.0), None);
    assert!(c
        .render()
        .overlay
        .iter()
        .any(|p| matches!(p, Prim::Text { text, x, .. } if text == "↕" && *x == grip_left + 10.0)));

    // 同一邊跑出畫面的超過 3 條：收成一顆「▲ 還有 4 張」，掛在離畫面最近的那條（700）上；裡面有要注意的單就實心加「!」
    let off = |alert: bool| {
        vec![
            line(900.0, "far", "A"),
            line(700.0, "near", "B"),
            TradeLine {
                alert,
                ..line(800.0, "mid", "C")
            },
            line(1000.0, "top", "D"),
            line(500.0, "in", "E"),
        ]
    };
    c.set_trade_lines(off(false), "surface");
    let texts = |c: &mut Chart| -> Vec<(String, String)> {
        c.render()
            .overlay
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, color, .. } => Some((text.clone(), color.clone())),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        texts(&mut c),
        [
            ("E".to_string(), "in".to_string()),
            ("▲ 還有 4 張".to_string(), "near".to_string())
        ]
    );
    assert_eq!(
        c.trade_line_at(pw - 10.0, 10.0),
        Some((1, TradeLinePart::More))
    );
    c.set_trade_lines(off(true), "surface");
    assert_eq!(
        texts(&mut c)[1],
        ("▲ ! 還有 4 張".to_string(), "#ffffff".to_string())
    );
    // 剛好 3 條不收
    let mut three = off(false);
    three.remove(0);
    c.set_trade_lines(three, "surface");
    assert_eq!(texts(&mut c).len(), 4);
    // 下緣一樣：離畫面最近的是價位最高的那條（40）
    let low = [10.0, 40.0, 20.0, 30.0]
        .map(|p| line(p, "low", "L"))
        .to_vec();
    c.set_trade_lines(low, "surface");
    let h = c.render().layout.pane_height;
    assert_eq!(texts(&mut c)[0].0, "▼ 還有 4 張");
    assert_eq!(
        c.trade_line_at(pw - 10.0, h - 10.0),
        Some((1, TradeLinePart::More))
    );

    c.set_trade_lines(vec![], "");
    assert_eq!(c.trade_line_at(pw - 20.0, ya), None);
    assert!(c.render().overlay.is_empty());
}

/// 風險報酬區上的字：兩塊各一行放在那一塊的正中間、進場線上一顆報酬風險比；太扁的那塊不寫
#[test]
fn rr_zone_labels_sit_in_their_blocks() {
    use common_chart::chart::RrLabels;
    let mut c = chart();
    c.render();
    let y = |c: &Chart, p: f64| c.series_price_to_y(Source::Candles, p).unwrap();
    let (ye, ys, yt) = (y(&c, 500.0), y(&c, 480.0), y(&c, 550.0));
    c.set_up_down_colors("#ef5350", "#26a69a");
    c.set_rr_zone(Some(RrZone {
        entry: 500.0,
        stop: Some(480.0),
        target: Some(550.0),
        series: Source::Candles,
    }));
    let labels = RrLabels {
        stop: "SL -6000".into(),
        target: "TP +15000".into(),
        ratio: "1:2.5".into(),
    };
    let texts = |c: &mut Chart| -> Vec<(String, f64, f64, String)> {
        c.render()
            .overlay
            .iter()
            .filter_map(|p| match p {
                Prim::Text {
                    text, x, y, color, ..
                } => Some((text.clone(), *x, *y, color.clone())),
                _ => None,
            })
            .collect()
    };
    // 沒給字：只有兩塊底色
    assert!(texts(&mut c).is_empty());
    c.set_rr_labels(labels.clone());
    assert_eq!(
        texts(&mut c),
        [
            (
                "SL -6000".to_string(),
                8.0,
                (ys + ye) / 2.0,
                "#26a69a".to_string()
            ),
            (
                "TP +15000".to_string(),
                8.0,
                (yt + ye) / 2.0,
                "#ef5350".to_string()
            ),
            ("1:2.5".to_string(), 14.0, ye, "#ffffff".to_string()),
        ]
    );
    // 比例的底：「1:2.5」5 個字 33 + 12 = 45 寬、18 高，壓在進場線上
    use common_chart::render::PathOp;
    assert!(c.render().overlay.iter().any(|p| matches!(p,
        Prim::Fill { path, color } if color == "rgba(0, 0, 0, 0.85)"
            && path[0] == PathOp::RoundRect(8.0, ye - 9.0, 45.0, 18.0, [4.0; 4]))));
    // 停損只差一點點（那塊不到 14px）就不寫
    let near_stop = c.series_y_to_price(Source::Candles, ye + 13.0).unwrap();
    c.set_rr_zone(Some(RrZone {
        entry: 500.0,
        stop: Some(near_stop),
        target: Some(550.0),
        series: Source::Candles,
    }));
    c.set_rr_labels(RrLabels {
        ratio: String::new(),
        ..labels.clone()
    });
    let t = texts(&mut c);
    assert_eq!(t.len(), 1);
    assert_eq!((t[0].0.as_str(), t[0].3.as_str()), ("TP +15000", "#ef5350"));
    // 停利在畫面上方看不到的地方：字放在看得到的那一段（進場線到上緣）中間；進場價也跑出去就不畫報酬風險比
    c.set_rr_zone(Some(RrZone {
        entry: 500.0,
        stop: None,
        target: Some(900.0),
        series: Source::Candles,
    }));
    c.set_rr_labels(labels.clone());
    let t = texts(&mut c);
    assert_eq!((t[0].0.as_str(), t[0].2), ("TP +15000", ye / 2.0));
    assert_eq!(t[1].0, "1:2.5");
    c.set_rr_zone(Some(RrZone {
        entry: 900.0,
        stop: Some(500.0),
        target: None,
        series: Source::Candles,
    }));
    let t = texts(&mut c);
    assert_eq!(t.len(), 1);
    assert_eq!((t[0].0.as_str(), t[0].2), ("SL -6000", ye / 2.0));
    // 沒有風險報酬區就不畫字
    c.set_rr_zone(None);
    c.set_rr_labels(labels);
    assert!(texts(&mut c).is_empty());
}

fn f_has(c: &mut Chart, font_part: &str) -> bool {
    c.render().pane.iter().any(
        |p| matches!(p, Prim::Text { color, font, .. } if color == "wm" && font.contains(font_part)),
    )
}

/// 「模擬」浮水印：圖區正中間、K 棒後面；字高取圖區高四成但整串不超過寬的八成、最大 120
#[test]
fn watermark_sits_behind_candles_in_the_middle() {
    let mut c = chart();
    c.set_watermark("AB", "wm");
    let f = c.render();
    let (pw, h) = (f.layout.pane_width, f.layout.pane_height);
    let at = f
        .pane
        .iter()
        .position(|p| matches!(p, Prim::Text { color, .. } if color == "wm"))
        .unwrap();
    match &f.pane[at] {
        Prim::Text {
            text, x, y, font, ..
        } => {
            assert_eq!((text.as_str(), *x, *y), ("AB", pw / 2.0, h / 2.0));
            // 圖區高 300 多：四成超過 120，取 120
            assert!(
                h * 0.4 > 120.0 && font.contains("120px") && font.contains("700"),
                "{font}"
            );
        }
        _ => unreachable!(),
    }
    // K 棒（一堆 Rect）畫在它後面
    assert!(
        f.pane[at + 1..]
            .iter()
            .filter(|p| matches!(p, Prim::Rect { .. }))
            .count()
            >= 40
    );
    // 字多：整串寬不超過圖區的八成（每個字算一個字高）
    c.set_watermark("ABCDEFGHIJ", "wm");
    let f = c.render();
    let want = format!("{}px", (pw * 0.8 / 10.0).floor());
    assert!(f.pane.iter().any(
        |p| matches!(p, Prim::Text { color, font, .. } if color == "wm" && font.contains(&want))
    ));
    // 縮成一半：先算（八成寬）再乘、取整數；兩個字的是 120 的一半
    c.set_watermark_scale(0.5);
    let want = format!("{}px", (pw * 0.8 / 10.0 * 0.5).floor());
    assert!(f_has(&mut c, &want));
    c.set_watermark("AB", "wm");
    assert!(f_has(&mut c, "60px"));
    // 圖矮：字高取圖區高的四成（再乘倍數）
    c.resize(640.0, 120.0);
    let ph = c.render().layout.pane_height;
    assert!(f_has(&mut c, &format!("{}px", (ph * 0.4 * 0.5).floor())));
    c.set_watermark("", "wm");
    assert!(!c
        .render()
        .pane
        .iter()
        .any(|p| matches!(p, Prim::Text { color, .. } if color == "wm")));
}

/// 時間點的直線＋字：比最後一根晚的畫在下一格；字框夾在圖區裡；左右疊到的往下排
#[test]
fn time_marks_draw_a_dashed_line_and_a_tag() {
    use common_chart::chart::{TimeMark, TradeLine, TradeLinePart};
    use common_chart::render::PathOp;
    let day = |i: i64| HorzTime::Timestamp(1_767_225_600 + i * 86400);
    let mark = |i: i64, text: &str, color: &str| TimeMark {
        time: day(i),
        text: text.into(),
        color: color.into(),
    };
    let mut c = chart();
    c.set_time_marks(vec![
        mark(10, "AAAA", "#ef5350"),
        mark(11, "BB", "#26a69a"),
        mark(40, "NEXT OPEN", "#ffffff"),
    ]);
    let f = c.render();
    let (pw, h) = (f.layout.pane_width, f.layout.pane_height);
    let x = |i: i64| c.time_scale().index_to_coordinate(i).floor() + 0.5;
    let lines: Vec<_> = f
        .overlay
        .iter()
        .filter_map(|p| match p {
            Prim::Stroke {
                path, color, dash, ..
            } => Some((path.clone(), color.clone(), dash.clone())),
            _ => None,
        })
        .collect();
    // 第 40 天比最後一根（第 39 天）晚：畫在第 40 格
    let want: Vec<_> = [(10, "#ef5350"), (11, "#26a69a"), (40, "#ffffff")]
        .iter()
        .map(|&(i, c)| {
            (
                vec![PathOp::MoveTo(x(i), 0.0), PathOp::LineTo(x(i), h)],
                c.to_string(),
                vec![4.0, 3.0],
            )
        })
        .collect();
    assert_eq!(lines, want);
    let tags: Vec<_> = f
        .overlay
        .iter()
        .filter_map(|p| match p {
            Prim::Fill { path, color } => match path[0] {
                PathOp::RoundRect(l, t, w, _, _) => Some((l, t, w, color.clone())),
                _ => None,
            },
            _ => None,
        })
        .collect();
    // 「AAAA」26.4 + 12 = 38.4 寬，以線為中心、離上緣 4
    assert!(x(11) - x(10) < 30.0);
    assert!(near(tags[0].0, x(10) - 19.2) && tags[0].1 == 4.0 && near(tags[0].2, 38.4));
    assert_eq!(tags[0].3, "#ef5350");
    // 「BB」跟它左右疊到：往下一排（20 高 + 2）
    assert_eq!(tags[1].1, 26.0);
    // 最右邊那顆（「NEXT OPEN」9 個字 59.4 + 12 = 71.4 寬）會超出圖區：夾在右緣內 4px、回到第一排
    assert!(x(40) + 35.7 > pw - 4.0);
    assert!(
        near(tags[2].0, pw - 4.0 - 71.4) && tags[2].1 == 4.0,
        "{:?}",
        tags[2]
    );
    let texts: Vec<_> = f
        .overlay
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, color, .. } => Some((text.as_str(), color.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        [
            ("AAAA", "#ffffff"),
            ("BB", "#ffffff"),
            ("NEXT OPEN", "#0a0a0a")
        ]
    );
    // 交易線貼上緣的框（價位在畫面外）疊到右上那顆字：往左讓到它左邊 6px；沒疊到的不動
    let off = TradeLine {
        price: 9000.0,
        color: "#111111".into(),
        dashed: true,
        text: "X".into(),
        quantity: String::new(),
        actions: vec![],
        alert: false,
        handle: false,
        series: Source::Candles,
    };
    c.set_trade_lines(vec![off.clone()], "s");
    let tag_left = tags[2].0;
    // 「▲ X」3 個字 19.8 + 12 = 31.8 寬
    assert_eq!(
        c.trade_line_at(tag_left - 6.0 - 1.0, 10.0),
        Some((0, TradeLinePart::Text))
    );
    assert_eq!(c.trade_line_at(tag_left - 6.0 - 31.8 - 1.0, 10.0), None);
    assert_eq!(c.trade_line_at(tag_left - 6.0 + 1.0, 10.0), None);
    // 字框在 4..24；交易線的框在 50..70（上下隔很遠）：不讓
    let mid = TradeLine {
        price: c.series_y_to_price(Source::Candles, 60.0).unwrap(),
        ..off.clone()
    };
    c.set_trade_lines(vec![mid], "s");
    assert_eq!(
        c.trade_line_at(pw - 9.0, 51.0),
        Some((0, TradeLinePart::Text))
    );
    // 順序：時間點的直線 → 交易線（框有底色，蓋住直線）→ 時間點的字框
    let o = c.render().overlay;
    let at = |want: &dyn Fn(&Prim) -> bool| -> Vec<usize> {
        (0..o.len()).filter(|&i| want(&o[i])).collect()
    };
    let vlines = at(
        &|p| matches!(p, Prim::Stroke { dash, color, .. } if dash == &[4.0, 3.0] && color != "#111111"),
    );
    let trade = at(&|p| match p {
        Prim::Stroke { color, .. } | Prim::Fill { color, .. } | Prim::Text { color, .. } => {
            color == "#111111" || color == "s"
        }
        _ => false,
    });
    let tag_fills = at(&|p| matches!(p, Prim::Fill { color, .. } if color == "#ffffff"));
    assert_eq!(vlines.len(), 3);
    assert!(vlines[2] < trade[0], "{vlines:?} {trade:?}");
    assert!(
        trade[trade.len() - 1] < tag_fills[0],
        "{trade:?} {tag_fills:?}"
    );
    // 價格軸旁的「＋」：圖區右緣內 2px 一顆 18×18，置中在那個價的 y；點得到；價在畫面外不畫
    let price = c.series_y_to_price(Source::Candles, 100.4).unwrap();
    c.set_axis_plus(Some((price, "#2962ff")));
    let o = c.render().overlay;
    let n = o.len();
    assert!(
        matches!(&o[n - 2], Prim::Fill { path, color } if color == "#2962ff"
            && path[0] == PathOp::RoundRect(pw - 20.0, 91.0, 18.0, 18.0, [4.0; 4])),
        "{:?}",
        o[n - 2]
    );
    assert!(
        matches!(&o[n - 1], Prim::Text { text, x, y, color, .. }
            if text == "+" && *x == pw - 11.0 && *y == 100.0 && color == "#ffffff"),
        "{:?}",
        o[n - 1]
    );
    assert!(c.axis_plus_at(pw - 20.0, 91.0) && c.axis_plus_at(pw - 2.1, 108.9));
    assert!(!c.axis_plus_at(pw - 20.1, 100.0) && !c.axis_plus_at(pw - 2.0, 100.0));
    assert!(!c.axis_plus_at(pw - 10.0, 90.9) && !c.axis_plus_at(pw - 10.0, 109.0));
    c.set_axis_plus(Some((9000.0, "#2962ff")));
    assert!(!c.axis_plus_at(pw - 10.0, 0.0));
    assert_eq!(c.render().overlay.len(), n - 2);
    c.set_axis_plus(None);
    // 樣式照索引對線；換線就清掉（索引對不上舊的）；放寬的命中範圍
    use common_chart::chart::TradeLineStyle;
    let badge = |c: &mut Chart| {
        (c.render().overlay.iter()).any(|p| matches!(p, Prim::Text { text, .. } if text == "PAPER"))
    };
    let on = TradeLine {
        price: c.series_y_to_price(Source::Candles, 200.0).unwrap(),
        ..off.clone()
    };
    c.set_trade_lines(vec![on.clone()], "s");
    c.set_trade_line_styles(vec![TradeLineStyle {
        badge: Some(("PAPER".into(), "#a855f7".into())),
        ..Default::default()
    }]);
    assert!(badge(&mut c));
    assert_eq!(c.trade_line_at(10.0, 212.0), None);
    assert_eq!(
        c.trade_line_at_within(10.0, 212.0, 16.0),
        Some((0, TradeLinePart::Line))
    );
    c.set_trade_lines(vec![on], "s");
    assert!(!badge(&mut c));
    c.set_trade_lines(vec![], "");
    c.set_time_marks(vec![]);
    assert!(c.render().overlay.is_empty());
}

/// 線中間缺值（季資料只在季底給值、其他給 None）：點和點之間直接連，不斷開
#[test]
fn line_connects_across_missing_values() {
    use common_chart::chart::{Line, LineOptions};
    use common_chart::render::PathOp;
    let mut values = vec![None; 40];
    values[5] = Some(450.0);
    values[20] = Some(550.0);
    values[35] = Some(500.0);
    let mut c = chart();
    c.set_lines(vec![Line {
        values,
        options: LineOptions::moving_average("q-line"),
    }]);
    let f = c.render();
    let paths: Vec<_> = f
        .pane
        .iter()
        .filter_map(|p| match p {
            Prim::Stroke { path, color, .. } if color == "q-line" => Some(path.clone()),
            _ => None,
        })
        .collect();
    // 一條連續的路徑：一個起點、兩段線
    assert_eq!(paths.len(), 1);
    let kinds: Vec<_> = paths[0]
        .iter()
        .map(|op| match op {
            PathOp::MoveTo(..) => 'M',
            PathOp::LineTo(..) => 'L',
            _ => '?',
        })
        .collect();
    assert_eq!(kinds, ['M', 'L', 'L']);
}

/// `break_on_gap`：缺值的地方斷開；連續的點還是一段；預設不斷
#[test]
fn line_breaks_at_missing_values_when_asked() {
    use common_chart::chart::{Line, LineOptions};
    use common_chart::render::PathOp;
    let mut values = vec![None; 40];
    for (i, v) in [(5, 450.0), (6, 460.0), (7, 470.0), (20, 550.0), (21, 540.0)] {
        values[i] = Some(v);
    }
    let run = |break_on_gap: bool| {
        let mut c = chart();
        c.set_lines(vec![Line {
            values: values.clone(),
            options: LineOptions {
                break_on_gap,
                ..LineOptions::moving_average("q-line")
            },
        }]);
        let f = c.render();
        let x = |i: i64| c.time_scale().index_to_coordinate_f(i as f64);
        let xs = [x(5), x(7), x(20), x(21)];
        let paths: Vec<Vec<(char, f64)>> = (f.pane.iter())
            .filter_map(|p| match p {
                Prim::Stroke { path, color, .. } if color == "q-line" => Some(
                    path.iter()
                        .map(|op| match *op {
                            PathOp::MoveTo(x, _) => ('M', x),
                            PathOp::LineTo(x, _) => ('L', x),
                            _ => ('?', 0.0),
                        })
                        .collect(),
                ),
                _ => None,
            })
            .collect();
        (paths, xs)
    };
    let (paths, xs) = run(true);
    assert_eq!(paths.len(), 2, "{paths:?}");
    let kinds = |p: &[(char, f64)]| p.iter().map(|k| k.0).collect::<String>();
    assert_eq!(
        (kinds(&paths[0]), kinds(&paths[1])),
        ("MLL".into(), "ML".into())
    );
    // 第一段 5→7、第二段 20→21：7 和 20 之間沒有線
    let end = |p: &[(char, f64)]| (p[0].1, p[p.len() - 1].1);
    assert_eq!(end(&paths[0]), (xs[0], xs[1]));
    assert_eq!(end(&paths[1]), (xs[2], xs[3]));
    let (paths, _) = run(false);
    assert_eq!(paths.len(), 1);
    assert_eq!(kinds(&paths[0]), "MLLLL");
}

/// 價格軸最上面的單位：離上緣 2px 的一行字；跟它疊到的刻度字不畫；軸寬容得下它
#[test]
fn price_axis_unit_sits_at_the_top() {
    let build = |unit: &str| {
        let mut o = ChartOptions {
            volume: None,
            ..Default::default()
        };
        o.right_price_scale.scale_margins_top = 0.0;
        o.right_price_scale.scale_margins_bottom = 0.0;
        o.right_price_scale.unit = unit.into();
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
        c.set_data(
            (0..40)
                .map(|i| Bar {
                    time: HorzTime::Timestamp(1_767_225_600 + i * 86400),
                    open: 500.0,
                    high: 600.0,
                    low: 400.0,
                    close: 500.0,
                    volume: 0.0,
                })
                .collect(),
        );
        c.fit_content();
        c.render()
    };
    let texts = |f: &common_chart::chart::Frame| -> Vec<(String, f64)> {
        f.price_axis
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, y, .. } => Some((text.clone(), *y)),
                _ => None,
            })
            .collect()
    };
    let plain = build("");
    // 沒有單位：最上面的刻度（600.00）在離上緣不到 20px 的地方
    let top: Vec<_> = texts(&plain).into_iter().filter(|t| t.1 < 20.0).collect();
    assert_eq!(top.len(), 1);
    assert_eq!(top[0].0, "600.00");
    // 有單位：字高 12 → 中心在 8；原本那個刻度字讓掉，其他刻度不變
    let f = build("%");
    let top: Vec<_> = texts(&f).into_iter().filter(|t| t.1 < 20.0).collect();
    assert_eq!(top, [("%".to_string(), 8.0)]);
    assert_eq!(texts(&f).len(), texts(&plain).len());
    assert_eq!(f.layout.price_axis_width, plain.layout.price_axis_width);
    // 單位比刻度字寬：軸跟著變寬
    let wide = build("ABCDEFGHIJKLMNOP");
    assert!(wide.layout.price_axis_width >= plain.layout.price_axis_width + 50.0);
}

/// 分價量靠右：交易線的框排到長條區左邊，不疊在長條上；改靠左就回右緣
#[test]
fn trade_lines_keep_out_of_volume_profile() {
    use common_chart::chart::{TradeLine, TradeLinePart, VolumeProfile, VpLevel, VpMode};
    let mut c = chart();
    c.set_trade_lines(
        vec![TradeLine {
            price: 500.0,
            color: "#111111".into(),
            dashed: true,
            text: "X".into(),
            quantity: String::new(),
            actions: vec![],
            alert: false,
            handle: false,
            series: Source::Candles,
        }],
        "s",
    );
    c.set_volume_profile(Some(VolumeProfile {
        levels: [490.0, 500.0, 510.0]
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
    let pw = c.render().layout.pane_width;
    let y = c.series_price_to_y(Source::Candles, 500.0).unwrap();
    assert_eq!(c.trade_line_at(pw - 9.0, y - 9.0), None, "不在長條上");
    let hit = (0..pw as i32)
        .rev()
        .find(|&x| c.trade_line_at(x as f64, y - 9.0) == Some((0, TradeLinePart::Text)))
        .expect("框還在圖上");
    assert!((hit as f64) < pw - 30.0, "框排到長條區左邊：{hit} / {pw}");
    c.set_volume_profile_left(true);
    assert_eq!(
        c.trade_line_at(pw - 9.0, y - 9.0),
        Some((0, TradeLinePart::Text)),
        "靠左就回右緣"
    );
}

/// 交易線讓開 App 自己畫在圖區的框（移進圖區的膠囊、資訊列）：上下疊到才讓，沒疊到不動
#[test]
fn trade_line_boxes_keep_out_of_volume_profile() {
    use common_chart::chart::{TradeLine, TradeLinePart, VolumeProfile, VpLevel, VpMode};
    let mut c = chart();
    let pw = c.render().layout.pane_width;
    let line = |price: f64| TradeLine {
        price,
        color: "#111111".into(),
        dashed: true,
        text: "X".into(),
        quantity: String::new(),
        actions: vec![],
        alert: false,
        handle: false,
        series: Source::Candles,
    };
    c.set_trade_lines(vec![line(500.0), line(580.0)], "s");
    let vp = |left: bool, c: &mut Chart| {
        c.set_volume_profile(Some(VolumeProfile {
            levels: (0..5)
                .map(|i| VpLevel {
                    price: 490.0 + 5.0 * i as f64,
                    total_volume: 100.0,
                    buy_volume: 60.0,
                    sell_volume: 40.0,
                })
                .collect(),
            mode: VpMode::Tick,
            up_color: "#ff0000".into(),
            down_color: "#00ff00".into(),
            accent_color: "#0000ff".into(),
        }));
        c.set_volume_profile_left(left);
    };
    vp(false, &mut c);
    let (y, y_out) = (
        c.series_price_to_y(Source::Candles, 500.0).unwrap(),
        c.series_price_to_y(Source::Candles, 580.0).unwrap(),
    );
    // 圖寬 640 < 768：長條區 12%；掛在分布價位裡的框排到長條區左邊 6px
    let vp_left = pw - (pw * 0.12).max(40.0);
    assert_eq!(c.trade_line_at(pw - 9.0, y - 9.0), None);
    assert_eq!(
        c.trade_line_at(vp_left - 7.0, y - 9.0),
        Some((0, TradeLinePart::Text))
    );
    // 分布範圍外（490–510 以外）的線照舊貼右緣
    assert_eq!(
        c.trade_line_at(pw - 9.0, y_out - 9.0),
        Some((1, TradeLinePart::Text))
    );
    // 長條區上下各多半條長條高（6px）：框高 20、框距 2，離最上／最下那條 15px 的線要讓，21px 的不用
    let (y_top, y_bottom) = (
        c.series_price_to_y(Source::Candles, 510.0).unwrap(),
        c.series_price_to_y(Source::Candles, 490.0).unwrap(),
    );
    for (y, moved) in [
        (y_top - 15.0, true),
        (y_top - 21.0, false),
        (y_bottom + 15.0, true),
        (y_bottom + 21.0, false),
    ] {
        let price = c.series_y_to_price(Source::Candles, y).unwrap();
        c.set_trade_lines(vec![line(price)], "s");
        let at_edge = c.trade_line_at(pw - 9.0, y - 9.0);
        assert_eq!(at_edge.is_none(), moved, "離分布 {y}");
    }
    // 分布靠左時右邊沒東西：不動
    c.set_trade_lines(vec![line(500.0), line(580.0)], "s");
    vp(true, &mut c);
    assert_eq!(
        c.trade_line_at(pw - 9.0, y - 9.0),
        Some((0, TradeLinePart::Text))
    );
}

#[test]
fn trade_lines_keep_out_of_app_boxes() {
    use common_chart::chart::{TradeLine, TradeLinePart};
    let mut c = chart();
    let pw = c.render().layout.pane_width;
    let y = c.series_price_to_y(Source::Candles, 500.0).unwrap();
    c.set_trade_lines(
        vec![TradeLine {
            price: 500.0,
            color: "#111111".into(),
            dashed: true,
            text: "X".into(),
            quantity: String::new(),
            actions: vec![],
            alert: false,
            handle: false,
            series: Source::Candles,
        }],
        "s",
    );
    // 「X」6.6 + 12 = 20 寬（最窄 20）：原本在右緣內 8px
    let right = pw - 8.0;
    assert_eq!(
        c.trade_line_at(right - 1.0, y),
        Some((0, TradeLinePart::Text))
    );
    // 一個 60 寬、跟框上下疊到 1px 的膠囊貼在右緣：框排到它左邊 6px
    c.set_trade_line_keepout(vec![(pw - 60.0, y + 9.0, 60.0, 30.0)]);
    let left_of = pw - 60.0 - 6.0;
    assert_eq!(
        c.trade_line_at(left_of - 1.0, y),
        Some((0, TradeLinePart::Text))
    );
    assert_eq!(c.trade_line_at(left_of - 21.0, y - 9.0), None);
    assert_eq!(c.trade_line_at(right - 1.0, y - 9.0), None);
    // 上下沒疊到（框下緣 y+10，膠囊從 y+13 開始，框距 2 也碰不到）：不動
    c.set_trade_line_keepout(vec![(pw - 60.0, y + 13.0, 60.0, 30.0)]);
    assert_eq!(
        c.trade_line_at(right - 1.0, y - 9.0),
        Some((0, TradeLinePart::Text))
    );
    // 膠囊整個在框左邊 1px、整個在框上面 1px（框距 2 之外）：不動
    c.set_trade_line_keepout(vec![(pw - 129.0, y - 10.0, 100.0, 20.0)]);
    assert_eq!(
        c.trade_line_at(right - 1.0, y - 9.0),
        Some((0, TradeLinePart::Text))
    );
    c.set_trade_line_keepout(vec![(pw - 60.0, y - 60.0, 60.0, 47.0)]);
    assert_eq!(
        c.trade_line_at(right - 1.0, y - 9.0),
        Some((0, TradeLinePart::Text))
    );
    // 左右沒疊到（膠囊在框的右邊、右緣內那 8px 裡）：不動
    c.set_trade_line_keepout(vec![(pw - 6.0, y - 10.0, 6.0, 20.0)]);
    assert_eq!(
        c.trade_line_at(right - 1.0, y - 9.0),
        Some((0, TradeLinePart::Text))
    );
    // 左右沒疊到（膠囊在框的左邊）：不動
    c.set_trade_line_keepout(vec![(0.0, y - 10.0, 100.0, 20.0)]);
    assert_eq!(
        c.trade_line_at(right - 1.0, y - 9.0),
        Some((0, TradeLinePart::Text))
    );
}

/// 量價分布：價值區淡色底（VAH 到 VAL、整個圖區寬）、貼左緣
#[test]
fn value_area_band_and_left_volume_profile() {
    use common_chart::chart::{ValueArea, VolumeProfile, VpLevel, VpMode};
    let mut c = chart();
    let pw = c.render().layout.pane_width;
    let h = c.render().layout.pane_height;
    let y = |p: f64| c.series_price_to_y(Source::Candles, p).unwrap();
    let (y550, y450, yneg) = (y(550.0), y(450.0), y(-100.0));
    c.set_value_area(Some(ValueArea {
        high: 550.0,
        low: 450.0,
        color: "va".into(),
    }));
    let rects = |c: &mut Chart, color: &str| -> Vec<(f64, f64, f64, f64)> {
        c.render()
            .overlay
            .iter()
            .filter_map(|p| match p {
                Prim::Rect {
                    x,
                    y,
                    w,
                    h,
                    color: cl,
                } if cl == color => Some((*x, *y, *w, *h)),
                _ => None,
            })
            .collect()
    };
    assert_eq!(rects(&mut c, "va"), [(0.0, y550, pw, y450 - y550)]);
    // 一半跑出上緣：切在 0；同價：至少 1px
    c.set_value_area(Some(ValueArea {
        high: 9000.0,
        low: 450.0,
        color: "va".into(),
    }));
    assert_eq!(rects(&mut c, "va"), [(0.0, 0.0, pw, y450)]);
    c.set_value_area(Some(ValueArea {
        high: 500.0,
        low: 500.0,
        color: "va".into(),
    }));
    assert_eq!(rects(&mut c, "va")[0].3, 1.0);
    // 整塊在畫面下面：不畫
    c.set_value_area(Some(ValueArea {
        high: -100.0,
        low: -200.0,
        color: "va".into(),
    }));
    assert!(rects(&mut c, "va").is_empty());
    assert!(yneg > h);
    c.set_value_area(None);
    // 量價分布貼左緣：長條從 x=0 開始
    c.set_volume_profile(Some(VolumeProfile {
        levels: vec![VpLevel {
            price: 500.0,
            total_volume: 10.0,
            buy_volume: 0.0,
            sell_volume: 0.0,
        }],
        mode: VpMode::DailyApprox,
        up_color: "#ef5350".into(),
        down_color: "#26a69a".into(),
        accent_color: "#2962ff".into(),
    }));
    let bar = |c: &mut Chart| rects(c, "rgba(41, 98, 255, 0.65)")[0];
    let w = bar(&mut c).2;
    assert_eq!(bar(&mut c).0, pw - w);
    c.set_volume_profile_left(true);
    assert_eq!(bar(&mut c).0, 0.0);
}

fn one_level_vp() -> common_chart::chart::VolumeProfile {
    use common_chart::chart::{VolumeProfile, VpLevel, VpMode};
    VolumeProfile {
        levels: vec![VpLevel {
            price: 500.0,
            total_volume: 10.0,
            buy_volume: 0.0,
            sell_volume: 0.0,
        }],
        mode: VpMode::DailyApprox,
        up_color: "#ef5350".into(),
        down_color: "#26a69a".into(),
        accent_color: "#2962ff".into(),
    }
}

/// K 棒讓開右邊的量價分布：最後一根移到長條左邊、距離長條跟原本距離右緣一樣；副圖跟著讓，上下對齊
#[test]
fn candles_make_room_for_volume_profile() {
    let last_x = |c: &Chart| {
        let ts = c.time_scale();
        ts.index_to_coordinate(ts.base_index())
    };
    let mut c = chart();
    let pw = c.render().layout.pane_width;
    let gap = pw - last_x(&c);
    // 預設（網站原樣）：有量價分布也不讓
    c.set_volume_profile(Some(one_level_vp()));
    c.render();
    assert_eq!(pw - last_x(&c), gap);
    c.set_volume_profile_reserve(true);
    c.render();
    // 640 寬（不到 768）：圖區 12% 是長條
    let hw = pw * 0.12;
    assert_eq!(c.time_scale().width(), pw - hw);
    assert!((pw - hw - last_x(&c) - gap).abs() < 1e-9);
    // 長條區寬自己給：K 棒讓的寬跟著變；None 回到網站的比例
    c.set_volume_profile_width(Some(0.3));
    c.render();
    assert!((c.time_scale().width() - pw * 0.7).abs() < 1e-9);
    // 長條本身也照這個寬：只有一個價位，就是整個長條區
    let bar_w = c.render().overlay.iter().find_map(|p| match p {
        Prim::Rect { w, color, .. } if color.starts_with("rgba(41, 98, 255") => Some(*w),
        _ => None,
    });
    assert!((bar_w.unwrap() - pw * 0.3).abs() < 1e-9);
    c.set_volume_profile_width(None);
    c.render();
    assert_eq!(c.time_scale().width(), pw - hw);
    // 價值區外面的長條畫淡：500 在 510～520 外面；沒開、或沒給價值區，都是原本的 0.65
    let bar = |c: &mut Chart| {
        c.render()
            .overlay
            .iter()
            .find_map(|p| match p {
                Prim::Rect { color, .. } if color.starts_with("rgba(41, 98, 255") => {
                    Some(color.clone())
                }
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(bar(&mut c), "rgba(41, 98, 255, 0.65)");
    c.set_volume_profile_dim_outside(true);
    assert_eq!(bar(&mut c), "rgba(41, 98, 255, 0.65)");
    c.set_value_area(Some(common_chart::chart::ValueArea {
        high: 520.0,
        low: 510.0,
        color: "va".into(),
    }));
    assert_eq!(bar(&mut c), "rgba(41, 98, 255, 0.25)");
    c.set_volume_profile_dim_outside(false);
    assert_eq!(bar(&mut c), "rgba(41, 98, 255, 0.65)");
    c.set_value_area(None);
    // 讓位時圖內的膠囊右緣靠到長條區左邊，不蓋住長條
    c.set_pane_pills(vec![common_chart::chart::AxisPill {
        label: "POC".into(),
        color: "#123456".into(),
        value: common_chart::chart::PillValue::Fixed(500.0),
        emphasis: false,
        outline_on: None,
        format: None,
    }]);
    let right_of = |c: &mut Chart| {
        (c.render().overlay.iter())
            .find_map(|p| match p {
                Prim::Text { text, x, .. } if text.starts_with("POC") => Some(*x),
                _ => None,
            })
            .expect("膠囊有畫")
    };
    let reserved = right_of(&mut c);
    assert!(reserved < pw - hw, "{reserved} {pw} {hw}");
    c.set_volume_profile_reserve(false);
    assert!((right_of(&mut c) - reserved - hw).abs() < 1.0);
    c.set_volume_profile_reserve(true);
    c.set_pane_pills(Vec::new());
    // 開買賣差、手上是日 K 估算：不畫、K 棒也不讓
    c.set_volume_profile_delta(true);
    c.render();
    assert_eq!(c.time_scale().width(), pw);
    assert!(c
        .render()
        .overlay
        .iter()
        .all(|p| !matches!(p, Prim::Rect { color, .. } if color.starts_with("rgba(41, 98, 255"))));
    c.set_volume_profile_delta(false);
    c.render();
    assert_eq!(c.time_scale().width(), pw - hw);
    // 長條貼左緣、或拿掉量價分布：不讓
    c.set_volume_profile_left(true);
    c.render();
    assert_eq!(c.time_scale().width(), pw);
    c.set_volume_profile_left(false);
    c.set_volume_profile(None);
    c.render();
    assert_eq!(c.time_scale().width(), pw);

    let mut main = chart();
    main.set_volume_profile(Some(one_level_vp()));
    main.set_volume_profile_reserve(true);
    let mut st = ChartStack::new(main, 640.0, 600.0);
    st.add_pane(chart(), 1.0);
    st.render();
    let (a, b) = (st.pane(0).time_scale(), st.pane(1).time_scale());
    assert_eq!(a.width(), pw - hw);
    assert_eq!(b.width(), a.width());
    assert_eq!(last_x(st.pane(1)), last_x(st.pane(0)));
    // 有左軸時，長條寬照「扣掉左軸的圖寬」決定比例：780 寬扣掉左軸不到 768 → 12%
    let mut o = ChartOptions {
        volume: None,
        ..Default::default()
    };
    o.left_price_scale.visible = true;
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 780.0, 400.0);
    c.set_data(
        (0..40)
            .map(|i| Bar {
                time: HorzTime::Timestamp(1_767_225_600 + i * 86400),
                open: 500.0,
                high: 600.0,
                low: 400.0,
                close: 500.0,
                volume: 0.0,
            })
            .collect(),
    );
    c.set_histograms(vec![common_chart::chart::Histogram {
        values: vec![Some(1.0); 40],
        colors: vec![],
        options: common_chart::chart::HistogramOptions {
            left_scale: true,
            ..Default::default()
        },
    }]);
    c.set_volume_profile(Some(one_level_vp()));
    c.set_volume_profile_reserve(true);
    let l = c.render().layout;
    assert!(l.left_axis_width > 12.0 && 780.0 - l.left_axis_width < 768.0);
    assert!((c.time_scale().width() - l.pane_width * 0.88).abs() < 1e-9);
    // 交易線的框讓開長條區也照同一個寬：框（寬 20）右緣在長條左邊 6px
    c.set_trade_lines(
        vec![common_chart::chart::TradeLine {
            price: 500.0,
            color: "#111111".into(),
            dashed: true,
            text: "X".into(),
            quantity: String::new(),
            actions: vec![],
            alert: false,
            handle: false,
            series: Source::Candles,
        }],
        "s",
    );
    let y = c.series_price_to_y(Source::Candles, 500.0).unwrap();
    let box_right = l.pane_width * 0.88 - 6.0;
    assert_eq!(
        c.trade_line_at(box_right - 1.0, y - 9.0),
        Some((0, common_chart::chart::TradeLinePart::Text))
    );
    // 圖區窄到剛好等於長條最小寬 40：不讓（不然 K 棒沒地方畫）
    let mut c = chart();
    c.set_volume_profile(Some(one_level_vp()));
    c.set_volume_profile_reserve(true);
    let axis = 640.0 - c.render().layout.pane_width;
    c.resize(40.0 + axis, 400.0);
    assert_eq!(c.render().layout.pane_width, 40.0);
    assert_eq!(c.time_scale().width(), 40.0);
    // 主圖拿掉量價分布：副圖也不讓了
    st.pane_mut(0).set_volume_profile(None);
    st.render();
    assert_eq!(st.pane(1).time_scale().width(), pw);
}

/// 畫線整條平移：時間照拖過幾根移、價格照像素移；移出時間軸範圍回 None
#[test]
fn move_drawing_shifts_every_point() {
    use common_chart::chart::{Drawing, DrawingKind, DrawingPoint, DrawingStyle};
    let t = |i: i64| (1_767_225_600 + i * 86400).to_string();
    let mut c = chart();
    c.render();
    c.set_drawings(vec![Drawing {
        kind: DrawingKind::Trendline,
        points: vec![
            DrawingPoint {
                time: t(10),
                price: 450.0,
            },
            DrawingPoint {
                time: t(20),
                price: 550.0,
            },
        ],
        style: DrawingStyle {
            color: "#000".into(),
            line_width: 1.0,
            dashed: false,
            text: None,
        },
    }]);
    let x = |i: i64| c.time_scale().index_to_coordinate(i);
    let y = |p: f64| c.series_price_to_y(Source::Candles, p).unwrap();
    // 從第 12 根拖到第 15 根、往下拖 50 元那麼多像素
    let dy = y(400.0) - y(450.0);
    let moved = c
        .move_drawing(0, (x(12), y(500.0)), (x(15), y(500.0) + dy))
        .unwrap();
    assert_eq!(moved.len(), 2);
    assert_eq!(
        (moved[0].time.as_str(), moved[1].time.as_str()),
        (t(13).as_str(), t(23).as_str())
    );
    assert!((moved[0].price - 400.0).abs() < 1e-6 && (moved[1].price - 500.0).abs() < 1e-6);
    // 往右拖 20 根：第二點會到第 40 根（最後一根是 39）→ None
    assert_eq!(c.move_drawing(0, (x(12), 0.0), (x(32), 0.0)), None);
    // 往左拖 10 根剛好到第 0 根：可以；再多一根 → None
    assert_eq!(
        c.move_drawing(0, (x(12), 0.0), (x(2), 0.0)).unwrap()[0].time,
        t(0)
    );
    assert_eq!(c.move_drawing(0, (x(12), 0.0), (x(1), 0.0)), None);
    // 沒有這條
    assert_eq!(c.move_drawing(1, (0.0, 0.0), (1.0, 1.0)), None);
}

/// 堆疊面積：原始值換成 0 線＋累加線，每兩條之間一塊填色；有一層缺值那一點整疊不畫
#[test]
fn stacked_areas_accumulate_layers() {
    use common_chart::chart::{stacked_areas, StackedSeries};
    let layer = |v: Vec<Option<f64>>, c: &str| StackedSeries {
        values: v,
        line_color: c.into(),
        fill_color: format!("{c}-fill"),
    };
    let (lines, bands) = stacked_areas(
        &[
            layer(vec![Some(10.0), Some(20.0), Some(30.0)], "a"),
            layer(vec![Some(5.0), None, Some(5.0)], "b"),
            layer(vec![Some(1.0), Some(1.0), Some(1.0)], "c"),
        ],
        4,
    );
    let vals: Vec<Vec<Option<f64>>> = lines.iter().map(|l| l.values.clone()).collect();
    assert_eq!(
        vals,
        [
            vec![Some(0.0), None, Some(0.0)],
            vec![Some(10.0), None, Some(30.0)],
            vec![Some(15.0), None, Some(35.0)],
            vec![Some(16.0), None, Some(36.0)],
        ]
    );
    let colors: Vec<&str> = lines.iter().map(|l| l.options.color.as_str()).collect();
    assert_eq!(colors, ["rgba(0, 0, 0, 0)", "a", "b", "c"]);
    assert!(!lines[0].options.crosshair_marker_visible);
    let b: Vec<(usize, usize, &str)> = bands
        .iter()
        .map(|b| (b.upper, b.lower, b.color.as_str()))
        .collect();
    assert_eq!(b, [(5, 4, "a-fill"), (6, 5, "b-fill"), (7, 6, "c-fill")]);
    // 畫得出來：三塊填色
    let mut c = chart();
    let (lines, bands) = stacked_areas(
        &[
            layer(vec![Some(100.0); 40], "a"),
            layer(vec![Some(100.0); 40], "b"),
        ],
        0,
    );
    c.set_lines(lines);
    c.set_bands(bands);
    let f = c.render();
    for col in ["a-fill", "b-fill"] {
        assert!(f
            .pane
            .iter()
            .any(|p| matches!(p, Prim::Fill { color, .. } if color == col)));
    }
}

/// 標記沒照時間排（App 把事件、型態、成交幾份併在一起）：同一根的還是往外疊，排前面的離 K 棒近
#[test]
fn unsorted_markers_still_stack_on_the_same_bar() {
    use common_chart::chart::{MarkerPosition, MarkerShape, SeriesMarker};
    let day = |i: i64| HorzTime::Timestamp(1_767_225_600 + i * 86400);
    let m = |i: i64, text: &str| SeriesMarker {
        time: day(i),
        position: MarkerPosition::AboveBar,
        shape: MarkerShape::ArrowDown,
        color: "#000".into(),
        text: text.into(),
        size: 1.0,
    };
    let mut c = chart();
    c.set_markers(vec![m(20, "A"), m(10, "B"), m(20, "C")]);
    let f = c.render();
    let at = |t: &str| {
        f.pane
            .iter()
            .find_map(|p| match p {
                Prim::Text { text, x, y, .. } if text == t => Some((*x, *y)),
                _ => None,
            })
            .unwrap()
    };
    let (a, b, cc) = (at("A"), at("B"), at("C"));
    assert_eq!(a.0, cc.0);
    assert!(b.0 < a.0);
    // A 排前面、離 K 棒近；C 疊在它上面（差一個標記高＋字高以上）
    assert!(cc.1 < a.1 - 10.0, "{a:?} {cc:?}");
    // B 那根只有它自己：跟 A 一樣是第一層
    assert_eq!(b.1, a.1);
}

/// 點哪一條線（網站累積圖點圖選分點）：游標那一根上下最近、差不到 12px 的那條；沒值的點用前後內插
#[test]
fn nearest_line_by_vertical_distance() {
    use common_chart::chart::{Line, LineOptions};
    let mut c = chart();
    let mut gap = vec![None; 40];
    gap[10] = Some(420.0);
    gap[30] = Some(520.0);
    c.set_lines(vec![
        Line {
            values: vec![Some(450.0); 40],
            options: LineOptions::moving_average("#111"),
        },
        Line {
            values: gap,
            options: LineOptions::moving_average("#222"),
        },
    ]);
    c.render();
    let x = |i: i64| c.time_scale().index_to_coordinate(i);
    let y = |p: f64| c.series_price_to_y(Source::Candles, p).unwrap();
    // 第 20 根：第二條內插成 470；游標在 468 → 第二條
    assert_eq!(c.nearest_line(x(20), y(468.0), 12.0), Some(1));
    // 游標在 452 → 第一條（450）
    assert_eq!(c.nearest_line(x(20), y(452.0), 12.0), Some(0));
    // 第 35 根在第二條最後一點之後：用 520；第 5 根在第一點之前：用 420
    assert_eq!(c.nearest_line(x(35), y(519.0), 12.0), Some(1));
    assert_eq!(c.nearest_line(x(5), y(421.0), 12.0), Some(1));
    // 剛好差 12px 不算（網站是 < 12）；差 11 算
    let y450 = y(450.0);
    assert_eq!(c.nearest_line(x(35), y450 + 12.0, 12.0), None);
    assert_eq!(c.nearest_line(x(35), y450 + 11.0, 12.0), Some(0));
    // 時間軸範圍外（最後一根是第 39 根：第 40 根就算外面）
    assert_eq!(c.nearest_line(x(39), y450, 12.0), Some(0));
    assert_eq!(c.nearest_line(x(40), y450, 12.0), None);
    assert_eq!(c.nearest_line(x(45), y450, 12.0), None);
    assert_eq!(c.nearest_line(x(-3), y450, 12.0), None);
}

/// 建好之後切十字線模式，主圖副圖一起：隱藏時都不畫；完整時價格標籤是游標的價，不吸到收盤 500
#[test]
fn stack_switches_crosshair_mode_on_every_pane() {
    let mut st = ChartStack::new(chart(), 640.0, 600.0);
    st.add_pane(chart(), 1.0);
    st.render();
    let x = st.pane(0).time_scale().index_to_coordinate(20);
    let label = |st: &ChartStack| -> Vec<String> {
        st.render_cursor()[0]
            .price_axis_top
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    st.set_crosshair_position(x, 10.0);
    assert_eq!(label(&st), ["500.00"]);
    st.set_crosshair_mode(CrosshairMode::Hidden);
    st.set_crosshair_position(x, 10.0);
    // 跟沒有十字線時畫的一樣（只有清畫布、圖例）
    let hidden = st.render_cursor();
    st.clear_crosshair();
    let none = st.render_cursor();
    for (h, n) in hidden.iter().zip(&none) {
        assert_eq!(h.pane_top, n.pane_top);
        assert_eq!(h.price_axis_top, n.price_axis_top);
        assert_eq!(h.time_axis_top, n.time_axis_top);
    }
    st.set_crosshair_mode(CrosshairMode::Normal);
    st.set_crosshair_position(x, 10.0);
    assert_ne!(label(&st), ["500.00"]);
    assert!(!st.render_cursor()[1].pane_top.is_empty());
}

/// 主圖有量柱（電腦版 K 線）：價位落在量能區的委託線當成跑出畫面，框貼在價格區下緣（量柱區上緣）加 ▼、不畫線；
/// 那個價的膠囊也夾在量柱區上緣以上（12/14 電腦版委託線截圖：58.96、49.14 畫進量能區）
#[test]
fn trade_lines_and_pills_stay_above_volume() {
    use common_chart::chart::{AxisPill, PillValue, TradeLine, TradeLinePart, VolumeOptions};
    let mut o = ChartOptions {
        volume: Some(VolumeOptions {
            up_color: "#00ff00".into(),
            down_color: "#ff0000".into(),
            flat_color: None,
            scale_margin_top: 0.8,
            scale_margin_bottom: 0.0,
        }),
        ..Default::default()
    };
    o.right_price_scale.scale_margins_top = 0.0;
    o.right_price_scale.scale_margins_bottom = 0.25;
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    c.set_data(
        (0..40)
            .map(|i| Bar {
                time: HorzTime::Timestamp(1_767_225_600 + i * 86400),
                open: 500.0,
                high: 600.0,
                low: 400.0,
                close: 500.0,
                volume: 100.0,
            })
            .collect(),
    );
    c.fit_content();
    let f = c.render();
    let (pw, h) = (f.layout.pane_width, f.layout.pane_height);
    let vol_top = h * 0.8;
    let (y400, y500) = (
        c.series_price_to_y(Source::Candles, 400.0).unwrap(),
        c.series_price_to_y(Source::Candles, 500.0).unwrap(),
    );
    // 往下推到量能區中間（0.9 h）的價
    let price = 400.0 - (h * 0.9 - y400) / ((y400 - y500) / 100.0);
    assert!(c.series_price_to_y(Source::Candles, price).unwrap() > vol_top);
    c.set_trade_lines(
        vec![TradeLine {
            price,
            color: "#111111".into(),
            dashed: true,
            text: "X".into(),
            quantity: String::new(),
            actions: vec![],
            alert: false,
            handle: false,
            series: Source::Candles,
        }],
        "s",
    );
    assert_eq!(
        c.trade_line_at(pw - 9.0, vol_top - 10.0 + 1.0),
        Some((0, TradeLinePart::Text)),
        "框貼在量柱區上緣"
    );
    assert_eq!(c.trade_line_at(10.0, h * 0.9), None, "量能區不畫線");
    c.set_axis_pills(vec![AxisPill {
        label: "委".into(),
        color: "#111111".into(),
        value: PillValue::Fixed(price),
        emphasis: false,
        outline_on: None,
        format: None,
    }]);
    let ys: Vec<f64> = (c.render().overlay.iter())
        .filter_map(|p| match p {
            Prim::Text { text, y, .. } if text.contains('委') => Some(*y),
            _ => None,
        })
        .collect();
    assert!(
        !ys.is_empty() && ys.iter().all(|&y| y < vol_top),
        "{ys:?} {vol_top}"
    );
}
