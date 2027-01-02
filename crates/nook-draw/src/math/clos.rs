//! 線都夠寬，為什麼還會塞（#1452，課 chip-net-ai-01）。8 台葉、8 台脊的兩層網路，進出一樣寬；
//! 每條流走哪台脊用雜湊挑，會撞在一起，整件工作等最慢的那一條。拆細好一點，每包分散剛好 1。
use super::inference::{index, press, saved, seen, BLANK};
use super::*;

/// 葉、脊各幾台
const N: usize = 8;
const SPLITS: [usize; 6] = [1, 2, 4, 8, 16, 64];
/// 最近幾次
const KEPT: usize = 20;

/// 每條線兩個方向的負擔（1＝剛好裝滿）：`[葉][脊]`
#[derive(Clone, Debug, Default, PartialEq)]
struct Load {
    up: [[f64; N]; N],
    down: [[f64; N]; N],
}

impl Load {
    fn worst(&self) -> f64 {
        let all = self.up.iter().chain(&self.down).flatten();
        all.copied().fold(0.0, f64::max)
    }

    /// 兩個方向裡比較塞的那個
    fn line(&self, leaf: usize, spine: usize) -> f64 {
        self.up[leaf][spine].max(self.down[leaf][spine])
    }

    /// 活著的脊上，沒人走的方向有幾個
    fn idle(&self, dead: usize) -> usize {
        (self.up.iter().chain(&self.down))
            .flat_map(|row| &row[dead..])
            .filter(|w| **w == 0.0)
            .count()
    }
}

/// `split` 是一張卡拆成幾條流；壞掉 `dead` 台脊（從第一台算），流改走剩下的
fn load(split: usize, seed: u64, dead: usize, spray: bool) -> Load {
    // xorshift32
    let mut x = (seed.wrapping_mul(2_654_435_761) as u32).max(1);
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as usize
    };
    let mut load = Load::default();
    let live = N - dead;
    for card in 0..N * N {
        let (from, port) = (card / N, card % N);
        // 同一台葉的 8 張卡送給別台葉，每台葉也剛好收 8 份
        let to = (from + 1 + port % 7) % N;
        for _ in 0..split {
            let mut put = |spine: usize, w: f64| {
                load.up[from][spine] += w;
                load.down[to][spine] += w;
            };
            if spray {
                for spine in dead..N {
                    put(spine, 1.0 / split as f64 / live as f64);
                }
            } else {
                put(dead + next() % live, 1.0 / split as f64);
            }
        }
    }
    load
}

