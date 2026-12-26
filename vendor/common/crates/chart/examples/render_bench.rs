//! 量 Chart::render() 的耗時：網站設定（深色）、2000 根日 K＋成交量＋3 條均線，1200×700，pixel ratio 2。
//! 每個 frame 移動十字線、每 10 個 frame 捲動一次（模擬滑鼠在圖上移動、拖曳）。
//!
//!   cargo run --release -p common-chart --example render_bench [-- frames [fit]]
//!   fit：一次顯示全部 2000 根（fitContent），最重的情況
//!   grid：App 價量排行 K 線格（13f）最多 24 張：每張 300×220、近 60 根日 K＋量＋5／20 日均線、fitContent。
//!     grid_*：24 張全部重畫一次（捲動時每張都要重畫）；row_build_*：新捲進來一列 6 張（建圖＋給資料＋第一次畫）
//!   tick：收到一筆新價到算好圖形（App 個股頁：主圖＋量＋3 條均線＋外資、投信兩個副圖）。
//!     update_*：只改最後一根（Chart::update）；set_*：整份重給（分時圖、一目雲走這條）；各含照 App 重給均線、副圖
//!   cursor_*：只動十字線的 frame（render_cursor）
//!   static：靜態圖畫一格：類股熱力圖、成分熱力圖、貢獻桑基、貢獻瀑布、10 條線的多線圖（900×600）
//!
//! 輸出一行 JSON（單位微秒）。量字用固定寬度（不含真的字型量測，那是畫圖層的成本）。
use common_chart::chart::{
    Bar, Chart, ChartOptions, Histogram, HistogramOptions, Line, LineOptions, Theme,
};
use common_chart::heatmap::{Heatmap, HeatmapOptions};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::FixedWidthMeasurer;
use common_chart::sankey::{ContribSector, ContribStock, Sankey};
use common_chart::stack::ChartStack;
use common_chart::treemap::Treemap;
use common_chart::waterfall::Waterfall;
use std::time::Instant;

fn bars(n: usize) -> Vec<Bar> {
    let mut seed: u32 = 1;
    let mut rnd = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as f64 / u32::MAX as f64
    };
    let mut c = 580.0;
    (0..n)
        .map(|i| {
            let o: f64 = c;
            c = (o + (rnd() - 0.5) * 20.0).max(1.0);
            Bar {
                // 交易日：每天一根（週末不管，算圖成本一樣）
                time: HorzTime::Timestamp(1_600_000_000 + i as i64 * 86400),
                open: o,
                high: o.max(c) + rnd() * 5.0,
                low: o.min(c) - rnd() * 5.0,
                close: c,
                volume: (rnd() * 50000.0).round(),
            }
        })
        .collect()
}

fn ma(b: &[Bar], n: usize) -> Vec<Option<f64>> {
    (0..b.len())
        .map(|i| {
            (i + 1 >= n).then(|| b[i + 1 - n..=i].iter().map(|x| x.close).sum::<f64>() / n as f64)
        })
        .collect()
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() as f64 - 1.0) * p).round() as usize]
}

