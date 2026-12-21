//! 算圖層的輸出：圖形清單（Prim）。畫圖層（GPUI 畫布、Kotlin Canvas）照順序畫出來就好。
//! 座標是 bitmap 像素（已乘 pixel ratio、已套 translate）。顏色是 lightweight-charts 選項裡的 CSS 字串。
//!
//! renderers 照 lightweight-charts 的 src/renderers 逐行搬：它們對 canvas 下指令，
//! 這裡用 `Canvas` 收集成 Prim，跟 tools/lwc-oracle/lib/normalize.ts 整理 canvas 呼叫的規則一樣。

pub mod axis_pills;
pub mod candlesticks;
pub mod drawings;
pub mod grid;
pub mod histogram;
pub mod horizontal_line;
pub mod line;
pub mod markers;
pub mod marks;
pub mod price_axis_view;
pub mod svg;
pub mod text;
pub mod trade_lines;
pub mod volume_profile;
pub mod wire;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathOp {
    MoveTo(f64, f64),
    LineTo(f64, f64),
    /// roundRect(x, y, w, h, [左上, 右上, 右下, 左下])
    RoundRect(f64, f64, f64, f64, [f64; 4]),
    /// arcTo(x1, y1, x2, y2, 半徑)
    ArcTo(f64, f64, f64, f64, f64),
    /// arc(x, y, 半徑, 起始角, 結束角, 逆時針)
    Arc(f64, f64, f64, f64, f64, bool),
    /// closePath
    Close,
    /// ellipse(cx, cy, rx, ry, 旋轉, 起始角, 結束角, 逆時針)
    Ellipse(f64, f64, f64, f64, f64, f64, f64, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineCap {
    #[default]
    Butt,
    Round,
    Square,
}

impl LineCap {
    pub fn as_str(&self) -> &'static str {
        match self {
            LineCap::Butt => "butt",
            LineCap::Round => "round",
            LineCap::Square => "square",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    /// 實心矩形（fillRect）
    Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        color: String,
    },
    /// 清成透明（clearRect，上層畫布每次重畫先清）
    Clear { x: f64, y: f64, w: f64, h: f64 },
    /// 線（stroke）：一串 MoveTo/LineTo
    Stroke {
        path: Vec<PathOp>,
        color: String,
        width: f64,
        dash: Vec<f64>,
        cap: LineCap,
    },
    /// 填滿路徑（fill）
    Fill { path: Vec<PathOp>, color: String },
    /// 用垂直漸層填滿路徑（面積圖、基線圖）
    FillGradient {
        path: Vec<PathOp>,
        gradient: Gradient,
    },
    /// 用垂直漸層描線（基線圖：基線上下兩色）
    StrokeGradient {
        path: Vec<PathOp>,
        gradient: Gradient,
        width: f64,
        dash: Vec<f64>,
        cap: LineCap,
    },
    /// 文字（fillText）。font 是 CSS font 字串（makeFont），align／baseline 同 canvas。
    Text {
        text: String,
        x: f64,
        y: f64,
        font: String,
        color: String,
        align: TextAlign,
        baseline: TextBaseline,
    },
    /// 轉過的文字：同 `Text`，再繞 (x, y) 順時針轉 `rot` 度（xschem 電路圖垂直放的字用）。
    /// 電腦版 GPUI 的字形畫不出旋轉，那裡照水平畫在 (x, y)；SVG、Android 照轉
    TextRot {
        text: String,
        x: f64,
        y: f64,
        font: String,
        color: String,
        align: TextAlign,
        baseline: TextBaseline,
        rot: f64,
    },
}

/// 垂直線性漸層（createLinearGradient(0, top, 0, bottom)）。stops 是 (0～1 的位置, 顏色)，
/// 位置照 top→bottom，可能有兩個同位置（基線那裡硬切換）；超出 top～bottom 用頭尾的顏色
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub top: f64,
    pub bottom: f64,
    pub stops: Vec<(f64, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextAlign {
    #[default]
    Start,
    Left,
    Right,
    Center,
}

impl TextAlign {
    pub fn as_str(&self) -> &'static str {
        match self {
            TextAlign::Start => "start",
            TextAlign::Left => "left",
            TextAlign::Right => "right",
            TextAlign::Center => "center",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextBaseline {
    #[default]
    Alphabetic,
    Middle,
    Bottom,
}

impl TextBaseline {
    pub fn as_str(&self) -> &'static str {
        match self {
            TextBaseline::Alphabetic => "alphabetic",
            TextBaseline::Middle => "middle",
            TextBaseline::Bottom => "bottom",
        }
    }
}

/// lightweight-charts 的 LineStyle
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineStyle {
    #[default]
    Solid,
    Dotted,
    Dashed,
    LargeDashed,
    SparseDotted,
}

/// getDashPattern
pub fn dash_pattern(style: LineStyle, line_width: f64) -> Vec<f64> {
    match style {
        LineStyle::Solid => vec![],
        LineStyle::Dotted => vec![line_width, line_width],
        LineStyle::Dashed => vec![2.0 * line_width, 2.0 * line_width],
        LineStyle::LargeDashed => vec![6.0 * line_width, 6.0 * line_width],
        LineStyle::SparseDotted => vec![line_width, 4.0 * line_width],
    }
}

#[derive(Clone, Debug)]
struct State {
    font: String,
    align: TextAlign,
    baseline: TextBaseline,
    fill_style: String,
    stroke_style: String,
    line_width: f64,
    dash: Vec<f64>,
    cap: LineCap,
    /// globalAlpha（網站畫線工具用）：≠1 時併進顏色，見 `Canvas::color`
    alpha: f64,
    /// 只有平移和縮放（lightweight-charts 只用到這兩種；normalize.ts 同規則）
    sx: f64,
    sy: f64,
    tx: f64,
    ty: f64,
}

/// 收集圖形用的「畫布」：只做 lightweight-charts renderers 用到的指令。
#[derive(Clone, Debug)]
pub struct Canvas {
    pub prims: Vec<Prim>,
    state: State,
    stack: Vec<State>,
    path: Vec<PathOp>,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            prims: Vec::new(),
            state: State {
                font: "10px sans-serif".into(),
                align: TextAlign::Start,
                baseline: TextBaseline::Alphabetic,
                fill_style: "#000000".into(),
                stroke_style: "#000000".into(),
                line_width: 1.0,
                dash: vec![],
                cap: LineCap::Butt,
                alpha: 1.0,
                sx: 1.0,
                sy: 1.0,
                tx: 0.0,
                ty: 0.0,
            },
            stack: Vec::new(),
            path: Vec::new(),
        }
    }
}

impl Canvas {
    pub fn save(&mut self) {
        self.stack.push(self.state.clone());
    }
    pub fn restore(&mut self) {
        if let Some(s) = self.stack.pop() {
            self.state = s;
        }
    }
    pub fn translate(&mut self, x: f64, y: f64) {
        self.state.tx += self.state.sx * x;
        self.state.ty += self.state.sy * y;
    }
    /// media 座標畫文字前用 scale(pixel ratio)（useMediaCoordinateSpace）
    pub fn scale(&mut self, x: f64, y: f64) {
        self.state.sx *= x;
        self.state.sy *= y;
    }
    pub fn set_global_alpha(&mut self, a: f64) {
        self.state.alpha = a;
    }
    /// globalAlpha≠1：顏色換成 rgba(r, g, b, a×alpha)（normalize.ts 的 withAlpha 同寫法）
    fn color(&self, c: &str) -> String {
        if self.state.alpha == 1.0 {
            return c.to_string();
        }
        let [r, g, b, a] = crate::helpers::color::parse_color(c).unwrap_or([0.0, 0.0, 0.0, 1.0]);
        format!("rgba({r}, {g}, {b}, {})", a * self.state.alpha)
    }
    fn px(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.state.sx * x + self.state.tx,
            self.state.sy * y + self.state.ty,
        )
    }
    pub fn set_fill_style(&mut self, c: &str) {
        self.state.fill_style = c.to_string();
    }
    pub fn set_stroke_style(&mut self, c: &str) {
        self.state.stroke_style = c.to_string();
    }
    pub fn set_line_width(&mut self, w: f64) {
        self.state.line_width = w;
    }
    pub fn line_width(&self) -> f64 {
        self.state.line_width
    }
    pub fn set_line_cap(&mut self, cap: LineCap) {
        self.state.cap = cap;
    }
    pub fn set_line_dash(&mut self, dash: Vec<f64>) {
        self.state.dash = dash;
    }
    /// setLineStyle
    pub fn set_line_style(&mut self, style: LineStyle) {
        self.state.dash = dash_pattern(style, self.state.line_width);
    }
    pub fn fill_rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let (px, py) = self.px(x, y);
        self.prims.push(Prim::Rect {
            x: px,
            y: py,
            w: w * self.state.sx,
            h: h * self.state.sy,
            color: self.color(&self.state.fill_style),
        });
    }
    pub fn clear_rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let (px, py) = self.px(x, y);
        self.prims.push(Prim::Clear {
            x: px,
            y: py,
            w: w * self.state.sx,
            h: h * self.state.sy,
        });
    }
    pub fn arc_to(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, r: f64) {
        let ((a, b), (c, d)) = (self.px(x1, y1), self.px(x2, y2));
        self.path.push(PathOp::ArcTo(a, b, c, d, r * self.state.sx));
    }
    pub fn arc(&mut self, x: f64, y: f64, r: f64, start: f64, end: f64, ccw: bool) {
        let (a, b) = self.px(x, y);
        self.path
            .push(PathOp::Arc(a, b, r * self.state.sx, start, end, ccw));
    }
    #[allow(clippy::too_many_arguments)]
    pub fn ellipse(
        &mut self,
        x: f64,
        y: f64,
        rx: f64,
        ry: f64,
        rot: f64,
        start: f64,
        end: f64,
        ccw: bool,
    ) {
        let (a, b) = self.px(x, y);
        let (sx, sy) = (self.state.sx, self.state.sy);
        self.path.push(PathOp::Ellipse(
            a,
            b,
            rx * sx,
            ry * sy,
            rot,
            start,
            end,
            ccw,
        ));
    }
    pub fn close_path(&mut self) {
        self.path.push(PathOp::Close);
    }
    /// strokeRect：描一個閉合矩形，不動目前的路徑
    pub fn stroke_rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let saved = std::mem::take(&mut self.path);
        self.move_to(x, y);
        self.line_to(x + w, y);
        self.line_to(x + w, y + h);
        self.line_to(x, y + h);
        self.close_path();
        self.stroke();
        self.path = saved;
    }
    /// drawVerticalLine
    pub fn draw_vertical_line(&mut self, x: f64, top: f64, bottom: f64) {
        self.begin_path();
        let c = if self.state.line_width % 2.0 != 0.0 {
            0.5
        } else {
            0.0
        };
        self.move_to(x + c, top);
        self.line_to(x + c, bottom);
        self.stroke();
    }
    pub fn begin_path(&mut self) {
        self.path.clear();
    }
    pub fn move_to(&mut self, x: f64, y: f64) {
        let (a, b) = self.px(x, y);
        self.path.push(PathOp::MoveTo(a, b));
    }
    pub fn line_to(&mut self, x: f64, y: f64) {
        let (a, b) = self.px(x, y);
        self.path.push(PathOp::LineTo(a, b));
    }
    pub fn set_font(&mut self, f: &str) {
        self.state.font = f.to_string();
    }
    pub fn set_text_align(&mut self, a: TextAlign) {
        self.state.align = a;
    }
    pub fn set_text_baseline(&mut self, b: TextBaseline) {
        self.state.baseline = b;
    }
    pub fn fill_text(&mut self, text: &str, x: f64, y: f64) {
        let (px, py) = self.px(x, y);
        self.prims.push(Prim::Text {
            text: text.to_string(),
            x: px,
            y: py,
            font: self.state.font.clone(),
            color: self.color(&self.state.fill_style),
            align: self.state.align,
            baseline: self.state.baseline,
        });
    }
    pub fn round_rect(&mut self, x: f64, y: f64, w: f64, h: f64, radii: [f64; 4]) {
        let (px, py) = self.px(x, y);
        let (sx, sy) = (self.state.sx, self.state.sy);
        self.path.push(PathOp::RoundRect(
            px,
            py,
            w * sx,
            h * sy,
            radii.map(|r| r * sx),
        ));
    }
    /// top、bottom 跟路徑一樣套用目前的平移縮放
    fn gradient(&self, top: f64, bottom: f64, stops: &[(f64, &str)]) -> Gradient {
        Gradient {
            top: self.px(0.0, top).1,
            bottom: self.px(0.0, bottom).1,
            stops: stops.iter().map(|(o, c)| (*o, self.color(c))).collect(),
        }
    }
    /// fill，fillStyle 是垂直漸層
    pub fn fill_vertical_gradient(&mut self, top: f64, bottom: f64, stops: &[(f64, &str)]) {
        self.prims.push(Prim::FillGradient {
            path: self.path.clone(),
            gradient: self.gradient(top, bottom, stops),
        });
    }
    /// stroke，strokeStyle 是垂直漸層
    pub fn stroke_vertical_gradient(&mut self, top: f64, bottom: f64, stops: &[(f64, &str)]) {
        self.prims.push(Prim::StrokeGradient {
            path: self.path.clone(),
            gradient: self.gradient(top, bottom, stops),
            width: self.state.line_width,
            dash: self.state.dash.clone(),
            cap: self.state.cap,
        });
    }
    pub fn fill(&mut self) {
        self.prims.push(Prim::Fill {
            path: self.path.clone(),
            color: self.color(&self.state.fill_style),
        });
    }
    /// drawRoundRectWithBorder（價格標籤只用到「沒有框線」這條路）。參數照 TS 原樣。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_round_rect_with_border(
        &mut self,
        left: f64,
        top: f64,
        w: f64,
        h: f64,
        bg: &str,
        border_width: f64,
        radii: [f64; 4],
        border_color: &str,
    ) {
        self.save();
        assert!(
            border_width == 0.0 || border_color.is_empty() || border_color == bg,
            "有框線的圓角矩形還沒搬"
        );
        self.begin_path();
        self.round_rect(left, top, w, h, radii);
        self.set_fill_style(bg);
        self.fill();
        self.restore();
    }

    pub fn stroke(&mut self) {
        self.prims.push(Prim::Stroke {
            path: self.path.clone(),
            color: self.color(&self.state.stroke_style),
            width: self.state.line_width,
            dash: self.state.dash.clone(),
            cap: self.state.cap,
        });
    }

    /// strokeInPixel：線寬是奇數時平移半像素，讓線落在像素中間。
    pub fn stroke_in_pixel(&mut self, draw: impl FnOnce(&mut Canvas)) {
        self.save();
        if self.state.line_width % 2.0 != 0.0 {
            self.translate(0.5, 0.5);
        }
        draw(self);
        self.restore();
    }

    /// drawHorizontalLine
    pub fn draw_horizontal_line(&mut self, y: f64, left: f64, right: f64) {
        self.begin_path();
        let c = if self.state.line_width % 2.0 != 0.0 {
            0.5
        } else {
            0.0
        };
        self.move_to(left, y + c);
        self.line_to(right, y + c);
        self.stroke();
    }

    /// fillRectInnerBorder
    pub fn fill_rect_inner_border(&mut self, x: f64, y: f64, w: f64, h: f64, bw: f64) {
        self.fill_rect(x + bw, y, w - bw * 2.0, bw);
        self.fill_rect(x + bw, y + h - bw, w - bw * 2.0, bw);
        self.fill_rect(x, y, bw, h);
        self.fill_rect(x + w - bw, y, bw, h);
    }
}

/// 渲染時的尺寸（BitmapCoordinatesRenderingScope）。
#[derive(Clone, Copy, Debug)]
pub struct Scope {
    pub bitmap_width: f64,
    pub bitmap_height: f64,
    pub horizontal_pixel_ratio: f64,
    pub vertical_pixel_ratio: f64,
}
