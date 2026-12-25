//! 狀態圖（#1121）：紅綠燈這種狀態機範例用。狀態照順序排成一個環（順時針），箭頭往行進方向的左邊彎，
//! 來回兩條自然分在兩側。條件字找一個不碰線、不蓋圈、不蓋別的字的位置放；找不到就改放編號，條件列在圖下面。
//! 哪個狀態是現在、剛走哪條、去過哪些由核心算，這裡只畫。輸出 qt-chart 的 Prim（CSS 像素、pr=1）。
use std::f64::consts::{PI, TAU};

use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

use crate::stats::Colors;
use crate::wave::{clip, css, mix};

const PAD: f64 = 8.0;
const FONT_PX: f64 = 12.0;
const NOTE_PX: f64 = 10.0;
/// 條件字一行的高
const LABEL_H: f64 = 14.0;
/// 圖下面的清單一行的高
const ROW_H: f64 = 18.0;
/// 最多畫幾個狀態、幾條箭頭（再多就看不清楚了）
const MAX_STATES: usize = 12;
const MAX_EDGES: usize = 32;
/// 一條箭頭拿幾個點描
const STEPS: usize = 48;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub name: String,
    /// 圈裡名字下面的小字，放不下就截短
    pub note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub when: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fsm {
    pub states: Vec<State>,
    pub edges: Vec<Edge>,
}

type Pt = (f64, f64);

/// (x, y, w, h)
type Box4 = (f64, f64, f64, f64);

struct Ring {
    nodes: Vec<Pt>,
    r: f64,
    h: f64,
}

/// 同一對 (from, to) 的併成一條
struct Arrow {
    pts: Vec<Pt>,
    /// 曲線的兩端和控制點（圓心到圓心），放字用
    curve: [Pt; 3],
    when: String,
    /// 剛走過的是這一條
    hot: bool,
    names: (usize, usize),
}

fn at(c: &[Pt; 3], t: f64) -> Pt {
    let u = 1.0 - t;
    (
        u * u * c[0].0 + 2.0 * u * t * c[1].0 + t * t * c[2].0,
        u * u * c[0].1 + 2.0 * u * t * c[1].1 + t * t * c[2].1,
    )
}

/// 行進方向左邊的單位法線（y 朝下的畫面）
fn left(dx: f64, dy: f64) -> Pt {
    let len = dx.hypot(dy).max(1e-9);
    (dy / len, -dx / len)
}

fn overlaps(a: Box4, b: Box4) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

fn hits_circle(b: Box4, c: Pt, r: f64) -> bool {
    let (x, y) = (c.0.clamp(b.0, b.0 + b.2), c.1.clamp(b.1, b.1 + b.3));
    (x - c.0).hypot(y - c.1) < r
}

fn inside(p: Pt, b: Box4) -> bool {
    p.0 > b.0 - 1.0 && p.0 < b.0 + b.2 + 1.0 && p.1 > b.1 - 1.0 && p.1 < b.1 + b.3 + 1.0
}

/// 一個 w×h 的字塊放在這條箭頭旁邊哪裡；`free` 回 false 的位置不要
fn place(a: &Arrow, w: f64, h: f64, free: &dyn Fn(Box4) -> bool) -> Option<Box4> {
    for dist in [3.0, 8.0, 14.0, 22.0] {
        for t in [0.5, 0.4, 0.6, 0.3, 0.7, 0.22, 0.78] {
            let (p, q) = (at(&a.curve, t - 0.02), at(&a.curve, t + 0.02));
            let m = left(q.0 - p.0, q.1 - p.1);
            let p = at(&a.curve, t);
            // 先放彎出去的那一側（左邊），放不下換另一側
            for side in [1.0, -1.0] {
                let off = dist + m.0.abs() * w / 2.0 + m.1.abs() * h / 2.0;
                let b = (
                    p.0 + side * m.0 * off - w / 2.0,
                    p.1 + side * m.1 * off - h / 2.0,
                    w,
                    h,
                );
                if free(b) {
                    return Some(b);
                }
            }
        }
    }
    None
}

struct Label {
    at: Box4,
    text: String,
    hot: bool,
}

impl Fsm {
    fn count(&self) -> usize {
        self.states.len().min(MAX_STATES)
    }

