//! 哪裡壞了看得出來嗎（#1452，課 chip-dft-01）。公開的標準測試電路 c17：六顆 NAND，一次壞一條線
//! （黏在 0 或 1），只看得到兩個輸出。一組輸入只抓得到一部分，換幾組才抓得完。
use super::inference::{index, press, saved, seen};
use super::*;

/// 11 條線，前 5 條是輸入
const NETS: [&str; 11] = ["1", "2", "3", "6", "7", "10", "11", "16", "19", "22", "23"];
const INPUTS: usize = 5;
/// 每顆 NAND：(輸出, 輸入, 輸入)，寫的是 NETS 的第幾個；照訊號走的順序
const GATES: [(usize, usize, usize); 6] = [
    (5, 0, 2),
    (6, 2, 3),
    (7, 1, 6),
    (8, 6, 4),
    (9, 5, 7),
    (10, 7, 8),
];
const FAULTS: usize = NETS.len() * 2;
const PATTERNS: usize = 32;

/// 一條線：(哪一條, 黏在多少)
type Fault = (usize, u8);

/// 每條線的值。`p` 的最高位是輸入 1
fn values(p: usize, fault: Option<Fault>) -> [u8; 11] {
    let mut v = [0u8; 11];
    let stuck = |net: usize, good: u8| match fault {
        Some((at, to)) if at == net => to,
        _ => good,
    };
    for (i, input) in v.iter_mut().enumerate().take(INPUTS) {
        *input = stuck(i, ((p >> (INPUTS - 1 - i)) & 1) as u8);
    }
    for (o, a, b) in GATES {
        v[o] = stuck(o, 1 - (v[a] & v[b]));
    }
    v
}

/// 這一組抓得到哪些壞法：第 `線 × 2 + 黏在多少` 位
fn caught(p: usize) -> u32 {
    let good = values(p, None);
    (0..FAULTS).fold(0, |all, f| {
        let bad = values(p, Some((f / 2, (f % 2) as u8)));
        all | (u32::from(bad[9..] != good[9..]) << f)
    })
}

fn covered(set: &[usize]) -> u32 {
    set.iter().fold(0, |all, &p| all | caught(p))
}

/// 清單裡一組怎麼寫：輸入 1 2 3 一段、6 7 一段
fn written(p: usize) -> String {
    format!("{:03b}·{:02b}", p >> 2, p & 3)
}

/// 亂挑第 `drawn` 次：從沒用過的裡面挑一組，同一個種子每次一樣
fn pick(seed: u64, drawn: u64, set: &[usize]) -> Option<usize> {
    let left: Vec<usize> = (0..PATTERNS).filter(|p| !set.contains(p)).collect();
    // SplitMix64
    let mut z = (seed << 32 | drawn).wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    (!left.is_empty()).then(|| left[(z % left.len() as u64) as usize])
}

const SIDE: f64 = 10.0;
/// 比這窄，表和清單放在電路圖下面
const WIDE: f64 = 640.0;
const HEAD: f64 = 36.0;
/// 電路圖自己的座標大小
const CW: f64 = 320.0;
const CH: f64 = 204.0;
const ROW: f64 = 22.0;
const CHIP_W: f64 = 58.0;
const CHIP_H: f64 = 24.0;
/// 表左邊寫「黏 0」的寬
const LABEL: f64 = 36.0;

