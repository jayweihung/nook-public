//! 晶片（#680 7a）：波形檔（VCD／FST／GHW）讀檔、訊號樹、照時間窗和像素寬算出要畫的段、游標值、時間單位，
//! 和縮放平移的數學。讀檔用 wellen（BSD-3）：先讀表頭，勾了哪個訊號才載入那個。
//! 畫由 nook-draw 的 `wave::Waveform` 做；這裡的 [`WaveView`] 跟它欄位一樣（core 不依賴 nook-draw），桌面一對一換過去。
//! 檔是外來的：大小、訊號數先擋，wellen 裡的 panic 也接住變成錯誤，不讓整個 App 掉。

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use wellen::{
    viewers, Hierarchy, LoadOptions, Signal, SignalRef, SignalSource, SignalValueRef, TimeTable,
    VarDirection, VarRef, VarType, WellenError,
};

/// 單檔上限（後端 7b 出的檔也照這個，#680）
pub const MAX_BYTES: u64 = 256 << 20;
pub const TOO_BIG: &str = "檔案太大（上限 256MB）";
/// 訊號（變數）數上限
pub const MAX_SIGNALS: usize = 100_000;
pub const TOO_MANY: &str = "訊號太多（上限 10 萬）";
/// 開檔對話框沒有副檔名篩選，選了再擋
pub const EXTS: [&str; 3] = ["vcd", "fst", "ghw"];
pub const BAD_EXT: &str = "只收 .vcd、.fst、.ghw 波形檔";

/// 波形列的名字最多幾個字（畫的那邊名字欄 168px，再長也看不到；長的後面接「…」）
pub const NAME_MAX: usize = 28;

/// 訊號在這個檔裡的編號（[`Wave::tree`] 給的）
pub type SigId = usize;

/// 左欄的一個模組：完整路徑（top.cpu）和它直接底下的訊號
#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    pub path: String,
    pub signals: Vec<SigInfo>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SigInfo {
    pub id: SigId,
    pub name: String,
    /// 位元寬；實數、字串是 0
    pub width: u32,
}

/// 畫面這一段（時間都用檔案的時間單位）；欄位同 nook-draw 的 `wave::WaveView`
#[derive(Clone, Debug, PartialEq)]
pub struct WaveView {
    pub t0: u64,
    pub t1: u64,
    /// 檔案的時間單位："ns"、"10 ps"；檔案沒寫是空的
    pub unit: String,
    pub cursor: Option<u64>,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: String,
    pub width: u32,
    /// 游標那一刻的值（沒游標、那時還沒有值就 None）
    pub value: Option<String>,
    /// 照時間排、互不重疊；一個像素裡有兩個以上轉換的地方併成 [`Val::Dense`]
    pub segs: Vec<Seg>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seg {
    pub t0: u64,
    pub t1: u64,
    pub v: Val,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    /// 0 或 1
    Bit(u8),
    /// 未知；多位元裡有任何一位不是 0／1（全部 z 除外）也是
    X,
    /// 高阻；多位元要每一位都是 z
    Z,
    /// 照那列的進位寫好（十六進位大寫、不含 0x、照位元寬補 0；見 [`Radix`]）
    Bus(String),
    /// 不是照進位寫的字（字串、實數、協定翻譯）：照原樣
    Text(String),
    /// 太密
    Dense,
}

impl Val {
    /// 游標值那一格的字
    pub fn text(&self) -> String {
        match self {
            Val::Bit(b) => b.to_string(),
            Val::X => "x".into(),
            Val::Z => "z".into(),
            Val::Bus(s) | Val::Text(s) => s.clone(),
            Val::Dense => String::new(),
        }
    }
}

/// 匯流排的值用什麼寫（每列各自選，像 GTKWave／Surfer 的 Data Format）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Radix {
    #[default]
    Hex,
    /// 無號十進位
    Dec,
    /// 有號十進位（二補數，照位元寬）
    Signed,
    Bin,
}

impl Radix {
    pub const ALL: [Radix; 4] = [Radix::Hex, Radix::Dec, Radix::Signed, Radix::Bin];

    /// 按一下換下一種
    pub fn next(self) -> Radix {
        let i = Radix::ALL.iter().position(|&r| r == self).unwrap_or(0);
        Radix::ALL[(i + 1) % Radix::ALL.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            Radix::Hex => "16 進位",
            Radix::Dec => "10 進位",
            Radix::Signed => "有號 10 進位",
            Radix::Bin => "2 進位",
        }
    }
}

impl Scale {
    /// 一個時間單位是幾 ns
    pub fn ns(self) -> f64 {
        f64::from(self.factor) * 10f64.powi(i32::from(self.exp) + 9)
    }
}

/// 幾條一位元訊號的全部變化（時間 ns，不是 0／1 的是 None），給協定翻譯送後端用
#[derive(Clone, Debug, PartialEq)]
pub struct Changes {
    pub sigs: Vec<Vec<(f64, Option<u8>)>>,
    /// 算到哪個時間（ns）；太多、只拿前面一段時是截斷的那刻
    pub end: f64,
    pub cut: bool,
}

/// 觸發：一條訊號要等什麼（#936）
#[derive(Clone, Debug, PartialEq)]
pub enum Cond {
    /// 等於這個值；字已照那條的進位整理過（[`cond`]），一個位元是 "0"／"1"，也可以是 "x"、"z"
    Is(String),
    /// 0 變 1
    Rise,
    /// 1 變 0
    Fall,
}

/// 觸發的一條：`radix` 是打字當下那條的進位，之後換進位不影響
#[derive(Clone, Debug, PartialEq)]
pub struct Trig {
    pub sig: SigId,
    pub radix: Radix,
    pub cond: Cond,
}

/// 整理成好比的樣子：小寫、去掉底線和前面的 0（「0F」跟「f」一樣；負號留著）
fn plain(s: &str) -> String {
    let s = s.replace('_', "").to_ascii_lowercase();
    let (neg, d) = s.strip_prefix('-').map_or(("", &s[..]), |d| ("-", d));
    match d.trim_start_matches('0') {
        "" if !d.is_empty() => "0".into(),
        d => format!("{neg}{d}"),
    }
}

/// 使用者打的值 → 條件。`width` 是 0（實數、字串）就照原樣比
pub fn cond(text: &str, radix: Radix, width: u32) -> Result<Cond, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("先打要等的值".into());
    }
    if width == 0 {
        return Ok(Cond::Is(text.into()));
    }
    let s = plain(text);
    if s == "x" || s == "z" {
        return Ok(Cond::Is(s));
    }
    // 超過 128 位元的，畫面一律寫 16 進位（見 `val`）
    let radix = match radix {
        Radix::Dec | Radix::Signed if width > 128 => Radix::Hex,
        r => r,
    };
    // 「0x1F」「0b101」的 0 已經被當成前面的 0 去掉
    let s = match radix {
        Radix::Hex => plain(s.strip_prefix('x').unwrap_or(&s)),
        Radix::Bin => plain(s.strip_prefix('b').unwrap_or(&s)),
        _ => s,
    };
    let d = match radix {
        Radix::Signed => s.strip_prefix('-').unwrap_or(&s),
        _ => &s,
    };
    let (base, say) = match radix {
        Radix::Hex => (16, "0–9、A–F"),
        Radix::Bin => (2, "0、1"),
        Radix::Dec | Radix::Signed => (10, "數字"),
    };
    if d.is_empty() || !d.chars().all(|c| c.is_digit(base)) {
        return Err(format!("{}只能打{say}，或 x、z", radix.label()));
    }
    Ok(Cond::Is(s))
}

