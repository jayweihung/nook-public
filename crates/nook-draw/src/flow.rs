//! 晶片後段流程的三種圖（#1148）：時序路徑、擁擠圖、時脈樹。數字（延遲、餘裕、偏斜、擁擠比例）
//! 都是後端從流程報告算好給的，這裡只畫。輸出 qt-chart 的 Prim（CSS 像素、pr=1），顏色跟波形同一組：
//! `x`（紅）是超時或爆掉，`z`（黃）是快滿。
use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

use crate::wave::{clip, css, mix, WaveColors};

const PAD: f64 = 8.0;
const FONT_PX: f64 = 12.0;
const ROW_H: f64 = 22.0;
/// 一次最多畫幾段路徑、幾個時脈節點（再多畫面上也看不出來）
const MAX_STAGES: usize = 200;
const MAX_NODES: usize = 512;
/// 擁擠圖一邊最多幾格
const MAX_SIDE: usize = 128;
const LEGEND_H: f64 = 26.0;
/// 時脈樹每往下一級多往右讓多遠
const LEVEL_GAP: f64 = 16.0;
/// 超過上限時多一行說明
const NOTE_H: f64 = 18.0;

/// 壞掉的數字（NaN、無限大、負的）當 0
fn ns(v: f64) -> f64 {
    if v.is_finite() {
        v.max(0.0)
    } else {
        0.0
    }
}

