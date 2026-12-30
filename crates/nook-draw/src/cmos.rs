//! 電晶體級電路圖（#1462）：讀 sky130 標準元件的 `.spice`，排成 CMOS 的讀法——上面 VPWR、下面 VGND，
//! PMOS 在上、NMOS 在下，串聯直著疊、並聯並排，傳輸閘橫著放，訊號由左往右。
//!
//! 出來的是 xschem 格式的圖（[`sch`]），直接走 [`nook_core::sch::SchView`]：點元件、點網路會亮、縮放平移
//! 都是原理圖那一頁現成的，電腦和手機同一份。閘極不拉長線，寫網路名；同名就是同一條線。
//! 基板（B 腳）不畫，接線核對也不看它。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use nook_core::sch::SchView;

use crate::sch::TAG_LAYER;

/// 檔案是外面收來的
const MAX_BYTES: usize = 64 * 1024;
const MAX_LINES: usize = 600;

/// 一欄寬、一顆電晶體高、橫放的那幾條相隔多遠
const COL: i64 = 164;
const LV: i64 = 80;
const LANE: i64 = 70;
/// 節點橫線之間
const NODE_STEP: i64 = 22;
/// 一排最多幾欄，超過換下一排
const WRAP: usize = 9;

const NFET: &str = "K {type=nmos}\n\
B 5 -2.5 -32.5 2.5 -27.5 {name=d}\nB 5 -22.5 -2.5 -17.5 2.5 {name=g}\nB 5 -2.5 27.5 2.5 32.5 {name=s}\n\
L 4 0 -30 0 -15 {}\nL 4 -6 -15 0 -15 {}\nL 4 -6 -15 -6 15 {}\nL 4 -6 15 0 15 {}\nL 4 0 15 0 30 {}\n\
L 4 -11 -15 -11 15 {}\nL 4 -20 0 -11 0 {}\n";
/// PMOS 多一個圈
const PFET: &str = "K {type=pmos}\n\
B 5 -2.5 -32.5 2.5 -27.5 {name=d}\nB 5 -22.5 -2.5 -17.5 2.5 {name=g}\nB 5 -2.5 27.5 2.5 32.5 {name=s}\n\
L 4 0 -30 0 -15 {}\nL 4 -6 -15 0 -15 {}\nL 4 -6 -15 -6 15 {}\nL 4 -6 15 0 15 {}\nL 4 0 15 0 30 {}\n\
L 4 -11 -15 -11 15 {}\nL 4 -20 0 -18 0 {}\nA 4 -14.5 0 3.5 0 360 {}\n";
/// 電阻（conb 的兩條）和二極體：兩支腳，上 d、下 s
const RES: &str = "K {type=resistor}\n\
B 5 -2.5 -32.5 2.5 -27.5 {name=d}\nB 5 -2.5 27.5 2.5 32.5 {name=s}\n\
L 4 0 -30 0 -20 {}\nL 4 0 -20 8 -15 {}\nL 4 8 -15 -8 -5 {}\nL 4 -8 -5 8 5 {}\nL 4 8 5 -8 15 {}\nL 4 -8 15 0 20 {}\nL 4 0 20 0 30 {}\n";
const DIODE: &str = "K {type=diode}\n\
B 5 -2.5 -32.5 2.5 -27.5 {name=d}\nB 5 -2.5 27.5 2.5 32.5 {name=s}\n\
L 4 0 -30 0 -8 {}\nL 4 -10 -8 10 -8 {}\nL 4 -10 10 10 10 {}\nL 4 -10 10 0 -8 {}\nL 4 10 10 0 -8 {}\nL 4 0 10 0 30 {}\n";
/// 網路名：字在腳的左邊（轉的時候跟著轉）
/// 只把同名的接在一起，不畫
const TIE: &str = "K {type=label}\nB 5 -1 -1 1 1 {name=p}\n";
/// `layer=251` 是 [`crate::sch::TAG_LAYER`]
const LAB: &str =
    "K {type=label}\nB 5 -1 -1 1 1 {name=p}\nT {@lab} -5 -7 0 1 0.3 0.3 {layer=251}\n";
/// 橫的電晶體：名字寫在腳的正上方（PMOS，閘在上）或正下方（NMOS，閘在下），貼著腳。
/// 整張縮小、字撐到最小字級時也不壓到接點、不頂到上一條線
const OVER: &str =
    "K {type=label}\nB 5 -1 -1 1 1 {name=p}\nT {@lab} 0 -8 2 0 0.3 0.3 {layer=251 hcenter=true}\n";
const UNDER: &str =
    "K {type=label}\nB 5 -1 -1 1 1 {name=p}\nT {@lab} 0 16 0 0 0.3 0.3 {layer=251 hcenter=true}\n";

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord, Hash)]
pub enum Kind {
    Pmos,
    Nmos,
    Res,
    Diode,
}

