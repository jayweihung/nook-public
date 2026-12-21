//! 圖形（`Prim`）編成一個 byte[]，Android 那邊照順序讀（qt-app 的 `android/draw` 模組：FrameReader.java 讀、
//! CanvasPainter 畫在 Canvas）。qt-app（qt-jni）和 Nook 共用（#311）；K 線整格、十字線層怎麼組在 qt-jni 的 wire.rs。
//!
//! 全部 little-endian；座標、寬度都是 bitmap 像素（f32），顏色是 ARGB（u32，解析不了的是 0＝透明）。
//!
//! ```text
//! frame   = layout:f32×5（pane_w pane_h price_axis_w time_axis_h left_axis_w，CSS 像素；render_cursor 全 0）
//!           layers:u8  { layer_id:u8  count:u32  prim×count }
//! layer_id: 0 pane 1 price_axis 2 time_axis 3 pane_top 4 price_axis_top 5 time_axis_top
//!           6 left_axis 7 left_axis_top 8 overlay（各層座標從該層左上角起算，見 common_chart::chart::Frame）
//! prim    = 1 Rect   x y w h color
//!           2 Clear  x y w h
//!           3 Stroke path color width:f32 dash cap:u8（0 butt 1 round 2 square）
//!           4 Fill   path color
//!           5 FillGradient   path gradient
//!           6 StrokeGradient path gradient width:f32 dash cap:u8
//!           7 Text   text:str x y size:f32（已乘 pixel ratio） weight:u16 mono:u8 color align:u8 baseline:u8
//!             align 0 start 1 left 2 right 3 center；baseline 0 alphabetic 1 middle 2 bottom
//!           8 TextRot  同 7，最後多 rot:f32（度，順時針，繞 x y）
//! path    = count:u32 { op:u8 … }
//!           1 moveTo x y  2 lineTo x y  3 roundRect x y w h r0 r1 r2 r3  4 arcTo x1 y1 x2 y2 r
//!           5 arc x y r start end ccw:u8  6 close  7 ellipse cx cy rx ry rot start end ccw:u8
//! dash    = count:u8 f32×count
//! gradient= top:f32 bottom:f32 count:u8 { pos:f32 color }
//! str     = len:u32 utf8
//! stack   = count:u8 { top:f32（CSS 像素，pane 上緣） len:u32 frame }   主圖＋副圖（render／renderCursor 都是這個）
//! ```
use crate::helpers::color::parse_color;
use crate::render::{Gradient, LineCap, PathOp, Prim, TextAlign, TextBaseline};

/// 靜態圖：一個 pane 的 stack，圖在 pane 層、提示框在 overlay 層（prim 是 CSS 像素），Kotlin 照 K 線那套讀
pub fn figure(
    pane: &[Prim],
    overlay: &[Prim],
    width: f64,
    height: f64,
    pixel_ratio: f64,
) -> Vec<u8> {
    // 靜態圖畫在 CSS 像素，K 線的 prim 已是裝置像素（Kotlin 照原座標畫）：這裡乘回 pixel ratio
    let (pane, overlay) = (scaled(pane, pixel_ratio), scaled(overlay, pixel_ratio));
    let layers = [(0, pane.as_slice()), (8, overlay.as_slice())].into_iter();
    let f = encode([width, height, 0.0, 0.0, 0.0], layers, pixel_ratio);
    panes(std::iter::once((0.0, f)))
}

