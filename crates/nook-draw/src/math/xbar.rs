//! 交換器排隊（#1452，課 chip-net-switch-01）：4 個進口、4 個出口，每一拍進口最多送一個、出口最多收一個。
//! 一個進口只排一條隊伍時，隊頭卡住會擋到後面要去閒置出口的；每個出口各排一條就不會（iSLIP 一輪）。
use super::inference::{press, seen};
use super::*;
use std::collections::VecDeque;

const N: usize = 4;
const LOADS: [u64; 5] = [50, 60, 70, 90, 100];
/// 存檔重開要從頭算一遍，拍數到這裡為止
const MOST: u64 = 100_000;
/// 一條隊伍畫幾個，其他寫「還有 N 個」
const SHOWN: usize = 8;
/// 「還有 N 個」那一欄、線那一段、出口方塊
const MORE: f64 = 112.0;
const WIRES: f64 = 46.0;
const OUT: f64 = 26.0;
const TOP: f64 = 46.0;
const WIDE: f64 = 328.0;

/// 要去哪個出口、第幾拍來的
type Packet = (usize, u64);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Xbar {
    /// 每個出口各一條
    split: bool,
    load: usize,
    tick: u64,
    rand: u64,
    /// `[進口][隊伍]`；一條隊伍時只用第 0 條
    queues: [[VecDeque<Packet>; N]; N],
    /// 出口下次從哪個進口讓起、進口下次從哪個出口挑起
    grant: [usize; N],
    accept: [usize; N],
    /// 這一拍送之前的樣子（畫面看的是它）
    seen_queues: [[VecDeque<Packet>; N]; N],
    /// 這一拍每個進口送去哪個出口
    sent: [Option<usize>; N],
    total: u64,
}

impl Xbar {
    pub(super) fn new(params: &Value) -> Self {
        let load = &params["load"];
        let load = load
            .as_f64()
            .map_or(100.0, |v| if v <= 1.0 { v * 100.0 } else { v });
        let near = |i: &usize| (LOADS[*i] as f64 - load).abs();
        let load = (0..LOADS.len())
            .min_by(|a, b| near(a).total_cmp(&near(b)))
            .unwrap_or(4);
        let split =
            matches!(params["mode"].as_str(), Some("voq" | "各一條")) || params["mode"] == 1;
        Self::fresh(split, load)
    }

    fn fresh(split: bool, load: usize) -> Self {
        Self {
            split,
            load,
            tick: 0,
            rand: 1,
            queues: Default::default(),
            grant: [0; N],
            accept: [0; N],
            seen_queues: Default::default(),
            sent: [None; N],
            total: 0,
        }
    }

