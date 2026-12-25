//! 兩個動手玩的圖（#1148）：自己擺元件看總線長變化、迷宮繞線一步一步走。
//! 這是練習用的小題目，線長和路徑在這裡算（電腦手機同一份），不是晶片流程的報告數字。
//! 格子座標：(行, 列)，(0, 0) 在左上。輸出 qt-chart 的 Prim（CSS 像素、pr=1）。
use qt_chart::render::text::{make_font, TextMeasurer};
use qt_chart::render::{LineCap, PathOp, Prim, TextAlign, TextBaseline};

use crate::wave::{clip, css, mix, WaveColors};

/// 棋盤一邊最多幾格
const MAX_SIDE: usize = 32;
use crate::shape::R_IN;

const PAD: f64 = 8.0;
const HEAD_H: f64 = 22.0;
const FONT_PX: f64 = 12.0;

/// 棋盤在畫面上的位置
#[derive(Clone, Copy)]
struct Board {
    cols: usize,
    rows: usize,
    side: f64,
    left: f64,
}

impl Board {
    fn new(cols: usize, rows: usize, w: f64) -> Self {
        let (cols, rows) = (cols.clamp(1, MAX_SIDE), rows.clamp(1, MAX_SIDE));
        let side = ((w - 2.0 * PAD) / cols as f64).clamp(1.0, 56.0);
        Self {
            cols,
            rows,
            side,
            left: (w - side * cols as f64) / 2.0,
        }
    }

    fn height(&self) -> f64 {
        PAD * 2.0 + HEAD_H + self.rows as f64 * self.side
    }

    fn origin(&self, col: usize, row: usize) -> (f64, f64) {
        (
            self.left + col as f64 * self.side,
            PAD + HEAD_H + row as f64 * self.side,
        )
    }

    fn center(&self, col: usize, row: usize) -> (f64, f64) {
        let (x, y) = self.origin(col, row);
        (x + self.side / 2.0, y + self.side / 2.0)
    }

    fn at(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        let i = ((x - self.left) / self.side).floor();
        let j = ((y - PAD - HEAD_H) / self.side).floor();
        (i >= 0.0 && j >= 0.0 && (i as usize) < self.cols && (j as usize) < self.rows)
            .then_some((i as usize, j as usize))
    }

    /// 一格的底：留 1 像素當格線
    fn tile(&self, col: usize, row: usize, color: u32) -> Prim {
        let (x, y) = self.origin(col, row);
        Prim::Rect {
            x,
            y,
            w: (self.side - 1.0).max(1.0),
            h: (self.side - 1.0).max(1.0),
            color: css(color),
        }
    }
}

fn text(s: String, x: f64, y: f64, color: u32, align: TextAlign) -> Prim {
    Prim::Text {
        text: s,
        x,
        // y 給字的中線
        y: y + FONT_PX * 0.35,
        font: make_font(FONT_PX, "sans-serif", None),
        color: css(color),
        align,
        baseline: TextBaseline::Alphabetic,
    }
}

fn line(path: Vec<PathOp>, color: u32, width: f64) -> Prim {
    Prim::Stroke {
        path,
        color: css(color),
        width,
        dash: vec![],
        cap: LineCap::Round,
    }
}

// ───────── 擺元件 ─────────

/// 擺到一半的樣子：拿著哪顆、一開始多長。電腦、手機同一份
#[derive(Clone, Debug, PartialEq)]
pub struct Placing {
    pub now: Placement,
    pub picked: Option<usize>,
    pub start: usize,
}

impl Placing {
    pub fn lesson() -> Placing {
        let now = Placement::lesson();
        Placing {
            start: now.wirelength(),
            now,
            picked: None,
        }
    }

