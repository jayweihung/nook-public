//! 矩形樹圖對 plotly.js 3.3.0 的輸出（tools/plotly-oracle/cases/treemap.ts，網站 SectorContributionTreemap 的設定）：
//! 先比 Treemap::contribution 跟網站 buildTreemap 一樣，再比整張圖（看不見的根、透明框線不比）
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::sankey::ContribSector;
use common_chart::treemap::Treemap;
use serde_json::Value;

mod common;
use common::{compare, f};

fn s(v: &Value) -> String {
    v.as_str().unwrap().to_string()
}

/// 透明的填色／框線、只有空白的字（根的標題）
fn visible(p: &Value) -> bool {
    let c = p["color"].as_str().unwrap_or("");
    let transparent = c.starts_with("rgba(") && c.trim_end_matches(')').ends_with(", 0");
    !transparent && !(p["k"] == "text" && s(&p["text"]).trim().is_empty())
}

#[test]
fn treemap_matches_plotly() {
    let data: Value = serde_json::from_str(include_str!("fixtures/plotly-treemap.json")).unwrap();
    let mut failed = Vec::new();
    let mut kept = Vec::new();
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
        let tm = Treemap::contribution(
            inp["theme"].as_str() == Some("dark"),
            f(&inp["width"]),
            f(&inp["height"]),
            &sectors,
            inp["focus"].as_str(),
        );
        let b = &c["built"];
        let want: Vec<(String, f64, String, String)> = (0..b["labels"].as_array().unwrap().len())
            .map(|i| {
                (
                    s(&b["labels"][i]),
                    f(&b["values"][i]),
                    s(&b["colors"][i]),
                    s(&b["text"][i]),
                )
            })
            .collect();
        let got: Vec<(String, f64, String, String)> = tm
            .items
            .iter()
            .map(|it| {
                (
                    it.label.clone(),
                    it.value,
                    it.color.clone(),
                    it.text.clone(),
                )
            })
            .collect();
        if got != want {
            failed.push(format!("{name}: 資料不同\n  得到 {got:?}\n  答案 {want:?}"));
        }
        let prims: Vec<Value> = c["prims"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| visible(p))
            .cloned()
            .collect();
        // hit：答案每塊的中心點到的是那塊（塊後面那行字是它的類股名）；上面標題列點不到
        for (k, p) in prims.iter().enumerate() {
            if p["k"] != "fill" {
                continue;
            }
            let pts = p["path"].as_array().unwrap();
            let (x, y) = (
                (f(&pts[0][0]) + f(&pts[2][0])) / 2.0,
                (f(&pts[0][1]) + f(&pts[2][1])) / 2.0,
            );
            let label = prims
                .get(k + 1)
                .filter(|t| t["k"] == "text")
                .map(|t| s(&t["text"]));
            let got = tm.hit(x, y).map(|i| tm.items[i].label.clone());
            if label.is_some() && got != label {
                failed.push(format!(
                    "{name}: hit({x}, {y}) 得到 {got:?}，答案 {label:?}"
                ));
            }
        }
        if tm.hit(f(&inp["width"]) / 2.0, 10.0).is_some() {
            failed.push(format!("{name}: 標題列不該點得到"));
        }
        kept.push((name, tm.render(&FixedWidthMeasurer), Value::Array(prims)));
    }
    compare(
        kept.iter()
            .map(|(n, p, v)| (n.clone(), p.clone(), v))
            .collect(),
        &mut failed,
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
