//! 有數字的色格表：一列一個名稱、一欄一個名稱，格子依數值上色、格內印數字。照網站兩張用 HTML table 畫的圖：
//! - `CellGrid::monthly_returns`：`components/strategy/MonthlyReturnsHeatmap.tsx`（策略詳情的月報酬率：一年一列、12 個月）
//! - `CellGrid::correlation`：`pages/CorrelationPage.tsx`（相關係數矩陣）
//!
//! 座標是 CSS 像素，原點在表左上角；大小照 Tailwind 的值換算，字放在格子正中間。
//! 每月報酬、相關係數由後端算好給（網站的月報酬是前端自己從權益曲線算的）。
//! shortcut: 相關係數表下面那排圖例（-1／0／+1 三個色塊）沒畫，App 自己放；欄太多超出寬度時由 App 橫向捲
use crate::helpers::color::readable;
use crate::helpers::js::{number_to_string, to_fixed};
use crate::render::text::make_font;
use crate::render::{PathOp, Prim, TextAlign, TextBaseline};

const SANS: &str = "\"Inter Variable\", system-ui, sans-serif";
const MONO: &str = "\"JetBrains Mono Variable\", \"Roboto Mono Variable\", monospace";

#[derive(Clone, Debug, PartialEq)]
pub struct GridCell {
    pub text: String,
    /// None＝沒有底色
    pub bg: Option<String>,
    pub fg: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CellGrid {
    pub cols: Vec<String>,
    pub rows: Vec<String>,
    /// `cells[列][欄]`；None 是空格
    pub cells: Vec<Vec<Option<GridCell>>>,
    /// 列名那欄的寬、每欄的寬、表頭的高、每列的高
    pub label_w: f64,
    pub col_w: f64,
    pub head_h: f64,
    pub row_h: f64,
    /// 色塊在格子裡四邊各縮多少、圓角
    pub inset: f64,
    pub radius: f64,
    pub font_size: f64,
    /// 欄名、列名的字（CSS font）和顏色；列名靠左、離左邊 `label_pad`
    pub col_font: String,
    pub col_color: String,
    pub row_font: String,
    pub row_color: String,
    pub label_pad: f64,
}

/// 格子後面的頁面底色（網站 --background）
fn page(dark: bool) -> [f64; 3] {
    if dark {
        [9.0, 9.0, 11.0]
    } else {
        [255.0; 3]
    }
}

impl CellGrid {
    pub fn width(&self) -> f64 {
        self.label_w + self.cols.len() as f64 * self.col_w
    }

    pub fn height(&self) -> f64 {
        self.head_h + self.rows.len() as f64 * self.row_h
    }

    /// 點到哪一格（列, 欄）；空格也算
    pub fn hit(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        if x < self.label_w || y < self.head_h {
            return None;
        }
        let (c, r) = (
            ((x - self.label_w) / self.col_w) as usize,
            ((y - self.head_h) / self.row_h) as usize,
        );
        (c < self.cols.len() && r < self.rows.len()).then_some((r, c))
    }

    pub fn render(&self) -> Vec<Prim> {
        let text =
            |s: &str, x: f64, y: f64, font: String, color: &str, align: TextAlign| Prim::Text {
                text: s.into(),
                x,
                y,
                font,
                color: color.into(),
                align,
                baseline: TextBaseline::Middle,
            };
        let col_x = |c: usize| self.label_w + c as f64 * self.col_w;
        let row_y = |r: usize| self.head_h + r as f64 * self.row_h;
        let mut out = Vec::new();
        for (c, name) in self.cols.iter().enumerate() {
            out.push(text(
                name,
                col_x(c) + self.col_w / 2.0,
                self.head_h / 2.0,
                self.col_font.clone(),
                &self.col_color,
                TextAlign::Center,
            ));
        }
        let cell_font = make_font(self.font_size, MONO, None);
        for (r, name) in self.rows.iter().enumerate() {
            let mid = row_y(r) + self.row_h / 2.0;
            out.push(text(
                name,
                self.label_pad,
                mid,
                self.row_font.clone(),
                &self.row_color,
                TextAlign::Left,
            ));
            for (c, cell) in self.cells.get(r).into_iter().flatten().enumerate() {
                let Some(cell) = cell else { continue };
                if let Some(bg) = &cell.bg {
                    out.push(Prim::Fill {
                        path: vec![PathOp::RoundRect(
                            col_x(c) + self.inset,
                            row_y(r) + self.inset,
                            self.col_w - self.inset * 2.0,
                            self.row_h - self.inset * 2.0,
                            [self.radius; 4],
                        )],
                        color: bg.clone(),
                    });
                }
                out.push(text(
                    &cell.text,
                    col_x(c) + self.col_w / 2.0,
                    mid,
                    cell_font.clone(),
                    &cell.fg,
                    TextAlign::Center,
                ));
            }
        }
        out
    }