/// CSS 像素的 prim 換成裝置像素：座標、寬高、線寬、虛線、半徑乘 `k`（字級在 encode 乘）
pub fn scaled(prims: &[Prim], k: f64) -> Vec<Prim> {
    let path = |p: &[PathOp]| -> Vec<PathOp> {
        p.iter()
            .map(|op| match *op {
                PathOp::MoveTo(x, y) => PathOp::MoveTo(x * k, y * k),
                PathOp::LineTo(x, y) => PathOp::LineTo(x * k, y * k),
                PathOp::RoundRect(x, y, w, h, r) => {
                    PathOp::RoundRect(x * k, y * k, w * k, h * k, r.map(|v| v * k))
                }
                PathOp::ArcTo(a, b, c, d, r) => PathOp::ArcTo(a * k, b * k, c * k, d * k, r * k),
                PathOp::Arc(x, y, r, s, e, ccw) => PathOp::Arc(x * k, y * k, r * k, s, e, ccw),
                PathOp::Close => PathOp::Close,
                PathOp::Ellipse(x, y, rx, ry, rot, s, e, ccw) => {
                    PathOp::Ellipse(x * k, y * k, rx * k, ry * k, rot, s, e, ccw)
                }
            })
            .collect()
    };
    let dash = |d: &[f64]| d.iter().map(|v| v * k).collect::<Vec<_>>();
    let grad = |g: &Gradient| Gradient {
        top: g.top * k,
        bottom: g.bottom * k,
        stops: g.stops.clone(),
    };
    prims
        .iter()
        .map(|p| match p {
            Prim::Rect { x, y, w, h, color } => Prim::Rect {
                x: x * k,
                y: y * k,
                w: w * k,
                h: h * k,
                color: color.clone(),
            },
            Prim::Clear { x, y, w, h } => Prim::Clear {
                x: x * k,
                y: y * k,
                w: w * k,
                h: h * k,
            },
            Prim::Stroke {
                path: p,
                color,
                width,
                dash: d,
                cap,
            } => Prim::Stroke {
                path: path(p),
                color: color.clone(),
                width: width * k,
                dash: dash(d),
                cap: *cap,
            },
            Prim::Fill { path: p, color } => Prim::Fill {
                path: path(p),
                color: color.clone(),
            },
            Prim::FillGradient { path: p, gradient } => Prim::FillGradient {
                path: path(p),
                gradient: grad(gradient),
            },
            Prim::StrokeGradient {
                path: p,
                gradient,
                width,
                dash: d,
                cap,
            } => Prim::StrokeGradient {
                path: path(p),
                gradient: grad(gradient),
                width: width * k,
                dash: dash(d),
                cap: *cap,
            },
            Prim::Text {
                text,
                x,
                y,
                font,
                color,
                align,
                baseline,
            } => Prim::Text {
                text: text.clone(),
                x: x * k,
                y: y * k,
                font: font.clone(),
                color: color.clone(),
                align: *align,
                baseline: *baseline,
            },
            Prim::TextRot {
                text,
                x,
                y,
                font,
                color,
                align,
                baseline,
                rot,
            } => Prim::TextRot {
                text: text.clone(),
                x: x * k,
                y: y * k,
                font: font.clone(),
                color: color.clone(),
                align: *align,
                baseline: *baseline,
                rot: *rot,
            },
        })
        .collect()
}

/// stack：每個 pane 的 frame 前面加上緣（CSS 像素）和長度
pub fn panes(v: impl ExactSizeIterator<Item = (f64, Vec<u8>)>) -> Vec<u8> {
    let mut w = W(Vec::new());
    w.u8(v.len() as u8);
    for (top, b) in v {
        w.f(top);
        w.u32(b.len() as u32);
        w.0.extend_from_slice(&b);
    }
    w.0
}

/// 一個 frame：layout 5 個數，接著每層 id、prim 數、prim；`pr` 是 pixel ratio（字級乘它，座標照原值）
pub fn encode<'a>(
    layout: [f64; 5],
    layers: impl ExactSizeIterator<Item = (usize, &'a [Prim])>,
    pr: f64,
) -> Vec<u8> {
    let mut w = W(Vec::with_capacity(16 * 1024));
    layout.iter().for_each(|&v| w.f(v));
    w.u8(layers.len() as u8);
    for (id, prims) in layers {
        w.u8(id as u8);
        w.u32(prims.len() as u32);
        prims.iter().for_each(|p| w.prim(p, pr));
    }
    w.0
}

struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f(&mut self, v: f64) {
        self.0.extend_from_slice(&(v as f32).to_le_bytes());
    }
    fn fs(&mut self, v: &[f64]) {
        v.iter().for_each(|&x| self.f(x));
    }
    fn color(&mut self, c: &str) {
        let argb = parse_color(c).map_or(0, |[r, g, b, a]| {
            let ch = |v: f64| v.round().clamp(0.0, 255.0) as u32;
            ch(a * 255.0) << 24 | ch(r) << 16 | ch(g) << 8 | ch(b)
        });
        self.u32(argb);
    }
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.0.extend_from_slice(s.as_bytes());
    }
    fn dash(&mut self, d: &[f64]) {
        self.u8(d.len() as u8);
        self.fs(d);
    }
    fn cap(&mut self, c: LineCap) {
        self.u8(match c {
            LineCap::Butt => 0,
            LineCap::Round => 1,
            LineCap::Square => 2,
        });
    }
    fn gradient(&mut self, g: &Gradient) {
        self.fs(&[g.top, g.bottom]);
        self.u8(g.stops.len() as u8);
        for (pos, c) in &g.stops {
            self.f(*pos);
            self.color(c);
        }
    }
    fn path(&mut self, ops: &[PathOp]) {
        self.u32(ops.len() as u32);
        for op in ops {
            match *op {
                PathOp::MoveTo(x, y) => {
                    self.u8(1);
                    self.fs(&[x, y]);
                }
                PathOp::LineTo(x, y) => {
                    self.u8(2);
                    self.fs(&[x, y]);
                }
                PathOp::RoundRect(x, y, w, h, r) => {
                    self.u8(3);
                    self.fs(&[x, y, w, h]);
                    self.fs(&r);
                }
                PathOp::ArcTo(x1, y1, x2, y2, r) => {
                    self.u8(4);
                    self.fs(&[x1, y1, x2, y2, r]);
                }
                PathOp::Arc(x, y, r, s, e, ccw) => {
                    self.u8(5);
                    self.fs(&[x, y, r, s, e]);
                    self.u8(ccw as u8);
                }
                PathOp::Close => self.u8(6),
                PathOp::Ellipse(cx, cy, rx, ry, rot, s, e, ccw) => {
                    self.u8(7);
                    self.fs(&[cx, cy, rx, ry, rot, s, e]);
                    self.u8(ccw as u8);
                }
            }
        }
    }
    fn prim(&mut self, p: &Prim, pr: f64) {
        match p {
            Prim::Rect { x, y, w, h, color } => {
                self.u8(1);
                self.fs(&[*x, *y, *w, *h]);
                self.color(color);
            }
            Prim::Clear { x, y, w, h } => {
                self.u8(2);
                self.fs(&[*x, *y, *w, *h]);
            }
            Prim::Stroke {
                path,
                color,
                width,
                dash,
                cap,
            } => {
                self.u8(3);
                self.path(path);
                self.color(color);
                self.f(*width);
                self.dash(dash);
                self.cap(*cap);
            }
            Prim::Fill { path, color } => {
                self.u8(4);
                self.path(path);
                self.color(color);
            }
            Prim::FillGradient { path, gradient } => {
                self.u8(5);
                self.path(path);
                self.gradient(gradient);
            }
            Prim::StrokeGradient {
                path,
                gradient,
                width,
                dash,
                cap,
            } => {
                self.u8(6);
                self.path(path);
                self.gradient(gradient);
                self.f(*width);
                self.dash(dash);
                self.cap(*cap);
            }
            Prim::Text {
                text,
                x,
                y,
                font,
                color,
                align,
                baseline,
            } => self.text(None, text, *x, *y, font, color, *align, *baseline, pr),
            Prim::TextRot {
                text,
                x,
                y,
                font,
                color,
                align,
                baseline,
                rot,
            } => self.text(Some(*rot), text, *x, *y, font, color, *align, *baseline, pr),
        }
    }

    /// 7 Text；有 `rot` 是 8（多一個 rot:f32 度）
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        rot: Option<f64>,
        text: &str,
        x: f64,
        y: f64,
        font: &str,
        color: &str,
        align: TextAlign,
        baseline: TextBaseline,
        pr: f64,
    ) {
        let (size, weight, mono) = font_parts(font);
        self.u8(if rot.is_some() { 8 } else { 7 });
        self.str(text);
        self.fs(&[x, y, size * pr]);
        self.0.extend_from_slice(&weight.to_le_bytes());
        self.u8(mono as u8);
        self.color(color);
        self.u8(match align {
            TextAlign::Start => 0,
            TextAlign::Left => 1,
            TextAlign::Right => 2,
            TextAlign::Center => 3,
        });
        self.u8(match baseline {
            TextBaseline::Alphabetic => 0,
            TextBaseline::Middle => 1,
            TextBaseline::Bottom => 2,
        });
        if let Some(r) = rot {
            self.fs(&[r]);
        }
    }
}

