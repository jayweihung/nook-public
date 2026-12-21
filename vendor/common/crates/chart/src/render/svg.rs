//! 把 Prim 清單寫成一張 SVG（存圖、複製到剪貼簿用：呼叫端拿去 resvg 畫成 PNG）。
//! 座標用 bitmap 像素（Prim 本來就是），所以 SVG 的寬高是 CSS 寬高 × pixel ratio。

use std::f64::consts::{PI, TAU};
use std::fmt::Write;

use super::{Gradient, PathOp, Prim, TextAlign, TextBaseline};

/// 一層：`origin` 是這層 (0, 0) 在整張圖的位置，`clip` 是 (x, y, w, h) 裁切框，都是 CSS 像素
pub struct Layer<'a> {
    pub origin: (f64, f64),
    pub clip: (f64, f64, f64, f64),
    pub prims: &'a [Prim],
}

/// 整張圖：先塗 `bg`，再照順序畫每一層（後面的蓋前面的）
pub fn svg(width: f64, height: f64, pr: f64, bg: &str, layers: &[Layer]) -> String {
    let (w, h) = (width * pr, height * pr);
    let mut s = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="0 0 {} {}"><rect width="{}" height="{}" fill="{}"/>"#,
        n(w),
        n(h),
        n(w),
        n(h),
        n(w),
        n(h),
        esc(bg)
    );
    let mut ids = 0;
    for (i, l) in layers.iter().filter(|l| !l.prims.is_empty()).enumerate() {
        let (cx, cy, cw, ch) = l.clip;
        let _ = write!(
            s,
            r#"<clipPath id="c{i}"><rect x="{}" y="{}" width="{}" height="{}"/></clipPath><g clip-path="url(#c{i})"><g transform="translate({} {})">"#,
            n(cx * pr),
            n(cy * pr),
            n(cw * pr),
            n(ch * pr),
            n(l.origin.0 * pr),
            n(l.origin.1 * pr)
        );
        for p in l.prims {
            prim(&mut s, p, pr, &mut ids);
        }
        s.push_str("</g></g>");
    }
    s.push_str("</svg>");
    s
}

