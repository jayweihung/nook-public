//! common-chart 算出的圖形（`Prim`）畫到 GPUI，和用 GPUI 的字型量字（`TextMeasurer`）。
//!
//! 從 qt-desktop 的 chart.rs 抽出來，給 qt-desktop 和 Nook 共用（#311）。畫面縮放（像網頁縮放）由呼叫的一方給：
//! 長度乘 `zoom` 交給 GPUI，從 GPUI 量回來的除以 `zoom`。qt-desktop 給它設定頁的「字大小」，沒有縮放的給 1。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use common_chart::helpers::color::parse_color;
use common_chart::render::text::{TextMeasurer, TextMetrics};
use common_chart::render::{Gradient, PathOp, Prim, TextAlign, TextBaseline};
use gpui_kit::{
    fill, linear_color_stop, linear_gradient, point, size, App, Bounds, ContentMask, Font,
    FontWeight, Hsla, PathBuilder, Pixels, Point, Rgba, TextRun, TextSystem, Window,
    WindowTextSystem,
};

/// 膠囊的等寬字（common-chart 的 MONO_FONT，網站 JetBrains Mono）換成這個字型家族；App 要自己帶這套字
pub const MONO: &str = "JetBrains Mono";

/// CSS 色字串 → GPUI 的色（解析不了是透明）
pub fn color(s: &str) -> Hsla {
    let [r, g, b, a] = parse_color(s).unwrap_or([0., 0., 0., 0.]);
    Rgba {
        r: (r / 255.) as f32,
        g: (g / 255.) as f32,
        b: (b / 255.) as f32,
        a: a as f32,
    }
    .into()
}

/// CSS font 字串（make_font）→ 字級和粗細；字型一律用 `base` 的（GPUI 不吃 CSS 字型清單）
pub fn font_of(base: &Font, css: &str, zoom: f32) -> (Font, Pixels) {
    let size = css
        .split_whitespace()
        .find_map(|w| w.strip_suffix("px")?.parse::<f32>().ok())
        .unwrap_or(12.);
    let mut f = base.clone();
    if css.starts_with("bold") {
        f.weight = FontWeight::BOLD;
    } else if css.starts_with("600") {
        f.weight = FontWeight::SEMIBOLD;
    }
    if css.contains("JetBrains Mono") {
        f.family = MONO.into();
    }
    (f, gpui_kit::px(size * zoom))
}

