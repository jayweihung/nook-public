//! 換迴圈的順序（#1452，課 chip-ai-map-01）：C = A × B 切塊，晶片裡只放得下現在這三塊。一步一步走，
//! 換掉的塊才要搬；C 換走要寫出去、換回來要讀回來，走完把手上那塊寫出去。
use super::inference::{index, press, seen, BLANK};
use super::*;

const SIZES: [[u32; 3]; 3] = [[2, 4, 4], [4, 4, 4], [1, 4, 4]];
const NAMES: [&str; 3] = ["A", "B", "C"];
/// 哪個矩陣留著 → 最裡面那圈是哪一個
const INNER: [&str; 3] = ["k", "i", "j"];
const SIDE: f64 = 10.0;
const GAP: f64 = 16.0;
const TILE: f64 = 30.0;
/// B 上面放它的名字
const UP: f64 = 24.0;
const BAR: f64 = 26.0;

/// 走到第幾步時的樣子
struct Walk {
    /// 各搬了幾塊（C 是讀加寫）
    moved: [u32; 3],
    /// 現在手上的三塊 (列, 行)
    held: [Option<(u32, u32)>; 3],
    /// 這一步剛換進來的
    fresh: [bool; 3],
}

/// 第 `n` 步（0 起）用到的 (i, j, k)：`stay` 決定哪一圈在最裡面，外面兩圈照 i、j、k 的先後
fn at(n: u32, [i, j, k]: [u32; 3], stay: usize) -> [u32; 3] {
    match stay {
        0 => [n / (j * k), n / k % j, n % k],
        1 => [n % i, n / (k * i), n / i % k],
        _ => [n / (k * j), n % j, n / j % k],
    }
}