/// 一顆元件（並聯的同樣幾顆併成一顆，`m` 是顆數）
#[derive(Debug, Clone)]
pub struct Device {
    pub name: String,
    pub kind: Kind,
    /// 兩端（源、汲不分）和閘極；電阻、二極體沒有閘
    pub ends: [String; 2],
    pub gate: Option<String>,
    pub w: f64,
    pub l: f64,
    pub m: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Cell {
    pub name: String,
    pub ports: Vec<String>,
    pub devices: Vec<Device>,
}

/// 網路名只收這些字：會原樣寫進 .sch
fn plain(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_#.".contains(c))
}

/// 錯誤訊息裡只放前幾個字
fn short(s: &str) -> String {
    s.chars().take(16).collect()
}

fn microns(s: &str) -> f64 {
    let v: f64 = s.trim_end_matches('u').parse().unwrap_or(0.0);
    // 原廠寫 650000u 是 0.65 微米
    let v = if v > 1000.0 { v / 1e6 } else { v };
    if v.is_finite() && v > 0.0 {
        v
    } else {
        0.0
    }
}

pub fn parse(spice: &str) -> Result<Cell, String> {
    if spice.len() > MAX_BYTES || spice.lines().count() > MAX_LINES {
        return Err("網表太大".into());
    }
    // 「+」開頭是上一行的續行
    let mut lines: Vec<String> = vec![];
    for line in spice.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('*') {
            continue;
        }
        match line.strip_prefix('+') {
            Some(more) => {
                let last = lines.last_mut().ok_or("網表開頭就是續行")?;
                last.push(' ');
                last.push_str(more);
            }
            None => lines.push(line.to_owned()),
        }
    }
    let mut cell = Cell::default();
    let mut ended = false;
    for line in &lines {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(&first) = words.first() else {
            continue;
        };
        if first == ".subckt" && words.len() > 2 && cell.name.is_empty() {
            cell.name = words[1].into();
            cell.ports = words[2..].iter().map(|s| (*s).to_owned()).collect();
        } else if first == ".ends" && !cell.name.is_empty() {
            ended = true;
            break;
        } else if first.starts_with('X') && !cell.name.is_empty() {
            // X 名 端… 型號 參數…；型號是第一個 key=value 前面那個
            let at = words
                .iter()
                .position(|w| w.contains('='))
                .unwrap_or(words.len());
            if words.last().is_some_and(|w| w.starts_with("sky130_fd_sc_")) {
                return Err("這個元件是用別的標準元件組起來的，看那幾個元件的圖".into());
            }
            if at < 4 {
                return Err(format!("看不懂這行：{}", short(first)));
            }
            let (nets, model) = (&words[1..at - 1], words[at - 1]);
            if model.starts_with("sky130_fd_sc_") {
                return Err("這個元件是用別的標準元件組起來的，看那幾個元件的圖".into());
            }
            let get = |k: &str| {
                (words[at..].iter())
                    .find_map(|w| w.strip_prefix(k))
                    .map_or(0.0, microns)
            };
            let kind = if model.starts_with("sky130_fd_pr__pfet") {
                Kind::Pmos
            } else if model.starts_with("sky130_fd_pr__nfet") {
                Kind::Nmos
            } else if model.starts_with("sky130_fd_pr__diode") {
                Kind::Diode
            } else if model == "short" {
                Kind::Res
            } else {
                return Err("這個元件裡有電晶體、二極體、短接以外的零件，畫不出來".into());
            };
            let (ends, gate) = match (kind, nets) {
                (Kind::Pmos | Kind::Nmos, [d, g, s, _]) => ([*d, *s], Some(*g)),
                // 二極體那行是「端 端 型號」
                (Kind::Diode, [a, b]) => ([*b, *a], None),
                // 短接那行第三個是基板
                (Kind::Res, [a, b] | [a, b, _]) => ([*a, *b], None),
                _ => return Err(format!("看不懂這行：{}", short(first))),
            };
            if !ends.iter().chain(gate.iter()).all(|n| plain(n)) {
                return Err("網路名有怪字".into());
            }
            cell.devices.push(Device {
                name: first.replacen('X', "M", 1),
                kind,
                ends: ends.map(str::to_owned),
                gate: gate.map(str::to_owned),
                w: get("w="),
                l: get("l="),
                m: 1,
            });
        } else {
            return Err(format!("看不懂這行：{}", short(first)));
        }
    }
    if cell.name.is_empty() || !cell.ports.iter().all(|p| plain(p)) {
        return Err("不是 .subckt 網表".into());
    }
    if !ended {
        return Err("網表沒有 .ends，可能不完整".into());
    }
    merge(&mut cell.devices);
    Ok(cell)
}

/// 型、閘、兩端、W、L
type Same = (Kind, Option<String>, [String; 2], u64, u64);

/// 同閘、同兩端、同型、W 和 L 都一樣的並聯併成一顆（大推力的元件是同一顆重複十幾次）
fn merge(devices: &mut Vec<Device>) {
    let mut at: HashMap<Same, usize> = HashMap::new();
    let mut out: Vec<Device> = vec![];
    for d in devices.drain(..) {
        let mut ends = d.ends.clone();
        ends.sort();
        let key = (d.kind, d.gate.clone(), ends, d.w.to_bits(), d.l.to_bits());
        match at.get(&key) {
            Some(&i) => out[i].m += 1,
            None => {
                at.insert(key, out.len());
                out.push(d);
            }
        }
    }
    *devices = out;
}

fn power(n: &str) -> bool {
    matches!(n, "VPWR" | "LOWLVPWR" | "KAPWR" | "VPWRIN")
}

fn ground(n: &str) -> bool {
    // VNB 是基板，只有二極體那種會當端點接
    matches!(n, "VGND" | "VNB")
}

fn rail(n: &str) -> bool {
    power(n) || ground(n)
}

/// 串聯的一串同型電晶體，`top` 到 `bottom`
struct Chain {
    devs: Vec<usize>,
    /// devs[i] 上面那端的網路；多一個是最下面
    nets: Vec<String>,
}

impl Chain {
    fn top(&self) -> &str {
        &self.nets[0]
    }
    fn bottom(&self) -> &str {
        &self.nets[self.devs.len()]
    }
    fn flip(&mut self) {
        self.devs.reverse();
        self.nets.reverse();
    }
}