/// 一段字整段同一個字型、顏色
pub fn run(len: usize, font: Font, color: Hsla) -> TextRun {
    TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// 用 GPUI 真的字型量字（lightweight-charts 用 canvas measureText）。`zoom` 每次量的時候問（縮放改了不用重建）
#[derive(Clone)]
pub struct GpuiMeasurer {
    wts: Rc<WindowTextSystem>,
    ts: Arc<TextSystem>,
    font: Font,
    zoom: fn() -> f32,
}

impl GpuiMeasurer {
    /// 用視窗現在的字型
    pub fn new(window: &Window, cx: &App, zoom: fn() -> f32) -> Self {
        Self::with_font(window, cx, window.text_style().font(), zoom)
    }

    pub fn with_font(window: &Window, cx: &App, font: Font, zoom: fn() -> f32) -> Self {
        Self {
            wts: window.text_system().clone(),
            ts: cx.text_system().clone(),
            font,
            zoom,
        }
    }
}

impl TextMeasurer for GpuiMeasurer {
    fn measure(&self, text: &str, css: &str) -> TextMetrics {
        let z = (self.zoom)();
        let unpx = |p: Pixels| f32::from(p) / z;
        let (font, sz) = font_of(&self.font, css, z);
        let l = self
            .wts
            .layout_line(text, sz, &[run(text.len(), font, Hsla::default())], None);
        // textBaseline=middle 時字的上下緣：大寫高度和字型 descent，以 em 中線為準
        // shortcut: 用字型的大寫高度代替真的字形外框（"Apr0" 差不到 1px），要逐字精準再改量 glyph bounds
        let (asc, desc, cap) = match l.runs.first() {
            Some(r) => (
                self.ts.ascent(r.font_id, sz),
                self.ts.descent(r.font_id, sz),
                self.ts.cap_height(r.font_id, sz),
            ),
            None => (l.ascent, l.descent, l.ascent),
        };
        // Linux 的字型後端大寫高度給 0：刻度字整批高半個字，最上面那個被軸頂切掉（#691 行動 81）
        let cap = match unpx(cap) {
            c if c > 0. => c,
            _ => unpx(sz) * 0.72,
        };
        let mid = (unpx(asc) - unpx(desc)) / 2.;
        TextMetrics {
            width: unpx(l.width) as f64,
            ascent: (cap - mid) as f64,
            descent: (unpx(desc) + mid) as f64,
        }
    }
}

/// 畫一個 common-chart 的 Prim。座標除以 `pr`：K 線的是 bitmap 像素（乘過 pixel ratio），
/// 靜態圖的是 CSS 像素（`pr` 給 1）；再乘 `zoom` 成 GPUI 的邏輯像素
pub fn paint_prim(
    base: &Font,
    pr: f64,
    zoom: f32,
    p: &Prim,
    o: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let px = |v: f32| gpui_kit::px(v * zoom);
    let at = |x: f64, y: f64| o + point(px((x / pr) as f32), px((y / pr) as f32));
    match p {
        Prim::Rect {
            x,
            y,
            w,
            h,
            color: c,
        } => {
            let s = size(px((w / pr) as f32), px((h / pr) as f32));
            window.paint_quad(fill(Bounds::new(at(*x, *y), s), color(c)));
        }
        // 每幀整張重畫，不用清
        Prim::Clear { .. } => {}
        Prim::Stroke {
            path,
            color: c,
            width,
            dash,
            ..
        } => {
            let mut pb = PathBuilder::stroke(px((width / pr) as f32));
            if !dash.is_empty() {
                let d: Vec<Pixels> = dash.iter().map(|v| px((v / pr) as f32)).collect();
                pb = pb.dash_array(&d);
            }
            build(&mut pb, path, &at);
            if let Ok(path) = pb.build() {
                window.paint_path(path, color(c));
            }
        }
        Prim::Fill { path, color: c } => {
            let mut pb = PathBuilder::fill();
            build(&mut pb, path, &at);
            pb.close();
            if let Ok(path) = pb.build() {
                window.paint_path(path, color(c));
            }
        }
        // 面積圖、基線圖（common-chart 加的）
        Prim::FillGradient { path, gradient } => {
            let mut pb = PathBuilder::fill();
            build(&mut pb, path, &at);
            pb.close();
            if let Ok(built) = pb.build() {
                paint_gradient(window, built, y_range(path, 0.), gradient, &at);
            }
        }
        Prim::StrokeGradient {
            path,
            gradient,
            width,
            dash,
            ..
        } => {
            let mut pb = PathBuilder::stroke(px((width / pr) as f32));
            if !dash.is_empty() {
                let d: Vec<Pixels> = dash.iter().map(|v| px((v / pr) as f32)).collect();
                pb = pb.dash_array(&d);
            }
            build(&mut pb, path, &at);
            if let Ok(built) = pb.build() {
                paint_gradient(window, built, y_range(path, width / 2.), gradient, &at);
            }
        }
        Prim::Text {
            text,
            x,
            y,
            font,
            color: c,
            align,
            baseline,
        }
        // shortcut: GPUI 的 paint_glyph 把字形的轉換寫死成不轉，旋轉的字照水平畫在 (x, y)；
        // 要真的轉得改 GPUI（或自己把字形描成路徑），有直排字再做
        | Prim::TextRot {
            text,
            x,
            y,
            font,
            color: c,
            align,
            baseline,
            ..
        } => paint_text(
            base,
            text,
            at(*x, *y),
            font,
            color(c),
            *align,
            *baseline,
            false,
            zoom,
            window,
            cx,
        ),
    }
}

/// 畫一行字：`at` 是對齊點（GPUI 座標）；`top` 時 `at` 是行的上緣，不看 baseline
#[allow(clippy::too_many_arguments)]
pub fn paint_text(
    base: &Font,
    s: &str,
    at: Point<Pixels>,
    css: &str,
    c: Hsla,
    align: TextAlign,
    baseline: TextBaseline,
    top: bool,
    zoom: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let (font, sz) = font_of(base, css, zoom);
    let line =
        window
            .text_system()
            .shape_line(s.to_string().into(), sz, &[run(s.len(), font, c)], None);
    let (a, d) = (line.ascent, line.descent);
    let dx = match align {
        TextAlign::Right => -line.width,
        TextAlign::Center => -line.width / 2.,
        _ => gpui_kit::px(0.),
    };
    // paint 的 origin 是行的上緣，行高 a+d 時基線在 origin.y + a
    let dy = match (top, baseline) {
        (true, _) => gpui_kit::px(0.),
        (_, TextBaseline::Middle) => -(a + d) / 2.,
        (_, TextBaseline::Alphabetic) => -a,
        (_, TextBaseline::Bottom) => -(a + d),
    };
    let _ = line.paint(
        at + point(dx, dy),
        a + d,
        gpui_kit::TextAlign::Left,
        None,
        window,
        cx,
    );
}

/// 表格小走勢這種一直重畫、資料很少變的線（`stroke_path`）。gpui 的路徑描好就不能平移，
/// 所以記住上次描在哪：位置沒變直接用，不用每次畫都重新描
pub struct Stroked {
    line: Prim,
    zoom: f32,
    built: RefCell<Option<(Point<Pixels>, gpui_kit::Path)>>,
}

/// common-chart 的線（`Prim::Stroke`，CSS 像素）收起來給 `paint_stroked` 畫
pub fn stroke_path(p: &Prim, zoom: f32) -> Option<Stroked> {
    matches!(p, Prim::Stroke { .. }).then(|| Stroked {
        line: p.clone(),
        zoom,
        built: RefCell::new(None),
    })
}

/// 畫 `stroke_path` 收起來的線，左上角放在 `o`
pub fn paint_stroked(s: &Stroked, o: Point<Pixels>, window: &mut Window) {
    let Prim::Stroke {
        path,
        color: c,
        width,
        dash,
        ..
    } = &s.line
    else {
        return;
    };
    let mut built = s.built.borrow_mut();
    if built.as_ref().is_none_or(|(at, _)| *at != o) {
        let px = |v: f32| gpui_kit::px(v * s.zoom);
        let mut pb = PathBuilder::stroke(px(*width as f32));
        if !dash.is_empty() {
            let d: Vec<Pixels> = dash.iter().map(|v| px(*v as f32)).collect();
            pb = pb.dash_array(&d);
        }
        build(&mut pb, path, &|x, y| o + point(px(x as f32), px(y as f32)));
        *built = pb.build().ok().map(|p| (o, p));
    }
    if let Some((_, p)) = built.as_ref() {
        window.paint_path(p.clone(), color(c));
    }
}

/// 路徑指令的上下緣（Prim 座標），上下各加 `pad`：漸層的位置照這個範圍換算（gpui 的路徑不給讀外框）。
/// 描邊的尖角可能比 `pad` 再凸一點，只差在漸層顏色偏幾個像素
fn y_range(ops: &[PathOp], pad: f64) -> (f64, f64) {
    let (lo, hi) = ops
        .iter()
        .filter_map(|op| match *op {
            PathOp::MoveTo(_, y) | PathOp::LineTo(_, y) => Some((y, y)),
            PathOp::RoundRect(_, y, _, h, _) => Some((y, y + h)),
            PathOp::ArcTo(_, y1, _, y2, _) => Some((y1.min(y2), y1.max(y2))),
            PathOp::Arc(_, y, r, ..) => Some((y - r, y + r)),
            PathOp::Ellipse(_, y, rx, ry, ..) => Some((y - rx.max(ry), y + rx.max(ry))),
            PathOp::Close => None,
        })
        .fold((f64::MAX, f64::MIN), |(a, b), (lo, hi)| {
            (a.min(lo), b.max(hi))
        });
    (lo - pad, hi + pad)
}

/// canvas 的垂直漸層 → GPUI。GPUI 的漸層只有兩個 stop、位置照路徑外框算，所以每兩個相鄰的 stop
/// 一段：用 content mask 夾住那段的 y（頭尾兩段往外延伸），再把那段頭尾換成外框的比例來畫。
/// 基線圖在基線那裡兩個 stop 同位置（硬切換），那段高 0 就跳過
fn paint_gradient(
    window: &mut Window,
    path: gpui_kit::Path,
    (lo, hi): (f64, f64),
    g: &Gradient,
    at: &dyn Fn(f64, f64) -> Point<Pixels>,
) {
    let (b0, b1) = (at(0., lo).y, at(0., hi).y);
    let y = |o: f64| at(0., g.top + o * (g.bottom - g.top)).y;
    let pct = |y: Pixels| if b1 > b0 { (y - b0) / (b1 - b0) } else { 0. };
    let n = g.stops.len();
    for (i, w) in g.stops.windows(2).enumerate() {
        let ((o0, c0), (o1, c1)) = (&w[0], &w[1]);
        let (ya, yb) = (y(*o0), y(*o1));
        if yb <= ya {
            continue;
        }
        let far = gpui_kit::px(1e6);
        let top = if i == 0 { -far } else { ya };
        let bottom = if i + 2 == n { far } else { yb };
        let mask = ContentMask {
            bounds: Bounds::from_corners(point(-far, top), point(far, bottom)),
        };
        let bg = linear_gradient(
            180.,
            linear_color_stop(color(c0), pct(ya)),
            linear_color_stop(color(c1), pct(yb)),
        );
        let p = path.clone();
        window.with_content_mask(Some(mask), |w| w.paint_path(p, bg));
    }
}

/// PathOp → GPUI 路徑。canvas 的 arcTo／arc 換成折線或 SVG 弧。
fn build(pb: &mut PathBuilder, ops: &[PathOp], at: &dyn Fn(f64, f64) -> Point<Pixels>) {
    let mut cur = (0., 0.);
    // closePath 回到這段子路徑的起點
    let mut start = (0., 0.);
    let mut spare = ARC_SPARE;
    for op in ops {
        match *op {
            PathOp::MoveTo(x, y) => {
                pb.move_to(at(x, y));
                cur = (x, y);
                start = cur;
            }
            PathOp::Close => {
                pb.close();
                cur = start;
            }
            PathOp::LineTo(x, y) => {
                pb.line_to(at(x, y));
                cur = (x, y);
            }
            PathOp::RoundRect(x, y, w, h, [tl, tr, br, bl]) => {
                let corner = |pb: &mut PathBuilder, r: f64, to: (f64, f64)| {
                    if r > 0. {
                        let rr = at(r, r) - at(0., 0.);
                        pb.arc_to(rr, gpui_kit::px(0.), false, true, at(to.0, to.1));
                    } else {
                        pb.line_to(at(to.0, to.1));
                    }
                };
                pb.move_to(at(x + tl, y));
                pb.line_to(at(x + w - tr, y));
                corner(pb, tr, (x + w, y + tr));
                pb.line_to(at(x + w, y + h - br));
                corner(pb, br, (x + w - br, y + h));
                pb.line_to(at(x + bl, y + h));
                corner(pb, bl, (x, y + h - bl));
                pb.line_to(at(x, y + tl));
                corner(pb, tl, (x + tl, y));
                cur = (x + tl, y);
            }
            // shortcut: 只照直角轉角算切點（common-chart 只用在時間標籤的圓角），要任意角度再補 r/tan(θ/2)
            PathOp::ArcTo(x1, y1, x2, y2, r) => {
                let unit = |dx: f64, dy: f64| {
                    let n = dx.hypot(dy).max(1e-9);
                    (dx / n, dy / n)
                };
                let (ax, ay) = unit(cur.0 - x1, cur.1 - y1);
                let (bx, by) = unit(x2 - x1, y2 - y1);
                let t1 = (x1 + ax * r, y1 + ay * r);
                let t2 = (x1 + bx * r, y1 + by * r);
                // y 朝下：外積 > 0 是順時針
                let sweep = (x1 - cur.0) * (y2 - y1) - (y1 - cur.1) * (x2 - x1) > 0.;
                pb.line_to(at(t1.0, t1.1));
                let rr = at(r, r) - at(0., 0.);
                pb.arc_to(rr, gpui_kit::px(0.), false, sweep, at(t2.0, t2.1));
                cur = t2;
            }
            PathOp::Arc(cx, cy, r, a0, a1, ccw) => {
                // 折線近似
                let span = if ccw { a0 - a1 } else { a1 - a0 };
                let n = pieces(span, r, 24., &mut spare);
                for k in 0..=n {
                    let a = a0 + (a1 - a0) * k as f64 / n as f64;
                    let p = (cx + r * a.cos(), cy + r * a.sin());
                    pb.line_to(at(p.0, p.1));
                    cur = p;
                }
            }
            PathOp::Ellipse(cx, cy, rx, ry, rot, a0, a1, ccw) => {
                // 跟 Arc 一樣折線近似，再轉 rot（網站只用 rot 0、0..2π）
                let span = if ccw { a0 - a1 } else { a1 - a0 };
                let n = pieces(span, rx.max(ry), 48., &mut spare);
                let (sr, cr) = rot.sin_cos();
                for k in 0..=n {
                    let a = a0 + (a1 - a0) * k as f64 / n as f64;
                    let (ex, ey) = (rx * a.cos(), ry * a.sin());
                    let p = (cx + ex * cr - ey * sr, cy + ex * sr + ey * cr);
                    pb.line_to(at(p.0, p.1));
                    cur = p;
                }
            }
        }
    }
}

/// 一條弧最多幾段：半徑和角度可能來自使用者的檔案，再大也不能卡住畫面
const ARC_MOST: usize = 180;
/// 一條路徑裡的弧，合起來最多比原本的段數多幾段；用完就照原本的段數畫
const ARC_SPARE: usize = 4096;

/// 弧線用幾段直線畫：一圈至少 `least` 段，圓越大切越細，直線離真的圓不超過 0.1 點
/// （半徑 650 點以上受 `ARC_MOST` 限制）。多切的從 `spare` 扣
fn pieces(span: f64, r: f64, least: f64, spare: &mut usize) -> usize {
    // 先轉整數：NaN 變 0、無限大變最大，都夾得住
    let limit = |n: f64| (n.ceil() as usize).clamp(1, ARC_MOST);
    let fine = 2. * (1. - 0.1 / r.abs().max(0.1)).acos();
    let base = limit(span.abs() / std::f64::consts::TAU * least);
    let more = limit(span.abs() / fine).saturating_sub(base);
    if more > *spare {
        return base;
    }
    *spare -= more;
    base + more
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：不看半徑、固定段數 → 紅
    #[test]
    fn big_circles_stay_round() {
        let tau = std::f64::consts::TAU;
        let count = |span: f64, r: f64, least: f64| pieces(span, r, least, &mut ARC_SPARE.clone());
        for (r, most) in [
            (0., 0.1),
            (0.05, 0.1),
            (3.5, 0.1),
            (11., 0.1),
            (150., 0.1),
            (600., 0.1),
            (2000., 0.35),
        ] {
            let n = count(tau, r, 24.);
            let off = r * (1. - (tau / n as f64 / 2.).cos());
            assert!(
                n >= 24 && off < most + 1e-9,
                "半徑 {r} 切 {n} 段，離圓 {off}"
            );
        }
        // 小點不多花，橢圓照舊至少 48
        assert_eq!(count(tau, 3.5, 24.), 24);
        assert_eq!(count(-tau / 4., 3.5, 24.), 6);
        assert_eq!(count(tau, 3.5, 48.), 48);
    }

    // mutation：拿掉 ARC_MOST、不扣 spare、扣完還照細的畫 → 紅
    #[test]
    fn arcs_from_files_cannot_flood() {
        let tau = std::f64::consts::TAU;
        for (span, r) in [
            (tau, 1e12),
            (tau, f64::INFINITY),
            (1e15, 5.),
            (f64::INFINITY, 5.),
        ] {
            assert_eq!(
                pieces(span, r, 24., &mut ARC_SPARE.clone()),
                180,
                "{span} {r}"
            );
        }
        assert_eq!(pieces(f64::NAN, f64::NAN, 24., &mut 0), 1);
        let mut spare = ARC_SPARE;
        let all: usize = (0..10_000).map(|_| pieces(tau, 1e6, 24., &mut spare)).sum();
        assert!(all <= 10_000 * 24 + ARC_SPARE, "{all}");
        assert_eq!(pieces(tau, 1e6, 24., &mut spare), 24);
    }

    #[test]
    fn css_colors() {
        let c = color("rgba(255, 0, 0, 0.5)").to_rgb();
        assert_eq!((c.r, c.g, c.b, c.a), (1., 0., 0., 0.5));
        assert_eq!(color("bogus").a, 0.);
    }

    #[test]
    fn gradient_range_covers_path_and_stroke() {
        let ops = [
            PathOp::MoveTo(0., 30.),
            PathOp::LineTo(5., 10.),
            PathOp::LineTo(9., 40.),
            PathOp::Close,
        ];
        assert_eq!(y_range(&ops, 0.), (10., 40.));
        assert_eq!(y_range(&ops, 1.5), (8.5, 41.5));
    }

    #[test]
    fn font_strings_scale_with_zoom() {
        let base = gpui_kit::font("Helvetica");
        let (f, sz) = font_of(&base, "bold 12px Helvetica", 1.2);
        assert_eq!(f.weight, FontWeight::BOLD);
        assert!((f32::from(sz) - 14.4).abs() < 1e-4);
        let (f, sz) = font_of(&base, "600 10px 'JetBrains Mono', monospace", 1.);
        assert_eq!((f.weight, f.family.as_ref()), (FontWeight::SEMIBOLD, MONO));
        assert_eq!(f32::from(sz), 10.);
        assert_eq!(f32::from(font_of(&base, "x", 1.).1), 12.);
    }
}
