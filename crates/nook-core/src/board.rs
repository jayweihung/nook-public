//! 會亮的板子（#1147）：從波形檔看出哪條訊號接哪種零件，和某一刻每個零件的值。
//! 畫由 nook-draw 的 `board::Board` 做（core 不依賴 nook-draw），桌面、手機一對一換過去。
//! 配不準的不出現：分不出哪條是輸入、哪條是輸出的檔就沒有板子，不亂接。

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use wellen::{SignalRef, VarDirection, VarType};

use crate::api::lenient;
use crate::wave::{sig_at, Module, SigId, Wave};

/// 一塊板子最多幾個零件（再多一眼看不完）：開關和燈都照檔裡的順序取前面的，兩邊至少各留一半的位置
pub const MAX_PARTS: usize = 12;
/// 一排最多幾顆燈；更寬的（記憶體、註解字串）不放
pub const MAX_BITS: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Led,
    Leds,
    Switch,
    SevenSeg,
    Traffic,
    /// 掃描螢幕（VGA 那種一行一行畫的）：`sigs` 依序是 x、y、亮不亮、hsync、vsync（後兩條 0＝同步中）。
    /// 左上角 `width`×`height` 格是看得到的，含外圍空白區一共 `cols`×`rows`
    Screen {
        width: u32,
        height: u32,
        cols: u32,
        rows: u32,
    },
}

/// 螢幕連空白區最多幾格寬、高（真的 640×480 畫不成一格一格）
const SCREEN_MAX: (u32, u32) = (48, 32);

/// 一個零件接到哪裡：`sigs` 高位在前，每條取 `take` 位（從最低位算起；None 是整條）
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub kind: Kind,
    pub name: String,
    pub sigs: Vec<SigId>,
    pub take: Option<u32>,
}

/// 剛開檔先勾幾條
const FIRST_ROWS: usize = 8;

/// 範例自己說好的板子（後端 `GET /eda/examples/{id}` 的 `board`）：訊號寫完整路徑
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Spec {
    /// 哪個波形檔
    pub wave: String,
    #[serde(deserialize_with = "lenient")]
    pub parts: Vec<Part>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Part {
    /// switch、button、led、leds、traffic、seg7、screen
    pub kind: String,
    pub name: String,
    pub sig: String,
    /// 紅綠燈：red、yellow、green 各接哪條；螢幕：x、y、on、hsync、vsync
    pub sigs: HashMap<String, String>,
    /// 螢幕看得到的寬、高
    pub width: u32,
    pub height: u32,
    /// 螢幕含空白區一行幾拍、一個畫面幾行
    pub cols: u32,
    pub rows: u32,
}

/// 播放最多走幾步：變化更多的（時脈接在開關上）一次跳一段，不然播幾分鐘燈都還沒動
pub const PLAY_STEPS: u64 = 60;

/// 判斷要用的一條訊號
struct Pin<'a> {
    id: SigId,
    name: &'a str,
    width: u32,
    out: bool,
}

/// 時脈一直在跳，當開關沒有意義
fn is_clock(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(n.as_str(), "clk" | "clock" | "ck" | "tick")
        || n.ends_with("_clk")
        || n.ends_with("clock")
}

/// 名字像測試平台：tb、adder_tb、tb_adder、test_adder、testbench
fn like_bench(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    (n.split('_')).any(|p| p.starts_with("tb") || p.ends_with("tb"))
        || n.contains("testbench")
        || n.starts_with("test")
        || n.ends_with("_test")
}

/// 這層是測試平台嗎：`reg` 是餵進去的、`wire` 是接出來的，只在那層成立，設計自己的 `reg` 常常是輸出。
/// 名字看得出來的算；最外層的還看是不是自己產生時脈（時脈只有 `reg`）、檔名像不像（範例的測試平台叫 Top）
fn is_bench(w: &Wave, m: &Module, file: &str) -> bool {
    let above = |a: &Module| (m.path.strip_prefix(&*a.path)).is_some_and(|r| r.starts_with('.'));
    if w.tree().iter().any(above) {
        return false;
    }
    let clock = |ty: VarType| {
        (m.signals.iter())
            .filter(|s| s.width == 1 && is_clock(&s.name))
            .any(|s| w.pin(s.id).is_some_and(|p| p.1 == ty))
    };
    let stem = file.rsplit_once('.').map_or(file, |f| f.0);
    match m.path.rsplit_once('.') {
        Some((_, name)) => like_bench(name),
        None if like_bench(&m.path) => true,
        None if clock(VarType::Wire) => false,
        None => clock(VarType::Reg) || like_bench(stem),
    }
}

