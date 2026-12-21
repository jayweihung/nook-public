//! 把 core 解出的電路圖 JSON（{"shapes":[{"Wire":{..}},..]}）畫成 SVG，拿去跟 xschem 的圖對：
//! cargo run -p nook-draw --example sch_svg -- shapes.json out.svg [寬 高 [dark]]
use nook_draw::sch::{prims, Camera, Fill, SchColors, Shape};
use qt_chart::render::{PathOp, Prim, TextAlign, TextBaseline};
use serde_json::Value;

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0)
}

fn fill(v: &Value) -> Fill {
    match v["fill"].as_str() {
        Some("Pattern") => Fill::Pattern,
        Some("Full") => Fill::Full,
        _ => Fill::None,
    }
}

fn shape(tag: &str, v: &Value) -> Option<Shape> {
    let layer = v["layer"].as_u64().unwrap_or(0) as u8;
    Some(match tag {
        "Wire" => Shape::Wire {
            x1: f(v, "x1"),
            y1: f(v, "y1"),
            x2: f(v, "x2"),
            y2: f(v, "y2"),
            label: v["label"].as_str().map(String::from),
        },
        "Line" => Shape::Line {
            layer,
            x1: f(v, "x1"),
            y1: f(v, "y1"),
            x2: f(v, "x2"),
            y2: f(v, "y2"),
        },
        "Rect" => Shape::Rect {
            layer,
            x1: f(v, "x1"),
            y1: f(v, "y1"),
            x2: f(v, "x2"),
            y2: f(v, "y2"),
            fill: fill(v),
        },
        "Arc" => Shape::Arc {
            layer,
            cx: f(v, "cx"),
            cy: f(v, "cy"),
            r: f(v, "r"),
            start: f(v, "start"),
            sweep: f(v, "sweep"),
            fill: fill(v),
        },
        "Poly" => Shape::Poly {
            layer,
            pts: v["pts"]
                .as_array()?
                .iter()
                .map(|p| (p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0)))
                .collect(),
            fill: fill(v),
        },
        "Text" => Shape::Text {
            layer,
            x: f(v, "x"),
            y: f(v, "y"),
            rot: v["rot"].as_u64().unwrap_or(0) as u8,
            flip: v["flip"].as_bool().unwrap_or(false),
            xscale: f(v, "xscale"),
            yscale: f(v, "yscale"),
            hcenter: v["hcenter"].as_bool().unwrap_or(false),
            vcenter: v["vcenter"].as_bool().unwrap_or(false),
            text: v["text"].as_str().unwrap_or("").into(),
        },
        _ => return None,
    })
}

