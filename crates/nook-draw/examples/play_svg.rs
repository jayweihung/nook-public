//! 把兩個動手玩的圖畫成 SVG 看樣子（假題目）：cargo run -p nook-draw --example play_svg -- <輸出.svg>
use nook_draw::chip_theme::COLORS;
use nook_draw::play::{Block, Maze, Placement};
use nook_draw::wave::WaveColors;
use qt_chart::render::svg::{svg, Layer};
use qt_chart::render::text::FixedWidthMeasurer;

fn main() {
    let out = std::env::args().nth(1).expect("用法：play_svg <輸出.svg>");
    let c = WaveColors {
        c: COLORS,
        x: 0xe5484d,
        z: 0xf5b301,
    };
    let w = 360.0;
    let place = Placement {
        cols: 6,
        rows: 6,
        blocks: [
            ("in", 0, 0),
            ("and", 4, 1),
            ("or", 1, 4),
            ("ff", 5, 5),
            ("out", 0, 2),
        ]
        .map(|(n, col, row)| Block {
            name: n.into(),
            col,
            row,
        })
        .to_vec(),
        nets: vec![vec![0, 1], vec![1, 2], vec![2, 3], vec![3, 4], vec![0, 2]],
    };
    let maze = Maze {
        cols: 8,
        rows: 6,
        walls: vec![
            (3, 0),
            (3, 1),
            (3, 2),
            (3, 3),
            (5, 2),
            (5, 3),
            (5, 4),
            (5, 5),
        ],
        from: (1, 1),
        to: (6, 4),
    };
    let r = maze.route();
    let start = Some(place.wirelength() + 4);
    let t = std::time::Instant::now();
    for _ in 0..200 {
        std::hint::black_box(maze.prims(w, &c, r.steps()));
    }
    eprintln!(
        "迷宮 prims 200 次平均 {:.3} ms",
        t.elapsed().as_secs_f64() * 5.0
    );
    let layers = [
        place.prims(w, &c, &FixedWidthMeasurer, Some(1), start),
        maze.prims(w, &c, 7),
        maze.prims(w, &c, r.steps()),
    ];
    let heights = [place.height(w), maze.height(w), maze.height(w)];
    let layers: Vec<Layer> = layers
        .iter()
        .zip(heights)
        .enumerate()
        .map(|(i, (prims, h))| {
            let x = i as f64 * (w + 16.0);
            Layer {
                origin: (x, 0.0),
                clip: (x, 0.0, w, h),
                prims,
            }
        })
        .collect();
    let side = 3.0 * w + 32.0;
    let bg = format!("#{:06x}", c.c.bg);
    std::fs::write(out, svg(side, side, 1.0, &bg, &layers)).expect("寫檔");
}