/// 這個檔接得出什麼板子；接不出來是空的。`file` 是檔名；範例自己說好的（`spec`）先照它，照不出來才自己配
pub fn slots(w: &Wave, file: &str, spec: Option<&Spec>) -> Vec<Slot> {
    let said: Vec<Slot> = (spec.filter(|s| s.wave == file).into_iter())
        .flat_map(|s| s.parts.iter().filter_map(|p| said(w, p)))
        .take(MAX_PARTS)
        .collect();
    if !said.is_empty() {
        return said;
    }
    let mut tree: Vec<&Module> = w.tree().iter().collect();
    // 淺的先看：最外面那層才是使用者碰得到的接腳
    tree.sort_by_key(|m| m.path.matches('.').count());
    if let Some(s) = tree.iter().find_map(|m| tiny_tapeout(m)) {
        return s;
    }
    tree.iter()
        .find_map(|m| by_pins(w, m, file))
        .unwrap_or_default()
}

/// 剛開檔先勾哪幾條：最上層有訊號的模組，照因果排——時脈、重設、輸入、輸出（同板子的順序），
/// 其餘照檔裡的順序，最多 [`FIRST_ROWS`] 條。`said` 是畫面上「看哪裡」那段：裡面點名的訊號一定要在，
/// 最上層沒有就往裡面找（紅綠燈的 state、counter），不然照著看會找不到
pub fn first_rows(w: &Wave, slots: &[Slot], said: &str) -> Vec<SigId> {
    let Some(m) = w.tree().iter().find(|m| !m.signals.is_empty()) else {
        return vec![];
    };
    let line = |id: SigId| w.pin(id).map(|p| p.0);
    let on: Vec<_> = (slots.iter().flat_map(|s| &s.sigs))
        .map(|&s| line(s))
        .collect();
    let mut l: Vec<_> = m.signals.iter().collect();
    l.sort_by_key(|s| {
        let reset = |p: &str| p.starts_with("rst") || p.starts_with("reset") || p == "nrst";
        if s.width == 1 && is_clock(&s.name) {
            0
        } else if s.width == 1 && s.name.to_ascii_lowercase().split('_').any(reset) {
            1
        } else {
            (on.iter().position(|&x| x == line(s.id))).map_or(usize::MAX, |i| i + 2)
        }
    });
    let words: HashSet<&str> = said
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .collect();
    let named = |n: &str| words.contains(n);
    // 單一個字母只認最上層的：「OPCODE 是 c」的 c 是數值，裡面剛好有一條叫 c 的不算
    for x in w.tree().iter().flat_map(|m| &m.signals) {
        if x.name.len() > 1 && named(&x.name) && !l.iter().any(|y| y.name == x.name) {
            l.push(x);
        }
    }
    let mut room = FIRST_ROWS.saturating_sub(l.iter().filter(|s| named(&s.name)).count());
    l.retain(|s| {
        let fits = room > 0;
        named(&s.name) || {
            room = room.saturating_sub(1);
            fits
        }
    });
    l.iter().take(FIRST_ROWS).map(|s| s.id).collect()
}

