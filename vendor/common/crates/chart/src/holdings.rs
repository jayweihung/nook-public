//! 持倉熱力圖，照網站 `pages/portfolio/HoldingsHeatmap.tsx`＋`heatmapCells.ts`＋`treemapLayout.ts`：
//! 面積＝佔持倉、顏色＝今日漲跌%（±0.5／2／5% 分四級），點格子開個股。網站是 DOM（絕對定位的 div、flex 置中、
//! leading-tight），這裡照 Tailwind 的值換成座標。座標是 CSS 像素，原點在圖左上角。
//! shortcut: 沒有 hover 變亮（brightness-125）和下面那排圖例，App 自己畫；漲跌 % 由後端給（網站前端用 WS 價格算）
use crate::helpers::js::{number_to_string, to_fixed};
use crate::render::text::{make_font, measure_text, TextMeasurer};
use crate::render::{PathOp, Prim, TextAlign, TextBaseline};

const SANS: &str = "\"Inter Variable\", system-ui, sans-serif";
const MONO: &str = "\"JetBrains Mono Variable\", \"Roboto Mono Variable\", monospace";
/// 格子間隔、rounded-sm、最小格子面積（約一個手指點得到、放得下 4 位數代號）
const GAP: f64 = 2.0;
const RADIUS: f64 = 4.0;
pub const MIN_CELL_AREA: f64 = 40.0 * 28.0;
/// leading-tight
const LEADING: f64 = 1.25;

#[derive(Clone, Debug, PartialEq)]
pub struct HoldingCell {
    pub code: String,
    pub name: String,
    /// 佔持倉 %（跟清單一樣）
    pub weight: f64,
    /// 今日漲跌 %；沒有參考價（美股）是 None
    pub change_pct: Option<f64>,
}

pub struct HoldingsHeatmap {
    pub width: f64,
    /// 網站：手機 360、電腦 288
    pub height: f64,
    pub cells: Vec<HoldingCell>,
    /// 週末、假日、盤前：全部灰、格內寫佔持倉
    pub non_trading: bool,
    pub dark: bool,
}