fn walk(grid: [u32; 3], stay: usize, steps: u32) -> Walk {
    let mut w = Walk {
        moved: [0; 3],
        held: [None; 3],
        fresh: [false; 3],
    };
    // 寫出去過的 C 塊，再碰到要讀回來
    let mut touched = vec![];
    for n in 0..steps {
        let [i, j, k] = at(n, grid, stay);
        for (m, tile) in [(i, j), (j, k), (i, k)].into_iter().enumerate() {
            w.fresh[m] = w.held[m] != Some(tile);
            if !w.fresh[m] {
                continue;
            }
            if m < 2 {
                w.moved[m] += 1;
            } else {
                w.moved[2] += u32::from(w.held[2].is_some()) + u32::from(touched.contains(&tile));
                if !touched.contains(&tile) {
                    touched.push(tile);
                }
            }
            w.held[m] = Some(tile);
        }
    }
    if steps > 0 && steps == grid.iter().product::<u32>() {
        w.moved[2] += 1;
    }
    w
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Loops {
    grid: [u32; 3],
    stay: usize,
    step: u32,
    playing: bool,
    /// 上一種順序走完各搬幾塊
    last: Option<[u32; 3]>,
}

impl Loops {
    pub(super) fn new(params: &Value) -> Self {
        let mut grid = SIZES[0];
        for (i, side) in grid.iter_mut().enumerate() {
            if let Some(v) = params["grid"][i].as_f64().filter(|v| v.is_finite()) {
                *side = v.round().clamp(1.0, 4.0) as u32;
            }
        }
        let stay = match params["stay"].as_str() {
            Some("b") => 1,
            Some("c") => 2,
            _ => 0,
        };
        Self {
            grid,
            stay,
            step: 0,
            playing: false,
            last: None,
        }
    }

    fn total(&self) -> u32 {
        self.grid.iter().product()
    }

    /// 三種按的大小；課給了別的就多一個
    fn sizes(&self) -> Vec<[u32; 3]> {
        let mut out = SIZES.to_vec();
        if !out.contains(&self.grid) {
            out.push(self.grid);
        }
        out
    }

    fn go(&mut self, step: u32) {
        self.step = step.min(self.total());
    }

    /// 這種順序走完是什麼情形
    fn sentence(&self) -> String {
        let done = walk(self.grid, self.stay, self.total()).moved;
        let kept = NAMES[self.stay];
        let every: Vec<&str> = (0..2)
            .filter(|&m| done[m] == self.total())
            .map(|m| NAMES[m])
            .collect();
        let every = if every.is_empty() {
            String::new()
        } else {
            format!("，{} 每一步都換", every.join("、"))
        };
        let [i, j, k] = self.grid;
        let inner = [k, i, j][self.stay];
        if inner == 1 {
            format!(
                "{kept} 留著：最裡面的 {} 只有 1 塊，留不住{every}",
                INNER[self.stay]
            )
        } else if self.stay == 2 {
            format!("C 留著：C 只寫出去 {} 塊{every}", done[2])
        } else {
            format!("{kept} 留著：{kept} 只搬 {} 塊{every}", done[self.stay])
        }
    }

    fn lines(&self) -> Vec<Line> {
        let now = walk(self.grid, self.stay, self.step);
        let fresh: Vec<String> = (0..3)
            .filter_map(|m| {
                let (r, c) = now.held[m].filter(|_| now.fresh[m])?;
                Some(format!("{}({},{})", NAMES[m], r + 1, c + 1))
            })
            .collect();
        let [a, b, c] = now.moved;
        vec![
            line(
                "第幾步",
                format!("{}／{}", self.step, self.total()),
                Tone::Plain,
            ),
            line(
                "剛換進來",
                if fresh.is_empty() {
                    BLANK.to_string()
                } else {
                    fresh.join("、")
                },
                Tone::Plain,
            ),
            line(
                "搬了幾塊",
                format!("A {a}、B {b}、C {c}，共 {}", a + b + c),
                Tone::Plain,
            ),
            line("這種順序", self.sentence(), Tone::Plain),
        ]
    }

    /// (格子多大, C 的上緣, 橫條的上緣)
    fn shape(&self, w: f64) -> (f64, f64, f64) {
        let [i, j, k] = self.grid.map(f64::from);
        let t = ((w - 2.0 * SIDE - GAP) / (j + k)).min(TILE);
        let below = UP + j * t + GAP;
        (t, below, below + i * t + 30.0)
    }

    fn grids(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let [i, j, k] = self.grid;
        let (t, below, _) = self.shape(w);
        let now = walk(self.grid, self.stay, self.step);
        let right = SIDE + f64::from(j) * t + GAP;
        let places = [(SIDE, below, i, j), (right, UP, j, k), (right, below, i, k)];
        for (m, (left, top, rows, cols)) in places.into_iter().enumerate() {
            for r in 0..rows {
                for col in 0..cols {
                    let x = left + f64::from(col) * t + 1.0;
                    let y = top + f64::from(r) * t + 1.0;
                    let s = t - 2.0;
                    if now.held[m] != Some((r, col)) {
                        frame(out, x, y, s, s, mix(c.c.bg, c.c.line, 0.9));
                        continue;
                    }
                    fill(out, x, y, s, s, mix(c.c.bg, c.c.accent, 0.55));
                    if now.fresh[m] {
                        let mid = x + s / 2.0;
                        out.push(Prim::Fill {
                            path: vec![
                                PathOp::MoveTo(mid - 5.0, y - 1.0),
                                PathOp::LineTo(mid + 5.0, y - 1.0),
                                PathOp::LineTo(mid, y + 6.0),
                                PathOp::Close,
                            ],
                            color: css(c.c.fg),
                        });
                    } else {
                        frame_w(out, x, y, s, s, c.c.fg, 2.0);
                    }
                }
            }
        }
        for (name, x, y) in [
            ("A", SIDE, below - 9.0),
            ("B", right, UP - 11.0),
            ("C", right, below + f64::from(i) * t + 11.0),
        ] {
            text(out, name, x, y, c.c.fg, TextAlign::Left);
        }
    }

    fn bars(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let (_, _, top) = self.shape(w);
        let now = walk(self.grid, self.stay, self.step).moved;
        // 三種順序裡最多的那條當滿格，換順序尺不變
        let most = (0..3)
            .flat_map(|stay| walk(self.grid, stay, self.total()).moved)
            .max()
            .unwrap_or(1);
        let (left, right) = (SIDE + 20.0, w - 52.0);
        let x = |n: u32| left + (right - left) * f64::from(n) / f64::from(most);
        for m in 0..3 {
            let y = top + m as f64 * BAR;
            text(out, NAMES[m], SIDE, y + 9.0, c.c.fg, TextAlign::Left);
            fill(out, left, y, right - left, 18.0, mix(c.c.bg, c.c.line, 0.4));
            if now[m] > 0 {
                fill(out, left, y, x(now[m]) - left, 18.0, c.c.accent);
            }
            if let Some(last) = self.last {
                let at = x(last[m]);
                segment(out, (at, y - 3.0), (at, y + 21.0), c.z, 2.0, false);
            }
            text(
                out,
                now[m].to_string(),
                w - SIDE,
                y + 9.0,
                c.c.fg,
                TextAlign::Right,
            );
        }
        if self.last.is_some() {
            text(
                out,
                "黃線：上一種順序的總數",
                SIDE,
                top + 3.0 * BAR + 9.0,
                c.c.muted,
                TextAlign::Left,
            );
        }
    }
}

impl Panel for Loops {
    fn parts(&self) -> Vec<Part> {
        let sizes = self.sizes();
        vec![Part {
            knobs: vec![
                Knob::Slide {
                    key: "step".into(),
                    label: "步數".into(),
                    lo: 0.0,
                    hi: f64::from(self.total()),
                    step: 1.0,
                    v: f64::from(self.step),
                    text: format!("{}／{}", self.step, self.total()),
                },
                press("play", if self.playing { "停" } else { "播放" }),
                Knob::Pick {
                    key: "stay".into(),
                    label: "最裡面那圈".into(),
                    options: (0..3)
                        .map(|m| format!("{} 留著（{}）", NAMES[m], INNER[m]))
                        .collect(),
                    at: self.stay,
                },
                Knob::Pick {
                    key: "size".into(),
                    label: "大小".into(),
                    options: sizes
                        .iter()
                        .map(|[i, j, k]| format!("{i}×{j}×{k}"))
                        .collect(),
                    at: sizes.iter().position(|s| *s == self.grid).unwrap_or(0),
                },
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        self.shape(w).2 + 3.0 * BAR + 22.0
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        self.grids(w, c, &mut out);
        self.bars(w, c, &mut out);
        out
    }

    fn playing(&self) -> bool {
        self.playing
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "step" => {
                self.playing = false;
                self.go(index(v, self.total() as usize) as u32);
            }
            "play" => {
                self.playing = !self.playing;
                if self.playing && self.step == self.total() {
                    self.step = 0;
                }
            }
            "pause" => self.playing = false,
            "tick" if self.playing => {
                self.go(self.step + 1);
                self.playing = self.step < self.total();
            }
            "stay" => {
                let stay = index(v, 2);
                if stay != self.stay {
                    self.last = Some(walk(self.grid, self.stay, self.total()).moved);
                    self.stay = stay;
                    (self.step, self.playing) = (0, false);
                }
            }
            "size" => {
                let sizes = self.sizes();
                let grid = sizes[index(v, sizes.len() - 1)];
                if grid != self.grid {
                    self.grid = grid;
                    (self.step, self.playing, self.last) = (0, false, None);
                }
            }
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"grid": self.grid, "stay": self.stay, "step": self.step, "last": self.last})
    }

    fn load(&mut self, v: &Value) {
        if let Ok(grid) = serde_json::from_value::<[u32; 3]>(v["grid"].clone()) {
            self.grid = grid.map(|s| s.clamp(1, 4));
        }
        self.stay = super::inference::saved(v, "stay", self.stay, 2);
        self.go(v["step"].as_u64().unwrap_or(0).min(64) as u32);
        self.last = serde_json::from_value(v["last"].clone()).ok();
    }

    fn seen(&self) -> Vec<String> {
        let [i, j, k] = self.grid;
        seen(
            format!("{i}×{j}×{k}、{} 留著", NAMES[self.stay]),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    // mutation：迴圈順序、C 讀回和寫出算錯 → 對不上一步一步走的答案
    #[test]
    fn 走完各搬幾塊() {
        for (grid, want) in [
            ([2, 4, 4], [[8, 32, 56], [32, 16, 56], [32, 32, 8]]),
            ([4, 4, 4], [[16, 64, 112], [64, 16, 112], [64, 64, 16]]),
            ([1, 4, 4], [[4, 16, 28], [4, 16, 28], [16, 16, 4]]),
        ] {
            for (stay, want) in want.into_iter().enumerate() {
                let total = grid.iter().product::<u32>();
                assert_eq!(walk(grid, stay, total).moved, want, "{grid:?} {stay}");
            }
        }
    }

    // mutation：播完又從頭、換順序沒留上一種、重開掉步數 → 紅
    #[test]
    fn 播到最後就停_換順序留上一種_重開接回() {
        let mut m = Math::new("loops", &json!({})).unwrap();
        m.set("tick", 0.0);
        assert_eq!(m.parts()[0].lines[0].value, "0／32");
        // 手機回到這一課時送的：按鈕要回到「播放」
        let button = |m: &Math| {
            (m.parts()[0].knobs.iter())
                .find_map(|k| match k {
                    Knob::Press { key, label } if key == "play" => Some(label.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(button(&m), "播放");
        m.set("play", 0.0);
        assert_eq!(button(&m), "停");
        m.set("play", 0.0);
        assert_eq!(button(&m), "播放");
        m.set("play", 0.0);
        m.set("pause", 0.0);
        assert_eq!(button(&m), "播放");
        assert!(!m.playing());
        m.set("play", 0.0);
        for _ in 0..32 {
            assert!(m.playing());
            m.set("tick", 0.0);
        }
        assert!(!m.playing());
        assert_eq!(m.parts()[0].lines[0].value, "32／32");
        assert_eq!(m.parts()[0].lines[2].value, "A 8、B 32、C 56，共 96");
        m.set("stay", 2.0);
        m.set("step", 1.0);
        assert_eq!(m.parts()[0].lines[1].value, "A(1,1)、B(1,1)、C(1,1)");
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("loops", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }

    // mutation：窄螢幕格子或字出界、疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for grid in [[2, 4, 4], [4, 4, 4], [1, 4, 4], [1, 1, 1], [4, 1, 4]] {
            let mut l = Loops::new(&json!({ "grid": grid }));
            l.set("stay", 1.0);
            l.set("step", 1.0);
            for w in [328.0, 800.0] {
                let out = l.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                let areas: Vec<_> = (out.iter())
                    .filter_map(|p| match p {
                        Prim::Text {
                            text, x, y, align, ..
                        } => {
                            let wide: f64 = (text.chars())
                                .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
                                .sum::<f64>()
                                * FONT;
                            let at = match align {
                                TextAlign::Right => x - wide,
                                _ => *x,
                            };
                            Some((text, at, at + wide, y - FONT / 2.0, y + FONT / 2.0))
                        }
                        _ => None,
                    })
                    .collect();
                for (i, a) in areas.iter().enumerate() {
                    let inside = a.1 >= 0.0 && a.2 <= w && a.3 >= 0.0 && a.4 <= l.height(0, w);
                    assert!(inside, "{grid:?} {w} {} 出界 {a:?}", a.0);
                    for o in &areas[i + 1..] {
                        let hit = a.1 < o.2 && o.1 < a.2 && a.3 < o.4 && o.3 < a.4;
                        assert!(!hit, "{grid:?} {w} {} 疊到 {}", a.0, o.0);
                    }
                }
            }
        }
    }
}