/// 範例說好的一個零件；檔裡沒有那條訊號、太寬、沒看過的零件都略過
fn said(w: &Wave, p: &Part) -> Option<Slot> {
    let find = |n: &str| sig_at(w.tree(), n).filter(|&s| (1..=MAX_BITS).contains(&w.width(s)));
    let (kind, sigs) = match p.kind.as_str() {
        "traffic" => {
            let lamp = |k| find(p.sigs.get(k)?).filter(|&s| w.width(s) == 1);
            let sigs = vec![lamp("red")?, lamp("yellow")?, lamp("green")?];
            (Kind::Traffic, sigs)
        }
        "screen" => {
            let fits = |v: u32, all: u32, max| (1..=all).contains(&v) && all <= max;
            if !fits(p.width, p.cols, SCREEN_MAX.0) || !fits(p.height, p.rows, SCREEN_MAX.1) {
                return None;
            }
            let sig = |k| find(p.sigs.get(k)?);
            let bit = |k| sig(k).filter(|&s| w.width(s) == 1);
            let sigs = vec![
                sig("x")?,
                sig("y")?,
                bit("on")?,
                bit("hsync")?,
                bit("vsync")?,
            ];
            let kind = Kind::Screen {
                width: p.width,
                height: p.height,
                cols: p.cols,
                rows: p.rows,
            };
            (kind, sigs)
        }
        k => {
            let s = find(&p.sig)?;
            let kind = match (k, w.width(s)) {
                // 按鈕也畫成開關：這裡是看，不是按
                ("switch" | "button", _) => Kind::Switch,
                ("seg7", 7) => Kind::SevenSeg,
                ("led" | "leds" | "seg7", 1) => Kind::Led,
                ("led" | "leds" | "seg7", _) => Kind::Leds,
                _ => return None,
            };
            (kind, vec![s])
        }
    };
    Some(Slot {
        kind,
        name: p.name.clone(),
        sigs,
        take: None,
    })
}

/// Tiny Tapeout 的專案接腳都一樣：8 個開關、8 顆燈，下面 7 條同時接七段顯示器（早期兩梯叫 io_in、io_out）
fn tiny_tapeout(m: &Module) -> Option<Vec<Slot>> {
    let find = |n: &str| {
        (m.signals.iter())
            .find(|s| s.width == 8 && s.name == n)
            .map(|s| s.id)
    };
    let pair = |a: &'static str, b: &'static str| Some((find(a)?, find(b)?, a, b));
    let (i, o, ni, no) = pair("ui_in", "uo_out").or_else(|| pair("io_in", "io_out"))?;
    let slot = |kind, name: &str, sig, take| Slot {
        kind,
        name: name.into(),
        sigs: vec![sig],
        take,
    };
    Some(vec![
        slot(Kind::Switch, &format!("輸入 {ni}"), i, None),
        slot(Kind::Leds, &format!("輸出 {no}"), o, None),
        slot(Kind::SevenSeg, "七段顯示", o, Some(7)),
    ])
}

/// 照接腳方向配：有寫 input／output 的照寫的；VCD 沒寫，只有測試平台那層（[`is_bench`]）分得出來，
/// 而且要真的接到下一層模組，不收計錯數、期望值那些
fn by_pins(w: &Wave, m: &Module, file: &str) -> Option<Vec<Slot>> {
    // 下一層把這條叫什麼
    let mut below: HashMap<SignalRef, Vec<&str>> = HashMap::new();
    // Icarus 常把上下兩層的同一條線寫成不同代號：緊接的下一層同名同寬也算接到
    let mut same: HashSet<(&str, u32)> = HashSet::new();
    for x in w.tree() {
        let Some(rest) = (x.path.strip_prefix(m.path.as_str())).and_then(|r| r.strip_prefix('.'))
        else {
            continue;
        };
        for s in &x.signals {
            if let Some((sig, ..)) = w.pin(s.id) {
                below.entry(sig).or_default().push(&s.name);
            }
            if !rest.contains('.') {
                same.insert((&s.name, s.width));
            }
        }
    }
    // 測試平台用 assign 接進去的輸入也是 `wire`，看得出來的不當輸出
    let fed = |n: &&str| {
        let n = n.to_ascii_lowercase();
        n.ends_with("_in") || n.ends_with("_i") || n.starts_with("in_") || n.starts_with("i_")
    };
    let bench = is_bench(w, m, file);
    let pins: Vec<Pin> = (m.signals.iter())
        .filter(|s| (1..=MAX_BITS).contains(&s.width) && !is_clock(&s.name))
        .filter_map(|s| {
            let (sig, ty, dir) = w.pin(s.id)?;
            let named = same.contains(&(s.name.as_str(), s.width));
            let joined = named || below.contains_key(&sig);
            let out = match (dir, ty) {
                (VarDirection::Input, _) => false,
                (VarDirection::Output, _) => true,
                (_, VarType::Reg) if bench && joined => false,
                (_, VarType::Wire) if bench && joined => {
                    let names = below.get(&sig).into_iter().flatten();
                    if names.chain([&s.name.as_str()]).any(fed) {
                        return None;
                    }
                    true
                }
                _ => return None,
            };
            Some(Pin {
                id: s.id,
                name: &s.name,
                width: s.width,
                out,
            })
        })
        .collect();
    // 只有一邊的多半是分不出方向（全部寫成 wire）：不配
    if !pins.iter().any(|p| p.out) || pins.iter().all(|p| p.out) {
        return None;
    }
    let mut slots: Vec<Slot> = (pins.iter().filter(|p| !p.out))
        .map(|p| Slot {
            kind: Kind::Switch,
            name: p.name.into(),
            sigs: vec![p.id],
            take: None,
        })
        .collect();
    let light = |names: &[&str]| {
        (pins.iter())
            .find(|p| p.out && p.width == 1 && names.iter().any(|n| p.name.eq_ignore_ascii_case(n)))
    };
    let lamp = (|| {
        Some([
            light(&["red"])?.id,
            light(&["yellow", "amber"])?.id,
            light(&["green"])?.id,
        ])
    })();
    if let Some(ids) = lamp {
        slots.push(Slot {
            kind: Kind::Traffic,
            name: "紅綠燈".into(),
            sigs: ids.to_vec(),
            take: None,
        });
    }
    let ins = slots.len() - usize::from(lamp.is_some());
    slots.extend(
        (pins.iter())
            .filter(|p| p.out && !lamp.is_some_and(|l| l.contains(&p.id)))
            .map(|p| Slot {
                kind: if p.width == 1 { Kind::Led } else { Kind::Leds },
                name: p.name.into(),
                sigs: vec![p.id],
                take: None,
            }),
    );
    let outs = slots.len() - ins;
    slots.drain(ins.min(MAX_PARTS.saturating_sub(outs).max(MAX_PARTS / 2))..ins);
    slots.truncate(MAX_PARTS);
    Some(slots)
}

