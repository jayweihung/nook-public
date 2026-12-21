//! Horizon chart：很多條有正有負的數列（各類股的資金流向、每種法人的買賣超）一列一條疊著比。每列很矮，把值切成幾層，
//! 超過一層的部分折回來從底部再畫一次、顏色疊深一層；負值翻到上面來、用跌色。同樣的高度能放更多條，看得出誰在放大、
//! 哪裡轉向；讀不出精確數字，所以要配 `hit` 做滑過提示。
//! 網站沒有這張圖（2026-12-03 jay 同意先在 App 試一頁）。做法照一般的 horizon chart（Heer 等 2009 的 mirror 版）。
//!
//! 座標是 CSS 像素，原點在圖左上角。每個值一格直條（不內插），格寬＝圖區寬 ÷ 點數。
use crate::render::text::make_font;
use crate::render::{Prim, TextAlign, TextBaseline};

const SANS: &str = "\"Inter Variable\", system-ui, sans-serif";
/// 每疊一層的不透明度：三層疊起來約 0.73
const LAYER_ALPHA: f64 = 0.35;

#[derive(Clone, Debug, PartialEq)]
pub struct HorizonRow {
    pub label: String,
    /// 舊到新；None 那格不畫
    pub values: Vec<Option<f64>>,
}

pub struct Horizon {
    pub width: f64,
    pub rows: Vec<HorizonRow>,
    /// 每列高（建議 20～28）和列距
    pub row_h: f64,
    pub gap: f64,
    /// 左邊名稱欄寬
    pub label_w: f64,
    /// 切幾層（建議 3）
    pub layers: usize,
    /// true：所有列用同一個上限（比大小）；false：每列用自己的最大值（比形狀）
    pub shared_scale: bool,
    pub dark: bool,
}

impl Horizon {
    pub fn height(&self) -> f64 {
        let n = self.rows.len() as f64;
        (n * self.row_h + (n - 1.0).max(0.0) * self.gap).max(0.0)
    }

    fn max_abs(row: &HorizonRow) -> f64 {
        row.values
            .iter()
            .flatten()
            .filter(|v| v.is_finite())
            .fold(0.0, |m, v| m.max(v.abs()))
    }

    /// 第 `r` 列的上限（滿三層的值）
    pub fn scale_of(&self, r: usize) -> f64 {
        if self.shared_scale {
            self.rows.iter().map(Self::max_abs).fold(0.0, f64::max)
        } else {
            self.rows.get(r).map_or(0.0, Self::max_abs)
        }
    }

    fn col_w(&self, r: usize) -> f64 {
        let n = self.rows[r].values.len().max(1) as f64;
        (self.width - self.label_w).max(0.0) / n
    }

    /// 游標在哪一列的第幾個值
    pub fn hit(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        if x < self.label_w || x >= self.width || y < 0.0 {
            return None;
        }
        let pitch = self.row_h + self.gap;
        let r = (y / pitch) as usize;
        if r >= self.rows.len() || y - r as f64 * pitch >= self.row_h {
            return None;
        }
        let i = ((x - self.label_w) / self.col_w(r)) as usize;
        (i < self.rows[r].values.len()).then_some((r, i))
    }

