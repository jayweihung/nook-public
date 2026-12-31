//! 法人泡泡時間軸（網站 `components/charts/chips/InstitutionalBubbleTimeline.tsx`，plotly）：每個交易日一顆泡泡排成一列，
//! 大小＝爆量倍數、顏色＝法人淨量佔成交量的級距，泡泡上方一行訊號字（軋、退、爆、同、三、空、戰、▲N）。
//! 橫軸是類別軸（每天等寬）。plotly 的縱軸範圍是 −1～1.5：泡泡在 0、訊號字在 0.6。
//! 跟網站不同：日期橫著放、放不下就隔幾天一個（Prim 沒有旋轉的字，網站轉 −45°），所以下邊界 20 不是 50；
//! 訊號字和日期 11px（網站 9、10px）。顏色級距、直徑、訊號字都是後端算好的（#5534），這裡只畫。
//! 座標是 CSS 像素，原點在整張圖左上角。
use crate::helpers::color::{page, parse_color, readable};
use crate::render::text::{make_font, measure_text, TextMeasurer};
use crate::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};
use std::f64::consts::PI;

const MONO: &str = "\"JetBrains Mono Variable\", \"Roboto Mono Variable\", monospace";
const M_X: f64 = 10.0;
const M_T: f64 = 10.0;
const M_B: f64 = 20.0;
const FONT: f64 = 11.0;
/// 訊號字疊成多行時的行高
const LINE_H: f64 = 13.0;
/// 後端 `bubble_size` 最大的直徑；氣泡表的格子放不下這麼大就整張同比例縮
const MAX_D: f64 = 28.0;
/// 氣泡表裡寫在泡泡下面的字佔的高
const BELOW_H: f64 = 12.0;
/// 氣泡表日期那列的高、右邊留白
const HEAD_H: f64 = 18.0;
const M_R: f64 = 4.0;
const SANS: &str = "\"Inter Variable\", system-ui, sans-serif";
const TIP_FONT: f64 = 12.0;
const TIP_LINE: f64 = 17.0;
const TIP_PAD: f64 = 8.0;

/// 訊號字拆成一個個符號：▲3、▼12 這種箭頭連數字算一個
fn symbol_parts(s: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for c in s.chars() {
        match parts.last_mut() {
            Some(p) if c.is_ascii_digit() && p.starts_with(['▲', '▼']) => p.push(c),
            _ => parts.push(c.to_string()),
        }
    }
    parts
}

/// 日期每幾欄寫一個（從最新那天往回數）：最寬的字加 8px 間距要放得下
fn label_every(m: &dyn TextMeasurer, font: &str, labels: &[&str], col_w: f64) -> usize {
    let widest = (labels.iter())
        .map(|l| measure_text(m, l, font))
        .fold(0.0, f64::max);
    ((widest + 8.0) / col_w).ceil().max(1.0) as usize
}

/// 顏色級距（後端 #5534 每列給的 `color_level`）→ 圖例的字，買超在前
pub const LEVELS: [(&str, &str); 7] = [
    ("strong_buy", "強力買超 >15%"),
    ("steady_buy", "穩步買超 5–15%"),
    ("mild_buy", "小幅買超 1–5%"),
    ("neutral", "中性 <1%"),
    ("mild_sell", "小幅賣超 1–5%"),
    ("steady_sell", "穩步賣超 5–15%"),
    ("strong_sell", "強力賣超 >15%"),
];