    /// 固定種子的亂數（splitmix64）。只有「來了什麼封包」用它，兩種排法收到的一模一樣
    fn random(&mut self) -> u64 {
        self.rand = self.rand.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.rand;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn arrive(&mut self) {
        for i in 0..N {
            let there = self.random() % 100 < LOADS[self.load];
            let to = (self.random() % N as u64) as usize;
            if there {
                let q = if self.split { to } else { 0 };
                self.queues[i][q].push_back((to, self.tick));
            }
        }
    }

    /// 這一拍誰接誰
    fn schedule(&mut self) -> [Option<usize>; N] {
        let mut sent = [None; N];
        if self.split {
            // 出口先挑進口
            let mut offers = [[false; N]; N];
            for o in 0..N {
                let from = (0..N).map(|k| (self.grant[o] + k) % N);
                if let Some(i) = from.into_iter().find(|&i| !self.queues[i][o].is_empty()) {
                    offers[i][o] = true;
                }
            }
            // 進口再挑出口；接成了指標才往前移
            for i in 0..N {
                let mut from = (0..N).map(|k| (self.accept[i] + k) % N);
                if let Some(o) = from.find(|&o| offers[i][o]) {
                    sent[i] = Some(o);
                    self.grant[o] = (i + 1) % N;
                    self.accept[i] = (o + 1) % N;
                }
            }
        } else {
            for o in 0..N {
                let from = (0..N).map(|k| (self.grant[o] + k) % N);
                let head = |i: usize| self.queues[i][0].front().map(|p| p.0);
                let found = from
                    .into_iter()
                    .find(|&i| sent[i].is_none() && head(i) == Some(o));
                if let Some(i) = found {
                    sent[i] = Some(o);
                    self.grant[o] = (i + 1) % N;
                }
            }
        }
        sent
    }

    fn step(&mut self) {
        if self.tick >= MOST {
            return;
        }
        self.tick += 1;
        self.arrive();
        self.seen_queues.clone_from(&self.queues);
        self.sent = self.schedule();
        for (i, to) in self.sent.into_iter().enumerate() {
            if let Some(o) = to {
                self.queues[i][if self.split { o } else { 0 }].pop_front();
                self.total += 1;
            }
        }
    }

    fn run(&mut self, ticks: u64) {
        for _ in 0..ticks {
            self.step();
        }
    }

    /// 從頭算到第 `ticks` 拍
    fn replay(&mut self, split: bool, load: usize, ticks: u64) {
        *self = Self::fresh(split, load);
        self.run(ticks.min(MOST));
    }

    /// 要去的出口這拍閒著，可是它不在隊頭
    fn blocked(&self, i: usize, at: usize) -> bool {
        let Some(&(to, _)) = self.seen_queues[i][0].get(at) else {
            return false;
        };
        !self.split && at > 0 && self.sent[i] != Some(to) && !self.sent.contains(&Some(to))
    }

    fn longest(&self) -> usize {
        self.queues
            .iter()
            .flatten()
            .map(VecDeque::len)
            .max()
            .unwrap_or(0)
    }

    fn lines(&self) -> Vec<Line> {
        let now = self.sent.iter().flatten().count();
        let share = self.total as f64 / (self.tick.max(1) * N as u64) as f64;
        vec![
            line("第幾拍", commas(self.tick), Tone::Plain),
            line("這一拍送了", format!("{now} 個"), Tone::Plain),
            line(
                "到現在平均送",
                format!("{}%", num(share * 100.0, 1)),
                Tone::Plain,
            ),
            line(
                "最長的隊伍",
                format!("{} 個", commas(self.longest())),
                Tone::Plain,
            ),
        ]
    }

    /// (一個方塊多大, 一條隊伍那一列多高, 一個進口那一塊多高)
    fn sizes(&self) -> (f64, f64, f64) {
        if self.split {
            (16.0, 18.0, 82.0)
        } else {
            (16.0, 28.0, 40.0)
        }
    }

    fn color(to: usize, c: &WaveColors) -> u32 {
        [c.c.accent, c.z, c.x, mix(c.c.fg, c.c.muted, 0.5)][to % N]
    }

    fn packet(out: &mut Vec<Prim>, x: f64, y: f64, side: f64, to: usize, c: &WaveColors) {
        fill(out, x, y - side / 2.0, side, side, Self::color(to, c));
        let number = (to + 1).to_string();
        text(out, number, x + side / 2.0, y, c.c.bg, TextAlign::Center);
    }
}

impl Panel for Xbar {
    fn parts(&self) -> Vec<Part> {
        let choose = |key: &str, label: &str, options: Vec<String>, at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options,
            at,
        };
        vec![Part {
            knobs: vec![
                choose(
                    "mode",
                    "排法",
                    vec!["一條隊伍".into(), "每個出口各一條".into()],
                    usize::from(self.split),
                ),
                choose(
                    "load",
                    "來的速度",
                    LOADS.iter().map(|l| format!("{l}%")).collect(),
                    self.load,
                ),
                press("next", "下一拍"),
                press("run", "連走 100 拍"),
                press("reset", "從頭"),
            ],
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, _: f64) -> f64 {
        TOP + self.sizes().2 * N as f64 + 4.0
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let mut out = vec![];
        let (side, row, block) = self.sizes();
        let off = ((w - WIDE) / 2.0).max(0.0);
        let step = side + 2.0;
        // 隊頭靠中間
        let head = off + MORE + SHOWN as f64 * step;
        let port = head + WIRES;
        let say = if self.split {
            "每個進口四條隊伍，一個出口一條"
        } else {
            "框起來：出口閒著，卻被前面擋住"
        };
        text(&mut out, say, w / 2.0, 12.0, c.c.fg, TextAlign::Center);
        text(
            &mut out,
            "進口的隊伍",
            off + MORE,
            32.0,
            c.c.muted,
            TextAlign::Left,
        );
        text(
            &mut out,
            "出口",
            port + OUT / 2.0,
            32.0,
            c.c.muted,
            TextAlign::Center,
        );
        let mid = |i: usize, q: usize| {
            let top = TOP + i as f64 * block;
            if self.split {
                top + (q as f64 + 0.5) * row
            } else {
                top + row / 2.0
            }
        };
        let port_y = |o: usize| TOP + (o as f64 + 0.5) * block;
        for i in 0..N {
            if i > 0 {
                let y = TOP + i as f64 * block - if self.split { 5.0 } else { 6.0 };
                let edge = mix(c.c.bg, c.c.fg, 0.14);
                segment(&mut out, (off + 4.0, y), (head, y), edge, 1.0, false);
            }
            let rows = if self.split { N } else { 1 };
            for q in 0..rows {
                let queue = &self.seen_queues[i][q];
                let y = mid(i, q);
                for (at, &(to, _)) in queue.iter().take(SHOWN).enumerate() {
                    let x = head - (at + 1) as f64 * step;
                    Self::packet(&mut out, x, y, side, to, c);
                    if self.blocked(i, at) {
                        let s = side + 4.0;
                        frame_w(&mut out, x - 2.0, y - s / 2.0, s, s, c.c.fg, 2.0);
                    }
                }
                if queue.len() > SHOWN {
                    let more = format!("還有 {} 個", commas(queue.len() - SHOWN));
                    let x = head - SHOWN as f64 * step - 6.0;
                    text(&mut out, more, x, y, c.c.muted, TextAlign::Right);
                }
                // 空的隊伍留一個位置，看得出那裡有一條
                if queue.is_empty() {
                    let edge = mix(c.c.bg, c.c.fg, 0.2);
                    frame(&mut out, head - step, y - side / 2.0, side, side, edge);
                }
            }
            if let Some(o) = self.sent[i] {
                let from = (head, mid(i, if self.split { o } else { 0 }));
                let color = Self::color(o, c);
                segment(&mut out, from, (port, port_y(o)), color, 2.5, false);
            }
        }
        for o in 0..N {
            let y = port_y(o);
            if self.sent.contains(&Some(o)) {
                Self::packet(&mut out, port, y, OUT, o, c);
            } else {
                frame(&mut out, port, y - OUT / 2.0, OUT, OUT, c.c.muted);
                let number = (o + 1).to_string();
                text(
                    &mut out,
                    number,
                    port + OUT / 2.0,
                    y,
                    c.c.muted,
                    TextAlign::Center,
                );
            }
        }
        out
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "next" => self.step(),
            "run" => self.run(100),
            "reset" => *self = Self::fresh(self.split, self.load),
            // 換排法：同一串封包算到同一拍，直接比
            "mode" if (v.round() >= 1.0) != self.split => {
                self.replay(!self.split, self.load, self.tick)
            }
            "load" => {
                let load = inference::index(v, LOADS.len() - 1);
                if load != self.load {
                    *self = Self::fresh(self.split, load);
                }
            }
            _ => {}
        }
    }

