//! 持倉熱力圖（網站 HoldingsHeatmap）：版面照網站 squarify 手算，顏色、字照 heatmapCells 的規則。
use common_chart::holdings::{HoldingCell, HoldingRect, HoldingsHeatmap};
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::Prim;

fn cell(code: &str, name: &str, weight: f64, change_pct: Option<f64>) -> HoldingCell {
    HoldingCell {
        code: code.into(),
        name: name.into(),
        weight,
        change_pct,
    }
}

fn map(non_trading: bool) -> HoldingsHeatmap {
    HoldingsHeatmap {
        width: 400.0,
        height: 200.0,
        cells: vec![
            cell("2330", &"X".repeat(40), 50.0, Some(6.0)),
            cell("2454", "聯發科", 30.0, Some(-1.0)),
            cell("2317", "鴻海", 20.0, Some(0.004)),
            // 融券淨值 ≤ 0 不列入
            cell("3008", "大立光", -2.0, Some(1.0)),
        ],
        non_trading,
        dark: true,
    }
}

fn rect(index: usize, x: f64, y: f64, w: f64, h: f64) -> HoldingRect {
    HoldingRect { index, x, y, w, h }
}

#[test]
fn layout_like_site_squarify() {
    let m = map(false);
    // 面積 40000／24000／16000：A 一欄 200 寬；B 一欄 120；剩 80×200 寬比高窄，C 沿上面一列。扣 2px 間隔
    assert_eq!(
        m.layout(),
        [
            rect(0, 0.0, 0.0, 198.0, 198.0),
            rect(1, 200.0, 0.0, 118.0, 198.0),
            rect(2, 320.0, 0.0, 78.0, 198.0),
        ]
    );
    assert_eq!(m.excluded(), 1);
    assert_eq!(m.hit(250.0, 100.0), Some(1));
    assert_eq!(m.hit(199.0, 100.0), None, "間隔不算");
}

type Txt = (String, f64, f64, String, String);

fn prims(m: &HoldingsHeatmap) -> (Vec<String>, Vec<Txt>) {
    let mut fills = Vec::new();
    let mut texts = Vec::new();
    for p in m.render(&FixedWidthMeasurer) {
        match p {
            Prim::Fill { color, .. } => fills.push(color),
            Prim::Text {
                text,
                x,
                y,
                font,
                color,
                ..
            } => texts.push((text, x, y, font, color)),
            _ => {}
        }
    }
    (fills, texts)
}

#[test]
fn colors_and_labels() {
    let (fills, texts) = prims(&map(false));
    // +6% 第 4 級 50%；-1% 第 2 級 20%；+0.004% 四捨五入是 0 → 平（surface-2）
    assert_eq!(
        fills,
        [
            "rgba(239, 83, 80, 0.5)",
            "rgba(38, 166, 154, 0.2)",
            "#141416"
        ]
    );
    let mono = "\"JetBrains Mono Variable\", \"Roboto Mono Variable\", monospace";
    let sans = "\"Inter Variable\", system-ui, sans-serif";
    // A 198×198：大字 14、三行（17.5＋12.5＋17.5＝47.5，從 75.25 起置中）；名字 190 寬只放得下 30 個字＋…
    assert_eq!(
        texts[..3],
        [
            (
                "2330".into(),
                99.0,
                84.0,
                format!("500 14px {mono}"),
                "rgb(250, 250, 250)".into()
            ),
            (
                format!("{}…", "X".repeat(30)),
                99.0,
                99.0,
                format!("10px {sans}"),
                "rgb(250, 250, 250)".into()
            ),
            (
                "+6.00%".into(),
                99.0,
                114.0,
                format!("600 14px {mono}"),
                "rgb(250, 250, 250)".into()
            ),
        ]
    );
    // B 118 寬：三行、字 12；跌 1% 第 2 級：有底色的字同前景色、不粗
    assert_eq!(texts[5].0, "-1.00%");
    assert_eq!(
        (texts[5].3.as_str(), texts[5].4.as_str()),
        (format!("12px {mono}").as_str(), "rgb(250, 250, 250)")
    );
    // C 78 寬：只有代號＋%
    let c: Vec<&str> = texts[6..].iter().map(|t| t.0.as_str()).collect();
    assert_eq!(c, ["2317", "0.00%"]);
}

#[test]
fn non_trading_gray_with_weight() {
    let (fills, texts) = prims(&map(true));
    assert!(fills.iter().all(|f| f == "#141416"), "{fills:?}");
    assert_eq!(texts[2].0, "50%");
    assert_eq!(texts.last().unwrap().0, "20%");
}

#[test]
fn tiny_holding_gets_min_area() {
    // 400×200：最小 40×28＝1120 px² ＝ 1.4%。0.3% 撐到 1.4%：A 98.6% 一欄 394.4 寬，B 剩 5.6 寬（扣間隔 3.6）
    let m = HoldingsHeatmap {
        width: 400.0,
        height: 200.0,
        cells: vec![cell("A", "", 98.62, None), cell("B", "", 0.3, None)],
        non_trading: false,
        dark: false,
    };
    let r = m.layout();
    assert!((r[0].w - 392.4).abs() < 1e-9, "{r:?}");
    assert!((r[1].w - 3.6).abs() < 1e-9, "{r:?}");
}
