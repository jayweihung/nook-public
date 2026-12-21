//! 對照 tools/lwc-oracle/cases/price-scale.ts 產生的 fixtures/price-scale.json。
use common_chart::formatters::Formatter;
use common_chart::model::price_range::PriceRange;
use common_chart::model::price_scale::{
    PriceScale, PriceScaleMode, PriceScaleOptions, PriceSource,
};
use serde_json::Value;

/// 座標容許誤差（px）：同樣的浮點運算順序，應該完全一樣；留一點給 log/pow 的實作差異。
const EPS: f64 = 1e-9;

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn formatter(fmt: &Value) -> Formatter {
    let precision = fmt["precision"].as_u64().unwrap() as u32;
    let min_move = f(&fmt["minMove"]);
    match fmt["type"].as_str().unwrap() {
        "volume" => Formatter::volume(precision as usize),
        "percent" => Formatter::percentage(10u32.pow(precision)),
        _ => Formatter::price(precision, min_move),
    }
}

#[test]
fn price_scale_matches_lightweight_charts() {
    let data: Value = serde_json::from_str(include_str!("fixtures/price-scale.json")).unwrap();
    for case in data["cases"].as_array().unwrap() {
        let inp = &case["input"];
        let name = inp["name"].as_str().unwrap();
        let mut opts = PriceScaleOptions::default();
        if let Some(m) = inp.get("margins") {
            opts.scale_margins_top = f(&m["top"]);
            opts.scale_margins_bottom = f(&m["bottom"]);
        }
        opts.invert_scale = inp.get("invert").and_then(Value::as_bool).unwrap_or(false);
        opts.ensure_edge_tick_marks_visible =
            inp.get("edge").and_then(Value::as_bool).unwrap_or(false);
        opts.entire_text_only = inp
            .get("entireTextOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(d) = inp.get("tickMarkDensity") {
            opts.tick_mark_density = f(d);
        }
        opts.mode = match inp["mode"].as_u64().unwrap() {
            0 => PriceScaleMode::Normal,
            1 => PriceScaleMode::Logarithmic,
            2 => PriceScaleMode::Percentage,
            _ => PriceScaleMode::IndexedTo100,
        };
        let sources: Vec<PriceSource> = inp["sources"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, s)| PriceSource {
                first_value: Some((f(&s["first"]), 0)),
                range: Some(PriceRange::new(f(&s["min"]), f(&s["max"]))),
                margins: s
                    .get("marginAbove")
                    .map(|a| (f(a), s.get("marginBelow").map(f).unwrap_or(0.0))),
                base: 1.0 / f(&s["format"]["minMove"]),
                zorder: i as i32,
                formatter: formatter(&s["format"]),
            })
            .collect();

        let mut ps = PriceScale::new(opts, f(&case["fontSize"]));
        ps.set_height(f(&inp["height"]));
        ps.set_sources(sources);
        ps.recalculate_price_range();

        let r = ps.price_range().unwrap();
        let exp = case["priceRange"].as_array().unwrap();
        assert!(
            (r.min_value() - f(&exp[0])).abs() < EPS && (r.max_value() - f(&exp[1])).abs() < EPS,
            "{name}: priceRange {r:?} vs {exp:?}"
        );
        assert!(
            (ps.internal_height() - f(&case["internalHeight"])).abs() < EPS,
            "{name}: internalHeight"
        );

        let marks = ps.marks();
        let exp = case["marks"].as_array().unwrap();
        let got: Vec<String> = marks.iter().map(|m| m.label.clone()).collect();
        let want: Vec<String> = exp
            .iter()
            .map(|m| m["label"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(got, want, "{name}: 刻度文字");
        for (m, e) in marks.iter().zip(exp) {
            assert!(
                (m.coord - f(&e["coord"])).abs() < EPS,
                "{name}: 刻度 {} 座標 {} vs {}",
                m.label,
                m.coord,
                e["coord"]
            );
        }

        let first = ps.first_value().unwrap();
        for p in case["probes"].as_array().unwrap() {
            let price = f(&p["price"]);
            let y = ps.price_to_coordinate(price, first);
            assert!(
                (y - f(&p["y"])).abs() < EPS,
                "{name}: price {price} → y {y} vs {}",
                p["y"]
            );
            assert_eq!(
                ps.format_price(price, first),
                p["label"].as_str().unwrap(),
                "{name}: 價格文字"
            );
        }
    }
}

/// K 線主圖：下緣留給成交量（bottom 0.25），價格範圍很寬時軸會算到負的，開了 no_negative_marks 不標負值
#[test]
fn no_negative_marks_drops_labels_below_zero() {
    let marks = |no_negative| {
        let opts = PriceScaleOptions {
            scale_margins_top: 0.05,
            scale_margins_bottom: 0.25,
            no_negative_marks: no_negative,
            ..Default::default()
        };
        let mut ps = PriceScale::new(opts, 12.0);
        ps.set_height(600.0);
        ps.set_sources(vec![PriceSource {
            first_value: Some((62.0, 0)),
            range: Some(PriceRange::new(62.0, 628.0)),
            margins: None,
            base: 100.0,
            zorder: 0,
            formatter: Formatter::price(2, 0.01),
        }]);
        ps.recalculate_price_range();
        ps.marks()
    };
    assert!(
        marks(false).iter().any(|m| m.logical < 0.0),
        "預設照 lightweight-charts 會有負的"
    );
    let m = marks(true);
    assert!(!m.is_empty() && m.iter().all(|m| m.logical >= 0.0));
}