    /// 月報酬率：`months` 是（年, 月 1–12, 報酬 %）；報酬 None＝策略還沒開始交易的月份，印「—」；沒給的月份是空格。
    /// 新的年在上面。底色：漲紅跌綠，|報酬| 0～40% 對到濃度 0.15～0.8；|報酬| 超過 10% 字用白的；
    /// 跟色塊分不開（對比不到 4.5）就改用黑或白裡分得開的那個。
    pub fn monthly_returns(dark: bool, width: f64, months: &[(i32, u32, Option<f64>)]) -> Self {
        let page = page(dark);
        let (fg, muted) = if dark {
            ("rgb(250, 250, 250)", "135, 135, 135")
        } else {
            ("rgb(9, 9, 11)", "113, 113, 122")
        };
        let mut years: Vec<i32> = months.iter().map(|m| m.0).collect();
        years.sort_unstable_by(|a, b| b.cmp(a));
        years.dedup();
        let cells = years
            .iter()
            .map(|y| {
                (1..=12)
                    .map(|mo| {
                        let (_, _, ret) = months.iter().find(|m| m.0 == *y && m.1 == mo)?;
                        Some(match ret {
                            None => GridCell {
                                text: "—".into(),
                                bg: None,
                                fg: format!("rgba({muted}, 0.3)"),
                            },
                            Some(r) => {
                                let a = 0.15 + r.abs().min(40.0) / 40.0 * 0.65;
                                let a = number_to_string(a);
                                let bg = if *r > 0.0 {
                                    Some(format!("rgba(239, 83, 80, {a})"))
                                } else if *r < 0.0 {
                                    Some(format!("rgba(38, 166, 154, {a})"))
                                } else {
                                    None
                                };
                                let ink = if r.abs() > 10.0 { "#ffffff" } else { fg };
                                GridCell {
                                    fg: readable(ink, bg.as_deref().unwrap_or("transparent"), page),
                                    text: format!(
                                        "{}{}%",
                                        if *r >= 0.0 { "+" } else { "" },
                                        to_fixed(*r, 1)
                                    ),
                                    bg,
                                }
                            }
                        })
                    })
                    .collect()
            })
            .collect();
        // 年那欄 w-10；10px 字一行 15；格子 py-0.5＋td py-0.5、px-0.5
        Self {
            cols: (1..=12).map(|m| format!("{m}月")).collect(),
            rows: years.iter().map(|y| y.to_string()).collect(),
            cells,
            label_w: 40.0,
            col_w: ((width - 40.0) / 12.0).max(0.0),
            head_h: 15.0,
            row_h: 23.0,
            inset: 2.0,
            radius: 4.0,
            font_size: 10.0,
            col_font: make_font(10.0, SANS, None),
            col_color: format!("rgba({muted}, 0.6)"),
            row_font: make_font(10.0, MONO, None),
            row_color: format!("rgb({muted})"),
            label_pad: 0.0,
        }
    }

