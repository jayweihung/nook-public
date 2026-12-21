//! 熱力圖對 plotly.js 3.3.0 的輸出（tools/plotly-oracle/cases/heatmap.ts，網站 ContributionHeatmap 的設定）：
//! 整張圖，以及游標停在幾個格子上的提示框
use common_chart::heatmap::{Heatmap, HeatmapOptions};
use common_chart::render::text::FixedWidthMeasurer;
use serde_json::Value;

mod common;
use common::{compare, f};

#[test]
fn heatmap_matches_plotly() {
    let data: Value = serde_json::from_str(include_str!("fixtures/plotly-heatmap.json")).unwrap();
    let mut failed = Vec::new();
    for c in data["cases"].as_array().unwrap() {
        let inp = &c["input"];
        let name = inp["name"].as_str().unwrap();
        let strs = |k: &str| -> Vec<String> {
            inp[k]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().unwrap().to_string())
                .collect()
        };
        let z = inp["z"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_array().unwrap().iter().map(Value::as_f64).collect())
            .collect();
        let cap = f(&inp["cap"]);
        let mut o = HeatmapOptions::quarktech(inp["theme"].as_str() == Some("dark"));
        o.width = f(&inp["width"]);
        o.height = f(&inp["height"]);
        o.zmin = -cap;
        o.zmax = cap;
        // 答案的 customdata 就是 z
        let h = Heatmap {
            options: o,
            x: strs("dates"),
            y: strs("rows"),
            z,
            hover_values: Vec::new(),
        };
        let mut frames = vec![(name.to_string(), h.render(), &c["prims"])];
        for hv in c["hovers"].as_array().into_iter().flatten() {
            let (i, j) = (
                hv["i"].as_u64().unwrap() as usize,
                hv["j"].as_u64().unwrap() as usize,
            );
            frames.push((
                format!("{name} 提示框 ({i},{j})"),
                h.hover(&FixedWidthMeasurer, i, j),
                &hv["prims"],
            ));
        }
        compare(frames, &mut failed);
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// App 的色階圖例：最上 zmax、最下 zmin 換回原本的值（指數貢獻是點數、輪動是動能），圖區往左讓出 60px
#[test]
fn colour_legend_shows_real_values() {
    use common_chart::heatmap::Heatmap;
    use common_chart::render::Prim;
    use common_chart::rrg::{Quadrant, RrgPoint, RrgSeries};
    let legend = |hm: &Heatmap| -> Vec<String> {
        hm.render()
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, font, .. } if font.starts_with("11px") => Some(text),
                _ => None,
            })
            .collect()
    };
    // 指數貢獻：±(e − 1) 點 → 壓縮後 ±1 → 色階 ±1
    let e1 = std::f64::consts::E - 1.0;
    let mut hm = Heatmap::contribution(
        true,
        600.0,
        300.0,
        vec!["12/01".into(), "12/02".into()],
        &[("半導體".into(), vec![Some(e1), Some(-e1)])],
    );
    assert!(legend(&hm).is_empty(), "網站沒有圖例");
    let cells = |hm: &Heatmap| {
        hm.render()
            .into_iter()
            .filter_map(|p| match p {
                Prim::Rect { x, w, .. } if w > 20.0 => Some(x + w),
                _ => None,
            })
            .fold(0.0, f64::max)
    };
    let right = cells(&hm);
    hm.options.show_legend = true;
    assert_eq!(legend(&hm), ["+1.7", "+0.6", "0.0", "-0.6", "-1.7"]);
    assert!(
        (right - cells(&hm) - 60.0).abs() < 1.5,
        "{right} {}",
        cells(&hm)
    );
    // 輪動：動能 102、98 → 色階 ±2，印動能
    let s = |n: &str, m: f64| RrgSeries {
        name: n.into(),
        tail: vec![RrgPoint {
            date: "2026-12-01".into(),
            ratio: 100.0,
            momentum: m,
        }],
        quadrant: Quadrant::Leading,
    };
    let mut rot = Heatmap::rotation(true, 600.0, 300.0, &[s("甲", 102.0), s("乙", 98.0)]);
    rot.options.show_legend = true;
    assert_eq!(legend(&rot), ["102.0", "101.0", "100.0", "99.0", "98.0"]);
}