/// 中間節點（只接兩顆同型、別處沒用到）把電晶體串成一串
fn chains(cell: &Cell) -> Vec<Chain> {
    let d = &cell.devices;
    let mut touch: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, x) in d.iter().enumerate() {
        for e in &x.ends {
            touch.entry(e).or_default().push(i);
        }
    }
    let gates: HashSet<&str> = d.iter().filter_map(|x| x.gate.as_deref()).collect();
    let inner = |n: &str| {
        !rail(n)
            && !gates.contains(n)
            && !cell.ports.iter().any(|p| p == n)
            && matches!(touch.get(n).map(Vec::as_slice), Some([a, b]) if a != b && d[*a].kind == d[*b].kind)
    };
    let mut used = vec![false; d.len()];
    let mut out = vec![];
    for i in 0..d.len() {
        if std::mem::replace(&mut used[i], true) {
            continue;
        }
        let mut c = Chain {
            devs: vec![i],
            nets: d[i].ends.to_vec(),
        };
        // 兩頭各往外接
        for _ in 0..2 {
            loop {
                let end = c.bottom().to_owned();
                if !inner(&end) {
                    break;
                }
                let Some(&next) = touch[end.as_str()].iter().find(|&&k| !used[k]) else {
                    break;
                };
                used[next] = true;
                let other = usize::from(d[next].ends[0] == end);
                c.devs.push(next);
                c.nets.push(d[next].ends[other].clone());
            }
            c.flip();
        }
        out.push(c);
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Level {
    Top,
    /// PMOS 那邊的中間節點，離電源幾顆
    Up(i64),
    Mid,
    /// NMOS 那邊的中間節點，離地幾顆
    Down(i64),
    Bottom,
}

/// 每個網路排在哪一層
fn levels(cell: &Cell, chains: &[Chain]) -> HashMap<String, Level> {
    let mut kinds: BTreeMap<&str, BTreeSet<Kind>> = BTreeMap::new();
    for c in chains {
        for end in [c.top(), c.bottom()] {
            (kinds.entry(end).or_default()).insert(cell.devices[c.devs[0]].kind);
        }
    }
    let gates: HashSet<&str> = (cell.devices.iter())
        .filter_map(|x| x.gate.as_deref())
        .collect();
    let mut out = HashMap::new();
    for (&n, k) in &kinds {
        let shown = gates.contains(n) || cell.ports.iter().any(|p| p == n);
        let level = if power(n) {
            Level::Top
        } else if ground(n) {
            Level::Bottom
        } else if shown || (k.contains(&Kind::Pmos) && k.contains(&Kind::Nmos)) {
            Level::Mid
        } else if k.contains(&Kind::Pmos) {
            Level::Up(i64::MAX)
        } else if k.contains(&Kind::Nmos) {
            Level::Down(i64::MAX)
        } else {
            Level::Mid
        };
        out.insert(n.to_owned(), level);
    }
    // 中間節點離電源（地）幾顆：從軌往外鬆弛
    for _ in 0..chains.len() {
        for c in chains {
            for (a, b) in [(c.top(), c.bottom()), (c.bottom(), c.top())] {
                let len = c.devs.len() as i64;
                let next = match (out[a], out[b]) {
                    (Level::Top, Level::Up(d)) if len < d => Level::Up(len),
                    (Level::Up(u), Level::Up(d)) if u < i64::MAX && u + len < d => {
                        Level::Up(u + len)
                    }
                    (Level::Bottom, Level::Down(d)) if len < d => Level::Down(len),
                    (Level::Down(u), Level::Down(d)) if u < i64::MAX && u + len < d => {
                        Level::Down(u + len)
                    }
                    _ => continue,
                };
                out.insert(b.to_owned(), next);
            }
        }
    }
    for l in out.values_mut() {
        match l {
            Level::Up(d) | Level::Down(d) if *d == i64::MAX => *d = 1,
            _ => {}
        }
    }
    // 橫接的兩端（傳輸閘、傳輸電晶體）都放中間那一層：那裡每個節點有自己的欄，直線不會疊在一起
    for _ in 0..chains.len() {
        let mut moved = false;
        for c in chains {
            let (a, b) = (c.top(), c.bottom());
            if a != b && !rail(a) && !rail(b) && out[a] == out[b] && out[a] != Level::Mid {
                out.insert(a.to_owned(), Level::Mid);
                out.insert(b.to_owned(), Level::Mid);
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    out
}

/// 上到下的次序
fn order(l: Level) -> (u8, i64) {
    match l {
        Level::Top => (0, 0),
        Level::Up(d) => (1, d),
        Level::Mid => (2, 0),
        Level::Down(d) => (3, -d),
        Level::Bottom => (4, 0),
    }
}

type Drivers<'a> = BTreeMap<&'a str, BTreeSet<&'a str>>;

/// 每個節點被哪些閘控制：一整串上的閘都算（不只緊鄰節點那顆）
fn drivers<'a>(cell: &'a Cell, chains: &'a [Chain]) -> Drivers<'a> {
    let mut out = Drivers::new();
    for c in chains {
        for end in [c.top(), c.bottom()].into_iter().filter(|n| !rail(n)) {
            (out.entry(end).or_default()).extend(
                (c.devs.iter())
                    .filter_map(|&d| cell.devices[d].gate.as_deref())
                    .filter(|g| !rail(g)),
            );
        }
    }
    out
}

/// 訊號走了幾級：輸入是 0，節點是控制它的閘裡最深的加一（回授的環不算）
fn ranks<'a>(drivers: &Drivers<'a>) -> HashMap<&'a str, usize> {
    fn walk<'a>(
        n: &'a str,
        drivers: &Drivers<'a>,
        done: &mut HashMap<&'a str, usize>,
        path: &mut HashSet<&'a str>,
    ) -> usize {
        if let Some(&r) = done.get(n) {
            return r;
        }
        let Some(from) = drivers.get(n) else { return 0 };
        if !path.insert(n) {
            return 0;
        }
        let r = 1
            + (from.iter())
                .map(|g| walk(g, drivers, done, path))
                .max()
                .unwrap_or(0);
        path.remove(n);
        done.insert(n, r);
        r
    }
    let mut done = HashMap::new();
    for n in drivers.keys() {
        walk(n, drivers, &mut done, &mut HashSet::new());
    }
    done
}

/// `gate` 是不是又回頭受 `nodes` 裡某個節點控制（回授）
fn feeds_back(drivers: &Drivers, gate: &str, nodes: &[String]) -> bool {
    let (mut todo, mut seen) = (vec![gate], HashSet::new());
    while let Some(n) = todo.pop() {
        for &g in drivers.get(n).into_iter().flatten() {
            if nodes.iter().any(|m| m == g) {
                return true;
            }
            if seen.insert(g) {
                todo.push(g);
            }
        }
    }
    nodes.iter().any(|m| m == gate) && seen.contains(gate)
}

/// 一坨源汲相通的：它的節點由左到右排好、哪幾串是直的、哪幾串橫的
struct Block {
    nodes: Vec<String>,
    vertical: Vec<usize>,
    across: Vec<usize>,
    rank: usize,
}

fn blocks(
    chains: &[Chain],
    level: &HashMap<String, Level>,
    rank: &HashMap<&str, usize>,
) -> Vec<Block> {
    let mut group: Vec<usize> = (0..chains.len()).collect();
    fn root(g: &mut [usize], mut i: usize) -> usize {
        while g[i] != i {
            g[i] = g[g[i]];
            i = g[i];
        }
        i
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for (i, c) in chains.iter().enumerate() {
        for n in [c.top(), c.bottom()].into_iter().filter(|n| !rail(n)) {
            match seen.get(n) {
                Some(&k) => {
                    let (a, b) = (root(&mut group, i), root(&mut group, k));
                    group[a] = b;
                }
                None => {
                    seen.insert(n, i);
                }
            }
        }
    }
    let mut by: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..chains.len() {
        by.entry(root(&mut group, i)).or_default().push(i);
    }
    let r = |n: &str| rank.get(n).copied().unwrap_or(0);
    let mut out: Vec<Block> = by
        .into_values()
        .map(|list| {
            let (across, vertical): (Vec<usize>, Vec<usize>) = list.iter().partition(|&&i| {
                let c = &chains[i];
                c.top() != c.bottom() && order(level[c.top()]) == order(level[c.bottom()])
            });
            let mut nodes: Vec<String> = (list.iter())
                .flat_map(|&i| [chains[i].top(), chains[i].bottom()])
                .filter(|n| level[*n] == Level::Mid)
                .map(str::to_owned)
                .collect();
            // 淺的在左；輸出埠排最右由 rank 決定
            nodes.sort_by(|a, b| r(a).cmp(&r(b)).then_with(|| a.cmp(b)));
            nodes.dedup();
            let rank = nodes.iter().map(|n| r(n)).max().unwrap_or(0);
            Block {
                nodes,
                vertical,
                across,
                rank,
            }
        })
        .collect();
    out.sort_by_key(|b| b.rank);
    out
}

/// 一坨裡每一串直的放第幾欄、橫的放第幾欄第幾條
struct Placed {
    block: usize,
    width: usize,
    /// (chains 的索引, 欄)
    vertical: Vec<(usize, usize)>,
    across: Vec<(usize, usize, usize)>,
}

fn place(
    k: usize,
    b: &Block,
    chains: &[Chain],
    level: &HashMap<String, Level>,
    kind_of: &[Kind],
) -> Placed {
    let mut out = Placed {
        block: k,
        width: 0,
        vertical: vec![],
        across: vec![],
    };
    let mut todo: BTreeSet<usize> = b.vertical.iter().copied().collect();
    // 往電源（up）或往地長出去的串，一欄一串；接到中間節點的先把它上面的排完
    #[allow(clippy::too_many_arguments)]
    fn grow(
        node: &str,
        up: bool,
        col: &mut usize,
        todo: &mut BTreeSet<usize>,
        chains: &[Chain],
        level: &HashMap<String, Level>,
        seen: &mut HashSet<String>,
        out: &mut Vec<(usize, usize)>,
    ) {
        let mine: Vec<usize> = todo
            .iter()
            .copied()
            .filter(|&i| {
                let c = &chains[i];
                let (near, far) = if up {
                    (c.bottom(), c.top())
                } else {
                    (c.top(), c.bottom())
                };
                near == node && (order(level[far]) < order(level[near])) == up
            })
            .collect();
        for i in mine {
            if !todo.remove(&i) {
                continue;
            }
            let far = if up {
                chains[i].top()
            } else {
                chains[i].bottom()
            };
            out.push((i, *col));
            let start = *col;
            if !rail(far) && level[far] != Level::Mid && seen.insert(far.to_owned()) {
                grow(far, up, col, todo, chains, level, seen, out);
            }
            if *col == start {
                *col += 1;
            }
        }
    }
    let mut seen = HashSet::new();
    let mut col = 0;
    for node in &b.nodes {
        // 這個節點左邊先放接進來的橫串
        let here: Vec<usize> = (b.across.iter().copied())
            .filter(|&i| {
                let c = &chains[i];
                let at = |n: &str| b.nodes.iter().position(|m| m == n);
                let me = at(node);
                at(c.top()).max(at(c.bottom())) == me && me.is_some()
            })
            .collect();
        // 同一對節點的（傳輸閘的 P 和 N）疊在同一欄
        let mut pairs: Vec<([&str; 2], usize)> = vec![];
        for i in here {
            let c = &chains[i];
            let mut ends = [c.top(), c.bottom()];
            ends.sort();
            let slot = match pairs.iter().find(|p| p.0 == ends) {
                Some(p) => p.1,
                None => {
                    pairs.push((ends, col));
                    col += c.devs.len();
                    col - c.devs.len()
                }
            };
            out.across.push((i, slot, 0));
        }
        let (mut a, mut z) = (col, col);
        grow(
            node,
            true,
            &mut a,
            &mut todo,
            chains,
            level,
            &mut seen,
            &mut out.vertical,
        );
        grow(
            node,
            false,
            &mut z,
            &mut todo,
            chains,
            level,
            &mut seen,
            &mut out.vertical,
        );
        col = a.max(z).max(col + 1);
    }
    // 剩下的：兩頭都在軌上的（decap）、中間節點彼此橫接的
    for i in todo {
        out.vertical.push((i, col));
        col += 1;
    }
    let placed: HashSet<usize> = out.across.iter().map(|a| a.0).collect();
    for &i in b.across.iter().filter(|i| !placed.contains(i)) {
        out.across.push((i, col, 0));
        col += chains[i].devs.len();
    }
    // 橫串各走自己那一條；同一欄的 PMOS 在上（閘朝上）、NMOS 在下（閘朝下），兩個閘的名字才不擠在中間
    out.across.sort_by_key(|&(i, col, _)| {
        let first = chains[i].devs.first().copied();
        (col, first.map(|d| kind_of[d]), first)
    });
    for (lane, a) in out.across.iter_mut().enumerate() {
        a.2 = lane;
    }
    out.width = col.max(1);
    out
}

struct Pen<'a> {
    cell: &'a Cell,
    out: String,
    labels: usize,
    /// 圖上寫的網路名：埠照原名，內部的照出現順序叫 n1、n2
    names: HashMap<String, String>,
    inner: usize,
}

impl Pen<'_> {
    fn name(&mut self, net: &str) -> String {
        if let Some(n) = self.names.get(net) {
            return n.clone();
        }
        let n = if self.cell.ports.iter().any(|p| p == net) || rail(net) {
            net.to_owned()
        } else {
            // 跳過被埠用掉的名字
            loop {
                self.inner += 1;
                let n = format!("n{}", self.inner);
                if !self.cell.ports.contains(&n) {
                    break n;
                }
            }
        };
        self.names.insert(net.to_owned(), n.clone());
        n
    }

    fn wire(&mut self, a: (i64, i64), b: (i64, i64), net: &str) {
        if a != b {
            let n = self.name(net);
            let _ = writeln!(self.out, "N {} {} {} {} {{lab={n}}}", a.0, a.1, b.0, b.1);
        }
    }

    /// `sym` 是 `lab`、`over` 或 `under`（[`symbol`]）
    fn label(&mut self, sym: &str, at: (i64, i64), rot: u8, flip: u8, net: &str) {
        let n = self.name(net);
        self.labels += 1;
        let _ = writeln!(
            self.out,
            "C {{{sym}}} {} {} {rot} {flip} {{name=l{} lab={n}}}",
            at.0, at.1, self.labels
        );
    }

    fn tie(&mut self, at: (i64, i64), net: &str) {
        let n = self.name(net);
        self.labels += 1;
        let _ = writeln!(
            self.out,
            "C {{tie}} {} {} 0 0 {{name=l{} lab={n}}}",
            at.0, at.1, self.labels
        );
    }

    fn text(&mut self, s: &str, at: (i64, i64), size: f64) {
        let _ = writeln!(
            self.out,
            "T {{{s}}} {} {} 0 0 {size} {size} {{}}",
            at.0, at.1
        );
    }

    /// 一顆元件；(x, y) 是中心，rot 0 是直的
    fn device(&mut self, i: usize, x: i64, y: i64, rot: u8, flip: u8) {
        let d = &self.cell.devices[i];
        // W、L 讀不懂就不寫數字
        let wl = if d.w > 0.0 && d.l > 0.0 {
            format!("{}/{}", d.w, d.l)
        } else {
            String::new()
        };
        let (sym, size) = match d.kind {
            Kind::Pmos => ("pfet", wl),
            Kind::Nmos => ("nfet", wl),
            Kind::Res => ("res", "短接".to_owned()),
            Kind::Diode => ("diode", String::new()),
        };
        let size = if d.m > 1 {
            format!("{size} ×{}", d.m)
        } else {
            size
        };
        let _ = writeln!(
            self.out,
            "C {{{sym}}} {x} {y} {rot} {flip} {{name={} W={}u L={}u m={}}}",
            d.name, d.w, d.l, d.m
        );
        let (name, d_m) = (d.name.clone(), d.m);
        if rot == 0 {
            self.text(&name, (x + 8, y - 20), 0.24);
            self.text(&size, (x + 8, y + 1), 0.2);
        } else {
            let y = if flip == 0 && rot == 1 { y + 7 } else { y - 24 };
            // 橫的兩邊有直線，只寫名字（尺寸點元件看）
            let many = if d_m > 1 {
                format!(" ×{d_m}")
            } else {
                String::new()
            };
            self.text(&format!("{name}{many}"), (x - 16, y), 0.2);
        }
    }
}

