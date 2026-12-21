//! plotly-oracle 答案檔的比對（plotly_heatmap、plotly_sankey 共用）
use common_chart::helpers::color::parse_color;
use common_chart::render::{PathOp, Prim, TextAlign};
use serde_json::Value;

pub fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

pub fn same_color(a: &str, b: &str) -> bool {
    match (parse_color(a), parse_color(b)) {
        (Some(x), Some(y)) => {
            (0..3).all(|i| (x[i] - y[i]).abs() < 0.5) && (x[3] - y[3]).abs() < 1e-6
        }
        _ => false,
    }
}

pub fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.006 // plotly 的 SVG 座標四捨五入到小數兩位
}

/// 路徑的點（MoveTo／LineTo；Close 答案裡沒有）
pub fn same_path(path: &[PathOp], want: &Value) -> bool {
    let pts: Vec<(f64, f64)> = path
        .iter()
        .filter_map(|p| match *p {
            PathOp::MoveTo(x, y) | PathOp::LineTo(x, y) => Some((x, y)),
            _ => None,
        })
        .collect();
    let wp = want.as_array().unwrap();
    pts.len() == wp.len()
        && pts
            .iter()
            .zip(wp)
            .all(|(a, b)| close(a.0, f(&b[0])) && close(a.1, f(&b[1])))
}

/// 圓（答案寫 `arc: [cx, cy, r]`）：整圈的 Arc
pub fn same_arc(path: &[PathOp], want: &Value) -> bool {
    matches!(path, [PathOp::Arc(x, y, r, a0, a1, false)]
        if close(*x, f(&want[0])) && close(*y, f(&want[1])) && close(*r, f(&want[2]))
            && *a0 == 0.0 && close(*a1, 2.0 * std::f64::consts::PI))
}

fn same_shape(path: &[PathOp], want: &Value) -> bool {
    if want.get("arc").is_some() {
        same_arc(path, &want["arc"])
    } else {
        same_path(path, &want["path"])
    }
}

/// 一個 Prim 跟答案比，不同就回說明
pub fn diff(got: &Prim, want: &Value) -> Option<String> {
    let color = || want["color"].as_str().unwrap();
    let ok = match (want["k"].as_str().unwrap(), got) {
        (
            "rect",
            Prim::Rect {
                x,
                y,
                w,
                h,
                color: c,
            },
        ) => {
            close(*x, f(&want["x"]))
                && close(*y, f(&want["y"]))
                && close(*w, f(&want["w"]))
                && close(*h, f(&want["h"]))
                && same_color(c, color())
        }
        (
            "stroke",
            Prim::Stroke {
                path,
                color: c,
                width,
                ..
            },
        ) => same_shape(path, want) && same_color(c, color()) && close(*width, f(&want["width"])),
        ("fill", Prim::Fill { path, color: c }) => same_shape(path, want) && same_color(c, color()),
        (
            "text",
            Prim::Text {
                text,
                x,
                y,
                font,
                color: c,
                align,
                ..
            },
        ) => {
            let al = match want["align"].as_str().unwrap() {
                "middle" => TextAlign::Center,
                "end" => TextAlign::Right,
                _ => TextAlign::Start,
            };
            text == want["text"].as_str().unwrap()
                && close(*x, f(&want["x"]))
                && close(*y, f(&want["y"]))
                // treemap 縮小的字級是算出來的小數：照座標的容差比
                && font
                    .split_once("px ")
                    .and_then(|(n, _)| n.rsplit(' ').next()?.parse().ok())
                    .is_some_and(|n: f64| close(n, f(&want["size"])))
                && same_color(c, color())
                && *align == al
                // 網站自畫 SVG 的答案才有 bold（font-semibold）
                && want["bold"].as_bool().unwrap_or(false) == font.starts_with("600 ")
        }
        _ => false,
    };
    (!ok).then(|| format!("{got:?}\n  答案 {want}"))
}

/// 幾張圖（名稱、算出的 Prim、答案的 prims）逐個比，不同的寫進 failed
pub fn compare(frames: Vec<(String, Vec<Prim>, &Value)>, failed: &mut Vec<String>) {
    for (name, got, want) in frames {
        let want = want.as_array().unwrap();
        if got.len() != want.len() {
            failed.push(format!(
                "{name}: 圖形數 {} ≠ 答案 {}",
                got.len(),
                want.len()
            ));
            continue;
        }
        if let Some((i, d)) = got
            .iter()
            .zip(want)
            .enumerate()
            .find_map(|(i, (g, w))| diff(g, w).map(|d| (i, d)))
        {
            failed.push(format!("{name}: 第 {i} 個圖形不同\n  得到 {d}"));
        }
    }
}