/// make_font 的 CSS 字串 → (CSS px 大小, 字重, 是否等寬)。等寬是價格軸膠囊（網站 JetBrains Mono）
pub fn font_parts(css: &str) -> (f64, u16, bool) {
    let size = css
        .split_whitespace()
        .find_map(|w| w.strip_suffix("px")?.parse().ok())
        .unwrap_or(12.0);
    let weight = if css.starts_with("bold") {
        700
    } else if css.starts_with("600") {
        600
    } else {
        400
    };
    (size, weight, css.contains("JetBrains Mono"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_wraps_each_pane_with_top_and_length() {
        let b = panes([(0.0, vec![1, 2, 3]), (210.0, vec![9])].into_iter());
        let mut want = vec![2u8];
        want.extend(0f32.to_le_bytes());
        want.extend(3u32.to_le_bytes());
        want.extend([1, 2, 3]);
        want.extend(210f32.to_le_bytes());
        want.extend(1u32.to_le_bytes());
        want.push(9);
        assert_eq!(b, want);
    }

    /// 靜態圖的 prim 是 CSS 像素，編出來要跟 K 線一樣是裝置像素（Fold 上 figure 只有 1/2.6 大的 bug）
    #[test]
    fn figure_scales_css_to_device_pixels() {
        let rect = Prim::Rect {
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
            color: "#000".into(),
        };
        let stroke = Prim::Stroke {
            path: vec![PathOp::RoundRect(1.0, 1.0, 2.0, 2.0, [1.0; 4])],
            color: "#000".into(),
            width: 1.0,
            dash: vec![2.0],
            cap: LineCap::Butt,
        };
        let got = scaled(&[rect, stroke], 2.0);
        assert_eq!(
            got[0],
            Prim::Rect {
                x: 2.0,
                y: 4.0,
                w: 6.0,
                h: 8.0,
                color: "#000".into()
            }
        );
        assert_eq!(
            got[1],
            Prim::Stroke {
                path: vec![PathOp::RoundRect(2.0, 2.0, 4.0, 4.0, [2.0; 4])],
                color: "#000".into(),
                width: 2.0,
                dash: vec![4.0],
                cap: LineCap::Butt,
            }
        );
        let one = Prim::Rect {
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
            color: "#000".into(),
        };
        let b = figure(&[one], &[], 10.0, 10.0, 2.0);
        // 1 個 pane：數量、top、長度、layout 5 個、層數、層 id、prim 數、prim 種類，接著 x
        let x = 1 + 4 + 4 + 20 + 1 + 1 + 4 + 1;
        assert_eq!(b[x..x + 4], 2f32.to_le_bytes());
    }

    #[test]
    fn font_strings() {
        assert_eq!(
            font_parts("12px -apple-system, sans-serif"),
            (12.0, 400, false)
        );
        assert_eq!(font_parts("bold 11px Roboto"), (11.0, 700, false));
        assert_eq!(
            font_parts("600 10.5px 'JetBrains Mono Variable', monospace"),
            (10.5, 600, true)
        );
    }

    #[test]
    fn layout_and_prims_bytes() {
        let prims = [
            Prim::Rect {
                x: 1.0,
                y: 2.0,
                w: 3.0,
                h: 4.0,
                color: "rgba(255, 0, 16, 0.5)".into(),
            },
            Prim::Stroke {
                path: vec![PathOp::MoveTo(0.0, 1.0), PathOp::Close],
                color: "#00ff00".into(),
                width: 2.0,
                dash: vec![4.0],
                cap: LineCap::Round,
            },
            Prim::Text {
                text: "價".into(),
                x: 5.0,
                y: 6.0,
                font: "bold 12px x".into(),
                color: "bogus".into(),
                align: TextAlign::Right,
                baseline: TextBaseline::Middle,
            },
        ];
        let got = encode(
            [10.0, 20.0, 0.0, 0.0, 0.0],
            [(3usize, &prims[..])].into_iter(),
            2.0,
        );
        let f = |v: f32| v.to_le_bytes();
        let mut want = Vec::new();
        for v in [10.0, 20.0, 0.0, 0.0, 0.0] {
            want.extend(f(v));
        }
        want.extend([1, 3, 3, 0, 0, 0]); // 1 層、id 3、3 個
        want.push(1);
        for v in [1.0, 2.0, 3.0, 4.0] {
            want.extend(f(v));
        }
        want.extend(0x80ff0010u32.to_le_bytes()); // a 0.5→128
        want.push(3);
        want.extend(2u32.to_le_bytes());
        want.push(1);
        want.extend(f(0.0));
        want.extend(f(1.0));
        want.push(6);
        want.extend(0xff00ff00u32.to_le_bytes());
        want.extend(f(2.0));
        want.push(1);
        want.extend(f(4.0));
        want.push(1); // round
        want.push(7);
        want.extend(3u32.to_le_bytes());
        want.extend("價".as_bytes());
        want.extend(f(5.0));
        want.extend(f(6.0));
        want.extend(f(24.0)); // 12px × 2
        want.extend(700u16.to_le_bytes());
        want.push(0);
        want.extend(0u32.to_le_bytes()); // 解析不了 → 透明
        want.extend([2, 1]);
        assert_eq!(got, want);
    }

    #[test]
    fn rotated_text_is_tag_8_with_trailing_degrees() {
        let t = |rot| Prim::TextRot {
            text: "a".into(),
            x: 1.0,
            y: 2.0,
            font: "12px x".into(),
            color: "#000000".into(),
            align: TextAlign::Left,
            baseline: TextBaseline::Alphabetic,
            rot,
        };
        let enc = |p: Prim| encode([0.0; 5], [(0usize, &[p][..])].into_iter(), 1.0);
        let plain = enc(Prim::Text {
            text: "a".into(),
            x: 1.0,
            y: 2.0,
            font: "12px x".into(),
            color: "#000000".into(),
            align: TextAlign::Left,
            baseline: TextBaseline::Alphabetic,
        });
        let a = enc(t(90.0));
        // layout 5×f32、layers:u8、layer id:u8、count:u32 之後第一個 prim 的 tag
        let tag = 20 + 1 + 1 + 4;
        assert_eq!((plain[tag], a[tag]), (7, 8));
        // 同一個字：8 比 7 只多結尾 4 個 byte（rot）
        assert_eq!(a.len(), plain.len() + 4);
        assert_eq!(a[tag + 1..a.len() - 4], plain[tag + 1..]);
        assert_eq!(a[a.len() - 4..], 90f32.to_le_bytes());
    }
}
