//! 把「圖上交易線＋風險報酬區」畫一個示範場景，圖形清單印成一行一個 JSON（層、位移、Prim），
//! 給外面的小工具轉成圖片先看樣子（CI 不跑；量字用固定寬度，中文算一個字寬）。
//!
//!   cargo run -p common-chart --example trade_preview > prims.jsonl
use common_chart::chart::{Bar, Chart, ChartOptions, RrLabels, RrZone, Source, Theme, TradeLine};
use common_chart::model::horz_scale_time::HorzTime;
use common_chart::render::text::{TextMeasurer, TextMetrics};
use common_chart::render::{PathOp, Prim};

struct Wide;
impl TextMeasurer for Wide {
    fn measure(&self, text: &str, font: &str) -> TextMetrics {
        let size = font
            .split_whitespace()
            .find_map(|w| w.strip_suffix("px").and_then(|n| n.parse::<f64>().ok()))
            .unwrap_or(10.0);
        let w: f64 = text
            .chars()
            .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
            .sum();
        TextMetrics {
            width: w * size,
            ascent: size * 0.75,
            descent: size * 0.25,
        }
    }
}

fn path(p: &[PathOp]) -> String {
    let ops: Vec<String> = p
        .iter()
        .map(|o| match *o {
            PathOp::MoveTo(x, y) => format!("[\"M\",{x},{y}]"),
            PathOp::LineTo(x, y) => format!("[\"L\",{x},{y}]"),
            PathOp::RoundRect(x, y, w, h, r) => format!("[\"R\",{x},{y},{w},{h},{}]", r[0]),
            PathOp::Arc(x, y, r, ..) => format!("[\"A\",{x},{y},{r}]"),
            PathOp::Close => "[\"Z\"]".into(),
            _ => "[\"?\"]".into(),
        })
        .collect();
    format!("[{}]", ops.join(","))
}

fn dump(layer: &str, dx: f64, dy: f64, prims: &[Prim]) {
    let q = |s: &str| format!("{s:?}");
    for p in prims {
        let body = match p {
            Prim::Rect { x, y, w, h, color } => {
                format!("\"k\":\"rect\",\"x\":{x},\"y\":{y},\"w\":{w},\"h\":{h},\"c\":{}", q(color))
            }
            Prim::Stroke { path: pa, color, width, dash, .. } => format!(
                "\"k\":\"stroke\",\"p\":{},\"c\":{},\"lw\":{width},\"dash\":{dash:?}",
                path(pa),
                q(color)
            ),
            Prim::Fill { path: pa, color } => {
                format!("\"k\":\"fill\",\"p\":{},\"c\":{}", path(pa), q(color))
            }
            Prim::Text { text, x, y, font, color, align, baseline } => format!(
                "\"k\":\"text\",\"t\":{},\"x\":{x},\"y\":{y},\"font\":{},\"c\":{},\"al\":{},\"bl\":{}",
                q(text),
                q(font),
                q(color),
                q(align.as_str()),
                q(baseline.as_str())
            ),
            _ => continue,
        };
        println!("{{\"layer\":\"{layer}\",\"dx\":{dx},\"dy\":{dy},{body}}}");
    }
}

fn main() {
    let mut c = Chart::new(
        ChartOptions::quarktech(Theme::Dark),
        Box::new(Wide),
        900.0,
        520.0,
    );
    let mut seed: u32 = 7;
    let mut rnd = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as f64 / u32::MAX as f64
    };
    let mut close = 560.0;
    let bars: Vec<Bar> = (0..80)
        .map(|i| {
            let open: f64 = close;
            close = (open + (rnd() - 0.42) * 12.0).max(1.0);
            Bar {
                time: HorzTime::Timestamp(1_780_000_000 + i * 86400),
                open,
                high: open.max(close) + rnd() * 4.0,
                low: open.min(close) - rnd() * 4.0,
                close,
                volume: (rnd() * 50000.0).round(),
            }
        })
        .collect();
    let last = bars.last().unwrap().close;
    let after = (80..83)
        .map(|i| HorzTime::Timestamp(1_780_000_000 + i * 86400))
        .collect();
    c.set_data_with_whitespace(bars, after);
    c.fit_content();
    let line = |price: f64, color: &str, dashed: bool, text: &str, qty: &str, actions: &[&str]| {
        TradeLine {
            price,
            color: color.into(),
            dashed,
            text: text.into(),
            quantity: qty.into(),
            actions: actions.iter().map(|s| s.to_string()).collect(),
            alert: false,
            handle: false,
            series: Source::Candles,
        }
    };
    let (entry, stop, target) = (last - 14.0, last - 32.0, last + 30.0);
    c.set_autoscale_prices(vec![stop - 20.0, last + 20.0]);
    c.set_rr_zone(Some(RrZone {
        entry,
        stop: Some(stop),
        target: Some(target),
        series: Source::Candles,
    }));
    c.set_rr_labels(RrLabels {
        stop: "停損 −36,000（−3.0%）".into(),
        target: "停利 +88,000（+7.4%）".into(),
        ratio: "報酬風險比 1 : 2.4".into(),
        dark: true,
    });
    c.set_trade_lines(
        vec![
            line(
                last - 6.0,
                "#9ca3af",
                false,
                "持有 均價 +12,400（+1.0%）",
                "2 張",
                &[],
            ),
            TradeLine {
                handle: true,
                ..line(entry, "#ef5350", true, "草稿 限價買 603.0", "2 張", &["✕"])
            },
            line(
                stop,
                "#9ca3af",
                true,
                "停損（計畫，到價不會自動出場）",
                "",
                &[],
            ),
            line(target, "#26a69a", true, "限價賣 委託中", "1 張", &["✕"]),
            TradeLine {
                alert: true,
                ..line(
                    last + 12.0,
                    "#f59e0b",
                    true,
                    "限價賣 送出 40 秒沒回報",
                    "1 張",
                    &[],
                )
            },
            line(
                last + 400.0,
                "#26a69a",
                true,
                "限價賣 委託中",
                "1 張",
                &["✕"],
            ),
        ],
        "#131316",
    );
    c.set_watermark("模擬", "rgba(255, 255, 255, 0.05)");
    c.set_time_marks(vec![common_chart::chart::TimeMark {
        time: HorzTime::Timestamp(1_780_000_000 + 80 * 86400),
        text: "明天開盤 買進 2,000 股（模擬）".into(),
        color: "#ef5350".into(),
    }]);
    let f = c.render();
    let l = f.layout;
    println!(
        "{{\"layer\":\"size\",\"w\":900,\"h\":520,\"pane_w\":{},\"pane_h\":{}}}",
        l.pane_width, l.pane_height
    );
    dump("pane", l.left_axis_width, 0.0, &f.pane);
    dump(
        "price_axis",
        l.left_axis_width + l.pane_width,
        0.0,
        &f.price_axis,
    );
    dump("time_axis", l.left_axis_width, l.pane_height, &f.time_axis);
    dump("overlay", l.left_axis_width, 0.0, &f.overlay);
}
