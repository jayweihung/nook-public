//! 把兩個狀態機畫成 SVG 看樣子（假資料），寬 320 和 600、深淺色各一欄：
//! cargo run --release -p nook-draw --example fsm_svg -- <輸出.svg>
use nook_draw::chip_theme::COLORS;
use nook_draw::fsm::{Edge, Fsm, State};
use nook_draw::stats::Colors;
use qt_chart::render::svg::{svg, Layer};
use qt_chart::render::text::FixedWidthMeasurer as M;

fn fsm(states: &[(&str, &str)], edges: &[(usize, usize, &str)]) -> Fsm {
    Fsm {
        states: states
            .iter()
            .map(|(n, note)| State {
                name: (*n).into(),
                note: (*note).into(),
            })
            .collect(),
        edges: edges
            .iter()
            .map(|&(from, to, when)| Edge {
                from,
                to,
                when: when.into(),
            })
            .collect(),
    }
}

fn main() {
    let out = std::env::args().nth(1).expect("輸出檔");
    let light = Colors {
        bg: 0xffffff,
        fg: 0x1c1f24,
        muted: 0x707780,
        line: 0xd9dde3,
        accent: 0x1f8f45,
    };
    let traffic = fsm(
        &[("紅", "等 go"), ("綠", "放行"), ("黃", "快停")],
        &[(0, 1, "go＝1"), (1, 2, "cnt＝9"), (2, 0, "cnt＝2")],
    );
    let uart = fsm(
        &[
            ("IDLE", "線是 1"),
            ("START", "送 0"),
            ("SEND", "8 位元"),
            ("STOP", "送 1"),
        ],
        &[
            (0, 1, "tx_en"),
            (1, 2, "bit_done"),
            (2, 3, "cnt＝8"),
            (3, 0, "bit_done"),
            (1, 0, "rst"),
        ],
    );
    // 放到 8 個狀態、有回頭線時的樣子
    let names = ["S0", "S1", "S2", "S3", "S4", "S5", "S6", "S7"].map(|n| (n, "等"));
    let mut edges: Vec<(usize, usize, &str)> = (0..8).map(|i| (i, (i + 1) % 8, "go＝1")).collect();
    edges.extend([(3, 0, "timeout"), (5, 0, "rst"), (1, 0, "err")]);
    let eight = fsm(&names, &edges);
    for (name, f) in [("traffic", &traffic), ("uart", &uart), ("eight", &eight)] {
        for (tone, c) in [("dark", COLORS), ("light", light)] {
            for w in [320.0, 600.0] {
                let prims = f.prims(w, Some(1), Some(0), &[true, true], &c, &M);
                let h = f.height(w, &M);
                let layer = Layer {
                    origin: (0.0, 0.0),
                    clip: (0.0, 0.0, w, h),
                    prims: &prims,
                };
                let path = out.replace(".svg", &format!("-{name}-{tone}-{w}.svg"));
                let bg = format!("#{:06x}", c.bg);
                std::fs::write(path, svg(w, h, 1.0, &bg, &[layer])).expect("寫檔");
            }
        }
        let mut ms: Vec<f64> = (0..600)
            .map(|_| {
                let t = std::time::Instant::now();
                std::hint::black_box((
                    f.height(320.0, &M),
                    f.prims(320.0, Some(1), Some(0), &[true], &COLORS, &M),
                ));
                t.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        eprintln!(
            "{name} height+prims n=600 p50 {:.3} ms p95 {:.3} ms",
            ms[300], ms[570]
        );
    }
}