    /// 相關係數矩陣：`matrix[列][欄]`，None 印「--」。正相關綠、負相關紅（網站這頁的配色，不是漲跌色），
    /// 濃度照 |值|；|值| 超過 0.6 字加深。每欄至少 56 寬，`width` 夠就平分。
    pub fn correlation(
        dark: bool,
        width: f64,
        assets: &[String],
        matrix: &[Vec<Option<f64>>],
    ) -> Self {
        let n = assets.len().max(1) as f64;
        let cells = matrix
            .iter()
            .map(|row| {
                row.iter()
                    .map(|v| {
                        let k = v.map_or(0.0, |v| v.abs().min(1.0));
                        let (pos, neg, alpha, none_bg, none_fg, strong, normal) = if dark {
                            (
                                "34, 197, 94",
                                "239, 68, 68",
                                0.7,
                                "#374151",
                                "#6b7280",
                                "#f9fafb",
                                "#d1d5db",
                            )
                        } else {
                            (
                                "22, 163, 74",
                                "220, 38, 38",
                                0.5,
                                "#f3f4f6",
                                "#9ca3af",
                                "#111827",
                                "#374151",
                            )
                        };
                        Some(match v {
                            None => GridCell {
                                text: "--".into(),
                                bg: Some(none_bg.into()),
                                fg: none_fg.into(),
                            },
                            Some(v) => {
                                let bg = format!(
                                    "rgba({}, {})",
                                    if *v > 0.0 { pos } else { neg },
                                    number_to_string(k * alpha)
                                );
                                let ink = if k > 0.6 { strong } else { normal };
                                GridCell {
                                    text: to_fixed(*v, 2),
                                    fg: readable(ink, &bg, page(dark)),
                                    bg: Some(bg),
                                }
                            }
                        })
                    })
                    .collect()
            })
            .collect();
        let fg = if dark {
            "rgb(250, 250, 250)"
        } else {
            "rgb(9, 9, 11)"
        };
        // text-xs 一行 16＋p-1.5 上下；列名 min-w 80
        Self {
            cols: assets.to_vec(),
            rows: assets.to_vec(),
            cells,
            label_w: 80.0,
            col_w: ((width - 80.0) / n).max(56.0),
            head_h: 28.0,
            row_h: 28.0,
            inset: 0.5,
            radius: 0.0,
            font_size: 12.0,
            col_font: make_font(12.0, SANS, Some("600")),
            col_color: fg.into(),
            row_font: make_font(12.0, SANS, Some("600")),
            row_color: fg.into(),
            label_pad: 6.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(g: &CellGrid, r: usize, c: usize) -> (&str, Option<&str>, &str) {
        let x = g.cells[r][c].as_ref().unwrap();
        (x.text.as_str(), x.bg.as_deref(), x.fg.as_str())
    }

    #[test]
    fn monthly_returns_newest_year_first_and_color_by_size() {
        let g = CellGrid::monthly_returns(
            true,
            400.0,
            &[
                (2025, 12, Some(20.0)),
                (2026, 1, Some(-4.0)),
                (2026, 2, Some(0.0)),
                (2026, 3, None),
                (2026, 4, Some(55.0)),
            ],
        );
        assert_eq!(g.rows, ["2026", "2025"]);
        assert_eq!(g.cols[11], "12月");
        // 0.15 + 4/40 × 0.65 = 0.215
        assert_eq!(
            cell(&g, 0, 0),
            (
                "-4.0%",
                Some("rgba(38, 166, 154, 0.215)"),
                "rgb(250, 250, 250)"
            )
        );
        assert_eq!(cell(&g, 0, 1), ("+0.0%", None, "rgb(250, 250, 250)"));
        assert_eq!(cell(&g, 0, 2), ("—", None, "rgba(135, 135, 135, 0.3)"));
        // 超過 40% 濃度封頂 0.8；超過 10% 白字
        assert_eq!(
            cell(&g, 0, 3),
            ("+55.0%", Some("rgba(239, 83, 80, 0.8)"), "#ffffff")
        );
        assert_eq!(
            cell(&g, 1, 11),
            ("+20.0%", Some("rgba(239, 83, 80, 0.475)"), "#ffffff")
        );
        assert!(g.cells[0][4].is_none() && g.cells[1][0].is_none());
        // 欄寬 (400 − 40) / 12 = 30；第 2 列第 12 欄的色塊
        assert_eq!((g.width(), g.height()), (400.0, 15.0 + 2.0 * 23.0));
        let out = g.render();
        let last_fill = out
            .iter()
            .rev()
            .find_map(|p| match p {
                Prim::Fill { path, .. } => Some(path[0]),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            last_fill,
            PathOp::RoundRect(
                40.0 + 11.0 * 30.0 + 2.0,
                15.0 + 23.0 + 2.0,
                26.0,
                19.0,
                [4.0; 4]
            )
        );
        let Some(Prim::Text { text, x, y, .. }) = out.last() else {
            panic!()
        };
        assert_eq!((text.as_str(), *x, *y), ("+20.0%", 385.0, 49.5));
        assert_eq!(g.hit(385.0, 49.5), Some((1, 11)));
        assert_eq!(g.hit(20.0, 49.5), None); // 年那欄
        assert_eq!(g.hit(385.0, 10.0), None); // 表頭
        assert_eq!(g.hit(385.0, 70.0), None); // 表外
    }

    #[test]
    fn correlation_colors_by_sign_and_strength() {
        let a = ["2330".to_string(), "0050".to_string()];
        let m = vec![vec![Some(1.0), Some(-0.5)], vec![Some(0.3), None]];
        let g = CellGrid::correlation(true, 300.0, &a, &m);
        assert_eq!(
            cell(&g, 0, 0),
            ("1.00", Some("rgba(34, 197, 94, 0.7)"), "#000000")
        );
        assert_eq!(
            cell(&g, 0, 1),
            ("-0.50", Some("rgba(239, 68, 68, 0.35)"), "#d1d5db")
        );
        assert_eq!(cell(&g, 1, 1), ("--", Some("#374151"), "#6b7280"));
        let l = CellGrid::correlation(false, 300.0, &a, &m);
        assert_eq!(
            cell(&l, 1, 0),
            ("0.30", Some("rgba(22, 163, 74, 0.15)"), "#374151")
        );
        // 寬夠：(300 − 80) / 2 = 110；不夠：每欄 56
        assert_eq!(g.col_w, 110.0);
        assert_eq!(CellGrid::correlation(true, 100.0, &a, &m).col_w, 56.0);
        assert_eq!(g.hit(80.0 + 120.0, 28.0 + 30.0), Some((1, 1)));
    }
}
