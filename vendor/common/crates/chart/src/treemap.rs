//! 矩形樹圖：照 plotly.js 3.3.0 的 treemap trace（`traces/treemap/partition.js`＝d3-hierarchy 1.1.9 的 treemap＋
//! squarify、`draw_descendants.js`、`plot_one.js` 的 toMoveInsideSlice＋`bar/plot.js` toMoveInsideBar）。設定照網站
//! 指數貢獻 `SectorContributionTreemap`：只有一層（parents 全 ''，plotly 補一個看不見的根）、面積＝|點數|、
//! textinfo label+text、白字 13px、框線透明、margin 0。
//!
//! 座標都是 CSS 像素，原點在整張圖左上角。看不見的東西不出 Prim：根（透明）、透明框線。
use crate::heatmap::{ARIAL_ASCENT, ARIAL_DESCENT, LINE_SPACING};
use crate::helpers::color::{contrast_colors, parse_color};
use crate::helpers::js::to_fixed;
use crate::render::text::{make_font, measure_text, TextMeasurer};
use crate::render::{PathOp, Prim, TextAlign, TextBaseline};
use crate::sankey::ContribSector;

/// plotly 預設字型（網站 baseLayout 沒改 family）
const FONT_FAMILY: &str = "\"Open Sans\", verdana, arial, sans-serif";
/// 網站 textfont
const FONT_SIZE: f64 = 13.0;
const FONT_COLOR: &str = "#ffffff";
/// treemap defaults：headerSize = 字級×2；根的 marker.pad 上 headerSize、左右下 headerSize/4
const PAD_T: f64 = FONT_SIZE * 2.0;
const PAD_SIDE: f64 = FONT_SIZE / 2.0;
/// tiling.pad（塊和塊的間隔）、bar/constants TEXTPAD
const PAD_INNER: f64 = 3.0;
const TEXTPAD: f64 = 3.0;
/// 網站 buildTreemap：|點數| 小於這個的類股不畫；focus 時其他類股的不透明度
const SECTOR_MIN_POINTS: f64 = 0.5;
const FADED_ALPHA: f64 = 0.22;

#[derive(Clone, Debug, PartialEq)]
pub struct TreemapItem {
    /// 第一行字（類股名），點了切 focus 用的也是它
    pub label: String,
    /// 面積
    pub value: f64,
    pub color: String,
    /// 第二行字
    pub text: String,
}

pub struct Treemap {
    pub width: f64,
    pub height: f64,
    pub items: Vec<TreemapItem>,
    pub style: TreemapStyle,
    /// 色階兩端（`industries` 才有），App 畫在右上角小色帶
    pub legend: Option<ColorLegend>,
    /// 「其他 N 個產業」灰格在 `items` 的索引
    pub other: Option<usize>,
}

/// 版面和字的樣子
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TreemapStyle {
    /// 網站 plotly：上方留標題列、字整段等比縮到放得下
    #[default]
    Plotly,
    /// App 產業排行（示意 13e）：不留標題列、塊間隔 2px；名字 Inter 粗 11px、第二行等寬 10px，左上對齊、字色看底色；
    /// 兩行放不下只寫名字，名字也放不下就不寫
    App,
}

/// 色階兩端的值（已照單位、小數位格式化）和顏色
#[derive(Clone, Debug, PartialEq)]
pub struct ColorLegend {
    pub lo: String,
    pub hi: String,
    pub lo_color: String,
    pub hi_color: String,
}

/// 產業排行一格的資料（後端給）
#[derive(Clone, Debug, PartialEq)]
pub struct IndustryTile {
    pub name: String,
    /// 面積：成交量（或佔比，只看相對大小）
    pub volume: f64,
    /// 選的指標（毛利率、ROE…）；沒有就畫灰、只寫名字
    pub metric: Option<f64>,
}

/// 後端合好的「其他」（screener group_by=industry 的 `other`）
#[derive(Clone, Debug, PartialEq)]
pub struct OtherIndustries {
    /// 併了幾個產業
    pub count: usize,
    pub volume: f64,
    pub metric: Option<f64>,
}