    /// 點了畫布寬 `w` 的 (x, y)：沒拿著就拿起那顆，拿著就放到那格；點到棋盤外不動
    pub fn tap(&mut self, w: f64, x: f64, y: f64) {
        let Some((col, row)) = self.now.cell_at(w, x, y) else {
            return;
        };
        match self.picked.take() {
            Some(i) => {
                self.now.move_to(i, col, row);
            }
            None => self.picked = self.now.block_at(col, row),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub name: String,
    pub col: usize,
    pub row: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    pub cols: usize,
    pub rows: usize,
    pub blocks: Vec<Block>,
    /// 一條線接哪幾個元件（blocks 的序號）
    pub nets: Vec<Vec<usize>>,
}

/// 線的顏色輪著用
const NET_COLORS: [u32; 6] = [0x3b82f6, 0xf97316, 0xa855f7, 0x14b8a6, 0xec4899, 0x84cc16];

/// 第 8 站那題的目標：總線長做到這麼短就算過（工具也不保證找到最短的）
pub const PLACE_GOAL: usize = 14;

impl Placement {
    /// 第 8 站的題：4 位元計數器簡化成 9 塊，一開始擺得很散
    pub fn lesson() -> Placement {
        let at = |name: &str, col, row| Block {
            name: name.into(),
            col,
            row,
        };
        Placement {
            cols: 5,
            rows: 4,
            blocks: vec![
                at("en", 4, 3),
                at("rst", 0, 0),
                at("+1", 4, 0),
                at("mux", 0, 3),
                at("FF0", 2, 0),
                at("FF1", 4, 2),
                at("FF2", 0, 1),
                at("FF3", 2, 3),
                at("out", 1, 1),
            ],
            nets: vec![
                vec![0, 3],
                vec![1, 4],
                vec![2, 3],
                vec![3, 4],
                vec![3, 5],
                vec![3, 6],
                vec![3, 7],
                vec![4, 2],
                vec![4, 5, 6, 7, 8],
            ],
        }
    }

    fn board(&self, w: f64) -> Board {
        Board::new(self.cols, self.rows, w)
    }

    /// 這條線上、座標在棋盤內的元件
    fn pins(&self, net: &[usize]) -> Vec<&Block> {
        net.iter()
            .filter_map(|i| self.blocks.get(*i))
            .filter(|b| b.col < self.cols.min(MAX_SIDE) && b.row < self.rows.min(MAX_SIDE))
            .collect()
    }

    /// 總線長：每條線取「包住所有接點的框」的半周長（格數），加起來
    pub fn wirelength(&self) -> usize {
        self.nets
            .iter()
            .map(|n| {
                let pins = self.pins(n);
                let span = |f: fn(&Block) -> usize| {
                    let v = pins.iter().map(|b| f(b));
                    v.clone().max().unwrap_or(0) - v.min().unwrap_or(0)
                };
                span(|b| b.col) + span(|b| b.row)
            })
            .sum()
    }

    pub fn block_at(&self, col: usize, row: usize) -> Option<usize> {
        self.blocks
            .iter()
            .position(|b| b.col == col && b.row == row)
    }

    /// 把第 i 個搬到那一格；那格有別的就交換。出界或沒這個元件回 false
    pub fn move_to(&mut self, i: usize, col: usize, row: usize) -> bool {
        if i >= self.blocks.len()
            || col >= self.cols.min(MAX_SIDE)
            || row >= self.rows.min(MAX_SIDE)
        {
            return false;
        }
        let (from_col, from_row) = (self.blocks[i].col, self.blocks[i].row);
        if let Some(j) = self.block_at(col, row) {
            (self.blocks[j].col, self.blocks[j].row) = (from_col, from_row);
        }
        (self.blocks[i].col, self.blocks[i].row) = (col, row);
        true
    }

    pub fn height(&self, w: f64) -> f64 {
        self.board(w).height()
    }

    pub fn cell_at(&self, w: f64, x: f64, y: f64) -> Option<(usize, usize)> {
        self.board(w).at(x, y)
    }

    /// `picked`：正拿著的元件；`start`：一開始的總線長，寫在旁邊比
    pub fn prims(
        &self,
        w: f64,
        c: &WaveColors,
        m: &dyn TextMeasurer,
        picked: Option<usize>,
        start: Option<usize>,
    ) -> Vec<Prim> {
        let col = &c.c;
        let g = self.board(w);
        let now = self.wirelength();
        let font = make_font(FONT_PX, "sans-serif", None);
        let mut out = vec![text(
            match start {
                Some(s) => format!("總線長 {now}（一開始 {s}）"),
                None => format!("總線長 {now}"),
            },
            g.left,
            PAD + 9.0,
            if start.is_some_and(|s| now < s) {
                col.accent
            } else {
                col.fg
            },
            TextAlign::Left,
        )];
        for j in 0..g.rows {
            for i in 0..g.cols {
                out.push(g.tile(i, j, mix(col.bg, col.muted, 0.12)));
            }
        }
        for (k, net) in self.nets.iter().enumerate() {
            let pts: Vec<(f64, f64)> = self
                .pins(net)
                .iter()
                .map(|b| g.center(b.col, b.row))
                .collect();
            if pts.len() < 2 {
                continue;
            }
            // 同一條線的接點都拉到中間；每條錯開一點，重疊的也看得出是兩條
            let n = pts.len() as f64;
            let off = (k % 5) as f64 * 2.0 - 4.0;
            let mid = (
                pts.iter().map(|p| p.0).sum::<f64>() / n + off,
                pts.iter().map(|p| p.1).sum::<f64>() / n + off,
            );
            let path = pts
                .iter()
                .flat_map(|p| [PathOp::MoveTo(mid.0, mid.1), PathOp::LineTo(p.0, p.1)])
                .collect();
            out.push(line(path, NET_COLORS[k % NET_COLORS.len()], 2.0));
        }
        for (i, b) in self.blocks.iter().enumerate() {
            if b.col >= g.cols || b.row >= g.rows {
                continue;
            }
            let (cx, cy) = g.center(b.col, b.row);
            let r = g.side * 0.36;
            let shape = vec![
                PathOp::RoundRect(cx - r, cy - r, 2.0 * r, 2.0 * r, [(R_IN as f64).min(r); 4]),
                PathOp::Close,
            ];
            out.push(Prim::Fill {
                path: shape.clone(),
                color: css(if picked == Some(i) {
                    col.accent
                } else {
                    mix(col.bg, col.fg, 0.2)
                }),
            });
            out.push(line(shape, col.fg, 1.0));
            out.push(text(
                clip(m, &b.name, &font, 2.0 * r - 2.0),
                cx,
                cy,
                if picked == Some(i) { col.bg } else { col.fg },
                TextAlign::Center,
            ));
        }
        out
    }
}

// ───────── 迷宮繞線 ─────────

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Maze {
    pub cols: usize,
    pub rows: usize,
    pub walls: Vec<(usize, usize)>,
    pub from: (usize, usize),
    pub to: (usize, usize),
}

/// 走完整個過程的結果
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    /// 每一格離起點幾步（沒走到是 None），一列一列
    pub dist: Vec<Option<usize>>,
    /// 擴散了幾波（走到終點就停）
    pub waves: usize,
    /// 找到的路，起點到終點；走不到是空的
    pub path: Vec<(usize, usize)>,
}

impl Route {
    /// 一步一步走總共幾步：先一波一波擴散，再從終點一格一格退回起點
    pub fn steps(&self) -> usize {
        self.waves + self.path.len()
    }
}

impl Maze {
    /// 第 10 站的題：牆是別的線和元件佔掉的地方，直走過不去
    pub fn lesson() -> Maze {
        let mut walls: Vec<(usize, usize)> = (0..5).map(|y| (3, y)).collect();
        walls.extend((2..7).map(|y| (6, y)));
        walls.extend([(1, 5), (2, 5), (7, 2), (8, 2), (8, 5), (9, 5)]);
        Maze {
            cols: 10,
            rows: 7,
            walls,
            from: (0, 3),
            to: (9, 3),
        }
    }

