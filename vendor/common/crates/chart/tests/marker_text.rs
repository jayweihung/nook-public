//! App 的型態標籤：相鄰兩根都有字時，開 `marker_text_spread` 後面那個往上移一行，不疊在一起。資料在這裡造，預期值手算。
use common_chart::chart::{Bar, Chart, ChartOptions, MarkerPosition, SeriesMarker};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::markers::MarkerShape;
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::Prim;

fn label_ys(spread: bool) -> Vec<f64> {
    let o = ChartOptions {
        marker_text_spread: spread,
        ..Default::default()
    };
    let mut chart = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    let day = |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
    chart.set_data(
        (0..30)
            .map(|i| Bar {
                time: day(i),
                open: 100.0,
                high: 101.0,
                low: 99.0,
                close: 100.0,
                volume: 1.0,
            })
            .collect(),
    );
    chart.set_markers(
        [28, 29]
            .map(|i| SeriesMarker {
                time: day(i),
                position: MarkerPosition::AboveBar,
                shape: MarkerShape::ArrowDown,
                color: "#f00".into(),
                text: "光頭光腳".into(),
                size: 1.0,
            })
            .into(),
    );
    chart
        .render()
        .pane
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, y, .. } if text == "光頭光腳" => Some(*y),
            _ => None,
        })
        .collect()
}

#[test]
fn adjacent_marker_texts_move_apart_when_spread() {
    let site = label_ys(false);
    assert_eq!(site.len(), 2);
    assert_eq!(site[0], site[1]); // 網站原樣：同高、疊在一起
    let app = label_ys(true);
    // 字級 12：後面那個往上 14.4
    assert!((app[0] - app[1] - 14.4).abs() < 1e-9, "{app:?}");
}

/// `marker_text_background`：字底下先塗底色，而且標記畫在均線後面（不被線蓋住）
#[test]
fn marker_text_background_drawn_after_lines() {
    let pane = |bg: Option<&str>| {
        let o = ChartOptions {
            marker_text_background: bg.map(String::from),
            ..Default::default()
        };
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
        let day =
            |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
        c.set_data(
            (0..30)
                .map(|i| Bar {
                    time: day(i),
                    open: 100.0,
                    high: 101.0,
                    low: 99.0,
                    close: 100.0,
                    volume: 1.0,
                })
                .collect(),
        );
        c.set_lines(vec![common_chart::chart::Line {
            values: vec![Some(102.0); 30],
            options: common_chart::chart::LineOptions::moving_average("#3b82f6"),
        }]);
        c.set_markers(vec![SeriesMarker {
            time: day(10),
            position: MarkerPosition::AboveBar,
            shape: MarkerShape::Circle,
            color: "#26a69a".into(),
            text: "吞噬".into(),
            size: 1.0,
        }]);
        c.render().pane
    };
    let pos = |p: &[Prim], f: &dyn Fn(&Prim) -> bool| p.iter().position(f).unwrap();
    let is_text = |p: &Prim| matches!(p, Prim::Text { text, .. } if text == "吞噬");
    let is_line = |p: &Prim| matches!(p, Prim::Stroke { color, .. } if color == "#3b82f6");
    // 網站原樣：沒有底、字在均線前面畫（會被線蓋）
    let site = pane(None);
    assert!(pos(&site, &is_text) < pos(&site, &is_line));
    assert!(!site
        .iter()
        .any(|p| matches!(p, Prim::Fill { color, .. } if color == "#131722")));
    // App：底色在字前面，字在均線後面
    let app = pane(Some("#131722"));
    let bg = pos(
        &app,
        &|p| matches!(p, Prim::Fill { color, .. } if color == "#131722"),
    );
    assert!(bg < pos(&app, &is_text));
    assert!(pos(&app, &is_line) < bg);
}

/// spread 開著時：一根 K 棒上方標記的字（字框高 12×1.2），碰到從字那個高度橫過去的均線就往上移，靠右緣的字推回圖內
fn spread_case(line_at: Option<f64>, at: usize) -> (Chart, Vec<(f64, f64)>) {
    spread_case_with(line_at, at, None)
}

