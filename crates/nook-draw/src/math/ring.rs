//! 很多顆一起算，答案怎麼加起來（#1452，課 chip-ai-train-01）：都送到一顆去加，跟圍一圈切塊輪流傳比。
//! 每顆的每一塊記著加了哪幾顆的份（位元），一步一步照做。
use super::inference::{index, press, saved, seen, BLANK};
use super::*;

const CHIPS: [usize; 3] = [2, 4, 8];
/// 時間比較多列一個 16
const TIMED: [usize; 4] = [2, 4, 8, 16];
/// 一份梯度（GB）和每顆每秒收送（GB/s）
const WHOLE: f64 = 16.06;
const LINK: f64 = 50.0;

const SIDE: f64 = 10.0;
const MIDDLE: f64 = 160.0;
const RADIUS: f64 = 112.0;
const TIMES: f64 = 312.0;
const ROW: f64 = 34.0;
const HEIGHT: f64 = TIMES + 30.0 + 4.0 * ROW;

fn steps(n: usize) -> usize {
    2 * (n - 1)
}

/// 走完要幾秒
fn seconds(n: usize, ring: bool) -> f64 {
    let each = if ring { WHOLE / n as f64 } else { WHOLE };
    steps(n) as f64 * each / LINK
}

/// 第 `s` 步（1 起）誰送哪一塊給誰、收到是不是加進去（不是就蓋掉）。都送到一顆時整份當一塊。
fn moves(n: usize, ring: bool, s: usize) -> Vec<(usize, usize, usize, bool)> {
    let add = s < n;
    let k = if add { s } else { s - (n - 1) };
    if ring {
        (0..n)
            .map(|c| {
                let chunk = if add { c + n - k } else { c + n + 1 - k } % n;
                (c, (c + 1) % n, chunk, add)
            })
            .collect()
    } else if add {
        vec![(k, 0, 0, true)]
    } else {
        vec![(0, k, 0, false)]
    }
}