    fn board(&self, w: f64) -> Board {
        Board::new(self.cols, self.rows, w)
    }

    /// Lee 演算法：從起點一波一波往外標步數，碰到終點再沿著步數少 1 的方向走回來
    pub fn route(&self) -> Route {
        let g = self.board(0.0);
        let (cols, rows) = (g.cols, g.rows);
        let inside = |p: (usize, usize)| p.0 < cols && p.1 < rows;
        let at = |p: (usize, usize)| p.1 * cols + p.0;
        let mut wall = vec![false; cols * rows];
        for &p in self.walls.iter().filter(|p| inside(**p)) {
            wall[at(p)] = true;
        }
        let near = |(x, y): (usize, usize)| {
            [
                (x + 1, y),
                (x, y + 1),
                (x.wrapping_sub(1), y),
                (x, y.wrapping_sub(1)),
            ]
            .into_iter()
            .filter(move |&p| inside(p))
        };
        let mut r = Route {
            dist: vec![None; cols * rows],
            waves: 0,
            path: vec![],
        };
        if !inside(self.from) || !inside(self.to) || wall[at(self.from)] || wall[at(self.to)] {
            return r;
        }
        r.dist[at(self.from)] = Some(0);
        let mut front = vec![self.from];
        while !front.is_empty() && r.dist[at(self.to)].is_none() {
            let d = r.waves + 1;
            let mut next = vec![];
            for p in front {
                for q in near(p) {
                    if !wall[at(q)] && r.dist[at(q)].is_none() {
                        r.dist[at(q)] = Some(d);
                        next.push(q);
                    }
                }
            }
            if !next.is_empty() {
                r.waves = d;
            }
            front = next;
        }
        if let Some(mut d) = r.dist[at(self.to)] {
            let mut p = self.to;
            r.path.push(p);
            while d > 0 {
                d -= 1;
                match near(p).find(|q| r.dist[at(*q)] == Some(d)) {
                    Some(q) => p = q,
                    None => break,
                }
                r.path.push(p);
            }
            r.path.reverse();
        }
        r
    }