/// `.spice` → xschem 格式的圖。符號名只有 `nfet`、`pfet`、`res`、`diode`、`lab`、`over`、`under`、`tie`（[`symbol`]）
pub fn sch(spice: &str) -> Result<String, String> {
    Ok(named(spice)?.0)
}

/// 同 [`sch`]，另外給網表的網路名 → 圖上寫的名字
pub fn named(spice: &str) -> Result<(String, HashMap<String, String>), String> {
    let cell = parse(spice)?;
    let mut pen = Pen {
        cell: &cell,
        out: "v {xschem version=3.4.5 file_version=1.2}\n".into(),
        labels: 0,
        names: HashMap::new(),
        inner: 0,
    };
    if cell.devices.is_empty() {
        return Err("這個元件裡沒有電晶體（只是填空位、接井電位）".into());
    }
    let mut chains = chains(&cell);
    let level = levels(&cell, &chains);
    // 每一串都照「上面那端在上」放好
    for c in &mut chains {
        if order(level[c.top()]) > order(level[c.bottom()]) {
            c.flip();
        }
    }
    let drivers = drivers(&cell, &chains);
    let rank = ranks(&drivers);
    let blocks = blocks(&chains, &level, &rank);
    let kinds: Vec<Kind> = cell.devices.iter().map(|d| d.kind).collect();
    let placed: Vec<Placed> = (blocks.iter().enumerate())
        .map(|(k, b)| place(k, b, &chains, &level, &kinds))
        .collect();
    // 分排
    let mut rows: Vec<Vec<&Placed>> = vec![vec![]];
    let mut used = 0;
    for p in &placed {
        if used + p.width > WRAP && used > 0 {
            rows.push(vec![]);
            used = 0;
        }
        used += p.width;
        rows.last_mut().expect("至少一排").push(p);
    }
    let mut top = 0;
    for row in rows {
        // 這一排上半、下半各要幾顆高，橫的幾條
        let (mut up, mut down, mut lanes) = (1, 1, 0);
        for p in &row {
            for &(i, _) in &p.vertical {
                let c = &chains[i];
                let len = c.devs.len() as i64;
                let depth = |n: &str| match level[n] {
                    Level::Up(d) | Level::Down(d) => d,
                    _ => 0,
                };
                match cell.devices[c.devs[0]].kind {
                    Kind::Nmos => down = down.max(depth(c.bottom()) + len),
                    _ => up = up.max(depth(c.top()) + len),
                }
            }
            lanes = lanes.max(p.across.len() as i64);
        }
        let mid = top + up * LV + 30;
        // 有橫串的那一坨，節點的橫線會跨過別的節點：一個節點一個高度
        let step = |p: &Placed| {
            if p.across.is_empty() {
                0
            } else {
                blocks[p.block].nodes.len().saturating_sub(1) as i64
            }
        };
        let stack = row.iter().map(|p| step(p)).max().unwrap_or(0) * NODE_STEP;
        let below = mid + stack + lanes * LANE + 30;
        let bottom = below + down * LV + 20;
        // 第二種電源（不同電壓）的軌畫在 VPWR 上面一條
        let extra = |n: &str| power(n) && n != "VPWR";
        let y_of = |l: Level| match l {
            Level::Top => top,
            Level::Up(d) => top + d * LV + 10,
            Level::Mid => mid,
            Level::Down(d) => bottom - d * LV - 10,
            Level::Bottom => bottom,
        };
        let cols: usize = row.iter().map(|p| p.width).sum::<usize>() + row.len() - 1;
        // 第一欄左邊留位置給閘極的名字
        let width = cols as i64 * COL + 40;
        let mut left = 0;
        let mut rails: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
        for p in row {
            let x_of = |col: usize| left + col as i64 * COL + COL / 2 + 60;
            let node_off = |net: &str| {
                if p.across.is_empty() {
                    return 0;
                }
                (blocks[p.block].nodes.iter().position(|m| m == net))
                    .map_or(0, |k| k as i64 * NODE_STEP)
            };
            // 每個網路接到哪幾個 x
            let mut bus: BTreeMap<&str, BTreeSet<i64>> = BTreeMap::new();
            let mut gates: Vec<(usize, i64, i64, u8)> = vec![];
            for &(i, col) in &p.vertical {
                let c = &chains[i];
                let x = x_of(col);
                let n = c.devs.len() as i64;
                let y_net = |n: &str| {
                    if extra(n) {
                        top - 25
                    } else {
                        y_of(level[n]) + node_off(n)
                    }
                };
                let (a, z) = (y_net(c.top()), y_net(c.bottom()));
                // 兩頭同一條軌（decap）：掛在軌下面，下端繞回去
                let looped = c.top() == c.bottom();
                let nmos = cell.devices[c.devs[0]].kind == Kind::Nmos;
                // PMOS 靠下端（輸出）疊、NMOS 靠上端疊
                let start = if looped && ground(c.top()) {
                    a - n * LV - 10
                } else if looped {
                    a + 10
                } else if nmos {
                    if level[c.top()] == Level::Mid {
                        below
                    } else {
                        a + 10
                    }
                } else {
                    z - 10 - n * LV
                };
                for (k, &d) in c.devs.iter().enumerate() {
                    let y = start + k as i64 * LV + LV / 2;
                    pen.device(d, x, y, 0, 0);
                    gates.push((d, x - 20, y, 0));
                    if k > 0 {
                        pen.wire((x, y - LV + 30), (x, y - 30), &c.nets[k]);
                    }
                }
                let (head, tail) = (start + 10, start + n * LV - 10);
                if looped {
                    let back = x + 85;
                    let far = if ground(c.top()) { head } else { tail };
                    pen.wire((x, far), (back, far), c.top());
                    pen.wire((back, far), (back, a), c.top());
                    let near = if ground(c.top()) { tail } else { head };
                    pen.wire((x, near), (x, a), c.top());
                    bus.entry(c.top()).or_default().extend([x, back]);
                } else {
                    pen.wire((x, a), (x, head), c.top());
                    pen.wire((x, tail), (x, z), c.bottom());
                    bus.entry(c.top()).or_default().insert(x);
                    bus.entry(c.bottom()).or_default().insert(x);
                }
            }
            // 橫的：傳輸閘、傳輸電晶體
            let mut pairs: BTreeMap<usize, BTreeSet<Kind>> = BTreeMap::new();
            for &(i, col, lane) in &p.across {
                let c = &chains[i];
                let at = |net: &str| {
                    blocks[p.block]
                        .nodes
                        .iter()
                        .position(|m| m == net)
                        .unwrap_or(0)
                };
                // 左邊那端是排在前面的節點
                let (from, to, devs) = if at(c.top()) <= at(c.bottom()) {
                    (c.top(), c.bottom(), c.devs.clone())
                } else {
                    (c.bottom(), c.top(), c.devs.iter().rev().copied().collect())
                };
                // 橫串都走中間那一帶，一串一條，不跟節點的橫線疊在一起
                let y = mid + stack + lane as i64 * LANE + LANE / 2 + 10;
                let n = devs.len();
                for (k, &d) in devs.iter().enumerate() {
                    let x = x_of(col + k);
                    let pmos = cell.devices[d].kind == Kind::Pmos;
                    // rot 1：d 在右、s 在左、閘在上；NMOS 翻一次讓閘在下
                    let (rot, flip) = if pmos { (1, 0) } else { (3, 0) };
                    pen.device(d, x, y, rot, flip);
                    let gy = if pmos { y - 20 } else { y + 20 };
                    gates.push((d, x, gy, rot));
                    pairs.entry(col).or_default().insert(cell.devices[d].kind);
                    if k + 1 < n {
                        let net = common(&cell.devices[d], &cell.devices[devs[k + 1]]);
                        pen.wire((x + 30, y), (x + COL - 30, y), &net);
                    }
                }
                // 兩端各走到自己節點最近的那一欄，再上下接到節點那一層
                let (x0, x1) = (x_of(col) - 30, x_of(col + n - 1) + 30);
                // 只往外找（左端往左、右端往右），不然兩端的線在同一條上疊在一起
                let near = |net: &str, at: i64, out: i64, bus: &BTreeMap<&str, BTreeSet<i64>>| {
                    (bus.get(net).into_iter().flatten().copied())
                        .filter(|x| (x - at) * out > 0)
                        .min_by_key(|x| (x - at).abs())
                };
                for (net, end, out) in [(from, x0, -20), (to, x1, 20)] {
                    let y0 = y_of(level[net]) + node_off(net);
                    let x = near(net, end, out, &bus).unwrap_or(end + out);
                    pen.wire((end, y), (x, y), net);
                    pen.wire((x, y), (x, y0), net);
                    bus.entry(net).or_default().insert(x);
                }
            }
            for (col, kinds) in pairs {
                if kinds.len() == 2 {
                    let lane = (p.across.iter().filter(|a| a.1 == col).map(|a| a.2))
                        .min()
                        .unwrap_or(0) as i64;
                    let y = mid + stack + (lane + 1) * LANE + 2;
                    pen.text("傳輸閘", (x_of(col) - 20, y), 0.24);
                }
            }
            for (d, x, y, rot) in gates {
                let Some(net) = cell.devices[d].gate.clone() else {
                    continue;
                };
                // 直的：字在左邊；橫的：往閘的那一側
                let sym = match rot {
                    0 => "lab",
                    1 => "over",
                    _ => "under",
                };
                pen.label(sym, (x, y), 0, 0, &net);
                if rot == 0 && feeds_back(&drivers, &net, &blocks[p.block].nodes) {
                    pen.text("回授", (x - 34, y + 13), 0.2);
                }
            }
            // 每個網路一條橫線
            for (net, xs) in &bus {
                if rail(net) {
                    rails.entry(net).or_default().extend(xs);
                    continue;
                }
                let y = y_of(level[*net]) + node_off(net);
                let xs: Vec<i64> = xs.iter().copied().collect();
                let (a, mut z) = (xs[0], xs[xs.len() - 1]);
                // 節點：往右拉一小段寫名字
                if level[*net] == Level::Mid {
                    z += 35;
                    pen.label("lab", (z, y), 0, 1, net);
                }
                let mut at = a;
                // 一段一段畫，每個接點都是端點，才算接上
                for &x in xs.iter().skip(1).chain(Some(&z)) {
                    pen.wire((at, y), (x, y), net);
                    at = x;
                }
            }
            left += (p.width as i64 + 1) * COL;
        }
        for (net, mut xs) in rails {
            let y = if ground(net) {
                bottom
            } else if extra(net) {
                top - 25
            } else {
                top
            };
            xs.extend([-20, width]);
            xs.sort_unstable();
            xs.dedup();
            for w in xs.windows(2) {
                pen.wire((w[0], y), (w[1], y), net);
            }
            // 名字寫在軌的上面，不掛在左邊（圖窄的時候會被切掉）
            let _ = writeln!(
                pen.out,
                "T {{{net}}} -20 {} 0 0 0.3 0.3 {{layer={TAG_LAYER}}}",
                y - 20
            );
            // 分幾排時，看不見的標籤讓各排的軌算同一條
            pen.tie((-20, y), net);
        }
        top = bottom + 110;
    }
    Ok((pen.out, pen.names))
}