/// 一格的位置（已扣掉間隔）；`index` 是 `cells` 的索引
#[derive(Clone, Debug, PartialEq)]
pub struct HoldingRect {
    pub index: usize,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// heatTone：(方向 1 漲／-1 跌／0 平, 級數 0–3)。四捨五入是 0.00% 的算平
fn tone(pct: Option<f64>) -> (i8, usize) {
    match pct {
        Some(p) if p.is_finite() && p.abs() >= 0.005 => {
            let a = p.abs();
            let level = if a < 0.5 {
                0
            } else if a < 2.0 {
                1
            } else if a < 5.0 {
                2
            } else {
                3
            };
            (if p > 0.0 { 1 } else { -1 }, level)
        }
        _ => (0, 0),
    }
}

/// pctLabel：沒有參考價「–」（en dash，跟 App 的 qt_core::NA 一樣；網站是「—」，JetBrains Mono 的「—」佔滿整格，小字像底線），平的「0.00%」（不會有 -0.00%）
fn pct_label(pct: Option<f64>) -> String {
    match pct {
        Some(p) if p.is_finite() => match tone(pct).0 {
            0 => "0.00%".into(),
            d => format!("{}{}%", if d > 0 { "+" } else { "-" }, to_fixed(p.abs(), 2)),
        },
        _ => "–".into(),
    }
}

/// weightText：`${+w.toFixed(2)}%`（去掉多的 0）
fn weight_text(w: f64) -> String {
    format!("{}%", number_to_string(to_fixed(w, 2).parse().unwrap_or(w)))
}

/// labelLevel：3 代號＋名稱＋%、2 代號＋%、1 只有代號、0 不寫
fn label_level(w: f64, h: f64) -> u8 {
    if w >= 88.0 && h >= 52.0 {
        3
    } else if w >= 52.0 && h >= 34.0 {
        2
    } else if w >= 28.0 && h >= 16.0 {
        1
    } else {
        0
    }
}

/// worstRatio
fn worst(row: &[(usize, f64)], side: f64) -> f64 {
    let sum: f64 = row.iter().map(|r| r.1).sum();
    let max = row.iter().map(|r| r.1).fold(f64::NEG_INFINITY, f64::max);
    let min = row.iter().map(|r| r.1).fold(f64::INFINITY, f64::min);
    let (s2, side2) = (sum * sum, side * side);
    (side2 * max / s2).max(s2 / (side2 * min))
}

/// treemapLayout squarify：值大到小（一樣大照原順序），寬 ≥ 高就沿左邊排一欄、不然沿上面排一列
fn squarify(items: &[(usize, f64)], width: f64, height: f64) -> Vec<HoldingRect> {
    let mut valid: Vec<(usize, f64)> = items
        .iter()
        .copied()
        .filter(|i| i.1.is_finite() && i.1 > 0.0)
        .collect();
    let total: f64 = valid.iter().map(|i| i.1).sum();
    if width <= 0.0 || height <= 0.0 || total <= 0.0 {
        return Vec::new();
    }
    valid.sort_by(|a, b| b.1.total_cmp(&a.1));
    let scale = width * height / total;
    let sized: Vec<(usize, f64)> = valid.iter().map(|&(k, v)| (k, v * scale)).collect();
    let (mut x, mut y, mut w, mut h) = (0.0, 0.0, width, height);
    let mut out = Vec::new();
    let mut place = |row: &[(usize, f64)], x: &mut f64, y: &mut f64, w: &mut f64, h: &mut f64| {
        let sum: f64 = row.iter().map(|r| r.1).sum();
        if *w >= *h {
            let thick = sum / *h;
            let mut cy = *y;
            for &(index, area) in row {
                let rh = area / thick;
                out.push(HoldingRect {
                    index,
                    x: *x,
                    y: cy,
                    w: thick,
                    h: rh,
                });
                cy += rh;
            }
            *x += thick;
            *w -= thick;
        } else {
            let thick = sum / *w;
            let mut cx = *x;
            for &(index, area) in row {
                let rw = area / thick;
                out.push(HoldingRect {
                    index,
                    x: cx,
                    y: *y,
                    w: rw,
                    h: thick,
                });
                cx += rw;
            }
            *y += thick;
            *h -= thick;
        }
    };
    let mut row: Vec<(usize, f64)> = Vec::new();
    let mut i = 0;
    while i < sized.len() {
        let side = w.min(h);
        let mut next = row.clone();
        next.push(sized[i]);
        if row.is_empty() || worst(&next, side) <= worst(&row, side) {
            row = next;
            i += 1;
        } else {
            place(&row, &mut x, &mut y, &mut w, &mut h);
            row.clear();
        }
    }
    if !row.is_empty() {
        place(&row, &mut x, &mut y, &mut w, &mut h);
    }
    out
}

/// 太長截掉尾巴加「…」（CSS truncate）
fn truncate(m: &dyn TextMeasurer, s: &str, font: &str, max: f64) -> String {
    if measure_text(m, s, font) <= max {
        return s.into();
    }
    let mut out = String::new();
    for c in s.chars() {
        let mut t = out.clone();
        t.push(c);
        t.push('…');
        if measure_text(m, &t, font) > max {
            break;
        }
        out.push(c);
    }
    out + "…"
}

struct Colors {
    up: (u8, u8, u8),
    down: (u8, u8, u8),
    surface2: &'static str,
    foreground: &'static str,
    muted: &'static str,
}

/// index.css（淺色 :root、深色 .dark）
fn colors(dark: bool) -> Colors {
    if dark {
        Colors {
            up: (239, 83, 80),
            down: (38, 166, 154),
            surface2: "#141416",
            foreground: "rgb(250, 250, 250)",
            muted: "rgb(135, 135, 135)",
        }
    } else {
        Colors {
            up: (220, 38, 38),
            down: (22, 163, 74),
            surface2: "#f7f7f8",
            foreground: "rgb(9, 9, 11)",
            muted: "rgb(113, 113, 122)",
        }
    }
}

impl HoldingsHeatmap {
    /// 每一格的位置，照畫的順序（佔持倉大到小）。佔持倉 ≤ 0（融券）的不列入（網站下面寫「N 檔市值 ≤ 0 不列入」）
    pub fn layout(&self) -> Vec<HoldingRect> {
        let area = self.width * self.height;
        // layoutItems：四捨五入到 0.1% 才不會每跳一次價就重排；太小的撐到 MIN_CELL_AREA
        let floor = if area > 0.0 {
            100.0 * MIN_CELL_AREA / area
        } else {
            0.0
        };
        let items: Vec<(usize, f64)> = (self.cells.iter().enumerate())
            .filter(|(_, c)| c.weight > 0.0)
            .map(|(i, c)| (i, ((c.weight * 10.0).round() / 10.0).max(floor)))
            .collect();
        squarify(&items, self.width, self.height)
            .into_iter()
            .map(|r| HoldingRect {
                w: (r.w - GAP).max(0.0),
                h: (r.h - GAP).max(0.0),
                ..r
            })
            .collect()
    }