fn main() {
    let frames: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(2000);
    let data = bars(2000);
    if std::env::args().nth(2).as_deref() == Some("grid") {
        return grid(frames, &data);
    }
    if std::env::args().nth(2).as_deref() == Some("tick") {
        for n in [270, 1000, 2000] {
            tick(frames, &data[2000 - n..]);
        }
        return;
    }
    if std::env::args().nth(2).as_deref() == Some("static") {
        return statics(frames, &data);
    }
    let mut opts = ChartOptions::quarktech(Theme::Dark);
    opts.pixel_ratio = 2.0;
    let mut chart = Chart::new(opts, Box::new(FixedWidthMeasurer), 1200.0, 700.0);
    chart.set_lines(
        [5, 20, 60]
            .iter()
            .map(|&n| Line {
                values: ma(&data, n as usize),
                options: LineOptions::quarktech_overlay(&format!("sma_{n}")).unwrap(),
            })
            .collect(),
    );
    chart.set_data(data);
    let fit = std::env::args().nth(2).as_deref() == Some("fit");
    if fit {
        chart.fit_content();
    }
    chart.render();

    let mut t = Vec::with_capacity(frames);
    let mut prims = 0;
    for i in 0..frames {
        chart.set_crosshair_position((i * 7 % 1100) as f64, (i * 13 % 600) as f64);
        if i % 10 == 0 && !fit {
            chart.scroll_to_position(-((i / 10) as f64 % 200.0));
        }
        let start = Instant::now();
        let f = chart.render();
        t.push(start.elapsed().as_secs_f64() * 1e6);
        prims = f.pane.len()
            + f.price_axis.len()
            + f.time_axis.len()
            + f.pane_top.len()
            + f.price_axis_top.len()
            + f.time_axis_top.len();
    }
    // 雙指縮放一格（手機 NativeChart 同一條路）：放大、縮回交替，畫面停在原本的範圍附近
    let mut tz = Vec::with_capacity(frames);
    chart.pinch_start();
    for i in 0..frames {
        let scale = 1.0 + 0.02 * (i % 20).min(20 - i % 20) as f64;
        let start = Instant::now();
        chart.pinch(600.0, scale);
        let f = chart.render();
        tz.push(start.elapsed().as_secs_f64() * 1e6);
        std::hint::black_box(f);
    }
    tz.sort_by(f64::total_cmp);
    let mut tc = Vec::with_capacity(frames);
    for i in 0..frames {
        chart.set_crosshair_position((i * 7 % 1100) as f64, (i * 13 % 600) as f64);
        let start = Instant::now();
        let c = chart.render_cursor();
        tc.push(start.elapsed().as_secs_f64() * 1e6);
        std::hint::black_box(c);
    }
    tc.sort_by(f64::total_cmp);
    t.sort_by(f64::total_cmp);
    println!(
        "{{\"bench\":\"common-chart render{}\",\"bars\":2000,\"frames\":{frames},\"prims_last\":{prims},\"p50_us\":{:.1},\"p95_us\":{:.1},\"p99_us\":{:.1},\"max_us\":{:.1},\"cursor_p50_us\":{:.1},\"cursor_p95_us\":{:.1},\"zoom_p50_us\":{:.1},\"zoom_p95_us\":{:.1}}}",
        if fit { " fit" } else { "" },
        pct(&t, 0.5),
        pct(&t, 0.95),
        pct(&t, 0.99),
        t[t.len() - 1],
        pct(&tc, 0.5),
        pct(&tc, 0.95),
        pct(&tz, 0.5),
        pct(&tz, 0.95)
    );
}

fn time_us<T>(frames: usize, name: &str, mut f: impl FnMut() -> Vec<T>) {
    let mut t = Vec::with_capacity(frames);
    let mut prims = 0;
    for _ in 0..frames {
        let start = Instant::now();
        let out = std::hint::black_box(f());
        t.push(start.elapsed().as_secs_f64() * 1e6);
        prims = out.len();
    }
    t.sort_by(f64::total_cmp);
    println!(
        "{{\"bench\":\"common-chart static {name}\",\"frames\":{frames},\"prims\":{prims},\"p50_us\":{:.1},\"p95_us\":{:.1}}}",
        pct(&t, 0.5),
        pct(&t, 0.95)
    );
}