fn prim(s: &mut String, p: &Prim, pr: f64, ids: &mut usize) {
    let stroke = |s: &mut String, width: f64, dash: &[f64], cap: &str| {
        let _ = write!(
            s,
            r#" fill="none" stroke-width="{}" stroke-linecap="{cap}""#,
            n(width)
        );
        if !dash.is_empty() {
            let d: Vec<String> = dash.iter().map(|v| n(*v)).collect();
            let _ = write!(s, r#" stroke-dasharray="{}""#, d.join(" "));
        }
    };
    match p {
        Prim::Rect { x, y, w, h, color } => {
            // fillRect 的寬高可以是負的（往左、往上畫）
            let _ = write!(
                s,
                r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}"/>"#,
                n(x.min(x + w)),
                n(y.min(y + h)),
                n(w.abs()),
                n(h.abs()),
                esc(color)
            );
        }
        // 每層各自從空的開始畫，清掉的是自己那層，匯出時不用
        Prim::Clear { .. } => {}
        Prim::Stroke {
            path,
            color,
            width,
            dash,
            cap,
        } => {
            let _ = write!(s, r#"<path d="{}" stroke="{}""#, d(path), esc(color));
            stroke(s, *width, dash, cap.as_str());
            s.push_str("/>");
        }
        Prim::Fill { path, color } => {
            let _ = write!(s, r#"<path d="{}" fill="{}"/>"#, d(path), esc(color));
        }
        Prim::FillGradient { path, gradient } => {
            let id = grad(s, gradient, ids);
            let _ = write!(s, r#"<path d="{}" fill="url(#{id})"/>"#, d(path));
        }
        Prim::StrokeGradient {
            path,
            gradient,
            width,
            dash,
            cap,
        } => {
            let id = grad(s, gradient, ids);
            let _ = write!(s, r#"<path d="{}" stroke="url(#{id})""#, d(path));
            stroke(s, *width, dash, cap.as_str());
            s.push_str("/>");
        }
        Prim::Text {
            text,
            x,
            y,
            font,
            color,
            align,
            baseline,
        } => text_svg(s, text, *x, *y, font, color, *align, *baseline, 0.0, pr),
        Prim::TextRot {
            text,
            x,
            y,
            font,
            color,
            align,
            baseline,
            rot,
        } => text_svg(s, text, *x, *y, font, color, *align, *baseline, *rot, pr),
    }
}

/// 一行字；`rot` 度（順時針）繞 (x, y) 轉
#[allow(clippy::too_many_arguments)]
fn text_svg(
    s: &mut String,
    text: &str,
    x: f64,
    y: f64,
    font: &str,
    color: &str,
    align: TextAlign,
    baseline: TextBaseline,
    rot: f64,
    pr: f64,
) {
    let y0 = y;
    let anchor = match align {
        TextAlign::Start | TextAlign::Left => "start",
        TextAlign::Right => "end",
        TextAlign::Center => "middle",
    };
    // 字型大小是 CSS 像素（畫面那邊也只把座標除以 pr），這裡座標是 bitmap 像素，所以乘 pr
    let (size, attrs) = font_attrs(font, pr);
    // canvas 的 middle、bottom 是字型上下緣（ascent＋descent）框的中間、底，跟電腦版 paint_text 一樣；
    // 不用 SVG 的 dominant-baseline（resvg 算的是 em 框，價格軸字比格線低約 3px）。
    // shortcut: ascent 0.97、descent 0.24 em 是 Inter 的值，換字型差一兩 px，要準再從 fontdb 讀
    let y = match baseline {
        TextBaseline::Alphabetic => y,
        TextBaseline::Middle => y + (0.97 - 0.24) / 2.0 * size,
        TextBaseline::Bottom => y - 0.24 * size,
    };
    let turn = if rot == 0.0 {
        String::new()
    } else {
        format!(r#" transform="rotate({} {} {})""#, n(rot), n(x), n(y0))
    };
    let _ = write!(
        s,
        r#"<text x="{}" y="{}" fill="{}" text-anchor="{anchor}"{attrs}{turn}>{}</text>"#,
        n(x),
        n(y),
        esc(color),
        esc(text)
    );
}

/// CSS font 字串（makeFont：「[bold ]12px Inter, sans-serif」）拆成 SVG 屬性
/// 回 (bitmap 像素的字型大小, 屬性)
fn font_attrs(font: &str, pr: f64) -> (f64, String) {
    let Some((head, family)) = font.split_once("px") else {
        return (12.0 * pr, format!(r#" font-size="{}""#, n(12.0 * pr)));
    };
    let mut words = head.split_whitespace();
    let size = words
        .next_back()
        .and_then(|w| w.parse::<f64>().ok())
        .unwrap_or(12.0)
        * pr;
    let weight = words
        .find(|w| *w == "bold" || w.parse::<u16>().is_ok())
        .map_or(String::new(), |w| format!(r#" font-weight="{w}""#));
    // 字型名一律加引號：「.SystemUIFont」這種點開頭的名字不加，resvg 整串讀不懂就退回襯線字
    let family = (family.split(','))
        .map(|f| f.trim().trim_matches(['\'', '"']))
        .filter(|f| !f.is_empty())
        .map(|f| match f {
            "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy" => f.to_string(),
            _ => format!("'{f}'"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    let attrs = format!(
        r#" font-size="{}"{weight} font-family="{}""#,
        n(size),
        esc(&family)
    );
    (size, attrs)
}

fn grad(s: &mut String, g: &Gradient, ids: &mut usize) -> String {
    *ids += 1;
    let id = format!("g{ids}");
    let _ = write!(
        s,
        r#"<linearGradient id="{id}" gradientUnits="userSpaceOnUse" x1="0" y1="{}" x2="0" y2="{}">"#,
        n(g.top),
        n(g.bottom)
    );
    for (at, c) in &g.stops {
        let _ = write!(
            s,
            r#"<stop offset="{}" stop-color="{}"/>"#,
            n(at.clamp(0.0, 1.0)),
            esc(c)
        );
    }
    s.push_str("</linearGradient>");
    id
}

/// canvas 路徑指令換成 SVG 的 d
fn d(ops: &[PathOp]) -> String {
    let mut s = String::new();
    // 目前的點（arcTo 要用）；沒有點時 arc／arcTo 的起點用 M 不用 L
    let mut cur: Option<(f64, f64)> = None;
    let mut start = (0.0, 0.0);
    let mut to = |s: &mut String, cur: &mut Option<(f64, f64)>, x: f64, y: f64| {
        let c = if cur.is_some() { 'L' } else { 'M' };
        let _ = write!(s, "{c}{} {}", n(x), n(y));
        *cur = Some((x, y));
    };
    for op in ops {
        match *op {
            PathOp::MoveTo(x, y) => {
                let _ = write!(s, "M{} {}", n(x), n(y));
                cur = Some((x, y));
                start = (x, y);
            }
            PathOp::LineTo(x, y) => to(&mut s, &mut cur, x, y),
            PathOp::Close => {
                s.push('Z');
                cur = Some(start);
            }
            PathOp::RoundRect(x, y, w, h, [tl, tr, br, bl]) => {
                let _ = write!(s, "M{} {}", n(x + tl), n(y));
                let _ = write!(s, "H{}", n(x + w - tr));
                corner(&mut s, tr, x + w, y + tr);
                let _ = write!(s, "V{}", n(y + h - br));
                corner(&mut s, br, x + w - br, y + h);
                let _ = write!(s, "H{}", n(x + bl));
                corner(&mut s, bl, x, y + h - bl);
                let _ = write!(s, "V{}", n(y + tl));
                corner(&mut s, tl, x + tl, y);
                s.push('Z');
                start = (x, y);
                cur = Some(start);
            }
            PathOp::ArcTo(x1, y1, x2, y2, r) => {
                let Some((x0, y0)) = cur else {
                    to(&mut s, &mut cur, x1, y1);
                    continue;
                };
                // 兩條切線 p0→p1、p1→p2，半徑 r 的圓跟兩條都相切
                let (ax, ay, bx, by) = (x0 - x1, y0 - y1, x2 - x1, y2 - y1);
                let (la, lb) = (ax.hypot(ay), bx.hypot(by));
                let cross = ax * by - ay * bx;
                if r == 0.0 || la == 0.0 || lb == 0.0 || cross.abs() < 1e-9 {
                    to(&mut s, &mut cur, x1, y1);
                    continue;
                }
                let half = ((ax * bx + ay * by) / (la * lb)).clamp(-1.0, 1.0).acos() / 2.0;
                let t = r / half.tan();
                let (sx, sy) = (x1 + ax / la * t, y1 + ay / la * t);
                let (ex, ey) = (x1 + bx / lb * t, y1 + by / lb * t);
                to(&mut s, &mut cur, sx, sy);
                let sweep = u8::from(cross < 0.0);
                let _ = write!(s, "A{} {} 0 0 {sweep} {} {}", n(r), n(r), n(ex), n(ey));
                cur = Some((ex, ey));
            }
            PathOp::Arc(cx, cy, r, a0, a1, ccw) => {
                ellipse(&mut s, &mut cur, (cx, cy, r, r, 0.0), a0, a1, ccw, &mut to);
            }
            PathOp::Ellipse(cx, cy, rx, ry, rot, a0, a1, ccw) => {
                ellipse(
                    &mut s,
                    &mut cur,
                    (cx, cy, rx, ry, rot),
                    a0,
                    a1,
                    ccw,
                    &mut to,
                );
            }
        }
    }
    s
}

/// 圓角：r 是 0 就直接接到角上
fn corner(s: &mut String, r: f64, x: f64, y: f64) {
    if r > 0.0 {
        let _ = write!(s, "A{} {} 0 0 1 {} {}", n(r), n(r), n(x), n(y));
    }
}

/// canvas arc／ellipse：從目前的點連直線到弧的起點，再畫弧；整圈拆成兩半（SVG 一段弧畫不了整圈）
fn ellipse(
    s: &mut String,
    cur: &mut Option<(f64, f64)>,
    (cx, cy, rx, ry, rot): (f64, f64, f64, f64, f64),
    a0: f64,
    a1: f64,
    ccw: bool,
    to: &mut impl FnMut(&mut String, &mut Option<(f64, f64)>, f64, f64),
) {
    let at = |a: f64| {
        let (x, y) = (rx * a.cos(), ry * a.sin());
        (
            cx + x * rot.cos() - y * rot.sin(),
            cy + x * rot.sin() + y * rot.cos(),
        )
    };
    // canvas 的掃過角度：順時針 a0→a1 取 [0, 2π]，超過一圈就是整圈
    let mut sweep = if ccw { a0 - a1 } else { a1 - a0 };
    if sweep >= TAU {
        sweep = TAU;
    } else {
        sweep = sweep.rem_euclid(TAU);
    }
    let (x0, y0) = at(a0);
    to(s, cur, x0, y0);
    let dir = if ccw { -1.0 } else { 1.0 };
    let flag = u8::from(!ccw);
    let deg = rot.to_degrees();
    let mut a = a0;
    let mut left = sweep;
    while left > 1e-9 {
        let step = left.min(PI);
        a += dir * step;
        left -= step;
        let (x, y) = at(a);
        let _ = write!(
            s,
            "A{} {} {} 0 {flag} {} {}",
            n(rx),
            n(ry),
            n(deg),
            n(x),
            n(y)
        );
        *cur = Some((x, y));
    }
}

/// 數字：最多三位小數，去掉多的 0
fn n(v: f64) -> String {
    let s = format!("{:.3}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

fn esc(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::LineCap;

    #[test]
    fn writes_layers_with_origin_clip_and_pixel_ratio() {
        let prims = [
            Prim::Rect {
                x: 4.0,
                y: 10.0,
                w: 2.0,
                h: -6.0,
                color: "#ef5350".into(),
            },
            Prim::Stroke {
                path: vec![PathOp::MoveTo(0.0, 0.0), PathOp::LineTo(10.0, 5.5)],
                color: "rgba(0, 0, 0, 0.5)".into(),
                width: 2.0,
                dash: vec![4.0, 4.0],
                cap: LineCap::Butt,
            },
            Prim::Text {
                text: "A&B".into(),
                x: 20.0,
                y: 8.0,
                font: "bold 12px Inter, sans-serif".into(),
                color: "#131722".into(),
                align: TextAlign::Right,
                baseline: TextBaseline::Middle,
            },
        ];
        let got = svg(
            50.0,
            20.0,
            2.0,
            "#fff",
            &[Layer {
                origin: (5.0, 1.0),
                clip: (5.0, 1.0, 40.0, 18.0),
                prims: &prims,
            }],
        );
        assert_eq!(
            got,
            concat!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40" viewBox="0 0 100 40"><rect width="100" height="40" fill="#fff"/>"##,
                r##"<clipPath id="c0"><rect x="10" y="2" width="80" height="36"/></clipPath><g clip-path="url(#c0)"><g transform="translate(10 2)">"##,
                r##"<rect x="4" y="4" width="2" height="6" fill="#ef5350"/>"##,
                r##"<path d="M0 0L10 5.5" stroke="rgba(0, 0, 0, 0.5)" fill="none" stroke-width="2" stroke-linecap="butt" stroke-dasharray="4 4"/>"##,
                r##"<text x="20" y="16.76" fill="#131722" text-anchor="end" font-size="24" font-weight="bold" font-family="'Inter', sans-serif">A&amp;B</text>"##,
                "</g></g></svg>"
            )
        );
    }

    #[test]
    fn full_circle_is_two_half_arcs() {
        assert_eq!(
            d(&[PathOp::Arc(10.0, 10.0, 5.0, 0.0, TAU, false)]),
            "M15 10A5 5 0 0 1 5 10A5 5 0 0 1 15 10"
        );
    }

    #[test]
    fn arc_to_rounds_a_right_angle() {
        // (0,0)→(10,0)→(10,10) 轉角半徑 2：直線到 (8,0)，弧到 (10,2)
        assert_eq!(
            d(&[
                PathOp::MoveTo(0.0, 0.0),
                PathOp::ArcTo(10.0, 0.0, 10.0, 10.0, 2.0)
            ]),
            "M0 0L8 0A2 2 0 0 1 10 2"
        );
    }

    #[test]
    fn rotated_text_turns_around_its_anchor() {
        let mut o = String::new();
        let t = |rot| Prim::TextRot {
            text: "R1".into(),
            x: 10.0,
            y: 20.0,
            font: "12px Inter".into(),
            color: "#000".into(),
            align: TextAlign::Left,
            baseline: TextBaseline::Alphabetic,
            rot,
        };
        prim(&mut o, &t(-90.0), 1.0, &mut 0);
        assert!(o.contains(r#"transform="rotate(-90 10 20)""#), "{o}");
        o.clear();
        prim(&mut o, &t(0.0), 1.0, &mut 0);
        assert!(!o.contains("transform"), "{o}");
    }
}