/// 產業排行：前幾大各一格，其他併成一格灰
pub const TOP_INDUSTRIES: usize = 14;
const APP_GAP: f64 = 2.0;
const APP_PAD: f64 = 6.0;
const APP_NAME_SIZE: f64 = 11.0;
const APP_VALUE_SIZE: f64 = 11.0;
const APP_LINE_GAP: f64 = 4.0;
const SANS: &str = "\"Inter Variable\", system-ui, sans-serif";
const MONO: &str = "\"JetBrains Mono Variable\", \"Roboto Mono Variable\", monospace";

/// 版面算好的一塊
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    /// `Treemap::items` 的索引
    pub index: usize,
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

/// d3-hierarchy treemapSquarify（ratio 1）：`nodes` 是 (索引, 值)，值大到小
fn squarify(nodes: &[(usize, f64)], mut x0: f64, mut y0: f64, x1: f64, y1: f64) -> Vec<Tile> {
    let mut out = Vec::new();
    let mut value: f64 = nodes.iter().map(|n| n.1).sum();
    let (n, mut i0, mut i1) = (nodes.len(), 0, 0);
    while i0 < n {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let mut sum;
        loop {
            sum = nodes[i1].1;
            i1 += 1;
            if sum != 0.0 || i1 >= n {
                break;
            }
        }
        let (mut min, mut max) = (sum, sum);
        let alpha = (dy / dx).max(dx / dy) / value;
        let mut beta = sum * sum * alpha;
        let mut min_ratio = (max / beta).max(beta / min);
        while i1 < n {
            let v = nodes[i1].1;
            sum += v;
            min = min.min(v);
            max = max.max(v);
            beta = sum * sum * alpha;
            let r = (max / beta).max(beta / min);
            if r > min_ratio {
                sum -= v;
                break;
            }
            min_ratio = r;
            i1 += 1;
        }
        let row = &nodes[i0..i1];
        if dx < dy {
            // treemapDice：這一列橫放在上面
            let y = if value != 0.0 {
                y0 + dy * sum / value
            } else {
                y1
            };
            let k = if sum != 0.0 { (x1 - x0) / sum } else { 0.0 };
            let mut x = x0;
            for &(index, v) in row {
                let nx = x + v * k;
                out.push(Tile {
                    index,
                    x0: x,
                    y0,
                    x1: nx,
                    y1: y,
                });
                x = nx;
            }
            y0 = y;
        } else {
            // treemapSlice：這一列直放在左邊
            let x = if value != 0.0 {
                x0 + dx * sum / value
            } else {
                x1
            };
            let k = if sum != 0.0 { (y1 - y0) / sum } else { 0.0 };
            let mut y = y0;
            for &(index, v) in row {
                let ny = y + v * k;
                out.push(Tile {
                    index,
                    x0,
                    y0: y,
                    x1: x,
                    y1: ny,
                });
                y = ny;
            }
            x0 = x;
        }
        value -= sum;
        i0 = i1;
    }
    out
}

/// d3 treemap 的 positionNode：四邊各內縮 p，縮過頭就收成中線
fn inset(a: f64, b: f64, pa: f64, pb: f64) -> (f64, f64) {
    let (a, b) = (a + pa, b - pb);
    if b < a {
        let m = (a + b) / 2.0;
        (m, m)
    } else {
        (a, b)
    }
}

