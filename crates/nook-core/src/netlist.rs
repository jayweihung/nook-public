//! 晶片「4 電路圖」（#1121 #75）：Yosys `write_json` 的網表排成電路圖，產出跟 xschem 那邊一樣的 [`SchView`]，
//! 縮放、點線亮起、停著看名字直接沿用。分層排版：輸入在左、輸出在右；正反器往回接的線走圖下面。
//! 網表是後端跑出來的檔，照外來資料看：讀不懂回錯誤，不 panic；元件太多不畫。

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use serde_json::Value;

use crate::sch::{
    Bounds, Fill, Instance, Net, Pin, SchView, Shape, NAME_LAYER, PIN_LAYER, SYM_LAYER, TEXT_LAYER,
    WIRE_LAYER,
};

/// 網表檔上限（跟後端收的一樣）
pub const MAX_JSON: usize = 8 << 20;
/// 超過這麼多元件（含接腳方塊）不畫
pub const MAX_CELLS: usize = 200;
/// 所有接腳加起來的位元數上限
const MAX_BITS: usize = 50_000;
/// 接腳、接線、排版節點（元件加中間層佔位）的上限：超過就不畫，時間和記憶體才不會跟著檔案漲
const MAX_PINS: usize = 2_000;
const MAX_EDGES: usize = 800;
const MAX_NODES: usize = 2_000;
/// 名字最多幾個字（每段線都帶一份網路名字）
const MAX_NAME: usize = 60;
const TOO_MANY_WIRES: &str = "接線太多，畫出來看不清楚；看元件清單就好";

fn short(s: &str) -> String {
    match s.char_indices().nth(MAX_NAME) {
        Some((end, _)) => format!("{}…", &s[..end]),
        None => s.into(),
    }
}

/// 很長的名字留頭尾、中間省略：階層名前面常常一樣，差在後面
fn brief(s: &str) -> String {
    const HALF: usize = 20;
    let n = s.chars().count();
    if n <= HALF * 2 {
        return s.into();
    }
    let head: String = s.chars().take(HALF).collect();
    let tail: String = s.chars().skip(n - HALF).collect();
    format!("{head}…{tail}")
}

/// 元件在原始碼哪裡
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Src {
    /// 只有檔名，不帶路徑
    pub file: String,
    pub line: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Circuit {
    pub view: SchView,
    /// 跟 `view.instances` 一一對應；接腳、拼接這些沒有原始碼位置
    pub src: Vec<Option<Src>>,
    /// 跟 `view.instances` 一一對應：點了還能往哪去
    pub go: Vec<Option<Go>>,
}

/// 點一塊之後能去的地方
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Go {
    /// 子模組：[`Design::draw`] 這個名字
    Module(String),
    /// 畫面裡切斷的線：[`Design::cone`] 這個 key 繼續往回
    Back(String),
}

/// 一個模組
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    /// 給 [`Design`] 用的名字
    pub name: String,
    /// 給人看的名字
    pub title: String,
    /// 元件加接腳有幾塊；超過 [`MAX_CELLS`] 的整層畫不了，要挑一個點往回看
    pub items: usize,
    pub top: bool,
}

/// 可以往回看的起點：輸出埠、暫存器
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Point {
    pub label: String,
    pub key: String,
    pub register: bool,
}

