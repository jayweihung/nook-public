//! 類股輪動象限圖對網站 SectorRrgChart（React 在 jsdom 裡畫的 SVG，tools/plotly-oracle/cases/rrg.ts）：
//! 整張圖、游標停在幾類上的圖和提示框的位置與文字
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::render::{PathOp, Prim};
use common_chart::rrg::{Quadrant, Rrg, RrgOptions, RrgPoint, RrgSeries};
use serde_json::Value;

mod common;
use common::{close, compare, f};

fn series(v: &Value) -> Vec<RrgSeries> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| RrgSeries {
            name: s["name"].as_str().unwrap().into(),
            tail: s["tail"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| RrgPoint {
                    date: p["date"].as_str().unwrap().into(),
                    ratio: f(&p["ratio"]),
                    momentum: f(&p["momentum"]),
                })
                .collect(),
            quadrant: match s["quadrant"].as_str().unwrap() {
                "leading" => Quadrant::Leading,
                "weakening" => Quadrant::Weakening,
                "lagging" => Quadrant::Lagging,
                _ => Quadrant::Improving,
            },
        })
        .collect()
}

#[test]
fn rrg_matches_site() {
    let data: Value = serde_json::from_str(include_str!("fixtures/plotly-rrg.json")).unwrap();
    let mut failed = Vec::new();
    for c in data["cases"].as_array().unwrap() {
        let inp = &c["input"];
        let name = inp["name"].as_str().unwrap();
        let rrg = Rrg {
            options: RrgOptions::quarktech(inp["theme"].as_str() == Some("dark"), f(&inp["width"])),
            series: series(&inp["series"]),
        };
        if rrg.options.height != f(&c["height"]) {
            failed.push(format!(
                "{name}: 高 {} ≠ 答案 {}",
                rrg.options.height, c["height"]
            ));
        }
        let mut frames = vec![(name.to_string(), rrg.render(None), &c["prims"])];
        for hv in c["hovers"].as_array().unwrap() {
            let i = hv["i"].as_u64().unwrap() as usize;
            frames.push((
                format!("{name} 停在 {i}"),
                rrg.render(Some(i)),
                &hv["prims"],
            ));
            let tip = rrg.tooltip(&FixedWidthMeasurer, i);
            let want = &hv["tip"];
            match &tip[0] {
                Prim::Fill { path, .. } => match path[0] {
                    PathOp::RoundRect(x, y, ..)
                        if close(x, f(&want["left"])) && close(y, f(&want["top"])) => {}
                    _ => failed.push(format!(
                        "{name} 提示框 {i}: 位置 {:?} ≠ 答案 {want}",
                        path[0]
                    )),
                },
                p => failed.push(format!("{name} 提示框 {i}: 第一個不是底 {p:?}")),
            }
            let texts: Vec<&str> = tip
                .iter()
                .filter_map(|p| match p {
                    Prim::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            let lines: Vec<&str> = want["lines"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| l.as_str().unwrap())
                .collect();
            if texts != lines {
                failed.push(format!("{name} 提示框 {i}: {texts:?} ≠ 答案 {lines:?}"));
            }
        }
        // 象限名字跟網站不同：網站的灰字在淺色的象限底色上對比不到 4.5，這裡換深字（rrg 的測試另外擋）
        for (_, prims, _) in &mut frames {
            for p in prims {
                if let Prim::Text { text, color, .. } = p {
                    if ["領先", "轉弱", "落後", "改善"].contains(&text.as_str()) {
                        color.clone_from(&rrg.options.muted);
                    }
                }
            }
        }
        compare(frames, &mut failed);
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// App 設 `font_size: 11`：刻度、軸名、類股名都不再有 10px 的字（網站 10px）
#[test]
fn rrg_font_size_option() {
    let s = vec![RrgSeries {
        name: "半導體".into(),
        tail: vec![RrgPoint {
            date: "2026-12-01".into(),
            ratio: 101.0,
            momentum: 99.0,
        }],
        quadrant: Quadrant::Weakening,
    }];
    let sizes = |fs: Option<f64>| -> Vec<String> {
        let mut options = RrgOptions::quarktech(true, 600.0);
        if let Some(v) = fs {
            options.font_size = v;
        }
        let rrg = Rrg {
            options,
            series: s.clone(),
        };
        rrg.render(None)
            .iter()
            .filter_map(|p| match p {
                Prim::Text { font, .. } => Some(font.clone()),
                _ => None,
            })
            .collect()
    };
    assert!(sizes(None).iter().any(|f| f.contains("10px")));
    let app = sizes(Some(11.0));
    assert!(
        !app.is_empty() && app.iter().all(|f| !f.contains("10px")),
        "{app:?}"
    );
}
