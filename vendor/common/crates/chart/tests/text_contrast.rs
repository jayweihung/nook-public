//! 字在自己那格底色上的對比要 4.5 以上（WCAG），深淺兩套都掃。「—」「--」這種空值記號刻意淡，不算。
use common_chart::grid::CellGrid;
use common_chart::helpers::color::parse_color;
use common_chart::pnl::Trifecta;
use common_chart::render::Prim;

fn over(top: &str, base: [f64; 3]) -> [f64; 3] {
    let t = parse_color(top).unwrap();
    std::array::from_fn(|i| t[i] * t[3] + base[i] * (1.0 - t[3]))
}

fn ratio(fg: &str, fill: &str, page: [f64; 3]) -> f64 {
    let bg = over(fill, page);
    let l = |c: [f64; 3]| {
        let f = |v: f64| {
            let v = v / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
    };
    let (a, b) = (l(over(fg, bg)), l(bg));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

const PAGES: [(bool, [f64; 3]); 2] = [(true, [9.0, 9.0, 11.0]), (false, [255.0; 3])];

fn check(g: &CellGrid, page: [f64; 3]) {
    for c in g.cells.iter().flatten().flatten() {
        if c.text == "—" || c.text == "--" {
            continue;
        }
        let r = ratio(&c.fg, c.bg.as_deref().unwrap_or("transparent"), page);
        assert!(r >= 4.5, "{} {} 在 {:?}：{r:.2}", c.text, c.fg, c.bg);
    }
}

#[test]
fn monthly_returns_and_correlation() {
    for (dark, page) in PAGES {
        for r in -60..=60 {
            let months = [(2026, 1, Some(r as f64))];
            check(&CellGrid::monthly_returns(dark, 600.0, &months), page);
        }
        for v in -20..=20 {
            let m = [vec![Some(v as f64 / 20.0)]];
            check(
                &CellGrid::correlation(dark, 300.0, &["a".to_string()], &m),
                page,
            );
        }
    }
}

#[test]
fn trifecta_scores() {
    for (dark, page) in PAGES {
        for score in 0..=6 {
            let prims = Trifecta {
                width: 200.0,
                consistency: score,
                win: score,
                pl: score,
                dark,
            }
            .render();
            let fills: Vec<&str> = prims
                .iter()
                .filter_map(|p| match p {
                    Prim::Fill { color, .. } => Some(color.as_str()),
                    _ => None,
                })
                .collect();
            let texts = prims.iter().filter_map(|p| match p {
                Prim::Text { text, color, .. } => Some((text, color)),
                _ => None,
            });
            // 前三個字在各自的三角形上，總分和「/ 18」在中間那塊
            for (i, (text, color)) in texts.enumerate() {
                let r = ratio(color, fills[i.min(3)], page);
                assert!(r >= 4.5, "{dark} 分數 {score} 的 {text} {color}：{r:.2}");
            }
        }
    }
}