    fn ring(&self, w: f64) -> Ring {
        let n = self.count();
        let narrow = w < 420.0;
        let r = match (narrow, n > 6) {
            (true, true) => 23.0,
            // 四個以內位置夠，圈大一點，名字下面的小字才不會被截掉
            (true, false) if n <= 4 && w >= 300.0 => 34.0,
            (true, false) => 28.0,
            (false, _) => 34.0,
        };
        let rx = (w / 2.0 - PAD - r - if narrow { 24.0 } else { 60.0 }).clamp(r, 200.0);
        // 多的狀態環要高一點，隔壁兩個圈之間才放得下箭頭和字
        let mut ry = rx * if n <= 4 { 0.68 } else { 0.9 };
        if n > 2 {
            ry = ry.max((r + 26.0) / (PI / n as f64).sin());
        }
        // 兩個左右放；偶數個轉半格（4 個就是一個長方形），奇數個第一個在正上方
        let start = match n {
            2 => PI,
            n if n % 2 == 0 => -PI / 2.0 - PI / n as f64,
            _ => -PI / 2.0,
        };
        let unit: Vec<Pt> = (0..n)
            .map(|i| {
                let a = start + TAU * i as f64 / n as f64;
                (a.cos(), a.sin())
            })
            .collect();
        let top = unit.iter().map(|u| u.1).fold(0.0, f64::min);
        let bottom = unit.iter().map(|u| u.1).fold(0.0, f64::max);
        // 上下各留箭頭彎出去和一行字的地方
        let margin = if n.is_multiple_of(2) {
            // 最上、最下一排是平的一條：只留它真的彎出去多高
            let len = 2.0 * rx * (PI / n as f64).sin();
            let back = |e: &Edge| self.edges.iter().any(|b| (b.from, b.to) == (e.to, e.from));
            let bend = match self.edges.iter().any(back) {
                true => (len * 0.17).max(16.0),
                false => len * 0.1,
            };
            (bend + LABEL_H + 8.0).clamp(r + 6.0, r + 30.0)
        } else {
            r + 30.0
        };
        let flat = if n == 2 { 0.0 } else { ry };
        let cy = PAD + margin - top * flat;
        Ring {
            nodes: unit
                .iter()
                .map(|u| (w / 2.0 + u.0 * rx, cy + u.1 * flat))
                .collect(),
            r,
            h: cy + bottom * flat + margin + PAD,
        }
    }

    fn arrows(&self, ring: &Ring, last: Option<usize>) -> Vec<Arrow> {
        let n = self.count();
        let ok = |e: &Edge| e.from < n && e.to < n && e.from != e.to;
        let mut out: Vec<Arrow> = vec![];
        for (i, e) in self.edges.iter().enumerate().take(MAX_EDGES) {
            if !ok(e) {
                continue;
            }
            if let Some(a) = out.iter_mut().find(|a| a.names == (e.from, e.to)) {
                if !e.when.is_empty() {
                    if !a.when.is_empty() {
                        a.when.push('／');
                    }
                    a.when.push_str(&e.when);
                }
                a.hot |= last == Some(i);
                continue;
            }
            let (p, q) = (ring.nodes[e.from], ring.nodes[e.to]);
            let len = (q.0 - p.0).hypot(q.1 - p.1);
            let both = self
                .edges
                .iter()
                .take(MAX_EDGES)
                .any(|b| (b.from, b.to) == (e.to, e.from));
            let bend = if both {
                (len * 0.17).max(16.0)
            } else {
                len * 0.1
            };
            let m = left(q.0 - p.0, q.1 - p.1);
            let ctrl = (
                (p.0 + q.0) / 2.0 + m.0 * bend * 2.0,
                (p.1 + q.1) / 2.0 + m.1 * bend * 2.0,
            );
            let curve = [p, ctrl, q];
            let clear = |x: Pt, c: Pt| (x.0 - c.0).hypot(x.1 - c.1) > ring.r + 2.0;
            let pts = (0..=STEPS)
                .map(|k| at(&curve, k as f64 / STEPS as f64))
                .filter(|x| clear(*x, p) && clear(*x, q))
                .collect();
            out.push(Arrow {
                pts,
                curve,
                when: e.when.clone(),
                hot: last == Some(i),
                names: (e.from, e.to),
            });
        }
        out
    }