/// 整份網表（`blocks.json` 或 `netlist.json`），讀一次，之後每一層、每一段從這裡畫
pub struct Design {
    mods: serde_json::Map<String, Value>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Bit {
    Net(u64),
    Const(char),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Look {
    In,
    Out,
    Mux,
    Ff,
    And,
    Or,
    Xor,
    Not,
    Op(&'static str),
    Join,
    Box,
    /// 跨好幾層的線在中間層佔的位置
    Dummy,
}

struct Node {
    look: Look,
    /// 給人看的名字（元件下面那行、下面資訊列）
    title: String,
    ty: String,
    /// (接腳名, 位元)
    ins: Vec<(String, Vec<Bit>)>,
    outs: Vec<(String, Vec<Bit>)>,
    /// 反相輸出（NAND、XNOR、NOT）
    bubble: bool,
    src: Option<Src>,
    go: Option<Go>,
    w: f64,
    h: f64,
    layer: usize,
    x: f64,
    y: f64,
}

impl Node {
    fn new(look: Look, title: &str, ty: &str) -> Node {
        Node {
            look,
            title: title.into(),
            ty: ty.into(),
            ins: vec![],
            outs: vec![],
            bubble: false,
            src: None,
            go: None,
            w: 0.0,
            h: 0.0,
            layer: 0,
            x: 0.0,
            y: 0.0,
        }
    }

    /// 接腳相對元件左上角的高度
    fn pin_y(&self, out: bool, i: usize) -> f64 {
        let n = if out { self.outs.len() } else { self.ins.len() };
        if self.look == Look::Dummy {
            return self.h / 2.0;
        }
        self.h / 2.0 + (i as f64 - (n.max(1) - 1) as f64 / 2.0) * PITCH
    }
}

/// 一條邊：`from` 的第 `out` 個輸出接到 `to` 的第 `inp` 個輸入
#[derive(Clone, Debug)]
struct Edge {
    from: usize,
    out: usize,
    to: usize,
    inp: usize,
    back: bool,
}

const PITCH: f64 = 24.0;
/// 同一層元件的上下間距（元件下面還有一行名字）
const GAP: f64 = 34.0;
const TRACK: f64 = 10.0;
/// 字大小：大寫字高 8 單位（倍率 1 時大約 11px 的字）
const TEXT: f64 = 0.2;

/// 估字寬（排版用）
fn text_w(s: &str) -> f64 {
    s.chars()
        .map(|c| if c.is_ascii() { 6.6 } else { 11.0 })
        .sum()
}

fn bits_of(v: &Value) -> Vec<Bit> {
    let Some(a) = v.as_array() else { return vec![] };
    a.iter()
        .take(MAX_BITS + 1)
        .map(|b| match b.as_u64() {
            Some(n) => Bit::Net(n),
            None => Bit::Const(b.as_str().and_then(|s| s.chars().next()).unwrap_or('x')),
        })
        .collect()
}

/// `$paramod\counter\WIDTH=8` 這種只留模組名
fn clean_type(ty: &str) -> String {
    let t = ty.strip_prefix("$paramod").unwrap_or(ty);
    let t = t.trim_start_matches(['$', '\\']);
    let t = match t.split_once('\\') {
        Some((head, rest)) if head.len() == 40 || head.starts_with('$') => rest,
        _ => t,
    };
    t.split('\\').next().unwrap_or(t).to_string()
}

fn classify(ty: &str) -> (Look, String, bool) {
    let t = |look, name: &str| (look, name.to_string(), false);
    let inv = |look, name: &str| (look, name.to_string(), true);
    // 只認 Yosys 內建的（$dff、$_DFF_P_、$adlatch…）；使用者的模組（含帶參數的 $paramod\…）照方塊畫
    if ty.starts_with('$') && !ty.contains('\\') {
        let low = ty.to_ascii_lowercase();
        if low.contains("latch") {
            return t(Look::Ff, "閂鎖器");
        }
        if low.contains("ff") {
            return t(Look::Ff, "正反器");
        }
    }
    match ty {
        "$mux" | "$pmux" => t(Look::Mux, "多工器"),
        "$and" => t(Look::And, "AND"),
        "$logic_and" => t(Look::And, "邏輯 AND"),
        "$reduce_and" => t(Look::And, "全部位元"),
        "$or" => t(Look::Or, "OR"),
        "$logic_or" => t(Look::Or, "邏輯 OR"),
        "$reduce_or" | "$reduce_bool" => t(Look::Or, "任一位元"),
        "$xor" => t(Look::Xor, "XOR"),
        "$reduce_xor" => t(Look::Xor, "奇偶位元"),
        "$xnor" => inv(Look::Xor, "XNOR"),
        "$reduce_xnor" => inv(Look::Xor, "偶數個 1"),
        "$not" => inv(Look::Not, "NOT"),
        "$logic_not" => inv(Look::Not, "是不是 0"),
        "$add" => t(Look::Op("+"), "加法"),
        "$sub" => t(Look::Op("−"), "減法"),
        "$mul" => t(Look::Op("×"), "乘法"),
        "$div" => t(Look::Op("÷"), "除法"),
        "$mod" => t(Look::Op("%"), "餘數"),
        "$neg" => t(Look::Op("−"), "取負"),
        "$eq" | "$eqx" => t(Look::Op("="), "相等"),
        "$ne" | "$nex" => t(Look::Op("≠"), "不相等"),
        "$lt" => t(Look::Op("<"), "小於"),
        "$le" => t(Look::Op("≤"), "小於等於"),
        "$gt" => t(Look::Op(">"), "大於"),
        "$ge" => t(Look::Op("≥"), "大於等於"),
        "$shl" | "$sshl" => t(Look::Op("≪"), "左移"),
        "$shr" | "$sshr" => t(Look::Op("≫"), "右移"),
        _ => t(Look::Box, &clean_type(ty)),
    }
}

/// `/work/lfsr.sv:22.13-22.15|/work/lfsr.sv:22.9-22.81` → 第一段的檔名和行
fn parse_src(s: &str) -> Option<Src> {
    let first = s.split('|').next()?;
    let (path, range) = first.rsplit_once(':')?;
    let line = range.split(['.', '-']).next()?.parse().ok()?;
    let file = path.rsplit(['/', '\\']).next()?.to_string();
    (!file.is_empty()).then(|| Src {
        file: short(&file),
        line,
    })
}

/// 圖上寫的腳名：二選一的多工器標 0、1（$pmux 的 B 是好幾組拼起來，照原名）
fn pin_name<'a>(ty: &str, name: &'a str) -> &'a str {
    match (ty, name) {
        ("$mux", "A") => "0",
        ("$mux", "B") => "1",
        _ => name,
    }
}

/// 常數照 Verilog 寫：1'b0、8'h1D；有 x、z 的整串寫二進位（太長就只寫 x）
fn constant(bits: &[Bit]) -> String {
    let n = bits.len();
    let chars: Vec<char> = bits
        .iter()
        .rev()
        .map(|b| match b {
            Bit::Const(c) => *c,
            Bit::Net(_) => '?',
        })
        .collect();
    if chars.iter().all(|c| matches!(c, '0' | '1')) && n > 4 {
        let mut hex = String::new();
        let pad = (4 - n % 4) % 4;
        let all: Vec<char> = std::iter::repeat_n('0', pad).chain(chars).collect();
        for d in all.chunks(4) {
            let v = d.iter().fold(0, |a, &c| a * 2 + u32::from(c == '1'));
            hex.push(char::from_digit(v, 16).unwrap_or('?').to_ascii_uppercase());
        }
        format!("{n}'h{hex}")
    } else if n <= 8 {
        format!("{n}'b{}", chars.into_iter().collect::<String>())
    } else {
        format!("{n}'bx")
    }
}

/// 連續一樣的併成 Verilog 的重複寫法（有號延伸：`{24{[7]}}`）
fn repeats(parts: &[String]) -> Vec<String> {
    parts
        .chunk_by(|a, b| a == b)
        .map(|c| match c.len() {
            1 => c[0].clone(),
            n => format!("{{{n}{{{}}}}}", c[0]),
        })
        .collect()
}

fn range(lo: usize, hi: usize) -> String {
    if lo == hi {
        format!("[{lo}]")
    } else {
        format!("[{hi}:{lo}]")
    }
}

/// 讀出來的：節點、邊、有名字的線（位元整組 → 名字）、輸入腳邊的字（(節點, 第幾腳) → 字）
struct Read {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    names: HashMap<Vec<u64>, String>,
    notes: HashMap<(usize, usize), String>,
}

/// 一個輸入裡的一段：來源（節點, 輸出）或常數、取到的最低和最高位、常數的位元
type Run = (Option<(usize, usize)>, usize, usize, Vec<Bit>);

type Object = serde_json::Map<String, Value>;

/// 沒有那個欄位或型別不對就當空的
fn object(v: &Value) -> &Object {
    static EMPTY: std::sync::LazyLock<Object> = std::sync::LazyLock::new(Object::new);
    v.as_object().unwrap_or(&EMPTY)
}

/// 這支腳是不是輸出
fn is_output(mods: &Object, cell: &Value, pin: &str) -> bool {
    let dir = cell["port_directions"][pin].as_str().or_else(|| {
        mods.get(cell["type"].as_str()?)
            .and_then(|m| m["ports"][pin]["direction"].as_str())
    });
    match dir {
        Some(d) => d == "output",
        None => matches!(pin, "Y" | "Q"),
    }
}

/// 一個模組做出節點和邊
fn read(mods: &Object, top: &Value) -> Result<Read, String> {
    let (ports, cells) = (object(&top["ports"]), object(&top["cells"]));
    let n = ports.len() + cells.len();
    if n > MAX_CELLS {
        return Err(format!(
            "這個電路有 {n} 個元件和接腳，超過 {MAX_CELLS} 個畫出來看不清楚；看元件清單就好"
        ));
    }
    let mut total = 0;
    let mut bits = |v: &Value| -> Result<Vec<Bit>, String> {
        let b = bits_of(v);
        total += b.len();
        (total <= MAX_BITS)
            .then_some(b)
            .ok_or_else(|| "網表的線太多，畫不了".into())
    };
    let mut nodes = vec![];
    for (name, p) in ports {
        let input = p["direction"] != "output";
        let b = bits(&p["bits"])?;
        let name = short(name);
        let title = if b.len() > 1 {
            format!("{name} [{}:0]", b.len() - 1)
        } else {
            name.clone()
        };
        let mut node = Node::new(
            if input { Look::In } else { Look::Out },
            &title,
            crate::sch::PORT,
        );
        if input {
            node.outs.push((name, b));
        } else {
            node.ins.push((name, b));
        }
        nodes.push(node);
    }
    for (name, c) in cells {
        let ty = c["type"].as_str().unwrap_or("?");
        let (look, mut title, bubble) = classify(ty);
        title = short(&title);
        if look == Look::Box && !name.starts_with('$') {
            title = format!("{}（{title}）", short(name));
        }
        let shown = if ty.starts_with("$paramod") {
            clean_type(ty)
        } else {
            ty.into()
        };
        let mut node = Node::new(look, &title, &short(&shown));
        node.bubble = bubble;
        node.src = c["attributes"]["src"].as_str().and_then(parse_src);
        node.go = mods.contains_key(ty).then(|| Go::Module(ty.into()));
        let conns = object(&c["connections"]);
        // 腳的順序照看圖的習慣：A、B、S；時脈在資料下面
        let mut pins: Vec<&String> = conns.keys().collect();
        pins.sort_by_key(|p| match p.as_str() {
            "D" => (0, p.to_string()),
            "A" => (1, p.to_string()),
            "B" => (2, p.to_string()),
            "S" => (4, p.to_string()),
            "CLK" => (5, p.to_string()),
            _ => (3, p.to_string()),
        });
        for p in pins {
            let output = is_output(mods, c, p);
            let b = bits(&conns[p.as_str()])?;
            if output {
                node.outs.push((short(p), b));
            } else {
                node.ins.push((short(p), b));
            }
        }
        nodes.push(node);
    }
    if nodes
        .iter()
        .map(|n| n.ins.len() + n.outs.len())
        .sum::<usize>()
        > MAX_PINS
    {
        return Err(TOO_MANY_WIRES.into());
    }

    // 有名字的線：位元整組 → 名字
    let mut names = HashMap::new();
    for (name, w) in object(&top["netnames"]) {
        if w["hide_name"].as_u64() == Some(1) || name.starts_with('$') {
            continue;
        }
        let ids: Option<Vec<u64>> = bits_of(&w["bits"])
            .iter()
            .map(|b| if let Bit::Net(n) = b { Some(*n) } else { None })
            .collect();
        if let Some(ids) = ids {
            names.entry(ids).or_insert_with(|| short(name));
        }
    }

    // 每個位元是誰推的
    let mut drivers: HashMap<u64, (usize, usize, usize)> = HashMap::new();
    for (i, node) in nodes.iter().enumerate() {
        for (o, (_, b)) in node.outs.iter().enumerate() {
            for (k, bit) in b.iter().enumerate() {
                if let Bit::Net(id) = bit {
                    drivers.entry(*id).or_insert((i, o, k));
                }
            }
        }
    }

    // 接線：一個輸入只從一個輸出來就直接接（只取幾位元就在腳邊寫），從好幾個來就先拼起來
    let mut edges = vec![];
    let mut notes = HashMap::new(); // (節點, 輸入腳) → 腳邊的字
    let cells_end = nodes.len();
    for i in 0..cells_end {
        for p in 0..nodes[i].ins.len() {
            let b = nodes[i].ins[p].1.clone();
            // 照位元由高到低分段：同一個來源的連續位元、或連續的常數
            let mut runs: Vec<Run> = vec![];
            for bit in b.iter().rev() {
                let d = match bit {
                    Bit::Net(id) => drivers.get(id).copied(),
                    Bit::Const(_) => None,
                };
                let bit = if d.is_none() && matches!(bit, Bit::Net(_)) {
                    Bit::Const('x')
                } else {
                    *bit
                };
                match (runs.last_mut(), d) {
                    (Some((Some(s), lo, _, _)), Some((n, o, k)))
                        if *s == (n, o) && k + 1 == *lo =>
                    {
                        *lo = k
                    }
                    // 先照高到低接在後面，最後整段倒過來（從前面插是平方時間）
                    (Some((None, _, _, c)), None) => c.push(bit),
                    (_, Some((n, o, k))) => runs.push((Some((n, o)), k, k, vec![])),
                    (_, None) => runs.push((None, 0, 0, vec![bit])),
                }
            }
            runs.iter_mut().for_each(|r| r.3.reverse());
            let mut from: Vec<(usize, usize)> = vec![];
            for r in &runs {
                if let Some(s) = r.0 {
                    if !from.contains(&s) {
                        from.push(s);
                        if edges.len() + from.len() > MAX_EDGES {
                            return Err(TOO_MANY_WIRES.into());
                        }
                    }
                }
            }
            let part = |r: &Run| match r.0 {
                Some(_) => range(r.1, r.2),
                None => constant(&r.3),
            };
            match from.as_slice() {
                [] => {
                    if !b.is_empty() {
                        notes.insert((i, p), short(&constant(&b)));
                    }
                }
                [(n, o)] => {
                    let whole = nodes[*n].outs[*o].1 == b;
                    if !whole {
                        let parts = repeats(&runs.iter().map(part).collect::<Vec<_>>());
                        let s = if parts.len() == 1 {
                            parts[0].clone()
                        } else {
                            format!("{{{}}}", parts.join(","))
                        };
                        notes.insert((i, p), short(&s));
                    }
                    edges.push(Edge {
                        from: *n,
                        out: *o,
                        to: i,
                        inp: p,
                        back: false,
                    });
                }
                _ => {
                    let mut join = Node::new(Look::Join, "拼接", "concat");
                    for (n, o) in &from {
                        let parts: Vec<String> = runs
                            .iter()
                            .filter(|r| r.0 == Some((*n, *o)))
                            .map(part)
                            .collect();
                        let j = join.ins.len();
                        join.ins.push((short(&parts.join(",")), vec![]));
                        edges.push(Edge {
                            from: *n,
                            out: *o,
                            to: nodes.len(),
                            inp: j,
                            back: false,
                        });
                    }
                    join.outs.push(("Y".into(), b.clone()));
                    edges.push(Edge {
                        from: nodes.len(),
                        out: 0,
                        to: i,
                        inp: p,
                        back: false,
                    });
                    nodes.push(join);
                    if nodes.len() > MAX_CELLS * 2 {
                        return Err(TOO_MANY_WIRES.into());
                    }
                }
            }
        }
    }
    Ok(Read {
        nodes,
        edges,
        names,
        notes,
    })
}

/// `from` 沿著不是回頭的邊走得到 `to` 嗎
fn reaches(out: &[Vec<usize>], edges: &[Edge], from: usize, to: usize) -> bool {
    let mut seen = HashSet::from([from]);
    let mut todo = vec![from];
    while let Some(n) = todo.pop() {
        if n == to {
            return true;
        }
        for &e in &out[n] {
            if !edges[e].back && seen.insert(edges[e].to) {
                todo.push(edges[e].to);
            }
        }
    }
    false
}

/// 打斷迴圈、分層
fn layers(nodes: &mut [Node], edges: &mut [Edge]) {
    let mut out = vec![vec![]; nodes.len()];
    for (i, e) in edges.iter().enumerate() {
        out[e.from].push(i);
    }
    // 先打斷從正反器出來、又繞回自己的線：讀起來是「邏輯 → 正反器 → 往回接」
    for i in 0..edges.len() {
        let e = edges[i].clone();
        if nodes[e.from].look == Look::Ff && reaches(&out, edges, e.to, e.from) {
            edges[i].back = true;
        }
    }
    // 剩下的迴圈（組合邏輯自己繞）照深度優先打斷
    let mut state = vec![0u8; nodes.len()];
    for start in 0..nodes.len() {
        let mut stack = vec![(start, 0)];
        while let Some((n, k)) = stack.pop() {
            if k == 0 {
                if state[n] != 0 {
                    continue;
                }
                state[n] = 1;
            }
            match out[n].get(k) {
                Some(&e) => {
                    stack.push((n, k + 1));
                    let to = edges[e].to;
                    if !edges[e].back {
                        match state[to] {
                            0 => stack.push((to, 0)),
                            1 => edges[e].back = true,
                            _ => {}
                        }
                    }
                }
                None => state[n] = 2,
            }
        }
    }
    let mut left = vec![0; nodes.len()];
    for e in edges.iter().filter(|e| !e.back) {
        left[e.to] += 1;
    }
    // 前面沒有東西的元件（只吃常數和回授）至少在第 1 層，用它的才會排在它右邊
    for (n, node) in nodes.iter_mut().enumerate() {
        if left[n] == 0 && node.look != Look::In {
            node.layer = 1;
        }
    }
    let mut todo: VecDeque<usize> = (0..nodes.len()).filter(|&n| left[n] == 0).collect();
    let mut order = vec![];
    while let Some(n) = todo.pop_front() {
        order.push(n);
        for &e in &out[n] {
            if edges[e].back {
                continue;
            }
            let to = edges[e].to;
            nodes[to].layer = nodes[to].layer.max(nodes[n].layer + 1);
            left[to] -= 1;
            if left[to] == 0 {
                todo.push_back(to);
            }
        }
    }
    // 沒有前面的元件（只吃常數、時脈以外都沒接）往右靠到第一個用它的旁邊；輸入接腳留在最左
    for &n in order.iter().rev() {
        if nodes[n].look != Look::In && !edges.iter().any(|e| !e.back && e.to == n) {
            let next = out[n]
                .iter()
                .filter(|&&e| !edges[e].back)
                .map(|&e| nodes[edges[e].to].layer)
                .min();
            nodes[n].layer = next.map_or(1, |l| l.saturating_sub(1).max(1));
        }
    }
    let last = nodes
        .iter()
        .filter(|n| n.look != Look::Out)
        .map(|n| n.layer)
        .max()
        .unwrap_or(0)
        + 1;
    nodes
        .iter_mut()
        .filter(|n| n.look == Look::Out)
        .for_each(|n| n.layer = last);
}

fn size(node: &mut Node) {
    let rows = node.ins.len().max(node.outs.len()).max(1) as f64;
    let tall = rows * PITCH + 12.0;
    let (w, h) = match node.look {
        Look::In | Look::Out => (text_w(&node.title) + 24.0, 22.0),
        Look::Mux => (30.0, tall.max(60.0)),
        Look::Ff => (56.0, tall.max(60.0)),
        Look::And | Look::Or | Look::Xor => (44.0, tall.max(40.0)),
        Look::Not => (30.0, 30.0),
        Look::Op(_) => (40.0, tall.max(40.0)),
        Look::Join => (12.0, tall),
        Look::Box => {
            let l = node.ins.iter().map(|p| text_w(&p.0)).fold(0.0, f64::max);
            let r = node.outs.iter().map(|p| text_w(&p.0)).fold(0.0, f64::max);
            ((l + r + 30.0).max(60.0), tall)
        }
        Look::Dummy => (0.0, 4.0),
    };
    (node.w, node.h) = (w, h);
}

/// 排每一層的上下順序和位置
fn place(nodes: &mut [Node], hops: &[(usize, f64, usize, f64)]) -> Vec<Vec<usize>> {
    let count = nodes.iter().map(|n| n.layer).max().unwrap_or(0) + 1;
    let mut cols = vec![vec![]; count];
    for (i, n) in nodes.iter().enumerate() {
        cols[n.layer].push(i);
    }
    let mut left = vec![vec![]; nodes.len()];
    let mut right = vec![vec![]; nodes.len()];
    for &(a, ay, b, by) in hops {
        right[a].push((b, by - ay));
        left[b].push((a, ay - by));
    }
    let mut pos = vec![0.0; nodes.len()];
    let number = |cols: &[Vec<usize>], pos: &mut [f64]| {
        for c in cols {
            c.iter()
                .enumerate()
                .for_each(|(k, &n)| pos[n] = k as f64 - c.len() as f64 / 2.0);
        }
    };
    number(&cols, &mut pos);
    for round in 0..6 {
        let nb = if round % 2 == 0 { &left } else { &right };
        let mut order: Vec<usize> = (0..count).collect();
        if round % 2 == 1 {
            order.reverse();
        }
        for c in order {
            let mut keyed: Vec<(f64, usize)> = cols[c]
                .iter()
                .map(|&n| {
                    let v = &nb[n];
                    let k = if v.is_empty() {
                        pos[n]
                    } else {
                        v.iter().map(|&(m, _)| pos[m]).sum::<f64>() / v.len() as f64
                    };
                    (k, n)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            cols[c] = keyed.into_iter().map(|k| k.1).collect();
            number(&cols, &mut pos);
        }
    }
    // 上下位置：盡量讓接在一起的腳同高，順序和間距不變
    for c in &cols {
        let mut y = 0.0;
        for &n in c {
            nodes[n].y = y;
            y += nodes[n].h + GAP;
        }
    }
    for round in 0..8 {
        let mut order: Vec<usize> = (0..count).collect();
        if round % 2 == 1 {
            order.reverse();
        }
        for c in order {
            let want: Vec<f64> = cols[c]
                .iter()
                .map(|&n| {
                    let nb = if round % 2 == 0 { &left[n] } else { &right[n] };
                    let nb = if nb.is_empty() {
                        if round % 2 == 0 {
                            &right[n]
                        } else {
                            &left[n]
                        }
                    } else {
                        nb
                    };
                    if nb.is_empty() {
                        return nodes[n].y;
                    }
                    // (鄰居, 對方腳高 − 自己腳高)：讓兩支腳對齊的 y
                    nb.iter().map(|&(m, d)| nodes[m].y + d).sum::<f64>() / nb.len() as f64
                })
                .collect();
            let gap = |a: usize, b: usize| {
                let dummy = nodes[a].look == Look::Dummy || nodes[b].look == Look::Dummy;
                nodes[a].h + if dummy { TRACK + 4.0 } else { GAP }
            };
            let k = cols[c].len();
            let mut down = want.clone();
            for i in 1..k {
                down[i] = down[i].max(down[i - 1] + gap(cols[c][i - 1], cols[c][i]));
            }
            let mut up = want.clone();
            for i in (0..k.saturating_sub(1)).rev() {
                up[i] = up[i].min(up[i + 1] - gap(cols[c][i], cols[c][i + 1]));
            }
            for i in 0..k {
                nodes[cols[c][i]].y = (down[i] + up[i]) / 2.0;
            }
        }
    }
    let top = nodes.iter().map(|n| n.y).fold(f64::MAX, f64::min);
    nodes.iter_mut().for_each(|n| n.y -= top);
    cols
}

type Seg = [f64; 4];

/// 同一條網路的線段併起來、在接點切開；回 (線段, 要畫圓點的接點)
fn tidy(segs: &[Seg]) -> (Vec<Seg>, Vec<(f64, f64)>) {
    let k = |v: f64| (v * 100.0).round() as i64;
    let f = |v: i64| v as f64 / 100.0;
    let mut lines: BTreeMap<(bool, i64), Vec<(i64, i64)>> = BTreeMap::new();
    let mut ends = vec![];
    for &[x1, y1, x2, y2] in segs {
        let (a, b) = ((k(x1), k(y1)), (k(x2), k(y2)));
        if a == b {
            continue;
        }
        ends.extend([a, b]);
        if a.1 == b.1 {
            lines
                .entry((true, a.1))
                .or_default()
                .push((a.0.min(b.0), a.0.max(b.0)));
        } else {
            lines
                .entry((false, a.0))
                .or_default()
                .push((a.1.min(b.1), a.1.max(b.1)));
        }
    }
    let mut out = vec![];
    let mut degree: BTreeMap<(i64, i64), u32> = BTreeMap::new();
    for ((flat, at), mut iv) in lines {
        iv.sort_unstable();
        let mut merged: Vec<(i64, i64)> = vec![];
        for (a, b) in iv {
            match merged.last_mut() {
                Some(m) if a <= m.1 => m.1 = m.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        for (a, b) in merged {
            let mut cut: Vec<i64> = ends
                .iter()
                .filter_map(|&(x, y)| {
                    let (along, across) = if flat { (x, y) } else { (y, x) };
                    (across == at && along >= a && along <= b).then_some(along)
                })
                .collect();
            cut.sort_unstable();
            cut.dedup();
            for w in cut.windows(2) {
                let (p, q) = if flat {
                    ((w[0], at), (w[1], at))
                } else {
                    ((at, w[0]), (at, w[1]))
                };
                *degree.entry(p).or_default() += 1;
                *degree.entry(q).or_default() += 1;
                out.push([f(p.0), f(p.1), f(q.0), f(q.1)]);
            }
        }
    }
    let dots = degree
        .into_iter()
        .filter(|d| d.1 >= 3)
        .map(|(p, _)| (f(p.0), f(p.1)))
        .collect();
    (out, dots)
}

fn line(out: &mut Vec<Shape>, x1: f64, y1: f64, x2: f64, y2: f64) {
    out.push(Shape::Line {
        layer: SYM_LAYER,
        x1,
        y1,
        x2,
        y2,
    });
}

fn poly(out: &mut Vec<Shape>, pts: Vec<(f64, f64)>) {
    out.push(Shape::Poly {
        layer: SYM_LAYER,
        pts,
        fill: Fill::None,
    });
}

/// `align`：-1 字在 x 的左邊（靠右）、0 置中、1 從 x 往右
fn text(out: &mut Vec<Shape>, x: f64, y: f64, align: i8, s: &str) {
    out.push(Shape::Text {
        layer: TEXT_LAYER,
        x,
        y,
        rot: 0,
        flip: align < 0,
        xscale: TEXT,
        yscale: TEXT,
        hcenter: align == 0,
        vcenter: true,
        text: s.to_string(),
    });
}

/// 二次曲線取幾個點
fn curve(a: (f64, f64), c: (f64, f64), b: (f64, f64)) -> impl Iterator<Item = (f64, f64)> {
    (0..=8).map(move |i| {
        let t = i as f64 / 8.0;
        let u = 1.0 - t;
        (
            u * u * a.0 + 2.0 * u * t * c.0 + t * t * b.0,
            u * u * a.1 + 2.0 * u * t * c.1 + t * t * b.1,
        )
    })
}

/// 畫一個元件的符號和字
fn symbol(out: &mut Vec<Shape>, n: &Node) {
    let (x, y, w, h) = (n.x, n.y, n.w, n.h);
    let (r, b, mid) = (x + w, y + h, y + h / 2.0);
    let bubble = |out: &mut Vec<Shape>, at: f64| {
        out.push(Shape::Arc {
            layer: SYM_LAYER,
            cx: at,
            cy: mid,
            r: 3.5,
            start: 0.0,
            sweep: 360.0,
            fill: Fill::None,
        });
    };
    match n.look {
        Look::Dummy => return,
        Look::In | Look::Out => {
            let tip = 9.0;
            poly(
                out,
                vec![(x, y), (r - tip, y), (r, mid), (r - tip, b), (x, b), (x, y)],
            );
            text(out, x + (w - tip) / 2.0, mid, 0, &n.title);
            if let Some(Shape::Text { layer, .. }) = out.last_mut() {
                *layer = NAME_LAYER;
            }
            return;
        }
        Look::Mux => {
            poly(
                out,
                vec![(x, y), (r, y + 12.0), (r, b - 12.0), (x, b), (x, y)],
            );
            for (i, p) in n.ins.iter().enumerate() {
                text(
                    out,
                    x + 4.0,
                    y + n.pin_y(false, i),
                    1,
                    pin_name(&n.ty, &p.0),
                );
            }
        }
        Look::Ff => {
            poly(out, vec![(x, y), (r, y), (r, b), (x, b), (x, y)]);
            for (i, p) in n.ins.iter().enumerate() {
                let py = y + n.pin_y(false, i);
                if p.0 == "CLK" {
                    poly(out, vec![(x, py - 5.0), (x + 8.0, py), (x, py + 5.0)]);
                    text(out, x + 11.0, py, 1, "clk");
                } else {
                    text(out, x + 4.0, py, 1, &p.0);
                }
            }
            for (i, p) in n.outs.iter().enumerate() {
                text(out, r - 4.0, y + n.pin_y(true, i), -1, &p.0);
            }
        }
        Look::And => {
            let c = x + w * 0.5;
            let mut pts = vec![(c, b), (x, b), (x, y), (c, y)];
            pts.extend(curve((c, y), (r, y), (r, mid)));
            pts.extend(curve((r, mid), (r, b), (c, b)));
            poly(out, pts);
        }
        Look::Or | Look::Xor => {
            let mut pts: Vec<_> = curve((x, y), (x + w * 0.65, y), (r, mid)).collect();
            pts.extend(curve((r, mid), (x + w * 0.65, b), (x, b)));
            pts.extend(curve((x, b), (x + 12.0, mid), (x, y)));
            poly(out, pts);
            // 背面是凹的，腳要補一小段才碰得到弧
            for i in 0..n.ins.len() {
                let py = y + n.pin_y(false, i);
                let t = ((py - y) / h).clamp(0.0, 1.0);
                line(out, x, py, x + 24.0 * t * (1.0 - t), py);
            }
            if n.look == Look::Xor {
                poly(
                    out,
                    curve((x - 6.0, y), (x + 6.0, mid), (x - 6.0, b)).collect(),
                );
            }
        }
        Look::Not => poly(out, vec![(x, y), (r - 7.0, mid), (x, b), (x, y)]),
        Look::Op(op) => {
            out.push(Shape::Arc {
                layer: SYM_LAYER,
                cx: x + w / 2.0,
                cy: mid,
                r: w / 2.0,
                start: 0.0,
                sweep: 360.0,
                fill: Fill::None,
            });
            text(out, x + w / 2.0, mid, 0, op);
            // 圓的左右緣在中線，上下的腳要補一小段接上去
            for i in 0..n.ins.len() {
                let py = y + n.pin_y(false, i);
                let rad = w / 2.0;
                let dy = (py - mid).abs().min(rad);
                line(out, x, py, x + rad - (rad * rad - dy * dy).sqrt(), py);
            }
        }
        Look::Join => {
            out.push(Shape::Rect {
                layer: SYM_LAYER,
                x1: x + 4.0,
                y1: y,
                x2: r - 4.0,
                y2: b,
                fill: Fill::Full,
            });
            for i in 0..n.ins.len() {
                line(
                    out,
                    x,
                    y + n.pin_y(false, i),
                    x + 4.0,
                    y + n.pin_y(false, i),
                );
            }
            line(out, r - 4.0, mid, r, mid);
        }
        Look::Box => {
            poly(out, vec![(x, y), (r, y), (r, b), (x, b), (x, y)]);
            for (i, p) in n.ins.iter().enumerate() {
                text(out, x + 4.0, y + n.pin_y(false, i), 1, &p.0);
            }
            for (i, p) in n.outs.iter().enumerate() {
                text(out, r - 4.0, y + n.pin_y(true, i), -1, &p.0);
            }
        }
    }
    if n.bubble {
        bubble(
            out,
            if n.look == Look::Not {
                r - 3.5
            } else {
                r + 3.5
            },
        );
    }
    text(out, x + w / 2.0, b + 10.0, 0, &n.title);
}

/// 兩條不同網路在同一直線上重疊的段數（看起來會像接在一起）
pub fn overlaps(v: &SchView) -> usize {
    let span = |w: &[f64; 4]| {
        let flat = w[1] == w[3];
        let (at, a, b) = if flat {
            (w[1], w[0], w[2])
        } else {
            (w[0], w[1], w[3])
        };
        (flat, at, a.min(b), a.max(b))
    };
    let all: Vec<_> = (v.nets.iter().enumerate())
        .flat_map(|(k, n)| n.wires.iter().map(move |w| (k, span(w))))
        .collect();
    let mut count = 0;
    for (i, (k, a)) in all.iter().enumerate() {
        count += all[i + 1..]
            .iter()
            .filter(|(o, b)| {
                o != k && a.0 == b.0 && (a.1 - b.1).abs() < 1.0 && a.2.max(b.2) + 0.5 < a.3.min(b.3)
            })
            .count();
    }
    count
}

/// Yosys 的 `netlist.json` → 最上層模組的電路圖。錯誤是給人看的一句話
pub fn parse(json: &str) -> Result<Circuit, String> {
    let d = Design::read(json)?;
    d.draw(d.top())
}

fn layout(read: Read) -> Result<Circuit, String> {
    let Read {
        mut nodes,
        mut edges,
        names,
        notes,
    } = read;
    if nodes.is_empty() {
        return Ok(Circuit::default());
    }
    layers(&mut nodes, &mut edges);
    nodes.iter_mut().for_each(size);
    let real = nodes.len();

    // 同一條網路：從哪個輸出腳
    let mut nets: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for (i, e) in edges.iter().enumerate() {
        nets.entry((e.from, e.out)).or_default().push(i);
    }
    // 跨層的線在中間層放佔位；同一條網路共用
    let mut chain: HashMap<(usize, usize, usize), usize> = HashMap::new(); // (節點, 輸出, 層) → 佔位
    let mut hops = vec![]; // (a, a 腳高, b, b 腳高)
    let mut routes = vec![]; // (網路, a, a 的輸出, b, b 的輸入)
    let mut seen = HashSet::new();
    for (&(from, out), list) in &nets {
        for &i in list {
            let e = edges[i].clone();
            if e.back {
                continue;
            }
            let (mut a, mut ao) = (from, out);
            for l in nodes[from].layer + 1..nodes[e.to].layer {
                let d = *chain.entry((from, out, l)).or_insert_with(|| {
                    let mut d = Node::new(Look::Dummy, "", "");
                    d.layer = l;
                    size(&mut d);
                    nodes.push(d);
                    nodes.len() - 1
                });
                // 邊放邊看：放完才檢查的話，記憶體先爆
                if nodes.len() > MAX_NODES {
                    return Err("線繞得太複雜，畫出來看不清楚；看元件清單就好".into());
                }
                if seen.insert((from, out, a, d, 0)) {
                    hops.push((a, nodes[a].pin_y(true, ao), d, nodes[d].pin_y(false, 0)));
                    routes.push(((from, out), a, ao, d, 0));
                }
                (a, ao) = (d, 0);
            }
            if seen.insert((from, out, a, e.to, e.inp + 1)) {
                hops.push((
                    a,
                    nodes[a].pin_y(true, ao),
                    e.to,
                    nodes[e.to].pin_y(false, e.inp),
                ));
                routes.push(((from, out), a, ao, e.to, e.inp));
            }
        }
    }
    let cols = place(&mut nodes, &hops);

    // 每個通道（第 c 層左邊的那條空地）要幾條直線
    let mut tracks: Vec<Vec<(usize, usize)>> = vec![vec![]; cols.len() + 1];
    let add = |t: &mut Vec<Vec<(usize, usize)>>, c: usize, net: (usize, usize)| {
        if !t[c].contains(&net) {
            t[c].push(net);
        }
    };
    for &(net, a, ..) in &routes {
        add(&mut tracks, nodes[a].layer + 1, net);
    }
    for e in edges.iter().filter(|e| e.back) {
        add(&mut tracks, nodes[e.from].layer + 1, (e.from, e.out));
        add(&mut tracks, nodes[e.to].layer, (e.from, e.out));
    }
    let out_y = |nodes: &[Node], n: (usize, usize)| nodes[n.0].y + nodes[n.0].pin_y(true, n.1);
    // 越下面的來源走越左邊，往下的線比較不會互相穿過
    tracks
        .iter_mut()
        .for_each(|t| t.sort_by(|a, b| out_y(&nodes, *b).total_cmp(&out_y(&nodes, *a))));

    // 同一高度上，A 網路從左邊進通道、B 網路從右邊出通道：A 的直線要在 B 左邊，不然兩段橫線疊在一起像接著
    let mut enter: Vec<Vec<((usize, usize), f64)>> = vec![vec![]; cols.len() + 1];
    let mut leave = enter.clone();
    for &(net, a, ao, b, bi) in &routes {
        let c = nodes[a].layer + 1;
        enter[c].push((net, nodes[a].y + nodes[a].pin_y(true, ao)));
        leave[c].push((net, nodes[b].y + nodes[b].pin_y(false, bi)));
    }
    for e in edges.iter().filter(|e| e.back) {
        let net = (e.from, e.out);
        enter[nodes[e.from].layer + 1].push((net, out_y(&nodes, net)));
        leave[nodes[e.to].layer].push((net, nodes[e.to].y + nodes[e.to].pin_y(false, e.inp)));
    }
    for (c, t) in tracks.iter_mut().enumerate() {
        let n = t.len();
        let index: HashMap<_, _> = t.iter().enumerate().map(|(i, &net)| (net, i)).collect();
        // 出通道的線照高度排好，每條進來的線只看同高度那幾條
        let mut out: Vec<(f64, usize)> = leave[c].iter().map(|l| (l.1, index[&l.0])).collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut after = vec![vec![]; n]; // after[i]：要排在 i 後面的
        let mut wait = vec![0usize; n];
        for &(net, y) in &enter[c] {
            let i = index[&net];
            let first = out.partition_point(|o| o.0 <= y - 3.0);
            for &(_, j) in out[first..].iter().take_while(|o| o.0 < y + 3.0) {
                if i != j {
                    after[i].push(j);
                    wait[j] += 1;
                }
            }
        }
        let mut done = vec![false; n];
        let mut order = Vec::with_capacity(n);
        let mut first = 0;
        for _ in 0..n {
            while done[first] {
                first += 1;
            }
            // 沒有人得排在它前面的先放；互相卡住就照原順序
            let k = (first..n)
                .find(|&k| !done[k] && wait[k] == 0)
                .unwrap_or(first);
            done[k] = true;
            after[k].iter().for_each(|&j| wait[j] -= 1);
            order.push(t[k]);
        }
        *t = order;
    }

    // 腳邊的字要佔的寬：通道左右各留
    let pad_left = |c: usize| -> f64 {
        cols.get(c).map_or(0.0, |col| {
            col.iter()
                .flat_map(|&n| (0..nodes[n].ins.len()).map(move |p| (n, p)))
                .filter_map(|k| notes.get(&k).map(|s| text_w(s) + 8.0))
                .fold(0.0, f64::max)
        })
    };
    let pad_right = |c: usize| -> f64 {
        if c == 0 {
            return 0.0;
        }
        cols[c - 1]
            .iter()
            .flat_map(|&n| nodes[n].outs.iter())
            .map(|(_, b)| {
                let ids: Vec<u64> = b
                    .iter()
                    .filter_map(|b| if let Bit::Net(n) = b { Some(*n) } else { None })
                    .collect();
                let name = names.get(&ids).map_or(0.0, |s| text_w(s));
                if b.len() > 1 {
                    name + 26.0
                } else {
                    name + 8.0
                }
            })
            .fold(0.0, f64::max)
    };
    let mut col_x = vec![0.0; cols.len()];
    let mut col_w = vec![0.0; cols.len()];
    let mut track_x = vec![0.0; cols.len() + 1]; // 每個通道第一條直線的 x
    let mut x = 0.0;
    for c in 0..=cols.len() {
        let lead = pad_right(c).max(14.0);
        track_x[c] = x + lead;
        x += lead + tracks[c].len() as f64 * TRACK + pad_left(c).max(14.0);
        if c < cols.len() {
            col_w[c] = cols[c].iter().map(|&n| nodes[n].w).fold(0.0, f64::max);
            col_x[c] = x;
            x += col_w[c];
        }
    }
    for c in 0..cols.len() {
        for &n in &cols[c] {
            nodes[n].x = match nodes[n].look {
                Look::Dummy => col_x[c],
                Look::Out => col_x[c],
                Look::In => col_x[c] + col_w[c] - nodes[n].w,
                _ => col_x[c] + (col_w[c] - nodes[n].w) / 2.0,
            };
            if nodes[n].look == Look::Dummy {
                nodes[n].w = col_w[c];
            }
        }
    }
    let track = |c: usize, net: (usize, usize)| {
        track_x[c] + tracks[c].iter().position(|&t| t == net).unwrap_or(0) as f64 * TRACK
    };

    // 走線
    let mut segs: BTreeMap<(usize, usize), Vec<Seg>> = BTreeMap::new();
    let in_at = |n: &Node, i: usize| (n.x, n.y + n.pin_y(false, i));
    let out_at = |n: &Node, i: usize| {
        // 反相的圈圈畫在右邊外面，線從圈圈後面接出去
        let extra = if n.bubble && n.look != Look::Not {
            7.0
        } else {
            0.0
        };
        (n.x + n.w + extra, n.y + n.pin_y(true, i))
    };
    for &(net, a, ao, b, bi) in &routes {
        let (x1, y1) = out_at(&nodes[a], ao);
        let (x2, y2) = in_at(&nodes[b], bi);
        let tx = track(nodes[a].layer + 1, net);
        let s = segs.entry(net).or_default();
        s.extend([[x1, y1, tx, y1], [tx, y1, tx, y2], [tx, y2, x2, y2]]);
        if nodes[b].look == Look::Dummy {
            s.push([x2, y2, x2 + nodes[b].w, y2]);
        }
    }
    let floor = nodes.iter().map(|n| n.y + n.h).fold(0.0, f64::max) + 30.0;
    let mut lanes: Vec<(usize, usize)> = vec![];
    for e in edges.iter().filter(|e| e.back) {
        let net = (e.from, e.out);
        let lane = lanes.iter().position(|&l| l == net).unwrap_or_else(|| {
            lanes.push(net);
            lanes.len() - 1
        });
        let ly = floor + lane as f64 * (TRACK + 4.0);
        let (x1, y1) = out_at(&nodes[e.from], e.out);
        let (x2, y2) = in_at(&nodes[e.to], e.inp);
        let (down, up) = (
            track(nodes[e.from].layer + 1, net),
            track(nodes[e.to].layer, net),
        );
        segs.entry(net).or_default().extend([
            [x1, y1, down, y1],
            [down, y1, down, ly],
            [down, ly, up, ly],
            [up, ly, up, y2],
            [up, y2, x2, y2],
        ]);
    }

    // 組成 SchView
    let mut shapes = vec![];
    let mut out_nets = vec![];
    let mut dots = vec![];
    for (&(from, out), list) in &nets {
        let bits = &nodes[from].outs[out].1;
        let ids: Vec<u64> = bits
            .iter()
            .filter_map(|b| if let Bit::Net(n) = b { Some(*n) } else { None })
            .collect();
        let base = names.get(&ids).cloned().unwrap_or_else(|| {
            let pin = &nodes[from].outs[out].0;
            if nodes[from].look == Look::In {
                pin.clone()
            } else {
                format!("{}的 {pin}", nodes[from].title)
            }
        });
        let name = if bits.len() > 1 {
            format!("{base}（{} 位元）", bits.len())
        } else {
            base
        };
        let (wires, d) = tidy(segs.get(&(from, out)).map_or(&[][..], |s| s));
        dots.extend(d);
        shapes.extend(wires.iter().map(|&[x1, y1, x2, y2]| Shape::Wire {
            x1,
            y1,
            x2,
            y2,
            label: Some(name.clone()),
        }));
        let mut pins = vec![(from, nodes[from].ins.len() + out)];
        pins.extend(list.iter().map(|&i| (edges[i].to, edges[i].inp)));
        out_nets.push(Net {
            name: Some(name),
            wires,
            pins,
        });
    }
    for (x, y) in dots {
        shapes.push(Shape::Arc {
            layer: WIRE_LAYER,
            cx: x,
            cy: y,
            r: 2.5,
            start: 0.0,
            sweep: 360.0,
            fill: Fill::Full,
        });
    }
    let mut instances = vec![];
    let mut src = vec![];
    let mut go = vec![];
    for (i, n) in nodes.iter().enumerate().take(real) {
        symbol(&mut shapes, n);
        let mut pins = vec![];
        for (k, p) in n.ins.iter().enumerate() {
            let (x, y) = in_at(n, k);
            pins.push(Pin {
                name: pin_name(&n.ty, &p.0).to_string(),
                x,
                y,
                note: notes.get(&(i, k)).cloned(),
            });
            if let Some(s) = notes.get(&(i, k)) {
                // 常數自己拉一小段；只取幾位元的寫在線上面
                if edges.iter().any(|e| e.to == i && e.inp == k) {
                    text(&mut shapes, x - 3.0, y - 8.0, -1, s);
                } else {
                    shapes.push(Shape::Line {
                        layer: PIN_LAYER,
                        x1: x - 6.0,
                        y1: y,
                        x2: x,
                        y2: y,
                    });
                    text(&mut shapes, x - 8.0, y, -1, s);
                }
            }
        }
        for (k, (name, bits)) in n.outs.iter().enumerate() {
            let (x, y) = out_at(n, k);
            pins.push(Pin {
                name: name.clone(),
                x,
                y,
                note: None,
            });
            if !edges.iter().any(|e| e.from == i && e.out == k) {
                continue;
            }
            if bits.len() > 1 {
                line(&mut shapes, x + 5.0, y + 4.0, x + 11.0, y - 4.0);
                text(&mut shapes, x + 8.0, y - 10.0, 0, &bits.len().to_string());
            }
            let ids: Vec<u64> = bits
                .iter()
                .filter_map(|b| if let Bit::Net(n) = b { Some(*n) } else { None })
                .collect();
            if let Some(w) = names.get(&ids).filter(|_| n.look != Look::In) {
                text(
                    &mut shapes,
                    x + if bits.len() > 1 { 18.0 } else { 4.0 },
                    y - 9.0,
                    1,
                    w,
                );
            }
        }
        let mut params = vec![];
        if let Some((_, b)) = n.outs.first().or_else(|| n.ins.first()) {
            params.push(("位元".to_string(), b.len().to_string()));
        }
        if let Some(s) = &n.src {
            params.push((
                crate::sch::SRC_KEY.to_string(),
                format!("{}:{}", s.file, s.line),
            ));
        }
        instances.push(Instance {
            name: n.title.clone(),
            symbol: n.ty.clone(),
            params,
            bbox: Bounds {
                x1: n.x,
                y1: n.y,
                x2: n.x + n.w,
                y2: n.y + n.h,
            },
            pins,
            label: None,
        });
        src.push(n.src.clone());
        go.push(n.go.clone());
    }
    let mut b = Bounds {
        x1: 0.0,
        y1: 0.0,
        x2: 1.0,
        y2: 1.0,
    };
    let mut grow = |x: f64, y: f64| {
        b = Bounds {
            x1: b.x1.min(x),
            y1: b.y1.min(y),
            x2: b.x2.max(x),
            y2: b.y2.max(y),
        };
    };
    for s in &shapes {
        match s {
            Shape::Wire { x1, y1, x2, y2, .. }
            | Shape::Line { x1, y1, x2, y2, .. }
            | Shape::Rect { x1, y1, x2, y2, .. } => {
                grow(*x1, *y1);
                grow(*x2, *y2);
            }
            Shape::Poly { pts, .. } => pts.iter().for_each(|p| grow(p.0, p.1)),
            Shape::Arc { cx, cy, r, .. } => {
                grow(cx - r, cy - r);
                grow(cx + r, cy + r);
            }
            Shape::Text {
                x,
                y,
                flip,
                hcenter,
                text,
                ..
            } => {
                let w = text_w(text);
                let x0 = if *hcenter {
                    x - w / 2.0
                } else if *flip {
                    x - w
                } else {
                    *x
                };
                grow(x0, y - 6.0);
                grow(x0 + w, y + 6.0);
            }
        }
    }
    let bounds = Some(Bounds {
        x1: b.x1 - 10.0,
        y1: b.y1 - 10.0,
        x2: b.x2 + 10.0,
        y2: b.y2 + 10.0,
    });
    Ok(Circuit {
        view: SchView {
            shapes,
            instances,
            bounds,
            nets: out_nets,
            notes: vec![],
            defaults: vec![],
        },
        src,
        go,
    })
}

/// 往回看一次最多畫幾塊
pub const MAX_CONE: usize = 60;

/// 位元寫成一串字，App 原樣傳回來
fn key_of(bits: &[Bit]) -> String {
    let parts: Vec<String> = (bits.iter())
        .map(|b| match b {
            Bit::Net(n) => n.to_string(),
            Bit::Const(c) => c.to_string(),
        })
        .collect();
    // 常數 0、1 跟第 0、1 號線分得開：線號前面加 n
    let parts: Vec<String> = (bits.iter().zip(parts))
        .map(|(b, p)| match b {
            Bit::Net(_) => format!("n{p}"),
            Bit::Const(_) => p,
        })
        .collect();
    parts.join(",")
}

fn bits_from(key: &str) -> Option<Vec<Bit>> {
    let mut out = vec![];
    for p in key.split(',') {
        out.push(match p.strip_prefix('n') {
            Some(n) => Bit::Net(n.parse().ok()?),
            None => Bit::Const(
                p.chars()
                    .next()
                    .filter(|c| p.len() == 1 && "01xz".contains(*c))?,
            ),
        });
        if out.len() > MAX_BITS {
            return None;
        }
    }
    Some(out)
}

fn json_bits(bits: &[Bit]) -> Value {
    (bits.iter())
        .map(|b| match b {
            Bit::Net(n) => Value::from(*n),
            Bit::Const(c) => Value::from(c.to_string()),
        })
        .collect()
}

/// 存資料的元件：往回看到它就停
fn holds(ty: &str) -> bool {
    classify(ty).0 == Look::Ff || (ty.starts_with("$mem") && !ty.contains('\\'))
}

/// 名字撞到就加編號
fn unique(used: &Object, name: &str) -> String {
    let mut out = name.to_string();
    let mut k = 1;
    while used.contains_key(&out) {
        k += 1;
        out = format!("{name} {k}");
    }
    out
}

/// 給人看的名字：整組位元的，和每一位在哪些匯流排的第幾個（一次建好；一顆一顆去翻整份名字，大的設計要好幾秒）
#[derive(Default)]
struct Names<'a> {
    whole: HashMap<Vec<Bit>, &'a str>,
    /// 同一位掛好幾個名字：短的在前（上層的名字，不帶一長串階層）
    at: HashMap<u64, Vec<(usize, usize)>>,
    buses: Vec<(&'a str, Vec<Bit>, &'a Value)>,
}

fn net_names(module: &Value) -> Names<'_> {
    let mut out = Names::default();
    for (name, w) in object(&module["netnames"]) {
        if w["hide_name"].as_u64() != Some(1) && !name.starts_with('$') {
            let bits = bits_of(&w["bits"]);
            (out.whole.entry(bits.clone())).or_insert(name.as_str());
            if bits.len() > 1 {
                out.buses.push((name.as_str(), bits, w));
            }
        }
    }
    (out.buses).sort_by(|a, b| (a.0.len(), a.0).cmp(&(b.0.len(), b.0)));
    for (n, (_, bits, _)) in out.buses.iter().enumerate() {
        for (k, b) in bits.iter().enumerate() {
            if let Bit::Net(b) = b {
                out.at.entry(*b).or_default().push((n, k));
            }
        }
    }
    out
}

impl Names<'_> {
    /// 這幾位在網表裡叫什麼：整組有名字就用它；是某個匯流排裡連續的幾位就寫 `F[1]`、`A[7:4]`
    /// （暫存器常常一位一顆，不這樣只剩合成器的內部代號）
    fn of(&self, bits: &[Bit]) -> Option<String> {
        if let Some(n) = self.whole.get(bits) {
            return Some((*n).to_string());
        }
        let Bit::Net(first) = bits.first()? else {
            return None;
        };
        let &(n, at) = (self.at.get(first)?.iter())
            .find(|&&(n, k)| self.buses[n].1.get(k..k + bits.len()) == Some(bits))?;
        let (name, all, w) = &self.buses[n];
        let offset = w["offset"].as_i64().unwrap_or(0);
        // upto：`[0:7]` 這種，第一個位元的編號最大
        let number = |k: usize| {
            let k = if w["upto"].as_u64() == Some(1) {
                all.len() - 1 - k
            } else {
                k
            };
            offset.saturating_add(k as i64)
        };
        Some(match bits.len() {
            1 => format!("{name}[{}]", number(at)),
            n => format!("{name}[{}:{}]", number(at + n - 1), number(at)),
        })
    }
}

impl Design {
    pub fn read(json: &str) -> Result<Design, String> {
        if json.len() > MAX_JSON {
            return Err("網表檔超過 8MB，畫不了".into());
        }
        let mut v: Value = serde_json::from_str(json).map_err(|_| "網表檔讀不懂（不是 JSON）")?;
        match v.get_mut("modules").map(Value::take) {
            Some(Value::Object(mods)) if !mods.is_empty() => Ok(Design { mods }),
            _ => Err("網表裡沒有模組".into()),
        }
    }

    /// 最上層模組的名字
    pub fn top(&self) -> &str {
        let marked = (self.mods.iter()).find(|(_, m)| !m["attributes"]["top"].is_null());
        let first = marked.or_else(|| self.mods.iter().next());
        first.map_or("", |m| m.0.as_str())
    }

    /// 全部模組，最上層排第一
    pub fn modules(&self) -> Vec<Module> {
        let top = self.top();
        let mut out: Vec<Module> = (self.mods.iter())
            .map(|(name, m)| Module {
                name: name.clone(),
                title: short(&clean_type(name)),
                items: object(&m["ports"]).len() + object(&m["cells"]).len(),
                top: name == top,
            })
            .collect();
        out.sort_by_key(|m| !m.top);
        out
    }

    fn module(&self, name: &str) -> Result<&Value, String> {
        self.mods
            .get(name)
            .ok_or_else(|| "網表裡沒有這個模組".into())
    }

    /// 整層畫出來（最多 [`MAX_CELLS`] 塊）
    pub fn draw(&self, module: &str) -> Result<Circuit, String> {
        layout(read(&self.mods, self.module(module)?)?)
    }

    /// 可以往回看的起點：先輸出埠，再暫存器
    pub fn points(&self, module: &str) -> Result<Vec<Point>, String> {
        let m = self.module(module)?;
        let names = net_names(m);
        let mut out: Vec<Point> = (object(&m["ports"]).iter())
            .filter(|(_, p)| p["direction"] == "output")
            .map(|(name, p)| Point {
                label: brief(name),
                key: key_of(&bits_of(&p["bits"])),
                register: false,
            })
            .collect();
        let at = out.len();
        for (name, c) in object(&m["cells"]) {
            let ty = c["type"].as_str().unwrap_or("?");
            if !holds(ty) {
                continue;
            }
            for (pin, b) in object(&c["connections"]) {
                if !is_output(&self.mods, c, pin) {
                    continue;
                }
                let bits = bits_of(b);
                out.push(Point {
                    label: brief(&names.of(&bits).unwrap_or_else(|| name.clone())),
                    key: key_of(&bits),
                    register: true,
                });
            }
        }
        out[at..].sort_by(|a, b| a.label.cmp(&b.label));
        Ok(out)
    }

    /// 從一個點往回畫到暫存器或輸入為止，大約 [`MAX_CONE`] 塊（寬的匯流排會多一些）；沒畫到的線變成接腳，[`Go::Back`] 可以再往回
    pub fn cone(&self, module: &str, key: &str) -> Result<Circuit, String> {
        const GONE: &str = "找不到這個點";
        let m = self.module(module)?;
        let want = bits_from(key).ok_or(GONE)?;
        let (ports, cells) = (object(&m["ports"]), object(&m["cells"]));
        // 每個位元是誰推的：元件的哪支腳，或輸入埠
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        enum From<'a> {
            Cell(&'a str, &'a str),
            Port(&'a str),
        }
        let mut driver: HashMap<u64, From> = HashMap::new();
        for (name, p) in ports.iter().filter(|(_, p)| p["direction"] != "output") {
            for b in bits_of(&p["bits"]) {
                if let Bit::Net(n) = b {
                    driver.entry(n).or_insert(From::Port(name));
                }
            }
        }
        for (name, c) in cells {
            for (pin, v) in object(&c["connections"]) {
                if !is_output(&self.mods, c, pin) {
                    continue;
                }
                for b in bits_of(v) {
                    if let Bit::Net(n) = b {
                        driver.entry(n).or_insert(From::Cell(name, pin));
                    }
                }
            }
        }
        let sources = |bits: &[Bit]| -> Vec<From> {
            let mut out = vec![];
            let mut seen = HashSet::new();
            for b in bits {
                if let Bit::Net(n) = b {
                    if let Some(&f) = driver.get(n) {
                        if seen.insert(f) {
                            out.push(f);
                        }
                    }
                }
            }
            out
        };
        let inputs = |cell: &str| -> Vec<From> {
            let c = &cells[cell];
            let bits: Vec<Bit> = (object(&c["connections"]).iter())
                .filter(|(pin, _)| !is_output(&self.mods, c, pin))
                .flat_map(|(_, v)| bits_of(v))
                .take(MAX_BITS)
                .collect();
            sources(&bits)
        };
        let ty_of = |cell: &str| cells[cell]["type"].as_str().unwrap_or("?");

        // 由近到遠展開。起點自己是暫存器就展開它，其他暫存器停在那裡
        let start = sources(&want);
        // 沒有來源的點（固定 0／1、沒人推）照樣畫出來；網表裡沒有的線才是找不到
        if start.is_empty() {
            let known: HashSet<Bit> = (ports.values().map(|p| &p["bits"]))
                .chain((cells.values()).flat_map(|c| object(&c["connections"]).values()))
                .flat_map(bits_of)
                .collect();
            if (want.iter()).any(|b| matches!(b, Bit::Net(_)) && !known.contains(b)) {
                return Err(GONE.into());
            }
        }
        let mut picked: Vec<&str> = vec![];
        let mut inside: HashSet<&str> = HashSet::new();
        let mut edge: HashSet<From> = start.iter().copied().collect();
        let mut todo: VecDeque<(From, bool)> = start.iter().map(|&f| (f, true)).collect();
        while let Some((from, root)) = todo.pop_front() {
            let From::Cell(cell, _) = from else { continue };
            if inside.contains(cell) {
                edge.remove(&from);
                continue;
            }
            if !root && holds(ty_of(cell)) {
                continue;
            }
            let next: Vec<From> = inputs(cell)
                .into_iter()
                .filter(|f| {
                    !edge.contains(f) && !matches!(f, From::Cell(c, _) if inside.contains(c))
                })
                .collect();
            // 起點至少畫一顆；其他的放得下才展開（很寬的匯流排有幾千個來源）
            if (!root || !picked.is_empty()) && picked.len() + edge.len() + next.len() > MAX_CONE {
                continue;
            }
            inside.insert(cell);
            picked.push(cell);
            edge.remove(&from);
            // 自己推自己的（回授）不用再切一次
            for f in next {
                if !matches!(f, From::Cell(c, _) if c == cell) {
                    edge.insert(f);
                    todo.push_back((f, false));
                }
            }
        }

        let names = net_names(m);
        let mut new_ports = Object::new();
        let mut back: HashMap<String, String> = HashMap::new();
        // 切口照 picked 用到的順序做，結果才固定
        let mut cut: Vec<From> = vec![];
        let used = (start.iter().copied()).chain(picked.iter().flat_map(|c| inputs(c)));
        for f in used {
            let outside = !matches!(f, From::Cell(c, _) if inside.contains(c));
            if outside && !cut.contains(&f) {
                cut.push(f);
            }
        }
        // 真的輸入埠先放，切口的名字撞到時讓切口改名
        cut.sort_by_key(|f| !matches!(f, From::Port(_)));
        for f in cut {
            match f {
                From::Port(p) => {
                    new_ports.insert(p.into(), ports[p].clone());
                }
                From::Cell(c, pin) => {
                    let bits = bits_of(&cells[c]["connections"][pin]);
                    let register = holds(ty_of(c));
                    let base = match names.of(&bits) {
                        Some(n) => n,
                        None if register => c.to_string(),
                        None => format!("{}的 {pin}", classify(ty_of(c)).1),
                    };
                    let base = if register {
                        format!("{}（暫存器）", brief(&base))
                    } else {
                        format!("{} …", brief(&base))
                    };
                    let name = unique(&new_ports, &base);
                    back.insert(name.clone(), key_of(&bits));
                    new_ports.insert(
                        name,
                        serde_json::json!({"direction": "input", "bits": json_bits(&bits)}),
                    );
                }
            }
        }
        let label = (ports.iter())
            .find(|(_, p)| p["direction"] == "output" && bits_of(&p["bits"]) == want)
            .map(|(n, _)| n.as_str())
            .or_else(|| names.whole.get(&want).copied())
            .unwrap_or("看這裡");
        let name = unique(&new_ports, &brief(label));
        new_ports.insert(
            name,
            serde_json::json!({"direction": "output", "bits": json_bits(&want)}),
        );
        let new_cells: Object = (picked.iter())
            .map(|&c| (c.to_string(), cells[c].clone()))
            .collect();
        let shown: HashSet<Bit> = (new_ports.values().map(|p| &p["bits"]))
            .chain((new_cells.values()).flat_map(|c| object(&c["connections"]).values()))
            .flat_map(bits_of)
            .collect();
        let new_names: Object = (object(&m["netnames"]).iter())
            .filter(|(_, w)| bits_of(&w["bits"]).iter().all(|b| shown.contains(b)))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // 接腳排在節點最前面、順序跟 ports 一樣：照順序對回切口，不靠縮短過的名字
        let goes: Vec<Option<Go>> = (new_ports.keys())
            .map(|n| back.get(n).map(|k| Go::Back(k.clone())))
            .collect();
        let mut part = Object::new();
        part.insert("ports".into(), Value::Object(new_ports));
        part.insert("cells".into(), Value::Object(new_cells));
        part.insert("netnames".into(), Value::Object(new_names));
        let mut read = read(&self.mods, &Value::Object(part))?;
        for (n, go) in read.nodes.iter_mut().zip(goes) {
            n.go = go;
        }
        layout(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2 位元計數器：q ← q+1（rst 時 0）
    const COUNTER: &str = r#"{"modules":{"c":{"attributes":{"top":"1"},"ports":{
      "clk":{"direction":"input","bits":[2]},"rst":{"direction":"input","bits":[3]},
      "q":{"direction":"output","bits":[4,5]}},
      "cells":{
      "$add$1":{"type":"$add","port_directions":{"A":"input","B":"input","Y":"output"},
        "connections":{"A":[4,5],"B":["1","0"],"Y":[6,7]},"attributes":{"src":"/work/c.sv:7.10-7.15"}},
      "$mux$2":{"type":"$mux","port_directions":{"A":"input","B":"input","S":"input","Y":"output"},
        "connections":{"A":[6,7],"B":["0","0"],"S":[3],"Y":[8,9]},"attributes":{"src":"/work/c.sv:7.1-7.2|/work/c.sv:8.1-8.2"}},
      "$dff$3":{"type":"$dff","port_directions":{"CLK":"input","D":"input","Q":"output"},
        "connections":{"CLK":[2],"D":[8,9],"Q":[4,5]}}},
      "netnames":{"q":{"hide_name":0,"bits":[4,5]}}}}}"#;