impl Slot {
    /// 把各條訊號的位元接起來（都是高位在前）；那一刻還沒有值的補 x。
    /// 螢幕的五條各是各的值，中間隔一個空白
    fn bits(&self, w: &Wave, t: u64) -> String {
        let sep = match self.kind {
            Kind::Screen { .. } => " ",
            _ => "",
        };
        (self.sigs.iter())
            .map(|&s| {
                let (v, n) = (w.bits_at(s, t), w.width(s) as usize);
                let v = v.unwrap_or_else(|| "x".repeat(n));
                let from = self.take.map_or(0, |k| v.len().saturating_sub(k as usize));
                v[from..].to_string()
            })
            .collect::<Vec<_>>()
            .join(sep)
    }
}

/// 每個零件在 `t` 那一刻的值（0、1、x、z，高位在前），順序同 `slots`
pub fn values(w: &mut Wave, slots: &[Slot], t: u64) -> Result<Vec<String>, String> {
    w.load(&ids(slots, None))?;
    Ok(slots.iter().map(|s| s.bits(w, t)).collect())
}

/// 一打開停在哪一刻：開頭常常還沒重設、整塊都是 x，看起來像壞了；往後找板子上每條都有值的第一刻
/// （前 [`PLAY_STEPS`] 個變化內），找不到就從頭。沒人在推的 z 是真的狀態，不用等它
pub fn start(w: &mut Wave, slots: &[Slot], (t0, _): (u64, u64)) -> u64 {
    let ids = ids(slots, None);
    let mut t = t0;
    for _ in 0..=PLAY_STEPS {
        match values(w, slots, t) {
            Ok(v) if v.iter().all(|v| !v.contains('x')) => return t,
            Ok(_) => {}
            Err(_) => return t0,
        }
        match w.edge(&ids, t, true) {
            Ok(Some(next)) => t = next,
            _ => return t0,
        }
    }
    t0
}

/// 板子和狀態圖用到的訊號，不重複（「下一步」跳到其中一條變的地方）
pub fn ids(slots: &[Slot], machine: Option<&crate::fsm::Machine>) -> Vec<SigId> {
    let mut v: Vec<SigId> = slots.iter().flat_map(|s| s.sigs.iter().copied()).collect();
    v.extend(machine.map(|m| m.sig));
    v.sort_unstable();
    v.dedup();
    v
}