/// 檔案一個時間單位＝factor × 10^exp 秒
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub factor: u32,
    pub exp: i8,
}

pub struct Wave {
    h: Hierarchy,
    source: SignalSource,
    tt: TimeTable,
    loaded: HashMap<SignalRef, Signal>,
    /// SigId → (wellen 的訊號、名字、位元寬、在樹上的哪個變數)
    sigs: Vec<(SignalRef, String, u32, VarRef)>,
    tree: Vec<Module>,
    scale: Option<Scale>,
}

/// wellen 碰到壞檔可能 panic（assert、索引超出）：接住當成壞檔
fn guard<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| Err("檔案壞了，讀不了".into()))
}

fn read_err(e: WellenError) -> String {
    match e {
        WellenError::UnknownFileFormat => "看不出是 VCD、FST 還是 GHW".into(),
        e => format!("讀不了波形檔：{e}"),
    }
}

impl Wave {
    /// 開檔：先看副檔名和大小，讀表頭數訊號，再讀內容（FST 只讀時間表，訊號要用時才載入）
    pub fn open(path: &Path) -> Result<Wave, String> {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !EXTS.iter().any(|x| ext.eq_ignore_ascii_case(x)) {
            return Err(BAD_EXT.into());
        }
        let f = std::fs::File::open(path).map_err(|e| format!("開不了檔：{e}"))?;
        if f.metadata().is_ok_and(|m| m.len() > MAX_BYTES) {
            return Err(TOO_BIG.into());
        }
        // 整個讀進記憶體再解，不走 mmap：模擬還在寫的 VCD 被截短時 mmap 會 SIGBUS 整個 Nook 當掉
        let mut buf = Vec::new();
        f.take(MAX_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("讀不了檔：{e}"))?;
        if buf.len() as u64 > MAX_BYTES {
            return Err(TOO_BIG.into());
        }
        guard(|| {
            let head = viewers::read_header(Cursor::new(buf), &LoadOptions::default())
                .map_err(read_err)?;
            if head.hierarchy.all_vars().count() > MAX_SIGNALS {
                return Err(TOO_MANY.into());
            }
            let body = viewers::read_body(head.body, &head.hierarchy, None).map_err(read_err)?;
            Ok(Wave::new(head.hierarchy, body.source, body.time_table))
        })
    }

    fn new(h: Hierarchy, source: SignalSource, tt: TimeTable) -> Wave {
        let mut sigs = Vec::new();
        let mut scoped: Vec<Module> = h
            .all_scopes()
            .filter_map(|r| {
                let sc = &h[r];
                module(&h, &mut sigs, sc.full_name(&h), sc.vars(&h))
            })
            .collect();
        // 上層在前（top、top.sub）；最上層的訊號放最前面
        scoped.sort_by(|a, b| a.path.cmp(&b.path));
        let top = module(&h, &mut sigs, "（最上層）".into(), h.vars());
        let tree = top.into_iter().chain(scoped).collect();
        let scale = h.timescale().and_then(|t| {
            Some(Scale {
                factor: t.factor,
                exp: t.unit.to_exponent()?,
            })
        });
        Wave {
            h,
            source,
            tt,
            loaded: HashMap::new(),
            sigs,
            tree,
            scale,
        }
    }

    pub fn tree(&self) -> &[Module] {
        &self.tree
    }

    /// 檔案從哪到哪（沒有任何時間點是 0..0）
    pub fn range(&self) -> (u64, u64) {
        let first = self.tt.first().copied().unwrap_or(0);
        (first, self.tt.last().copied().unwrap_or(first))
    }

    pub fn scale(&self) -> Option<Scale> {
        self.scale
    }

    /// 板子（crate::board）配零件要看的：哪一條、宣告成什麼、方向（VCD 沒有方向，是 Unknown）
    pub(crate) fn pin(&self, id: SigId) -> Option<(SignalRef, VarType, VarDirection)> {
        let (r, .., v) = self.sigs.get(id)?;
        let v = &self.h[*v];
        Some((*r, v.var_type(), v.direction()))
    }

    pub(crate) fn width(&self, id: SigId) -> u32 {
        self.sigs.get(id).map_or(0, |s| s.2)
    }

    /// `t` 那一刻每一位的值（0、1、x、z，高位在前）；要先 [`Self::load`]，那時還沒有值是 None
    pub(crate) fn bits_at(&self, id: SigId, t: u64) -> Option<String> {
        let s = self.loaded.get(&self.sigs.get(id)?.0)?;
        let ix = s.time_indices();
        let time = |i: usize| self.tt[ix[i] as usize];
        let i = first_ge(0, ix.len(), t.saturating_add(1), &time).checked_sub(1)?;
        match s.data().get_value_at(i) {
            SignalValueRef::BitVec(b) => {
                let mut v: Vec<char> = b.iter_lsb_to_msb().map(|x| bit_char(u8::from(x))).collect();
                v.reverse();
                Some(v.into_iter().collect())
            }
            _ => None,
        }
    }

    /// 一條訊號的每次變化：時刻和當數字看的值（有 x、z 或超過 64 位是 None）
    pub(crate) fn numbers(&mut self, id: SigId) -> Result<Vec<(u64, Option<u64>)>, String> {
        self.load(&[id])?;
        let Some(s) = (self.sigs.get(id)).and_then(|s| self.loaded.get(&s.0)) else {
            return Ok(vec![]);
        };
        let at = (s.time_indices().iter()).map(|&i| self.tt[i as usize]);
        Ok(at
            .map(|t| {
                let v = self.bits_at(id, t);
                (t, v.and_then(|b| u64::from_str_radix(&b, 2).ok()))
            })
            .collect())
    }

    /// 只載入用到的訊號；載入過的留著，取消勾選再勾回來不用重讀
    pub(crate) fn load(&mut self, ids: &[SigId]) -> Result<(), String> {
        let mut want: Vec<SignalRef> = ids
            .iter()
            .filter_map(|&i| self.sigs.get(i))
            .map(|s| s.0)
            .filter(|r| !self.loaded.contains_key(r))
            .collect();
        want.sort();
        want.dedup();
        if !want.is_empty() {
            let (src, h) = (&mut self.source, &self.h);
            for s in guard(|| Ok(src.load_signals(&want, h, true)))? {
                self.loaded.insert(s.signal_ref(), s);
            }
        }
        Ok(())
    }

    /// 勾選的訊號在 `win` 這段、畫成 `px_width` 像素寬（波形那塊，不含名字欄）要畫什麼。
    /// `radix[i]` 是第 i 列匯流排用的進位（少給的當十六進位）
    pub fn view(
        &mut self,
        ids: &[SigId],
        radix: &[Radix],
        win: (u64, u64),
        px_width: u32,
        cursor: Option<u64>,
    ) -> Result<WaveView, String> {
        self.load(ids)?;
        let tt = &self.tt;
        let rows = ids
            .iter()
            .enumerate()
            .filter_map(|(k, &i)| {
                Some((radix.get(k).copied().unwrap_or_default(), self.sigs.get(i)?))
            })
            .map(|(rx, (r, name, width, _))| {
                let s = self.loaded.get(r);
                let n = s.map_or(0, |s| s.time_indices().len());
                let time = |i: usize| s.map_or(0, |s| tt[s.time_indices()[i] as usize]);
                let val = |i: usize| s.map_or(Val::X, |s| val(s.data().get_value_at(i), rx));
                Row {
                    name: short(name),
                    width: *width,
                    value: cursor.and_then(|c| match first_ge(0, n, c.saturating_add(1), &time) {
                        0 => None,
                        i => Some(val(i - 1).text()),
                    }),
                    segs: segs(n, &time, &val, win.0, win.1, px_width),
                }
            })
            .collect();
        Ok(WaveView {
            t0: win.0,
            t1: win.1,
            unit: unit(self.scale),
            cursor,
            rows,
        })
    }

