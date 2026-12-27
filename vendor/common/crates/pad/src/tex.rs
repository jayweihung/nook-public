//! LaTeX 排版：唯一的入口是 [`typeset`]（長度、`\mathchoice`、大堆疊、當掉接得住都在裡面）。
//! 手寫板用 [`outline`] 拿線條；Nook 的 Wiki 公式拿排好的清單自己畫 SVG。
use std::fmt;

use ratex_types::display_item::{DisplayItem, DisplayList};
use ratex_types::math_style::MathStyle;
use ratex_types::path_command::PathCommand;

/// 一條最長幾個 byte
pub const MAX_TEX: usize = 4096;
const STACK: usize = 16 << 20;

/// 排一條，排好的清單交給 `f`。排不出來、套件 panic 回 None
pub fn typeset<T: Send>(
    tex: &str,
    block: bool,
    f: impl FnOnce(&DisplayList) -> Option<T> + Send,
) -> Option<T> {
    // \mathchoice 一層排四次，疊幾層就跑不完；wiki 沒在用
    if tex.len() > MAX_TEX || tex.contains("\\mathchoice") {
        return None;
    }
    // 套件最多收 32 層，背景執行緒 512 KB 的堆疊（macOS）放不下，另開一條大的
    std::thread::scope(|s| {
        let t = std::thread::Builder::new().stack_size(STACK);
        t.spawn_scoped(s, || {
            let nodes = ratex_parser::parser::parse(tex).ok()?;
            let opts = ratex_layout::LayoutOptions {
                style: if block {
                    MathStyle::Display
                } else {
                    MathStyle::Text
                },
                ..Default::default()
            };
            let list = ratex_layout::to_display_list(&ratex_layout::layout(&nodes, &opts));
            let ok = |n: f64| n.is_finite() && (0.0..1000.0).contains(&n);
            let fits = ok(list.width) && ok(list.height) && ok(list.depth) && list.width > 0.0;
            fits.then(|| f(&list))?
        })
        .ok()?
        .join()
        .ok()?
    })
}

/// KaTeX 的字型
pub fn face(font: &str) -> Option<ttf_parser::Face<'static>> {
    match ratex_katex_fonts::ttf_bytes(&format!("KaTeX_{font}.ttf"))? {
        std::borrow::Cow::Borrowed(b) => ttf_parser::Face::parse(b, 0).ok(),
        std::borrow::Cow::Owned(_) => None,
    }
}

/// 線條的一步。座標單位是數學字的大小（em），原點在基線左端、y 朝下
#[derive(Clone, Copy, PartialEq)]
pub enum Seg {
    Move(f64, f64),
    Line(f64, f64),
    Quad(f64, f64, f64, f64),
    Cubic(f64, f64, f64, f64, f64, f64),
    Close,
}

#[derive(Clone, PartialEq)]
pub enum Shape {
    Fill(Vec<Seg>),
    Stroke(Vec<Seg>, f64),
}

#[derive(Clone, PartialEq)]
pub struct Drawn {
    pub width: f64,
    /// 基線以上、以下（em）
    pub up: f64,
    pub down: f64,
    pub shapes: Vec<Shape>,
}

/// 寫的是什麼不印出來（當機回報、錯誤訊息裡不帶到）
impl fmt::Debug for Drawn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Drawn({} shapes)", self.shapes.len())
    }
}

/// 排成線條。排不出來、有 KaTeX 字型沒有的字（中文）回 None
pub fn outline(tex: &str) -> Option<Drawn> {
    typeset(tex, true, shapes)
}