fn text(s: String, x: f64, y: f64, color: u32, align: TextAlign) -> Prim {
    Prim::Text {
        text: s,
        x,
        // y 給的是字的中線；照波形那樣自己換成基線，各個畫法一致
        y: y + FONT_PX * 0.35,
        font: make_font(FONT_PX, "sans-serif", None),
        color: css(color),
        align,
        baseline: TextBaseline::Alphabetic,
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64, color: u32) -> Prim {
    Prim::Rect {
        x,
        y,
        w,
        h,
        color: css(color),
    }
}

fn line(path: Vec<PathOp>, color: u32, width: f64, dash: Vec<f64>) -> Prim {
    Prim::Stroke {
        path,
        color: css(color),
        width,
        dash,
        cap: LineCap::Butt,
    }
}

// ───────── 時序路徑 ─────────

#[derive(Clone, Debug, PartialEq)]
pub struct PathStage {
    /// 元件或線段的名字（照報告）
    pub name: String,
    /// 這一段的延遲
    pub ns: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimingPath {
    /// 從起點正反器開始，照順序
    pub stages: Vec<PathStage>,
    /// 時脈週期
    pub period_ns: f64,
    /// 最晚要到的時間（週期扣掉建立時間、偏斜這些，照報告）
    pub required_ns: f64,
    /// 餘裕，負的就是超時（照報告，不自己減）
    pub slack_ns: f64,
}

const BAR_H: f64 = 26.0;
const PATH_ROW_H: f64 = 28.0;
/// 右邊寫每段秒數的那一欄，長條和虛線不畫進來
const VALUE_W: f64 = 40.0;
/// 上面：一行結論、總長條、週期刻度
const HEAD_H: f64 = 22.0 + BAR_H + 26.0;

impl TimingPath {
    /// 超過上限的後面幾段併成一段「其餘 N 段」，總長和超時的紅色才不會少掉
    fn shown(&self) -> Vec<PathStage> {
        if self.stages.len() <= MAX_STAGES {
            return self.stages.clone();
        }
        let (head, rest) = self.stages.split_at(MAX_STAGES - 1);
        let mut v = head.to_vec();
        v.push(PathStage {
            name: format!("其餘 {} 段（併成一段）", rest.len()),
            ns: rest.iter().map(|s| ns(s.ns)).sum(),
        });
        v
    }

    pub fn height(&self) -> f64 {
        PAD * 2.0 + HEAD_H + self.stages.len().min(MAX_STAGES) as f64 * PATH_ROW_H
    }

    /// 上面一條長條看整個週期用掉多少；下面一段一列，位置照它在路徑上的先後接下去，
    /// 超過「最晚要到」的部分是紅的
    pub fn prims(&self, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let col = &c.c;
        let font = make_font(FONT_PX, "sans-serif", None);
        let shown = self.shown();
        let total: f64 = shown.iter().map(|s| ns(s.ns)).sum();
        let (period, required) = (ns(self.period_ns), ns(self.required_ns));
        let span = total.max(period).max(required).max(1e-9);
        let plot = (w - 2.0 * PAD - VALUE_W).max(1.0);
        let x = |t: f64| PAD + t / span * plot;
        let late = self.slack_ns < 0.0;
        let mut out = vec![];

        let verdict = if late {
            format!("超時 {:.2} ns（週期 {period:.2} ns）", ns(-self.slack_ns))
        } else {
            format!("餘裕 {:.2} ns（週期 {period:.2} ns）", ns(self.slack_ns))
        };
        out.push(text(
            verdict,
            PAD,
            PAD + 9.0,
            if late { c.x } else { col.fg },
            TextAlign::Left,
        ));

        let top = PAD + 22.0;
        out.push(rect(PAD, top, plot, BAR_H, mix(col.bg, col.muted, 0.15)));
        // 一段畫成一塊，過了 required 的部分換紅色
        let piece = |out: &mut Vec<Prim>, from: f64, to: f64, y: f64, h: f64, fill: u32| {
            let cut = required.clamp(from, to);
            // 段和段之間留 1 像素分得開
            if cut > from {
                out.push(rect(x(from), y, (x(cut) - x(from) - 1.0).max(1.0), h, fill));
            }
            if to > cut {
                out.push(rect(x(cut), y, (x(to) - x(cut) - 1.0).max(1.0), h, c.x));
            }
        };
        let shade = |i: usize| {
            if i.is_multiple_of(2) {
                col.accent
            } else {
                mix(col.bg, col.accent, 0.62)
            }
        };
        // 最晚要到（虛線）和週期（實線），貫穿整張
        let bottom = self.height() - PAD;
        out.push(line(
            vec![
                PathOp::MoveTo(x(required), top - 3.0),
                PathOp::LineTo(x(required), bottom),
            ],
            c.z,
            1.5,
            vec![4.0, 3.0],
        ));
        out.push(line(
            vec![
                PathOp::MoveTo(x(period), top - 3.0),
                PathOp::LineTo(x(period), top + BAR_H + 3.0),
            ],
            col.fg,
            1.5,
            vec![],
        ));
        let label = format!("最晚 {required:.2}");
        let half = m.measure(&label, &font).width / 2.0;
        let at_x = x(required).clamp(PAD + half, (w - PAD - half).max(PAD + half));
        // 墊一塊底色，虛線才不會穿過字
        out.push(rect(
            at_x - half - 2.0,
            top + BAR_H + 7.0,
            2.0 * half + 4.0,
            14.0,
            col.bg,
        ));
        out.push(text(
            label,
            at_x,
            top + BAR_H + 14.0,
            c.z,
            TextAlign::Center,
        ));
        let mut at = 0.0;
        let first_row = PAD + HEAD_H;
        for (i, s) in shown.iter().enumerate() {
            let to = at + ns(s.ns);
            piece(&mut out, at, to, top, BAR_H, shade(i));
            let y = first_row + i as f64 * PATH_ROW_H;
            piece(&mut out, at, to, y + 19.0, 4.0, shade(i));
            let value = format!("{:.3}", ns(s.ns));
            let room = w - 2.0 * PAD - m.measure(&value, &font).width - 10.0;
            out.push(text(
                clip(m, &s.name, &font, room),
                PAD,
                y + 9.0,
                col.fg,
                TextAlign::Left,
            ));
            out.push(text(value, w - PAD, y + 9.0, col.muted, TextAlign::Right));
            at = to;
        }
        out
    }
}

// ───────── 擁擠圖 ─────────

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Congestion {
    pub cols: usize,
    pub rows: usize,
    /// 每格「要走的線／走得下的線」，1.0 剛好滿。一列一列，第一格是晶片左下角（跟版圖一樣 y 往上）
    pub ratio: Vec<f64>,
}

impl Congestion {
    /// 超過上限時幾格併一格（邊長）
    fn block(&self) -> usize {
        self.cols.max(self.rows).div_ceil(MAX_SIDE).max(1)
    }

    /// 畫出來幾行幾列
    fn size(&self) -> (usize, usize) {
        let k = self.block();
        (self.cols.div_ceil(k), self.rows.div_ceil(k))
    }

    /// 畫出來的每一格：(值, 那一格裡最擠的原始 (行, 列))。併格取最大，爆掉的一格不會被平均掉
    fn shown(&self) -> Vec<(f64, (usize, usize))> {
        let ((cols, rows), k) = (self.size(), self.block());
        let mut out: Vec<(f64, (usize, usize))> = (0..cols * rows)
            .map(|i| (0.0, (i % cols * k, i / cols * k)))
            .collect();
        if self.cols == 0 {
            return out;
        }
        for (n, v) in self.ratio.iter().enumerate() {
            let (x, y) = (n % self.cols, n / self.cols);
            if y >= self.rows {
                break;
            }
            let slot = &mut out[y / k * cols + x / k];
            if ns(*v) > slot.0 {
                *slot = (ns(*v), (x, y));
            }
        }
        out
    }

    /// (格子邊長, 左邊界)
    fn cell(&self, w: f64) -> (f64, f64) {
        let cols = self.size().0.max(1) as f64;
        let side = ((w - 2.0 * PAD) / cols).clamp(1.0, 40.0);
        (side, (w - side * cols) / 2.0)
    }

    pub fn height(&self, w: f64) -> f64 {
        let note = if self.block() > 1 { NOTE_H } else { 0.0 };
        PAD * 2.0 + self.size().1 as f64 * self.cell(w).0 + LEGEND_H + note
    }

    /// 點到哪一格：(第幾行, 第幾列，0＝最下面)。併格時回那一塊裡最擠的原始格
    pub fn cell_at(&self, w: f64, x: f64, y: f64) -> Option<(usize, usize)> {
        let (cols, rows) = self.size();
        let (side, left) = self.cell(w);
        let (i, j) = (((x - left) / side).floor(), ((y - PAD) / side).floor());
        (i >= 0.0 && j >= 0.0 && (i as usize) < cols && (j as usize) < rows)
            .then(|| self.shown()[(rows - 1 - j as usize) * cols + i as usize].1)
    }

    fn color(v: f64, c: &WaveColors) -> u32 {
        let col = &c.c;
        if v > 1.0 {
            c.x
        } else if v > 0.8 {
            c.z
        } else {
            mix(col.bg, col.accent, 0.08 + 0.92 * (v / 0.8))
        }
    }

    pub fn prims(&self, w: f64, c: &WaveColors) -> Vec<Prim> {
        let col = &c.c;
        let (cols, rows) = self.size();
        let (side, left) = self.cell(w);
        let gap = if side > 6.0 { 1.0 } else { 0.0 };
        let shown = self.shown();
        let mut out = vec![];
        for row in 0..rows {
            let y = PAD + (rows - 1 - row) as f64 * side;
            for i in 0..cols {
                let v = shown[row * cols + i].0;
                let x = left + i as f64 * side;
                out.push(rect(x, y, side - gap, side - gap, Self::color(v, c)));
                // 爆掉的格子另外打叉，看不出顏色也認得
                if v > 1.0 && side >= 6.0 {
                    let (a, b) = (side * 0.25, side * 0.75 - gap);
                    out.push(line(
                        vec![
                            PathOp::MoveTo(x + a, y + a),
                            PathOp::LineTo(x + b, y + b),
                            PathOp::MoveTo(x + b, y + a),
                            PathOp::LineTo(x + a, y + b),
                        ],
                        col.bg,
                        1.5,
                        vec![],
                    ));
                }
            }
        }
        let y = PAD + rows as f64 * side + LEGEND_H / 2.0 + 2.0;
        let mut x = PAD;
        for (v, label) in [(0.1, "空"), (0.7, "擠"), (0.9, "快滿"), (1.2, "爆了")] {
            out.push(rect(x, y - 6.0, 12.0, 12.0, Self::color(v, c)));
            out.push(text(label.into(), x + 16.0, y, col.muted, TextAlign::Left));
            x += 64.0;
        }
        let k = self.block();
        if k > 1 {
            out.push(text(
                format!(
                    "原本 {}×{} 格，每 {k}×{k} 併一格、取最擠的",
                    self.cols, self.rows
                ),
                PAD,
                y + NOTE_H,
                col.muted,
                TextAlign::Left,
            ));
        }
        out
    }
}

// ───────── 時脈樹 ─────────

#[derive(Clone, Debug, PartialEq)]
pub struct ClockNode {
    /// 上一級的序號，要比自己小；根是 None
    pub parent: Option<usize>,
    pub name: String,
    /// 時脈邊緣到這裡的時間
    pub ns: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClockTree {
    /// 上一級一定排在下一級前面。沒有下一級的就是正反器
    pub nodes: Vec<ClockNode>,
    /// 最早和最晚到差多少（照報告）
    pub skew_ns: f64,
}

impl ClockTree {
    fn count(&self) -> usize {
        self.nodes.len().min(MAX_NODES)
    }

    fn parent(&self, i: usize) -> Option<usize> {
        self.nodes[i].parent.filter(|p| *p < i)
    }

    /// (每個節點排在第幾列, 是不是末端, 末端幾個)：末端一個一列，上一級放在下面那些的中間
    fn rows(&self) -> (Vec<f64>, Vec<bool>, usize) {
        let n = self.count();
        let mut kids: Vec<Vec<usize>> = vec![vec![]; n];
        let mut roots = vec![];
        for i in 0..n {
            match self.parent(i) {
                Some(p) => kids[p].push(i),
                None => roots.push(i),
            }
        }
        // 照樹走一遍給末端編號，同一支的挨在一起、線不交叉
        let mut row = vec![0.0; n];
        let mut leaves = 0;
        let mut stack: Vec<usize> = roots.into_iter().rev().collect();
        while let Some(i) = stack.pop() {
            if kids[i].is_empty() {
                row[i] = leaves as f64;
                leaves += 1;
            }
            stack.extend(kids[i].iter().rev());
        }
        // 下一級序號比較大，倒著算就都算好了
        for i in (0..n).rev() {
            if let (Some(&a), Some(&b)) = (kids[i].first(), kids[i].last()) {
                row[i] = (row[a] + row[b]) / 2.0;
            }
        }
        let mut leaf: Vec<bool> = kids.iter().map(Vec::is_empty).collect();
        // 下一級在上限之外的不是正反器，別畫成末端、也不算進最早最晚
        for node in &self.nodes[n..] {
            if let Some(p) = node.parent.filter(|p| *p < n) {
                leaf[p] = false;
            }
        }
        (row, leaf, leaves)
    }

    /// 每個節點的橫位置：照到達時間，緩衝器每往下一級再往右讓一段，走線延遲太小時
    /// 下一級才不會疊在上一級上面。正反器（末端）一律讓最深的那麼多，彼此左右才照時間
    fn xs(&self, max: f64, plot: f64, leaf: &[bool]) -> Vec<f64> {
        let mut depth: Vec<usize> = vec![];
        for i in 0..self.count() {
            depth.push(self.parent(i).map_or(0, |p| depth[p] + 1));
        }
        let deepest = depth.iter().copied().max().unwrap_or(0).max(1) as f64;
        // 樹很深時每級讓少一點，至少留一半寬度給時間
        let gap = LEVEL_GAP.min(plot * 0.5 / deepest);
        let time = (plot - 4.0 - gap * deepest).max(0.0);
        depth
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let steps = if leaf[i] { deepest } else { *d as f64 };
                PAD + 4.0 + ns(self.nodes[i].ns) / max * time + gap * steps
            })
            .collect()
    }

    pub fn height(&self) -> f64 {
        let note = if self.nodes.len() > MAX_NODES {
            NOTE_H
        } else {
            0.0
        };
        PAD * 2.0 + 22.0 + self.rows().2 as f64 * ROW_H + note
    }

    /// 橫的是時間：越右邊越晚到。最早的正反器標強調色、最晚的標黃，中間鋪一條帶子就是偏斜
    pub fn prims(&self, w: f64, c: &WaveColors, m: &dyn TextMeasurer) -> Vec<Prim> {
        let col = &c.c;
        let font = make_font(FONT_PX, "sans-serif", None);
        let (row, leaf, _) = self.rows();
        let n = self.count();
        let max = (0..n).map(|i| ns(self.nodes[i].ns)).fold(1e-9, f64::max);
        // 右邊留給末端的名字和時間
        let label_w = (w * 0.34).clamp(90.0, 200.0);
        let plot = (w - 2.0 * PAD - label_w).max(1.0);
        let xs = self.xs(max, plot, &leaf);
        let x = |i: usize| xs[i];
        let y = |i: usize| PAD + 22.0 + row[i] * ROW_H + ROW_H / 2.0;
        let ends = (0..n).filter(|i| leaf[*i]).map(|i| ns(self.nodes[i].ns));
        let early = ends.clone().fold(f64::INFINITY, f64::min);
        let late = ends.fold(0.0, f64::max);
        let mut out = vec![text(
            format!("偏斜 {:.3} ns", ns(self.skew_ns)),
            PAD,
            PAD + 9.0,
            col.fg,
            TextAlign::Left,
        )];
        if early < late {
            // 帶子照正反器實際畫的位置
            let (mut a, mut b) = (f64::INFINITY, 0.0_f64);
            for i in (0..n).filter(|i| leaf[*i]) {
                let t = ns(self.nodes[i].ns);
                if t == early {
                    a = a.min(x(i));
                }
                if t == late {
                    b = b.max(x(i));
                }
            }
            let b = b.max(a);
            out.push(rect(
                a,
                PAD + 22.0,
                b - a,
                self.rows().2 as f64 * ROW_H,
                mix(col.bg, c.z, 0.16),
            ));
        }
        for i in 0..n {
            if let Some(p) = self.parent(i) {
                out.push(line(
                    vec![
                        PathOp::MoveTo(x(p), y(p)),
                        PathOp::LineTo(x(p), y(i)),
                        PathOp::LineTo(x(i), y(i)),
                    ],
                    mix(col.bg, col.muted, 0.8),
                    1.5,
                    vec![],
                ));
            }
        }
        for (i, &is_leaf) in leaf.iter().enumerate() {
            let t = ns(self.nodes[i].ns);
            if !is_leaf {
                // 緩衝器：小三角，尖朝右
                out.push(Prim::Fill {
                    path: vec![
                        PathOp::MoveTo(x(i) - 4.0, y(i) - 5.0),
                        PathOp::LineTo(x(i) + 5.0, y(i)),
                        PathOp::LineTo(x(i) - 4.0, y(i) + 5.0),
                        PathOp::Close,
                    ],
                    color: css(col.fg),
                });
                continue;
            }
            let color = if early < late && t == early {
                col.accent
            } else if early < late && t == late {
                c.z
            } else {
                col.fg
            };
            out.push(rect(x(i) - 3.0, y(i) - 5.0, 8.0, 10.0, color));
            let value = format!("{t:.3}");
            let room = label_w - m.measure(&value, &font).width - 14.0;
            out.push(text(
                clip(m, &self.nodes[i].name, &font, room),
                w - PAD - label_w + 10.0,
                y(i),
                col.fg,
                TextAlign::Left,
            ));
            out.push(text(value, w - PAD, y(i), color, TextAlign::Right));
        }
        if self.nodes.len() > MAX_NODES {
            out.push(text(
                format!("只畫前 {MAX_NODES} 個節點（共 {} 個）", self.nodes.len()),
                PAD,
                self.height() - PAD - NOTE_H / 2.0,
                c.z,
                TextAlign::Left,
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chip_theme::COLORS;
    use qt_chart::render::text::FixedWidthMeasurer as M;

    const C: WaveColors = WaveColors {
        c: COLORS,
        x: 0xe5484d,
        z: 0xf5b301,
    };

    fn reds(p: &[Prim]) -> usize {
        p.iter()
            .filter(|p| matches!(p, Prim::Rect { color, .. } if color == "#e5484d"))
            .count()
    }

    #[test]
    fn late_part_is_red_only_past_required() {
        let mut p = TimingPath {
            stages: vec![
                PathStage {
                    name: "a".into(),
                    ns: 1.0,
                },
                PathStage {
                    name: "b".into(),
                    ns: 1.0,
                },
            ],
            period_ns: 3.0,
            required_ns: 2.5,
            slack_ns: 0.5,
        };
        assert_eq!(reds(&p.prims(360.0, &C, &M)), 0);
        (p.required_ns, p.slack_ns) = (1.5, -0.5);
        // 第二段超過的那一截：總長條一塊、自己那一列一塊
        assert_eq!(reds(&p.prims(360.0, &C, &M)), 2);
    }

    #[test]
    fn congestion_marks_overflow_and_bottom_row_is_first() {
        let g = Congestion {
            cols: 2,
            rows: 2,
            ratio: vec![1.5, 0.0, 0.0, 0.0],
        };
        let p = g.prims(360.0, &C);
        // 一格爆掉＋圖例的一個
        assert_eq!(reds(&p), 2);
        let (side, left) = g.cell(360.0);
        assert_eq!(g.cell_at(360.0, left + 1.0, PAD + side + 1.0), Some((0, 0)));
        assert_eq!(g.cell_at(360.0, left + 1.0, PAD + 1.0), Some((0, 1)));
        assert_eq!(g.cell_at(360.0, 0.0, 0.0), None);
        let bad = Congestion {
            cols: usize::MAX,
            rows: usize::MAX,
            ratio: vec![f64::NAN],
        };
        assert!(bad.height(360.0) < 10_000.0);
        assert!(!bad.prims(360.0, &C).is_empty());
    }

    fn node(parent: Option<usize>, t: f64) -> ClockNode {
        ClockNode {
            parent,
            name: "ff".into(),
            ns: t,
        }
    }

    #[test]
    fn clock_tree_keeps_branches_together() {
        let t = ClockTree {
            nodes: vec![
                node(None, 0.0),
                node(Some(0), 0.1),
                node(Some(0), 0.1),
                node(Some(1), 0.2),
                node(Some(2), 0.3),
                node(Some(1), 0.2),
            ],
            skew_ns: 0.1,
        };
        let (row, leaf, n) = t.rows();
        assert_eq!(n, 3);
        assert_eq!((row[3], row[5], row[4]), (0.0, 1.0, 2.0));
        assert_eq!((row[1], row[2], row[0]), (0.5, 2.0, 1.25));
        assert_eq!(leaf, [false, false, false, true, true, true]);
        // 上一級指到後面或自己：當根，不會繞圈
        let bad = ClockTree {
            nodes: vec![node(Some(1), 0.0), node(Some(1), f64::INFINITY)],
            skew_ns: 0.0,
        };
        assert_eq!(bad.rows().2, 2);
        assert!(!bad.prims(360.0, &C, &M).is_empty());
    }

    #[test]
    fn buffer_with_cut_children_is_not_a_leaf() {
        // 節點 1 的下一級排在上限之外：它是緩衝器，不能算成正反器
        let mut nodes = vec![node(None, 0.0); 2];
        nodes[1] = node(Some(0), 0.1);
        nodes.resize_with(MAX_NODES, || node(Some(0), 0.2));
        nodes.push(node(Some(1), 0.3));
        let t = ClockTree {
            nodes,
            skew_ns: 0.0,
        };
        let leaf = t.rows().1;
        assert!(!leaf[1]);
        assert!(leaf[2]);
    }

    #[test]
    fn clock_levels_do_not_stack_up() {
        // 正反器只比緩衝器晚 0.0001 ns（真的跑出來就是這樣）
        let t = ClockTree {
            nodes: vec![node(None, 0.0), node(Some(0), 0.272), node(Some(1), 0.2721)],
            skew_ns: 0.0,
        };
        let xs = t.xs(0.2721, 220.0, &t.rows().1);
        assert!(xs[2] - xs[1] >= LEVEL_GAP);
        assert!(xs[2] <= PAD + 220.0 + 4.0);
    }

    #[test]
    fn flops_keep_time_order_across_depths() {
        // 甲很深但早到，乙只隔一級但晚到：乙要畫在甲右邊
        let t = ClockTree {
            nodes: vec![
                node(None, 0.0),
                node(Some(0), 0.10),
                node(Some(1), 0.15),
                node(Some(2), 0.20),
                node(Some(0), 0.21),
            ],
            skew_ns: 0.01,
        };
        let xs = t.xs(0.21, 220.0, &t.rows().1);
        assert!(xs[4] > xs[3]);
        assert!(xs[1] >= xs[0] + LEVEL_GAP && xs[3] >= xs[2] + LEVEL_GAP);
    }

    fn says(p: &[Prim], part: &str) -> bool {
        p.iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.contains(part)))
    }

    #[test]
    fn over_the_limit_is_said_and_the_hotspot_survives() {
        let mut ratio = vec![0.1; 200 * 200];
        ratio[200 * 200 - 1] = 1.5;
        let g = Congestion {
            cols: 200,
            rows: 200,
            ratio,
        };
        let p = g.prims(360.0, &C);
        // 右上角那一格＋圖例的一個
        assert_eq!(reds(&p), 2);
        assert!(says(&p, "200×200"));
        let (side, left) = g.cell(360.0);
        assert_eq!(
            g.cell_at(360.0, left + side * 99.5, PAD + 1.0),
            Some((199, 199))
        );

        let t = ClockTree {
            nodes: std::iter::once(node(None, 0.0))
                .chain((0..600).map(|_| node(Some(0), 0.1)))
                .collect(),
            skew_ns: 0.0,
        };
        assert!(says(&t.prims(360.0, &C, &M), "共 601 個"));

        let path = TimingPath {
            stages: vec![
                PathStage {
                    name: "a".into(),
                    ns: 1.0,
                };
                300
            ],
            period_ns: 250.0,
            required_ns: 250.0,
            slack_ns: -50.0,
        };
        let p = path.prims(360.0, &C, &M);
        assert!(says(&p, "其餘 101 段"));
        // 超時的部分在併起來那段裡，一樣是紅的
        assert!(reds(&p) >= 2);
    }
}