/// `tall`：右邊那根的最高價
fn spread_case_with(
    line_at: Option<f64>,
    at: usize,
    tall: Option<f64>,
) -> (Chart, Vec<(f64, f64)>) {
    let o = ChartOptions {
        marker_text_spread: true,
        ..Default::default()
    };
    let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
    let day = |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
    c.set_data(
        (0..30)
            .map(|i| Bar {
                time: day(i),
                open: 100.0,
                high: if i == at + 1 {
                    tall.unwrap_or(101.0)
                } else {
                    101.0
                },
                low: 99.0,
                close: 100.0,
                volume: 1.0,
            })
            .collect(),
    );
    // 另一條線把價格範圍撐到 90–110，好算 y
    let line = |v: Vec<Option<f64>>| common_chart::chart::Line {
        values: v,
        options: common_chart::chart::LineOptions::moving_average("#3b82f6"),
    };
    let mut lines = vec![line(
        (0..30)
            .map(|i| {
                Some(if i == 0 {
                    90.0
                } else if i == 1 {
                    110.0
                } else {
                    100.0
                })
            })
            .collect(),
    )];
    if let Some(v) = line_at {
        lines.push(line(vec![Some(v); 30]));
    }
    c.set_lines(lines);
    c.set_markers(vec![SeriesMarker {
        time: day(at),
        position: MarkerPosition::AboveBar,
        shape: MarkerShape::Circle,
        color: "#f00".into(),
        text: "光頭光腳".into(),
        size: 1.0,
    }]);
    c.fit_content();
    let pane = c.render().pane;
    let xy = pane
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, x, y, .. } if text == "光頭光腳" => Some((*x, *y)),
            _ => None,
        })
        .collect();
    (c, xy)
}

#[test]
fn spread_text_moves_off_a_line() {
    let (c, free) = spread_case(None, 15);
    assert_eq!(free.len(), 1);
    let fy = free[0].1;
    // 均線剛好橫過字的高度（價格在 90–110 裡面，不改價格範圍）：字往上移一行（14.4）
    let at = c.price_scale().coordinate_to_price(fy, 100.0);
    let (_, moved) = spread_case(Some(at), 15);
    assert_eq!(moved.len(), 1);
    assert!(
        (fy - moved[0].1 - 14.4).abs() < 1e-6,
        "{fy} → {}",
        moved[0].1
    );
}

#[test]
fn spread_text_stays_inside_right_edge() {
    let (c, xy) = spread_case(None, 29);
    let w = c.layout().pane_width;
    // FixedWidthMeasurer：每字 12×0.6… 用量字算右緣
    let tw = {
        use common_chart::render::text::TextMeasurer;
        FixedWidthMeasurer.measure("光頭光腳", "12px x").width
    };
    assert_eq!(xy.len(), 1);
    assert!(xy[0].0 + tw <= w, "{} + {tw} > {w}", xy[0].0);
}

#[test]
fn spread_text_moves_off_a_taller_neighbour_bar() {
    let (c, free) = spread_case(None, 15);
    let fy = free[0].1;
    // 右邊那根的最高點到字的高度：K 棒的影線穿過字框，往上移一行
    let tall = c.price_scale().coordinate_to_price(fy, 100.0);
    let (_, moved) = spread_case_with(None, 15, Some(tall));
    assert_eq!(moved.len(), 1);
    assert!(
        (fy - moved[0].1 - 14.4).abs() < 1e-6,
        "{fy} → {}",
        moved[0].1
    );
}

/// 標記的字不放到 App 疊的圖例底下（set_pill_keepout）：上面被佔走就放到標記右邊；四周都被佔走才不畫
#[test]
fn spread_text_avoids_keepout() {
    let run = |keep: Vec<[f64; 4]>| {
        let o = ChartOptions {
            marker_text_spread: true,
            ..Default::default()
        };
        let mut c = Chart::new(o, Box::new(FixedWidthMeasurer), 640.0, 400.0);
        let day =
            |i: usize| HorzTime::parse_business_day(&format!("2026-01-{:02}", i + 1)).unwrap();
        c.set_data(
            (0..30)
                .map(|i| Bar {
                    time: day(i),
                    open: 100.0,
                    high: 101.0,
                    low: 99.0,
                    close: 100.0,
                    volume: 1.0,
                })
                .collect(),
        );
        c.set_markers(vec![SeriesMarker {
            time: day(10),
            position: MarkerPosition::AboveBar,
            shape: MarkerShape::Circle,
            color: "#f00".into(),
            text: "吞噬".into(),
            size: 1.0,
        }]);
        c.set_pill_keepout(keep);
        c.fit_content();
        let f = c.render();
        let bar_x = c.time_scale().index_to_coordinate(10);
        let text = f.pane.iter().find_map(|p| match p {
            Prim::Text { text, x, y, .. } if text == "吞噬" => Some((*x, *y)),
            _ => None,
        });
        (bar_x, text)
    };
    let (bar_x, free) = run(Vec::new());
    let (x, y) = free.unwrap();
    // x 是字的左緣；兩個字寬 14.4
    assert!((x + 7.2 - bar_x).abs() < 1.0, "{x} {bar_x}");
    // 圖例蓋到字的下緣：字移到標記右邊、比原本低
    let (_, beside) = run(vec![[0.0, 0.0, 640.0, y + 6.0]]);
    let (x2, y2) = beside.expect("要放到旁邊");
    assert!(x2 > bar_x + 10.0 && y2 - 7.2 >= y + 6.0, "{x2} {y2} {y}");
    assert!(run(vec![[0.0, 0.0, 640.0, 400.0]]).1.is_none());
}