impl Treemap {
    /// 每一塊的位置，照畫的順序（值大到小，一樣大照原順序）
    pub fn layout(&self) -> Vec<Tile> {
        let mut nodes: Vec<(usize, f64)> =
            self.items.iter().map(|it| it.value).enumerate().collect();
        nodes.sort_by(|a, b| b.1.total_cmp(&a.1));
        if nodes.is_empty() {
            return Vec::new();
        }
        let (half, top, side) = match self.style {
            TreemapStyle::Plotly => (PAD_INNER / 2.0, PAD_T, PAD_SIDE),
            TreemapStyle::App => (APP_GAP / 2.0, APP_GAP / 2.0, APP_GAP / 2.0),
        };
        let (x0, x1) = inset(0.0, self.width, side - half, side - half);
        let (y0, y1) = inset(0.0, self.height, top - half, side - half);
        squarify(&nodes, x0, y0, x1, y1)
            .into_iter()
            .map(|t| {
                let (x0, x1) = inset(t.x0, t.x1, half, half);
                let (y0, y1) = inset(t.y0, t.y1, half, half);
                Tile {
                    x0,
                    y0,
                    x1,
                    y1,
                    ..t
                }
            })
            .collect()
    }

    /// 每一塊：填色矩形，再兩行字（左上對齊；放不下整段等比縮小，plotly toMoveInsideBar constrained）
    pub fn render(&self, m: &dyn TextMeasurer) -> Vec<Prim> {
        let font = make_font(FONT_SIZE, FONT_FAMILY, None);
        let th = (ARIAL_ASCENT + ARIAL_DESCENT) * FONT_SIZE + LINE_SPACING * FONT_SIZE;
        let mut out = Vec::new();
        for t in self.layout() {
            let (w, h) = (t.x1 - t.x0, t.y1 - t.y0);
            if w == 0.0 || h == 0.0 {
                continue;
            }
            let it = &self.items[t.index];
            out.push(Prim::Fill {
                path: vec![
                    PathOp::MoveTo(t.x0, t.y0),
                    PathOp::LineTo(t.x1, t.y0),
                    PathOp::LineTo(t.x1, t.y1),
                    PathOp::LineTo(t.x0, t.y1),
                    PathOp::Close,
                ],
                color: it.color.clone(),
            });
            if self.style == TreemapStyle::App {
                app_text(&mut out, m, &t, it);
                continue;
            }
            let lines = [&it.label, &it.text];
            let tw = lines
                .iter()
                .map(|s| measure_text(m, s, &font))
                .fold(0.0, f64::max);
            let pad = if w > 2.0 * TEXTPAD && h > 2.0 * TEXTPAD {
                TEXTPAD
            } else {
                0.0
            };
            let scale = 1f64.min((w - 2.0 * pad) / tw).min((h - 2.0 * pad) / th);
            if scale.is_nan() || scale <= 0.0 {
                continue;
            }
            let size = FONT_SIZE * scale;
            let sfont = make_font(size, FONT_FAMILY, None);
            for (k, s) in lines.into_iter().enumerate() {
                out.push(Prim::Text {
                    text: s.clone(),
                    x: t.x0 + TEXTPAD,
                    y: t.y0
                        + pad
                        + scale * ARIAL_ASCENT * FONT_SIZE
                        + k as f64 * LINE_SPACING * size,
                    font: sfont.clone(),
                    color: FONT_COLOR.into(),
                    align: TextAlign::Start,
                    baseline: TextBaseline::Alphabetic,
                });
            }
        }
        out
    }

    /// 游標下是哪一塊（`items` 的索引）；塊之間的縫、上面的標題列都不算
    pub fn hit(&self, x: f64, y: f64) -> Option<usize> {
        self.layout()
            .into_iter()
            .find(|t| {
                x >= t.x0 && x <= t.x1 && y >= t.y0 && y <= t.y1 && t.x1 > t.x0 && t.y1 > t.y0
            })
            .map(|t| t.index)
    }