/// 走完 `done` 步後，[第幾顆][第幾塊] 加了哪幾顆的份
fn state(n: usize, ring: bool, done: usize) -> Vec<Vec<u32>> {
    let chunks = if ring { n } else { 1 };
    let mut held: Vec<Vec<u32>> = (0..n).map(|c| vec![1 << c; chunks]).collect();
    for s in 1..=done {
        let before = held.clone();
        for (from, to, chunk, add) in moves(n, ring, s) {
            if add {
                held[to][chunk] |= before[from][chunk];
            } else {
                held[to][chunk] = before[from][chunk];
            }
        }
    }
    held
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ring {
    n: usize,
    ring: bool,
    step: usize,
    playing: bool,
}

impl Ring {
    pub(super) fn new(params: &Value) -> Self {
        let n = params["n"].as_u64().unwrap_or(4) as usize;
        Self {
            n: CHIPS.iter().rev().find(|c| **c <= n).copied().unwrap_or(2),
            ring: params["mode"].as_str() != Some("star"),
            step: 0,
            playing: false,
        }
    }

    fn go(&mut self, step: usize) {
        self.step = step.min(steps(self.n));
    }

    fn lines(&self) -> Vec<Line> {
        let total = steps(self.n);
        let phase = match self.step {
            0 => "",
            s if s < self.n => "（加）",
            _ => "（發）",
        };
        let used = match self.step {
            0 => BLANK.to_string(),
            _ => format!("{} 條", moves(self.n, self.ring, self.step).len()),
        };
        let sent = if self.ring {
            format!("{:.2} GB", total as f64 * WHOLE / self.n as f64)
        } else {
            format!(
                "0 號 {:.2} GB，其他各 {WHOLE:.2} GB",
                (self.n - 1) as f64 * WHOLE
            )
        };
        vec![
            line(
                "第幾步",
                format!("{}／{total}{phase}", self.step),
                Tone::Plain,
            ),
            line("這一步幾條線在用", used, Tone::Plain),
            line(
                "總共",
                format!("{:.3} 秒", seconds(self.n, self.ring)),
                Tone::Plain,
            ),
            line("每顆送出", sent, Tone::Plain),
        ]
    }

    fn chips(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        let n = self.n;
        let chunks = if self.ring { n } else { 1 };
        let held = state(n, self.ring, self.step);
        let at = |i: usize| {
            let turn = std::f64::consts::TAU * i as f64 / n as f64;
            (w / 2.0 + RADIUS * turn.sin(), MIDDLE - RADIUS * turn.cos())
        };
        let cell = if self.ring {
            (64.0 / n as f64).min(16.0)
        } else {
            40.0
        };
        let wide = cell * chunks as f64;
        let now = if self.step > 0 {
            moves(n, self.ring, self.step)
        } else {
            vec![]
        };
        // 箭頭先畫，晶片疊在上面
        for &(from, to, ..) in &now {
            let ((ax, ay), (bx, by)) = (at(from), at(to));
            let len = (bx - ax).hypot(by - ay).max(1.0);
            let (dx, dy) = ((bx - ax) / len, (by - ay) / len);
            // 兩頭讓開晶片；兩顆時來回兩支錯開
            let gap = 34.0_f64.min(len / 3.0);
            let aside = if n == 2 { 8.0 } else { 0.0 };
            let (px, py) = (-dy * aside, dx * aside);
            let tail = (ax + dx * gap + px, ay + dy * gap + py);
            let head = (bx - dx * gap + px, by - dy * gap + py);
            segment(out, tail, head, c.z, 2.0, false);
            out.push(Prim::Fill {
                path: vec![
                    PathOp::MoveTo(head.0 + dx * 4.0, head.1 + dy * 4.0),
                    PathOp::LineTo(head.0 - dx * 6.0 - dy * 5.0, head.1 - dy * 6.0 + dx * 5.0),
                    PathOp::LineTo(head.0 - dx * 6.0 + dy * 5.0, head.1 - dy * 6.0 - dx * 5.0),
                    PathOp::Close,
                ],
                color: css(c.z),
            });
        }
        for (i, chip) in held.iter().enumerate() {
            let (x, y) = at(i);
            let left = x - wide / 2.0;
            for (k, mask) in chip.iter().enumerate() {
                let have = mask.count_ones() as usize;
                let color = if have == n {
                    c.c.accent
                } else {
                    mix(c.c.bg, c.c.accent, 0.12 + 0.5 * have as f64 / n as f64)
                };
                let cx = left + cell * k as f64;
                fill(out, cx, y - 9.0, cell - 1.0, 18.0, color);
                if now.iter().any(|m| m.0 == i && m.2 == k) {
                    frame_w(out, cx, y - 9.0, cell - 1.0, 18.0, c.z, 2.0);
                }
            }
            text(
                out,
                format!("{i} 號"),
                x,
                y + 20.0,
                c.c.fg,
                TextAlign::Center,
            );
        }
    }

    fn times(&self, w: f64, c: &WaveColors, out: &mut Vec<Prim>) {
        text(
            out,
            "走完要幾秒（上：圍一圈　下：都送到一顆）",
            SIDE,
            TIMES,
            c.c.fg,
            TextAlign::Left,
        );
        let (left, right) = (SIDE + 44.0, w - 72.0);
        let most = seconds(TIMED[TIMED.len() - 1], false).max(seconds(8, false));
        let x = |s: f64| left + (right - left) * s / most;
        for (row, n) in TIMED.into_iter().enumerate() {
            let top = TIMES + 18.0 + row as f64 * ROW;
            let name = format!("{n} 顆");
            let color = if n == self.n { c.c.fg } else { c.c.muted };
            text(out, name, SIDE, top + 14.0, color, TextAlign::Left);
            for (i, ring) in [true, false].into_iter().enumerate() {
                let y = top + i as f64 * 14.0;
                let total = seconds(n, ring);
                let mine = n == self.n && ring == self.ring;
                let tone = if ring { c.c.accent } else { c.c.muted };
                let faded = if mine {
                    mix(c.c.bg, tone, 0.35)
                } else {
                    mix(c.c.bg, tone, 0.7)
                };
                fill(out, left, y + 1.0, x(total) - left, 12.0, faded);
                if mine {
                    let share = self.step as f64 / steps(n) as f64;
                    fill(out, left, y + 1.0, (x(total) - left) * share, 12.0, tone);
                    frame(out, left, y + 1.0, x(total) - left, 12.0, c.c.fg);
                }
                text(
                    out,
                    format!("{total:.3}"),
                    w - SIDE,
                    y + 7.0,
                    color,
                    TextAlign::Right,
                );
            }
        }
    }
}

impl Panel for Ring {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            knobs: vec![
                Knob::Pick {
                    key: "n".into(),
                    label: "幾顆".into(),
                    options: CHIPS.iter().map(usize::to_string).collect(),
                    at: CHIPS.iter().position(|c| *c == self.n).unwrap_or(1),
                },
                Knob::Pick {
                    key: "mode".into(),
                    label: "怎麼加".into(),
                    options: vec!["圍一圈".into(), "都送到一顆".into()],
                    at: usize::from(!self.ring),
                },
                press("prev", "上一步"),
                press("next", "下一步"),
                press("play", if self.playing { "停" } else { "播放" }),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        HEIGHT
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        self.chips(w, c, &mut out);
        self.times(w, c, &mut out);
        out
    }

    fn playing(&self) -> bool {
        self.playing
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "n" => {
                let n = CHIPS[index(v, CHIPS.len() - 1)];
                if n != self.n {
                    (self.n, self.step, self.playing) = (n, 0, false);
                }
            }
            "mode" => {
                let ring = index(v, 1) == 0;
                if ring != self.ring {
                    (self.ring, self.step, self.playing) = (ring, 0, false);
                }
            }
            "prev" => {
                self.playing = false;
                self.go(self.step.saturating_sub(1));
            }
            "next" => {
                self.playing = false;
                self.go(self.step + 1);
            }
            "play" => {
                self.playing = !self.playing;
                if self.playing && self.step == steps(self.n) {
                    self.step = 0;
                }
            }
            "pause" => self.playing = false,
            "tick" if self.playing => {
                self.go(self.step + 1);
                self.playing = self.step < steps(self.n);
            }
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"n": self.n, "ring": self.ring, "step": self.step})
    }

    fn load(&mut self, v: &Value) {
        let n = saved(v, "n", self.n, 8);
        self.n = CHIPS.iter().rev().find(|c| **c <= n).copied().unwrap_or(2);
        self.ring = v["ring"].as_bool().unwrap_or(self.ring);
        self.go(saved(v, "step", 0, steps(self.n)));
    }

    fn seen(&self) -> Vec<String> {
        let how = if self.ring {
            "圍一圈"
        } else {
            "都送到一顆"
        };
        seen(format!("{} 顆、{how}", self.n), self.parts())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    // mutation：送哪一塊、給誰寫錯 → 走完有人缺份、同一顆的份加兩次
    #[test]
    fn 走完每顆每塊都有全部的份_沒有加兩次() {
        for n in TIMED {
            for ring in [true, false] {
                for s in 1..=steps(n) {
                    let before = state(n, ring, s - 1);
                    for (from, to, chunk, add) in moves(n, ring, s) {
                        if add {
                            assert_eq!(
                                before[from][chunk] & before[to][chunk],
                                0,
                                "{n} {ring} {s}"
                            );
                        }
                    }
                }
                let all = (1u32 << n) - 1;
                let end = state(n, ring, steps(n));
                assert!(
                    end.iter().flatten().all(|m| *m == all),
                    "{n} {ring}: {end:?}"
                );
            }
        }
    }

    // mutation：時間、送出的量寫錯 → 對不上規格的表
    #[test]
    fn 跟規格的表一樣() {
        for (n, star, ring, sent) in [
            (2, "0.642", "0.321", "16.06"),
            (4, "1.927", "0.482", "24.09"),
            (8, "4.497", "0.562", "28.10"),
            (16, "9.636", "0.602", "30.11"),
        ] {
            assert_eq!(format!("{:.3}", seconds(n, false)), star, "{n}");
            assert_eq!(format!("{:.3}", seconds(n, true)), ring, "{n}");
            let got = steps(n) as f64 * WHOLE / n as f64;
            assert_eq!(format!("{got:.2}"), sent, "{n}");
        }
    }

    // mutation：播完又從頭、重開掉步數 → 紅
    #[test]
    fn 播到最後就停_重開接回() {
        let mut m = Math::new("ring", &json!({"n": 7, "mode": "star"})).unwrap();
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
        m.set("pause", 0.0);
        assert_eq!(button(&m), "播放");
        m.set("play", 0.0);
        for _ in 0..steps(4) {
            assert!(m.playing());
            m.set("tick", 0.0);
        }
        assert!(!m.playing());
        assert_eq!(button(&m), "播放");
        assert_eq!(m.parts()[0].lines[0].value, "6／6（發）");
        m.set("n", 2.0);
        m.set("mode", 0.0);
        m.set("next", 0.0);
        assert_eq!(m.parts()[0].lines[1].value, "8 條");
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("ring", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for n in CHIPS {
            for ring in [true, false] {
                let mut r = Ring::new(&json!({ "n": n }));
                r.ring = ring;
                r.go(1);
                for w in [328.0, 800.0] {
                    let out = r.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    let areas: Vec<_> = (out.iter())
                        .filter_map(|p| match p {
                            Prim::Text {
                                text, x, y, align, ..
                            } => {
                                let wide: f64 = (text.chars())
                                    .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
                                    .sum::<f64>()
                                    * FONT;
                                let l = match align {
                                    TextAlign::Center => x - wide / 2.0,
                                    TextAlign::Right => x - wide,
                                    _ => *x,
                                };
                                Some((text, l, l + wide, y - FONT / 2.0, y + FONT / 2.0))
                            }
                            _ => None,
                        })
                        .collect();
                    for (i, a) in areas.iter().enumerate() {
                        let inside = a.1 >= 0.0 && a.2 <= w && a.3 >= 0.0 && a.4 <= HEIGHT;
                        assert!(inside, "{n} {w} {} 出界 {a:?}", a.0);
                        for o in &areas[i + 1..] {
                            let hit = a.1 < o.2 && o.1 < a.2 && a.3 < o.4 && o.3 < a.4;
                            assert!(!hit, "{n} {w} {} 疊到 {}", a.0, o.0);
                        }
                    }
                }
            }
        }
    }
}