    pub fn render(&self) -> Vec<Prim> {
        let (up, down, muted) = if self.dark {
            ("239, 83, 80", "38, 166, 154", "rgb(135, 135, 135)")
        } else {
            ("220, 38, 38", "22, 163, 74", "rgb(113, 113, 122)")
        };
        let layers = self.layers.max(1);
        let mut out = Vec::new();
        for (r, row) in self.rows.iter().enumerate() {
            let top = r as f64 * (self.row_h + self.gap);
            out.push(Prim::Text {
                text: row.label.clone(),
                x: 0.0,
                y: top + self.row_h / 2.0,
                font: make_font(11.0, SANS, None),
                color: muted.into(),
                align: TextAlign::Left,
                baseline: TextBaseline::Middle,
            });
            let max = self.scale_of(r);
            if max <= 0.0 {
                continue;
            }
            let step = max / layers as f64;
            let w = self.col_w(r);
            for (i, v) in row.values.iter().enumerate() {
                let Some(v) = v.filter(|v| v.is_finite()) else {
                    continue;
                };
                let color = format!("rgba({}, {LAYER_ALPHA})", if v > 0.0 { up } else { down });
                for k in 0..layers {
                    // 這一層蓋到多高：值在這層裡佔的比例
                    let f = ((v.abs() - k as f64 * step) / step).clamp(0.0, 1.0);
                    if f <= 0.0 {
                        break;
                    }
                    let h = f * self.row_h;
                    out.push(Prim::Rect {
                        x: self.label_w + i as f64 * w,
                        // 正的從底往上長；負的翻上來，從頂往下長
                        y: if v > 0.0 { top + self.row_h - h } else { top },
                        w,
                        h,
                        color: color.clone(),
                    });
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chart(shared: bool) -> Horizon {
        Horizon {
            width: 160.0,
            rows: vec![
                HorizonRow {
                    label: "半導體".into(),
                    values: vec![Some(30.0), Some(-75.0), None, Some(90.0)],
                },
                HorizonRow {
                    label: "金融".into(),
                    values: vec![Some(9.0), Some(0.0)],
                },
            ],
            row_h: 24.0,
            gap: 2.0,
            label_w: 40.0,
            layers: 3,
            shared_scale: shared,
            dark: true,
        }
    }

    fn rects(out: &[Prim]) -> Vec<(f64, f64, f64, f64, &str)> {
        out.iter()
            .filter_map(|p| match p {
                Prim::Rect { x, y, w, h, color } => Some((*x, *y, *w, *h, color.as_str())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn folds_values_into_layers_and_mirrors_negatives() {
        let c = chart(true);
        let out = c.render();
        let r = rects(&out);
        let (up, down) = ("rgba(239, 83, 80, 0.35)", "rgba(38, 166, 154, 0.35)");
        // 上限 90、每層 30、格寬 120/4 = 30
        assert_eq!(
            r[..7],
            [
                // 30：剛好滿第一層
                (40.0, 0.0, 30.0, 24.0, up),
                // -75：滿兩層＋第三層一半，從頂往下
                (70.0, 0.0, 30.0, 24.0, down),
                (70.0, 0.0, 30.0, 24.0, down),
                (70.0, 0.0, 30.0, 12.0, down),
                // None 跳過；90：三層全滿
                (130.0, 0.0, 30.0, 24.0, up),
                (130.0, 0.0, 30.0, 24.0, up),
                (130.0, 0.0, 30.0, 24.0, up),
            ]
        );
        // 第二列用同一個上限：9 是第一層的 0.3，從底往上 7.2；0 不畫。格寬 120/2
        assert_eq!(r.len(), 8);
        let (x, y, w, h, _) = r[7];
        assert_eq!((x, w), (40.0, 60.0));
        assert!((y - (26.0 + 24.0 - 7.2)).abs() < 1e-9 && (h - 7.2).abs() < 1e-9);
        assert_eq!(c.height(), 50.0);
    }

    #[test]
    fn per_row_scale_fills_each_row() {
        let c = chart(false);
        assert_eq!((c.scale_of(0), c.scale_of(1)), (90.0, 9.0));
        // 第二列自己的上限 9：三層全滿
        let out = c.render();
        let r = rects(&out);
        assert_eq!(r.len(), 10);
        assert_eq!(r[9], (40.0, 26.0, 60.0, 24.0, "rgba(239, 83, 80, 0.35)"));
    }

    #[test]
    fn hit_maps_cursor_to_row_and_value() {
        let c = chart(true);
        assert_eq!(c.hit(75.0, 10.0), Some((0, 1)));
        assert_eq!(c.hit(110.0, 30.0), Some((1, 1)));
        assert_eq!(c.hit(20.0, 10.0), None); // 名稱欄
        assert_eq!(c.hit(75.0, 25.0), None); // 兩列中間的縫
        assert_eq!(c.hit(75.0, 60.0), None); // 表外
    }
}