/// 每條線的線段（電路圖座標），順序同 NETS
const WIRES: [&[[f64; 4]]; 11] = [
    &[
        [32., 20., 50., 20.],
        [50., 20., 50., 32.],
        [50., 32., 90., 32.],
    ],
    &[
        [32., 140., 155., 140.],
        [155., 140., 155., 128.],
        [155., 128., 170., 128.],
    ],
    &[
        [32., 60., 70., 60.],
        [70., 48., 70., 92.],
        [70., 48., 90., 48.],
        [70., 92., 90., 92.],
    ],
    &[
        [32., 100., 60., 100.],
        [60., 100., 60., 108.],
        [60., 108., 90., 108.],
    ],
    &[
        [32., 180., 60., 180.],
        [60., 180., 60., 188.],
        [60., 188., 170., 188.],
    ],
    &[
        [128., 40., 232., 40.],
        [232., 40., 232., 62.],
        [232., 62., 250., 62.],
    ],
    &[
        [128., 100., 140., 100.],
        [140., 100., 140., 172.],
        [140., 112., 170., 112.],
        [140., 172., 170., 172.],
    ],
    &[
        [208., 120., 225., 120.],
        [225., 78., 225., 142.],
        [225., 78., 250., 78.],
        [225., 142., 250., 142.],
    ],
    &[
        [208., 180., 232., 180.],
        [232., 180., 232., 158.],
        [232., 158., 250., 158.],
    ],
    &[[288., 70., 302., 70.]],
    &[[288., 150., 302., 150.]],
];
/// 線接在一起的點：(哪條線, x, y)
const JOINTS: [(usize, f64, f64); 3] = [(2, 70., 60.), (6, 140., 112.), (7, 225., 120.)];
/// 值寫在哪
const VALUE_AT: [(f64, f64); 11] = [
    (42., 11.),
    (42., 131.),
    (42., 51.),
    (42., 91.),
    (42., 171.),
    (180., 31.),
    (150., 103.),
    (214., 110.),
    (216., 171.),
    (295., 56.),
    (295., 136.),
];
/// 「這一組抓得到」的小記號點在哪
const MARK_AT: [(f64, f64); 11] = [
    (66., 32.),
    (100., 140.),
    (55., 60.),
    (46., 100.),
    (100., 188.),
    (200., 40.),
    (140., 145.),
    (225., 97.),
    (232., 169.),
    (298., 70.),
    (298., 150.),
];
/// 六顆閘的左緣和中線，順序同 GATES
const GATE_AT: [(f64, f64); 6] = [
    (90., 40.),
    (90., 100.),
    (170., 120.),
    (170., 180.),
    (250., 70.),
    (250., 150.),
];

/// 畫面各塊的位置
struct Layout {
    /// 電路圖左上角和放大幾倍
    left: f64,
    top: f64,
    s: f64,
    /// 表的左、上、寬
    table: (f64, f64, f64),
    /// 清單的左、上、寬
    list: (f64, f64, f64),
}

fn layout(w: f64) -> Layout {
    let top = HEAD + 10.0;
    if w < WIDE {
        let s = ((w - 2.0 * SIDE) / CW).min(1.4);
        let left = (w - CW * s) / 2.0;
        let table = top + CH * s + 30.0;
        Layout {
            left,
            top,
            s,
            table: (SIDE, table, w - 2.0 * SIDE),
            list: (SIDE, table + 3.0 * ROW + 10.0, w - 2.0 * SIDE),
        }
    } else {
        let s = ((w - 3.0 * SIDE - 300.0) / CW).min(1.4);
        let right = 2.0 * SIDE + CW * s;
        let wide = (w - SIDE - right).min(420.0);
        Layout {
            left: SIDE,
            top,
            s,
            table: (right, top, wide),
            list: (right, top + 3.0 * ROW + 16.0, wide),
        }
    }
}

impl Layout {
    fn at(&self, x: f64, y: f64) -> (f64, f64) {
        (self.left + x * self.s, self.top + y * self.s)
    }

    /// 清單第 i 組的左上角
    fn chip(&self, i: usize) -> (f64, f64) {
        let (left, top, wide) = self.list;
        let across = ((wide / CHIP_W) as usize).max(1);
        (
            left + (i % across) as f64 * CHIP_W,
            top + 20.0 + (i / across) as f64 * CHIP_H,
        )
    }
}