    fn save(&self) -> Value {
        json!({"split": self.split, "load": self.load, "tick": self.tick})
    }

    fn load(&mut self, v: &Value) {
        if let (Some(split), Some(load), Some(tick)) =
            (v["split"].as_bool(), v["load"].as_u64(), v["tick"].as_u64())
        {
            self.replay(split, (load as usize).min(LOADS.len() - 1), tick);
        }
    }

    fn seen(&self) -> Vec<String> {
        let mode = if self.split {
            "每個出口各一條隊伍"
        } else {
            "一條隊伍"
        };
        seen(
            format!("4×4 交換器，{mode}，來的速度 {}%", LOADS[self.load]),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Em;
    impl TextMeasurer for Em {
        fn measure(&self, s: &str, _: &str) -> qt_chart::render::text::TextMetrics {
            let w: f64 = (s.chars())
                .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
                .sum();
            qt_chart::render::text::TextMetrics {
                width: w * FONT,
                ascent: 9.0,
                descent: 3.0,
            }
        }
    }

    fn of(mode: &str, load: u64) -> Xbar {
        Xbar::new(&json!({"mode": mode, "load": load}))
    }

    // mutation：一個出口收兩個、插隊、掉封包 → 紅
    #[test]
    fn 一拍一進一出_先到先走_不多不少() {
        for mode in ["fifo", "voq"] {
            let mut x = of(mode, 90);
            let mut came = 0usize;
            let mut last = [[0u64; N]; N];
            for _ in 0..2000 {
                x.step();
                let got: Vec<usize> = x.sent.iter().flatten().copied().collect();
                for o in 0..N {
                    assert!(got.iter().filter(|&&g| g == o).count() <= 1);
                }
                for i in 0..N {
                    let Some(o) = x.sent[i] else { continue };
                    let q = if x.split { o } else { 0 };
                    let &(to, when) = x.seen_queues[i][q].front().unwrap();
                    assert_eq!(to, o, "送的是隊頭");
                    assert!(when >= last[i][o], "先到先走");
                    last[i][o] = when;
                }
            }
            // 同一串封包重算一遍來了幾個
            let mut again = of(mode, 90);
            for _ in 0..2000 {
                again.tick += 1;
                let before: usize = again.queues.iter().flatten().map(VecDeque::len).sum();
                again.arrive();
                came += again
                    .queues
                    .iter()
                    .flatten()
                    .map(VecDeque::len)
                    .sum::<usize>()
                    - before;
            }
            let left: usize = x.queues.iter().flatten().map(VecDeque::len).sum();
            assert_eq!(came as u64, x.total + left as u64);
        }
    }

    #[test]
    fn 塞滿時一條隊伍只送六成五() {
        let rate = |mode| {
            let mut x = of(mode, 100);
            x.run(50_000);
            x.total as f64 / (x.tick * N as u64) as f64
        };
        let one = rate("fifo");
        assert!((one - 0.655).abs() < 0.01, "error {one}");
        let each = rate("voq");
        assert!(each > 0.98, "error {each}");
    }

    #[test]
    fn 七成時只有一條隊伍的越排越長() {
        for mode in ["fifo", "voq"] {
            let mut x = of(mode, 60);
            x.run(20_000);
            assert!(x.longest() < 100, "error {mode} 60% {}", x.longest());
        }
        let mut one = of("fifo", 70);
        one.run(10_000);
        let early = one.longest();
        one.run(10_000);
        assert!(
            one.longest() > early + 100,
            "error {early} {}",
            one.longest()
        );
        let mut each = of("voq", 70);
        each.run(20_000);
        assert!(each.longest() < 100, "error {}", each.longest());
    }

    #[test]
    fn 兩種排法收到一樣的封包() {
        let all = |mode| {
            let mut x = of(mode, 70);
            let mut came = vec![];
            for _ in 0..200 {
                x.tick += 1;
                x.arrive();
                let mut now: Vec<(usize, usize, u64)> = (0..N)
                    .flat_map(|i| {
                        let q = x.queues[i].iter().flatten();
                        q.map(move |&(to, when)| (i, to, when))
                    })
                    .collect();
                now.sort_unstable();
                came.push(now);
            }
            came
        };
        assert_eq!(all("fifo"), all("voq"));
    }

    #[test]
    fn 參數夾到那幾檔_撥過記得住() {
        let x = Xbar::new(&json!({"mode": "x", "load": 0.72}));
        assert_eq!((x.split, LOADS[x.load]), (false, 70));
        assert_eq!(LOADS[of("voq", 5).load], 50);
        let mut m = Math::new("xbar", &json!({})).unwrap();
        m.set("run", 1.0);
        m.set("next", 1.0);
        let mut again = Math::new("xbar", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again, m);
        m.set("mode", 1.0);
        assert_eq!(m.parts()[0].lines[0].value, "101", "換排法停在同一拍");
        m.set("load", 0.0);
        assert_eq!(m.parts()[0].lines[0].value, "0");
    }

    // mutation：窄螢幕放不下、「還有 N 個」壓到方塊 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for mode in ["fifo", "voq"] {
            for ticks in [0, 3, 40, 5000] {
                let mut x = of(mode, 100);
                x.run(ticks);
                for w in [328.0, 360.0, 800.0] {
                    let h = x.height(0, w);
                    let out = x.prims(0, w, &crate::chip_theme::WAVE, &Em);
                    let areas: Vec<_> = (out.iter())
                        .filter_map(|p| match p {
                            Prim::Text {
                                text, x, y, align, ..
                            } => {
                                let wide = Em.measure(text, "").width;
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
                        let inside = a.1 >= 0.0 && a.2 <= w && a.3 >= 0.0 && a.4 <= h;
                        assert!(inside, "error {w} {} 出界 {a:?} 高 {h}", a.0);
                        for o in &areas[i + 1..] {
                            let hit = a.1 < o.2 && o.1 < a.2 && a.3 < o.4 && o.3 < a.4;
                            assert!(!hit, "error {w} {} 疊到 {}", a.0, o.0);
                        }
                    }
                }
            }
        }
    }
}
