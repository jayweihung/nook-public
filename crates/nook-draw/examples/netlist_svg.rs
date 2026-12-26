//! 看網表畫出來的樣子：cargo run -p nook-draw --example netlist_svg -- <netlist.json> <輸出.svg>
use nook_core::sch::Camera as Fit;
use nook_draw::{chip_theme, sch};
use qt_chart::render::svg::{svg, Layer};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let json = std::fs::read_to_string(&a[0]).expect("讀網表");
    let t = std::time::Instant::now();
    let mut ms: Vec<f64> = vec![];
    for _ in 0..200 {
        let t = std::time::Instant::now();
        std::hint::black_box(nook_core::netlist::parse(&json).ok());
        ms.push(t.elapsed().as_secs_f64() * 1e3);
    }
    ms.sort_by(f64::total_cmp);
    eprintln!(
        "parse n=200 p50 {:.3} ms p95 {:.3} ms（共 {:?}）",
        ms[100],
        ms[190],
        t.elapsed()
    );
    let c = nook_core::netlist::parse(&json).expect("排版");
    eprintln!("線段重疊 {}", nook_core::netlist::overlaps(&c.view));
    let b = c.view.bounds.expect("空圖");
    // 放大兩倍看（鏡頭放大，線和字一起）
    let (w, h) = ((b.x2 - b.x1) * 2.0, (b.y2 - b.y1) * 2.0);
    let fit = Fit::fit(b, w, h);
    let cam = sch::Camera {
        scale: fit.scale,
        ox: fit.ox,
        oy: fit.oy,
    };
    let shapes: Vec<_> = c
        .view
        .shapes
        .into_iter()
        .filter_map(sch::from_core)
        .collect();
    let prims = sch::prims(&shapes, &cam, w, h, &chip_theme::SCH, None);
    let layer = Layer {
        origin: (0.0, 0.0),
        clip: (0.0, 0.0, w, h),
        prims: &prims,
    };
    let bg = format!("#{:06x}", chip_theme::SCH.bg);
    std::fs::write(&a[1], svg(w, h, 1.0, &bg, &[layer])).expect("寫檔");
    eprintln!("{w:.0}×{h:.0}，{} 個元件", c.view.instances.len());
}