/// `color_level` 的顏色：買超用主題的漲色、賣超用跌色（`#rrggbb`），三級靠透明度，跟底色混出來越強越明顯。
/// 中性和不認得的級距是灰。泡泡和圖例用同一個
pub fn level_color(level: &str, up: &str, down: &str) -> String {
    let (color, alpha) = match level {
        "strong_buy" => (up, 1.0),
        "steady_buy" => (up, 0.6),
        "mild_buy" => (up, 0.28),
        "mild_sell" => (down, 0.28),
        "steady_sell" => (down, 0.6),
        "strong_sell" => (down, 1.0),
        _ => ("", 0.0),
    };
    match parse_color(color) {
        Some([r, g, b, _]) => format!("rgba({r},{g},{b},{alpha})"),
        None => "rgba(150,150,150,0.3)".into(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BubbleDay {
    /// 橫軸上的字（日期）
    pub label: String,
    /// 直徑（後端的 `bubble_size`）
    pub size: f64,
    /// `level_color`
    pub color: String,
    /// 泡泡上方的訊號字；空字串不畫
    pub symbols: String,
}

pub struct BubbleTimeline {
    pub width: f64,
    pub height: f64,
    /// 由舊到新
    pub days: Vec<BubbleDay>,
    pub dark: bool,
}

impl BubbleTimeline {
    /// 一天那欄多寬
    pub fn col_w(&self) -> f64 {
        (self.width - 2.0 * M_X) / self.days.len().max(1) as f64
    }

    /// 第 i 天的中心 x
    pub fn x_of(&self, i: usize) -> f64 {
        M_X + (i as f64 + 0.5) * self.col_w()
    }

    /// 縱軸 −1～1.5 的值換成 y
    fn y_of(&self, v: f64) -> f64 {
        M_T + (1.5 - v) / 2.5 * (self.height - M_T - M_B)
    }

    /// 游標在哪一天那一欄（整欄都算，上下不限）
    pub fn hit(&self, x: f64) -> Option<usize> {
        let i = ((x - M_X) / self.col_w()).floor();
        (i >= 0.0 && (i as usize) < self.days.len()).then_some(i as usize)
    }

    /// 泡泡上方的訊號字，一個元素一行、由下往上。放得進一欄（左右各留 1px）就一行；
    /// 放不下就一個符號一行（▲3、▼12 這種箭頭連數字算一個），最多疊到圖頂，
    /// 再多就最後一行寫「…」，全部的字看滑過的讀數
    /// 訊號字最多幾行：第 0 行在 0.6，往上每行 LINE_H，字的上半（半行高）不能超過圖頂 M_T
    fn rows(&self) -> usize {
        ((self.y_of(0.6) - M_T - LINE_H / 2.0) / LINE_H)
            .floor()
            .max(0.0) as usize
            + 1
    }

    fn symbol_lines(&self, m: &dyn TextMeasurer, font: &str, s: &str) -> Vec<String> {
        if s.is_empty() {
            return vec![];
        }
        if measure_text(m, s, font) <= self.col_w() - 2.0 {
            return vec![s.to_string()];
        }
        let mut parts = symbol_parts(s);
        let room = self.rows();
        if parts.len() > room {
            parts.truncate(room - 1);
            parts.push("…".into());
        }
        parts
    }

    pub fn render(&self, m: &dyn TextMeasurer) -> Vec<Prim> {
        let fg = if self.dark { "#fafafa" } else { "#09090b" };
        let font = make_font(FONT, MONO, None);
        let text = |s: &str, x: f64, y: f64| Prim::Text {
            text: s.into(),
            x,
            y,
            font: font.clone(),
            color: fg.into(),
            align: TextAlign::Center,
            baseline: TextBaseline::Middle,
        };
        let mut out = Vec::new();
        // 日期：最寬的字加 8px 間距要放得下，不然隔幾天一個；從最新那天往回數，最新的一定有
        let labels: Vec<&str> = self.days.iter().map(|d| d.label.as_str()).collect();
        let every = label_every(m, &font, &labels, self.col_w());
        let last = self.days.len().saturating_sub(1);
        for (i, d) in self.days.iter().enumerate() {
            let x = self.x_of(i);
            out.push(Prim::Fill {
                path: vec![PathOp::Arc(
                    x,
                    self.y_of(0.0),
                    d.size / 2.0,
                    0.0,
                    2.0 * PI,
                    false,
                )],
                color: d.color.clone(),
            });
            if (last - i).is_multiple_of(every) {
                out.push(text(&d.label, x, self.height - M_B / 2.0));
            }
        }
        // 訊號字從最新那天往回放：每天從第 0 行起找第一個「每一行都不碰到右邊已放的字」的位置，
        // 相鄰幾天的字就上下錯開；往上疊到圖頂都放不下的那天不畫（滑過的讀數有）
        let rows = self.rows();
        let mut left_edge = vec![f64::INFINITY; rows];
        for (i, d) in self.days.iter().enumerate().rev() {
            let lines = self.symbol_lines(m, &font, &d.symbols);
            let x = self.x_of(i);
            let half: Vec<f64> = (lines.iter())
                .map(|l| measure_text(m, l, &font) / 2.0)
                .collect();
            let fits = |r: usize| {
                r + lines.len() <= rows
                    && (half.iter().enumerate()).all(|(k, h)| x + h + 2.0 <= left_edge[r + k])
            };
            let Some(r) = (0..rows).find(|&r| fits(r)) else {
                continue;
            };
            for (k, (line, h)) in lines.iter().zip(&half).enumerate() {
                out.push(text(line, x, self.y_of(0.6) - (r + k) as f64 * LINE_H));
                left_edge[r + k] = x - h;
            }
        }
        out
    }
}

/// 氣泡表的一列（一檔）
#[derive(Clone, Debug, PartialEq)]
pub struct MatrixRow {
    /// 左欄的字（代號名稱，要標「軋」就寫在裡面）
    pub label: String,
    /// 跟 `BubbleMatrix::dates` 逐欄對齊；那天沒資料是 None。`BubbleDay::label` 這裡不用
    pub days: Vec<Option<BubbleDay>>,
}

/// 多檔的法人泡泡（網站法人排行的氣泡矩陣）：一列一檔、一欄一天，日期寫在最上面。
/// 泡泡直徑用後端給的；格子放不下最大那顆就整張同比例縮。訊號字只寫一欄放得下的前幾個：
/// 泡泡包得住就寫在泡泡上，包不住寫在泡泡下面（列高不夠才墊一塊底色寫在上面）
pub struct BubbleMatrix {
    pub width: f64,
    /// 由舊到新
    pub dates: Vec<String>,
    pub rows: Vec<MatrixRow>,
    pub row_h: f64,
    pub label_w: f64,
    pub dark: bool,
    /// 游標那格（第幾列, 第幾天）：整列、整欄淡淡一條
    pub cursor: Option<(usize, usize)>,
}

impl BubbleMatrix {
    pub fn height(&self) -> f64 {
        Self::height_of(self.rows.len(), self.row_h)
    }

    /// 給列數就知道要多高（還沒有資料時先排版）
    pub fn height_of(rows: usize, row_h: f64) -> f64 {
        HEAD_H + rows as f64 * row_h
    }

    pub fn col_w(&self) -> f64 {
        (self.width - self.label_w - M_R).max(0.0) / self.dates.len().max(1) as f64
    }

    /// 第 i 天的中心 x
    pub fn x_of(&self, i: usize) -> f64 {
        self.label_w + (i as f64 + 0.5) * self.col_w()
    }

    /// 第 r 列的中心 y
    pub fn y_of(&self, r: usize) -> f64 {
        HEAD_H + (r as f64 + 0.5) * self.row_h
    }

    /// 點到一格的提示框（手機用；電腦版自己用畫面元件畫）：字靠左、顏色跟著深淺。放那格右邊，放不下換左邊，
    /// 兩邊都放不下（手機窄）就放那一列的下面或上面，不蓋住點的那格
    pub fn tooltip(
        &self,
        m: &dyn TextMeasurer,
        (r, i): (usize, usize),
        lines: &[String],
    ) -> Vec<Prim> {
        if r >= self.rows.len() || i >= self.dates.len() || lines.is_empty() {
            return Vec::new();
        }
        let (fg, bg, border) = if self.dark {
            ("#fafafa", "rgba(15,15,17,0.96)", "rgba(255,255,255,0.15)")
        } else {
            ("#09090b", "rgba(255,255,255,0.96)", "rgba(0,0,0,0.15)")
        };
        let font = make_font(TIP_FONT, SANS, None);
        let text_w = (lines.iter())
            .map(|s| measure_text(m, s, &font))
            .fold(0.0, f64::max);
        let (bw, bh) = (
            (text_w + 2.0 * TIP_PAD).min(self.width),
            lines.len() as f64 * TIP_LINE + TIP_PAD,
        );
        let (x, y) = (self.x_of(i), self.y_of(r));
        let (gap, half_row) = (self.col_w() / 2.0 + 4.0, self.row_h / 2.0);
        let bottom = (self.height() - bh).max(0.0);
        let beside = if x + gap + bw <= self.width {
            Some(x + gap)
        } else {
            (x - gap - bw >= 0.0).then_some(x - gap - bw)
        };
        let (bx, by) = match beside {
            Some(bx) => (bx, (y - bh / 2.0).clamp(0.0, bottom)),
            None => {
                let below = y + half_row;
                let by = if below <= bottom {
                    below
                } else {
                    (y - half_row - bh).max(0.0)
                };
                ((x - bw / 2.0).clamp(0.0, self.width - bw), by)
            }
        };
        let path = vec![PathOp::RoundRect(bx, by, bw, bh, [4.0; 4])];
        let mut out = vec![
            Prim::Fill {
                path: path.clone(),
                color: bg.into(),
            },
            Prim::Stroke {
                path,
                color: border.into(),
                width: 1.0,
                dash: vec![],
                cap: LineCap::Butt,
            },
        ];
        out.extend(lines.iter().enumerate().map(|(k, s)| Prim::Text {
            text: s.clone(),
            x: bx + TIP_PAD,
            y: by + TIP_PAD / 2.0 + (k as f64 + 0.5) * TIP_LINE,
            font: font.clone(),
            color: fg.into(),
            align: TextAlign::Left,
            baseline: TextBaseline::Middle,
        }));
        out
    }

    /// (第幾列, 第幾天)；點在左欄名字上天是 None。日期列、表外是整個 None
    pub fn hit(&self, x: f64, y: f64) -> Option<(usize, Option<usize>)> {
        let r = ((y - HEAD_H) / self.row_h).floor();
        if x < 0.0 || r < 0.0 || r as usize >= self.rows.len() {
            return None;
        }
        if x < self.label_w {
            return Some((r as usize, None));
        }
        let i = ((x - self.label_w) / self.col_w()).floor();
        (i >= 0.0 && (i as usize) < self.dates.len()).then_some((r as usize, Some(i as usize)))
    }

    pub fn render(&self, m: &dyn TextMeasurer) -> Vec<Prim> {
        let fg = if self.dark { "#fafafa" } else { "#09090b" };
        let font = make_font(FONT, MONO, None);
        let text = |s: &str, x: f64, y: f64, color: &str, align: TextAlign| Prim::Text {
            text: s.into(),
            x,
            y,
            font: font.clone(),
            color: color.into(),
            align,
            baseline: TextBaseline::Middle,
        };
        let rect = |x: f64, y: f64, w: f64, h: f64, color: &str| Prim::Fill {
            path: vec![
                PathOp::MoveTo(x, y),
                PathOp::LineTo(x + w, y),
                PathOp::LineTo(x + w, y + h),
                PathOp::LineTo(x, y + h),
                PathOp::Close,
            ],
            color: color.into(),
        };
        let shade = if self.dark {
            "rgba(255,255,255,0.08)"
        } else {
            "rgba(0,0,0,0.06)"
        };
        let col_w = self.col_w();
        let mut out = Vec::new();
        if let Some((r, i)) = self.cursor {
            if r < self.rows.len() {
                out.push(rect(
                    0.0,
                    HEAD_H + r as f64 * self.row_h,
                    self.width,
                    self.row_h,
                    shade,
                ));
            }
            if i < self.dates.len() {
                let h = self.height() - HEAD_H;
                out.push(rect(self.x_of(i) - col_w / 2.0, HEAD_H, col_w, h, shade));
            }
        }
        let labels: Vec<&str> = self.dates.iter().map(String::as_str).collect();
        let every = label_every(m, &font, &labels, col_w);
        let last = self.dates.len().saturating_sub(1);
        for (i, d) in self.dates.iter().enumerate() {
            if (last - i).is_multiple_of(every) {
                // 最右那天的欄窄時字往左收，不切在圖外
                let x = self
                    .x_of(i)
                    .min(self.width - measure_text(m, d, &font) / 2.0);
                out.push(text(d, x, HEAD_H / 2.0, fg, TextAlign::Center));
            }
        }
        // 直徑同一個比例：最大的泡泡要塞得進一格（寬、高取小的）
        let k = ((self.row_h.min(col_w) - 2.0) / MAX_D).clamp(0.0, 1.0);
        for (r, row) in self.rows.iter().enumerate() {
            let y = self.y_of(r);
            // 名字太長就截掉尾巴，不蓋到泡泡
            let mut name = row.label.clone();
            while measure_text(m, &name, &font) > self.label_w - 8.0 {
                let mut cut: Vec<char> = name.trim_end_matches('…').chars().collect();
                if cut.pop().is_none() {
                    break;
                }
                name = cut.into_iter().chain(['…']).collect();
            }
            out.push(text(&name, 4.0, y, fg, TextAlign::Left));
            for (i, day) in row.days.iter().take(self.dates.len()).enumerate() {
                let Some(d) = day else { continue };
                let (x, size) = (self.x_of(i), d.size * k);
                let mut shown = String::new();
                for p in symbol_parts(&d.symbols) {
                    let next = format!("{shown}{p}");
                    if measure_text(m, &next, &font) > col_w - 2.0 {
                        break;
                    }
                    shown = next;
                }
                let w = measure_text(m, &shown, &font);
                let inside = w + 2.0 <= size;
                // 包不住的字移到泡泡下面，兩個一起在格子裡置中
                let below = !shown.is_empty() && !inside && size + BELOW_H <= self.row_h;
                let cy = if below { y - BELOW_H / 2.0 } else { y };
                out.push(Prim::Fill {
                    path: vec![PathOp::Arc(x, cy, size / 2.0, 0.0, 2.0 * PI, false)],
                    color: d.color.clone(),
                });
                if shown.is_empty() {
                    continue;
                }
                let (ty, ink) = if below {
                    (cy + (size + BELOW_H) / 2.0, fg.to_string())
                } else if inside {
                    (y, readable(fg, &d.color, page(self.dark)))
                } else {
                    // 列太矮：墊一塊頁面色，字才讀得出來；泡泡上下露出來的部分看得到顏色
                    let back = if self.dark { "#09090b" } else { "#ffffff" };
                    out.push(rect(
                        x - w / 2.0 - 1.0,
                        y - BELOW_H / 2.0,
                        w + 2.0,
                        BELOW_H,
                        back,
                    ));
                    (y, fg.to_string())
                };
                out.push(text(&shown, x, ty, &ink, TextAlign::Center));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::FixedWidthMeasurer;

    const UP: &str = "#ef5350";
    const DOWN: &str = "#26a69a";

    #[test]
    fn level_colors_grade_the_theme_colors_by_strength() {
        assert_eq!(
            ["strong_buy", "steady_buy", "mild_sell", "strong_sell", "??"]
                .map(|l| level_color(l, UP, DOWN)),
            [
                "rgba(239,83,80,1)",
                "rgba(239,83,80,0.6)",
                "rgba(38,166,154,0.28)",
                "rgba(38,166,154,1)",
                "rgba(150,150,150,0.3)"
            ]
        );
    }

    fn timeline(n: usize, width: f64) -> BubbleTimeline {
        BubbleTimeline {
            width,
            height: 160.0,
            days: (0..n)
                .map(|i| BubbleDay {
                    label: format!("12-{:02}", i + 1),
                    size: 12.0,
                    color: "c".into(),
                    symbols: if i == 1 {
                        "軋爆".into()
                    } else {
                        String::new()
                    },
                })
                .collect(),
            dark: true,
        }
    }

    #[test]
    fn bubbles_sit_in_equal_columns_with_symbols_above() {
        // 寬 420：左右各 10，4 天每欄 100；圖區高 160−10−20 = 130，0 在 10 + 1.5/2.5×130 = 88，0.6 在 10 + 0.9/2.5×130 = 56.8
        let t = timeline(4, 420.0);
        let out = t.render(&FixedWidthMeasurer);
        let arcs: Vec<_> = out
            .iter()
            .filter_map(|p| match p {
                Prim::Fill { path, .. } => Some(path[0]),
                _ => None,
            })
            .collect();
        assert_eq!(arcs.len(), 4);
        assert_eq!(arcs[0], PathOp::Arc(60.0, 88.0, 6.0, 0.0, 2.0 * PI, false));
        assert_eq!(arcs[3], PathOp::Arc(360.0, 88.0, 6.0, 0.0, 2.0 * PI, false));
        let texts: Vec<_> = out
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, x, y, .. } => {
                    Some((text.as_str(), *x, (*y * 10.0).round() / 10.0))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                ("12-01", 60.0, 150.0),
                ("12-02", 160.0, 150.0),
                ("12-03", 260.0, 150.0),
                ("12-04", 360.0, 150.0),
                ("軋爆", 160.0, 56.8),
            ]
        );
        assert_eq!(t.hit(9.0), None);
        assert_eq!(t.hit(10.0), Some(0));
        assert_eq!(t.hit(309.9), Some(2));
        assert_eq!(t.hit(410.0), None);
    }

    #[test]
    fn date_labels_thin_out_from_the_newest_day() {
        // 「12-01」5 個字 × 6.6 = 33，加 8 是 41；11 天、每欄 (240−20)/11 = 20 → 每 3 天一個，從最新（第 11 天）往回
        let out = timeline(11, 240.0).render(&FixedWidthMeasurer);
        let labels: Vec<_> = out
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } if text.starts_with("12-") => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(labels, ["12-02", "12-05", "12-08", "12-11"]);
    }

    #[test]
    fn symbols_stack_one_per_line_when_the_column_is_narrow() {
        // 寬 420、4 天每欄 100：「軋爆」放得下照舊一行（上面那條測過）。窄到 4 天 × 每欄 10（寬 60）：
        // 「▼3▼4退爆」拆成 ▼3、▼4、退、爆 由下往上，每行 13；0.6 在 56.8，最多 (56.8−10−6.5)/13 → 3 行再加 1 = 4 行
        let mut t = timeline(4, 60.0);
        t.days[1].symbols = "▼3▼4退爆".into();
        let lines: Vec<_> = t
            .render(&FixedWidthMeasurer)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, y, .. } if !text.starts_with("12-") => {
                    Some((text, (y * 10.0).round() / 10.0))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            [
                ("▼3".into(), 56.8),
                ("▼4".into(), 43.8),
                ("退".into(), 30.8),
                ("爆".into(), 17.8)
            ]
        );
        // 再多一個放不下：前 3 個，最上面一行「…」
        t.days[1].symbols = "▼3▼4退爆軋".into();
        let top: Vec<_> = t
            .render(&FixedWidthMeasurer)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } if !text.starts_with("12-") => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(top, ["▼3", "▼4", "退", "…"]);
    }

    #[test]
    fn neighbours_symbols_take_turns_rows_instead_of_touching() {
        // 寬 60、4 天每欄 10，每天一個「▼3」（寬 13.2，比一欄寬）：最新那天在第 0 行（56.8），
        // 前一天碰到它就上一行（43.8），再前一天又回第 0 行，再前又上一行
        let mut t = timeline(4, 60.0);
        for d in &mut t.days {
            d.symbols = "▼3".into();
        }
        let ys: Vec<_> = t
            .render(&FixedWidthMeasurer)
            .into_iter()
            .filter_map(|p| match p {
                Prim::Text { text, x, y, .. } if text == "▼3" => {
                    Some((x, (y * 10.0).round() / 10.0))
                }
                _ => None,
            })
            .collect();
        assert_eq!(ys, [(45.0, 56.8), (35.0, 43.8), (25.0, 56.8), (15.0, 43.8)]);
    }

    fn day(size: f64, level: &str, symbols: &str) -> Option<BubbleDay> {
        Some(BubbleDay {
            label: String::new(),
            size,
            color: level_color(level, UP, DOWN),
            symbols: symbols.into(),
        })
    }

    /// 寬 304、左欄 100：兩天每欄 (304−100−4)/2 = 100
    fn matrix(width: f64, days: Vec<Option<BubbleDay>>) -> BubbleMatrix {
        BubbleMatrix {
            width,
            dates: (0..days.len())
                .map(|i| format!("12-{:02}", i + 1))
                .collect(),
            rows: vec![MatrixRow {
                label: "2330 台積電".into(),
                days,
            }],
            row_h: 30.0,
            label_w: 100.0,
            dark: false,
            cursor: None,
        }
    }

    fn arcs(out: &[Prim]) -> Vec<(f64, f64, f64)> {
        (out.iter())
            .filter_map(|p| match p {
                Prim::Fill { path, .. } => match path[0] {
                    PathOp::Arc(x, y, r, ..) => Some((x, y, r)),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    fn words(out: &[Prim]) -> Vec<(String, String)> {
        (out.iter())
            .filter_map(|p| match p {
                Prim::Text { text, color, .. } => Some((text.clone(), color.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn matrix_places_one_cell_per_stock_and_day() {
        let t = matrix(304.0, vec![day(28.0, "neutral", ""), None]);
        assert_eq!(t.height(), 48.0);
        assert_eq!(BubbleMatrix::height_of(30, 30.0), 918.0);
        // 列高 30、欄寬 100：28 直徑剛好放得下，不縮；那天沒資料就空著
        assert_eq!(arcs(&t.render(&FixedWidthMeasurer)), [(150.0, 33.0, 14.0)]);
        assert_eq!(t.hit(5.0, 20.0), Some((0, None)));
        assert_eq!(t.hit(100.0, 47.9), Some((0, Some(0))));
        assert_eq!(t.hit(299.9, 30.0), Some((0, Some(1))));
        assert_eq!(t.hit(300.0, 30.0), None);
        assert_eq!(t.hit(150.0, 17.0), None);
        assert_eq!(t.hit(150.0, 48.0), None);
    }

    #[test]
    fn matrix_shrinks_every_bubble_by_the_same_ratio() {
        // 列高 16：比例 (16−2)/28 = 0.5
        let mut t = matrix(
            304.0,
            vec![day(28.0, "neutral", ""), day(8.0, "neutral", "")],
        );
        t.row_h = 16.0;
        let r: Vec<f64> = (arcs(&t.render(&FixedWidthMeasurer)).iter())
            .map(|a| a.2)
            .collect();
        assert_eq!(r, [7.0, 2.0]);
    }

    #[test]
    fn matrix_symbols_keep_only_what_fits_one_column() {
        // 欄寬 (134−100−4)/2 = 15，可用 13；一個字 6.6 寬：「軋爆三」放得下 1 個，「▲12」19.8 一個都放不下
        let t = matrix(
            134.0,
            vec![day(13.0, "neutral", "軋爆三"), day(13.0, "neutral", "▲12")],
        );
        let w: Vec<String> = (words(&t.render(&FixedWidthMeasurer)).into_iter())
            .map(|w| w.0)
            .filter(|w| !w.starts_with("12-") && !w.starts_with("23"))
            .collect();
        assert_eq!(w, ["軋"]);
    }

    #[test]
    fn matrix_symbols_go_below_a_bubble_too_small_to_hold_them() {
        // 列高 30、淺色。泡泡 28 包得住「軋」（寬 6.6）：寫在中間，泡泡不動，字色看底色（紅底黑字）
        let t = matrix(
            304.0,
            vec![day(28.0, "strong_buy", "軋"), day(3.0, "strong_sell", "爆")],
        );
        let out = t.render(&FixedWidthMeasurer);
        let at = |s: &str| {
            (out.iter())
                .filter_map(|p| match p {
                    Prim::Text { text, y, color, .. } if text == s => Some((*y, color.clone())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(at("軋"), [(33.0, "#09090b".to_string())]);
        // 泡泡 3 包不住：泡泡上移 6、字在下面（3+12=15，在列裡置中），主題字色、不描邊
        assert_eq!(arcs(&out)[1], (250.0, 27.0, 1.5));
        assert_eq!(at("爆"), [(34.5, "#09090b".to_string())]);
    }

    #[test]
    fn matrix_rows_too_low_for_text_below_get_a_plate_behind_it() {
        // 列高 16、比例 0.5：泡泡 4，4+12 剛好 16 放得下面；泡泡 6 就放不下，字墊底色寫在中間
        let mut t = matrix(304.0, vec![day(12.0, "neutral", "軋")]);
        t.row_h = 16.0;
        let out = t.render(&FixedWidthMeasurer);
        assert!(out
            .iter()
            .any(|p| matches!(p, Prim::Fill { color, .. } if color == "#ffffff")));
        assert_eq!(arcs(&out)[0].1, 26.0);
    }

    /// 提示框整個在表裡、字靠左；寬表放格子旁邊，窄表放那一列下面，不蓋住點的那格
    #[test]
    fn matrix_tooltip_stays_inside_the_table() {
        let lines = vec!["2330 台積電".to_string(), "買超 1,234 張".to_string()];
        for width in [304.0, 800.0] {
            let mut t = matrix(width, vec![None, None]);
            let row = t.rows[0].clone();
            t.rows = vec![row; 4];
            for at in [(0, 0), (3, 1)] {
                let prims = t.tooltip(&FixedWidthMeasurer, at, &lines);
                let Prim::Fill { path, .. } = &prims[0] else {
                    panic!("{prims:?}")
                };
                let PathOp::RoundRect(x, y, w, h, _) = path[0] else {
                    panic!("{path:?}")
                };
                assert!(x >= 0.0 && x + w <= width && y >= 0.0 && y + h <= t.height());
                let (cx, cy) = (t.x_of(at.1), t.y_of(at.0));
                assert!(
                    !(x < cx && cx < x + w && y < cy && cy < y + h),
                    "蓋住點的那格"
                );
                assert!(prims
                    .iter()
                    .all(|p| !matches!(p, Prim::Text { align, .. } if *align != TextAlign::Left)));
            }
            assert!(t.tooltip(&FixedWidthMeasurer, (4, 0), &lines).is_empty());
        }
    }

    /// 欄很窄時最右那天的日期整個在圖裡
    #[test]
    fn matrix_last_date_is_not_cut_at_the_right_edge() {
        let t = matrix(184.0, vec![None; 20]);
        let out = t.render(&FixedWidthMeasurer);
        let (x, text) = (out.iter())
            .filter_map(|p| match p {
                Prim::Text { text, x, .. } if text == "12-20" => Some((*x, text.clone())),
                _ => None,
            })
            .next()
            .expect("最新那天一定寫");
        let w = FixedWidthMeasurer.measure(&text, "11px x").width;
        assert!(x + w / 2.0 <= t.width + 1e-9, "{x} {w}");
    }

    #[test]
    fn matrix_cursor_shades_the_row_and_the_column_and_long_names_are_cut() {
        let mut t = matrix(304.0, vec![None, None]);
        t.cursor = Some((0, 1));
        t.rows[0].label = "2330 台積電台積電台積電".into();
        let out = t.render(&FixedWidthMeasurer);
        let shades: Vec<PathOp> = (out.iter())
            .filter_map(|p| match p {
                Prim::Fill { path, .. } => Some(path[0]),
                _ => None,
            })
            .collect();
        assert_eq!(
            shades,
            [PathOp::MoveTo(0.0, 18.0), PathOp::MoveTo(200.0, 18.0)]
        );
        // 左欄 100 − 8 = 92，一字 6.6：最多 13 個字
        let name = &words(&out).pop().unwrap().0;
        assert_eq!(name.chars().count(), 13);
        assert!(name.ends_with('…'));
    }
}
