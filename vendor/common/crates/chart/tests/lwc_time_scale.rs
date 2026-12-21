//! 對照 tools/lwc-oracle/cases/time-scale.ts 產生的 fixtures/time-scale.json。
use common_chart::model::horz_scale_time::{HorzTime, Locale};
use common_chart::model::time_scale::{TimeScale, TimeScaleOptions};
use serde_json::Value;

const EPS: f64 = 1e-9;

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn time(v: &Value) -> HorzTime {
    match v {
        Value::String(s) => HorzTime::parse_business_day(s).unwrap(),
        _ => HorzTime::Timestamp(v.as_i64().unwrap()),
    }
}

#[test]
fn time_scale_matches_lightweight_charts() {
    let data: Value = serde_json::from_str(include_str!("fixtures/time-scale.json")).unwrap();
    for case in data["cases"].as_array().unwrap() {
        let inp = &case["input"];
        let name = inp["name"].as_str().unwrap();
        let mut opts = TimeScaleOptions {
            time_visible: inp
                .get("timeVisible")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            month_on_first_tick: false,
            ..Default::default()
        };
        opts.seconds_visible = inp
            .get("secondsVisible")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if let Some(o) = inp.get("options") {
            if let Some(v) = o.get("rightOffset") {
                opts.right_offset = f(v);
            }
            if let Some(v) = o.get("uniformDistribution") {
                opts.uniform_distribution = v.as_bool().unwrap();
            }
        }
        let locale = match inp["locale"].as_str().unwrap() {
            "zh-TW" => Locale::ZhTw,
            _ => Locale::EnUs,
        };
        let mut ts = TimeScale::new(opts, f(&case["fontSize"]), locale);
        ts.set_width(f(&case["timeScaleWidth"]));

        let mut times: Vec<HorzTime> = Vec::new();
        for op in inp["ops"].as_array().unwrap() {
            match op["op"].as_str().unwrap() {
                "setData" => {
                    times = op["times"].as_array().unwrap().iter().map(time).collect();
                    ts.set_series_times(&times);
                }
                "update" => {
                    let t = time(&op["time"]);
                    ts.update_series_time(t);
                }
                "scrollToPosition" => ts.set_right_offset(f(&op["position"])),
                "barSpacing" => ts.set_bar_spacing(f(&op["value"])),
                "rightOffset" => ts.set_right_offset(f(&op["value"])),
                "fitContent" => ts.fit_content(),
                "setVisibleLogicalRange" => ts.set_logical_range(f(&op["from"]), f(&op["to"])),
                "zoom" => ts.zoom_time(f(&op["x"]), f(&op["scale"])),
                "setVisibleRange" => ts.set_visible_time_range(time(&op["from"]), time(&op["to"])),
                "scroll" => {
                    ts.start_scroll(f(&op["from"]));
                    ts.scroll_to(f(&op["to"]));
                    ts.end_scroll();
                }
                other => panic!("unknown op {other}"),
            }
        }

        let got_ts: Vec<i64> = ts.points().iter().map(|p| p.time.timestamp()).collect();
        let want_ts: Vec<i64> = case["timestamps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_i64().unwrap())
            .collect();
        assert_eq!(got_ts, want_ts, "{name}: 時間點");
        let got_w: Vec<u32> = ts.points().iter().map(|p| p.weight).collect();
        let want_w: Vec<u32> = case["weights"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u32)
            .collect();
        assert_eq!(got_w, want_w, "{name}: 權重");

        assert!(
            (ts.bar_spacing() - f(&case["barSpacing"])).abs() < EPS,
            "{name}: barSpacing {} vs {}",
            ts.bar_spacing(),
            case["barSpacing"]
        );
        assert!(
            (ts.right_offset() - f(&case["rightOffset"])).abs() < EPS,
            "{name}: rightOffset {} vs {}",
            ts.right_offset(),
            case["rightOffset"]
        );
        assert_eq!(
            ts.base_index(),
            case["baseIndex"].as_i64().unwrap(),
            "{name}: baseIndex"
        );
        let lr = ts.visible_logical_range().unwrap();
        let want = case["logicalRange"].as_array().unwrap();
        assert!(
            (lr.0 - f(&want[0])).abs() < EPS && (lr.1 - f(&want[1])).abs() < EPS,
            "{name}: logicalRange {lr:?} vs {want:?}"
        );
        let sr = ts.visible_strict_range().unwrap();
        let want = case["strictRange"].as_array().unwrap();
        assert_eq!(
            (sr.0, sr.1),
            (want[0].as_i64().unwrap(), want[1].as_i64().unwrap()),
            "{name}: strictRange"
        );

        let marks = ts.marks();
        let want = case["marks"].as_array().unwrap();
        let got_l: Vec<(String, u32)> = marks.iter().map(|m| (m.label.clone(), m.weight)).collect();
        let want_l: Vec<(String, u32)> = want
            .iter()
            .map(|m| {
                (
                    m["label"].as_str().unwrap().to_string(),
                    m["weight"].as_u64().unwrap() as u32,
                )
            })
            .collect();
        assert_eq!(got_l, want_l, "{name}: 刻度文字和權重");
        for (m, w) in marks.iter().zip(want) {
            assert!(
                (m.coord - f(&w["coord"])).abs() < EPS,
                "{name}: 刻度 {} 座標 {} vs {}",
                m.label,
                m.coord,
                w["coord"]
            );
            assert_eq!(
                m.need_align_coordinate,
                w["needAlignCoordinate"].as_bool().unwrap(),
                "{name}: needAlignCoordinate"
            );
        }

        for p in case["indexToCoordinate"].as_array().unwrap() {
            let i = p[0].as_i64().unwrap();
            assert!(
                (ts.index_to_coordinate(i) - f(&p[1])).abs() < EPS,
                "{name}: indexToCoordinate({i})"
            );
        }
        for p in case["coordinateToIndex"].as_array().unwrap() {
            let x = f(&p[0]);
            assert_eq!(
                ts.coordinate_to_index(x),
                p[1].as_i64().unwrap(),
                "{name}: coordinateToIndex({x})"
            );
        }
        let _ = &times;
    }
}
