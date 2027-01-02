//! 快取：擠在哪幾組（#1452，課 chip-riscv-02）。沒中有三種：第一次、放不下、擠在同一組；
//! 直著走時快取明明放得下還是全部沒中，因為大半的組空著。最多 8192 次讀寫，一次一次真的走。
use super::inference::{index, saved, seen};
use super::*;
use std::collections::HashSet;

const WALKS: [&str; 3] = ["row", "col", "copy"];
const SIZES: [u32; 3] = [1, 4, 16];
const LINES: [u32; 2] = [16, 64];
/// 0＝不分組
const WAYS: [u32; 4] = [1, 2, 4, 0];
/// 表是 N×N 個 4 byte 的數；B 從 A 後面開始
const N: u32 = 64;
const B_AT: u32 = 16384;
/// 看得到、播得到的前幾次讀寫
const SHOWN: usize = 64;

const SIDE: f64 = 10.0;
const HEAD: f64 = 48.0;
const GRID: f64 = 170.0;
/// 比這窄，字和格子分成兩行
const NARROW: f64 = 640.0;

#[derive(Clone, Debug, PartialEq)]
struct Sim {
    misses: usize,
    accesses: usize,
    blocks: usize,
    sets: usize,
    ways: usize,
    /// 整趟跑完用到幾組
    #[cfg_attr(not(test), allow(dead_code))]
    used: usize,
    /// 走一趟（一列或一行 64 個數）碰到的組
    pass: Vec<bool>,
    /// 每一組換掉幾次
    evicted: Vec<u32>,
    /// 前 64 次讀寫：(第幾組, 有沒有中)
    first: Vec<(usize, bool)>,
}

/// 第 n 次讀寫的位址
fn address(walk: usize, n: u32) -> u32 {
    match walk {
        0 => n * 4,
        1 => (n % N * N + n / N) * 4,
        _ => (n % 2) * B_AT + n / 2 * 4,
    }
}