/// 倍數最多寫三位小數，尾巴的 0 不寫
fn times(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

const SIDE: f64 = 10.0;
const HEAD: f64 = 36.0;
/// 左邊寫「脊」「葉」的寬
const NAMES: f64 = 22.0;
const BOX_H: f64 = 22.0;
const SPINE_Y: f64 = HEAD + 14.0;
const LEAF_Y: f64 = SPINE_Y + 220.0;
/// 小點那一排的上下
const DOTS_TOP: f64 = LEAF_Y + BOX_H + 30.0;
const DOTS_H: f64 = 40.0;
const MAX_WIDE: f64 = 620.0;

/// 第 i 台的中線和一格多寬
fn column(w: f64, i: usize) -> (f64, f64) {
    let wide = (w - 2.0 * SIDE - NAMES).min(MAX_WIDE);
    let left = (w - wide - NAMES) / 2.0 + NAMES;
    let cell = wide / N as f64;
    (left + cell * (i as f64 + 0.5), cell)
}

/// 第 i 台葉到第 j 台脊的兩端
fn ends(w: f64, leaf: usize, spine: usize) -> ((f64, f64), (f64, f64)) {
    (
        (column(w, leaf).0, LEAF_Y),
        (column(w, spine).0, SPINE_Y + BOX_H),
    )
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Clos {
    split: usize,
    seed: u64,
    spray: bool,
    dead: usize,
    /// 看哪台葉、哪台脊（只選一個＝它的 8 條）
    leaf: Option<usize>,
    spine: Option<usize>,
    /// 同一組設定「重選一次」出來的最塞倍數
    history: Vec<f64>,
    /// 換之前的 [最塞, 沒人走, 時間是分散的]
    last: Option<[f64; 3]>,
}

impl Clos {
    pub(super) fn new(params: &Value) -> Self {
        let split = params["split"].as_u64();
        Self {
            split: SPLITS
                .iter()
                .position(|s| split == Some(*s as u64))
                .unwrap_or(0),
            seed: params["seed"]
                .as_u64()
                .filter(|s| (1..=9999).contains(s))
                .unwrap_or(1),
            spray: params["spray"].as_bool().unwrap_or(false),
            dead: params["dead"].as_u64().filter(|d| *d <= 1).unwrap_or(0) as usize,
            leaf: None,
            spine: None,
            history: vec![],
            last: None,
        }
    }

    fn current(&self) -> Load {
        load(SPLITS[self.split], self.seed, self.dead, self.spray)
    }

    /// [最塞幾倍, 沒人走幾條, 時間是每包分散的幾倍]
    fn numbers(&self) -> [f64; 3] {
        let now = self.current();
        let spread = load(1, self.seed, self.dead, true).worst();
        [
            now.worst(),
            now.idle(self.dead) as f64,
            now.worst() / spread,
        ]
    }

    /// 最上面那句，拆成窄畫面放得下的段落
    fn headline(&self) -> Vec<String> {
        let worst = self.current().worst();
        if worst < 1.0 + 1e-9 {
            return vec!["每條線都剛好裝滿，沒有人在等".into()];
        }
        let n = times(worst);
        vec![
            format!("最塞的線要送 {n} 倍的量，"),
            format!("大家等它，整件工作要 {n} 倍時間"),
        ]
    }

    /// 一個方向的說明
    fn said(&self, w: f64) -> String {
        if w == 0.0 {
            "沒人走".into()
        } else if self.split == 0 && !self.spray {
            let n = times(w);
            format!("{n} 條流擠一條線，裝滿的 {n} 倍")
        } else {
            format!("裝滿的 {} 倍", times(w))
        }
    }

    /// 點到的線或那一台的 8 條
    fn picked(&self) -> Vec<Line> {
        let now = self.current();
        let dead = |spine: usize| spine < self.dead;
        let one = |leaf: usize, spine: usize| {
            let (l, s) = (leaf + 1, spine + 1);
            if dead(spine) {
                vec![line(&format!("葉 {l} → 脊 {s}"), "這台脊壞了", Tone::Plain)]
            } else {
                vec![
                    line(
                        &format!("葉 {l} → 脊 {s}"),
                        self.said(now.up[leaf][spine]),
                        Tone::Plain,
                    ),
                    line(
                        &format!("脊 {s} → 葉 {l}"),
                        self.said(now.down[leaf][spine]),
                        Tone::Plain,
                    ),
                ]
            }
        };
        let eight =
            |of: &dyn Fn(usize) -> f64| (0..N).map(|i| times(of(i))).collect::<Vec<_>>().join("、");
        match (self.leaf, self.spine) {
            (Some(l), Some(s)) => one(l, s),
            (Some(l), None) => vec![
                line(
                    &format!("葉 {} 往脊 1–8", l + 1),
                    eight(&|s| now.up[l][s]),
                    Tone::Plain,
                ),
                line(
                    &format!("脊 1–8 往葉 {}", l + 1),
                    eight(&|s| now.down[l][s]),
                    Tone::Plain,
                ),
            ],
            (None, Some(s)) => vec![
                line(
                    &format!("葉 1–8 往脊 {}", s + 1),
                    eight(&|l| now.up[l][s]),
                    Tone::Plain,
                ),
                line(
                    &format!("脊 {} 往葉 1–8", s + 1),
                    eight(&|l| now.down[l][s]),
                    Tone::Plain,
                ),
            ],
            (None, None) => vec![line("點到的線", BLANK, Tone::Plain)],
        }
    }

    fn lines(&self) -> Vec<Line> {
        let now = self.numbers();
        let moved = |i: usize| {
            self.last.map_or(String::new(), |l| {
                let d = now[i] - l[i];
                if d.abs() < 5e-4 {
                    "（沒變）".into()
                } else {
                    let way = if d > 0.0 { "多" } else { "少" };
                    format!("（{way} {}）", times(d.abs()))
                }
            })
        };
        let good = now[0] < 1.0 + 1e-9;
        let tone = if good { Tone::Good } else { Tone::Plain };
        let mut out = vec![
            line("結果", self.headline().concat(), tone),
            line(
                "最塞",
                format!("{} 倍{}", times(now[0]), moved(0)),
                Tone::Plain,
            ),
            line(
                "沒人走的線",
                format!("{} 條{}", now[1] as usize, moved(1)),
                Tone::Plain,
            ),
            line(
                "時間是每包分散的",
                format!("{} 倍{}", times(now[2]), moved(2)),
                Tone::Plain,
            ),
        ];
        out.extend(self.picked());
        let recent: Vec<String> = self.history.iter().map(|w| times(*w)).collect();
        out.push(line(
            "重選的結果",
            if recent.is_empty() {
                BLANK.into()
            } else {
                recent.join("、")
            },
            Tone::Plain,
        ));
        out
    }

    fn net(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let now = self.current();
        let worst = now.worst();
        let chosen = |leaf: usize, spine: usize| {
            (self.leaf.is_some() || self.spine.is_some())
                && self.leaf.is_none_or(|l| l == leaf)
                && self.spine.is_none_or(|s| s == spine)
        };
        let picking = self.leaf.is_some() || self.spine.is_some();
        let faint = mix(c.c.bg, c.c.muted, 0.3);
        let mut top = None;
        // 淡的先畫，塞的蓋在上面
        let mut order: Vec<(usize, usize)> = (0..N * N).map(|i| (i / N, i % N)).collect();
        order.sort_by(|a, b| now.line(a.0, a.1).total_cmp(&now.line(b.0, b.1)));
        for (leaf, spine) in order {
            let load = now.line(leaf, spine);
            let (a, b) = ends(w, leaf, spine);
            // 越塞越粗、顏色越深
            let (mut color, width) = if load == 0.0 {
                (faint, 0.5)
            } else if load > 1.0 + 1e-9 {
                let deep = (load - 1.0) / (worst - 1.0);
                (
                    mix(c.c.bg, c.x, 0.35 + 0.65 * deep),
                    1.0 + load.min(6.0) * 0.6,
                )
            } else {
                (c.c.muted, 1.2)
            };
            if picking && !chosen(leaf, spine) {
                color = faint;
            }
            let unused = load == 0.0 && chosen(leaf, spine) && spine >= self.dead;
            let color = if unused { c.c.muted } else { color };
            segment(out, a, b, color, width, unused);
            if load == worst && worst > 1.0 + 1e-9 && top.is_none() {
                top = Some((a, b, width));
            }
        }
        // 最塞的那條：加外框
        if let Some((a, b, width)) = top {
            segment(out, a, b, c.c.fg, width + 3.0, false);
            segment(out, a, b, c.x, width, false);
        }
        for (row, y, name) in [(0, SPINE_Y, "脊"), (1, LEAF_Y, "葉")] {
            text(out, name, SIDE, y + BOX_H / 2.0, c.c.fg, TextAlign::Left);
            for i in 0..N {
                let (x, cell) = column(w, i);
                let broken = row == 0 && i < self.dead;
                let on = [self.spine, self.leaf][row] == Some(i);
                let color = if on { c.c.accent } else { c.c.fg };
                let wide = (cell - 6.0).min(44.0);
                fill(out, x - wide / 2.0, y, wide, BOX_H, c.c.bg);
                frame_w(
                    out,
                    x - wide / 2.0,
                    y,
                    wide,
                    BOX_H,
                    if broken { c.x } else { color },
                    if on { 2.5 } else { 1.0 },
                );
                let said = if broken {
                    "壞".to_string()
                } else {
                    (i + 1).to_string()
                };
                let color = if broken { c.x } else { c.c.fg };
                text(out, said, x, y + BOX_H / 2.0, color, TextAlign::Center);
            }
        }
        // 倍數標在靠葉那一端，中間線太多
        if let Some((a, b, _)) = top {
            let (x, y) = (a.0 + (b.0 - a.0) * 0.2, a.1 + (b.1 - a.1) * 0.2);
            let said = format!("{} 倍", times(worst));
            let half = said.chars().count() as f64 * FONT * 0.4 + 4.0;
            let x = x.min(w - SIDE - half).max(SIDE + half);
            fill(out, x - half, y - 10.0, half * 2.0, 20.0, c.c.bg);
            frame_w(out, x - half, y - 10.0, half * 2.0, 20.0, c.x, 2.0);
            text(out, said, x, y, c.c.fg, TextAlign::Center);
        }
    }

    fn dots(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let said = "「重選一次」的最塞倍數（越高越塞）";
        text(out, said, SIDE, DOTS_TOP, c.c.muted, TextAlign::Left);
        let base = DOTS_TOP + 16.0 + DOTS_H;
        segment(out, (SIDE, base), (w - SIDE, base), c.c.line, 1.0, false);
        // 還沒重選過，先放現在這一次
        let now = [self.current().worst()];
        let seen = if self.history.is_empty() {
            &now[..]
        } else {
            &self.history
        };
        let high = seen.iter().copied().fold(2.0, f64::max);
        let step = (w - 2.0 * SIDE) / KEPT as f64;
        for (i, v) in seen.iter().enumerate() {
            // 底線是剛好裝滿
            let y = base - (v - 1.0) / (high - 1.0) * DOTS_H;
            let x = SIDE + step * (i as f64 + 0.5);
            let color = if i + 1 == seen.len() {
                c.c.accent
            } else {
                c.c.muted
            };
            dot_at(out, x, y, 3.5, color);
        }
    }

    /// 改設定：記下原本的三個數字，重選的紀錄清掉
    fn change(&mut self, edit: impl FnOnce(&mut Self)) {
        let before = self.numbers();
        let was = (self.split, self.spray, self.dead);
        edit(self);
        if was != (self.split, self.spray, self.dead) {
            self.history.clear();
            self.last = Some(before);
        }
    }
}

impl Panel for Clos {
    fn parts(&self) -> Vec<Part> {
        let pick = |key: &str, label: &str, options: Vec<String>, at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options,
            at,
        };
        let words = |list: &[&str]| list.iter().map(|s| s.to_string()).collect();
        let nodes = || {
            let mut v = vec!["不看".to_string()];
            v.extend((1..=N).map(|i| i.to_string()));
            v
        };
        let split = if self.spray {
            pick("split", "一張卡拆成幾條流", words(&["分散時用不到"]), 0)
        } else {
            let options = SPLITS.iter().map(usize::to_string).collect();
            pick("split", "一張卡拆成幾條流", options, self.split)
        };
        vec![Part {
            knobs: vec![
                split,
                pick(
                    "spray",
                    "怎麼選路",
                    words(&["雜湊", "每包分散"]),
                    usize::from(self.spray),
                ),
                press("again", "重選一次"),
                pick("dead", "壞一台脊", words(&["沒壞", "壞一台"]), self.dead),
                pick("leaf", "看哪台葉", nodes(), self.leaf.map_or(0, |i| i + 1)),
                pick(
                    "spine",
                    "看哪台脊",
                    nodes(),
                    self.spine.map_or(0, |i| i + 1),
                ),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        DOTS_TOP + 16.0 + DOTS_H + 10.0
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let good = self.current().worst() < 1.0 + 1e-9;
        let tone = mix(c.c.bg, if good { c.c.accent } else { c.x }, 0.18);
        fill(&mut out, SIDE, 2.0, w - 2.0 * SIDE, HEAD, tone);
        let mut said = self.headline();
        if w >= 480.0 {
            said = vec![said.concat()];
        }
        let first = 2.0 + HEAD / 2.0 - 8.0 * (said.len() as f64 - 1.0);
        for (i, part) in said.into_iter().enumerate() {
            let y = first + 16.0 * i as f64;
            text(&mut out, part, w / 2.0, y, c.c.fg, TextAlign::Center);
        }
        self.net(w, c, &mut out);
        self.dots(w, c, &mut out);
        out
    }

    fn tap(&mut self, _: usize, w: f64, x: f64, y: f64) {
        let column_at = |x: f64| {
            (0..N).find(|&i| {
                let (mid, cell) = column(w, i);
                (x - mid).abs() <= cell / 2.0
            })
        };
        // 點葉或脊：看它的 8 條；再點一次收起來
        for (top, spine) in [(SPINE_Y, true), (LEAF_Y, false)] {
            if y >= top - 6.0 && y <= top + BOX_H + 6.0 {
                if let Some(i) = column_at(x) {
                    let had = if spine {
                        (self.leaf, self.spine) == (None, Some(i))
                    } else {
                        (self.leaf, self.spine) == (Some(i), None)
                    };
                    let pick = (!had).then_some(i);
                    (self.leaf, self.spine) = if spine { (None, pick) } else { (pick, None) };
                }
                return;
            }
        }
        if y <= SPINE_Y + BOX_H || y >= LEAF_Y {
            return;
        }
        let near = (0..N * N)
            .map(|i| {
                let ((x1, y1), (x2, y2)) = ends(w, i / N, i % N);
                let t = (y - y1) / (y2 - y1);
                ((x - x1 - (x2 - x1) * t).abs(), i / N, i % N)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((far, leaf, spine)) = near {
            if far <= 6.0 {
                (self.leaf, self.spine) = (Some(leaf), Some(spine));
            }
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "split" if !self.spray => self.change(|s| s.split = index(v, SPLITS.len() - 1)),
            "spray" => self.change(|s| s.spray = index(v, 1) == 1),
            "dead" => self.change(|s| s.dead = index(v, 1)),
            "again" => {
                let before = self.numbers();
                if self.history.is_empty() {
                    self.history.push(before[0]);
                }
                self.seed = self.seed % 9999 + 1;
                self.history.push(self.current().worst());
                if self.history.len() > KEPT {
                    self.history.remove(0);
                }
                self.last = Some(before);
            }
            "leaf" => self.leaf = index(v, N).checked_sub(1),
            "spine" => self.spine = index(v, N).checked_sub(1),
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({
            "split": self.split, "seed": self.seed, "spray": self.spray, "dead": self.dead
        })
    }

    fn load(&mut self, v: &Value) {
        self.split = saved(v, "split", self.split, SPLITS.len() - 1);
        self.seed = v["seed"].as_u64().map_or(self.seed, |s| s.clamp(1, 9999));
        self.spray = v["spray"].as_bool().unwrap_or(self.spray);
        self.dead = saved(v, "dead", self.dead, 1);
        (self.leaf, self.spine, self.last) = (None, None, None);
        self.history.clear();
    }

    fn seen(&self) -> Vec<String> {
        let route = if self.spray {
            "每包分散".to_string()
        } else {
            format!("雜湊、一張卡拆 {} 條流", SPLITS[self.split])
        };
        let broken = if self.dead == 1 {
            "、壞一台脊"
        } else {
            ""
        };
        seen(format!("{route}{broken}"), self.parts())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    fn rows(m: &[[f64; N]; N]) -> Vec<String> {
        m.iter().map(|r| r.map(times).join(" ")).collect()
    }

    // mutation：亂數、誰送給誰、壞脊怎麼繞、分散的算法錯 → 對不上規格的表
    #[test]
    fn 跟規格的表一樣() {
        let table = [
            (1, [4.0, 3.0, 5.0], 3.95),
            (2, [3.0, 2.5, 3.0], 3.02),
            (4, [2.25, 2.75, 2.0], 2.38),
            (8, [1.875, 1.875, 2.0], 1.94),
            (16, [1.5625, 1.5625, 1.875], 1.64),
            (64, [1.3125, 1.328125, 1.359375], 1.31),
        ];
        for (split, three, mean) in table {
            let got = [1, 2, 3].map(|seed| load(split, seed, 0, false).worst());
            assert_eq!(got, three, "{split}");
            let sum: f64 = (1..=1000)
                .map(|seed| load(split, seed, 0, false).worst())
                .sum();
            assert!(
                (sum / 1000.0 - mean).abs() < 0.005,
                "{split} {}",
                sum / 1000.0
            );
        }
        assert_eq!(times(load(1, 1, 0, true).worst()), "1");
        assert_eq!(times(load(1, 1, 1, true).worst()), "1.143");
        assert_eq!(load(8, 1, 1, false).worst(), 1.875);
        let one = load(1, 1, 0, false);
        assert_eq!(
            rows(&one.up),
            [
                "1 1 0 3 1 0 1 1",
                "1 0 0 2 0 2 2 1",
                "1 1 0 1 2 2 1 0",
                "0 1 1 1 3 1 0 1",
                "0 1 0 2 1 1 2 1",
                "1 1 0 0 2 1 1 2",
                "1 3 1 0 0 2 1 0",
                "1 0 4 1 0 0 1 1",
            ]
        );
        assert_eq!(
            rows(&one.down),
            [
                "0 1 0 1 1 3 2 0",
                "1 3 1 0 2 1 0 0",
                "1 0 1 1 0 1 2 2",
                "0 2 1 1 1 1 2 0",
                "1 2 1 1 0 0 1 2",
                "1 0 1 3 2 1 0 0",
                "1 0 0 1 2 0 1 3",
                "1 0 1 2 1 2 1 0",
            ]
        );
    }

    // mutation：重選不換種子、換設定沒清紀錄、分散時還能改拆幾條、收清單外的值 → 紅
    #[test]
    fn 重選_換設定_重開接回() {
        let mut m = Math::new("clos", &json!({})).unwrap();
        assert_eq!(
            m.parts()[0].lines[0].value,
            "最塞的線要送 4 倍的量，大家等它，整件工作要 4 倍時間"
        );
        m.set("again", 0.0);
        m.set("again", 0.0);
        assert!(format!("{:?}", m.parts()).contains("4、3、5"));
        m.set("spray", 1.0);
        assert!(!format!("{:?}", m.parts()[0].lines).contains("4、3、5"));
        assert_eq!(m.parts()[0].lines[0].value, "每條線都剛好裝滿，沒有人在等");
        m.set("split", 3.0);
        assert_eq!(m.save()["split"], 0);
        m.set("spray", 0.0);
        m.set("split", 3.0);
        m.set("leaf", 3.0);
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("clos", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again.save(), m.save());
        let odd = Clos::new(&json!({"split": 32, "seed": 0, "spray": 1, "dead": 2}));
        assert_eq!(odd, Clos::new(&json!({})));
    }

    // mutation：點的位置算錯 → 紅
    #[test]
    fn 點葉_點脊_點線() {
        for w in [328.0, 800.0] {
            let mut s = Clos::new(&json!({}));
            let (x, _) = column(w, 2);
            s.tap(0, w, x, LEAF_Y + 10.0);
            assert_eq!((s.leaf, s.spine), (Some(2), None));
            s.tap(0, w, x, LEAF_Y + 10.0);
            assert_eq!((s.leaf, s.spine), (None, None));
            s.tap(0, w, x, SPINE_Y + 10.0);
            assert_eq!((s.leaf, s.spine), (None, Some(2)));
            // 靠近葉那一端，線還沒交叉
            let ((x1, y1), (x2, y2)) = ends(w, 2, 6);
            let t = 0.07;
            s.tap(0, w, x1 + (x2 - x1) * t, y1 + (y2 - y1) * t);
            assert_eq!((s.leaf, s.spine), (Some(2), Some(6)));
            assert!(format!("{:?}", s.picked()).contains("葉 3 → 脊 7"));
        }
    }

    // mutation：倍數那塊的左右上下限顛倒 → 當掉
    #[test]
    fn 窄到放不下字也不會當掉() {
        for w in [1.0, 40.0, 80.0] {
            let p = Clos::new(&json!({})).prims(
                0,
                w,
                &crate::chip_theme::WAVE,
                &qt_chart::render::text::FixedWidthMeasurer,
            );
            assert!(!p.is_empty());
        }
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for seed in 1..=40 {
            for dead in [0, 1] {
                let s = Clos::new(&json!({"seed": seed, "dead": dead}));
                for w in [328.0, 640.0, 800.0] {
                    let out = s.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    super::super::tests::apart(&out, w, s.height(0, w));
                }
            }
        }
    }
}
