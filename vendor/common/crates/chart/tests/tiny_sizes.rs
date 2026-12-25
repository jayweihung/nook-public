//! 版面還沒排好、視窗拉到很小時，靜態圖畫得出來（不畫東西可以），不能讓 App 當掉

use common_chart::heatmap::{Heatmap, HeatmapOptions};
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::sankey::{ContribSector, ContribStock, Sankey};
use common_chart::treemap::Treemap;
use common_chart::waterfall::Waterfall;

const SIZES: [(f64, f64); 5] = [
    (0.0, 0.0),
    (1.0, 1.0),
    (40.0, 20.0),
    (300.0, 10.0),
    (10.0, 300.0),
];

#[test]
fn static_charts_survive_tiny_sizes() {
    let sectors = [("半導體", 12.0), ("金融", -5.0)].map(|(n, p)| ContribSector {
        industry: n.into(),
        points: p,
        count: 3,
    });
    let movers = [ContribStock {
        symbol: "2330".into(),
        name: "台積電".into(),
        industry: "半導體".into(),
        points: 10.0,
    }];
    for (w, h) in SIZES {
        eprintln!("{w}x{h}");
        let mut o = HeatmapOptions::quarktech(true);
        (o.width, o.height, o.show_legend) = (w, h, true);
        Heatmap {
            options: o,
            x: vec!["12/24".into(), "12/25".into()],
            y: vec!["半導體".into()],
            z: vec![vec![Some(1.0), Some(-1.0)]],
            hover_values: Vec::new(),
        }
        .render();
        Treemap::contribution(true, w, h, &sectors, None).render(&FixedWidthMeasurer);
        Sankey::contribution(true, w, h, &sectors, &movers, None).render();
        Waterfall::contribution(true, w, h, &sectors, 23000.0, 23007.0).render();
    }
}