fn simulate(walk: usize, size: u32, line: u32, ways: u32) -> Sim {
    let blocks = (size * 1024 / line) as usize;
    let ways = if ways == 0 { blocks } else { ways as usize };
    let sets = blocks / ways;
    let accesses = if walk == 2 { 2 * N * N } else { N * N };
    let pass_len = if walk == 2 { 2 * N } else { N };
    // 每一組裡的塊，最久沒用的在前面
    let mut held: Vec<Vec<u32>> = vec![Vec::new(); sets];
    let mut sim = Sim {
        misses: 0,
        accesses: accesses as usize,
        blocks: 0,
        sets,
        ways,
        used: 0,
        pass: vec![false; sets],
        evicted: vec![0; sets],
        first: Vec::with_capacity(SHOWN),
    };
    let (mut touched, mut used) = (HashSet::new(), vec![false; sets]);
    for n in 0..accesses {
        let block = address(walk, n) / line;
        let set = block as usize % sets;
        touched.insert(block);
        used[set] = true;
        if n < pass_len {
            sim.pass[set] = true;
        }
        let here = &mut held[set];
        let hit = match here.iter().position(|b| *b == block) {
            Some(i) => {
                here.remove(i);
                true
            }
            None => {
                sim.misses += 1;
                if here.len() == ways {
                    here.remove(0);
                    sim.evicted[set] += 1;
                }
                false
            }
        };
        here.push(block);
        if sim.first.len() < SHOWN {
            sim.first.push((set, hit));
        }
    }
    sim.blocks = touched.len();
    sim.used = used.iter().filter(|u| **u).count();
    sim
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Cache {
    walk: usize,
    size: usize,
    line: usize,
    ways: usize,
    /// 走到前 64 次的第幾次；0＝還沒開始
    step: usize,
    playing: bool,
    sim: Sim,
    /// 同樣大小、一塊一樣，改成不分組會沒中幾次
    whole: usize,
    /// 換之前的三個數字
    last: Option<[f64; 3]>,
}

impl Cache {
    pub(super) fn new(params: &Value) -> Self {
        let pick = |key: &str, list: &[u32], default: usize| {
            let v = params[key].as_u64();
            list.iter()
                .position(|n| v == Some(u64::from(*n)))
                .unwrap_or(default)
        };
        let walk = params["walk"].as_str();
        let mut out = Self {
            walk: WALKS.iter().position(|w| walk == Some(w)).unwrap_or(0),
            size: pick("size", &SIZES, 1),
            line: pick("line", &LINES, 1),
            ways: pick("ways", &WAYS, 0),
            step: 0,
            playing: false,
            sim: simulate(0, 1, 64, 1),
            whole: 0,
            last: None,
        };
        out.run();
        out
    }

    fn run(&mut self) {
        self.sim = simulate(
            self.walk,
            SIZES[self.size],
            LINES[self.line],
            WAYS[self.ways],
        );
        self.whole = simulate(self.walk, SIZES[self.size], LINES[self.line], 0).misses;
    }

    /// [沒中 %, 平均幾拍, 一趟用到幾組]
    fn numbers(&self) -> [f64; 3] {
        let miss = self.sim.misses as f64 / self.sim.accesses as f64;
        [
            miss * 100.0,
            1.0 + miss * (60.0 + f64::from(LINES[self.line]) / 8.0),
            self.sim.pass.iter().filter(|p| **p).count() as f64,
        ]
    }

    fn headline(&self) -> String {
        let [miss, cost, _] = self.numbers();
        format!("沒中 {miss:.2} %，平均 {cost:.1} 拍")
    }

    fn reason(&self) -> String {
        let used = self.sim.pass.iter().filter(|p| **p).count();
        if self.sim.misses == self.sim.blocks {
            "只有每塊第一次沒中".into()
        } else if self.walk == 2 && self.sim.ways == 1 {
            "A 和 B 搶同一個位子".into()
        // 不分組也差不多差就是放不下；不分組好很多（至少少一半）才怪分組
        } else if used < self.sim.sets && self.whole * 2 <= self.sim.misses {
            format!("擠在 {used} 組，另外 {} 組空著", self.sim.sets - used)
        } else {
            "要的比放得下的多".into()
        }
    }

    fn lines(&self) -> Vec<Line> {
        let now = self.numbers();
        let moved = |i: usize, unit: &str, digits: usize| {
            self.last.map_or(String::new(), |l| {
                let d = now[i] - l[i];
                if d.abs() < 0.5 / 10f64.powi(digits as i32) {
                    "（沒變）".into()
                } else {
                    let way = if d > 0.0 { "多" } else { "少" };
                    format!("（{way} {:.digits$} {unit}）", d.abs())
                }
            })
        };
        let tone = if self.sim.misses == self.sim.blocks {
            Tone::Good
        } else {
            Tone::Bad
        };
        vec![
            line("原因", self.reason(), tone),
            line(
                "沒中",
                format!("{:.2} %{}", now[0], moved(0, "個百分點", 2)),
                Tone::Plain,
            ),
            line(
                "平均",
                format!("{:.1} 拍{}", now[1], moved(1, "拍", 1)),
                Tone::Plain,
            ),
            line(
                "走一趟用到",
                format!("{}／{} 組{}", now[2], self.sim.sets, moved(2, "組", 0)),
                Tone::Plain,
            ),
        ]
    }

    /// 現在正在看的那一次讀寫
    fn at(&self) -> Option<(usize, bool)> {
        self.step.checked_sub(1).map(|i| self.sim.first[i])
    }

    /// 格子圖怎麼排：(一列幾欄, 幾列組, 每組幾格高, 組列的間隔, 格高)
    fn tiles(&self) -> (usize, usize, usize, f64, f64) {
        let sim = &self.sim;
        // 不分組時那一組攤成好幾列
        let (cols, bands, deep) = if sim.sets == 1 {
            (32.min(sim.ways), 1, sim.ways.div_ceil(32))
        } else {
            let cols = if sim.sets > 256 { 64 } else { 32 }.min(sim.sets);
            (cols, sim.sets.div_ceil(cols), sim.ways)
        };
        let gap = if bands > 8 { 2.0 } else { 4.0 };
        let cell_h = ((GRID - gap * (bands - 1) as f64) / (bands * deep) as f64).min(32.0);
        (cols, bands, deep, gap, cell_h)
    }

    fn grid_height(&self) -> f64 {
        let (_, bands, deep, gap, cell_h) = self.tiles();
        bands as f64 * (cell_h * deep as f64 + gap) - gap
    }

    /// 快取的格子：一欄是一組，同一組的路疊在一起
    fn grid(&self, w: f64, top: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let sim = &self.sim;
        let full = w - 2.0 * SIDE;
        let (cols, _, deep, gap, cell_h) = self.tiles();
        let cell_w = full / cols as f64;
        let band_h = cell_h * deep as f64 + gap;
        let most = sim.evicted.iter().copied().max().unwrap_or(0).max(1);
        let now = self.at().map(|(set, _)| set);
        let space = |size: f64| if size > 6.0 { 1.0 } else { 0.5 };
        for set in 0..sim.sets {
            let (band, col) = (set / cols, set % cols);
            let x = SIDE + col as f64 * cell_w;
            let y = top + band as f64 * band_h;
            let used = sim.pass[set];
            let shade = 0.35 + 0.65 * f64::from(sim.evicted[set]) / f64::from(most);
            for way in 0..sim.ways {
                let (x, y) = if sim.sets == 1 {
                    (
                        SIDE + (way % 32) as f64 * cell_w,
                        top + (way / 32) as f64 * cell_h,
                    )
                } else {
                    (x, y + way as f64 * cell_h)
                };
                let (bw, bh) = (cell_w - space(cell_w), cell_h - space(cell_h));
                if used {
                    fill(out, x, y, bw, bh, mix(c.c.bg, c.c.accent, shade));
                } else {
                    fill(out, x, y, bw, bh, mix(c.c.bg, c.c.line, 0.6));
                    if bw > 5.0 && bh > 5.0 {
                        fill(out, x + 1.0, y + 1.0, bw - 2.0, bh - 2.0, c.c.bg);
                    }
                }
            }
            if now == Some(set) {
                let (wide, high) = if sim.sets == 1 {
                    (full, cell_h * deep as f64)
                } else {
                    (cell_w, cell_h * deep as f64)
                };
                frame_w(out, x - 1.0, y - 1.0, wide + 1.0, high + 1.0, c.c.fg, 2.0);
            }
        }
    }

    /// 前 64 次讀寫：實心是有中，紅框是沒中
    fn strip(&self, w: f64, top: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let per = if w < NARROW { 32 } else { 64 };
        let cell = (w - 2.0 * SIDE) / per as f64;
        for (i, (_, hit)) in self.sim.first.iter().enumerate() {
            let x = SIDE + (i % per) as f64 * cell;
            let y = top + (i / per) as f64 * 22.0;
            if *hit {
                fill(out, x, y, cell - 2.0, 18.0, c.c.accent);
            } else {
                frame(out, x + 0.5, y + 0.5, cell - 3.0, 17.0, c.x);
            }
            if self.step == i + 1 {
                frame_w(out, x - 1.0, y - 2.0, cell, 22.0, c.c.fg, 2.0);
            }
        }
    }

    fn strip_height(w: f64) -> f64 {
        if w < NARROW {
            40.0
        } else {
            18.0
        }
    }

    /// 格子圖下面那行字開始的高度
    fn under_grid(&self) -> f64 {
        HEAD + self.grid_height() + 16.0
    }
}

impl Panel for Cache {
    fn parts(&self) -> Vec<Part> {
        let pick = |key: &str, label: &str, options: &[&str], at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options: options.iter().map(|s| s.to_string()).collect(),
            at,
        };
        let press = |key: &str, label: &str| Knob::Press {
            key: key.into(),
            label: label.into(),
        };
        vec![Part {
            knobs: vec![
                pick(
                    "walk",
                    "走法",
                    &["橫著走", "直著走", "抄到另一塊"],
                    self.walk,
                ),
                pick("size", "總共（KB）", &["1", "4", "16"], self.size),
                pick("line", "一塊（byte）", &["16", "64"], self.line),
                pick("ways", "幾路", &["1", "2", "4", "不分組"], self.ways),
                press("prev", "上一格"),
                press("next", "下一格"),
                press("play", if self.playing { "停" } else { "播放" }),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        self.under_grid() + 66.0 + Self::strip_height(w) + 26.0
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        text(
            &mut out,
            self.headline(),
            SIDE,
            12.0,
            c.c.fg,
            TextAlign::Left,
        );
        let tone = if self.sim.misses == self.sim.blocks {
            c.c.muted
        } else {
            c.x
        };
        text(&mut out, self.reason(), SIDE, 32.0, tone, TextAlign::Left);
        self.grid(w, HEAD, c, &mut out);
        let mut y = self.under_grid();
        let sets = self.sim.sets;
        let what = if sets == 1 {
            format!("全部算一組，裡面 {} 塊", self.sim.ways)
        } else {
            format!("一欄是一組，共 {sets} 組")
        };
        text(&mut out, what, SIDE, y, c.c.muted, TextAlign::Left);
        y += 18.0;
        let shade = "亮的是走一趟用到的，越亮換掉越多次";
        text(&mut out, shade, SIDE, y, c.c.muted, TextAlign::Left);
        y += 26.0;
        let title = "前 64 次讀寫：實心有中，紅框沒中";
        text(&mut out, title, SIDE, y, c.c.fg, TextAlign::Left);
        y += 14.0;
        self.strip(w, y, c, &mut out);
        y += Self::strip_height(w) + 14.0;
        let now = match self.at() {
            Some((set, hit)) => format!(
                "第 {} 次：{}，第 {set} 組",
                self.step,
                if hit { "有中" } else { "沒中" }
            ),
            None => "按下一格或播放，一次一次看".into(),
        };
        text(&mut out, now, SIDE, y, c.c.fg, TextAlign::Left);
        out
    }

    fn playing(&self) -> bool {
        self.playing
    }

    fn set(&mut self, key: &str, v: f64) {
        let before = self.numbers();
        let was = (self.walk, self.size, self.line, self.ways);
        match key {
            "walk" => self.walk = index(v, WALKS.len() - 1),
            "size" => self.size = index(v, SIZES.len() - 1),
            "line" => self.line = index(v, LINES.len() - 1),
            "ways" => self.ways = index(v, WAYS.len() - 1),
            "prev" => {
                self.playing = false;
                self.step = self.step.saturating_sub(1);
            }
            "next" => {
                self.playing = false;
                self.step = (self.step + 1).min(SHOWN);
            }
            "play" => {
                self.playing = !self.playing;
                if self.playing && self.step == SHOWN {
                    self.step = 0;
                }
            }
            "pause" => self.playing = false,
            "tick" if self.playing => {
                self.step = (self.step + 1).min(SHOWN);
                self.playing = self.step < SHOWN;
            }
            _ => {}
        }
        if was != (self.walk, self.size, self.line, self.ways) {
            self.run();
            self.last = Some(before);
            (self.step, self.playing) = (0, false);
        }
    }

    fn save(&self) -> Value {
        json!({
            "walk": self.walk, "size": self.size, "line": self.line,
            "ways": self.ways, "step": self.step
        })
    }

    fn load(&mut self, v: &Value) {
        self.walk = saved(v, "walk", self.walk, WALKS.len() - 1);
        self.size = saved(v, "size", self.size, SIZES.len() - 1);
        self.line = saved(v, "line", self.line, LINES.len() - 1);
        self.ways = saved(v, "ways", self.ways, WAYS.len() - 1);
        self.step = saved(v, "step", self.step, SHOWN);
        (self.playing, self.last) = (false, None);
        self.run();
    }

    fn seen(&self) -> Vec<String> {
        let ways = ["1 路", "2 路", "4 路", "不分組"][self.ways];
        seen(
            format!(
                "{}、總共 {} KB、一塊 {} byte、{ways}；{}",
                ["橫著走", "直著走", "抄到另一塊"][self.walk],
                SIZES[self.size],
                LINES[self.line],
                self.headline()
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    /// 規格的表：走法 KB 一塊 幾路(0＝不分組) | 沒中% 平均幾拍 組數 用到幾組
    const TABLE: &str = "
row 1 16 1 25.00 16.5 64 64
row 1 16 2 25.00 16.5 32 32
row 1 16 4 25.00 16.5 16 16
row 1 16 0 25.00 16.5 1 1
row 1 64 1 6.25 5.2 16 16
row 1 64 2 6.25 5.2 8 8
row 1 64 4 6.25 5.2 4 4
row 1 64 0 6.25 5.2 1 1
row 4 16 1 25.00 16.5 256 256
row 4 16 2 25.00 16.5 128 128
row 4 16 4 25.00 16.5 64 64
row 4 16 0 25.00 16.5 1 1
row 4 64 1 6.25 5.2 64 64
row 4 64 2 6.25 5.2 32 32
row 4 64 4 6.25 5.2 16 16
row 4 64 0 6.25 5.2 1 1
row 16 16 1 25.00 16.5 1024 1024
row 16 16 2 25.00 16.5 512 512
row 16 16 4 25.00 16.5 256 256
row 16 16 0 25.00 16.5 1 1
row 16 64 1 6.25 5.2 256 256
row 16 64 2 6.25 5.2 128 128
row 16 64 4 6.25 5.2 64 64
row 16 64 0 6.25 5.2 1 1
col 1 16 1 100.00 63.0 64 64
col 1 16 2 100.00 63.0 32 32
col 1 16 4 100.00 63.0 16 16
col 1 16 0 25.00 16.5 1 1
col 1 64 1 100.00 69.0 16 16
col 1 64 2 100.00 69.0 8 8
col 1 64 4 100.00 69.0 4 4
col 1 64 0 100.00 69.0 1 1
col 4 16 1 100.00 63.0 256 256
col 4 16 2 100.00 63.0 128 128
col 4 16 4 100.00 63.0 64 64
col 4 16 0 25.00 16.5 1 1
col 4 64 1 100.00 69.0 64 64
col 4 64 2 100.00 69.0 32 32
col 4 64 4 100.00 69.0 16 16
col 4 64 0 6.25 5.2 1 1
col 16 16 1 25.00 16.5 1024 1024
col 16 16 2 25.00 16.5 512 512
col 16 16 4 25.00 16.5 256 256
col 16 16 0 25.00 16.5 1 1
col 16 64 1 6.25 5.2 256 256
col 16 64 2 6.25 5.2 128 128
col 16 64 4 6.25 5.2 64 64
col 16 64 0 6.25 5.2 1 1
copy 1 16 1 100.00 63.0 64 64
copy 1 16 2 25.00 16.5 32 32
copy 1 16 4 25.00 16.5 16 16
copy 1 16 0 25.00 16.5 1 1
copy 1 64 1 100.00 69.0 16 16
copy 1 64 2 6.25 5.2 8 8
copy 1 64 4 6.25 5.2 4 4
copy 1 64 0 6.25 5.2 1 1
copy 4 16 1 100.00 63.0 256 256
copy 4 16 2 25.00 16.5 128 128
copy 4 16 4 25.00 16.5 64 64
copy 4 16 0 25.00 16.5 1 1
copy 4 64 1 100.00 69.0 64 64
copy 4 64 2 6.25 5.2 32 32
copy 4 64 4 6.25 5.2 16 16
copy 4 64 0 6.25 5.2 1 1
copy 16 16 1 100.00 63.0 1024 1024
copy 16 16 2 25.00 16.5 512 512
copy 16 16 4 25.00 16.5 256 256
copy 16 16 0 25.00 16.5 1 1
copy 16 64 1 100.00 69.0 256 256
copy 16 64 2 6.25 5.2 128 128
copy 16 64 4 6.25 5.2 64 64
copy 16 64 0 6.25 5.2 1 1
";

    fn all() -> Vec<Cache> {
        TABLE
            .trim()
            .lines()
            .map(|row| {
                let f: Vec<&str> = row.split(' ').collect();
                let n = |i: usize| f[i].parse::<u32>().unwrap();
                Cache::new(&json!({"walk": f[0], "size": n(1), "line": n(2), "ways": n(3)}))
            })
            .collect()
    }

    // mutation：位址、換掉哪一塊、分組任一算錯 → 對不上規格的表
    #[test]
    fn 跟規格的表一樣() {
        let all = all();
        assert_eq!(all.len(), 72);
        for (s, row) in all.iter().zip(TABLE.trim().lines()) {
            let want: Vec<&str> = row.split(' ').skip(4).collect();
            let [miss, cost, _] = s.numbers();
            let got = format!("{miss:.2} {cost:.1} {} {}", s.sim.sets, s.sim.used);
            assert_eq!(got, want.join(" "), "{row}");
        }
    }

    // mutation：原因判錯、一趟用到的組算成整趟 → 紅
    #[test]
    fn 原因() {
        let why = |walk, size, ways| {
            Cache::new(&json!({"walk": walk, "size": size, "line": 64, "ways": ways})).reason()
        };
        assert_eq!(why("row", 4, 1), "只有每塊第一次沒中");
        assert_eq!(why("col", 4, 1), "擠在 16 組，另外 48 組空著");
        assert_eq!(why("col", 1, 0), "要的比放得下的多");
        for ways in [1, 2, 4] {
            // 不分組一樣全部沒中：不能怪分組
            assert_eq!(why("col", 1, ways), "要的比放得下的多");
        }
        assert_eq!(why("copy", 4, 1), "A 和 B 搶同一個位子");
    }

    // mutation：播不會停、換控制沒歸零、重開掉選擇、收了清單外的值 → 紅
    #[test]
    fn 播放_換了寫差幾_重開接回() {
        let mut m = Math::new("cache", &json!({"walk": "row", "size": 4})).unwrap();
        assert!(!m.playing());
        m.set("play", 0.0);
        for _ in 0..SHOWN {
            assert!(m.playing());
            m.set("tick", 0.0);
        }
        assert!(!m.playing());
        m.set("prev", 0.0);
        m.set("walk", 1.0);
        assert_eq!(m.save()["step"], 0);
        assert_eq!(m.parts()[0].lines[1].value, "100.00 %（多 93.75 個百分點）");
        m.set("next", 0.0);
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("cache", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again.seen()[0], m.seen()[0]);
        assert_eq!(again.save(), m.save());
        let odd = Cache::new(&json!({"walk": "x", "size": 8, "line": 32, "ways": 3}));
        assert_eq!(odd, Cache::new(&json!({})));
    }

    // mutation：窄螢幕字出界或疊在一起、格子畫出框 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for mut s in all() {
            for step in [0, SHOWN] {
                s.step = step;
                for w in [328.0, 639.0, 640.0, 800.0] {
                    let out = s.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    super::super::tests::apart(&out, w, s.height(0, w));
                    for p in &out {
                        if let Prim::Rect { x, y, w: bw, h, .. } = p {
                            assert!(*x >= 0.0 && x + bw <= w + 0.01, "{x} {bw} {w}");
                            assert!(*y >= 0.0 && y + h <= s.height(0, w), "{y} {h}");
                        }
                    }
                }
            }
        }
    }
}