fn common(a: &Device, b: &Device) -> String {
    (a.ends.iter().find(|e| b.ends.contains(e)))
        .cloned()
        .unwrap_or_default()
}

/// [`sch`] 用到的符號（`tie` 是看不見的同名接點）
pub fn symbol(name: &str) -> Option<String> {
    let s = match name {
        "nfet" => NFET,
        "pfet" => PFET,
        "res" => RES,
        "diode" => DIODE,
        "lab" => LAB,
        "over" => OVER,
        "under" => UNDER,
        "tie" => TIE,
        _ => return None,
    };
    Some(s.to_owned())
}

/// 圖上的網路跟網表一不一樣：沒有短路、斷開、接錯
fn matches_netlist(v: &SchView, cell: &Cell, names: &HashMap<String, String>) -> bool {
    let mut on: HashMap<(usize, usize), usize> = HashMap::new();
    // 兩條不同的網路不能寫成同一個名字
    if names.values().collect::<HashSet<_>>().len() != names.len() {
        return false;
    }
    let mut seen = HashSet::new();
    for (k, net) in v.nets.iter().enumerate() {
        let labels: BTreeSet<&str> = (net.pins.iter())
            .filter_map(|p| v.instances[p.0].label.as_deref())
            .collect();
        let split = net.name.as_deref().is_some_and(|n| !seen.insert(n));
        if labels.len() > 1 || split {
            return false;
        }
        on.extend(net.pins.iter().map(|p| (*p, k)));
    }
    let at: HashMap<&str, usize> = (v.instances.iter().enumerate())
        .map(|(i, x)| (x.name.as_str(), i))
        .collect();
    cell.devices.iter().all(|d| {
        let Some(&i) = at.get(d.name.as_str()) else {
            return false;
        };
        let pin = |name: &str| {
            let k = v.instances[i].pins.iter().position(|p| p.name == name)?;
            v.nets[*on.get(&(i, k))?].name.as_deref()
        };
        let want = |n: &str| names.get(n).map(String::as_str);
        let (a, b) = (want(&d.ends[0]), want(&d.ends[1]));
        let ends = (pin("d"), pin("s"));
        (ends == (a, b) || ends == (b, a)) && d.gate.as_deref().is_none_or(|g| pin("g") == want(g))
    })
}

