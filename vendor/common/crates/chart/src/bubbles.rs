//! 法人泡泡時間軸（網站 `components/charts/chips/InstitutionalBubbleTimeline.tsx`，plotly）：每個交易日一顆泡泡排成一列，
//! 大小＝爆量倍數、顏色＝法人淨量佔成交量的級距，泡泡上方一行訊號字（軋、退、爆、同、三、空、戰、▲N）。
//! 橫軸是類別軸（每天等寬）。plotly 的縱軸範圍是 −1～1.5：泡泡在 0、訊號字在 0.6。
//! 跟網站不同：日期橫著放、放不下就隔幾天一個（Prim 沒有旋轉的字，網站轉 −45°），所以下邊界 20 不是 50；
//! 訊號字和日期 11px（網站 9、10px）。顏色級距、直徑、訊號字都是後端算好的（#5534），這裡只畫。
//! 座標是 CSS 像素，原點在整張圖左上角。
use crate::render::text::{make_font, measure_text, TextMeasurer};
use crate::render::{PathOp, Prim, TextAlign, TextBaseline};
use std::f64::consts::PI;

const MONO: &str = "\"JetBrains Mono Variable\", \"Roboto Mono Variable\", monospace";
const M_X: f64 = 10.0;
const M_T: f64 = 10.0;
const M_B: f64 = 20.0;
const FONT: f64 = 11.0;
/// 訊號字疊成多行時的行高
const LINE_H: f64 = 13.0;

/// 顏色級距（後端 #5534 每列給的 `color_level`）→ 顏色、圖例的字；顏色照網站 getBubbleColor，買超在前
pub const LEVELS: [(&str, &str, &str); 7] = [
    ("strong_buy", "#FF0000", "強力買超 >15%"),
    ("steady_buy", "#FFC0CB", "穩步買超 5–15%"),
    ("mild_buy", "rgba(255,0,0,0.25)", "小幅買超 1–5%"),
    ("neutral", "rgba(150,150,150,0.3)", "中性 <1%"),
    ("mild_sell", "rgba(0,138,0,0.25)", "小幅賣超 1–5%"),
    ("steady_sell", "#90EE90", "穩步賣超 5–15%"),
    ("strong_sell", "#006400", "強力賣超 >15%"),
];

/// `color_level` 的顏色；不認得的級距畫成中性灰
pub fn level_color(level: &str) -> &'static str {
    LEVELS.iter().find(|l| l.0 == level).unwrap_or(&LEVELS[3]).1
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
        let mut parts: Vec<String> = Vec::new();
        for c in s.chars() {
            match parts.last_mut() {
                Some(p) if c.is_ascii_digit() && p.starts_with(['▲', '▼']) => p.push(c),
                _ => parts.push(c.to_string()),
            }
        }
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
        let widest = self
            .days
            .iter()
            .map(|d| measure_text(m, &d.label, &font))
            .fold(0.0, f64::max);
        let every = ((widest + 8.0) / self.col_w()).ceil().max(1.0) as usize;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::FixedWidthMeasurer;

    #[test]
    fn level_colors_follow_site() {
        assert_eq!(
            ["strong_buy", "neutral", "mild_sell", "strong_sell", "??"].map(level_color),
            [
                "#FF0000",
                "rgba(150,150,150,0.3)",
                "rgba(0,138,0,0.25)",
                "#006400",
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
}