fn statics(frames: usize, data: &[Bar]) {
    let (w, h) = (900.0, 600.0);
    let sectors: Vec<ContribSector> = (0..30)
        .map(|i| ContribSector {
            industry: format!("類股{i}"),
            points: (i as f64 - 14.5) * 3.0,
            count: 20,
        })
        .collect();
    let movers: Vec<ContribStock> = (0..300)
        .map(|i| ContribStock {
            symbol: format!("{}", 1000 + i),
            name: format!("股{i}"),
            industry: format!("類股{}", i % 30),
            points: (i % 17) as f64 - 8.0,
        })
        .collect();
    let treemap = Treemap::contribution(true, w, h, &sectors, None);
    time_us(frames, "treemap", || treemap.render(&FixedWidthMeasurer));
    let mut options = HeatmapOptions::quarktech(true);
    (options.width, options.height) = (w, h);
    let heat = Heatmap {
        options,
        x: (0..60).map(|i| format!("12/{i}")).collect(),
        y: (0..30).map(|i| format!("類股{i}")).collect(),
        z: (0..30)
            .map(|r| (0..60).map(|c| Some(((r * c) % 13) as f64 - 6.0)).collect())
            .collect(),
        hover_values: Vec::new(),
    };
    time_us(frames, "heatmap", || heat.render());
    let sankey = Sankey::contribution(true, w, h, &sectors, &movers, None);
    time_us(frames, "sankey", || sankey.render());
    let waterfall = Waterfall::contribution(true, w, h, &sectors, 23000.0, 23000.0);
    time_us(frames, "waterfall", || waterfall.render());
    let mut opts = ChartOptions::quarktech(Theme::Dark);
    opts.pixel_ratio = 2.0;
    opts.volume = None;
    let mut multi = Chart::new(opts, Box::new(FixedWidthMeasurer), w, h);
    let d = &data[data.len() - 500..];
    multi.set_times(d.iter().map(|b| b.time).collect());
    multi.set_lines(
        (1..=10)
            .map(|k| Line {
                values: ma(d, k * 3),
                options: LineOptions::moving_average("#facc15"),
            })
            .collect(),
    );
    multi.fit_content();
    let mut i = 0;
    time_us(frames, "multiline 10x500", || {
        i += 1;
        multi.set_crosshair_position((i * 7 % 800) as f64, (i * 13 % 500) as f64);
        multi.render().pane.to_vec()
    });
}

/// 一張 K 線格的小圖：第 k 檔取不同的 60 根
fn small(data: &[Bar], k: usize) -> Chart {
    let mut opts = ChartOptions::quarktech(Theme::Dark);
    opts.pixel_ratio = 2.0;
    let mut c = Chart::new(opts, Box::new(FixedWidthMeasurer), 300.0, 220.0);
    let b = &data[k * 60..k * 60 + 60];
    c.set_lines(
        [5, 20]
            .iter()
            .map(|&n| Line {
                values: ma(b, n),
                options: LineOptions::quarktech_overlay(&format!("sma_{n}")).unwrap(),
            })
            .collect(),
    );
    c.set_data(b.to_vec());
    c.fit_content();
    c
}

fn grid(frames: usize, data: &[Bar]) {
    let mut charts: Vec<Chart> = (0..24).map(|k| small(data, k)).collect();
    for c in &mut charts {
        c.render();
    }
    let mut t = Vec::with_capacity(frames);
    for i in 0..frames {
        let start = Instant::now();
        for c in &mut charts {
            // 每格都有一點變化（即時價跳動），不讓結果被快取
            c.set_crosshair_position((i * 7 % 280) as f64, (i * 13 % 180) as f64);
            std::hint::black_box(c.render());
        }
        t.push(start.elapsed().as_secs_f64() * 1e6);
    }
    let mut tb = Vec::with_capacity(frames);
    for i in 0..frames {
        let start = Instant::now();
        for k in 0..6 {
            let mut c = small(data, (i + k) % 24);
            std::hint::black_box(c.render());
        }
        tb.push(start.elapsed().as_secs_f64() * 1e6);
    }
    t.sort_by(f64::total_cmp);
    tb.sort_by(f64::total_cmp);
    println!(
        "{{\"bench\":\"common-chart grid 24x300x220\",\"bars\":60,\"frames\":{frames},\"grid_p50_us\":{:.1},\"grid_p95_us\":{:.1},\"grid_p99_us\":{:.1},\"grid_max_us\":{:.1},\"row_build_p50_us\":{:.1},\"row_build_p95_us\":{:.1}}}",
        pct(&t, 0.5),
        pct(&t, 0.95),
        pct(&t, 0.99),
        t[t.len() - 1],
        pct(&tb, 0.5),
        pct(&tb, 0.95)
    );
}