/// 播放的下一步：板子上下一個有變化的時刻；變化多於 [`PLAY_STEPS`] 的檔一次至少跳一段，
/// 最後一個變化一定會停到。後面沒有了是 None
pub fn play(
    w: &mut Wave,
    ids: &[SigId],
    from: u64,
    (t0, t1): (u64, u64),
) -> Result<Option<u64>, String> {
    let (mut n, mut t) = (0, t0);
    while n <= PLAY_STEPS {
        let Some(next) = w.edge(ids, t, true)? else {
            break;
        };
        (n, t) = (n + 1, next);
    }
    if n <= PLAY_STEPS {
        return w.edge(ids, from, true);
    }
    let jump = (t1.saturating_sub(t0) / PLAY_STEPS).saturating_sub(1);
    match w.edge(ids, from.saturating_add(jump), true)? {
        Some(t) => Ok(Some(t)),
        None => Ok(w
            .edge(ids, t1.saturating_add(1), false)?
            .filter(|&t| t > from)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(vcd: &str) -> Wave {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("nook-board-{}-{n}.vcd", std::process::id()));
        std::fs::write(&p, vcd).unwrap();
        let w = Wave::open(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        w
    }

    /// 從頭播到停，停在哪些時刻
    fn played(changes: u64) -> Vec<u64> {
        let mut vcd = String::from(
            "$timescale 1ns $end\n$scope module tb $end\n$var reg 1 a a $end\n$upscope $end\n$enddefinitions $end\n#0\n0a\n",
        );
        for i in 1..=changes {
            vcd += &format!("#{}\n{}a\n", i * 10, i % 2);
        }
        let mut w = wave(&vcd);
        let (r, mut t, mut out) = (w.range(), 0, vec![]);
        while let Some(n) = play(&mut w, &[0], t, r).unwrap() {
            t = n;
            out.push(t);
        }
        out
    }

    // mutation：不跳段 → 1003 步；跳過頭就算播完 → 沒停在 10030
    #[test]
    fn 變化少的每個都停_太多的跳著走也停在最後() {
        assert_eq!(played(60), (1..=60).map(|i| i * 10).collect::<Vec<_>>());
        let v = played(1003);
        assert!((50..=61).contains(&v.len()), "{}", v.len());
        assert_eq!(v.last(), Some(&10030));
    }

    fn kinds(s: &[Slot]) -> Vec<(Kind, &str)> {
        s.iter().map(|s| (s.kind, s.name.as_str())).collect()
    }

    const LIGHT: &str = "$timescale 1ns $end
$scope module Top $end
$var wire 1 ! yellow $end
$var wire 1 \" red $end
$var wire 1 # green $end
$var wire 4 * count [3:0] $end
$var wire 1 + other $end
$var reg 1 $ clk $end
$var reg 1 % go $end
$var reg 1 & YEXPECTED $end
$var integer 32 ) errors [31:0] $end
$scope module t $end
$var wire 1 $ clk $end
$var wire 1 % go $end
$var wire 1 \" red $end
$var wire 1 ! yellow $end
$var wire 1 # green $end
$var reg 4 ( count [3:0] $end
$var reg 2 ' state [1:0] $end
$upscope $end
$upscope $end
$enddefinitions $end
#0
1\"
0!
0#
0%
0$
bx (
bx *
0+
#10
1%
0\"
1#
b0101 (
b0101 *
#20
bz1 (
bz1 *
";

    // mutation：不看有沒有接到下一層 → 多出 YEXPECTED、other；不認同名同寬 → 少了 count；時脈不擋 → 多出 clk
    #[test]
    fn 測試平台的接腳配成開關燈和紅綠燈() {
        let mut w = wave(LIGHT);
        let s = slots(&w, "a.vcd", None);
        assert_eq!(
            kinds(&s),
            [
                (Kind::Switch, "go"),
                (Kind::Traffic, "紅綠燈"),
                (Kind::Leds, "count")
            ]
        );
        // 紅黃綠的順序照燈，不照檔裡的順序；那一刻變完之後的值
        assert_eq!(values(&mut w, &s, 0).unwrap(), ["0", "100", "xxxx"]);
        assert_eq!(values(&mut w, &s, 9).unwrap(), ["0", "100", "xxxx"]);
        assert_eq!(values(&mut w, &s, 10).unwrap(), ["1", "001", "0101"]);
        assert_eq!(values(&mut w, &s, 99).unwrap()[2], "zzz1");
        assert_eq!(ids(&s, None).len(), 5);
    }

    // mutation：一律從頭 → 0；碰到第一個變化就停 → 5；z 也當沒有值 → 0
    #[test]
    fn 一打開停在板子都有值的第一刻_一直沒有值就從頭() {
        let body = |tail: &str| {
            format!(
                "$timescale 1ns $end\n$scope module tb $end\n$var reg 1 a rst $end\n$var reg 1 b q $end\n$upscope $end\n$enddefinitions $end\n#0\n1a\nxb\n#5\n0a\n{tail}"
            )
        };
        let slot = |id| Slot {
            kind: Kind::Led,
            name: String::new(),
            sigs: vec![id],
            take: None,
        };
        let at = |tail: &str| {
            let mut w = wave(&body(tail));
            let r = w.range();
            start(&mut w, &[slot(0), slot(1)], r)
        };
        assert_eq!(at("#10\n1b\n#20\n0b\n"), 10);
        assert_eq!(at("#10\nzb\n#20\n0b\n"), 10);
        assert_eq!(at("#10\n1a\n"), 0);
    }

    // mutation：不排 → 檔裡的順序 yellow、red 在前；不看板子 → go 排到最後
    #[test]
    fn 剛開檔先勾的照時脈_重設_輸入_輸出排() {
        let name = |src: &str| -> Vec<String> {
            let w = wave(src);
            let ids = first_rows(&w, &slots(&w, "a.vcd", None), "");
            let top = &w.tree()[0].signals;
            (ids.iter())
                .map(|&i| top.iter().find(|s| s.id == i).unwrap().name.clone())
                .collect()
        };
        assert_eq!(
            name(LIGHT),
            [
                "clk",
                "go",
                "red",
                "yellow",
                "green",
                "count",
                "other",
                "YEXPECTED"
            ]
        );
        let reset = LIGHT.replace("reg 1 & YEXPECTED", "reg 1 & sys_rst_n");
        assert_eq!(name(&reset)[..3], ["clk", "sys_rst_n", "go"]);
    }

    // mutation：不往裡面找 → 沒有 state；不看文字 → 滿 8 條時 s9 進不來；整段比對不切字 → 兩個都沒有
    #[test]
    fn 看哪裡點名的訊號一開檔就勾() {
        let top: String = (0..10)
            .map(|i| format!("$var wire 1 t{i} s{i} $end\n"))
            .collect();
        let w = wave(&format!(
            "$timescale 1ns $end\n$scope module Top $end\n$var wire 1 c clk $end\n{top}$scope module t $end\n$var wire 1 c clk $end\n$var reg 2 q state $end\n$var reg 2 r spare $end\n$var reg 1 z e $end\n$upscope $end\n$upscope $end\n$enddefinitions $end\n#0\n0c\n"
        ));
        let names = |said: &str| -> Vec<String> {
            let all: Vec<_> = w.tree().iter().flat_map(|m| &m.signals).collect();
            (first_rows(&w, &[], said).iter())
                .map(|&i| all.iter().find(|s| s.id == i).unwrap().name.clone())
                .collect()
        };
        assert_eq!(
            names("看 clk 的上升緣，再看state：0 是紅燈；s9 最後才變"),
            ["clk", "s0", "s1", "s2", "s3", "s4", "s9", "state"]
        );
        assert_eq!(names("沒有點名").last().unwrap(), "s6");
        assert_eq!(
            names("OPCODE 是 e 時做除法").last().unwrap(),
            "s6",
            "一個字母是數值，不是裡面那條 e"
        );
    }

    // mutation：不看範例說的 → 名字變回 go、開關在前；配不到還硬用 → 空板子
    #[test]
    fn 範例說好的板子先照它_配不到才自己配() {
        let spec = |wave: &str, parts: serde_json::Value| -> Spec {
            serde_json::from_value(
                serde_json::json!({"wave": wave, "clock": "Top.clk", "parts": parts}),
            )
            .unwrap()
        };
        let mut w = wave(LIGHT);
        let said = spec(
            "a.vcd",
            serde_json::json!([
                {"kind": "traffic", "sigs": {"red": "Top.red", "yellow": "Top.yellow", "green": "Top.green"}, "name": "路口"},
                {"kind": "traffic", "sigs": {"red": "Top.red"}, "name": "少兩盞"},
                {"kind": "button", "sig": "Top.go", "name": "放行"},
                {"kind": "leds", "sig": "Top.errors", "name": "太寬"},
                {"kind": "leds", "sig": "Top.沒有", "name": "沒這條"},
                {"kind": "蜂鳴器", "sig": "Top.go", "name": "沒看過的"},
                {"kind": "leds", "sig": "Top.t.state", "name": "狀態"}, 7
            ]),
        );
        let s = slots(&w, "a.vcd", Some(&said));
        assert_eq!(
            kinds(&s),
            [
                (Kind::Traffic, "路口"),
                (Kind::Switch, "放行"),
                (Kind::Leds, "狀態")
            ]
        );
        assert_eq!(values(&mut w, &s, 10).unwrap()[..2], ["001", "1"]);
        let own = slots(&w, "a.vcd", None);
        assert_eq!(slots(&w, "b.vcd", Some(&said)), own, "說的是別的檔");
        let none = spec("a.vcd", serde_json::json!([{"kind": "led", "sig": "x"}]));
        assert_eq!(slots(&w, "a.vcd", Some(&none)), own);
    }

    // mutation：五條的值直接黏起來 → 畫的那邊分不出哪段是哪個；不擋大小 → 640×480 也收
    #[test]
    fn 螢幕的五條值分開給_缺一條或太大就不放() {
        let screen = |cols: u32, vsync: &str| -> Spec {
            serde_json::from_value(serde_json::json!({"wave": "a.vcd", "parts": [
                {"kind": "screen", "name": "螢幕", "width": 8, "height": 4, "cols": cols, "rows": 8,
                 "sigs": {"x": "Top.count", "y": "Top.t.state", "on": "Top.red",
                          "hsync": "Top.yellow", "vsync": vsync}},
                {"kind": "leds", "sig": "Top.count", "name": "x"}
            ]}))
            .unwrap()
        };
        let mut w = wave(LIGHT);
        let s = slots(&w, "a.vcd", Some(&screen(16, "Top.green")));
        let vga = Kind::Screen {
            width: 8,
            height: 4,
            cols: 16,
            rows: 8,
        };
        assert_eq!(kinds(&s), [(vga, "螢幕"), (Kind::Leds, "x")]);
        assert_eq!(values(&mut w, &s, 10).unwrap()[0], "0101 xx 0 0 1");
        for bad in [
            screen(800, "Top.green"),
            screen(7, "Top.green"),
            screen(16, "Top.沒有"),
            screen(16, "Top.count"),
        ] {
            assert_eq!(kinds(&slots(&w, "a.vcd", Some(&bad))), [(Kind::Leds, "x")]);
        }
    }

    // mutation：七段顯示拿整條 8 位 → 多一位、整個錯位
    #[test]
    fn tiny_tapeout_共用一塊板子() {
        for (i, o) in [("ui_in", "uo_out"), ("io_in", "io_out")] {
            let mut w = wave(&format!(
                "$timescale 1ns $end
$scope module tb $end
$var reg 1 ! clk $end
$scope module user $end
$var wire 8 # {i} [7:0] $end
$var wire 8 $ {o} [7:0] $end
$upscope $end
$upscope $end
$enddefinitions $end
#0
b11 #
b10000110 $
"
            ));
            let s = slots(&w, "a.vcd", None);
            assert_eq!(
                s.iter().map(|s| s.kind).collect::<Vec<_>>(),
                [Kind::Switch, Kind::Leds, Kind::SevenSeg]
            );
            assert_eq!(
                values(&mut w, &s, 0).unwrap(),
                ["00000011", "10000110", "0000110"]
            );
        }
    }

    /// 種類, 代號, 名字, 寬
    type Var<'a> = (&'a str, &'a str, &'a str, u32);

    /// 一層模組一段（名字和它的訊號），一層包一層
    fn nested(scopes: &[(&str, &[Var<'_>])]) -> Wave {
        let mut s = String::from("$timescale 1ns $end\n");
        for (m, vars) in scopes {
            s += &format!("$scope module {m} $end\n");
            for (ty, id, name, n) in *vars {
                s += &format!("$var {ty} {n} {id} {name} $end\n");
            }
        }
        s += &"$upscope $end\n".repeat(scopes.len());
        let first = scopes.iter().find_map(|x| x.1.first()).unwrap().1;
        wave(&format!("{s}$enddefinitions $end\n#0\n0{first}\n"))
    }

    // mutation：每一層都當測試平台 → 設計的 reg 輸出變成開關、輸入變成燈
    #[test]
    fn 最外層就是設計本身_不猜方向() {
        let top = [
            ("wire", "k", "clk", 1),
            ("wire", "a", "en", 1),
            ("wire", "b", "din", 4),
            ("reg", "c", "q", 4),
        ];
        let sub = [
            ("wire", "a", "en", 1),
            ("wire", "b", "din", 4),
            ("wire", "c", "q", 4),
        ];
        assert_eq!(
            slots(&nested(&[("top", &top), ("sub", &sub)]), "a.vcd", None),
            []
        );
        assert_eq!(
            slots(&nested(&[("top", &top[1..]), ("sub", &sub)]), "a.vcd", None),
            []
        );
        // 測試平台那層只有時脈：不拿下面設計那層來猜
        let tb = [("reg", "k", "clk", 1)];
        let v = nested(&[("tb", &tb), ("top", &top), ("sub", &sub)]);
        assert_eq!(slots(&v, "a.vcd", None), []);
        // 沒有時脈的測試平台看名字
        let (io, dut) = (
            [("reg", "a", "en", 1), ("wire", "c", "q", 4)],
            [("wire", "a", "en", 1), ("reg", "c", "q", 4)],
        );
        let want = [(Kind::Switch, "en"), (Kind::Leds, "q")];
        for tb in ["adder_tb", "tb_adder", "test_adder", "testbench"] {
            let v = nested(&[(tb, &io), ("dut", &dut)]);
            assert_eq!(kinds(&slots(&v, "a.vcd", None)), want, "{tb}");
        }
        // 範例的測試平台叫 Top：看檔名
        let v = nested(&[("Top", &io), ("dut", &dut)]);
        assert_eq!(slots(&v, "a.vcd", None), []);
        assert_eq!(kinds(&slots(&v, "adder_tb.vcd", None)), want);
        // 檔名像，最外層卻是設計（時脈是接進來的），或測試平台那層沒有自己的訊號：照樣不猜
        let v = nested(&[("top", &top), ("sub", &sub)]);
        assert_eq!(slots(&v, "top_tb.vcd", None), []);
        let v = nested(&[("tb", &[]), ("top", &top[1..]), ("sub", &sub)]);
        assert_eq!(slots(&v, "top_tb.vcd", None), []);
    }

    // mutation：先排開關再砍 → 一顆燈都沒有
    #[test]
    fn 接腳太多_開關和燈都留得下() {
        let count = |ins: usize, outs: usize| {
            let names: Vec<(String, String)> = (0..ins + outs)
                .map(|i| (format!("s{i}"), format!("p{i}")))
                .collect();
            let var = |ty: [&'static str; 2]| {
                (names.iter().enumerate())
                    .map(|(i, (id, n))| (ty[usize::from(i >= ins)], &**id, &**n, 1))
                    .collect::<Vec<_>>()
            };
            let (io, dut) = (var(["reg", "wire"]), var(["wire", "reg"]));
            let s = slots(&nested(&[("tb", &io), ("dut", &dut)]), "a.vcd", None);
            let n = s.iter().filter(|s| s.kind == Kind::Switch).count();
            assert_eq!(s[0].name, "p0", "照檔裡的順序");
            (n, s.len() - n)
        };
        assert_eq!(count(14, 2), (10, 2));
        assert_eq!(count(2, 14), (2, 10));
        assert_eq!(count(14, 14), (6, 6));
        assert_eq!(count(3, 4), (3, 4));
    }

    // mutation：全部寫成 wire 的也硬配 → 輸入被畫成燈
    #[test]
    fn 分不出方向就沒有板子() {
        let w = wave(
            "$timescale 1ns $end
$scope module SystemC $end
$var wire 1 a clk $end
$var wire 1 b en $end
$var wire 4 c count [3:0] $end
$upscope $end
$enddefinitions $end
#0
0a
0b
b0 c
",
        );
        assert_eq!(slots(&w, "a.vcd", None), []);
        let w = wave(
            "$timescale 1ns $end
$scope module tb $end
$var wire 8 a inputs [7:0] $end
$var wire 8 b outputs [7:0] $end
$scope module u $end
$var wire 8 a data_in [7:0] $end
$var wire 8 b q [7:0] $end
$upscope $end
$upscope $end
$enddefinitions $end
#0
b0 a
b0 b
",
        );
        assert_eq!(slots(&w, "a.vcd", None), []);
    }
}