    /// 條件字放在哪；放不下的改放編號，回傳的第二個是圖下面那份清單
    fn labels(
        &self,
        w: f64,
        ring: &Ring,
        arrows: &[Arrow],
        m: &dyn TextMeasurer,
    ) -> (Vec<Label>, Vec<(String, bool)>) {
        let font = make_font(FONT_PX, "sans-serif", None);
        let mut done: Vec<Label> = vec![];
        let mut list = vec![];
        for a in arrows.iter().filter(|a| !a.when.is_empty()) {
            let free = |b: Box4| {
                b.0 >= 1.0
                    && b.1 >= 1.0
                    && b.0 + b.2 <= w - 1.0
                    && b.1 + b.3 <= ring.h - 1.0
                    && !ring.nodes.iter().any(|c| hits_circle(b, *c, ring.r + 2.0))
                    && !done.iter().any(|l| overlaps(b, l.at))
                    && !arrows.iter().any(|x| {
                        x.pts.windows(2).any(|s| {
                            // 兩點之間補幾個點，細的字塊才不會剛好落在縫裡
                            (0..4).any(|k| {
                                let t = k as f64 / 4.0;
                                inside(
                                    (
                                        s[0].0 + (s[1].0 - s[0].0) * t,
                                        s[0].1 + (s[1].1 - s[0].1) * t,
                                    ),
                                    b,
                                )
                            })
                        })
                    })
            };
            let width = m.measure(&a.when, &font).width + 4.0;
            if let Some(b) = place(a, width, LABEL_H, &free) {
                done.push(Label {
                    at: b,
                    text: a.when.clone(),
                    hot: a.hot,
                });
                continue;
            }
            let num = (list.len() + 1).to_string();
            let b = place(a, LABEL_H, LABEL_H, &free).unwrap_or_else(|| {
                // 連編號都沒地方：壓在線的正中間
                let p = at(&a.curve, 0.5);
                (p.0 - LABEL_H / 2.0, p.1 - LABEL_H / 2.0, LABEL_H, LABEL_H)
            });
            done.push(Label {
                at: b,
                text: num.clone(),
                hot: a.hot,
            });
            let name = |i: usize| self.states[i].name.as_str();
            list.push((
                format!("{num}　{}→{}：{}", name(a.names.0), name(a.names.1), a.when),
                a.hot,
            ));
        }
        (done, list)
    }

    pub fn height(&self, w: f64, m: &dyn TextMeasurer) -> f64 {
        if self.count() == 0 {
            return 0.0;
        }
        let ring = self.ring(w);
        let arrows = self.arrows(&ring, None);
        ring.h + self.labels(w, &ring, &arrows, m).1.len() as f64 * ROW_H
    }

    /// 點到第幾個狀態
    pub fn hit(&self, w: f64, x: f64, y: f64) -> Option<usize> {
        if self.count() == 0 {
            return None;
        }
        let ring = self.ring(w);
        (ring.nodes.iter()).position(|c| (x - c.0).hypot(y - c.1) <= ring.r + 4.0)
    }

    /// 第 i 個狀態在圖上從多高到多高，捲到看得見用
    pub fn span(&self, w: f64, i: usize) -> Option<(f64, f64)> {
        let ring = (i < self.count()).then(|| self.ring(w))?;
        let y = ring.nodes[i].1;
        Some((y - ring.r, y + ring.r))
    }