    /// 從 `from` 往後（`fwd`）或往前，這幾個訊號最近的一次轉換在哪（嚴格大於／小於 `from`；沒有就 None）。
    /// 像 GTKWave 的 Find Next/Previous Edge：游標停在變化上再按一次就跳下一個
    pub fn edge(&mut self, ids: &[SigId], from: u64, fwd: bool) -> Result<Option<u64>, String> {
        self.load(ids)?;
        let tt = &self.tt;
        let at = ids
            .iter()
            .filter_map(|&i| self.loaded.get(&self.sigs.get(i)?.0))
            .filter_map(|s| {
                let ix = s.time_indices();
                let time = |i: usize| tt[ix[i] as usize];
                if fwd {
                    let i = first_ge(0, ix.len(), from.checked_add(1)?, &time);
                    (i < ix.len()).then(|| time(i))
                } else {
                    let i = first_ge(0, ix.len(), from, &time);
                    i.checked_sub(1).map(time)
                }
            });
        Ok(if fwd { at.min() } else { at.max() })
    }

    /// 這幾條訊號從檔頭到檔尾的變化，合計最多 `max` 筆：超過就截在放得下的那一刻，每條都到同一個時間
    pub fn changes(&mut self, ids: &[SigId], max: usize) -> Result<Changes, String> {
        let ns = self.scale.ok_or("波形檔沒寫時間單位，不能翻譯")?.ns();
        self.load(ids)?;
        let tt = &self.tt;
        let sigs: Vec<&Signal> = (ids.iter())
            .filter_map(|&i| self.loaded.get(&self.sigs.get(i)?.0))
            .collect();
        // 時間表前 n 個時間點以內，每條有幾個變化
        let upto = |s: &Signal, n: usize| s.time_indices().partition_point(|&i| (i as usize) < n);
        let total = |n: usize| sigs.iter().map(|s| upto(s, n)).sum::<usize>();
        let (mut lo, mut hi) = (0, tt.len());
        if total(hi) <= max {
            lo = hi;
        }
        while lo < hi {
            let m = lo + (hi - lo).div_ceil(2);
            if total(m) <= max {
                lo = m;
            } else {
                hi = m - 1;
            }
        }
        let time = |i: usize| tt[i] as f64 * ns;
        Ok(Changes {
            sigs: (sigs.iter())
                .map(|s| {
                    (0..upto(s, lo))
                        .map(|i| {
                            let v = match val(s.data().get_value_at(i), Radix::Hex) {
                                Val::Bit(b) => Some(b),
                                _ => None,
                            };
                            (time(s.time_indices()[i] as usize), v)
                        })
                        .collect()
                })
                .collect(),
            end: lo.checked_sub(1).map_or(0., time),
            cut: lo < tt.len(),
        })
    }

    /// 觸發：從 `from` 往後（`fwd`）或往前，下一個「全部條件都成立」的那一刻（嚴格大於／小於 `from`；
    /// None 是從檔頭／檔尾找）。值看那一刻變完之後的，跟游標停在那裡時名字欄寫的一樣。
    /// 只有「等於」的條件時，要剛變成成立才算，一直成立的那段只停開頭
    pub fn find(
        &mut self,
        trigs: &[Trig],
        from: Option<u64>,
        fwd: bool,
    ) -> Result<Option<u64>, String> {
        let ids: Vec<SigId> = trigs.iter().map(|t| t.sig).collect();
        self.load(&ids)?;
        let tt = &self.tt;
        let mut lines = Vec::new();
        for t in trigs {
            let Some(s) = (self.sigs.get(t.sig)).and_then(|s| self.loaded.get(&s.0)) else {
                return Ok(None);
            };
            let ix = s.time_indices();
            let time = |i: usize| tt[ix[i] as usize];
            // 往後：前面有幾個轉換 ≤ from；往前：有幾個 < from
            let at = match (from, fwd) {
                (None, true) => 0,
                (None, false) => ix.len(),
                (Some(f), true) => match f.checked_add(1) {
                    Some(f) => first_ge(0, ix.len(), f, &time),
                    None => ix.len(),
                },
                (Some(f), false) => first_ge(0, ix.len(), f, &time),
            };
            lines.push((t, s, ix, at));
        }
        // 第 n 個轉換之後（n = 0 是還沒有值）的值合不合
        let is = |t: &Trig, s: &Signal, n: usize, want: &str| {
            n.checked_sub(1).is_some_and(|i| {
                let v = val(s.data().get_value_at(i), t.radix).text();
                v == want || (self.sigs[t.sig].2 != 0 && plain(&v) == want)
            })
        };
        let edge = trigs.iter().any(|t| !matches!(t.cond, Cond::Is(_)));
        loop {
            // 下一個有人變的時間
            let next = lines.iter().filter_map(|(_, _, ix, at)| {
                let i = if fwd { *at } else { at.checked_sub(1)? };
                Some(tt[*ix.get(i)? as usize])
            });
            let Some(t) = (if fwd { next.min() } else { next.max() }) else {
                return Ok(None);
            };
            // 每條在這一刻之前、之後各有幾個轉換（同一刻可以變好幾次）
            let steps: Vec<(usize, usize)> = lines
                .iter_mut()
                .map(|(_, _, ix, at)| {
                    let old = *at;
                    if fwd {
                        while *at < ix.len() && tt[ix[*at] as usize] == t {
                            *at += 1;
                        }
                        (old, *at)
                    } else {
                        while *at > 0 && tt[ix[*at - 1] as usize] == t {
                            *at -= 1;
                        }
                        (*at, old)
                    }
                })
                .collect();
            let hit = lines
                .iter()
                .zip(&steps)
                .all(|((tr, s, ..), &(a, b))| match &tr.cond {
                    Cond::Is(v) => is(tr, s, b, v),
                    Cond::Rise => a != b && is(tr, s, a, "0") && is(tr, s, b, "1"),
                    Cond::Fall => a != b && is(tr, s, a, "1") && is(tr, s, b, "0"),
                });
            let fresh = || {
                edge || !(lines.iter().zip(&steps)).all(|((tr, s, ..), &(a, _))| match &tr.cond {
                    Cond::Is(v) => is(tr, s, a, v),
                    _ => true,
                })
            };
            if hit && fresh() {
                return Ok(Some(t));
            }
        }
    }
}

/// 一個模組直接底下的訊號，編號接著 `sigs` 往下排；沒有訊號就不列
fn module(
    h: &Hierarchy,
    sigs: &mut Vec<(SignalRef, String, u32, VarRef)>,
    path: String,
    vars: impl Iterator<Item = VarRef>,
) -> Option<Module> {
    let signals: Vec<SigInfo> = vars
        .map(|r| {
            let v = &h[r];
            let (name, width) = (v.name(h).to_string(), v.length(h).unwrap_or(0));
            sigs.push((v.signal_ref(), name.clone(), width, r));
            SigInfo {
                id: sigs.len() - 1,
                name,
                width,
            }
        })
        .collect();
    (!signals.is_empty()).then_some(Module { path, signals })
}

fn short(name: &str) -> String {
    match name.char_indices().nth(NAME_MAX) {
        Some((i, _)) => format!("{}…", &name[..i]),
        None => name.to_string(),
    }
}