/// 讀好可以直接畫的圖。畫完核對接線，對不上寧可不給
pub fn view(spice: &str) -> Result<SchView, String> {
    let cell = parse(spice)?;
    let (text, names) = named(spice)?;
    let v = SchView::parse(&text, symbol)?;
    if !matches_netlist(&v, &cell, &names) {
        return Err("這個元件的電晶體圖排不出來，先看閘級的圖".into());
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 網表：google/skywater-pdk-libs-sky130_fd_sc_hd（Apache-2.0）
    const INV: &str = ".subckt sky130_fd_sc_hd__inv_1 A VGND VNB VPB VPWR Y
X0 VGND A Y VNB sky130_fd_pr__nfet_01v8 w=650000u l=150000u
X1 VPWR A Y VPB sky130_fd_pr__pfet_01v8_hvt w=1e+06u l=150000u
.ends";
    const DFBBN: &str = include_str!("../testdata/sky130_fd_sc_hd__dfbbn_1.spice");
    const XNOR3: &str = include_str!("../testdata/sky130_fd_sc_hd__xnor3_1.spice");

    // mutation：橫的電晶體的閘名放回原來的位置 → 手機倍率下壓到接點、或被上一條線劃過去
    #[test]
    fn 手機倍率下閘名不壓接點也不壓線() {
        use crate::sch::{from_core, prims, Camera, SchColors, Shape, PIN_LAYER};
        use qt_chart::render::{Prim, TextAlign};
        let c = SchColors {
            bg: 0,
            fg: 1,
            muted: 2,
            wire: 3,
            symbol: 4,
            pin: 5,
            text: 6,
        };
        for spice in [DFBBN, XNOR3] {
            let v = view(spice).unwrap();
            let b = v.bounds.unwrap();
            let shapes: Vec<Shape> = v.shapes.into_iter().filter_map(from_core).collect();
            let s = 0.24;
            let cam = Camera {
                scale: s,
                ox: -b.x1 * s,
                oy: -b.y1 * s,
            };
            for p in prims(&shapes, &cam, 2000.0, 2000.0, &c, None) {
                let Prim::Text {
                    text,
                    x,
                    y,
                    font,
                    align,
                    ..
                } = p
                else {
                    continue;
                };
                // 電源名寫在軌上，不在這裡看
                if text.starts_with('V') {
                    continue;
                }
                let px: f64 = font
                    .split("px")
                    .next()
                    .unwrap()
                    .rsplit(' ')
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                // 字框：上緣在基線上 0.72 個字，每個字寬抓 0.56 個字
                let wide = 0.56 * px * text.len() as f64;
                let left = match align {
                    TextAlign::Left => x,
                    TextAlign::Right => x - wide,
                    _ => x - wide / 2.0,
                };
                let t = [left, y - px * 0.72, left + wide, y];
                let hit = |x1: f64, y1: f64, x2: f64, y2: f64| {
                    let (a, z) = (cam.pt(x1, y1), cam.pt(x2, y2));
                    t[0] < a.0.max(z.0) - 0.3
                        && a.0.min(z.0) < t[2] - 0.3
                        && t[1] < a.1.max(z.1) - 0.3
                        && a.1.min(z.1) < t[3] - 0.3
                };
                for shape in &shapes {
                    let bad = match *shape {
                        Shape::Rect {
                            layer: PIN_LAYER,
                            x1,
                            y1,
                            x2,
                            y2,
                            ..
                        } => hit(x1, y1, x2, y2),
                        Shape::Wire { x1, y1, x2, y2, .. } if y1 == y2 => {
                            hit(x1, y1 - 1.0, x2, y2 + 1.0)
                        }
                        _ => false,
                    };
                    assert!(!bad, "{text} 在 ({x:.1}, {y:.1}) 壓到 {shape:?}");
                }
            }
        }
    }

    // mutation：兩條線疊在一起、節點沒接上、源汲接錯 → view 回錯
    #[test]
    fn 畫出來的接線跟網表一樣() {
        for spice in [INV, DFBBN, XNOR3] {
            let v = view(spice).unwrap();
            let cell = parse(spice).unwrap();
            let drawn = cell.devices.len();
            let got = (v.instances.iter())
                .filter(|i| i.name.starts_with('M'))
                .count();
            assert_eq!(got, drawn, "{}", cell.name);
        }
        let text = sch(DFBBN).unwrap();
        assert!(text.contains("傳輸閘") && text.contains("回授"));
    }

    // 核對本身要抓得到：把一條線拿掉就不過
    #[test]
    fn 斷一條線就不給圖() {
        let cell = parse(INV).unwrap();
        let (text, names) = named(INV).unwrap();
        let at = text.lines().position(|l| l.ends_with("{lab=Y}")).unwrap();
        let cut: Vec<&str> = (text.lines().enumerate())
            .filter(|(i, _)| *i != at)
            .map(|l| l.1)
            .collect();
        let v = SchView::parse(&cut.join("\n"), symbol).unwrap();
        assert!(!matches_netlist(&v, &cell, &names));
    }

    // mutation：名字照一般字級、一打開整張放進去 → Fold 折起來那個寬度看不到任何接點名字
    #[test]
    fn 手機寬度一打開就看得到接點名字() {
        use crate::sch as ds;
        let v = view(DFBBN).unwrap();
        let shapes: Vec<_> = v.shapes.iter().cloned().filter_map(ds::from_core).collect();
        for (w, h) in [
            (460.0, 360.0),
            (840.0, 700.0),
            (1400.0, 900.0),
            (300.0, 200.0),
        ] {
            let c = ds::home(&shapes, v.bounds.unwrap(), w, h);
            let cam = ds::Camera {
                scale: c.scale,
                ox: c.ox,
                oy: c.oy,
            };
            let prims = ds::prims(&shapes, &cam, w, h, &crate::chip_theme::SCH, None);
            let words: Vec<&str> = (prims.iter())
                .filter_map(|p| match p {
                    qt_chart::render::Prim::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            // 放得下的寬度整張都在；更小的只看得到左上角那一塊
            let wants: &[&str] = if w >= 460.0 {
                &[
                    "VPWR", "VGND", "D", "CLK_N", "RESET_B", "SET_B", "Q", "Q_N", "n1",
                ]
            } else {
                &["VPWR", "RESET_B"]
            };
            for want in wants {
                assert!(words.contains(want), "{w}×{h} 少了 {want}");
            }
        }
    }

    #[test]
    fn 併聯併成一顆_壞的不收() {
        let two = ".subckt c A Y VGND VPWR
X0 VGND A Y VGND sky130_fd_pr__nfet_01v8 w=650000u l=150000u
X1 Y A VGND VGND sky130_fd_pr__nfet_01v8 w=650000u l=150000u
.ends";
        let c = parse(two).unwrap();
        assert_eq!((c.devices.len(), c.devices[0].m), (1, 2));
        assert_eq!((c.devices[0].w, c.devices[0].l), (0.65, 0.15));
        assert!(parse("X0 a b").is_err() && view("hello").is_err());
        assert!(parse(&"*\n".repeat(MAX_LINES + 1)).is_err());
        // 網路名會寫進 .sch，括號之類的不收
        assert!(parse(&two.replace("VGND A Y", "VGND A} Y")).is_err());
        let cells = ".subckt c LO VGND\nXa LO VGND sky130_fd_sc_hd__inv_2\n.ends";
        assert!(parse(cells).unwrap_err().contains("標準元件"));
        assert!(view(".subckt fill VGND VPWR\n.ends")
            .unwrap_err()
            .contains("沒有電晶體"));
    }

    // 審查抓到的：續行漏讀、看不懂的行默默略過
    #[test]
    fn 續行併回去_看不懂的行不給圖() {
        let cont = INV.replace("VPB VPWR Y", "VPB VPWR\n+ Y");
        assert!(parse(&cont).unwrap().ports.contains(&"Y".to_owned()));
        assert!(named(&cont).unwrap().1["Y"] == "Y");
        for extra in [
            "x2 Y A VGND VNB sky130_fd_pr__nfet_01v8 w=1 l=1",
            "M2 Y A VGND VNB sky130_fd_pr__nfet_01v8 w=1 l=1",
            "R2 Y VGND short",
            "X2 Y VGND sky130_fd_pr__cap_mim_m3_1 w=1 l=1",
            "X2 VGND A Y sky130_fd_pr__npn_05v5 w=1 l=1",
        ] {
            let bad = INV.replace(".ends", &format!("{extra}\n.ends"));
            assert!(view(&bad).is_err(), "{extra}");
        }
        // .ends 之後的不算；沒有 .ends 當成不完整
        let after = format!("{INV}\nX2 Y A VGND VNB sky130_fd_pr__nfet_01v8 w=1 l=1");
        assert_eq!(parse(&after).unwrap().devices.len(), 2);
        assert!(parse(&INV.replace(".ends", "")).is_err());
    }

    // 內部網路改名不能撞到叫 n1 的埠；L 不同不併
    #[test]
    fn 改名不撞埠_不同長度不併() {
        let spice = ".subckt c A B n1 VGND VPWR Y
X0 Y A foo VGND sky130_fd_pr__nfet_01v8 w=650000u l=150000u
X1 foo B VGND VGND sky130_fd_pr__nfet_01v8 w=650000u l=150000u
X2 Y n1 VPWR VPWR sky130_fd_pr__pfet_01v8_hvt w=1e+06u l=150000u
X3 Y n1 VPWR VPWR sky130_fd_pr__pfet_01v8_hvt w=1e+06u l=500000u
.ends";
        assert_eq!(parse(spice).unwrap().devices.len(), 4);
        let cell = parse(spice).unwrap();
        let (text, mut names) = named(spice).unwrap();
        assert_ne!(names["foo"], "n1");
        let v = SchView::parse(&text, symbol).unwrap();
        assert!(matches_netlist(&v, &cell, &names));
        names.insert("foo".into(), "n1".into());
        assert!(!matches_netlist(&v, &cell, &names));
    }
}