/// 法人副圖：買、賣兩組柱＋淨額線，截頂、標數字
fn inst_opts() -> ChartOptions {
    let mut o = ChartOptions::quarktech(Theme::Dark);
    o.pixel_ratio = 2.0;
    o.volume = None;
    o.spike_label = Some(" 張 ↑".into());
    o.spike_label_all = true;
    o.spike_net = Some((0, " 淨 ".into()));
    o
}

fn fill_inst(c: &mut Chart, data: &[Bar]) {
    let hist = |s: f64| Histogram {
        values: data.iter().map(|b| Some(b.volume * s)).collect(),
        colors: Vec::new(),
        options: HistogramOptions::default(),
    };
    c.set_histograms(vec![hist(1.0), hist(-0.8)]);
    c.set_lines(vec![Line {
        values: data.iter().map(|b| Some(b.volume * 0.2)).collect(),
        options: LineOptions::moving_average("#facc15"),
    }]);
}

fn tick(frames: usize, data: &[Bar]) {
    let mas = |d: &[Bar]| -> Vec<Line> {
        [5, 20, 60]
            .iter()
            .map(|&n| Line {
                values: ma(d, n as usize),
                options: LineOptions::quarktech_overlay(&format!("sma_{n}")).unwrap(),
            })
            .collect()
    };
    let mut out = Vec::new();
    for whole in [false, true] {
        let mut opts = ChartOptions::quarktech(Theme::Dark);
        opts.pixel_ratio = 2.0;
        let main = Chart::new(opts, Box::new(FixedWidthMeasurer), 0.0, 0.0);
        let mut stack = ChartStack::new(main, 1200.0, 700.0);
        for _ in 0..2 {
            let c = Chart::new(inst_opts(), Box::new(FixedWidthMeasurer), 0.0, 0.0);
            stack.add_pane(c, 0.2);
        }
        let mut d = data.to_vec();
        stack.pane_mut(0).set_data(d.clone());
        stack.render();
        let (mut feed, mut draw) = (Vec::new(), Vec::new());
        for i in 0..frames {
            let last = d.last_mut().unwrap();
            last.close = last.open + (i % 9) as f64 - 4.0;
            last.high = last.high.max(last.close);
            last.low = last.low.min(last.close);
            let start = Instant::now();
            if whole {
                stack.pane_mut(0).set_data(d.clone());
            } else {
                stack.pane_mut(0).update(*d.last().unwrap());
            }
            stack.pane_mut(0).set_lines(mas(&d));
            for p in 1..3 {
                let times = d.iter().map(|b| b.time).collect();
                stack.pane_mut(p).set_times(times);
                fill_inst(stack.pane_mut(p), &d);
            }
            feed.push(start.elapsed().as_secs_f64() * 1e6);
            let start = Instant::now();
            std::hint::black_box(stack.render());
            draw.push(start.elapsed().as_secs_f64() * 1e6);
        }
        feed.sort_by(f64::total_cmp);
        draw.sort_by(f64::total_cmp);
        let k = if whole { "set" } else { "update" };
        for (name, v) in [("feed", &feed), ("render", &draw)] {
            out.push(format!(
                "\"{k}_{name}_p50_us\":{:.1},\"{k}_{name}_p95_us\":{:.1},\"{k}_{name}_p99_us\":{:.1}",
                pct(v, 0.5),
                pct(v, 0.95),
                pct(v, 0.99)
            ));
        }
    }
    println!(
        "{{\"bench\":\"common-chart tick\",\"bars\":{},\"frames\":{frames},{}}}",
        data.len(),
        out.join(",")
    );
}