fn shapes(list: &DisplayList) -> Option<Drawn> {
    let mut out = Vec::new();
    let px = |x: f64, y: f64| (x, y - list.height);
    let rect = |x: f64, y: f64, w: f64, h: f64| {
        Shape::Fill(vec![
            Seg::Move(x, y),
            Seg::Line(x + w, y),
            Seg::Line(x + w, y + h),
            Seg::Line(x, y + h),
            Seg::Close,
        ])
    };
    for item in &list.items {
        match item {
            DisplayItem::GlyphPath {
                x,
                y,
                scale,
                font,
                char_code,
                ..
            } => {
                let (x, y) = px(*x, *y);
                let ch = ratex_font::FontId::parse(font).map_or_else(
                    || char::from_u32(*char_code),
                    |id| Some(ratex_font::katex_ttf_glyph_char(id, *char_code)),
                )?;
                let f = face(font)?;
                let g = f.glyph_index(ch)?;
                let s = scale / f64::from(f.units_per_em());
                let mut d = Glyph {
                    segs: Vec::new(),
                    x,
                    y,
                    s,
                };
                if f.outline_glyph(g, &mut d).is_some() {
                    out.push(Shape::Fill(d.segs));
                }
            }
            DisplayItem::Line {
                x,
                y,
                width,
                thickness,
                dashed,
                ..
            } => {
                let (x, y) = px(*x, *y);
                let t = thickness.max(0.04);
                // 虛線拆成一小段一小段
                let step = if *dashed { t * 6.0 } else { *width };
                let n = (width / step).ceil().clamp(1.0, 500.0) as usize;
                for i in 0..n {
                    let from = x + i as f64 * step;
                    let len = if *dashed { t * 3.0 } else { step };
                    let len = len.min(x + width - from);
                    out.push(rect(from, y - t / 2.0, len, t));
                }
            }
            DisplayItem::Rect {
                x,
                y,
                width,
                height,
                ..
            } => {
                let (x, y) = px(*x, *y);
                out.push(rect(x, y, *width, *height));
            }
            DisplayItem::Path {
                x,
                y,
                commands,
                fill,
                ..
            } => {
                let (x, y) = px(*x, *y);
                let mut parts: Vec<Vec<Seg>> = Vec::new();
                for c in commands {
                    if parts.is_empty() || (*fill && matches!(c, PathCommand::MoveTo { .. })) {
                        parts.push(Vec::new());
                    }
                    parts.last_mut()?.push(match *c {
                        PathCommand::MoveTo { x: a, y: b } => Seg::Move(x + a, y + b),
                        PathCommand::LineTo { x: a, y: b } => Seg::Line(x + a, y + b),
                        PathCommand::QuadTo { x1, y1, x: a, y: b } => {
                            Seg::Quad(x + x1, y + y1, x + a, y + b)
                        }
                        PathCommand::CubicTo {
                            x1,
                            y1,
                            x2,
                            y2,
                            x: a,
                            y: b,
                        } => Seg::Cubic(x + x1, y + y1, x + x2, y + y2, x + a, y + b),
                        PathCommand::Close => Seg::Close,
                    });
                }
                out.extend(parts.into_iter().map(|p| {
                    if *fill {
                        Shape::Fill(p)
                    } else {
                        Shape::Stroke(p, 0.04)
                    }
                }));
            }
        }
    }
    Some(Drawn {
        width: list.width,
        up: list.height,
        down: list.depth,
        shapes: out,
    })
}

/// 字形線條搬到式子裡的位置（字型的 y 朝上）
struct Glyph {
    segs: Vec<Seg>,
    x: f64,
    y: f64,
    s: f64,
}

impl Glyph {
    fn at(&self, x: f32, y: f32) -> (f64, f64) {
        (
            self.x + f64::from(x) * self.s,
            self.y - f64::from(y) * self.s,
        )
    }
}

impl ttf_parser::OutlineBuilder for Glyph {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.segs.push(Seg::Move(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.segs.push(Seg::Line(x, y));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let ((a, b), (x, y)) = (self.at(x1, y1), self.at(x, y));
        self.segs.push(Seg::Quad(a, b, x, y));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let ((a, b), (c, d), (x, y)) = (self.at(x1, y1), self.at(x2, y2), self.at(x, y));
        self.segs.push(Seg::Cubic(a, b, c, d, x, y));
    }
    fn close(&mut self) {
        self.segs.push(Seg::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 這兩種拿掉檢查就排得出來
    #[test]
    fn 太長和_mathchoice_不收() {
        assert!(outline(&format!("x{}", " ".repeat(MAX_TEX - 1))).is_some());
        assert!(outline(&format!("x{}", " ".repeat(MAX_TEX))).is_none());
        assert!(outline(r"\mathchoice{x}{x}{x}{x}").is_none());
    }

    #[test]
    fn 疊很多層的不會當掉() {
        for tex in [
            "{".repeat(4000),
            r"\sqrt".repeat(800),
            "x^{".repeat(1000) + &"}".repeat(1000),
            r"\frac{".repeat(400) + "1" + &"}{2}".repeat(400),
            r"\left(".repeat(300) + &r"\right)".repeat(300),
            r"\def\a{\a\a}\a".into(),
            r"\mathchoice{x}{x}{x}{x}".into(),
            "x".repeat(MAX_TEX + 1),
        ] {
            // 背景執行緒的堆疊只有 512 KB（macOS）
            let t = std::time::Instant::now();
            std::thread::Builder::new()
                .stack_size(512 * 1024)
                .spawn(move || outline(&tex))
                .unwrap()
                .join()
                .unwrap();
            assert!(t.elapsed().as_secs() < 5);
        }
    }
}