fn d(path: &[PathOp]) -> String {
    let mut s = String::new();
    let mut cur = (0.0, 0.0);
    for op in path {
        match *op {
            PathOp::MoveTo(x, y) => {
                s += &format!("M{x:.2} {y:.2} ");
                cur = (x, y);
            }
            PathOp::LineTo(x, y) => {
                s += &format!("L{x:.2} {y:.2} ");
                cur = (x, y);
            }
            PathOp::Close => s += "Z ",
            PathOp::Arc(cx, cy, r, a0, a1, ccw) => {
                let tau = std::f64::consts::TAU;
                let (p0, p1) = (
                    (cx + r * a0.cos(), cy + r * a0.sin()),
                    (cx + r * a1.cos(), cy + r * a1.sin()),
                );
                let sweep = if ccw { 0 } else { 1 };
                if (a1 - a0).abs() >= tau - 1e-9 {
                    let m = (cx - r * a0.cos(), cy - r * a0.sin());
                    s += &format!("L{:.2} {:.2} A{r:.2} {r:.2} 0 1 {sweep} {:.2} {:.2} A{r:.2} {r:.2} 0 1 {sweep} {:.2} {:.2} ", p0.0, p0.1, m.0, m.1, p0.0, p0.1);
                    cur = p0;
                } else {
                    let mut da = if ccw { a0 - a1 } else { a1 - a0 };
                    da = da.rem_euclid(tau);
                    let large = if da > std::f64::consts::PI { 1 } else { 0 };
                    s += &format!(
                        "L{:.2} {:.2} A{r:.2} {r:.2} 0 {large} {sweep} {:.2} {:.2} ",
                        p0.0, p0.1, p1.0, p1.1
                    );
                    cur = p1;
                }
            }
            _ => {}
        }
    }
    let _ = cur;
    s
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (w, h): (f64, f64) = (
        a.get(3).and_then(|x| x.parse().ok()).unwrap_or(1000.0),
        a.get(4).and_then(|x| x.parse().ok()).unwrap_or(500.0),
    );
    let j: Value = serde_json::from_str(&std::fs::read_to_string(&a[1]).unwrap()).unwrap();
    let shapes: Vec<Shape> = j["shapes"]
        .as_array()
        .unwrap()
        .iter()
        // 圖層 15 是模擬才有值的小字，畫面不畫
        .filter(|s| {
            s.as_object()
                .and_then(|o| o.values().next())
                .is_none_or(|v| v["layer"].as_u64() != Some(15))
        })
        .filter_map(|s| {
            s.as_object()
                .and_then(|o| o.iter().next())
                .and_then(|(t, v)| shape(t, v))
        })
        .collect();
    // cmos_inv 的 bounds（core 略過標題框後）：42.5,-465 – 387.5,0；標題框畫到 x=1180，會被畫面切掉
    let (bx1, by1, bx2, by2): (f64, f64, f64, f64) = (42.5, -465.0, 387.5, 0.0);
    let s = (w / (bx2 - bx1)).min(h / (by2 - by1)) * 0.95;
    let cam = Camera {
        scale: s,
        ox: w / 2.0 - (bx1 + bx2) / 2.0 * s,
        oy: h / 2.0 - (by1 + by2) / 2.0 * s,
    };
    // 第 5 個參數 dark：用晶片頁的深色配色，並高亮前三條導線當網路高亮的樣子
    let dark = a.get(5).map(String::as_str) == Some("dark");
    let c: SchColors = if dark {
        nook_draw::chip_theme::SCH
    } else {
        SchColors {
            bg: 0xffffff,
            fg: 0x111111,
            muted: 0x777777,
            wire: 0x008800,
            symbol: 0x0000cc,
            pin: 0xcc0000,
            text: 0x333333,
        }
    };
    let mut svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}'><rect width='100%' height='100%' fill='#{:06x}'/>", c.bg);
    let mut ps = prims(&shapes, &cam, w, h, &c, None);
    if dark {
        let wires: Vec<usize> = shapes
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(s, Shape::Wire { .. }))
            .map(|(i, _)| i)
            .take(3)
            .collect();
        ps.extend(nook_draw::sch::net_prims(
            &shapes, &wires, &cam, w, h, 0xffd166,
        ));
    }
    for p in ps {
        match p {
            Prim::Stroke {
                path,
                color,
                width,
                dash,
                ..
            } => {
                let da = if dash.is_empty() {
                    String::new()
                } else {
                    format!(
                        " stroke-dasharray='{}'",
                        dash.iter()
                            .map(|x| x.to_string())
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                };
                svg += &format!("<path d='{}' fill='none' stroke='{color}' stroke-width='{width}' stroke-linecap='round'{da}/>", d(&path));
            }
            Prim::Fill { path, color } => {
                svg += &format!("<path d='{}' fill='{color}'/>", d(&path))
            }
            Prim::Rect { x, y, w, h, color } => {
                svg += &format!("<rect x='{x}' y='{y}' width='{w}' height='{h}' fill='{color}'/>")
            }
            Prim::Text {
                text,
                x,
                y,
                font,
                color,
                align,
                baseline,
            } => {
                let px = font
                    .split_whitespace()
                    .find_map(|t| t.strip_suffix("px"))
                    .unwrap_or("10");
                let anchor = match align {
                    TextAlign::Center => "middle",
                    TextAlign::Right => "end",
                    _ => "start",
                };
                let bl = if matches!(baseline, TextBaseline::Middle) {
                    "central"
                } else {
                    "alphabetic"
                };
                svg += &format!("<text x='{x}' y='{y}' font-size='{px}' font-family='sans-serif' fill='{color}' text-anchor='{anchor}' dominant-baseline='{bl}'>{}</text>", text.replace('&', "&amp;").replace('<', "&lt;"));
            }
            _ => {}
        }
    }
    svg += "</svg>";
    std::fs::write(&a[2], svg).unwrap();
}
