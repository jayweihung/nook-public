//! 把波形、GDS 版圖畫成 SVG 看樣子：cargo run --release -p nook-draw --example chip_svg -- <輸出.svg>
//! 假資料：8 列波形（時脈、重置、匯流排、x、太密）加一張有圖例的小版圖，上下疊成一張；
//! 版圖的圖層是點陣圖，存成同名的 .png，SVG 引用它。
use nook_draw::chip_theme;
use nook_draw::gds::{Dot, Frame, Label, Poly};
use nook_draw::stats::Colors;
use nook_draw::wave::{height, Row, Seg, Val, WaveColors, WaveView};
use qt_chart::render::svg::{svg, Layer};
use qt_chart::render::text::{TextMeasurer, TextMetrics};

struct Cjk;

impl TextMeasurer for Cjk {
    fn measure(&self, text: &str, font: &str) -> TextMetrics {
        let size = font
            .split_whitespace()
            .find_map(|w| w.strip_suffix("px")?.parse::<f64>().ok())
            .unwrap_or(10.0);
        let em: f64 = text
            .chars()
            .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
            .sum();
        TextMetrics {
            width: em * size,
            ascent: size * 0.75,
            descent: size * 0.25,
        }
    }
}

const C: Colors = chip_theme::COLORS;

fn clock(name: &str, period: u64) -> Row {
    Row {
        name: name.into(),
        width: 1,
        value: Some("1".into()),
        segs: (0..1000 / period)
            .map(|i| Seg {
                t0: i * period,
                t1: (i + 1) * period,
                v: Val::Bit((i % 2) as u8),
            })
            .collect(),
    }
}

fn main() {
    let out = std::env::args().nth(1).expect("用法：chip_svg <輸出.svg>");
    let bus = |name: &str, w: u32, v: &[&str]| Row {
        name: name.into(),
        width: w,
        value: Some(v[2].into()),
        segs: v
            .iter()
            .enumerate()
            .map(|(i, h)| Seg {
                t0: i as u64 * 200,
                t1: (i as u64 + 1) * 200,
                v: Val::Bus((*h).into()),
            })
            .collect(),
    };
    let rows = vec![
        clock("tb.clk", 50),
        Row {
            name: "tb.rst_n".into(),
            width: 1,
            value: Some("1".into()),
            segs: vec![
                Seg {
                    t0: 0,
                    t1: 120,
                    v: Val::Bit(0),
                },
                Seg {
                    t0: 120,
                    t1: 1000,
                    v: Val::Bit(1),
                },
            ],
        },
        bus("tb.dut.a[7:0]", 8, &["00", "3a", "ff", "10", "7c"]),
        bus("tb.dut.sum[8:0]", 9, &["000", "03a", "1fe", "10f", "08b"]),
        Row {
            name: "tb.dut.carry".into(),
            width: 1,
            value: Some("x".into()),
            segs: vec![
                Seg {
                    t0: 0,
                    t1: 300,
                    v: Val::X,
                },
                Seg {
                    t0: 300,
                    t1: 600,
                    v: Val::Bit(0),
                },
                Seg {
                    t0: 600,
                    t1: 700,
                    v: Val::Z,
                },
                Seg {
                    t0: 700,
                    t1: 1000,
                    v: Val::Bit(1),
                },
            ],
        },
        Row {
            name: "tb.dut.state".into(),
            width: 4,
            value: None,
            segs: vec![
                Seg {
                    t0: 0,
                    t1: 400,
                    v: Val::Bus("0".into()),
                },
                Seg {
                    t0: 400,
                    t1: 620,
                    v: Val::Dense,
                },
                Seg {
                    t0: 620,
                    t1: 1000,
                    v: Val::Bus("3".into()),
                },
            ],
        },
    ];
    let v = WaveView {
        t0: 0,
        t1: 1000,
        unit: "ns".into(),
        cursor: Some(420),
        cursor2: Some(760),
        sel: Some(2),
        marks: vec![(150, "reset".into())],
        rows,
    };
    let wc: WaveColors = chip_theme::WAVE;
    let w: f64 = std::env::args()
        .nth(2)
        .and_then(|a| a.parse().ok())
        .unwrap_or(900.0);
    let wh = height(v.rows.len());
    let wp = v.prims(w, &wc, &Cjk);

    let layers = [(1, 0), (2, 0), (3, 0), (5, 0)];
    let points: Vec<[i32; 2]> = vec![
        [0, 0],
        [400, 0],
        [400, 300],
        [0, 300],
        [100, 100],
        [300, 100],
        [300, 200],
        [100, 200],
        [450, 50],
        [800, 50],
        [800, 120],
        [450, 120],
    ];
    let polys = [
        Poly {
            layer: 0,
            start: 0,
            len: 4,
        },
        Poly {
            layer: 1,
            start: 4,
            len: 4,
        },
        Poly {
            layer: 2,
            start: 8,
            len: 4,
        },
    ];
    let texts = [
        Label {
            layer: 3,
            at: [60, 260],
            text: "VDD",
        },
        Label {
            layer: 3,
            at: [480, 90],
            text: "OUT",
        },
    ];
    let dots = [Dot {
        layer: 3,
        at: [600, 250],
    }];
    let vis = [true, true, false, true];
    let f = Frame {
        x0: -20.0,
        y0: -20.0,
        db_per_px: 1.2,
        db_in_user: 0.001,
        unit: "µm",
        layers: &layers,
        visible: &vis,
        points: &points,
        polygons: &polys,
        dots: &dots,
        texts: &texts,
        truncated: false,
        crowded: false,
    };
    let gh = 300.0;
    let mut gp = f.grid(w, gh, &C);
    gp.extend(f.marks(w, gh, &C, &Cjk));
    gp.extend(f.ruler((60.0, 120.0), (330.0, 160.0), &C, &Cjk));
    gp.extend(f.legend(w, &C));

    let total = wh + gh + 12.0;
    let s = svg(
        w,
        total,
        1.0,
        "#14171c",
        &[
            Layer {
                origin: (0.0, 0.0),
                clip: (0.0, 0.0, w, wh),
                prims: &wp,
            },
            Layer {
                origin: (0.0, wh + 12.0),
                clip: (0.0, wh + 12.0, w, gh),
                prims: &gp,
            },
        ],
    );
    let png = std::path::Path::new(&out).with_extension("png");
    let mut i = f.image(w, gh, 2.0, C.bg).unwrap();
    for p in i.bgra.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    image::RgbaImage::from_raw(i.w, i.h, i.bgra)
        .unwrap()
        .save(&png)
        .unwrap();
    // 墊在底色上、所有線和字的下面
    let tag = format!(
        r#"/><image href="{}" x="0" y="{}" width="{w}" height="{gh}"/>"#,
        png.file_name().unwrap().to_string_lossy(),
        wh + 12.0
    );
    std::fs::write(out, s.replacen("/>", &tag, 1)).unwrap();
}
