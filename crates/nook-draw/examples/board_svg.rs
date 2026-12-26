//! 把會亮的板子畫成 SVG 看樣子：cargo run -p nook-draw --example board_svg -- <輸出.svg> <寬> <dark|light>
use nook_draw::board::{Board, Kind, Part};
use nook_draw::chip_theme;
use nook_draw::stats::Colors;
use nook_draw::wave::WaveColors;
use qt_chart::render::svg::{svg, Layer};
use qt_chart::render::text::FixedWidthMeasurer;

const LIGHT: Colors = Colors {
    bg: 0xffffff,
    fg: 0x1c1c1f,
    muted: 0x6e6e77,
    line: 0xd9d9de,
    accent: 0x1668dc,
};

const VGA: Kind = Kind::Screen {
    width: 8,
    height: 4,
    cols: 16,
    rows: 8,
};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (out, w) = (&a[0], a[1].parse::<f64>().expect("寬"));
    let c = if a[2] == "light" {
        LIGHT
    } else {
        chip_theme::COLORS
    };
    let part = |kind, name: &str, bits: &str| Part {
        kind,
        name: name.into(),
        bits: bits.into(),
    };
    let board = Board {
        parts: vec![
            part(Kind::Switch, "a[3:0]", "1010"),
            part(Kind::Switch, "en", "x"),
            part(Kind::Switch, "oe", "z"),
            part(Kind::Led, "亮", "1"),
            part(Kind::Led, "暗", "0"),
            part(Kind::Led, "x", "x"),
            part(Kind::Led, "z", "z"),
            part(Kind::Leds, "count[7:0]", "00111111"),
            part(Kind::Leds, "bus[7:0]", "01xxzzzz"),
            part(Kind::SevenSeg, "hex", "1010"),
            part(Kind::SevenSeg, "seg", "1011011"),
            part(Kind::SevenSeg, "不明", "xxxx"),
            part(Kind::SevenSeg, "高阻", "zzzz"),
            part(Kind::Traffic, "north", "100"),
            part(Kind::Traffic, "south", "001"),
            part(Kind::Traffic, "east", "x10"),
            part(VGA, "可視區", "101 10 1 1 1"),
            part(VGA, "換行", "1011 1 0 0 1"),
            part(VGA, "換張", "11 101 0 1 0"),
        ],
    };
    let wc = WaveColors {
        c,
        x: 0xe5484d,
        z: if a[2] == "light" { 0xad6f00 } else { 0xf5b301 },
    };
    let mut ms: Vec<f64> = (0..200)
        .map(|_| {
            let t = std::time::Instant::now();
            std::hint::black_box(board.prims(w, &wc, &FixedWidthMeasurer));
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    eprintln!("prims n=200 p50 {:.3} ms p95 {:.3} ms", ms[100], ms[190]);
    let prims = board.prims(w, &wc, &FixedWidthMeasurer);
    let h = board.height(w);
    let layer = Layer {
        origin: (0.0, 0.0),
        clip: (0.0, 0.0, w, h),
        prims: &prims,
    };
    std::fs::write(out, svg(w, h, 2.0, &format!("#{:06x}", c.bg), &[layer])).expect("寫檔");
}