    fn get<'a>(c: &'a Circuit, ty: &str) -> (usize, &'a Instance) {
        c.view
            .instances
            .iter()
            .enumerate()
            .find(|(_, i)| i.symbol == ty)
            .unwrap()
    }

    #[test]
    fn 左到右_正反器在邏輯右邊_回授走下面() {
        let c = parse(COUNTER).unwrap();
        let (add, mux, ff) = (get(&c, "$add").1, get(&c, "$mux").1, get(&c, "$dff").1);
        assert!(add.bbox.x2 < mux.bbox.x1 && mux.bbox.x2 < ff.bbox.x1);
        let q = c
            .view
            .nets
            .iter()
            .find(|n| n.name.as_deref() == Some("q（2 位元）"))
            .unwrap();
        let low = q.wires.iter().map(|w| w[1].max(w[3])).fold(0.0, f64::max);
        assert!(
            low > ff.bbox.y2 && low > add.bbox.y2,
            "回授線要繞到元件下面"
        );
        // 給 Natasha 的字：腳名跟圖上一樣（0、1），接死的常數不能說成沒接
        let s = crate::chip_text::schematic(&c.view, None, None, 9_000);
        assert!(s.contains("1 固定接 2'b00、S→rst"), "{s}");
        assert!(!s.contains("沒接"), "{s}");
        // 加法器、正反器、輸出接腳在同一條網路
        assert_eq!(q.pins.len(), 3);
        // 點導線、停元件、原始碼位置
        let w = q.wires[0];
        assert!(c
            .view
            .net_at((w[0] + w[2]) / 2.0, (w[1] + w[3]) / 2.0, 1.0)
            .is_some());
        let (i, a) = get(&c, "$add");
        assert_eq!(
            c.view
                .instance_at(a.bbox.x1 + 1.0, a.bbox.y1 + 1.0)
                .unwrap()
                .symbol,
            "$add"
        );
        assert_eq!(
            c.src[i],
            Some(Src {
                file: "c.sv".into(),
                line: 7
            })
        );
        assert_eq!(c.src[get(&c, "$mux").0].as_ref().unwrap().line, 7);
    }

    #[test]
    fn 元件不重疊_線都是直角() {
        let c = parse(COUNTER).unwrap();
        let v = &c.view.instances;
        for (i, a) in v.iter().enumerate() {
            for b in &v[i + 1..] {
                let (a, b) = (a.bbox, b.bbox);
                assert!(a.x2 <= b.x1 || b.x2 <= a.x1 || a.y2 <= b.y1 || b.y2 <= a.y1);
            }
        }
        for n in &c.view.nets {
            assert!(!n.wires.is_empty());
            assert!(n.wires.iter().all(|w| w[0] == w[2] || w[1] == w[3]));
        }
    }

    #[test]
    fn 常數和只取幾位元寫在腳邊_多來源拼接() {
        let j = r#"{"modules":{"m":{"ports":{
          "a":{"direction":"input","bits":[2,3,4,5]},"b":{"direction":"input","bits":[6]},
          "y":{"direction":"output","bits":[5,6]},"z":{"direction":"output","bits":[3,4,5,"0"]}},
          "cells":{},"netnames":{}}}}"#;
        let c = parse(j).unwrap();
        let words: Vec<&str> = c
            .view
            .shapes
            .iter()
            .filter_map(|s| {
                if let Shape::Text { text, .. } = s {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert!(words.contains(&"{1'b0,[3:1]}"), "{words:?}");
        assert!(c.view.instances.iter().any(|i| i.symbol == "concat"));
        assert_eq!(
            constant(&[
                Bit::Const('1'),
                Bit::Const('0'),
                Bit::Const('1'),
                Bit::Const('1'),
                Bit::Const('1')
            ]),
            "5'h1D"
        );
    }

    #[test]
    fn 不同網路的線不疊在一起() {
        // 真的 adder 範例（兩個 4 位元子模組、輸出拼成 8 位元）：原本 s0、s1 的橫線疊成一段
        let j = r#"{"modules":{"top":{"attributes":{"top":"1"},"ports":{"x":{"direction":"input","bits":[2,3,4,5,6,7,8,9]},"y":{"direction":"input","bits":[10,11,12,13,14,15,16,17]},"c_in":{"direction":"input","bits":[18]},"s":{"direction":"output","bits":[19,20,21,22,23,24,25,26]},"c_out":{"direction":"output","bits":[27]}},"cells":{"a0":{"type":"adder4","port_directions":{"c_in":"input","c_out":"output","s":"output","x":"input","y":"input"},"connections":{"c_in":[18],"c_out":[28],"s":[19,20,21,22],"x":[2,3,4,5],"y":[10,11,12,13]}},"a1":{"type":"adder4","port_directions":{"c_in":"input","c_out":"output","s":"output","x":"input","y":"input"},"connections":{"c_in":[28],"c_out":[27],"s":[23,24,25,26],"x":[6,7,8,9],"y":[14,15,16,17]}}},"netnames":{"c0":{"hide_name":0,"bits":[28]},"c_in":{"hide_name":0,"bits":[18]},"c_out":{"hide_name":0,"bits":[27]},"s":{"hide_name":0,"bits":[19,20,21,22,23,24,25,26]},"s0":{"hide_name":0,"bits":[19,20,21,22]},"s1":{"hide_name":0,"bits":[23,24,25,26]},"x":{"hide_name":0,"bits":[2,3,4,5,6,7,8,9]},"y":{"hide_name":0,"bits":[10,11,12,13,14,15,16,17]}}}}}"#;
        assert_eq!(overlaps(&parse(j).unwrap().view), 0);
        assert_eq!(overlaps(&parse(COUNTER).unwrap().view), 0);
    }

    #[test]
    fn 壞檔和太大回一句話() {
        for bad in [
            "",
            "not json",
            "{}",
            r#"{"modules":{}}"#,
            r#"{"modules":[1]}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        // 欄位型別亂給不 panic
        let _ = parse(
            r#"{"modules":{"m":{"ports":{"a":5},"cells":{"c":{"type":7,"connections":{"A":"x"}}},"netnames":3}}}"#,
        );
        let cells: Vec<String> = (0..201)
            .map(|i| format!(r#""c{i}":{{"type":"$not","connections":{{}}}}"#))
            .collect();
        let j = format!(
            r#"{{"modules":{{"m":{{"cells":{{{}}}}}}}}}"#,
            cells.join(",")
        );
        assert!(parse(&j).unwrap_err().contains("201"));
    }

    /// `a` 的 k 個 1 位元輸出一對一接到 `b`，中間可以再串一條 NOT 把兩邊隔遠
    fn wide(k: usize, nots: usize) -> String {
        let pins = |p: &str, dir: &str, extra: &str, bit: usize| {
            let names: Vec<String> = (0..k).map(|i| format!(r#""{p}{i}":"{dir}""#)).collect();
            let conns: Vec<String> = (0..k)
                .map(|i| format!(r#""{p}{i}":[{}]"#, bit + i))
                .collect();
            format!(
                r#"{{"type":"m","port_directions":{{{}{extra}}},"connections":{{{}"#,
                names.join(","),
                conns.join(",")
            )
        };
        let mut cells = vec![format!(
            r#""a":{},"z":[2]}}}}"#,
            pins("o", "output", r#","z":"output""#, 10)
        )];
        for i in 0..nots {
            let (from, to) = (if i == 0 { 2 } else { 100_000 + i }, 100_001 + i);
            cells.push(format!(
                r#""n{i}":{{"type":"$not","port_directions":{{"A":"input","Y":"output"}},"connections":{{"A":[{from}],"Y":[{to}]}}}}"#
            ));
        }
        let last = if nots == 0 { 2 } else { 100_000 + nots };
        cells.push(format!(
            r#""b":{},"z":[{last}]}}}}"#,
            pins("i", "input", r#","z":"input""#, 10)
        ));
        format!(
            r#"{{"modules":{{"top":{{"cells":{{{}}}}}}}}}"#,
            cells.join(",")
        )
    }

    #[test]
    fn 線太多回一句話_不會算很久() {
        let start = std::time::Instant::now();
        // 上限內最寬的：畫得出來
        assert_eq!(parse(&wide(700, 0)).unwrap().view.nets.len(), 701);
        for (k, nots) in [(5000, 0), (10_000, 190), (700, 190)] {
            assert!(parse(&wide(k, nots))
                .unwrap_err()
                .contains("看元件清單就好"));
        }
        // 一個輸入接幾萬位元常數
        let zeros = vec![r#""0""#; 40_000].join(",");
        let j = format!(
            r#"{{"modules":{{"m":{{"cells":{{"c":{{"type":"m","port_directions":{{"A":"input"}},"connections":{{"A":[{zeros}]}}}}}}}}}}}}"#
        );
        assert!(parse(&j).is_ok());
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    #[test]
    fn 名字裡有_dff_latch_的使用者模組照方塊畫() {
        for ty in ["sync_2dff", "latch_ctrl", r"$paramod\\sync_2dff\\W=8"] {
            let cell = format!(r#"{{"type":"{ty}","connections":{{}}}}"#);
            let j = [r#"{"modules":{"m":{"cells":{"u0":"#, &cell, "}}}}"].concat();
            let c = parse(&j).unwrap();
            let name = &c.view.instances[0].name;
            assert!(name.starts_with("u0（") && name.contains('_'), "{name}");
        }
        for (ty, name) in [
            ("$adff", "正反器"),
            ("$_DFF_P_", "正反器"),
            ("$dlatch", "閂鎖器"),
        ] {
            assert_eq!(classify(ty), (Look::Ff, name.to_string(), false), "{ty}");
        }
        assert_eq!(
            repeats(&["[7]", "[7]", "[7]", "[6:0]"].map(String::from)),
            ["{3{[7]}}", "[6:0]"]
        );
        assert_eq!(short(&"長".repeat(100)).chars().count(), MAX_NAME + 1);
    }

    #[test]
    fn 自己繞自己的組合邏輯不會卡住() {
        let j = r#"{"modules":{"m":{"ports":{"y":{"direction":"output","bits":[3]}},"cells":{
          "n1":{"type":"$not","port_directions":{"A":"input","Y":"output"},"connections":{"A":[3],"Y":[2]}},
          "n2":{"type":"$not","port_directions":{"A":"input","Y":"output"},"connections":{"A":[2],"Y":[3]}}}}}}"#;
        assert_eq!(parse(j).unwrap().view.instances.len(), 3);
    }

    /// top：兩個暫存器中間一串 NOT，外加一個子模組
    fn design(nots: usize) -> String {
        let mut cells = vec![
            r#""ra":{"type":"$dff","port_directions":{"CLK":"input","D":"input","Q":"output"},"connections":{"CLK":[2],"D":[3],"Q":[4]}}"#.to_string(),
            r#""u1":{"type":"leaf","port_directions":{"a":"input","y":"output"},"connections":{"a":[4],"y":[100]}}"#.to_string(),
        ];
        for i in 0..nots {
            cells.push(format!(
                r#""n{i}":{{"type":"$not","port_directions":{{"A":"input","Y":"output"}},"connections":{{"A":[{}],"Y":[{}]}}}}"#,
                100 + i,
                101 + i
            ));
        }
        let end = 100 + nots;
        cells.push(format!(
            r#""rb":{{"type":"$dff","port_directions":{{"CLK":"input","D":"input","Q":"output"}},"connections":{{"CLK":[2],"D":[{end}],"Q":[5]}}}}"#
        ));
        format!(
            r#"{{"modules":{{"leaf":{{"ports":{{"a":{{"direction":"input","bits":[2]}},"y":{{"direction":"output","bits":[3]}}}},"cells":{{}}}},
            "top":{{"attributes":{{"top":"1"}},"ports":{{"clk":{{"direction":"input","bits":[2]}},"d":{{"direction":"input","bits":[3]}},"q":{{"direction":"output","bits":[5]}}}},
            "cells":{{{}}},"netnames":{{"qa":{{"bits":[4]}},"qb":{{"bits":[5]}}}}}}}}}}"#,
            cells.join(",")
        )
    }

    #[test]
    fn 模組清單和點進子模組() {
        let d = Design::read(&design(2)).unwrap();
        let m = d.modules();
        assert_eq!((m[0].name.as_str(), m[0].top, m[0].items), ("top", true, 8));
        assert_eq!(m[1].name, "leaf");
        let c = d.draw("top").unwrap();
        assert!(c.go.contains(&Some(Go::Module("leaf".into()))));
        assert_eq!(c.go.len(), c.view.instances.len());
        assert_eq!(d.draw("leaf").unwrap().view.instances.len(), 2);
        assert!(d.draw("nope").is_err());
    }

    // mutation：匯流排裡的一位又退回內部代號
    #[test]
    fn 匯流排裡的一位寫得出名字() {
        let m: Value = serde_json::from_str(
            r#"{"netnames":{"F":{"bits":[4,5,6,7]},"u.long.F":{"bits":[4,5,6,7]},"R":{"bits":[8,9],"offset":4,"upto":1},"$x":{"bits":[10]}}}"#,
        )
        .unwrap();
        let names = net_names(&m);
        let of = |b: &[u64]| names.of(&b.iter().map(|&n| Bit::Net(n)).collect::<Vec<_>>());
        assert_eq!(of(&[5]).as_deref(), Some("F[1]"));
        assert_eq!(of(&[5, 6]).as_deref(), Some("F[2:1]"));
        assert_eq!(of(&[8]).as_deref(), Some("R[5]"));
        assert_eq!(of(&[10]), None);
        // 不連續、超過尾巴
        assert_eq!(of(&[5, 7]), None);
        assert_eq!(of(&[7, 8]), None);
    }

    #[test]
    fn 往回看到暫存器為止() {
        let d = Design::read(&design(3)).unwrap();
        let p = d.points("top").unwrap();
        let labels: Vec<&str> = p.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, ["q", "qa", "qb"]);
        // 從 q：起點那顆 rb 展開，經過三個 NOT 和子模組，停在上一個暫存器 ra
        let c = d.cone("top", &p[0].key).unwrap();
        let names: Vec<&str> = c.view.instances.iter().map(|i| i.name.as_str()).collect();
        assert!(
            names.contains(&"qa（暫存器）") && names.contains(&"clk"),
            "{names:?}"
        );
        let count = |s: &str| c.view.instances.iter().filter(|i| i.symbol == s).count();
        assert_eq!((count("$not"), count("$dff"), count("leaf")), (3, 1, 1));
        assert!(!names.contains(&"d"));
        // 再往回：ra 展開，到輸入為止
        let back = c.go.iter().find_map(|g| match g {
            Some(Go::Back(k)) => Some(k.clone()),
            _ => None,
        });
        let c = d.cone("top", &back.unwrap()).unwrap();
        let names: Vec<&str> = c.view.instances.iter().map(|i| i.name.as_str()).collect();
        assert!(names.contains(&"d") && names.contains(&"clk"), "{names:?}");
        assert!(c.go.iter().all(Option::is_none));
    }

    #[test]
    fn 太大的層整層不畫_往回看一段一段畫() {
        let d = Design::read(&design(5000)).unwrap();
        assert!(d.draw("top").is_err());
        let mut key = d.points("top").unwrap().pop().unwrap().key;
        for _ in 0..3 {
            let c = d.cone("top", &key).unwrap();
            let n = c.view.instances.len();
            assert!((50..=MAX_CONE + 2).contains(&n), "{n}");
            key = (c.go.iter())
                .find_map(|g| match g {
                    Some(Go::Back(k)) => Some(k.clone()),
                    _ => None,
                })
                .unwrap();
        }
        for bad in ["", "x9", "n999999", "n", &"n1,".repeat(MAX_BITS + 1)] {
            assert!(d.cone("top", bad).is_err());
        }
    }

    // 審查抓到的：長名字撞在一起、固定值的輸出點了說找不到
    #[test]
    fn 長名字分得開_固定值照樣畫() {
        let long = "u_core.u_alu.u_stage.".repeat(4);
        let ff = |n: u32| {
            format!(
                r#"{{"type":"$dff","port_directions":{{"CLK":"input","D":"input","Q":"output"}},"connections":{{"CLK":[2],"D":[3],"Q":[{n}]}}}}"#
            )
        };
        let j = format!(
            r#"{{"modules":{{"m":{{"ports":{{"y":{{"direction":"output","bits":[12]}},"oe":{{"direction":"output","bits":["0","0"]}},"nc":{{"direction":"output","bits":[30]}}}},
            "cells":{{"r0":{},"r1":{},"g":{{"type":"$and","port_directions":{{"A":"input","B":"input","Y":"output"}},"connections":{{"A":[10],"B":[11],"Y":[12]}}}}}},
            "netnames":{{"{long}aaa":{{"bits":[10]}},"{long}bbb":{{"bits":[11]}}}}}}}}}}"#,
            ff(10),
            ff(11)
        );
        let d = Design::read(&j).unwrap();
        let c = d.cone("m", "n12").unwrap();
        let mut backs: Vec<(&str, &str)> = (c.view.instances.iter().zip(&c.go))
            .filter_map(|(i, g)| match g {
                Some(Go::Back(k)) => Some((i.name.as_str(), k.as_str())),
                _ => None,
            })
            .collect();
        backs.sort_by_key(|b| b.1);
        assert_eq!((backs[0].1, backs[1].1), ("n10", "n11"), "{backs:?}");
        assert!(
            backs[0].0.contains("aaa") && backs[1].0.contains("bbb"),
            "{backs:?}"
        );
        for p in d.points("m").unwrap() {
            assert!(d.cone("m", &p.key).is_ok(), "{}", p.label);
        }
        assert!(d.cone("m", "n999").is_err() && d.cone("m", "x9").is_err());
    }
}