/// 一次畫得下 `fit` 列、想從第 `top` 列看起時，實際要算的那幾列：只算看得到的；捲過頭推回來，最後一頁也排滿
pub fn visible(n: usize, top: usize, fit: usize) -> std::ops::Range<usize> {
    let fit = fit.max(1);
    let top = top.min(n.saturating_sub(fit));
    top..(top + fit).min(n)
}

/// wellen 一位的值：0 1 x z h u w l -
fn bit01(b: u8) -> Option<u8> {
    match b {
        0 | 7 => Some(0),
        1 | 4 => Some(1),
        _ => None,
    }
}

fn bit_char(b: u8) -> char {
    match (bit01(b), b) {
        (Some(0), _) => '0',
        (Some(_), _) => '1',
        (None, 3) => 'z',
        _ => 'x',
    }
}

fn val(v: SignalValueRef, rx: Radix) -> Val {
    match v {
        SignalValueRef::BitVec(b) => {
            let raw: Vec<u8> = b.iter_lsb_to_msb().map(u8::from).collect();
            if raw.iter().all(|&x| x == 3) {
                Val::Z
            } else if raw.iter().any(|&x| bit01(x).is_none()) {
                Val::X
            } else if raw.len() == 1 {
                Val::Bit(bit01(raw[0]).unwrap_or(0))
            } else if rx == Radix::Bin {
                Val::Bus(
                    raw.iter()
                        .rev()
                        .map(|&x| if bit01(x) == Some(1) { '1' } else { '0' })
                        .collect(),
                )
            } else if rx != Radix::Hex && raw.len() <= 128 {
                let n = (raw.iter().rev())
                    .fold(0u128, |a, &x| (a << 1) | u128::from(bit01(x).unwrap_or(0)));
                let neg = rx == Radix::Signed && n >> (raw.len() - 1) & 1 == 1;
                Val::Bus(if neg {
                    // 二補數：-(2^w - n)；w = 128 時 2^w 放不下，用 !n + 1
                    format!(
                        "-{}",
                        (!n).wrapping_add(1) & (u128::MAX >> (128 - raw.len()))
                    )
                } else {
                    n.to_string()
                })
            } else {
                let hex = raw.chunks(4).rev().map(|c| {
                    let n = c.iter().enumerate().fold(0u32, |a, (i, &x)| {
                        a | (u32::from(bit01(x).unwrap_or(0)) << i)
                    });
                    char::from_digit(n, 16).unwrap_or('?').to_ascii_uppercase()
                });
                Val::Bus(hex.collect())
            }
        }
        // 事件（VCD 的 event）當成一個 1
        SignalValueRef::Event => Val::Bit(1),
        SignalValueRef::String(s) => Val::Text(s.to_string()),
        SignalValueRef::Real(r) => Val::Text(r.to_string()),
    }
}

/// [lo, hi) 裡第一個時間 ≥ x 的位置（沒有就是 hi）
fn first_ge(mut lo: usize, mut hi: usize, x: u64, time: &impl Fn(usize) -> u64) -> usize {
    while lo < hi {
        let m = lo + (hi - lo) / 2;
        if time(m) < x {
            lo = m + 1;
        } else {
            hi = m;
        }
    }
    lo
}

/// [`segs`] 給協定翻譯的列用（crate::proto）
pub(crate) fn segs_of(
    n: usize,
    time: impl Fn(usize) -> u64,
    val: impl Fn(usize) -> Val,
    win: (u64, u64),
    px: u32,
) -> Vec<Seg> {
    segs(n, &time, &val, win.0, win.1, px)
}

/// 一個訊號 n 個轉換（第 i 個在 time(i)、值 val(i)）在 [t0, t1) 畫成 w 像素時的段。
/// 一個像素裡有兩個以上轉換就併成 Dense，連著好幾格都是就併成一塊；跳著找（二分），所以工作量跟像素數成正比，不跟轉換數
fn segs(
    n: usize,
    time: &impl Fn(usize) -> u64,
    val: &impl Fn(usize) -> Val,
    t0: u64,
    t1: u64,
    w: u32,
) -> Vec<Seg> {
    let mut out = Vec::new();
    if n == 0 || t1 <= t0 || w == 0 {
        return out;
    }
    let (span, w) = ((t1 - t0) as u128, w as u128);
    let px = |t: u64| ((t.max(t0) - t0) as u128 * w / span) as u64;
    // 第 p 格最早的時間
    let px_start = |p: u64| t0.saturating_add(((p as u128 * span).div_ceil(w)) as u64);
    // 視窗開始那刻的值（在 t0 以前最後一個轉換）；之前都沒有就從第一個轉換畫起
    let mut k = first_ge(0, n, t0.saturating_add(1), time).saturating_sub(1);
    // 上一塊 Dense 蓋到哪（那幾格不再畫別的段）
    let mut floor = t0;
    while k < n {
        let tk = time(k);
        if tk >= t1 {
            break;
        }
        let s = tk.max(floor);
        let p = px(s);
        let mut j = first_ge(k + 1, n, px_start(p + 1), time) - 1;
        // 比 s 早的那個（t0 以前、Dense 蓋掉的）不算這一格的轉換
        let in_px = j - k + usize::from(tk == s);
        if in_px > 1 {
            // 後面幾格也各有兩個以上轉換：一起併，蓋到最後一格的尾巴
            let mut q = p + 1;
            while px_start(q) < t1 {
                let j2 = first_ge(j + 1, n, px_start(q + 1), time) - 1;
                if j2 < j + 2 {
                    break;
                }
                j = j2;
                q += 1;
            }
            floor = px_start(q).min(t1);
            out.push(Seg {
                t0: s,
                t1: floor,
                v: Val::Dense,
            });
            k = j;
            continue;
        }
        let e = if k + 1 < n { time(k + 1).min(t1) } else { t1 };
        if s < e {
            out.push(Seg {
                t0: s,
                t1: e,
                v: val(k),
            });
        }
        k += 1;
    }
    out
}

const UNITS: [(&str, i8); 6] = [
    ("fs", -15),
    ("ps", -12),
    ("ns", -9),
    ("µs", -6),
    ("ms", -3),
    ("s", 0),
];

fn unit_name(exp: i8) -> Option<&'static str> {
    UNITS.iter().find(|u| u.1 == exp).map(|u| u.0)
}

/// 檔案的單位寫成字，認不得時才寫在時間軸左上（1ns → "ns"，10ps → "10 ps"）
pub fn unit(scale: Option<Scale>) -> String {
    let Some(s) = scale else {
        return String::new();
    };
    let name = unit_name(s.exp).map_or_else(|| format!("e{}s", s.exp), str::to_string);
    if s.factor == 1 {
        name
    } else {
        format!("{} {name}", s.factor)
    }
}

/// 游標時間給人看：換成最大、數字還 ≥1 的單位（ps／ns／µs／ms／s），最多三位小數；檔案沒寫單位就照原數字
pub fn fmt_time(scale: Option<Scale>, t: u64) -> String {
    fmt(scale, t, 3)
}

fn fmt(scale: Option<Scale>, t: u64, digits: usize) -> String {
    let Some(s) = scale else {
        return t.to_string();
    };
    // 0 寫檔案自己的單位（不然找不到 ≥ 1 的單位，會掉到最小的 ps）
    if t == 0 {
        return unit_name(s.exp).map_or_else(|| "0".into(), |u| format!("0 {u}"));
    }
    let secs_exp = |e: i8| 10f64.powi(i32::from(s.exp) - i32::from(e));
    let v = t as f64 * f64::from(s.factor);
    let (name, e) = UNITS[1..]
        .iter()
        .rev()
        .find(|u| v * secs_exp(u.1) >= 1.)
        .copied()
        .unwrap_or(UNITS[1]);
    let n = format!("{:.digits$}", v * secs_exp(e));
    let n = n.trim_end_matches('0').trim_end_matches('.');
    format!("{n} {name}")
}

