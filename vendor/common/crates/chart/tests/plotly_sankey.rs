//! 桑基圖對 plotly.js 3.3.0 的輸出（tools/plotly-oracle/cases/sankey.ts，網站 ContributionSankey 的設定）：
//! 先比 Sankey::contribution 算的節點、連線跟網站 buildSankey 一樣，再比整張圖和游標停在節點／連線上的提示框
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::sankey::{ContribSector, ContribStock, Sankey, SankeyHit};
use serde_json::Value;

mod common;
use common::{compare, f};

fn s(v: &Value) -> String {
    v.as_str().unwrap().to_string()
}

#[test]
fn sankey_matches_plotly() {
    let data: Value = serde_json::from_str(include_str!("fixtures/plotly-sankey.json")).unwrap();
    let mut failed = Vec::new();
    for c in data["cases"].as_array().unwrap() {
        let inp = &c["input"];
        let name = s(&inp["name"]);
        let sectors: Vec<ContribSector> = inp["sectors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| ContribSector {
                industry: s(&x["industry"]),
                points: f(&x["points"]),
                count: x["count"].as_u64().unwrap() as usize,
            })
            .collect();
        let movers: Vec<ContribStock> = inp["movers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| ContribStock {
                symbol: s(&x["symbol"]),
                name: s(&x["name"]),
                industry: s(&x["industry"]),
                points: f(&x["points"]),
            })
            .collect();
        let sk = Sankey::contribution(
            inp["theme"].as_str() == Some("dark"),
            f(&inp["width"]),
            f(&inp["height"]),
            &sectors,
            &movers,
            inp["focus"].as_str(),
        );
        let b = &c["built"];
        let col = |k: &str| -> Vec<String> { b[k].as_array().unwrap().iter().map(s).collect() };
        let idx = |k: &str| -> Vec<usize> {
            b[k].as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as usize)
                .collect()
        };
        let got_nodes: Vec<(String, String)> = sk
            .nodes
            .iter()
            .map(|n| (n.label.clone(), n.color.clone()))
            .collect();
        let want_nodes: Vec<(String, String)> =
            col("labels").into_iter().zip(col("nodeColors")).collect();
        let got_links: Vec<(usize, usize, f64, String)> = sk
            .links
            .iter()
            .map(|k| (k.source, k.target, k.value, k.color.clone()))
            .collect();
        let want_links: Vec<(usize, usize, f64, String)> = idx("source")
            .into_iter()
            .zip(idx("target"))
            .zip(b["value"].as_array().unwrap().iter().map(f))
            .zip(col("linkColors"))
            .map(|(((a, t), v), c)| (a, t, v, c))
            .collect();
        if got_nodes != want_nodes {
            failed.push(format!(
                "{name}: 節點不同\n  得到 {got_nodes:?}\n  答案 {want_nodes:?}"
            ));
        }
        if got_links != want_links {
            failed.push(format!(
                "{name}: 連線不同\n  得到 {got_links:?}\n  答案 {want_links:?}"
            ));
        }
        let mut frames = vec![(name.clone(), sk.render(), &c["prims"])];
        for hv in c["hovers"].as_array().into_iter().flatten() {
            let (hit, x) = match hv["node"].as_u64() {
                Some(i) => (SankeyHit::Node(i as usize), 0.0),
                None => (
                    SankeyHit::Link(hv["link"].as_u64().unwrap() as usize),
                    f(&hv["x"]),
                ),
            };
            frames.push((
                format!("{name} 提示框 {hit:?}"),
                sk.hover(&FixedWidthMeasurer, hit, x),
                &hv["prims"],
            ));
        }
        compare(frames, &mut failed);
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
