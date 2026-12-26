//! 把統計圖畫成 SVG 看樣子：cargo run --release -p nook-draw --example stats_svg -- <輸出.svg>
//! 假資料：近 30 天每天分鐘長條（480×180）、到今天的一年日曆（720×120）、各書時間（400×280），上下疊成一張。
use nook_draw::stats::{date_str, day_number, CalendarHeat, Colors, DailyBars, ShareMap};
use qt_chart::render::svg::{svg, Layer};
use qt_chart::render::text::{TextMeasurer, TextMetrics};

/// 量字：中日文一個字級寬、其他 0.6（App 用真的字型量）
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

const LIGHT: Colors = Colors {
    bg: 0xfbfaf7,
    fg: 0x24221e,
    muted: 0x6f6a60,
    line: 0xdcd6ca,
    accent: 0x8a5a2b,
};

/// 2026-12-15 往回 k 天
fn date(k: i64) -> String {
    date_str(day_number("2026-12-15").unwrap() - k)
}

fn minutes(k: i64) -> f64 {
    // 週末讀比較多、偶爾沒讀
    let v = ((k * 37 % 11) as f64 * 6.0 + if k % 7 < 2 { 40.0 } else { 10.0 }) * 60.0;
    if k % 9 == 4 {
        0.0
    } else {
        v
    }
}

fn main() {
    let out = std::env::args().nth(1).expect("用法：stats_svg <輸出.svg>");
    let bars = DailyBars {
        days: (0..30).rev().map(|k| (date(k), minutes(k))).collect(),
    };
    let cal = CalendarHeat {
        days: (0..370)
            .map(|k| (date(k), if k % 3 == 1 { 0.0 } else { minutes(k) }))
            .collect(),
        today: "2026-12-15".into(),
        since: None,
    };
    let sel = date(3);
    let share = ShareMap {
        items: [
            ("a", "原子習慣", 5.2),
            ("b", "快思慢想", 3.1),
            ("c", "人類大歷史", 2.4),
            ("d", "設計的心理學", 1.3),
            ("e", "被討厭的勇氣", 0.8),
            ("f", "窮查理的普通常識", 0.5),
            ("g", "短篇", 0.1),
        ]
        .map(|(k, t, hours)| (k.into(), t.into(), hours * 3600.0))
        .into(),
    };
    let (p1, p2, p3) = (
        bars.prims(480.0, 180.0, &LIGHT, Some(&sel)),
        cal.prims(720.0, 120.0, &LIGHT, Some(&sel)),
        share.prims(400.0, 280.0, &LIGHT, &Cjk, Some("c")),
    );
    let layers = [
        Layer {
            origin: (20.0, 20.0),
            clip: (20.0, 20.0, 480.0, 180.0),
            prims: &p1,
        },
        Layer {
            origin: (20.0, 230.0),
            clip: (20.0, 230.0, 720.0, 120.0),
            prims: &p2,
        },
        Layer {
            origin: (20.0, 370.0),
            clip: (20.0, 370.0, 400.0, 280.0),
            prims: &p3,
        },
    ];
    std::fs::write(&out, svg(760.0, 670.0, 1.0, "#fbfaf7", &layers)).expect("寫檔");
    println!(
        "{out}：長條 {} 個、日曆 {} 個、樹圖 {} 個圖形",
        p1.len(),
        p2.len(),
        p3.len()
    );
}
