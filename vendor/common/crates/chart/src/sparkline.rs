//! 表格裡的 30 日小走勢：照網站 `components/screener/MiniSparkline.tsx`（價量排行最後一欄，資料是 screener 的
//! `sparkline_30d`）。寬 80、高 24、線寬 1.5；最高最低撐滿上下，最後一個 ≥ 第一個用漲色、否則跌色。
use crate::render::{LineCap, PathOp, Prim};

/// 網站的寬高
pub const WIDTH: f64 = 80.0;
pub const HEIGHT: f64 = 24.0;

/// 少於 2 個價格回 None（網站改顯示「—」）。座標原點在小圖左上角，(w, h) 給 `WIDTH`、`HEIGHT` 就跟網站一樣。
pub fn mini(prices: &[f64], w: f64, h: f64, up: &str, down: &str) -> Option<Prim> {
    let (&first, &last) = (prices.first()?, prices.last()?);
    if prices.len() < 2 {
        return None;
    }
    let min = prices.iter().copied().fold(f64::INFINITY, f64::min);
    let max = prices.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let range = if max - min == 0.0 { 1.0 } else { max - min };
    let n = (prices.len() - 1) as f64;
    let path = prices
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (x, y) = (i as f64 / n * w, h - (p - min) / range * h);
            if i == 0 {
                PathOp::MoveTo(x, y)
            } else {
                PathOp::LineTo(x, y)
            }
        })
        .collect();
    Some(Prim::Stroke {
        path,
        color: if last >= first { up } else { down }.into(),
        width: 1.5,
        dash: vec![],
        cap: LineCap::Butt,
    })
}

/// 帶 0 軸的小走勢：照網站 `pages/portfolio/pnl/MiniSparkline.tsx` 開 `showZero`（已實現損益頁的累計損益）。
/// 上下範圍把 0 算進去，0 的位置畫一條虛線（`zero` 色，網站是 muted 的 20%），線頭圓的。網站預設 80×18。
/// 少於 2 個值回空的。虛線在前、走勢在後。
pub fn mini_zero(values: &[f64], w: f64, h: f64, up: &str, down: &str, zero: &str) -> Vec<Prim> {
    if values.len() < 2 {
        return Vec::new();
    }
    let min = values.iter().copied().fold(0.0, f64::min);
    let max = values.iter().copied().fold(0.0, f64::max);
    let range = if max - min == 0.0 { 1.0 } else { max - min };
    let y = |v: f64| h - (v - min) / range * h;
    let n = (values.len() - 1) as f64;
    let path = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = i as f64 / n * w;
            if i == 0 {
                PathOp::MoveTo(x, y(*v))
            } else {
                PathOp::LineTo(x, y(*v))
            }
        })
        .collect();
    let rising = values[values.len() - 1] >= values[0];
    vec![
        Prim::Stroke {
            path: vec![PathOp::MoveTo(0.0, y(0.0)), PathOp::LineTo(w, y(0.0))],
            color: zero.into(),
            width: 1.0,
            dash: vec![2.0, 2.0],
            cap: LineCap::Butt,
        },
        Prim::Stroke {
            path,
            color: if rising { up } else { down }.into(),
            width: 1.5,
            dash: vec![],
            cap: LineCap::Round,
        },
    ]
}