/// 點到線段的距離
fn away((x, y): (f64, f64), [x1, y1, x2, y2]: [f64; 4]) -> f64 {
    let (dx, dy) = (x2 - x1, y2 - y1);
    let t = (((x - x1) * dx + (y - y1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (x - x1 - t * dx).hypot(y - y1 - t * dy)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Faults {
    /// 現在這一組輸入
    now: usize,
    set: Vec<usize>,
    /// 壞哪一條（None＝好的）、黏在多少
    wire: Option<usize>,
    stuck: u8,
    seed: u64,
    /// 亂挑過幾次
    drawn: u64,
    /// 清單變動前抓到幾種
    last: Option<u32>,
}

impl Faults {
    pub(super) fn new(params: &Value) -> Self {
        let mut set = vec![];
        for p in params["set"].as_array().into_iter().flatten() {
            let p = p.as_u64().filter(|p| *p < PATTERNS as u64);
            if let Some(p) = p.map(|p| p as usize).filter(|p| !set.contains(p)) {
                set.push(p);
            }
        }
        let fault = params["fault"].as_str().and_then(|f| {
            let (net, to) = f.split_once('-')?;
            let to = ["0", "1"].iter().position(|v| *v == to)?;
            Some((NETS.iter().position(|n| *n == net)?, to as u8))
        });
        Self {
            now: 0,
            set,
            wire: fault.map(|f| f.0),
            stuck: fault.map_or(0, |f| f.1),
            seed: params["seed"].as_u64().filter(|s| *s <= 9999).unwrap_or(1),
            drawn: 0,
            last: None,
        }
    }

    fn fault(&self) -> Option<Fault> {
        self.wire.map(|w| (w, self.stuck))
    }

    fn count(&self) -> u32 {
        covered(&self.set).count_ones()
    }

    /// 最上面那句，拆成窄畫面放得下的兩段
    fn headline(&self) -> [String; 2] {
        let (n, got) = (self.set.len(), self.count());
        if got < FAULTS as u32 {
            [
                format!("{n} 組抓到 {got} 種，"),
                format!("還有 {} 種壞了也看不出來", FAULTS as u32 - got),
            ]
        } else if n == 4 {
            ["4 組全抓到，".into(), "最少就是 4 組".into()]
        } else {
            [format!("{n} 組全抓到，"), "最少可以到 4 組".into()]
        }
    }

    fn lines(&self) -> Vec<Line> {
        let got = self.count();
        let full = got == FAULTS as u32;
        let moved = self.last.map_or(String::new(), |l| match got.cmp(&l) {
            std::cmp::Ordering::Greater => format!("（多 {} 種）", got - l),
            std::cmp::Ordering::Less => format!("（少 {} 種）", l - got),
            std::cmp::Ordering::Equal => "（沒變）".into(),
        });
        let good = values(self.now, None);
        let seen = values(self.now, self.fault());
        let outs = |v: &[u8; 11]| format!("22＝{}、23＝{}", v[9], v[10]);
        let this = match self.fault() {
            None => format!("輸出 {}", outs(&good)),
            Some((w, to)) => {
                let told = if seen[9..] == good[9..] {
                    "看不出來"
                } else {
                    "看得出來"
                };
                format!("{} 黏在 {to}：輸出 {}，{told}", NETS[w], outs(&seen))
            }
        };
        vec![
            line(
                "結果",
                self.headline().concat(),
                if full { Tone::Good } else { Tone::Plain },
            ),
            line("用了", format!("{} 組", self.set.len()), Tone::Plain),
            line("抓到", format!("{got} 種{moved}"), Tone::Plain),
            line(
                "蓋到",
                format!("{:.0} %", f64::from(got) * 100.0 / FAULTS as f64),
                Tone::Plain,
            ),
            line("這一組", this, Tone::Plain),
        ]
    }

    fn circuit(&self, l: &Layout, c: &WaveColors, out: &mut Vec<Prim>) {
        let good = values(self.now, None);
        let seen = values(self.now, self.fault());
        let here = caught(self.now);
        let color = |net: usize| {
            if seen[net] == good[net] {
                (c.c.muted, 1.5)
            } else {
                (c.x, 3.5)
            }
        };
        for (net, parts) in WIRES.iter().enumerate() {
            let (color, width): (u32, f64) = color(net);
            let broken = self.wire == Some(net);
            for &[x1, y1, x2, y2] in parts.iter() {
                let (a, b) = (l.at(x1, y1), l.at(x2, y2));
                let width = if broken { width.max(2.5) } else { width };
                segment(out, a, b, color, width, broken);
            }
        }
        for (net, x, y) in JOINTS {
            let (x, y) = l.at(x, y);
            dot_at(out, x, y, 3.0, color(net).0);
        }
        for ((x, y), (o, ..)) in GATE_AT.into_iter().zip(GATES) {
            let (x0, mid) = l.at(x, y);
            let r = 14.0 * l.s;
            let round = x0 + 16.0 * l.s;
            let quarter = std::f64::consts::FRAC_PI_2;
            let tau = std::f64::consts::TAU;
            let bubble = round + r + 4.0 * l.s;
            for path in [
                vec![
                    PathOp::MoveTo(x0, mid - r),
                    PathOp::LineTo(round, mid - r),
                    PathOp::Arc(round, mid, r, -quarter, quarter, false),
                    PathOp::LineTo(x0, mid + r),
                    PathOp::Close,
                ],
                vec![
                    PathOp::MoveTo(bubble + 4.0 * l.s, mid),
                    PathOp::Arc(bubble, mid, 4.0 * l.s, 0.0, tau, false),
                ],
            ] {
                out.push(Prim::Stroke {
                    path,
                    color: css(c.c.fg),
                    width: 1.5,
                    dash: Vec::new(),
                    cap: LineCap::Butt,
                });
            }
            let name = NETS[o];
            text(out, name, round, mid, c.c.muted, TextAlign::Center);
        }
        for net in 0..NETS.len() {
            if here >> (net * 2 + usize::from(1 - good[net])) & 1 == 1 {
                let (x, y) = l.at(MARK_AT[net].0, MARK_AT[net].1);
                dot_at(out, x, y, 4.0, c.c.accent);
            }
            let (x, y) = l.at(VALUE_AT[net].0, VALUE_AT[net].1);
            let color = if seen[net] == good[net] { c.c.fg } else { c.x };
            let said = seen[net].to_string();
            text(out, said, x, y, color, TextAlign::Center);
        }
        // 輸入端：名字和可以點的框
        for net in 0..INPUTS {
            let y = WIRES[net][0][1];
            let (x, mid) = l.at(6.0, y);
            text(out, NETS[net], x, mid, c.c.fg, TextAlign::Center);
            let (x, top) = l.at(15.0, y - 9.0);
            frame(out, x, top, 17.0 * l.s, 18.0 * l.s, c.c.fg);
            let bit = ((self.now >> (INPUTS - 1 - net)) & 1).to_string();
            let (x, mid) = l.at(23.5, y);
            text(out, bit, x, mid, c.c.fg, TextAlign::Center);
        }
        for (net, y) in [(9, 70.0), (10, 150.0)] {
            let (x, mid) = l.at(312.0, y);
            text(out, NETS[net], x, mid, c.c.fg, TextAlign::Center);
        }
    }

    fn table(&self, l: &Layout, c: &WaveColors, out: &mut Vec<Prim>) {
        let (left, top, wide) = l.table;
        let col = (wide - LABEL) / NETS.len() as f64;
        let got = covered(&self.set);
        for (net, name) in NETS.iter().enumerate() {
            let x = left + LABEL + col * (net as f64 + 0.5);
            let y = top + ROW / 2.0;
            text(out, *name, x, y, c.c.muted, TextAlign::Center);
        }
        for to in 0..2 {
            let y = top + ROW * (to + 1) as f64;
            let said = format!("黏 {to}");
            text(out, said, left, y + ROW / 2.0, c.c.muted, TextAlign::Left);
            for net in 0..NETS.len() {
                let x = left + LABEL + col * net as f64;
                if got >> (net * 2 + to) & 1 == 1 {
                    fill(out, x + 2.0, y + 2.0, col - 4.0, ROW - 4.0, c.c.accent);
                }
                let picked = self.fault() == Some((net, to as u8));
                let (color, width) = if picked { (c.x, 2.5) } else { (c.c.line, 1.0) };
                frame_w(out, x + 1.0, y + 1.0, col - 2.0, ROW - 2.0, color, width);
            }
        }
    }

    fn list(&self, l: &Layout, c: &WaveColors, out: &mut Vec<Prim>) {
        let (left, top, _) = l.list;
        let said = if self.set.is_empty() {
            "清單是空的"
        } else {
            "清單（點一組拿掉）"
        };
        text(out, said, left, top + 8.0, c.c.muted, TextAlign::Left);
        for (i, &p) in self.set.iter().enumerate() {
            let (x, y) = l.chip(i);
            let color = if p == self.now { c.c.accent } else { c.c.line };
            frame(out, x, y + 2.0, CHIP_W - 6.0, CHIP_H - 4.0, color);
            let mid = (x + (CHIP_W - 6.0) / 2.0, y + CHIP_H / 2.0);
            text(out, written(p), mid.0, mid.1, c.c.fg, TextAlign::Center);
        }
    }

    /// 清單變了：記下原本抓到幾種
    fn change(&mut self, edit: impl FnOnce(&mut Self)) {
        let before = self.count();
        let was = self.set.len();
        edit(self);
        if was != self.set.len() {
            self.last = Some(before);
        }
    }

    fn toggle(&mut self) {
        self.change(|s| match s.set.iter().position(|&p| p == s.now) {
            Some(i) => {
                s.set.remove(i);
            }
            None => s.set.push(s.now),
        });
    }
}

impl Panel for Faults {
    fn parts(&self) -> Vec<Part> {
        let pick = |key: &str, label: &str, options: Vec<String>, at| Knob::Pick {
            key: key.into(),
            label: label.into(),
            options,
            at,
        };
        let bits = || vec!["0".to_string(), "1".to_string()];
        let mut knobs: Vec<Knob> = (0..INPUTS)
            .map(|i| {
                let at = (self.now >> (INPUTS - 1 - i)) & 1;
                pick(&format!("in{i}"), &format!("輸入 {}", NETS[i]), bits(), at)
            })
            .collect();
        let add = if self.set.contains(&self.now) {
            "拿掉這一組"
        } else {
            "加這一組"
        };
        knobs.push(press("add", add));
        let mut wires = vec!["好的".to_string()];
        wires.extend(NETS.iter().map(|n| n.to_string()));
        let at = self.wire.map_or(0, |w| w + 1);
        knobs.push(pick("wire", "壞哪條線", wires, at));
        knobs.push(pick("stuck", "黏在", bits(), usize::from(self.stuck)));
        knobs.push(press("random", "亂挑一組"));
        knobs.push(press("clear", "全部清掉"));
        vec![Part {
            knobs,
            lines: self.lines(),
        }]
    }

    fn height(&self, _: usize, w: f64) -> f64 {
        let l = layout(w);
        let rows = self
            .set
            .len()
            .checked_sub(1)
            .map_or(0.0, |last| l.chip(last).1 + CHIP_H - (l.list.1 + 20.0));
        (l.list.1 + 20.0 + rows).max(l.top + CH * l.s + 22.0) + 8.0
    }

    fn prims(&self, _: usize, w: f64, c: &WaveColors, _: &dyn TextMeasurer) -> Vec<Prim> {
        let l = layout(w);
        let mut out = vec![];
        let tone = mix(c.c.bg, c.c.accent, 0.18);
        fill(&mut out, SIDE, 2.0, w - 2.0 * SIDE, HEAD, tone);
        let said = self.headline();
        let said = if w < WIDE {
            said.to_vec()
        } else {
            vec![said.concat()]
        };
        let first = 2.0 + HEAD / 2.0 - 8.0 * (said.len() as f64 - 1.0);
        for (i, part) in said.into_iter().enumerate() {
            let y = first + 16.0 * i as f64;
            text(&mut out, part, w / 2.0, y, c.c.fg, TextAlign::Center);
        }
        self.circuit(&l, c, &mut out);
        let key = if self.wire.is_some() {
            "虛線＝壞的那條，粗線＝跟好的不一樣"
        } else {
            "圓點＝這一組抓得到那條線壞掉"
        };
        let under = l.top + CH * l.s + 12.0;
        text(&mut out, key, l.left, under, c.c.muted, TextAlign::Left);
        self.table(&l, c, &mut out);
        self.list(&l, c, &mut out);
        out
    }

    fn tap(&mut self, _: usize, w: f64, x: f64, y: f64) {
        let l = layout(w);
        // 清單
        for i in 0..self.set.len() {
            let (left, top) = l.chip(i);
            if x >= left && x < left + CHIP_W && y >= top && y < top + CHIP_H {
                self.change(|s| {
                    s.set.remove(i);
                });
                return;
            }
        }
        // 表
        let (left, top, wide) = l.table;
        let col = (wide - LABEL) / NETS.len() as f64;
        let (across, down) = ((x - left - LABEL) / col, (y - top - ROW) / ROW);
        if across >= 0.0 && across < NETS.len() as f64 && (0.0..2.0).contains(&down) {
            let pick = (across as usize, down as u8);
            if self.fault() == Some(pick) {
                self.wire = None;
            } else {
                (self.wire, self.stuck) = (Some(pick.0), pick.1);
            }
            return;
        }
        // 電路圖
        let at = ((x - l.left) / l.s, (y - l.top) / l.s);
        if at.0 < 36.0 {
            if let Some(i) = (0..INPUTS).find(|&i| (at.1 - WIRES[i][0][1]).abs() <= 14.0) {
                self.now ^= 1 << (INPUTS - 1 - i);
            }
            return;
        }
        let near = (WIRES.iter().enumerate())
            .flat_map(|(net, parts)| parts.iter().map(move |&p| (away(at, p), net)))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((far, net)) = near {
            if far <= 9.0 {
                // 好的 → 黏在 0 → 黏在 1 → 好的
                (self.wire, self.stuck) = match self.fault() {
                    Some((w, 0)) if w == net => (Some(net), 1),
                    Some((w, _)) if w == net => (None, 0),
                    _ => (Some(net), 0),
                };
            }
        }
    }

    fn set(&mut self, key: &str, v: f64) {
        match key {
            "add" => self.toggle(),
            "wire" => self.wire = index(v, NETS.len()).checked_sub(1),
            "stuck" => self.stuck = index(v, 1) as u8,
            "random" => {
                if let Some(p) = pick(self.seed, self.drawn, &self.set) {
                    self.change(|s| {
                        s.now = p;
                        s.set.push(p);
                        s.drawn += 1;
                    });
                }
            }
            "clear" => {
                self.change(|s| s.set.clear());
                self.drawn = 0;
            }
            _ => {
                let input = key.strip_prefix("in").and_then(|i| i.parse::<usize>().ok());
                if let Some(i) = input.filter(|&i| i < INPUTS) {
                    let bit = 1 << (INPUTS - 1 - i);
                    self.now = self.now & !bit | (index(v, 1) * bit);
                }
            }
        }
    }

    fn save(&self) -> Value {
        json!({
            "now": self.now, "set": self.set, "wire": self.wire.map_or(0, |w| w + 1),
            "stuck": self.stuck, "drawn": self.drawn
        })
    }

    fn load(&mut self, v: &Value) {
        self.now = saved(v, "now", self.now, PATTERNS - 1);
        if v["set"].is_array() {
            self.set = Self::new(v).set;
        }
        self.wire = saved(v, "wire", self.wire.map_or(0, |w| w + 1), NETS.len()).checked_sub(1);
        self.stuck = saved(v, "stuck", usize::from(self.stuck), 1) as u8;
        self.drawn = v["drawn"].as_u64().map_or(self.drawn, |n| n.min(9999));
        self.last = None;
    }

    fn seen(&self) -> Vec<String> {
        let listed: Vec<String> = self.set.iter().map(|&p| written(p)).collect();
        seen(
            format!(
                "現在的輸入 {}；清單：{}",
                written(self.now),
                if listed.is_empty() {
                    "空的".into()
                } else {
                    listed.join("、")
                }
            ),
            self.parts(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qt_chart::render::text::FixedWidthMeasurer;

    const ALL: u32 = (1 << FAULTS) - 1;

    // mutation：閘接錯、黏線沒蓋過閘的輸出、位元順序反了 → 對不上規格的表
    #[test]
    fn 跟規格的表一樣() {
        let each: Vec<u32> = (0..PATTERNS).map(|p| caught(p).count_ones()).collect();
        assert_eq!(
            each,
            [
                7, 8, 7, 9, 8, 10, 6, 9, 5, 5, 6, 6, 6, 6, 9, 9, 8, 9, 8, 9, 9, 9, 7, 9, 5, 5, 6,
                6, 6, 4, 9, 9
            ]
        );
        let all: Vec<u32> = (0..PATTERNS).map(caught).collect();
        let (mut two, mut three, mut four) = (0, 0, 0);
        for a in 0..PATTERNS {
            for b in a + 1..PATTERNS {
                two = two.max((all[a] | all[b]).count_ones());
                for c in b + 1..PATTERNS {
                    let abc = all[a] | all[b] | all[c];
                    three = three.max(abc.count_ones());
                    four += (c + 1..PATTERNS).filter(|&d| abc | all[d] == ALL).count();
                }
            }
        }
        let one = each.iter().max();
        assert_eq!((one, two, three, four), (Some(&10), 18, 21, 306));
        assert_eq!(covered(&[0b00000, 0b00101, 0b01010, 0b10111]), ALL);
        // 最倒楣：某一種壞法抓不到的組全挑完，下一組才抓到
        let worst = (0..FAULTS)
            .map(|f| all.iter().filter(|got| *got >> f & 1 == 0).count() + 1)
            .max();
        assert_eq!(worst, Some(27));
    }

    // mutation：亂挑重複、種子沒用到、分布歪掉 → 紅
    #[test]
    fn 亂挑平均十組多() {
        let run = |seed| {
            let mut set = vec![];
            while covered(&set) != ALL {
                let p = pick(seed, set.len() as u64, &set).unwrap();
                assert!(!set.contains(&p));
                set.push(p);
            }
            set
        };
        let lens: Vec<usize> = (0..10_000).map(|s| run(s).len()).collect();
        let mean = lens.iter().sum::<usize>() as f64 / lens.len() as f64;
        assert!((10.1..10.5).contains(&mean), "{mean}");
        assert!(lens.iter().all(|n| (4..=27).contains(n)));
        assert_eq!(run(7), run(7));
        assert_ne!(run(7), run(8));
    }

    // mutation：「最少 4 組」先講出來、換了沒寫多幾種、重開掉清單、收了清單外的值 → 紅
    #[test]
    fn 全抓到才講最少_重開接回() {
        let mut m = Math::new("faults", &json!({})).unwrap();
        for p in [0b00000, 0b00101, 0b01010] {
            assert!(!format!("{:?}", m.parts()).contains("最少"));
            for i in 0..INPUTS {
                m.set(&format!("in{i}"), f64::from(p >> (4 - i) & 1));
            }
            m.set("add", 0.0);
        }
        assert_eq!(
            m.parts()[0].lines[0].value,
            "3 組抓到 17 種，還有 5 種壞了也看不出來"
        );
        let mut full = Faults::new(&json!({"set": [0, 5, 10, 23]}));
        assert_eq!(full.headline().concat(), "4 組全抓到，最少就是 4 組");
        full.now = 1;
        full.toggle();
        assert_eq!(full.headline().concat(), "5 組全抓到，最少可以到 4 組");
        assert_eq!(full.lines()[2].value, "22 種（沒變）");
        m.set("wire", 8.0);
        super::super::tests::clean(&m, 1);
        let mut again = Math::new("faults", &json!({})).unwrap();
        again.load(&m.save());
        assert_eq!(again.save(), m.save());
        assert!(again.seen()[0].contains("000·00、001·01、010·10"));
        let odd = Faults::new(&json!({"set": [32, -1, "3"], "fault": "16-2", "seed": 10000}));
        assert_eq!(odd, Faults::new(&json!({})));
        let some = Faults::new(&json!({"set": [3, 3], "fault": "16-0"}));
        assert_eq!((some.set, some.wire, some.stuck), (vec![3], Some(7), 0));
    }

    // mutation：點的位置算錯 → 紅
    #[test]
    fn 點線_點格_點輸入_點清單() {
        for w in [328.0, 800.0] {
            let mut s = Faults::new(&json!({}));
            let l = layout(w);
            let (x, y) = l.at(23.0, 20.0);
            s.tap(0, w, x, y);
            assert_eq!(s.now, 0b10000);
            for (net, parts) in WIRES.iter().enumerate() {
                let [x1, y1, x2, y2] = parts[parts.len() - 1];
                let (x, y) = l.at((x1 + x2) / 2.0, (y1 + y2) / 2.0);
                for want in [Some((net, 0)), Some((net, 1)), None] {
                    s.tap(0, w, x, y);
                    assert_eq!(s.fault(), want, "{w} {net}");
                }
            }
            let (left, top, wide) = l.table;
            let col = (wide - LABEL) / 11.0;
            s.tap(0, w, left + LABEL + col * 7.5, top + ROW * 2.5);
            assert_eq!(s.fault(), Some((7, 1)));
            s.toggle();
            let (x, y) = l.chip(0);
            s.tap(0, w, x + 5.0, y + 5.0);
            assert!(s.set.is_empty());
        }
    }

    // mutation：窄螢幕字出界或疊在一起 → 紅
    #[test]
    fn 字在畫面裡_不互相疊() {
        for now in 0..PATTERNS {
            let mut s = Faults::new(&json!({}));
            s.set = (0..=now).collect();
            s.now = now;
            for wire in [None, Some(now % NETS.len())] {
                s.wire = wire;
                for w in [328.0, 639.0, 640.0, 800.0] {
                    let out = s.prims(0, w, &crate::chip_theme::WAVE, &FixedWidthMeasurer);
                    super::super::tests::apart(&out, w, s.height(0, w));
                }
            }
        }
    }
}