/// [`unit`] 寫出來的字換回 [`Scale`]（"ns"、"10 ps"）；不是時間單位是 None
pub fn scale_of(unit: &str) -> Option<Scale> {
    let (factor, name) = unit.split_once(' ').unwrap_or(("1", unit));
    Some(Scale {
        factor: factor.parse().ok()?,
        exp: UNITS.iter().find(|u| u.0 == name)?.1,
    })
}

/// 同 [`fmt_time`]，小數寫到底：給 Natasha 看的時間要能照字換回同一刻（[`read_time`]），
/// 時間軸也用它，放大後相鄰刻度分得出來（fs 的檔過 1 ms、視窗不到 10 ps 仍會寫成一樣）
pub fn exact_time(scale: Option<Scale>, t: u64) -> String {
    fmt(scale, t, 9)
}

/// 「125ns」「1.25 us」「40」（沒寫單位就是檔案自己的單位）拆成數字和單位；不是這種是 None
fn split_time(text: &str) -> Option<(f64, Option<i8>)> {
    let s = text.trim();
    let cut = s
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(s.len());
    let (n, u) = (s[..cut].parse().ok()?, s[cut..].trim());
    let exp = match u {
        "" => None,
        "us" | "μs" => Some(-6),
        u => Some(UNITS.iter().find(|x| x.0 == u)?.1),
    };
    Some((n, exp))
}

/// 寫出來的時間換回檔案的時間；檔案沒寫單位、時間卻有是 None
fn read_time(scale: Option<Scale>, text: &str) -> Option<u64> {
    let (n, exp) = split_time(text)?;
    let v = match (exp, scale) {
        (None, _) => n,
        (Some(e), Some(s)) => n * 10f64.powi(i32::from(e) - i32::from(s.exp)) / f64::from(s.factor),
        (Some(_), None) => return None,
    };
    Some(v.round() as u64)
}

/// 波形上的一點：從原始碼點訊號名、Natasha 的連結來的。兩樣至少有一樣
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Point {
    /// 照畫面上寫的，例 "125 ns"
    pub time: Option<String>,
    /// 訊號名，前面可以有模組（`top.dut.count`）
    pub sig: Option<String>,
}

impl Point {
    /// 連結 `#` 後面那段：`t=<時間>`、`s=<訊號>`、`t=<時間>&s=<訊號>`；不是這種是 None
    pub(crate) fn parse(text: &str) -> Option<Point> {
        let (time, sig) = match text.strip_prefix("t=") {
            Some(t) => match t.split_once("&s=") {
                Some((t, s)) => (Some(t), Some(s)),
                None => (Some(t), None),
            },
            None => (None, Some(text.strip_prefix("s=")?)),
        };
        if time.is_some_and(|t| split_time(t).is_none()) || sig.is_some_and(|s| s.trim().is_empty())
        {
            return None;
        }
        let own = |s: &str| s.trim().to_owned();
        Some(Point {
            time: time.map(own),
            sig: sig.map(own),
        })
    }

    /// 在這個波形裡是哪一刻（超出檔案的停在頭尾）、哪條訊號；找不到的寫在最後那句
    pub fn find(
        &self,
        tree: &[Module],
        scale: Option<Scale>,
        range: (u64, u64),
    ) -> (Option<u64>, Option<SigId>, Option<String>) {
        let mut miss = Vec::new();
        let at = self.time.as_ref().and_then(|t| {
            let at = read_time(scale, t);
            if at.is_none_or(|x| x < range.0 || x > range.1) {
                miss.push(format!("波形裡沒有 {t}"));
            }
            Some(at?.clamp(range.0, range.1))
        });
        let sig = self.sig.as_ref().and_then(|n| {
            let hit = sig_at(tree, n);
            if hit.is_none() {
                miss.push(format!("波形裡沒有 {n}"));
            }
            hit
        });
        (at, sig, (!miss.is_empty()).then(|| miss.join("，")))
    }
}

/// 名字（`count`）或完整路徑（`Top.dut.count`）是哪一條。只有名字的拿第一條（上層的先：testbench 那條跟 dut 的值一樣）
pub fn sig_at(tree: &[Module], name: &str) -> Option<SigId> {
    let all = || {
        tree.iter()
            .flat_map(|m| m.signals.iter().map(move |s| (m, s)))
    };
    (all().find(|(m, s)| path_is(&m.path, &s.name, name)))
        .or_else(|| all().find(|(_, s)| s.name == name))
        .map(|(_, s)| s.id)
}

fn path_is(module: &str, name: &str, full: &str) -> bool {
    (full.strip_suffix(name))
        .and_then(|m| m.strip_suffix('.'))
        .is_some_and(|m| m == module)
}

/// 「全部」：整個檔（至少 1 個單位寬，不然沒得畫；時間在 u64::MAX 的檔往前借一格）
pub fn full_window(range: (u64, u64)) -> (u64, u64) {
    let t0 = range.0.min(u64::MAX - 1);
    (t0, range.1.max(t0 + 1))
}

/// 以 `at`（滑鼠那裡的時間）為中心縮放：factor < 1 放大、> 1 縮小；不超出檔案，最窄 1 個單位
pub fn zoom(win: (u64, u64), at: u64, factor: f64, range: (u64, u64)) -> (u64, u64) {
    let full = full_window(range);
    let span = (win.1 - win.0).max(1) as f64;
    let new = ((span * factor).round() as u64).clamp(1, full.1 - full.0);
    let frac = (at.clamp(win.0, win.1) - win.0) as f64 / span;
    let t0 = (at as f64 - frac * new as f64).round().max(0.) as u64;
    place(t0, new, full)
}

/// 拖曳平移：往右拖 dx 像素（波形那塊寬 plot_w 像素）＝往前看
pub fn pan(win: (u64, u64), dx: f64, plot_w: f64, range: (u64, u64)) -> (u64, u64) {
    let full = full_window(range);
    let span = (win.1 - win.0).max(1);
    let dt = (dx / plot_w.max(1.) * span as f64).round() as i64;
    place(win.0.saturating_add_signed(-dt), span, full)
}

/// 游標跳到 `t`：已經在畫面裡就不動，不然窗寬不變、把 `t` 放到中間（推回檔案範圍裡）
pub fn show(win: (u64, u64), t: u64, range: (u64, u64)) -> (u64, u64) {
    if (win.0..win.1).contains(&t) {
        return win;
    }
    let span = (win.1 - win.0).max(1);
    place(t.saturating_sub(span / 2), span, full_window(range))
}