    /// 佔持倉 ≤ 0 沒畫的檔數
    pub fn excluded(&self) -> usize {
        self.cells
            .iter()
            .filter(|c| c.weight <= 0.0 || c.weight.is_nan())
            .count()
    }

    /// 游標下是哪一格（`cells` 的索引）
    pub fn hit(&self, x: f64, y: f64) -> Option<usize> {
        self.layout()
            .into_iter()
            .find(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
            .map(|r| r.index)
    }

    pub fn render(&self, m: &dyn TextMeasurer) -> Vec<Prim> {
        let c = colors(self.dark);
        let mut out = Vec::new();
        for r in self.layout() {
            let cell = &self.cells[r.index];
            let (dir, level) = tone(cell.change_pct);
            // ink＝名字和 % 的字色。有漲跌底色的格子跟代號同一個前景色（紅底紅字、紅底灰字看不清）
            let (bg, ink, bold) = if self.non_trading || dir == 0 {
                (c.surface2.to_string(), c.muted, false)
            } else {
                let (cr, cg, cb) = if dir > 0 { c.up } else { c.down };
                let alpha = [0.1, 0.2, 0.35, 0.5][level];
                (
                    format!("rgba({cr}, {cg}, {cb}, {alpha})"),
                    c.foreground,
                    level >= 2,
                )
            };
            out.push(Prim::Fill {
                path: vec![PathOp::RoundRect(r.x, r.y, r.w, r.h, [RADIUS; 4])],
                color: bg,
            });
            let lvl = label_level(r.w, r.h);
            if lvl == 0 {
                continue;
            }
            let size = if r.w >= 160.0 && r.h >= 96.0 {
                14.0
            } else {
                12.0
            };
            let value = if self.non_trading {
                weight_text(cell.weight)
            } else {
                pct_label(cell.change_pct)
            };
            let mut lines: Vec<(String, String, f64, String)> = vec![(
                cell.code.clone(),
                make_font(size, MONO, Some("500")),
                size,
                c.foreground.into(),
            )];
            if lvl == 3 && !cell.name.is_empty() {
                let font = make_font(10.0, SANS, None);
                let name = truncate(m, &cell.name, &font, r.w - 8.0);
                lines.push((name, font, 10.0, ink.into()));
            }
            if lvl >= 2 {
                let font = make_font(size, MONO, bold.then_some("600"));
                lines.push((value, font, size, ink.into()));
            }
            // flex-col 置中，每行高 字級 × 1.25
            let total: f64 = lines.iter().map(|l| l.2 * LEADING).sum();
            let mut top = r.y + (r.h - total) / 2.0;
            for (text, font, fs, color) in lines {
                out.push(Prim::Text {
                    text,
                    x: r.x + r.w / 2.0,
                    y: top + fs * LEADING / 2.0,
                    font,
                    color,
                    align: TextAlign::Center,
                    baseline: TextBaseline::Middle,
                });
                top += fs * LEADING;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers::color::{page, readable};
    use crate::render::text::FixedWidthMeasurer;

    #[test]
    fn cell_text_is_readable_on_every_level() {
        for dark in [true, false] {
            let pcts = [0.0, 0.2, 1.0, 3.0, 6.0, -0.2, -1.0, -3.0, -6.0];
            let map = HoldingsHeatmap {
                width: 900.0,
                height: 600.0,
                cells: pcts
                    .iter()
                    .map(|&p| HoldingCell {
                        code: "2330".into(),
                        name: "台積電".into(),
                        weight: 100.0 / pcts.len() as f64,
                        change_pct: Some(p),
                    })
                    .collect(),
                non_trading: false,
                dark,
            };
            let mut fill = String::new();
            let mut seen = 0;
            for p in map.render(&FixedWidthMeasurer) {
                match p {
                    Prim::Fill { color, .. } => fill = color,
                    Prim::Text { text, color, .. } => {
                        assert_eq!(
                            readable(&color, &fill, page(dark)),
                            color,
                            "{text} {color} on {fill} dark={dark}"
                        );
                        seen += 1;
                    }
                    _ => {}
                }
            }
            assert_eq!(seen, pcts.len() * 3, "每格代號、名字、% 都要畫到");
        }
    }
}