    /// `now` 現在的狀態（填色）、`last_edge` 剛走過的是 `edges` 的第幾個（加粗）、
    /// `seen[i]` 是真的代表第 i 個狀態去過（外框亮一點）
    pub fn prims(
        &self,
        w: f64,
        now: Option<usize>,
        last_edge: Option<usize>,
        seen: &[bool],
        c: &Colors,
        m: &dyn TextMeasurer,
    ) -> Vec<Prim> {
        if self.count() == 0 {
            return vec![];
        }
        let ring = self.ring(w);
        let arrows = self.arrows(&ring, last_edge);
        let (labels, list) = self.labels(w, &ring, &arrows, m);
        let mut out = vec![];
        let stroke = |path: Vec<PathOp>, color: u32, width: f64| Prim::Stroke {
            path,
            color: css(color),
            width,
            dash: vec![],
            cap: LineCap::Butt,
        };
        let text = |s: String, x: f64, y: f64, px: f64, color: u32, align: TextAlign| Prim::Text {
            text: s,
            x,
            // y 是字的中線
            y: y + px * 0.35,
            font: make_font(px, "sans-serif", None),
            color: css(color),
            align,
            baseline: TextBaseline::Alphabetic,
        };
        let quiet = mix(c.bg, c.muted, 0.85);
        // 剛走過的最後畫，蓋在別條上面
        for hot in [false, true] {
            for a in arrows.iter().filter(|a| a.hot == hot) {
                let (color, width) = if hot { (c.accent, 3.0) } else { (quiet, 1.3) };
                let Some(&tip) = a.pts.last() else { continue };
                let path = (a.pts.iter().enumerate())
                    .map(|(i, p)| match i {
                        0 => PathOp::MoveTo(p.0, p.1),
                        _ => PathOp::LineTo(p.0, p.1),
                    })
                    .collect();
                out.push(stroke(path, color, width));
                let back = a.pts[a.pts.len().saturating_sub(3)];
                let len = (tip.0 - back.0).hypot(tip.1 - back.1).max(1e-9);
                let d = ((tip.0 - back.0) / len, (tip.1 - back.1) / len);
                let (long, half) = if hot { (11.0, 6.0) } else { (8.0, 4.5) };
                let base = (tip.0 - d.0 * long, tip.1 - d.1 * long);
                out.push(Prim::Fill {
                    path: vec![
                        PathOp::MoveTo(tip.0 + d.0, tip.1 + d.1),
                        PathOp::LineTo(base.0 - d.1 * half, base.1 + d.0 * half),
                        PathOp::LineTo(base.0 + d.1 * half, base.1 - d.0 * half),
                        PathOp::Close,
                    ],
                    color: css(color),
                });
            }
        }
        let font = make_font(FONT_PX, "sans-serif", None);
        let small = make_font(NOTE_PX, "sans-serif", None);
        for (i, (p, s)) in ring.nodes.iter().zip(&self.states).enumerate() {
            let is_now = now == Some(i);
            let was = seen.get(i).copied().unwrap_or(false);
            let circle = vec![PathOp::Arc(p.0, p.1, ring.r, 0.0, TAU, false)];
            let fill = if is_now {
                c.accent
            } else {
                mix(c.bg, c.muted, 0.12)
            };
            out.push(Prim::Fill {
                path: circle.clone(),
                color: css(fill),
            });
            let (edge, width) = match (is_now, was) {
                (true, _) => (c.fg, 2.0),
                (false, true) => (mix(c.bg, c.accent, 0.8), 2.0),
                _ => (mix(c.bg, c.muted, 0.5), 1.0),
            };
            out.push(stroke(circle, edge, width));
            let room = ring.r * 2.0 - 8.0;
            let ink = if is_now { c.bg } else { c.fg };
            let name = clip(m, &s.name, &font, room);
            if s.note.is_empty() {
                out.push(text(name, p.0, p.1, FONT_PX, ink, TextAlign::Center));
                continue;
            }
            out.push(text(name, p.0, p.1 - 6.0, FONT_PX, ink, TextAlign::Center));
            out.push(text(
                clip(m, &s.note, &small, room),
                p.0,
                p.1 + 9.0,
                NOTE_PX,
                if is_now { c.bg } else { c.muted },
                TextAlign::Center,
            ));
        }
        for l in labels {
            let (x, y) = (l.at.0 + l.at.2 / 2.0, l.at.1 + l.at.3 / 2.0);
            let color = if l.hot { c.accent } else { c.fg };
            out.push(text(l.text, x, y, FONT_PX, color, TextAlign::Center));
        }
        for (i, (line, hot)) in list.into_iter().enumerate() {
            let y = ring.h + i as f64 * ROW_H + ROW_H / 2.0 - PAD / 2.0;
            out.push(text(
                clip(m, &line, &font, w - PAD * 2.0),
                PAD,
                y,
                FONT_PX,
                if hot { c.accent } else { c.fg },
                TextAlign::Left,
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chip_theme::COLORS as C;
    use qt_chart::render::text::FixedWidthMeasurer as M;

    fn fsm(n: usize, edges: &[(usize, usize, &str)]) -> Fsm {
        Fsm {
            states: (0..n)
                .map(|i| State {
                    name: format!("S{i}"),
                    note: "等".into(),
                })
                .collect(),
            edges: edges
                .iter()
                .map(|&(from, to, when)| Edge {
                    from,
                    to,
                    when: when.into(),
                })
                .collect(),
        }
    }

    fn ring_edges(n: usize, back: bool) -> Fsm {
        let mut e: Vec<(usize, usize, &str)> = (0..n).map(|i| (i, (i + 1) % n, "go＝1")).collect();
        if back {
            e.extend((1..n).map(|i| (i, 0, "rst")));
        }
        fsm(n, &e)
    }

    // mutation：字不避線、不避圈、不避別的字，或放到畫面外 → 紅
    #[test]
    fn labels_never_cover_lines_circles_or_each_other() {
        for n in 2..=8 {
            for back in [false, true] {
                for w in [320.0, 600.0] {
                    let f = ring_edges(n, back);
                    let ring = f.ring(w);
                    let arrows = f.arrows(&ring, None);
                    let (labels, list) = f.labels(w, &ring, &arrows, &M);
                    let what = format!("n={n} back={back} w={w}");
                    assert_eq!(labels.len(), arrows.len(), "{what}：每條都有條件或編號");
                    for (i, l) in labels.iter().enumerate() {
                        let b = l.at;
                        assert!(b.0 >= 0.0 && b.0 + b.2 <= w, "{what} {b:?}");
                        assert!(
                            !ring.nodes.iter().any(|c| hits_circle(b, *c, ring.r)),
                            "{what} 字蓋到圈"
                        );
                        assert!(
                            !labels[i + 1..].iter().any(|o| overlaps(b, o.at)),
                            "{what} 字疊字"
                        );
                        assert!(
                            !arrows.iter().any(|a| a.pts.iter().any(|p| inside(*p, b))),
                            "{what} {} 壓線",
                            l.text
                        );
                    }
                    for (i, a) in ring.nodes.iter().enumerate() {
                        assert!(a.0 - ring.r >= 0.0 && a.0 + ring.r <= w, "{what}");
                        for b in &ring.nodes[i + 1..] {
                            assert!(
                                (a.0 - b.0).hypot(a.1 - b.1) > ring.r * 2.0 + 10.0,
                                "{what} 圈疊圈"
                            );
                        }
                    }
                    // 只有一圈的簡單狀態機不必靠清單
                    if !back && n <= 6 {
                        assert!(list.is_empty(), "{what} {list:?}");
                    }
                }
            }
        }
    }

    // mutation：來回兩條彎同一側、同一對的兩個條件畫兩條 → 紅
    #[test]
    fn two_way_arrows_are_apart_and_same_pair_merges() {
        let f = fsm(3, &[(0, 1, "a"), (1, 0, "b"), (0, 1, "c")]);
        let ring = f.ring(320.0);
        let arrows = f.arrows(&ring, Some(2));
        assert_eq!(arrows.len(), 2);
        assert_eq!(arrows[0].when, "a／c");
        assert!(arrows[0].hot && !arrows[1].hot, "併起來的任一個走過就加粗");
        let (p, q) = (at(&arrows[0].curve, 0.5), at(&arrows[1].curve, 0.5));
        assert!((p.0 - q.0).hypot(p.1 - q.1) >= 30.0, "{p:?} {q:?}");
    }

    #[test]
    fn now_is_filled_and_hit_finds_the_circle() {
        let f = ring_edges(3, false);
        let ring = f.ring(320.0);
        for (i, c) in ring.nodes.iter().enumerate() {
            assert_eq!(f.hit(320.0, c.0, c.1), Some(i));
        }
        assert_eq!(f.hit(320.0, 1.0, 1.0), None);
        let filled = |p: &[Prim]| {
            p.iter()
                .filter(|p| matches!(p, Prim::Fill { color, .. } if *color == css(C.accent)))
                .count()
        };
        assert_eq!(filled(&f.prims(320.0, None, None, &[], &C, &M)), 0);
        assert_eq!(filled(&f.prims(320.0, Some(1), None, &[], &C, &M)), 1);
        // 剛走過的箭頭：線加箭頭頭各一個是強調色
        assert_eq!(filled(&f.prims(320.0, Some(1), Some(0), &[], &C, &M)), 2);
    }

    #[test]
    fn bad_input_draws_nothing_odd() {
        assert!(Fsm::default()
            .prims(320.0, None, None, &[], &C, &M)
            .is_empty());
        assert_eq!(Fsm::default().height(320.0, &M), 0.0);
        let f = fsm(1, &[(0, 0, "x"), (0, 9, "y"), (7, 0, "z")]);
        assert!(f.arrows(&f.ring(320.0), Some(1)).is_empty());
        assert!(f.height(320.0, &M) > 0.0);
        assert!(!f
            .prims(10.0, Some(5), Some(9), &[true; 3], &C, &M)
            .is_empty());
    }
}