/// 寬 span 的窗放到 t0，推回檔案範圍裡
fn place(t0: u64, span: u64, full: (u64, u64)) -> (u64, u64) {
    let span = span.min(full.1 - full.0);
    let t0 = t0.clamp(full.0, full.1 - span);
    (t0, t0 + span)
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：時間寫三位小數 → 換回來不是同一刻；單位少一種 → 點了不動
    #[test]
    fn 時間寫出去換得回來() {
        for (factor, exp) in [(1, -12), (10, -9), (1, -15), (100, -12)] {
            let s = Some(Scale { factor, exp });
            for t in [0, 1, 7, 999, 1_234_567, 1_000_000_001, 987_654_321] {
                let text = exact_time(s, t);
                assert_eq!(read_time(s, &text), Some(t), "{text}");
                assert_eq!(read_time(s, &text.replace(' ', "")), Some(t), "{text}");
            }
        }
        let ns = Some(Scale { factor: 1, exp: -9 });
        assert_eq!(read_time(ns, "1.5us"), Some(1500));
        assert_eq!(read_time(ns, "40"), Some(40));
        assert_eq!(
            (read_time(None, "40"), read_time(None, "40 ns")),
            (Some(40), None)
        );
    }

    #[test]
    fn 訊號照模組找_只有名字拿上層的() {
        let module = |path: &str, id| Module {
            path: path.into(),
            signals: vec![SigInfo {
                id,
                name: "q".into(),
                width: 1,
            }],
        };
        let tree = [module("tb", 0), module("tb.dut", 1)];
        let find = |n: &str| {
            Point::parse(&format!("s={n}"))
                .unwrap()
                .find(&tree, None, (0, 9))
                .1
        };
        assert_eq!(
            [find("tb.dut.q"), find("tb.q"), find("q"), find("dut.q")],
            [Some(1), Some(0), Some(0), None]
        );
    }
    use std::path::PathBuf;

    const VCD: &str = "$timescale 1ns $end
$scope module top $end
$var wire 1 ! clk $end
$var wire 8 \" data [7:0] $end
$scope module sub $end
$var wire 1 # en $end
$upscope $end
$upscope $end
$enddefinitions $end
#0
0!
b00000000 \"
x#
#10
1!
b00001111 \"
z#
#20
0!
b0000x000 \"
1#
#30
1!
bzzzzzzzz \"
#40
0!
";

    /// 測試裡現寫的小檔（不 commit 大檔）
    fn file(tag: &str, ext: &str, body: &[u8]) -> PathBuf {
        let p = std::env::temp_dir().join(format!("nook-wave-{tag}-{}.{ext}", std::process::id()));
        std::fs::write(&p, body).unwrap();
        p
    }

    fn open(tag: &str) -> (Wave, PathBuf) {
        let p = file(tag, "vcd", VCD.as_bytes());
        (Wave::open(&p).unwrap(), p)
    }

    fn ids(w: &Wave) -> Vec<SigId> {
        w.tree()
            .iter()
            .flat_map(|m| m.signals.iter().map(|s| s.id))
            .collect()
    }

    #[test]
    fn 訊號樹_模組底下列訊號和位元寬() {
        let (w, p) = open("tree");
        let tree: Vec<(&str, Vec<(&str, u32)>)> = w
            .tree()
            .iter()
            .map(|m| {
                let s = m.signals.iter().map(|s| (s.name.as_str(), s.width));
                (m.path.as_str(), s.collect())
            })
            .collect();
        assert_eq!(
            tree,
            vec![
                ("top", vec![("clk", 1), ("data", 8)]),
                ("top.sub", vec![("en", 1)])
            ]
        );
        assert_eq!(w.range(), (0, 40));
        assert_eq!(unit(w.scale()), "ns");
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn 段_一位元和匯流排_游標值() {
        let (mut w, p) = open("segs");
        let v = w.view(&ids(&w), &[], (0, 40), 400, Some(15)).unwrap();
        let seg = |t0, t1, v| Seg { t0, t1, v };
        assert_eq!(
            v.rows[0].segs,
            vec![
                seg(0, 10, Val::Bit(0)),
                seg(10, 20, Val::Bit(1)),
                seg(20, 30, Val::Bit(0)),
                seg(30, 40, Val::Bit(1)),
            ]
        );
        assert_eq!(
            v.rows[1].segs,
            vec![
                seg(0, 10, Val::Bus("00".into())),
                seg(10, 20, Val::Bus("0F".into())),
                seg(20, 30, Val::X),
                seg(30, 40, Val::Z),
            ]
        );
        assert_eq!(
            v.rows[2].segs,
            vec![
                seg(0, 10, Val::X),
                seg(10, 20, Val::Z),
                seg(20, 40, Val::Bit(1))
            ]
        );
        let at: Vec<_> = v.rows.iter().map(|r| r.value.clone()).collect();
        assert_eq!(
            at,
            vec![Some("1".into()), Some("0F".into()), Some("z".into())]
        );
        assert_eq!(fmt_time(w.scale(), 15), "15 ns");
        // 每列自己的進位：第二列（8 位元）0F 寫成 15，一位元、x、z 不變；少給的列當十六進位
        let dec = [Radix::Dec, Radix::Dec];
        let v = w.view(&ids(&w), &dec, (0, 40), 400, Some(15)).unwrap();
        assert_eq!(v.rows[1].segs[1].v, Val::Bus("15".into()));
        let at: Vec<_> = v.rows.iter().map(|r| r.value.clone()).collect();
        assert_eq!(
            at,
            vec![Some("1".into()), Some("15".into()), Some("z".into())]
        );
        let mut bus = |rx| {
            w.view(&ids(&w)[1..2], &[rx], (0, 40), 400, None)
                .unwrap()
                .rows[0]
                .segs[1]
                .v
                .clone()
        };
        assert_eq!(bus(Radix::Bin), Val::Bus("00001111".into()));
        assert_eq!(bus(Radix::Signed), Val::Bus("15".into()));
        assert_eq!(bus(Radix::Hex), Val::Bus("0F".into()));
        // 視窗從中間開始：第一段從 t0 起、值是之前那個
        let v = w.view(&ids(&w)[..1], &[], (15, 25), 100, None).unwrap();
        assert_eq!(
            v.rows[0].segs,
            vec![seg(15, 20, Val::Bit(1)), seg(20, 25, Val::Bit(0))]
        );
        assert_eq!(v.rows[0].value, None);
        let _ = std::fs::remove_file(p);
    }

    // mutation：二補數少遮罩、最負的值、全 1 寫錯 → 紅
    #[test]
    fn 有號十進位_二補數() {
        let body = b"$timescale 1ns $end\n$scope module top $end\n$var wire 8 ! d $end\n$upscope $end\n$enddefinitions $end\n#0\nb11111111 !\n#1\nb10000000 !\n#2\nb01111111 !\n#3\nb11110001 !\n#4\n";
        let p = file("signed", "vcd", body);
        let mut w = Wave::open(&p).unwrap();
        let v = w
            .view(&ids(&w), &[Radix::Signed], (0, 4), 400, None)
            .unwrap();
        let got: Vec<_> = v.rows[0].segs.iter().map(|s| s.v.text()).collect();
        assert_eq!(got, ["-1", "-128", "127", "-15"]);
        let v = w.view(&ids(&w), &[Radix::Dec], (0, 4), 400, None).unwrap();
        let got: Vec<_> = v.rows[0].segs.iter().map(|s| s.v.text()).collect();
        assert_eq!(got, ["255", "128", "127", "241"]);
        assert_eq!(Radix::Bin.next(), Radix::Hex);
        let _ = std::fs::remove_file(p);
    }

    // mutation：往前找成 ≤、往後找成 ≥（停在原地不動）、多個訊號取錯最近那個 → 紅
    #[test]
    fn 跳到上下一個變化() {
        let (mut w, p) = open("edge");
        let all = ids(&w);
        // clk 在 0 10 20 30 40 變；en 在 0 10 20
        let (clk, en) = (all[0], all[2]);
        assert_eq!(w.edge(&[clk], 0, true).unwrap(), Some(10));
        assert_eq!(w.edge(&[clk], 10, true).unwrap(), Some(20));
        assert_eq!(w.edge(&[clk], 15, true).unwrap(), Some(20));
        assert_eq!(w.edge(&[clk], 30, true).unwrap(), Some(40));
        assert_eq!(w.edge(&[clk], 40, true).unwrap(), None);
        assert_eq!(w.edge(&[clk], 20, false).unwrap(), Some(10));
        assert_eq!(w.edge(&[clk], 15, false).unwrap(), Some(10));
        assert_eq!(w.edge(&[clk], 0, false).unwrap(), None);
        assert_eq!(w.edge(&[en], 25, true).unwrap(), None);
        // 好幾個訊號：取最近的
        assert_eq!(w.edge(&[en, clk], 25, true).unwrap(), Some(30));
        assert_eq!(w.edge(&[en, clk], 35, false).unwrap(), Some(30));
        assert_eq!(w.edge(&[], 5, true).unwrap(), None);
        assert_eq!(w.edge(&[clk], u64::MAX, true).unwrap(), None);
        let _ = std::fs::remove_file(p);
    }

    // mutation：一直成立也停、沒看變化前的值、往前往後弄反、只看一條、同一刻只走一步 → 紅
    #[test]
    fn 觸發_全部條件都成立才停() {
        let (mut w, p) = open("trig");
        let all = ids(&w);
        // clk 0 10 20 30 40 變成 0 1 0 1 0；data 00 0F x z；en x z 1（20 起一直是 1）
        let (clk, data, en) = (all[0], all[1], all[2]);
        let t = |sig, cond| Trig {
            sig,
            radix: Radix::Hex,
            cond,
        };
        let is = |sig, v: &str| t(sig, Cond::Is(v.into()));
        // 沒游標從檔頭找，一開始就成立的也算
        assert_eq!(w.find(&[is(clk, "0")], None, true).unwrap(), Some(0));
        assert_eq!(w.find(&[is(clk, "0")], Some(0), true).unwrap(), Some(20));
        // 上升、下降；第一個值不算「變」
        assert_eq!(w.find(&[t(clk, Cond::Fall)], None, true).unwrap(), Some(20));
        assert_eq!(
            w.find(&[t(clk, Cond::Rise)], Some(10), true).unwrap(),
            Some(30)
        );
        assert_eq!(
            w.find(&[t(clk, Cond::Rise)], None, false).unwrap(),
            Some(30)
        );
        assert_eq!(
            w.find(&[t(clk, Cond::Rise)], Some(30), false).unwrap(),
            Some(10)
        );
        assert_eq!(w.find(&[t(clk, Cond::Rise)], Some(30), true).unwrap(), None);
        // z 變 1 不算上升
        assert_eq!(w.find(&[t(en, Cond::Rise)], None, true).unwrap(), None);
        // 兩條一起：clk 上升而且 en 是 1 → 30（10 那次 en 還是 z）
        let both = [t(clk, Cond::Rise), is(en, "1")];
        assert_eq!(w.find(&both, None, true).unwrap(), Some(30));
        assert_eq!(w.find(&both, None, false).unwrap(), Some(30));
        assert_eq!(w.find(&both, Some(30), false).unwrap(), None);
        // en 從 20 一直是 1：只停開頭那一刻
        assert_eq!(w.find(&[is(en, "1")], None, true).unwrap(), Some(20));
        assert_eq!(w.find(&[is(en, "1")], Some(20), true).unwrap(), None);
        assert_eq!(w.find(&[is(en, "1")], None, false).unwrap(), Some(20));
        // 匯流排：打 f 跟畫面的 0F 一樣；x、z 也等得到
        let f = cond(" 0xf ", Radix::Hex, 8).unwrap();
        assert_eq!(w.find(&[t(data, f)], None, true).unwrap(), Some(10));
        assert_eq!(w.find(&[is(data, "x")], None, true).unwrap(), Some(20));
        assert_eq!(w.find(&[is(data, "z")], None, true).unwrap(), Some(30));
        assert_eq!(w.find(&[is(data, "0")], None, true).unwrap(), Some(0));
        assert_eq!(w.find(&[], None, true).unwrap(), None);
        assert_eq!(w.find(&[is(clk, "1")], Some(u64::MAX), true).unwrap(), None);
        let _ = std::fs::remove_file(p);
    }

    // mutation：截斷時每條到不同時間、多一筆、單位沒換、x 當 0 → 紅
    #[test]
    fn 變化_太多就截在同一刻() {
        let (mut w, p) = open("changes");
        let all = ids(&w);
        // clk 在 0 10 20 30 40；en 在 0（x）10（z）20（1）
        let two = [all[0], all[2]];
        let c = w.changes(&two, 100).unwrap();
        assert_eq!((c.sigs[0].len(), c.end, c.cut), (5, 40., false));
        assert_eq!(c.sigs[1], [(0., None), (10., None), (20., Some(1))]);
        let c = w.changes(&two, 5).unwrap();
        assert_eq!((c.end, c.cut), (10., true));
        assert_eq!(c.sigs[0], [(0., Some(0)), (10., Some(1))]);
        assert_eq!(c.sigs[1].len(), 2);
        assert_eq!(w.changes(&two, 0).unwrap().end, 0.);
        let ps = Scale {
            factor: 10,
            exp: -12,
        };
        assert!((ps.ns() - 0.01).abs() < 1e-12);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn 觸發_打的值整理() {
        let is = |s: &str| Ok(Cond::Is(s.into()));
        assert_eq!(cond("0x00_1F", Radix::Hex, 16), is("1f"));
        assert_eq!(cond("00", Radix::Hex, 8), is("0"));
        assert_eq!(cond("X", Radix::Dec, 8), is("x"));
        assert_eq!(cond("0b0101", Radix::Bin, 4), is("101"));
        assert_eq!(cond("-015", Radix::Signed, 8), is("-15"));
        assert_eq!(cond("1f", Radix::Dec, 200), is("1f"));
        assert_eq!(cond("0.5", Radix::Hex, 0), is("0.5"));
        for (s, r) in [
            ("", Radix::Hex),
            ("1g", Radix::Hex),
            ("12", Radix::Bin),
            ("1f", Radix::Dec),
            ("-1", Radix::Dec),
            ("-", Radix::Signed),
        ] {
            assert!(cond(s, r, 8).is_err(), "{s}");
        }
    }

    // mutation：在畫面裡也移、沒置中、超出檔案尾 → 紅
    #[test]
    fn 跳到畫面外_置中() {
        assert_eq!(show((10, 20), 15, (0, 100)), (10, 20));
        assert_eq!(show((10, 20), 50, (0, 100)), (45, 55));
        assert_eq!(show((10, 20), 99, (0, 100)), (90, 100));
        assert_eq!(show((50, 60), 2, (0, 100)), (0, 10));
        assert_eq!(
            show((0, 1), u64::MAX, (0, u64::MAX)),
            (u64::MAX - 1, u64::MAX)
        );
    }

    // mutation：一格裡兩個轉換沒併、Dense 沒蓋到格尾（同一格又多一段）、相鄰的太密格沒併成一塊 → 紅
    #[test]
    fn 太密_併成一塊() {
        let (mut w, p) = open("dense");
        // 2 像素、一格 20ns：0–20 有 0、10 兩個轉換，20–40 有 20、30 兩個 → 一塊到最後一個轉換，接著正常段
        let v = w.view(&ids(&w)[..1], &[], (0, 40), 2, None).unwrap();
        assert_eq!(
            v.rows[0].segs,
            vec![Seg {
                t0: 0,
                t1: 40,
                v: Val::Dense
            }]
        );
        // en：0–20 那格有 0、10 兩個轉換，蓋到格尾 20；下一格只有 20 一個轉換，接正常段
        let en = *ids(&w).last().unwrap();
        let v = w.view(&[en], &[], (0, 40), 2, None).unwrap();
        assert_eq!(
            v.rows[0].segs,
            vec![
                Seg {
                    t0: 0,
                    t1: 20,
                    v: Val::Dense
                },
                Seg {
                    t0: 20,
                    t1: 40,
                    v: Val::Bit(1)
                },
            ]
        );
        // 段照時間排、不重疊
        for r in &w.view(&ids(&w), &[], (0, 40), 3, None).unwrap().rows {
            assert!(r.segs.windows(2).all(|s| s[0].t1 <= s[1].t0), "{r:?}");
        }
        // 很多轉換也不會一個一個走：一百萬個轉換畫 100 像素，段數不超過像素數
        let time = |i: usize| i as u64;
        let val = |i: usize| Val::Bit((i % 2) as u8);
        let s = segs(1_000_000, &time, &val, 0, 1_000_000, 100);
        assert_eq!(
            s,
            vec![Seg {
                t0: 0,
                t1: 1_000_000,
                v: Val::Dense
            }]
        );
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn 縮放平移_不出界() {
        let r = (0, 1000);
        // 以 250 為中心放大兩倍：250 留在畫面同一個位置
        assert_eq!(zoom((0, 1000), 250, 0.5, r), (125, 625));
        // 縮小超過整個檔：就是整個檔
        assert_eq!(zoom((100, 600), 300, 10., r), (0, 1000));
        // 靠邊縮小：推回範圍裡，寬度照算
        assert_eq!(zoom((900, 1000), 990, 4., r), (600, 1000));
        // 最窄 1 個單位
        assert_eq!(zoom((10, 12), 11, 0.01, r), (11, 12));
        // 往右拖 = 往前看；拖過頭停在邊上
        assert_eq!(pan((400, 600), 100., 200., r), (300, 500));
        assert_eq!(pan((400, 600), -1000., 200., r), (800, 1000));
        assert_eq!(pan((100, 300), 5000., 200., r), (0, 200));
        assert_eq!(full_window((5, 5)), (5, 6));
        assert_eq!(zoom((5, 6), 5, 0.5, (5, 5)), (5, 6));
        // 時間點在 u64::MAX（wellen 收）：不溢位、縮放平移不 panic
        let m = (u64::MAX, u64::MAX);
        assert_eq!(full_window(m), (u64::MAX - 1, u64::MAX));
        let f = full_window(m);
        assert_eq!(zoom(f, u64::MAX, 0.5, m), f);
        assert_eq!(zoom(f, u64::MAX, 4., m), f);
        assert_eq!(pan(f, 100., 200., m), f);
        assert_eq!(pan(f, -100., 200., m), f);
    }

    #[test]
    fn 時間點在_u64_max的檔() {
        // 只有一個時間點，就在 u64::MAX
        let head = &VCD[..VCD.find("#0").unwrap()];
        let body = format!("{head}#18446744073709551615\n0!\n");
        let p = file("max", "vcd", body.as_bytes());
        let mut w = Wave::open(&p).unwrap();
        let r = w.range();
        let f = full_window(r);
        assert!(f.1 > f.0);
        assert!(w.view(&ids(&w), &[], f, 100, Some(u64::MAX)).is_ok());
        let z = zoom(f, f.1, 0.5, r);
        assert!(w.view(&ids(&w), &[], z, 100, Some(u64::MAX)).is_ok());
        let z = pan(z, 50., 100., r);
        assert!(w.view(&ids(&w), &[], z, 100, Some(u64::MAX)).is_ok());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn 名字截短_只算看得到的列() {
        assert_eq!(short("clk"), "clk");
        let long = "很".repeat(NAME_MAX + 5);
        assert_eq!(short(&long), format!("{}…", "很".repeat(NAME_MAX)));
        assert_eq!(short(&"a".repeat(NAME_MAX)), "a".repeat(NAME_MAX));
        // 100 列、一次放得下 10 列
        assert_eq!(visible(100, 0, 10), 0..10);
        assert_eq!(visible(100, 95, 10), 90..100);
        assert_eq!(visible(3, 2, 10), 0..3);
        assert_eq!(visible(0, 5, 10), 0..0);
        assert_eq!(visible(5, 1, 0), 1..2);
    }

    #[test]
    fn 時間單位() {
        let ns = Some(Scale { factor: 1, exp: -9 });
        assert_eq!(fmt_time(ns, 1500), "1.5 µs");
        assert_eq!(fmt_time(ns, 0), "0 ns");
        assert_eq!(fmt_time(ns, 2_000_000), "2 ms");
        let ps10 = Some(Scale {
            factor: 10,
            exp: -12,
        });
        assert_eq!(unit(ps10), "10 ps");
        assert_eq!(fmt_time(ps10, 5), "50 ps");
        assert_eq!(fmt_time(ps10, 0), "0 ps");
        assert_eq!(fmt_time(None, 7), "7");
        assert_eq!(unit(None), "");
    }

    #[test]
    fn 壞檔_空檔_副檔名_太大_回錯誤不_panic() {
        let p = file("empty", "vcd", b"");
        assert!(Wave::open(&p).is_err());
        let _ = std::fs::remove_file(p);
        let p = file("junk", "fst", &[0xffu8, 0, 1, 2, 3, 0x7f, 0x80, 9, 9, 9]);
        assert!(Wave::open(&p).is_err());
        let _ = std::fs::remove_file(p);
        // VCD 表頭寫一半就斷掉
        let p = file("cut", "vcd", &VCD.as_bytes()[..60]);
        assert!(Wave::open(&p).is_err());
        let _ = std::fs::remove_file(p);
        let p = file("ext", "txt", VCD.as_bytes());
        assert_eq!(Wave::open(&p).err().as_deref(), Some(BAD_EXT));
        let _ = std::fs::remove_file(p);
        assert!(Wave::open(Path::new("/沒有這個檔.vcd")).is_err());
        // 大小只看檔案長度：稀疏檔不佔空間
        let p = file("big", "fst", b"");
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert_eq!(Wave::open(&p).err().as_deref(), Some(TOO_BIG));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn 寫到一半的_vcd_開檔後再被截短_也不會當掉() {
        // 值寫到一半就斷（模擬還在寫）
        let cut = &VCD[..VCD.find("b0000x").unwrap() + 5];
        let p = file("half", "vcd", cut.as_bytes());
        match Wave::open(&p) {
            Err(e) => assert!(!e.is_empty()),
            Ok(mut w) => {
                // 開完檔案又被截成 0：已經整個讀進記憶體，畫面照算
                std::fs::File::options()
                    .write(true)
                    .open(&p)
                    .unwrap()
                    .set_len(0)
                    .unwrap();
                let r = w.range();
                assert!(w.view(&ids(&w), &[], full_window(r), 100, Some(0)).is_ok());
            }
        }
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn 只有表頭沒有時間點() {
        let head = &VCD[..VCD.find("#0").unwrap()];
        let p = file("headonly", "vcd", head.as_bytes());
        // 開得起來就要能畫空的；開不起來也只能是錯誤
        if let Ok(mut w) = Wave::open(&p) {
            let r = w.range();
            let v = w.view(&ids(&w), &[], full_window(r), 100, Some(0)).unwrap();
            assert!(v
                .rows
                .iter()
                .all(|r| r.segs.is_empty() && r.value.is_none()));
        }
        let _ = std::fs::remove_file(p);
    }
}