    /// 網站 `contributionChartData.ts` 的 buildTreemap：|點數| ≥ 0.5 的類股，面積 |點數|，漲紅跌綠；`focus` 給類股名時
    /// 其他類股透明度 0.22。第二行字是 ±點數（兩位小數）。`_dark` 現在用不到（網站深淺色的漲跌色一樣），留著跟其他圖一致。
    pub fn contribution(
        _dark: bool,
        width: f64,
        height: f64,
        sectors: &[ContribSector],
        focus: Option<&str>,
    ) -> Self {
        let (up, down) = ((239, 83, 80), (38, 166, 154));
        let items = sectors
            .iter()
            .filter(|s| s.points.abs() >= SECTOR_MIN_POINTS)
            .map(|s| {
                let (r, g, b) = if s.points >= 0.0 { up } else { down };
                let faded = focus.is_some_and(|f| f != s.industry);
                TreemapItem {
                    label: s.industry.clone(),
                    value: s.points.abs(),
                    color: if faded {
                        format!("rgba({r}, {g}, {b}, {FADED_ALPHA})")
                    } else {
                        format!("#{r:02x}{g:02x}{b:02x}")
                    },
                    text: format!(
                        "{}{}",
                        if s.points >= 0.0 { "+" } else { "" },
                        to_fixed(s.points, 2)
                    ),
                }
            })
            .collect();
        Self {
            width,
            height,
            items,
            style: TreemapStyle::Plotly,
            legend: None,
            other: None,
        }
    }

    /// App 產業排行（示意 13e）：面積＝成交量；前 14 大各一格（藍色深淺＝指標，兩端夾在畫面上這幾格的 p5–p95，越高越藍），
    /// 其他併成一格灰「其他 N 個產業」，第二行 `other_text`（後端給的合計，沒有就不寫）。總共只多一個時不併。
    /// 第二行字是「`metric` 值`unit`」（`decimals` 位小數），例如 `ROE 18.9%`。
    #[allow(clippy::too_many_arguments)]
    pub fn industries(
        dark: bool,
        width: f64,
        height: f64,
        tiles: &[IndustryTile],
        metric: &str,
        unit: &str,
        decimals: usize,
        other_text: Option<&str>,
    ) -> Self {
        let mut sorted: Vec<&IndustryTile> = tiles.iter().filter(|t| t.volume > 0.0).collect();
        sorted.sort_by(|a, b| b.volume.total_cmp(&a.volume));
        let top = if sorted.len() > TOP_INDUSTRIES + 1 {
            TOP_INDUSTRIES
        } else {
            sorted.len()
        };
        let (shown, rest) = sorted.split_at(top);
        let other = (!rest.is_empty()).then(|| {
            (
                rest.len(),
                rest.iter().map(|t| t.volume).sum(),
                other_text.unwrap_or_default().to_string(),
            )
        });
        Self::industry_tiles(dark, width, height, shown, other, metric, unit, decimals)
    }

    /// 後端已經挑好前幾大、把其他產業合好（screener `group_by=industry&page_size=14` 的 `groups`＋`other`）時用：
    /// `tiles` 每個都畫，`other` 畫成灰格「其他 N 個產業」，第二行是它的指標（跟其他格同一個格式，None 不寫）。
    /// 顏色、字、色帶跟 `industries` 一樣
    #[allow(clippy::too_many_arguments)]
    pub fn industries_with_other(
        dark: bool,
        width: f64,
        height: f64,
        tiles: &[IndustryTile],
        other: Option<&OtherIndustries>,
        metric: &str,
        unit: &str,
        decimals: usize,
    ) -> Self {
        let mut shown: Vec<&IndustryTile> = tiles.iter().filter(|t| t.volume > 0.0).collect();
        shown.sort_by(|a, b| b.volume.total_cmp(&a.volume));
        let other = other.filter(|o| o.count > 0 && o.volume > 0.0).map(|o| {
            (
                o.count,
                o.volume,
                o.metric
                    .map(|v| format!("{metric} {}{unit}", to_fixed(v, decimals)))
                    .unwrap_or_default(),
            )
        });
        Self::industry_tiles(dark, width, height, &shown, other, metric, unit, decimals)
    }

