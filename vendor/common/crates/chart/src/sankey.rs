//! 桑基圖：照 plotly.js 3.3.0 的 sankey trace（`traces/sankey/calc.js`、`render.js`）和它用的
//! `@plotly/d3-sankey` 0.7.2 版面（justify 對齊、50 次放鬆）。設定照網站指數貢獻 `ContributionSankey`：
//! 水平、node pad 6、thickness 10、沒有框線、連線半透明、margin 4。
//!
//! 座標都是 CSS 像素，原點在整張圖左上角。不支援環狀連線（d3-sankey-circular）和節點分組：網站的資料沒有。
use crate::heatmap::{
    ARIAL_ASCENT, ARIAL_DESCENT, HOVER_ARROW, HOVER_FONT, HOVER_FONT_SIZE, HOVER_PAD, LINE_SPACING,
};
use crate::helpers::color::parse_color;
use crate::helpers::js::{number_to_string, to_fixed};
use crate::render::text::{make_font, measure_text, TextMeasurer};
use crate::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};
use crate::waterfall::est_width;

/// plotly 預設字型（網站 baseLayout 沒改 family）
const FONT_FAMILY: &str = "\"Open Sans\", verdana, arial, sans-serif";
/// d3-sankey 的 maxPaddedSpace：節點間隔最多佔一欄高度的 2/3
const MAX_PADDED_SPACE: f64 = 2.0 / 3.0;
/// plotly constants.sankeyIterations
const ITERATIONS: usize = 50;
/// 連線的三次貝茲曲線切成幾段直線（Prim 沒有曲線）。plotly-oracle 的 CURVE_SEGMENTS 同。
/// shortcut: 高解析度螢幕上很粗的連線可能看得出折角，要的話在 PathOp 加 BezierTo
const CURVE_SEGMENTS: usize = 16;
/// render.js 的 TEXTPAD、alignment 的 CAP_SHIFT
const TEXTPAD: f64 = 3.0;
const CAP_SHIFT: f64 = 0.70;

#[derive(Clone, Debug)]
pub struct SankeyOptions {
    pub width: f64,
    pub height: f64,
    /// margin l r t b
    pub margin: [f64; 4],
    pub node_pad: f64,
    pub node_thickness: f64,
    pub font_size: f64,
    pub font_color: String,
    /// App 用（網站沒有，預設 false）：同一欄的標籤從大的節點標起，跟已標的上下差不到一行就不標（提示框照樣有）
    pub skip_crowded_labels: bool,
}