/// 面積小走勢：照網站 `components/charts/fundamental/SummaryCard.tsx` 的 `SvgSparkline`（基本面摘要卡）。
/// 上下各留 2px，線下面填到底；`up`、`down` 各是（線色, 填色），最後一個 ≥ 第一個用 `up`。網站高 24、寬跟卡片。
/// 少於 2 個值回空的。填色在前、線在後。
pub fn area(values: &[f64], w: f64, h: f64, up: (&str, &str), down: (&str, &str)) -> Vec<Prim> {
    const PAD: f64 = 2.0;
    if values.len() < 2 {
        return Vec::new();
    }
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let range = if max - min == 0.0 { 1.0 } else { max - min };
    let n = (values.len() - 1) as f64;
    let line: Vec<PathOp> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let (x, y) = (i as f64 / n * w, PAD + (max - v) / range * (h - PAD * 2.0));
            if i == 0 {
                PathOp::MoveTo(x, y)
            } else {
                PathOp::LineTo(x, y)
            }
        })
        .collect();
    let (stroke, fill) = if values[values.len() - 1] >= values[0] {
        up
    } else {
        down
    };
    let mut closed = line.clone();
    closed.extend([PathOp::LineTo(w, h), PathOp::LineTo(0.0, h)]);
    vec![
        Prim::Fill {
            path: closed,
            color: fill.into(),
        },
        Prim::Stroke {
            path: line,
            color: stroke.into(),
            width: 1.5,
            dash: vec![],
            cap: LineCap::Butt,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_to_box_and_colors_by_first_last() {
        let Some(Prim::Stroke { path, color, .. }) =
            mini(&[10.0, 12.0, 11.0], 80.0, 24.0, "up", "down")
        else {
            panic!()
        };
        assert_eq!(color, "up");
        assert_eq!(
            path,
            vec![
                PathOp::MoveTo(0.0, 24.0),
                PathOp::LineTo(40.0, 0.0),
                PathOp::LineTo(80.0, 12.0)
            ]
        );
        let Some(Prim::Stroke { path, color, .. }) =
            mini(&[5.0, 5.0, 4.0], 80.0, 24.0, "up", "down")
        else {
            panic!()
        };
        assert_eq!(color, "down");
        assert_eq!(path[0], PathOp::MoveTo(0.0, 0.0)); // 撐滿：最高貼頂
                                                       // 全部一樣：range 當 1，貼底
        let Some(Prim::Stroke { path, color, .. }) = mini(&[7.0, 7.0], 80.0, 24.0, "up", "down")
        else {
            panic!()
        };
        assert_eq!(
            (color.as_str(), path[1]),
            ("up", PathOp::LineTo(80.0, 24.0))
        );
        assert!(mini(&[7.0], 80.0, 24.0, "up", "down").is_none());
        assert!(mini(&[], 80.0, 24.0, "up", "down").is_none());
    }

    #[test]
    fn mini_zero_includes_zero_in_range() {
        // 全是正的：0 在最底，不是最小值在最底
        let out = mini_zero(&[10.0, 20.0, 15.0], 80.0, 18.0, "up", "down", "z");
        let [Prim::Stroke {
            path: zero,
            dash,
            color: zc,
            ..
        }, Prim::Stroke {
            path, color, cap, ..
        }] = &out[..]
        else {
            panic!()
        };
        assert_eq!(
            zero,
            &vec![PathOp::MoveTo(0.0, 18.0), PathOp::LineTo(80.0, 18.0)]
        );
        assert_eq!((dash.as_slice(), zc.as_str()), (&[2.0, 2.0][..], "z"));
        assert_eq!(
            path,
            &vec![
                PathOp::MoveTo(0.0, 9.0),
                PathOp::LineTo(40.0, 0.0),
                PathOp::LineTo(80.0, 4.5)
            ]
        );
        assert_eq!((color.as_str(), *cap), ("up", LineCap::Round));
        // 有正有負：0 軸在中間
        let out = mini_zero(&[5.0, -15.0], 80.0, 20.0, "up", "down", "z");
        let Prim::Stroke { path, .. } = &out[0] else {
            panic!()
        };
        assert_eq!(path[0], PathOp::MoveTo(0.0, 5.0));
        let Prim::Stroke { color, .. } = &out[1] else {
            panic!()
        };
        assert_eq!(color, "down");
        assert!(mini_zero(&[1.0], 80.0, 18.0, "up", "down", "z").is_empty());
    }

    #[test]
    fn area_pads_and_closes_to_bottom() {
        let out = area(&[1.0, 3.0, 2.0], 100.0, 24.0, ("ul", "uf"), ("dl", "df"));
        let [Prim::Fill {
            path: fill,
            color: fc,
        }, Prim::Stroke { path, color, .. }] = &out[..]
        else {
            panic!()
        };
        assert_eq!(
            path,
            &vec![
                PathOp::MoveTo(0.0, 22.0),
                PathOp::LineTo(50.0, 2.0),
                PathOp::LineTo(100.0, 12.0)
            ]
        );
        assert_eq!(
            fill[3..],
            [PathOp::LineTo(100.0, 24.0), PathOp::LineTo(0.0, 24.0)]
        );
        assert_eq!((color.as_str(), fc.as_str()), ("ul", "uf"));
        let out = area(&[3.0, 1.0], 100.0, 24.0, ("ul", "uf"), ("dl", "df"));
        let Prim::Fill { color, .. } = &out[0] else {
            panic!()
        };
        assert_eq!(color, "df");
        assert!(area(&[3.0], 100.0, 24.0, ("ul", "uf"), ("dl", "df")).is_empty());
    }
}