    /// 畫面上的格子（已排好）＋灰格 (產業數, 成交量, 第二行)
    #[allow(clippy::too_many_arguments)]
    fn industry_tiles(
        dark: bool,
        width: f64,
        height: f64,
        shown: &[&IndustryTile],
        other: Option<(usize, f64, String)>,
        metric: &str,
        unit: &str,
        decimals: usize,
    ) -> Self {
        let (lo_c, hi_c, gray) = if dark {
            ("#222b3a", "#6f93d8", "#1c1f24")
        } else {
            ("#dce6f5", "#1f4fa0", "#d4d7dc")
        };
        let mut vals: Vec<f64> = shown.iter().filter_map(|t| t.metric).collect();
        vals.sort_by(f64::total_cmp);
        let (lo, hi) = (percentile(&vals, 0.05), percentile(&vals, 0.95));
        let fmt = |v: f64| format!("{}{unit}", to_fixed(v, decimals));
        let mut items: Vec<TreemapItem> = shown
            .iter()
            .map(|t| TreemapItem {
                label: t.name.clone(),
                value: t.volume,
                color: match (t.metric, lo, hi) {
                    (Some(v), Some(lo), Some(hi)) => {
                        let k = if hi > lo {
                            ((v - lo) / (hi - lo)).clamp(0.0, 1.0)
                        } else {
                            0.5
                        };
                        mix(lo_c, hi_c, k)
                    }
                    _ => gray.into(),
                },
                text: t
                    .metric
                    .map(|v| format!("{metric} {}", fmt(v)))
                    .unwrap_or_default(),
            })
            .collect();
        let other = other.map(|(n, volume, text)| {
            items.push(TreemapItem {
                label: format!("其他 {n} 個產業"),
                value: volume,
                color: gray.into(),
                text,
            });
            items.len() - 1
        });
        Self {
            width,
            height,
            items,
            style: TreemapStyle::App,
            legend: lo.zip(hi).map(|(lo, hi)| ColorLegend {
                lo: format!("{metric} {}", fmt(lo)),
                hi: fmt(hi),
                lo_color: lo_c.into(),
                hi_color: hi_c.into(),
            }),
            other,
        }
    }
}

/// 排好的值的第 p 百分位（相鄰兩個線性內插，同 numpy 預設）
fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    let last = sorted.len().checked_sub(1)?;
    let r = p * last as f64;
    let (i, f) = (r.floor() as usize, r.fract());
    Some(sorted[i] + (sorted[(i + 1).min(last)] - sorted[i]) * f)
}

/// 兩個 #rrggbb 之間 k（0–1）
fn mix(a: &str, b: &str, k: f64) -> String {
    let (a, b) = (parse_color(a).unwrap(), parse_color(b).unwrap());
    let c = |i: usize| (a[i] + (b[i] - a[i]) * k).round() as u8;
    format!("#{:02x}{:02x}{:02x}", c(0), c(1), c(2))
}

/// App 樣式的字：名字一行、指標一行，左上對齊；放不下就少寫
fn app_text(out: &mut Vec<Prim>, m: &dyn TextMeasurer, t: &Tile, it: &TreemapItem) {
    let w = t.x1 - t.x0;
    let name_font = make_font(APP_NAME_SIZE, SANS, Some("600"));
    let value_font = make_font(APP_VALUE_SIZE, MONO, None);
    let room = w - 2.0 * APP_PAD;
    let name_y = t.y0 + APP_PAD + APP_NAME_SIZE;
    if measure_text(m, &it.label, &name_font) > room || name_y > t.y1 - APP_PAD {
        return;
    }
    let color = contrast_colors(&it.color).1;
    let text = |text: &str, y: f64, font: &String| Prim::Text {
        text: text.into(),
        x: t.x0 + APP_PAD,
        y,
        font: font.clone(),
        color: color.clone(),
        align: TextAlign::Start,
        baseline: TextBaseline::Alphabetic,
    };
    out.push(text(&it.label, name_y, &name_font));
    let value_y = name_y + APP_LINE_GAP + APP_VALUE_SIZE;
    if !it.text.is_empty()
        && measure_text(m, &it.text, &value_font) <= room
        && value_y <= t.y1 - APP_PAD
    {
        out.push(text(&it.text, value_y, &value_font));
    }
}