impl SankeyOptions {
    /// 網站 ContributionSankey：字色是 usePlotlyTheme 的 annotationColor。大小要另外給
    pub fn quarktech(dark: bool) -> Self {
        Self {
            width: 0.0,
            height: 0.0,
            margin: [4.0; 4],
            node_pad: 6.0,
            node_thickness: 10.0,
            font_size: 10.0,
            font_color: if dark { "#e4e4e7" } else { "#3f3f46" }.into(),
            skip_crowded_labels: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SankeyNode {
    pub label: String,
    pub color: String,
    /// 類股節點的類股名（點了切 focus 用）；其他節點 None
    pub sector: Option<String>,
    /// 提示框的字（多行用 \n 分）
    pub hover: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SankeyLink {
    /// `nodes` 的索引
    pub source: usize,
    pub target: usize,
    pub value: f64,
    pub color: String,
}

pub struct Sankey {
    pub options: SankeyOptions,
    pub nodes: Vec<SankeyNode>,
    pub links: Vec<SankeyLink>,
}

/// 版面算好的節點（圖區座標，不含 margin）
#[derive(Clone, Debug)]
pub struct LaidNode {
    /// `Sankey::nodes` 的索引
    pub index: usize,
    pub x0: f64,
    pub x1: f64,
    pub y0: f64,
    pub y1: f64,
    /// 流入、流出較大的那個（d3-sankey computeNodeValues）
    pub value: f64,
}

/// 版面算好的連線：`y0`／`y1` 是在來源／目標節點那端的中線，`width` 是粗細
#[derive(Clone, Debug)]
pub struct LaidLink {
    /// `Sankey::links` 的索引
    pub index: usize,
    pub source: usize,
    pub target: usize,
    pub y0: f64,
    pub y1: f64,
    pub width: f64,
}

/// `Sankey::hit` 的結果
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SankeyHit {
    /// `Sankey::nodes` 的索引
    Node(usize),
    /// `Sankey::links` 的索引
    Link(usize),
}

/// 指數貢獻的類股（後端 index-contribution 的 sectors）
#[derive(Clone, Debug)]
pub struct ContribSector {
    pub industry: String,
    pub points: f64,
    pub count: usize,
}

/// 指數貢獻的個股（後端 index-contribution 的 movers）
#[derive(Clone, Debug)]
pub struct ContribStock {
    pub symbol: String,
    pub name: String,
    pub industry: String,
    pub points: f64,
}

impl Sankey {
    /// d3-sankey 的版面。回傳的節點只有有連線的（plotly calc 會丟掉沒連線的），順序同 `nodes`；連線同 `links`
    /// 但去掉值 ≤ 0、端點不存在的
    pub fn layout(&self) -> (Vec<LaidNode>, Vec<LaidLink>) {
        let o = &self.options;
        let [l, r, t, b] = o.margin;
        let (w, h) = (o.width - l - r, o.height - t - b);
        let n = self.nodes.len();
        let ok: Vec<usize> = (0..self.links.len())
            .filter(|&i| {
                let k = &self.links[i];
                k.value > 0.0 && k.source < n && k.target < n
            })
            .collect();
        let mut linked = vec![false; n];
        for &i in &ok {
            linked[self.links[i].source] = true;
            linked[self.links[i].target] = true;
        }
        let order: Vec<usize> = (0..n).filter(|&i| linked[i]).collect();
        let mut at = vec![usize::MAX; n];
        for (g, &i) in order.iter().enumerate() {
            at[i] = g;
        }
        let mut nodes: Vec<LaidNode> = order
            .iter()
            .map(|&index| LaidNode {
                index,
                x0: 0.0,
                x1: 0.0,
                y0: 0.0,
                y1: 0.0,
                value: 0.0,
            })
            .collect();
        let mut links: Vec<LaidLink> = ok
            .iter()
            .map(|&i| LaidLink {
                index: i,
                source: at[self.links[i].source],
                target: at[self.links[i].target],
                y0: 0.0,
                y1: 0.0,
                width: 0.0,
            })
            .collect();
        if nodes.is_empty() {
            return (nodes, links);
        }
        let lv: Vec<f64> = links.iter().map(|k| self.links[k.index].value).collect();
        let value = |li: usize| lv[li];
        // computeNodeLinks
        let mut src: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        let mut tgt: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        for (li, k) in links.iter().enumerate() {
            src[k.source].push(li);
            tgt[k.target].push(li);
        }
        // computeNodeValues
        let sum = |ls: &[usize]| ls.iter().fold(0.0, |a, &li| a + value(li));
        let nv: Vec<f64> = (0..nodes.len())
            .map(|i| sum(&src[i]).max(sum(&tgt[i])))
            .collect();
        for (nd, &v) in nodes.iter_mut().zip(&nv) {
            nd.value = v;
        }
        // computeNodeDepths（往右數幾層；justify：沒有往右連線的放最右欄）
        let mut depth = vec![0usize; nodes.len()];
        let mut cur: Vec<usize> = (0..nodes.len()).collect();
        let mut layers = 0;
        while !cur.is_empty() {
            let mut next = Vec::new();
            for &i in &cur {
                depth[i] = layers;
                for &li in &src[i] {
                    if !next.contains(&links[li].target) {
                        next.push(links[li].target);
                    }
                }
            }
            cur = next;
            layers += 1;
        }
        let kx = (w - o.node_thickness) / (layers as f64 - 1.0);
        for (i, nd) in nodes.iter_mut().enumerate() {
            let col = if src[i].is_empty() {
                layers - 1
            } else {
                depth[i]
            };
            nd.x0 = col as f64 * kx;
            nd.x1 = nd.x0 + o.node_thickness;
        }
        // computeNodeBreadths：d3-collection nest 照 x0 的「字串」排欄（寬過 1000 時 "1082" 在 "541" 前面）
        let mut keys: Vec<String> = Vec::new();
        let mut columns: Vec<Vec<usize>> = Vec::new();
        for (i, nd) in nodes.iter().enumerate() {
            let k = number_to_string(nd.x0);
            match keys.iter().position(|x| *x == k) {
                Some(c) => columns[c].push(i),
                None => {
                    keys.push(k);
                    columns.push(vec![i]);
                }
            }
        }
        let mut idx: Vec<usize> = (0..keys.len()).collect();
        idx.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
        let mut columns: Vec<Vec<usize>> = idx
            .into_iter()
            .map(|c| std::mem::take(&mut columns[c]))
            .collect();

        let longest = columns.iter().map(Vec::len).max().unwrap_or(0);
        let py = o
            .node_pad
            .min(MAX_PADDED_SPACE * h / (longest as f64 - 1.0));
        let ky = columns
            .iter()
            .map(|c| (h - (c.len() as f64 - 1.0) * py) / c.iter().fold(0.0, |a, &i| a + nv[i]))
            .fold(f64::INFINITY, f64::min);
        for c in &columns {
            for (k, &i) in c.iter().enumerate() {
                nodes[i].y0 = k as f64;
                nodes[i].y1 = k as f64 + nv[i] * ky;
            }
        }
        for (k, v) in links.iter_mut().zip(&lv) {
            k.width = v * ky;
        }
        let center = |nd: &LaidNode| (nd.y0 + nd.y1) / 2.0;
        let resolve = |nodes: &mut Vec<LaidNode>, columns: &mut Vec<Vec<usize>>| {
            for c in columns.iter_mut() {
                c.sort_by(|&a, &b| {
                    nodes[a]
                        .y0
                        .partial_cmp(&nodes[b].y0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                let mut y = 0.0;
                for &i in c.iter() {
                    let dy = y - nodes[i].y0;
                    if dy > 0.0 {
                        nodes[i].y0 += dy;
                        nodes[i].y1 += dy;
                    }
                    y = nodes[i].y1 + py;
                }
                let dy = y - py - h;
                if dy > 0.0 {
                    let last = *c.last().unwrap();
                    nodes[last].y0 -= dy;
                    nodes[last].y1 -= dy;
                    let mut y = nodes[last].y0;
                    for &i in c.iter().rev().skip(1) {
                        let dy = nodes[i].y1 + py - y;
                        if dy > 0.0 {
                            nodes[i].y0 -= dy;
                            nodes[i].y1 -= dy;
                        }
                        y = nodes[i].y0;
                    }
                }
            }
        };
        // 往連到的那一端的加權中心移 alpha 那麼多
        let relax = |nodes: &mut Vec<LaidNode>,
                     i: usize,
                     ls: &[usize],
                     other: &dyn Fn(&LaidLink) -> usize,
                     alpha: f64| {
            if ls.is_empty() {
                return;
            }
            let ws = ls.iter().fold(0.0, |a, &li| {
                a + center(&nodes[other(&links[li])]) * value(li)
            });
            let dy = (ws / sum(ls) - center(&nodes[i])) * alpha;
            nodes[i].y0 += dy;
            nodes[i].y1 += dy;
        };
        resolve(&mut nodes, &mut columns);
        let mut alpha = 1.0;
        for _ in 0..ITERATIONS {
            alpha *= 0.99;
            for c in columns.iter().rev() {
                for &i in c {
                    relax(&mut nodes, i, &src[i], &|k| k.target, alpha);
                }
            }
            resolve(&mut nodes, &mut columns);
            for c in &columns {
                for &i in c {
                    relax(&mut nodes, i, &tgt[i], &|k| k.source, alpha);
                }
            }
            resolve(&mut nodes, &mut columns);
        }
        // computeLinkBreadths：每個節點的連線照另一端的上緣排（同高照連線順序）
        for i in 0..nodes.len() {
            let by = |ls: &mut Vec<usize>, end: &dyn Fn(&LaidLink) -> usize| {
                ls.sort_by(|&a, &b| {
                    nodes[end(&links[a])]
                        .y0
                        .partial_cmp(&nodes[end(&links[b])].y0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then(a.cmp(&b))
                })
            };
            by(&mut src[i], &|k| k.target);
            by(&mut tgt[i], &|k| k.source);
        }
        for i in 0..nodes.len() {
            let (mut y0, mut y1) = (nodes[i].y0, nodes[i].y0);
            for &li in &src[i] {
                links[li].y0 = y0 + links[li].width / 2.0;
                y0 += links[li].width;
            }
            for &li in &tgt[i] {
                links[li].y1 = y1 + links[li].width / 2.0;
                y1 += links[li].width;
            }
        }
        (nodes, links)
    }

    /// 整張圖：連線（半透明填色；細到 ≤1px 的再用同色描 1px 邊），再一個一個節點畫矩形和標籤
    pub fn render(&self) -> Vec<Prim> {
        let o = &self.options;
        let [l, _, t, _] = o.margin;
        let (nodes, links) = self.layout();
        let mut out = Vec::new();
        for k in &links {
            let (s, g) = (&nodes[k.source], &nodes[k.target]);
            let (x0, x1) = (s.x1, g.x0);
            let xm = x0 + (x1 - x0) * 0.5;
            let hw = k.width / 2.0;
            let (y0a, y0b, y1a, y1b) = (k.y0 - hw, k.y0 + hw, k.y1 - hw, k.y1 + hw);
            let mut path = vec![PathOp::MoveTo(l + x0, t + y0a)];
            curve(&mut path, [x0, y0a], [xm, y0a], [xm, y1a], [x1, y1a], l, t);
            path.push(PathOp::LineTo(l + x1, t + y1b));
            curve(&mut path, [x1, y1b], [xm, y1b], [xm, y0b], [x0, y0b], l, t);
            path.push(PathOp::Close);
            let color = self.links[k.index].color.clone();
            out.push(Prim::Fill {
                path: path.clone(),
                color: color.clone(),
            });
            if k.width <= 1.0 {
                out.push(Prim::Stroke {
                    path,
                    color,
                    width: 1.0,
                    dash: Vec::new(),
                    cap: LineCap::Butt,
                });
            }
        }
        // 最右欄的標籤放節點左邊、靠右對齊（plotly 的 originalLayer === 1）
        let right = nodes
            .iter()
            .map(|n| (n.x0 + n.x1) / 2.0)
            .fold(f64::NEG_INFINITY, f64::max);
        let multi = nodes.iter().any(|n| (n.x0 + n.x1) / 2.0 != right);
        let font = make_font(o.font_size, FONT_FAMILY, None);
        let label_y =
            |nd: &LaidNode| t + nd.y0 + ((nd.y1 - nd.y0).max(0.5) + CAP_SHIFT * o.font_size) / 2.0;
        let is_last = |nd: &LaidNode| multi && (nd.x0 + nd.x1) / 2.0 == right;
        let label_x = |nd: &LaidNode| {
            l + nd.x0
                + if is_last(nd) {
                    -TEXTPAD
                } else {
                    TEXTPAD + (nd.x1 - nd.x0).ceil()
                }
        };
        let mut shown = vec![true; nodes.len()];
        if o.skip_crowded_labels {
            // 大的先標；字框（寬用估的）跟已標的疊到就不標：同一欄上下太近、中間那欄往右長的字和最右欄往左長的字
            let mut order: Vec<usize> = (0..nodes.len()).collect();
            order.sort_by(|&a, &b| nodes[b].value.total_cmp(&nodes[a].value));
            let mut placed: Vec<(f64, f64, f64)> = Vec::new();
            for i in order {
                let nd = &nodes[i];
                let (x, y) = (label_x(nd), label_y(nd));
                let w = est_width(&self.nodes[nd.index].label, o.font_size);
                let (x0, x1) = if is_last(nd) { (x - w, x) } else { (x, x + w) };
                if placed
                    .iter()
                    .any(|&p| labels_clash(p, (x0, x1, y), o.font_size))
                {
                    shown[i] = false;
                } else {
                    placed.push((x0, x1, y));
                }
            }
        }
        for (k, nd) in nodes.iter().enumerate() {
            let (x, y) = (l + nd.x0, t + nd.y0);
            let vh = (nd.y1 - nd.y0).max(0.5);
            let n = &self.nodes[nd.index];
            out.push(Prim::Rect {
                x,
                y,
                w: nd.x1 - nd.x0,
                h: vh,
                color: n.color.clone(),
            });
            let last = is_last(nd);
            if !shown[k] {
                continue;
            }
            out.push(Prim::Text {
                text: n.label.clone(),
                x: label_x(nd),
                y: label_y(nd),
                font: font.clone(),
                color: o.font_color.clone(),
                align: if last {
                    TextAlign::Right
                } else {
                    TextAlign::Start
                },
                baseline: TextBaseline::Alphabetic,
            });
        }
        out
    }

    /// 游標下的節點或連線（`nodes`／`links` 的索引），沒有回 None。節點優先（畫在連線上面），範圍照 plotly 節點的
    /// 感應區：左右各寬 10px、上下各多 node_pad/2；連線是畫出來的那條帶子
    pub fn hit(&self, x: f64, y: f64) -> Option<SankeyHit> {
        let [l, _, t, _] = self.options.margin;
        let (x, y) = (x - l, y - t);
        let (nodes, links) = self.layout();
        let zy = self.options.node_pad / 2.0;
        // 後畫的在上面
        if let Some(n) = nodes.iter().rev().find(|n| {
            x >= n.x0 - 10.0
                && x <= n.x1 + 10.0
                && y >= n.y0 - zy
                && y <= n.y0 + (n.y1 - n.y0).max(0.5) + zy
        }) {
            return Some(SankeyHit::Node(n.index));
        }
        links
            .iter()
            .rev()
            .find(|k| {
                let (x0, x1) = (nodes[k.source].x1, nodes[k.target].x0);
                if x < x0 || x > x1 || x1 <= x0 {
                    return false;
                }
                // 帶子的中線是同一條貝茲曲線：先用 x 解出參數（x 對參數單調），再看 y 離中線多遠
                let xm = x0 + (x1 - x0) * 0.5;
                let bez = |s: f64, a: f64, b: f64, c: f64, d: f64| {
                    let u = 1.0 - s;
                    u * u * u * a + 3.0 * u * u * s * b + 3.0 * u * s * s * c + s * s * s * d
                };
                let (mut lo, mut hi) = (0.0, 1.0);
                for _ in 0..40 {
                    let mid = (lo + hi) / 2.0;
                    if bez(mid, x0, xm, xm, x1) < x {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                (y - bez(lo, k.y0, k.y0, k.y1, k.y1)).abs() <= k.width.max(1.0) / 2.0
            })
            .map(|k| SankeyHit::Link(k.index))
    }

    /// 游標停在 `hit` 回的節點或連線上時 plotly 畫的提示框（`traces/sankey/plot.js` 的 nodeHoverFollow／linkHoverFollow
    /// 交給 `Fx.loneHover`），字照 hovertemplate：節點是 `SankeyNode.hover`，連線是「來源 → 目標」（`<extra></extra>`，
    /// 旁邊沒有數值塊）。節點的框放節點左邊（放不下放右邊，都放不下置中夾在圖內），底色是節點色、不透明度 0.85；
    /// 連線的框指著連線中點、放在游標 `mouse_x` 的反邊，底色是連線色（不透明）、0.65。字色依底色深淺用白或 #444（Color.contrast）。
    /// loneHover 不把框夾在圖的上下緣內（跟熱力圖不同），只有節點的框頂高於 5px 時往下推（連線的被 anchorIndex 抵掉），
    /// 框可能超出圖底。不畫 plotly 同時做的「其他連線變淡」。
    pub fn hover(&self, m: &dyn TextMeasurer, hit: SankeyHit, mouse_x: f64) -> Vec<Prim> {
        let o = &self.options;
        let [l, _, t, _] = o.margin;
        let (nodes, links) = self.layout();
        let label = |i: usize| self.nodes[nodes[i].index].label.clone();
        // (左右錨點 x0、x1，y，說明文字，底色，不透明度，偏好放左邊)
        let (x0, x1, y, lines, color, alpha, left) = match hit {
            SankeyHit::Node(i) => {
                let Some(g) = nodes.iter().position(|n| n.index == i) else {
                    return Vec::new();
                };
                let nd = &nodes[g];
                (
                    l + nd.x0 - 2.0,
                    l + nd.x1 + 2.0,
                    t + nd.y0 + (nd.y1 - nd.y0).max(0.5) / 4.0,
                    self.nodes[i].hover.lines().map(String::from).collect(),
                    &self.nodes[i].color,
                    0.85,
                    true,
                )
            }
            SankeyHit::Link(i) => {
                let Some(k) = links.iter().find(|k| k.index == i) else {
                    return Vec::new();
                };
                let x = l + (nodes[k.source].x1 + nodes[k.target].x0) / 2.0;
                (
                    x,
                    x,
                    t + (k.y0 + k.y1) / 2.0,
                    vec![format!("{} → {}", label(k.source), label(k.target))],
                    &self.links[i].color,
                    0.65,
                    mouse_x >= x,
                )
            }
        };
        let c = parse_color(color).unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let fill = format!("rgba({}, {}, {}, {alpha})", c[0], c[1], c[2]);
        // tinycolor isDark：亮度 < 128
        let fg = if (c[0] * 299.0 + c[1] * 587.0 + c[2] * 114.0) / 1000.0 < 128.0 {
            "#fff"
        } else {
            "#444"
        };
        let font = make_font(HOVER_FONT_SIZE, HOVER_FONT, None);
        let txw = lines
            .iter()
            .map(|s| measure_text(m, s, &font))
            .fold(0.0, f64::max);
        let line_h = (ARIAL_ASCENT + ARIAL_DESCENT) * HOVER_FONT_SIZE;
        let bx = txw + 2.0 * HOVER_PAD;
        let by =
            (line_h + (lines.len() - 1) as f64 * LINE_SPACING * HOVER_FONT_SIZE + 2.0 * HOVER_PAD)
                .max(line_h + 2.0 * HOVER_PAD);
        // loneHover「修垂直重疊」：只有一個框時，框頂 < 5（tooltipSpacing）就往下推；連線傳了 anchorIndex 0，推的量被減回去
        let top = y - by / 2.0;
        let off = if matches!(hit, SankeyHit::Node(_)) && top < 5.0 {
            5.0 - top
        } else {
            0.0
        };
        // createHoverText 決定錨點
        let (mut htx, dx) = ((x0 + x1) / 2.0, x1 - x0);
        let total = txw + HOVER_ARROW + HOVER_PAD;
        let start_ok = htx + dx / 2.0 + total <= o.width;
        let end_ok = htx - dx / 2.0 - total >= 0.0;
        let sign: f64 = if (left || !start_ok) && end_ok {
            htx -= dx / 2.0;
            -1.0
        } else if start_ok {
            htx += dx / 2.0;
            1.0
        } else {
            htx -= (htx + total / 2.0 - o.width).max(0.0);
            htx += (total / 2.0 - htx).max(0.0);
            0.0
        };
        // alignHoverText（getTextShiftX）
        let shift = sign * (HOVER_ARROW + HOVER_PAD);
        let pts: Vec<(f64, f64)> = if sign == 0.0 {
            let x = -bx / 2.0;
            let (t0, t1) = (off - by / 2.0, off + by / 2.0);
            vec![(x, t0), (x + bx, t0), (x + bx, t1), (x, t1)]
        } else {
            let a = sign * HOVER_ARROW;
            let e = a + sign * bx;
            vec![
                (0.0, 0.0),
                (a, off + HOVER_ARROW),
                (a, off + by / 2.0),
                (e, off + by / 2.0),
                (e, off - by / 2.0),
                (a, off - by / 2.0),
                (a, off - HOVER_ARROW),
            ]
        };
        let mut path: Vec<PathOp> = pts
            .iter()
            .enumerate()
            .map(|(k, &(px, py))| {
                if k == 0 {
                    PathOp::MoveTo(htx + px, y + py)
                } else {
                    PathOp::LineTo(htx + px, y + py)
                }
            })
            .collect();
        path.push(PathOp::Close);
        let align = match sign as i8 {
            1 => TextAlign::Start,
            -1 => TextAlign::Right,
            _ => TextAlign::Center,
        };
        let ty = y + off + ARIAL_ASCENT * HOVER_FONT_SIZE - by / 2.0 + HOVER_PAD;
        let text = |s: String, x: f64, y: f64, color: &str| Prim::Text {
            text: s,
            x,
            y,
            font: font.clone(),
            color: color.into(),
            align,
            baseline: TextBaseline::Alphabetic,
        };
        // DOM 順序：框（先填再描）、字
        let mut out = vec![
            Prim::Fill {
                path: path.clone(),
                color: fill,
            },
            Prim::Stroke {
                path,
                color: fg.into(),
                width: 1.0,
                dash: Vec::new(),
                cap: LineCap::Butt,
            },
        ];
        for (k, s) in lines.into_iter().enumerate() {
            out.push(text(
                s,
                htx + shift,
                ty + k as f64 * LINE_SPACING * HOVER_FONT_SIZE,
                fg,
            ));
        }
        out
    }

    /// 網站 `contributionChartData.ts` 的 buildSankey：上漲／下跌貢獻 → 類股（|點數| ≥ 0.5）→ 每類股前 5 檔個股
    /// （|點數| ≥ 0.8），剩下的併成「其他 N 檔」。`focus` 給類股名：只畫那個類股、省掉第一層、展開 30 檔、不設門檻。
    /// 不強制流量守恆（類股淨值和成分股可以互相抵銷）。
    pub fn contribution(
        dark: bool,
        width: f64,
        height: f64,
        sectors: &[ContribSector],
        movers: &[ContribStock],
        focus: Option<&str>,
    ) -> Self {
        const UP: &str = "#ef5350";
        const DOWN: &str = "#26a69a";
        const LINK_UP: &str = "rgba(239, 83, 80, 0.35)";
        const LINK_DOWN: &str = "rgba(38, 166, 154, 0.35)";
        const SECTOR_MIN: f64 = 0.5;
        let (per_sector, stock_min) = if focus.is_some() { (30, 0.0) } else { (5, 0.8) };
        let fmt = |p: f64| format!("{}{}", if p >= 0.0 { "+" } else { "" }, to_fixed(p, 2));
        let mut nodes = Vec::new();
        let mut links = Vec::new();
        let mut add = |label: String, up: bool, sector: Option<&str>| {
            nodes.push(SankeyNode {
                hover: label.clone(),
                label,
                color: if up { UP } else { DOWN }.into(),
                sector: sector.map(String::from),
            });
            nodes.len() - 1
        };
        if focus.is_none() {
            add("上漲貢獻".into(), true, None);
            add("下跌貢獻".into(), false, None);
        }
        let mut push = |source: usize, target: usize, v: f64, up: bool| {
            if v > 0.0 {
                links.push(SankeyLink {
                    source,
                    target,
                    value: v,
                    color: if up { LINK_UP } else { LINK_DOWN }.into(),
                });
            }
        };
        for sec in sectors {
            let skip = match focus {
                Some(f) => sec.industry != f,
                None => sec.points.abs() < SECTOR_MIN,
            };
            if skip {
                continue;
            }
            let up = sec.points >= 0.0;
            let si = add(
                format!("{} {}", sec.industry, fmt(sec.points)),
                up,
                Some(&sec.industry),
            );
            if focus.is_none() {
                push(if up { 0 } else { 1 }, si, sec.points.abs(), up);
            }
            let mut members: Vec<&ContribStock> = movers
                .iter()
                .filter(|m| m.industry == sec.industry && m.points.abs() >= stock_min)
                .collect();
            members.sort_by(|a, b| {
                b.points
                    .abs()
                    .partial_cmp(&a.points.abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            members.truncate(per_sector);
            for m in &members {
                let i = add(
                    format!("{} {} {}", m.symbol, m.name, fmt(m.points)),
                    m.points >= 0.0,
                    None,
                );
                push(si, i, m.points.abs(), m.points >= 0.0);
            }
            let rest = sec.points - members.iter().fold(0.0, |a, m| a + m.points);
            let rest_count = sec.count as i64 - members.len() as i64;
            if rest_count > 0 && rest.abs() >= SECTOR_MIN {
                let i = add(
                    format!("其他 {rest_count} 檔 {}", fmt(rest)),
                    rest >= 0.0,
                    None,
                );
                push(si, i, rest.abs(), rest >= 0.0);
            }
        }
        // 提示框（App 提的，網站要加同樣的 hovertemplate）：標籤本來就帶點數；「上漲／下跌貢獻」補總點數
        // （類股節點的值是進出較大的流量、不是淨點數，不寫）
        if focus.is_none() {
            for (i, n) in nodes.iter_mut().take(2).enumerate() {
                let total = (links.iter().filter(|k| k.source == i)).fold(0.0, |a, k| a + k.value);
                n.hover = format!("{}\n{} 點", n.label, to_fixed(total, 2));
            }
        }
        let mut options = SankeyOptions::quarktech(dark);
        (options.width, options.height) = (width, height);
        Self {
            options,
            nodes,
            links,
        }
    }
}

/// 三次貝茲曲線（不含起點）切成 CURVE_SEGMENTS 段，平移 (l, t)
fn curve(
    path: &mut Vec<PathOp>,
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    l: f64,
    t: f64,
) {
    for k in 1..=CURVE_SEGMENTS {
        let s = k as f64 / CURVE_SEGMENTS as f64;
        let u = 1.0 - s;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * s, 3.0 * u * s * s, s * s * s);
        path.push(PathOp::LineTo(
            l + a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
            t + a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1],
        ));
    }
}

/// 兩個標籤的字框（左、右、中心 y）疊不疊到：左右有重疊、上下差不到 1.4 倍字級（一行字連上下留白；
/// 1.1 倍時 11px 的字上下兩行會貼在一起，1920 寬右欄，12/3 實看）。剛好貼邊不算
fn labels_clash(a: (f64, f64, f64), b: (f64, f64, f64), font_size: f64) -> bool {
    a.0 < b.1 && b.0 < a.1 && (a.2 - b.2).abs() < font_size * 1.4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_clash_at_the_edges() {
        // 字級 10：上下差不到 14（1.4 倍）且左右有重疊才算疊到；剛好貼邊、剛好差 14 不算
        let a = (0.0, 50.0, 100.0);
        assert!(labels_clash(a, (49.0, 90.0, 113.9), 10.0));
        assert!(!labels_clash(a, (49.0, 90.0, 114.0), 10.0));
        assert!(!labels_clash(a, (49.0, 90.0, 86.0), 10.0));
        assert!(labels_clash(a, (49.0, 90.0, 86.1), 10.0));
        assert!(!labels_clash(a, (50.0, 90.0, 100.0), 10.0));
        assert!(!labels_clash(a, (-40.0, 0.0, 100.0), 10.0));
        assert!(labels_clash(a, (-40.0, 0.1, 100.0), 10.0));
    }

    #[test]
    fn crowded_labels_skipped_only_when_asked() {
        let sec = ContribSector {
            industry: "半導體".into(),
            points: 30.0,
            count: 40,
        };
        // 台積電一檔 25 點，另外 4 檔各 1 點擠在下面；高 120 的話小節點只隔幾 px
        let movers: Vec<ContribStock> = [
            ("2330", "台積電", 25.0),
            ("2454", "聯發科", 1.0),
            ("2303", "聯電", 1.0),
            ("3711", "日月光", 1.0),
            ("2379", "瑞昱", 1.0),
        ]
        .map(|(symbol, name, points)| ContribStock {
            symbol: symbol.into(),
            name: name.into(),
            industry: "半導體".into(),
            points,
        })
        .into();
        let mut sk = Sankey::contribution(true, 400.0, 120.0, &[sec], &movers, Some("半導體"));
        let labels = |sk: &Sankey| -> Vec<(String, f64, f64)> {
            sk.render()
                .into_iter()
                .filter_map(|p| match p {
                    Prim::Text { text, x, y, .. } => Some((text, x, y)),
                    _ => None,
                })
                .collect()
        };
        // 網站原樣：每個節點都標（半導體、5 檔、其他 35 檔）
        assert_eq!(labels(&sk).len(), 7);
        sk.options.skip_crowded_labels = true;
        let app = labels(&sk);
        assert!(app.len() < 7, "{app:?}");
        assert!(app.iter().any(|l| l.0.starts_with("2330 台積電")));
        for (i, a) in app.iter().enumerate() {
            for b in &app[i + 1..] {
                assert!(a.1 != b.1 || (a.2 - b.2).abs() >= 11.0, "{a:?} {b:?}");
            }
        }
    }

    /// V6：1024 寬時中間那欄（類股，字往右長）和最右欄（個股，字往左長）的字疊在一起
    #[test]
    fn middle_and_right_labels_do_not_overlap() {
        let secs = [
            ("半導體業", -80.03, "2330", "台積電"),
            ("電子零組件業", -20.0, "2308", "台達電"),
        ]
        .map(|(industry, points, ..)| ContribSector {
            industry: industry.into(),
            points,
            count: 30,
        });
        let movers: Vec<ContribStock> = [
            ("半導體業", "2330", "台積電", -60.0),
            ("半導體業", "2454", "聯發科", -15.0),
            ("電子零組件業", "2308", "台達電", -12.0),
            ("電子零組件業", "2317", "鴻海", -6.0),
        ]
        .map(|(industry, symbol, name, points)| ContribStock {
            symbol: symbol.into(),
            name: name.into(),
            industry: industry.into(),
            points,
        })
        .into();
        // 字框：中文 1 字＝字級、其他 0.6 字級；靠右對齊的往左長
        let boxes = |width: f64| -> Vec<(f64, f64, f64)> {
            let mut sk = Sankey::contribution(true, width, 260.0, &secs, &movers, None);
            sk.options.skip_crowded_labels = true;
            let fs = sk.options.font_size;
            sk.render()
                .into_iter()
                .filter_map(|p| match p {
                    Prim::Text {
                        text, x, y, align, ..
                    } => {
                        let w: f64 = text
                            .chars()
                            .map(|c| if c.is_ascii() { fs * 0.6 } else { fs })
                            .sum();
                        Some(if align == TextAlign::Right {
                            (x - w, x, y)
                        } else {
                            (x, x + w, y)
                        })
                    }
                    _ => None,
                })
                .collect()
        };
        // 寬：都標得出來（下跌貢獻、2 類股、4 檔、2 個其他）
        assert_eq!(boxes(1200.0).len(), 9);
        let narrow = boxes(320.0);
        assert!(narrow.len() < 9, "{narrow:?}");
        for (i, a) in narrow.iter().enumerate() {
            for b in &narrow[i + 1..] {
                assert!(
                    a.1 <= b.0 || b.1 <= a.0 || (a.2 - b.2).abs() >= 11.0,
                    "{a:?} {b:?}"
                );
            }
        }
    }

    #[test]
    fn hit_finds_sector_node_and_link() {
        let sec = |industry: &str, points: f64| ContribSector {
            industry: industry.into(),
            points,
            count: 0,
        };
        // 上漲貢獻(0) → 半導體(2)、下跌貢獻(1) → 金融(3)；兩欄，圖區 192×92（margin 4）
        let sk = Sankey::contribution(
            true,
            200.0,
            100.0,
            &[sec("半導體", 6.0), sec("金融", -3.0)],
            &[],
            None,
        );
        let (nodes, links) = sk.layout();
        let semi = nodes.iter().find(|n| n.index == 2).unwrap();
        assert_eq!((semi.x0, semi.x1), (182.0, 192.0));
        let cy = 4.0 + (semi.y0 + semi.y1) / 2.0;
        assert_eq!(sk.hit(4.0 + 187.0, cy), Some(SankeyHit::Node(2)));
        assert_eq!(sk.nodes[2].sector.as_deref(), Some("半導體"));
        // 感應區左右多 10px
        assert_eq!(sk.hit(4.0 + 173.0, cy), Some(SankeyHit::Node(2)));
        // 兩欄正中間、連線中線上 → 那條連線；遠離中線 → 沒有
        let k = links.iter().find(|k| k.index == 0).unwrap();
        let ym = 4.0 + (k.y0 + k.y1) / 2.0;
        assert_eq!(sk.hit(4.0 + 96.0, ym), Some(SankeyHit::Link(0)));
        assert_ne!(
            sk.hit(4.0 + 96.0, ym + k.width / 2.0 + 1.0),
            Some(SankeyHit::Link(0))
        );
    }
}
