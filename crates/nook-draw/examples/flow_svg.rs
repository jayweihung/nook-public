//! 把時序路徑、擁擠圖、時脈樹畫成一張 SVG 看樣子（假資料）：
//! cargo run -p nook-draw --example flow_svg -- <輸出.svg> <寬>
use nook_draw::chip_theme::COLORS;
use nook_draw::flow::{ClockNode, ClockTree, Congestion, PathStage, TimingPath};
use nook_draw::wave::WaveColors;
use qt_chart::render::svg::{svg, Layer};
use qt_chart::render::text::FixedWidthMeasurer;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (out, w) = (&a[0], a[1].parse::<f64>().expect("寬"));
    let c = WaveColors {
        c: COLORS,
        x: 0xe5484d,
        z: 0xf5b301,
    };
    let path = TimingPath {
        stages: [
            ("_18_/CLK→Q  dfxtp_2", 0.42),
            ("_07_  nand2_1", 0.11),
            ("_09_  xor2_1", 0.23),
            ("_11_  a21oi_1", 0.19),
            ("_14_  mux2_1", 0.34),
            ("_22_/D  dfxtp_2", 0.04),
        ]
        .map(|(n, ns)| PathStage { name: n.into(), ns })
        .to_vec(),
        period_ns: 1.3,
        required_ns: 1.18,
        slack_ns: -0.15,
    };
    let grid = Congestion {
        cols: 12,
        rows: 9,
        ratio: (0..108)
            .map(|i| {
                let (x, y) = ((i % 12) as f64 - 7.0, (i / 12) as f64 - 4.0);
                (1.25 - (x * x + y * y).sqrt() * 0.19).max(0.02)
            })
            .collect(),
    };
    let node = |parent, name: &str, ns| ClockNode {
        parent,
        name: name.into(),
        ns,
    };
    let tree = ClockTree {
        nodes: vec![
            node(None, "clk", 0.0),
            node(Some(0), "buf0", 0.09),
            node(Some(0), "buf1", 0.12),
            node(Some(1), "count[0]", 0.201),
            node(Some(1), "count[1]", 0.207),
            node(Some(2), "count[2]", 0.243),
            node(Some(2), "count[3]", 0.239),
        ],
        skew_ns: 0.042,
    };
    let mut ms: Vec<f64> = (0..200)
        .map(|_| {
            let t = std::time::Instant::now();
            std::hint::black_box((
                path.prims(w, &c, &FixedWidthMeasurer),
                grid.prims(w, &c),
                tree.prims(w, &c, &FixedWidthMeasurer),
            ));
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    eprintln!(
        "三張 prims n=200 p50 {:.3} ms p95 {:.3} ms",
        ms[100], ms[190]
    );
    let layers = [
        path.prims(w, &c, &FixedWidthMeasurer),
        grid.prims(w, &c),
        tree.prims(w, &c, &FixedWidthMeasurer),
    ];
    let heights = [path.height(), grid.height(w), tree.height()];
    // 三張左右並排
    let total = heights.iter().copied().fold(0.0, f64::max);
    let mut x = 0.0;
    let layers: Vec<Layer> = layers
        .iter()
        .zip(heights)
        .map(|(prims, h)| {
            let l = Layer {
                origin: (x, 0.0),
                clip: (x, 0.0, w, h),
                prims,
            };
            x += w + 16.0;
            l
        })
        .collect();
    let bg = format!("#{:06x}", c.c.bg);
    std::fs::write(
        out,
        svg(
            3.0 * w + 32.0,
            (3.0 * w + 32.0).max(total),
            1.0,
            &bg,
            &layers,
        ),
    )
    .expect("寫檔");
}