    pub fn height(&self, w: f64) -> f64 {
        self.board(w).height()
    }

    pub fn cell_at(&self, w: f64, x: f64, y: f64) -> Option<(usize, usize)> {
        self.board(w).at(x, y)
    }

    /// 畫走到第 `step` 步的樣子（0＝還沒開始，超過 `route().steps()` 當走完）
    pub fn prims(&self, w: f64, c: &WaveColors, step: usize) -> Vec<Prim> {
        let col = &c.c;
        let g = self.board(w);
        let r = self.route();
        let wave = step.min(r.waves);
        let back = step.saturating_sub(r.waves).min(r.path.len());
        let found = !r.path.is_empty();
        let title = if step == 0 {
            "按下一步開始擴散".to_string()
        } else if back == 0 && (step < r.waves || found) {
            format!("擴散第 {wave} 波")
        } else if !found {
            "走不到：被牆擋住了".to_string()
        } else if back < r.path.len() {
            format!("往回走 {back}／{}", r.path.len())
        } else {
            format!("找到了，線長 {}", r.path.len() - 1)
        };
        let mut out = vec![text(title, g.left, PAD + 9.0, col.fg, TextAlign::Left)];
        // 退回來的那一段（從終點往起點）
        let traced = &r.path[r.path.len() - back..];
        // 先鋪格子、再畫線、最後寫字，字才不會被線蓋住
        let mut marks = vec![];
        for j in 0..g.rows {
            for i in 0..g.cols {
                let p = (i, j);
                let d = r.dist[j * g.cols + i].filter(|d| *d <= wave);
                let wall = self.walls.contains(&p);
                let fill = if wall {
                    mix(col.bg, col.fg, 0.55)
                } else if traced.contains(&p) {
                    mix(col.bg, c.z, 0.4)
                } else if d == Some(wave) && back == 0 && step > 0 {
                    mix(col.bg, col.accent, 0.5)
                } else if d.is_some() {
                    mix(col.bg, col.accent, 0.2)
                } else {
                    mix(col.bg, col.muted, 0.12)
                };
                out.push(g.tile(i, j, fill));
                let (cx, cy) = g.center(i, j);
                if p == self.from || p == self.to {
                    let s = if p == self.from { "起" } else { "終" };
                    marks.push(text(s.into(), cx, cy, col.fg, TextAlign::Center));
                } else if let Some(d) = d.filter(|_| g.side >= 24.0) {
                    // 步數寫在左上角，中間留給走回來的線
                    let (x, y) = g.origin(i, j);
                    marks.push(text(
                        d.to_string(),
                        x + 4.0,
                        y + 9.0,
                        col.fg,
                        TextAlign::Left,
                    ));
                }
            }
        }
        if traced.len() > 1 {
            let path = traced
                .iter()
                .enumerate()
                .map(|(k, p)| {
                    let (x, y) = g.center(p.0, p.1);
                    if k == 0 {
                        PathOp::MoveTo(x, y)
                    } else {
                        PathOp::LineTo(x, y)
                    }
                })
                .collect();
            out.push(line(path, c.z, 3.0));
        }
        out.extend(marks);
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

    fn block(col: usize, row: usize) -> Block {
        Block {
            name: "g".into(),
            col,
            row,
        }
    }

    #[test]
    fn wirelength_follows_moves() {
        let mut p = Placement {
            cols: 4,
            rows: 4,
            blocks: vec![block(0, 0), block(3, 3), block(1, 0)],
            nets: vec![vec![0, 1], vec![0, 2, 99]],
        };
        assert_eq!(p.wirelength(), 6 + 1);
        assert!(p.move_to(1, 1, 1));
        assert_eq!(p.wirelength(), 2 + 1);
        // 搬到有人的格子：兩個交換
        assert!(p.move_to(0, 1, 0));
        assert_eq!((p.blocks[0].col, p.blocks[2].col), (1, 0));
        assert!(!p.move_to(0, 4, 0));
        assert!(!p.move_to(9, 0, 0));
        assert!(!p.prims(360.0, &C, &M, Some(0), Some(7)).is_empty());
    }

    #[test]
    fn cannot_move_off_the_drawn_board() {
        let mut p = Placement {
            cols: 100,
            rows: 100,
            blocks: vec![block(0, 0)],
            nets: vec![],
        };
        assert!(p.move_to(0, MAX_SIDE - 1, 0));
        assert!(!p.move_to(0, MAX_SIDE, 0));
        assert!(!p.move_to(0, 0, MAX_SIDE));
    }

    #[test]
    fn maze_goes_around_the_wall() {
        let mut m = Maze {
            cols: 3,
            rows: 3,
            walls: vec![(1, 0), (1, 1)],
            from: (0, 0),
            to: (2, 0),
        };
        let r = m.route();
        assert_eq!(r.path.len(), 7);
        assert_eq!(r.waves, 6);
        assert_eq!(r.steps(), 13);
        assert_eq!((r.path[0], r.path[6]), (m.from, m.to));
        assert_ne!(m.prims(360.0, &C, 0), m.prims(360.0, &C, r.steps()));
        assert_eq!(m.prims(360.0, &C, r.steps()), m.prims(360.0, &C, 999));
        m.walls.push((1, 2));
        let r = m.route();
        assert!(r.path.is_empty());
        let p = m.prims(360.0, &C, 999);
        assert!(p
            .iter()
            .any(|p| matches!(p, Prim::Text { text, .. } if text.contains("走不到"))));
    }

    #[test]
    fn odd_input_does_not_break() {
        let m = Maze {
            cols: usize::MAX,
            rows: 0,
            walls: vec![(999, 999)],
            from: (999, 0),
            to: (0, 0),
        };
        assert!(m.route().path.is_empty());
        assert!(!m.prims(360.0, &C, usize::MAX).is_empty());
        assert!(!Placement::default()
            .prims(0.0, &C, &M, None, None)
            .is_empty());
    }

    #[test]
    fn 課本的兩題_做得到也走得到() {
        let mut p = Placement::lesson();
        let start = p.wirelength();
        assert!(start > 2 * PLACE_GOAL, "一開始 {start}，要散得看得出差別");
        let best = [
            (0, 2),
            (1, 0),
            (0, 1),
            (1, 2),
            (1, 1),
            (2, 2),
            (1, 3),
            (2, 1),
            (2, 3),
        ];
        for (i, (c, r)) in best.into_iter().enumerate() {
            assert!(p.move_to(i, c, r));
        }
        assert!(p.wirelength() <= PLACE_GOAL, "{}", p.wirelength());
        let r = Maze::lesson().route();
        assert!(r.path.len() > 10, "要繞路，不能直走：{}", r.path.len());
    }
}
