//! 晶片頁（#757）：跟電腦版同一套 core（範例、波形、原始碼上色）和 nook-draw 的波形畫法。
//! 波形在 Rust 畫成 SVG 再轉 PNG 給 Kotlin（跟上課黑板的圖同一條路）；手勢（點、拖、捏、捲）Kotlin 換成
//! 像素傳進來，時間怎麼換算、游標值、只算看得到的列都在這裡做，Kotlin 只畫。
//! 範例清單（#854）：搜尋、來源篩選、各級一段，打開才拿、按「再載入」拿下一頁（nook_core::eda::ExBrowse，跟電腦版同一套）；
//! 清單只拿摘要，點開才拿完整內容。
//! 會連網、讀檔的（chipExamples、chipExFind、chipExPage、chipOpen）和出圖（chipWave）不要在 UI 執行緒叫。

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jbyteArray, jdouble, jint, jstring};
use jni::JNIEnv;
use nook_core::api::Client;
use nook_core::board as cb;
use nook_core::chip_text;
use nook_core::eda::{self, ExBrowse, ExQuery, Example, Leaf, Tok, EX_PAGE};
use nook_core::fsm::Machine;
use nook_core::gds::Layout;
use nook_core::journey::Drill;
use nook_core::natasha::Doing;
use nook_core::natasha::{design_query, ChipAt};
use nook_core::sch::SchView;
use nook_core::wave::{self as cw, Module, Radix, Scale, SigId, Wave};
use nook_draw::chip_theme;
use nook_draw::wave as dw;
use nook_draw::wiki_chart::EstMeasurer;
use nook_draw::{bench, board as db, fsm as df};
use qt_chart::render::svg::{svg, Layer};
use qt_chart::render::Prim;
use serde_json::{json, Value};

mod play;
mod sch;
mod sweep;
mod write;

use crate::{api, api_err, call, fail, guard, journey, lock, opt_string, string, text, LATE};

/// 範例下載到哪（App 私人資料夾旁邊的 eda/）；init 時設
static DIR: OnceLock<PathBuf> = OnceLock::new();
static STATE: Mutex<Chip> = Mutex::new(Chip {
    browse: None,
    full: Vec::new(),
    doc: None,
    sch: None,
    note: None,
    play: None,
    sweep: None,
    write: None,
    leaf: None,
    own: None,
});
/// 開一次檔加 1：下載到一半又點了別的，回來時對不上就丟掉
static ROUND: AtomicU64 = AtomicU64::new(0);
/// 登出一次加 1：拿清單到一半登出，回來就丟掉
static LOGIN: AtomicU64 = AtomicU64::new(0);

struct Chip {
    /// 範例清單；None 是還沒拿過
    browse: Option<ExBrowse>,
    /// 點開過、拿了完整內容（檔、說明）的範例
    full: Vec<Example>,
    doc: Option<Doc>,
    /// 從電路圖跳去看程式前的那張：返回時放大、點選的都還在
    sch: Option<(PathBuf, Box<sch::Schem>)>,
    /// 最近一次的錯誤或說明，view 裡帶一次
    note: Option<String>,
    /// 自己撥開關的那個範例（#1147）
    play: Option<play::Playing>,
    /// 改數值馬上看的那個範例（#1147）
    sweep: Option<sweep::Panel>,
    /// 自己寫 Verilog 的那個範例（#1194）
    write: Option<write::Panel>,
    /// 停在「從原理推」「實際接」（蓋在這個檔的其他頁上面）
    leaf: Option<Leaf>,
    /// 從「我的晶片」打開的那份：哪個檔、標題
    own: Option<(PathBuf, String)>,
}

struct Doc {
    /// 從哪個範例開的（代號，完整內容在 Chip::full）
    ex: Option<String>,
    path: PathBuf,
    body: Body,
}

enum Body {
    Wave(Box<Opened>),
    /// 原始碼：每行一串（字, 種類）
    Src(Vec<Vec<(String, &'static str)>>),
    /// 電路圖（.sch、Yosys 網表）
    Sch(Box<sch::Schem>),
    /// 版圖：這版還沒畫
    Later(&'static str),
}

struct Opened {
    wave: Wave,
    tree: Vec<Module>,
    range: (u64, u64),
    /// 沒放游標時看哪一刻：重設完、板子上都有值的那一刻（`board::start`）
    start: u64,
    scale: Option<Scale>,
    picked: Vec<SigId>,
    win: (u64, u64),
    cursor: Option<u64>,
    /// 選起來的那條（訊號 id）
    sel: Option<SigId>,
    /// 換過進位的那幾條；沒有的是 16 進位
    radix: HashMap<SigId, Radix>,
    /// 從第幾列看起
    top: usize,
    /// 上次畫的（點的時候換算時間、列）和畫布大小（CSS 像素）
    shown: Option<(dw::WaveView, f64, f64)>,
    /// 會亮的板子（#1147，跟電腦版同一套配法）；接不出來是空的
    slots: Vec<cb::Slot>,
    /// 狀態圖（#1121）；範例沒給、這個檔接不上是 None
    machine: Option<Machine>,
    /// 上次畫的板子和寬（點的時候看點到哪個零件、哪個狀態）
    board: Option<(bench::Bench, f64, f64)>,
}

impl Opened {
    /// 板子、狀態圖看的那一刻
    fn now(&self) -> u64 {
        self.cursor.unwrap_or(self.start)
    }

    fn rx(&self, id: SigId) -> Radix {
        self.radix.get(&id).copied().unwrap_or_default()
    }

    /// 勾的訊號各用幾進位，照列的順序
    fn radixes(&self) -> Vec<Radix> {
        self.picked.iter().map(|&i| self.rx(i)).collect()
    }

    /// 換進位換的是哪幾條：選起來那條，沒選就勾的全部（同電腦版 chip_radix）
    fn aim(&self) -> Vec<SigId> {
        self.sel.map_or_else(|| self.picked.clone(), |s| vec![s])
    }

    fn plot_w(&self) -> f64 {
        self.shown
            .as_ref()
            .map_or(1.0, |s| (s.1 - dw::label_w(s.1)).max(1.0))
    }

    /// 上次畫的名字欄寬（窄螢幕會縮，點選要跟畫出來的一致）
    fn label_w(&self) -> f64 {
        self.shown
            .as_ref()
            .map_or(dw::LABEL_W, |s| dw::label_w(s.1))
    }

    fn fit(h: f64) -> usize {
        ((h - dw::AXIS_H) / dw::ROW_H).floor().max(0.0) as usize
    }

    /// 選起這條：沒勾的加進來，不在畫面上的捲到看得到
    fn show(&mut self, id: SigId) {
        let row = self
            .picked
            .iter()
            .position(|&p| p == id)
            .unwrap_or_else(|| {
                self.picked.push(id);
                self.picked.len() - 1
            });
        self.sel = Some(id);
        let fit = self.shown.as_ref().map_or(1, |s| Opened::fit(s.2)).max(1);
        if !(self.top..self.top + fit).contains(&row) {
            self.top = (row + 1).saturating_sub(fit);
        }
    }
}

/// init 時記下 eda 資料夾：書的快取資料夾 `dir` 的上一層底下的 eda/（跟電腦版 eda::dir 同樣放法）
pub(crate) fn set_dir(books: &str) {
    let base = Path::new(books).parent().unwrap_or(Path::new(books));
    let _ = DIR.set(base.join("eda"));
}

/// 登出時要清的那個資料夾
pub(crate) fn dir() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

/// 登出、換金鑰：範例和開著的檔都不留（下載在本機的由 nook_core::sign_out 清）
pub(crate) fn forget() {
    ROUND.fetch_add(1, Ordering::SeqCst);
    LOGIN.fetch_add(1, Ordering::SeqCst);
    let mut g = lock(&STATE);
    g.browse = None;
    g.full.clear();
    g.play = None;
    g.sweep = None;
    g.write = None;
    g.doc = None;
    g.own = None;
    g.sch = None;
    g.note = None;
}

/// 範例清單（連網）：重拿各級個數和打開的那幾級（搜尋字、來源照上次的）。回的見 [`list_json`]；{"error","login"}
pub fn examples() -> Value {
    reload(|b| {
        b.renew(); // 手上的留著：沒拿成也還看得到
        true
    })
}

/// 上次存的清單（`a` 是 [`Client::last`]，不連網）；手上已經有就不換
pub(crate) fn examples_of(a: &Client) -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let mut last = ExBrowse::default();
    if let Err(e) = a.eda_examples_fill(&mut last) {
        return api_err(e);
    }
    browsing(login, |b| {
        if b.put_last(last) {
            list_json(b, None)
        } else {
            fail(LATE)
        }
    })
    .unwrap_or_else(|v| v)
}

/// 搜尋、換來源、開關只看有波形的（連網；`source` 空的是全部）：跟上次一樣、也更新過就不重拿
pub fn find(q: &str, source: &str, wave: bool) -> Value {
    let src = Some(source.to_owned()).filter(|s| !s.is_empty());
    reload(|b| {
        let new = b.set(q, src) | b.set_wave(wave);
        if !new && b.old() {
            b.renew();
            return true;
        }
        new
    })
}

/// 按一級的標題：開或收，不連網（正在更新的照樣更新）。多一個 `load`：true 要接著叫 [`page`]
pub fn level(level: &str) -> Value {
    tap(|b| b.toggle(level))
}

/// 一級的「再載入」：標成在拿，不連網；同樣看 `load`
pub fn more(level: &str) -> Value {
    tap(|b| b.next(level).is_some())
}

fn page_of(g: &Chip, leaf: Leaf) -> Option<(String, String)> {
    let id = g.doc.as_ref()?.ex.as_ref()?;
    g.full.iter().find(|e| e.id == *id)?.leaf(leaf)
}

/// 「從原理推」「實際接」開了、收了（空字；Kotlin 管），給 [`doing`] 看
pub fn leaf_on(key: &str) {
    lock(&STATE).leaf = Leaf::of(key);
}

/// 開著的這一課的那一頁，排成網頁（同 Wiki 頁）：`{"html","csp"}`；沒有是 null
pub fn leaf(key: &str) -> Value {
    let page = Leaf::of(key).and_then(|l| page_of(&lock(&STATE), l));
    page.map_or(Value::Null, |(title, md)| {
        crate::wiki::plain_page(&title, &md)
    })
}

/// 照順序學換一條（`key` 是 tracks 的 key），不連網
pub fn track(key: &str) -> Value {
    let to = eda::Track::ALL.into_iter().find(|t| t.key() == key);
    tap(|b| {
        if let Some(t) = to {
            b.set_track(t);
        }
        false
    })
}

fn tap(f: impl FnOnce(&mut ExBrowse) -> bool) -> Value {
    let mut g = lock(&STATE);
    let Some(b) = g.browse.as_mut().filter(|b| b.sections.is_some()) else {
        return fail(LATE);
    };
    let load = f(b);
    let mut v = list_json(b, None);
    v["load"] = json!(load);
    v
}

/// 拿一級的下一頁（連網）：[`level`]、[`more`] 說要拿的那級
pub fn page(level: &str) -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let run = || {
        let gen = browsing(login, |b| b.gen)?;
        let note = fetch(login, &api, gen, level)?;
        listed(login, gen, note)
    };
    run().unwrap_or_else(|v| v)
}

/// 清單在原地改：連網前後各拿一次鎖，中間按標題、開檔都照常。登出了就不碰，回 Err(要回給畫面的)
fn browsing<T>(login: u64, f: impl FnOnce(&mut ExBrowse) -> T) -> Result<T, Value> {
    let mut g = lock(&STATE);
    if LOGIN.load(Ordering::SeqCst) != login {
        return Err(fail("登出了"));
    }
    Ok(f(g.browse.get_or_insert_with(ExBrowse::default)))
}

/// 現在的清單；中間又重拿了就回 [`LATE`]
fn listed(login: u64, gen: u64, note: Option<String>) -> Result<Value, Value> {
    browsing(login, |b| (b.gen == gen).then(|| list_json(b, note)))?.ok_or_else(|| fail(LATE))
}

/// 照順序學每個做到哪（連網），換進手上的清單；清單正在換就先收著，回 [`LATE`]
pub fn mine() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let run = || {
        let labs = api().and_then(|a| a.eda_path_labs()).map_err(api_err)?;
        browsing(login, |b| {
            b.got_labs(labs);
            (b.sections.is_some()).then(|| list_json(b, None))
        })?
        .ok_or_else(|| fail(LATE))
    };
    run().unwrap_or_else(|v| v)
}

/// `f` 說要重拿（true）就拿各級個數、接著拿打開的那幾級的第一頁；某一頁出錯不算整個錯，寫在 note
fn reload(f: impl FnOnce(&mut ExBrowse) -> bool) -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let run = || {
        let (go, gen, q) = browsing(login, |b| (f(b), b.gen, b.head()))?;
        let mut note = None;
        if go {
            let p = api.eda_examples_head(&q).map_err(api_err)?;
            for l in browsing(login, |b| b.got_head(gen, p))? {
                note = fetch(login, &api, gen, &l)?.or(note);
            }
        }
        listed(login, gen, note)
    };
    run().unwrap_or_else(|v| v)
}

/// 拿一級的下一頁（已經標好在拿）放進清單；出錯回說明
fn fetch(login: u64, a: &Client, gen: u64, level: &str) -> Result<Option<String>, Value> {
    let (q, offset) = browsing(login, |b| b.page_query(level))?;
    let got = a.eda_examples_page(&q, offset, EX_PAGE);
    let note = got.as_ref().err().map(eda::error_text);
    browsing(login, |b| b.got_page(gen, level, offset, got.ok()))?;
    Ok(note)
}

/// 清單：`{q,source,wave:只看有波形的,waves:有波形的個數,total,sources:[{id,label,count}],route:「照順序學」那塊的標題,track:現在看哪一條,tracks:[{key,name}]（只有一條是空的）,path:[同 items，多 no、goal、
/// labs（見 [`labs_json`]）],sections:[{level,count,open,loading,more,items:[見 item_json]}],note}`；
/// sections 是 null 是還沒讀到；`old` 是還有更新前的（[`ExBrowse::old`]）；`rev` 一次比一次大，比手上小的是晚到的舊樣子。
/// 拿著 [`STATE`] 的鎖叫，rev 才照先後
fn list_json(b: &ExBrowse, note: Option<String>) -> Value {
    static REV: AtomicU64 = AtomicU64::new(0);
    json!({
        "rev": REV.fetch_add(1, Ordering::SeqCst) + 1,
        "old": b.old(),
        "q": b.q,
        "source": b.source,
        "wave": b.wave,
        "waves": b.waves,
        "total": b.total(),
        "sources": b.sources.iter().map(|(s, n)| json!({ "id": s, "label": eda::source_label(s), "count": n })).collect::<Vec<_>>(),
        "route": b.route_title(),
        "track": b.track().key(),
        "tracks": b.tracks().iter().map(|(t, _)| json!({ "key": t.key(), "name": t.name() })).collect::<Vec<_>>(),
        "path": b.route().iter().filter_map(|e| {
            let (mut v, p) = (item_json(e), e.path.as_ref()?);
            (v["no"], v["goal"]) = (json!(p.no), json!(p.goal));
            v["labs"] = labs_json(b, &e.id);
            Some(v)
        }).collect::<Vec<_>>(),
        "sections": b.sections.as_ref().map(|ss| ss.iter().map(|s| json!({
            "level": s.level,
            "count": s.count,
            "open": s.open,
            "loading": s.loading,
            "more": s.more(),
            "items": s.items.iter().map(item_json).collect::<Vec<_>>(),
        })).collect::<Vec<_>>()),
        "note": note,
    })
}

/// 做到哪：`{say,done,next:「接著學」（只有下一個有）,again:「今天再考 1 題」}`；還沒拿到、沒有動手題是 null
fn labs_json(b: &ExBrowse, id: &str) -> Value {
    let next = b.next_up().filter(|(n, _)| *n == id).map(|(_, say)| say);
    b.labs(id).map_or(
        Value::Null,
        |l| json!({ "say": l.say(), "done": l.done(), "next": next, "again": l.say_again() }),
    )
}

/// 清單上的一個：`{id,title,story,meta,has,wave}`；meta 是「來源 · 作者 · 授權 · 標籤」，has 是有哪幾步（摘要照後端的狀態），
/// wave 是有沒有波形
fn item_json(e: &Example) -> Value {
    let mut meta = vec![e.credit().line()];
    meta.extend(e.tags.iter().take(4).cloned());
    let has: Vec<&str> = if e.is_summary() {
        (eda::STEPS.iter())
            .filter(|(k, ..)| e.steps.get(*k).is_some_and(|s| s.state == "ok"))
            .map(|(_, l, _)| *l)
            .collect()
    } else {
        (e.steps().into_iter())
            .filter(|s| s.file.is_some())
            .map(|s| s.label)
            .collect()
    };
    json!({
        "id": e.id,
        "title": e.title,
        "story": e.story,
        "meta": meta.join(" · "),
        "has": has.join("、"),
        "wave": e.has_wave(),
    })
}

/// 固定五步 SystemC 模型 → RTL → 波形 → 電路圖 → 版圖（nook_core::eda::STEPS）：`[{key,label,file,why}]`，
/// file 是 files 的索引（給 chipOpen），電路圖要 Yosys 合成的是 [`CIRCUIT`]；沒有是 -1、why 寫原因。
/// 手機沒有模擬，叫人去電腦版跑
fn steps_json(e: &Example) -> Vec<Value> {
    let steps = e.shown_steps();
    // 類比電路只有電路圖：其他四步本來就沒有，不列一排灰的
    let only = (steps.iter()).all(|s| s.file.is_some() == (s.key == "circuit"));
    (steps.into_iter())
        .filter(|s| !only || s.file.is_some())
        .map(|s| {
            let why = s.missing(false); // 手機沒有模擬
            let synth = s.run == Some("yosys") && e.design.is_some();
            json!({
                "key": s.key,
                "label": s.label,
                "file": s.file.map_or(if synth { CIRCUIT } else { -1 }, |i| i as i64),
                "why": why,
            })
        })
        .collect()
}

fn ext(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// 檔名 → 畫面種類：wave、src、gds、sch、other
fn kind_of(name: &str) -> &'static str {
    let e = ext(name);
    if cw::EXTS.contains(&e.as_str()) {
        "wave"
    } else if matches!(e.as_str(), "v" | "sv" | "vh" | "svh")
        || eda::MODEL_EXTS.contains(&e.as_str())
    {
        "src"
    } else if e == "gds" {
        "gds"
    } else if matches!(e.as_str(), "sch" | "sym" | "spice") || eda::is_net(name) {
        "sch"
    } else {
        "other"
    }
}

/// Natasha 連結的設計、檔（設計名照 [`seen`] 給她的那個）→ 開那個範例的那個檔。
/// 點開過的先找，找不到用設計名搜清單、拿代號或設計名對得上的那個（連網）
pub fn open_at(design: &str, file: &str, at: &cw::Point) -> Value {
    journey::drill_do("lab-off", 0.);
    let round = ROUND.fetch_add(1, Ordering::SeqCst) + 1;
    if *at == cw::Point::default() {
        return unless_stale(round, find_at(design, file, round));
    }
    // 就是開著的這個波形：指過去就好，不重讀
    if place().is_some_and(|(d, f)| d == design && f == file) {
        if let Some(v) = point(at) {
            return v;
        }
    }
    let v = unless_stale(round, find_at(design, file, round));
    if v["kind"] != "wave" || ROUND.load(Ordering::SeqCst) != round {
        return v;
    }
    point(at).unwrap_or(v)
}

/// 開著的波形指到那一刻、那條訊號：游標放過去、訊號加進來選起來。開著的不是波形是 None
fn point(at: &cw::Point) -> Option<Value> {
    let mut g = lock(&STATE);
    let Some(Body::Wave(o)) = g.doc.as_mut().map(|d| &mut d.body) else {
        return None;
    };
    let (t, sig, miss) = at.find(&o.tree, o.scale, o.range);
    if let Some(t) = t {
        o.cursor = Some(t);
        o.win = cw::show(o.win, t, o.range);
    }
    if let Some(id) = sig {
        o.show(id);
    }
    if miss.is_some() {
        g.note = miss;
    }
    Some(view_of(&mut g))
}

fn find_at(design: &str, file: &str, round: u64) -> Value {
    // 合成出的網表不在範例的檔裡
    let of = |e: &Example| {
        if file == eda::NETLIST {
            (e.seen_name() == design).then_some(CIRCUIT)
        } else {
            e.file_of(design, file).map(|k| k as i64)
        }
    };
    let hit = (lock(&STATE).full.iter()).find_map(|e| of(e).map(|k| (e.id.clone(), k)));
    if let Some((id, k)) = hit {
        return open_in(&id, k, round);
    }
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let q = ExQuery {
        q: design_query(design).to_owned(),
        ..ExQuery::default()
    };
    let found = (api.eda_examples_page(&q, 0, 20).ok())
        .and_then(|p| (p.examples.into_iter()).find(|x| x.id == design || x.seen_name() == design))
        .and_then(|x| {
            if x.is_summary() {
                api.eda_example_detail(&x.id).ok()
            } else {
                Some(x)
            }
        })
        .and_then(|x| of(&x).map(|k| (x, k)));
    match found {
        Some((x, k)) => {
            let id = x.id.clone();
            remember(x);
            open_in(&id, k, round)
        }
        None => fail(format!("範例裡沒有 {design} 的 {file}，到電腦版看")),
    }
}

/// 記下拿到的完整內容（同一個換新的）
fn remember(x: Example) {
    let mut g = lock(&STATE);
    g.full.retain(|e| e.id != x.id);
    g.full.push(x);
}

/// [`open_example`] 的 `file`：這個範例合成出來的電路圖
const CIRCUIT: i64 = -2;
/// 合成最多等多久
const SYNTH_WAIT: Duration = Duration::from_secs(120);

/// 開範例 `id` 的第 `file` 個檔（-1 是範例說先開的那個、-2 是 Yosys 合成出的電路圖，沒跑過就送去跑）：還沒拿過完整內容就先拿，再下載那個檔打開（連網、讀檔）
pub fn open_example(id: &str, file: i64) -> Value {
    journey::drill_do("lab-off", 0.);
    let round = ROUND.fetch_add(1, Ordering::SeqCst) + 1;
    let v = unless_stale(round, open_in(id, file, round));
    let mut g = lock(&STATE);
    let blank = v["kind"] == "later" || v["kind"] == "sch";
    if file == -1 && blank && sweep::instead(&mut g, id) {
        return view_of(&mut g);
    }
    v
}

/// 開範例 `id` 的動手題（#1147；`lab` 是指定哪一題）：要看的波形開著就留著，沒開就下載、打開；答完的停在那一刻（連網、讀檔）
pub fn open_labs(id: &str, lab: Option<&str>) -> Value {
    let round = ROUND.fetch_add(1, Ordering::SeqCst) + 1;
    unless_stale(round, labs_in(id, lab, round))
}

/// 「今天再考」：到期的那幾題重新答，從第一題開始
pub fn again(id: &str) -> Value {
    let due = lock(&STATE)
        .browse
        .as_ref()
        .and_then(|b| b.labs(id))
        .map(|l| l.again.clone())
        .unwrap_or_default();
    journey::redo(&due);
    open_labs(id, due.first().map(String::as_str))
}

fn labs_in(id: &str, lab: Option<&str>, round: u64) -> Value {
    let ex = match whole(id) {
        Ok(x) => x,
        Err(e) => return e,
    };
    if ROUND.load(Ordering::SeqCst) != round {
        return json!({ "stale": true });
    }
    let wave = journey::drill(&ex, lab);
    let Some(k) = wave.and_then(|w| ex.files.iter().position(|f| f.name == w)) else {
        return fail("這個範例還沒有動手題");
    };
    let curve = journey::drill_curve().is_some();
    let here = {
        let g = lock(&STATE);
        let name = |d: &Doc| d.path.file_name().is_some_and(|n| *n == *ex.files[k].name);
        (g.doc.as_ref()).is_some_and(|d| {
            d.ex.as_deref() == Some(id) && name(d) && (curve || matches!(d.body, Body::Wave(_)))
        })
    };
    if !here {
        let ex_file = ex.files[k].name.clone();
        remember(ex);
        let v = open_in(id, k as i64, round);
        let opened = v["kind"] == "wave" || curve && v["file"] == ex_file.as_str();
        if !opened {
            return v;
        }
    }
    sweep::lab(&mut lock(&STATE), true);
    act("lab-look", 0., 0.)
}

/// 範例的完整內容：點開過的、清單裡就帶著的，沒有就拿（連網）
fn whole(id: &str) -> Result<Example, Value> {
    let have = {
        let g = lock(&STATE);
        (g.full.iter().find(|e| e.id == id).cloned()).or_else(|| {
            g.browse
                .as_ref()?
                .find(id)
                .filter(|e| !e.is_summary())
                .cloned()
        })
    };
    match have {
        Some(e) => Ok(e),
        None => api()
            .and_then(|a| a.eda_example_detail(id))
            .map_err(api_err),
    }
}

/// 下載時按了返回、又點了別的：那次失敗也不用說（登入過期照說）
fn unless_stale(round: u64, v: Value) -> Value {
    if v.get("error").is_some() && v["login"] != true && ROUND.load(Ordering::SeqCst) != round {
        return json!({ "stale": true });
    }
    v
}

fn open_in(id: &str, file: i64, round: u64) -> Value {
    let Some(dir) = DIR.get().cloned() else {
        return fail("還沒初始化（沒有放範例的資料夾）");
    };
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let ex = match whole(id) {
        Ok(e) => e,
        Err(e) => return e,
    };
    if file == CIRCUIT {
        return match synth(&api, &ex, &dir, round) {
            Ok(path) => {
                let body = load(&path, Some(&ex));
                put(ex, path, body, round)
            }
            Err(v) => v,
        };
    }
    // 沒指定第幾個就開 eda_example 挑的（範例說的，或五步第一個有檔的）
    let pick = usize::try_from(file).ok().and_then(|k| ex.with_open(k));
    let ask = pick.as_ref().unwrap_or(&ex);
    let path = match Client::eda_example_path(ask, &dir) {
        // 手機還不畫的（版圖有到 26MB）不讓人等：先顯示，檔在背後抓，Natasha 要讀
        Ok(p) if later(&p).is_some() => {
            let ask = ask.clone();
            std::thread::spawn(move || {
                static ONE: Mutex<()> = Mutex::new(()); // 同一個檔不同時抓兩次
                let _one = lock(&ONE);
                if let Err(e) = api.eda_example(&ask, &dir) {
                    eprintln!("nook: {e}");
                }
            });
            p
        }
        Ok(_) => match api.eda_example(ask, &dir) {
            Ok(p) => {
                // 會動的電路圖（#1452）：跟打開的檔一起抓好，畫的時候只讀本機。抓不到就只是沒有那張圖
                if let Some(x) = ex.circuit() {
                    if let Err(e) = api.eda_example(&x, &dir) {
                        eprintln!("nook: {e}");
                    }
                }
                p
            }
            Err(e) => return fail(e),
        },
        Err(e) => return fail(e),
    };
    let body = load(&path, Some(&ex));
    put(ex, path, body, round)
}

/// 這個範例的網表：跑好的直接下載，沒有就送 Yosys、等它跑完
fn synth(api: &Client, ex: &Example, dir: &Path, round: u64) -> Result<PathBuf, Value> {
    let Some(design) = ex.design.as_deref() else {
        return Err(fail("這個範例沒有可以合成的設計"));
    };
    let start = Instant::now();
    let stale = || ROUND.load(Ordering::SeqCst) != round;
    let got = api.eda_netlist(design, dir, || {
        std::thread::sleep(Duration::from_millis(1500));
        !stale() && start.elapsed() < SYNTH_WAIT
    });
    match got {
        _ if stale() => Err(json!({ "stale": true })),
        Ok(Some(path)) => Ok(path),
        Ok(None) => Err(fail("合成還沒跑完，過一下再按一次")),
        Err(e) => Err(fail(e)),
    }
}

/// 從「我的晶片」打開一份結果（#1452）：`get` 去下載，不屬於哪個範例。下載的時候又點了別的就回 stale
pub(crate) fn open_own(title: String, get: impl FnOnce() -> Result<PathBuf, String>) -> Value {
    journey::drill_do("lab-off", 0.);
    let round = ROUND.fetch_add(1, Ordering::SeqCst) + 1;
    let path = match get() {
        Ok(p) => p,
        Err(e) => return unless_stale(round, fail(e)),
    };
    let body = load(&path, None);
    {
        let mut g = lock(&STATE);
        if ROUND.load(Ordering::SeqCst) == round {
            g.own = Some((path.clone(), title));
        }
    }
    place_doc(None, path, body, round)
}

/// 讀好的檔放上畫面
fn put(ex: Example, path: PathBuf, body: Result<Body, String>, round: u64) -> Value {
    let id = ex.id.clone();
    remember(ex);
    place_doc(Some(id), path, body, round)
}

fn place_doc(ex: Option<String>, path: PathBuf, body: Result<Body, String>, round: u64) -> Value {
    let mut g = lock(&STATE);
    if ROUND.load(Ordering::SeqCst) != round {
        // 下載的時候又點了別的
        return json!({ "stale": true });
    }
    match body {
        Ok(mut body) => {
            if let Body::Sch(s) = &mut body {
                if let Some((_, old)) = g.sch.take_if(|(p, _)| *p == path) {
                    *s = old;
                }
            }
            if let Some(Doc {
                path,
                body: Body::Sch(s),
                ..
            }) = g.doc.take()
            {
                g.sch = Some((path, s));
            }
            g.doc = Some(Doc { ex, path, body });
            g.note = None;
            if let Some(p) = &mut g.sweep {
                p.off();
            }
        }
        Err(e) => g.note = Some(e),
    }
    view_of(&mut g)
}

/// 手機還不畫的檔：畫面上說什麼
fn later(path: &Path) -> Option<&'static str> {
    match kind_of(path.file_name()?.to_str()?) {
        "wave" | "src" | "sch" => None,
        "gds" => Some("版圖這版先在電腦版看"),
        _ => Some("這種檔這版還不能看"),
    }
}

/// 照副檔名讀檔；板子、狀態圖照範例 `ex` 說的接
fn load(path: &Path, ex: Option<&Example>) -> Result<Body, String> {
    if let Some(why) = later(path) {
        return Ok(Body::Later(why));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match kind_of(&name) {
        "wave" => {
            let mut w = Wave::open(path).map_err(|e| format!("{name}：{e}"))?;
            let (tree, range, scale) = (w.tree().to_vec(), w.range(), w.scale());
            let board = ex.and_then(|x| x.board_for(&name));
            let slots = cb::slots(&w, &name, board.as_ref());
            let machine =
                (ex.and_then(|x| x.fsm_for(&name))).and_then(|f| Machine::load(&mut w, &name, &f));
            let picked = cb::first_rows(&w, &slots, ex.map_or("", |x| &x.look_at));
            let start = cb::start(&mut w, &slots, range);
            Ok(Body::Wave(Box::new(Opened {
                wave: w,
                tree,
                range,
                start,
                scale,
                picked,
                win: cw::full_window(range),
                cursor: None,
                sel: None,
                radix: HashMap::new(),
                top: 0,
                shown: None,
                slots,
                machine,
                board: None,
            })))
        }
        "sch" => Ok(Body::Sch(Box::new(sch::open(path)?))),
        _ => {
            let raw = std::fs::read(path).map_err(|e| format!("{name}：讀不了（{e}）"))?;
            Ok(Body::Src(colored(&eda::src_text(
                &String::from_utf8_lossy(&raw),
            ))))
        }
    }
}

fn tok_name(t: Tok) -> &'static str {
    match t {
        Tok::Keyword => "kw",
        Tok::Ident => "id",
        Tok::Number => "num",
        Tok::Str => "str",
        Tok::Comment => "cmt",
        Tok::Directive => "dir",
    }
}

/// 原始碼切成每行的（字, 種類）；沒上色的種類是 ""
fn colored(text: &str) -> Vec<Vec<(String, &'static str)>> {
    let toks = eda::hdl_tokens(text);
    text.split('\n')
        .zip(toks)
        .map(|(line, toks)| {
            let mut out = Vec::new();
            let mut at = 0;
            for (r, t) in toks {
                let (Some(plain), Some(hit)) = (line.get(at..r.start), line.get(r.clone())) else {
                    continue;
                };
                if !plain.is_empty() {
                    out.push((plain.to_string(), ""));
                }
                out.push((hit.to_string(), tok_name(t)));
                at = r.end;
            }
            if let Some(rest) = line.get(at..).filter(|s| !s.is_empty()) {
                out.push((rest.to_string(), ""));
            }
            out
        })
        .collect()
}

/// 開著的是哪個範例的哪個檔（只算 Natasha 的對話串用，不讀內容，#870）
pub(crate) fn place() -> Option<(String, String)> {
    let g = lock(&STATE);
    let d = g.doc.as_ref()?;
    let file = d.path.file_name()?.to_string_lossy().into_owned();
    let id = d.ex.as_deref()?;
    let ex = g.full.iter().find(|e| e.id == id)?;
    Some((ex.seen_name().into_owned(), file))
}

/// 開著的檔上面在做什麼，和給 Natasha 看的那幾行：動手題、改數值、自己撥。沒開檔是 None
pub(crate) fn doing() -> Option<(Doing, Vec<String>)> {
    let g = lock(&STATE);
    let d = g.doc.as_ref()?;
    let file = d.path.file_name()?.to_string_lossy();
    if let Some(x) = d.ex.as_deref().and_then(|ex| journey::drill_say(ex, &file)) {
        return Some(x);
    }
    let page = g.leaf.and_then(|l| Some((l, page_of(&g, l)?.0)));
    if let Some((l, title)) = page {
        return Some((Doing::Leaf(l), l.say(&title)));
    }
    if g.sweep.as_ref().and_then(|p| p.over(d)).is_some() {
        return Some((Doing::Sweep, vec![]));
    }
    // 自己寫：這裡只講題目和結果，他寫的字在 [`seen`]
    if let Some(say) = write::tell(&g, d) {
        return Some((Doing::Write, say));
    }
    let play = g.play.as_ref().and_then(|p| p.on(&d.path));
    let (doing, mut say) = play.map_or((Doing::Look, vec![]), |p| (Doing::Play, p.tell()));
    if let Body::Wave(o) = &d.body {
        let at = o.now();
        say.extend((o.machine.as_ref()).map(|m| format!("狀態圖：{}", m.say(at))));
    }
    Some((doing, say))
}

/// 給 Natasha 的設計名（`seen_name`）是 `seen` 的範例標題：「在聊：…」寫範例名不寫代號（同電腦版 chip_example_title）
pub(crate) fn title_of(seen: &str) -> Option<String> {
    let g = lock(&STATE);
    let ex = g.full.iter().find(|e| e.seen_name() == seen)?;
    Some(ex.title.clone())
}

/// 問她時會不會帶上框裡的字（寫在「在聊」下面）；沒在「自己寫」是 None
pub(crate) fn hint() -> Option<&'static str> {
    nook_core::natasha::writing_hint(&write::mine(&lock(&STATE))?)
}

/// 給 Natasha：開著哪個範例的哪個檔、檔裡的內容（#838，寫法跟電腦版同一份 chip_text）、波形游標停在哪。
/// `lines` 是原始碼畫面上看得到的行（從 0 起，Kotlin 量的），`pick` 是選起來的字（見 [`picked`]）。
/// 版圖手機還沒畫，內容照樣讀給她
pub(crate) fn seen(lines: Option<Range<usize>>, pick: Option<Range<usize>>) -> Option<ChipAt> {
    let mut g = lock(&STATE);
    // 自己寫：他問的這一次帶上框裡的字；範例的檔不帶，題目和結果在 visible
    if let Some(code) = write::mine(&g) {
        let d = g.doc.as_ref()?;
        let ex = d.ex.as_deref()?;
        let design = g.full.iter().find(|e| e.id == ex)?.seen_name().into_owned();
        let file = d.path.file_name()?.to_string_lossy().into_owned();
        return Some(ChipAt::writing(design, file, &code));
    }
    let Chip {
        full, doc, sweep, ..
    } = &mut *g;
    let d = doc.as_mut()?;
    let sweep = sweep.as_ref().and_then(|p| p.over(d)).cloned();
    let file = d.path.file_name()?.to_string_lossy().into_owned();
    let id = d.ex.as_deref()?;
    let ex = full.iter().find(|e| e.id == id)?;
    let (mut line, mut selection, mut wave_at) = (None, None, None);
    let text = chip_text::with_note(Some(ex), false, None, |max| match &mut d.body {
        // 蓋在檔上面：他看的是曲線
        _ if sweep.is_some() => sweep.as_ref().map(|s| s.tell(max)),
        Body::Wave(o) => {
            wave_at = o.cursor.map(|c| cw::fmt_time(o.scale, c));
            let (win, c) = (o.win, o.cursor);
            let place = (&*ex.seen_name(), &*file);
            let radix = o.radixes();
            chip_text::wave(&mut o.wave, place, &o.picked, &radix, win, (c, None), max).ok()
        }
        Body::Src(l) => {
            let l: Vec<String> = (l.iter())
                .map(|segs| segs.iter().map(|(s, _)| s.as_str()).collect())
                .collect();
            (line, selection) = pick.and_then(|p| picked(&l, p)).unzip();
            Some(chip_text::source(&l, lines, max))
        }
        Body::Sch(s) => Some(s.tell(max)),
        Body::Later(_) => match kind_of(&file) {
            "gds" => {
                let l = Layout::open(&d.path).ok()?;
                let name = nook_draw::gds::sky130_name;
                Some(chip_text::layout(&l, name, None, max))
            }
            _ => None,
        },
    });
    Some(ChipAt {
        design: ex.seen_name().into_owned(),
        file,
        line,
        selection: selection.flatten(),
        wave_at,
        text,
        ..Default::default()
    })
}

/// 原始碼選起來的：`at` 是 Kotlin 那塊字裡從哪到哪（UTF-16；每行前面有補齊的行號和兩個空格，見 Chip.kt srcView）
/// → 從第幾行選起（從 1 起）、選到的原文（不含行號；只選到行號、空白是 None）
fn picked(lines: &[String], at: Range<usize>) -> Option<(u32, Option<String>)> {
    let gutter = lines.len().to_string().len() + 2;
    let (mut pos, mut hit) = (0, Vec::new());
    for (i, l) in lines.iter().enumerate() {
        let l: Vec<u16> = l.encode_utf16().collect();
        let (from, to) = (pos + gutter, pos + gutter + l.len());
        if at.start < to.max(from) && at.end > pos {
            let cut = at.start.clamp(from, to) - from..at.end.clamp(from, to) - from;
            hit.push((i, String::from_utf16_lossy(&l[cut])));
        }
        pos = to + 1;
    }
    let text = hit.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>();
    let text = Some(text.join("\n").trim().to_owned()).filter(|s| !s.is_empty());
    let first = hit.iter().find(|(_, s)| !s.trim().is_empty());
    let (i, _) = first.or(hit.first())?;
    Some((*i as u32 + 1, text))
}

/// 現在的畫面（不連網）
pub fn view() -> Value {
    view_of(&mut lock(&STATE))
}

fn view_of(g: &mut Chip) -> Value {
    let say = play::say_now(g);
    sweep::settle(g);
    write::settle(g);
    let note = g.note.take();
    let Some(d) = g.doc.as_ref() else {
        return json!({ "kind": "none", "note": note });
    };
    let ex = (d.ex.as_deref()).and_then(|id| g.full.iter().find(|e| e.id == id));
    let name = d
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let own = (g.own.as_ref()).filter(|(p, _)| d.ex.is_none() && *p == d.path);
    let own = own.map(|(_, title)| title);
    let mut v = json!({
        "file": name.as_str(),
        "example": d.ex,
        "title": ex.map(|e| &e.title).or(own),
        "story": ex.map(|e| e.story.clone()),
        "look_at": ex.map(|e| e.look_at.clone()),
        // 「講深一點」：Wiki 哪一頁、哪一節（沒說是 null）
        "deep": ex.and_then(|e| e.deep()).map(|d| json!({ "say": d.say(), "slug": d.slug, "anchor": d.anchor })),
        // 有沒有「從原理推」「實際接」；內容用 chipLeaf 拿
        "leaves": ex.map_or(vec![], |e| e.leaves()).iter()
            .map(|l| json!({ "key": l.key(), "name": l.name() })).collect::<Vec<_>>(),
        // 這個檔不是作者寫的那份：怎麼來的（#1462）
        "made": ex.and_then(|e| e.note_of(&name)),
        // 出處（#854）：line 是「來源 · 作者 · 授權」，url 只有 https 的
        "credit": ex.map(|e| { let c = e.credit(); json!({ "line": c.line(), "url": c.url }) }),
        "files": ex.map(|e| e.files.iter().map(|f| json!({ "name": f.name, "kind": kind_of(&f.name) })).collect::<Vec<_>>()),
        "steps": ex.map(steps_json),
        // 同一步不只一個檔（六站的版圖、程式和測試台）：五步底下再一排
        "beside": ex.map(|e| {
            (e.beside(&name).into_iter())
                .map(|(file, label, on)| json!({ "file": file, "label": label, "on": on }))
                .collect::<Vec<_>>()
        }),
        "labs": ex.is_some_and(|e| Drill::new(e, None).is_some()),
        "drill": ex.map(|e| journey::drill_view(&e.id, &name)),
        "sweep": sweep::json(g.sweep.as_ref(), d, ex),
        "write": write::json(g.write.as_ref(), d, ex),
        "note": note,
    });
    if let Some(e) = ex.filter(|_| g.write.as_ref().is_some_and(|p| p.wave_of(d))) {
        v["title"] = format!("自己寫：{}", e.title).into();
    }
    match &d.body {
        Body::Wave(o) => {
            v["kind"] = "wave".into();
            v["wave"] = wave_json(o);
            v["play"] = play::json(g.play.as_ref(), d, ex, o, say.as_deref());
            // 自己撥的那個檔：步驟列照樣亮在「波形」
            if let Some((x, e)) = (g.play.as_ref().filter(|x| x.on(&d.path).is_some())).zip(ex) {
                v["file"] = x.first_file().into();
                v["title"] = format!("自己撥：{}", e.title).into();
            }
        }
        Body::Src(lines) => {
            v["kind"] = "src".into();
            v["lines"] = lines
                .iter()
                .map(|l| l.iter().map(|(s, k)| json!([s, k])).collect::<Vec<_>>())
                .collect();
        }
        Body::Sch(s) => {
            v["kind"] = "sch".into();
            s.json(&mut v, ex);
        }
        Body::Later(why) => {
            v["kind"] = "later".into();
            v["later"] = (*why).into();
        }
    }
    v
}

fn wave_json(o: &Opened) -> Value {
    let t = |x: u64| cw::fmt_time(o.scale, x);
    json!({
        "from": t(o.win.0),
        "to": t(o.win.1),
        "cursor": o.cursor.map(t),
        "rows": o.picked.len(),
        // 換進位那顆鈕上的字：現在用幾進位寫
        "radix": o.aim().first().map_or(Radix::Hex, |&i| o.rx(i)).label(),
        "top": o.top,
        // 板子上有哪些零件；空的就沒有板子
        "board": (o.slots.iter().map(|s| s.name.as_str()))
            .chain(o.machine.iter().map(|_| "狀態圖"))
            .collect::<Vec<_>>(),
        // 狀態圖下面那一行：現在在哪、怎麼來的、接下來等什麼
        "state": o.machine.as_ref().map(|m| m.say(o.now())),
        // 現在的狀態在上次畫的那張板子上從多高到多高：板子要捲的時候捲到看得見
        "stateAt": o.board.as_ref().and_then(|(b, w, k)| b.now_span(*w).map(|s| [s.0 * k, s.1 * k])),
        "modules": o.tree.iter().filter(|m| !m.signals.is_empty()).map(|m| json!({
            "path": m.path,
            "signals": m.signals.iter().map(|s| json!({
                "id": s.id,
                "name": s.name,
                "width": s.width,
                "on": o.picked.contains(&s.id),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

/// 波形畫進 w×h（CSS 像素），dpr 倍出 PNG；沒開波形或畫不出來是 None（讀檔、算段要時間，不要在 UI 執行緒叫）
pub fn wave_png(w: f64, h: f64, dpr: f64) -> Option<Vec<u8>> {
    if !(w >= 1.0 && h >= 1.0 && dpr > 0.0) {
        return None;
    }
    let mut g = lock(&STATE);
    let Some(Body::Wave(o)) = g.doc.as_mut().map(|d| &mut d.body) else {
        return None;
    };
    let rows = cw::visible(o.picked.len(), o.top, Opened::fit(h));
    o.top = rows.start;
    let ids = o.picked[rows].to_vec();
    let radix: Vec<Radix> = ids.iter().map(|&i| o.rx(i)).collect();
    let plot = (w - dw::label_w(w)).max(1.0) as u32;
    let v = match o.wave.view(&ids, &radix, o.win, plot, o.cursor) {
        Ok(v) => v,
        Err(e) => {
            g.note = Some(e);
            return None;
        }
    };
    let sel = o.sel.and_then(|s| ids.iter().position(|&i| i == s));
    let dv = dw::WaveView { sel, ..to_draw(v) };
    let prims = dv.prims(w, &chip_theme::WAVE, &EstMeasurer);
    o.shown = Some((dv, w, h));
    drop(g);
    png(w, h, dpr, &prims)
}

fn states(m: &Machine, t: u64) -> bench::States {
    let now = m.at(t);
    bench::States {
        fsm: df::Fsm {
            states: (m.states.iter())
                .map(|s| df::State {
                    name: s.name.clone(),
                    note: s.note.clone(),
                })
                .collect(),
            edges: (m.edges.iter())
                .map(|e| df::Edge {
                    from: e.0,
                    to: e.1,
                    when: e.2.clone(),
                })
                .collect(),
        },
        now: now.state,
        edge: now.edge,
        seen: now.seen,
    }
}

/// 圖元 → 晶片頁底色的 PNG
pub(crate) fn png(w: f64, h: f64, dpr: f64, prims: &[Prim]) -> Option<Vec<u8>> {
    png_on(w, h, dpr, chip_theme::COLORS.bg, prims)
}

/// 圖元 → 底色 `bg` 的 PNG
pub(crate) fn png_on(w: f64, h: f64, dpr: f64, bg: u32, prims: &[Prim]) -> Option<Vec<u8>> {
    layers_on(w, h, dpr, bg, &[((0.0, 0.0), prims)])
}

/// 同上，好幾塊疊在一起：(左上角, 圖元)
fn png_layers(w: f64, h: f64, dpr: f64, at: &[((f64, f64), &[Prim])]) -> Option<Vec<u8>> {
    layers_on(w, h, dpr, chip_theme::COLORS.bg, at)
}

fn layers_on(w: f64, h: f64, dpr: f64, bg: u32, at: &[((f64, f64), &[Prim])]) -> Option<Vec<u8>> {
    let bg = format!("#{bg:06x}");
    let s = svg(
        w,
        h,
        1.0,
        &bg,
        &(at.iter())
            .map(|&(origin, prims)| Layer {
                origin,
                clip: (0.0, 0.0, w, h),
                prims,
            })
            .collect::<Vec<_>>(),
    );
    let (pw, ph) = ((w * dpr).round() as u32, (h * dpr).round() as u32);
    std::panic::catch_unwind(|| crate::lesson::raster(&s, pw, ph))
        .ok()
        .flatten()
}

/// 會亮的板子畫成 w 寬（CSS 像素）的 PNG，多高照零件排幾排；有狀態圖、高過 `max_h`（0 不限）就整張縮小
/// （[`bench::Bench::fit`]，圖還是 w 寬）。照游標那一刻的值亮，沒放游標是檔頭
pub fn board_png(w: f64, dpr: f64, max_h: f64) -> Option<Vec<u8>> {
    if !(w >= 1.0 && dpr > 0.0) {
        return None;
    }
    let mut g = lock(&STATE);
    let Chip { doc, play, .. } = &mut *g;
    let Some(d) = doc else { return None };
    let on = play.as_ref().and_then(|x| x.on(&d.path));
    let Body::Wave(o) = &mut d.body else {
        return None;
    };
    if o.slots.is_empty() && o.machine.is_none() {
        return None;
    }
    let t = o.now();
    let lit = match cb::values(&mut o.wave, &o.slots, t) {
        Ok(l) => l,
        Err(e) => {
            g.note = Some(e);
            return None;
        }
    };
    let kind = |k| match k {
        cb::Kind::Led => db::Kind::Led,
        cb::Kind::Leds => db::Kind::Leds,
        cb::Kind::Switch => db::Kind::Switch,
        cb::Kind::SevenSeg => db::Kind::SevenSeg,
        cb::Kind::Traffic => db::Kind::Traffic,
        cb::Kind::Screen {
            width,
            height,
            cols,
            rows,
        } => db::Kind::Screen {
            width,
            height,
            cols,
            rows,
        },
    };
    let mut parts: Vec<_> = (o.slots.iter().zip(lit))
        .map(|(s, bits)| db::Part {
            kind: kind(s.kind),
            name: s.name.clone(),
            bits,
        })
        .collect();
    if let Some(p) = on {
        play::switches(p, o, t, &mut parts);
    }
    let b = bench::Bench {
        board: db::Board { parts },
        states: o.machine.as_ref().map(|m| states(m, t)),
    };
    let (w, k) = b.fit(w, max_h, &EstMeasurer);
    let h = b.height(w, &EstMeasurer);
    let layers = b.layers(w, &chip_theme::WAVE, &EstMeasurer);
    o.board = Some((b, w, k));
    drop(g);
    let layers: Vec<_> = (layers.iter()).map(|(at, p)| (*at, p.as_slice())).collect();
    png_layers(w, h, dpr * k, &layers)
}

/// 操作（不連網，讀檔的只有載入新勾的訊號）：
/// - `zoom` a=手指中間的 x、b=倍數（>1 拉近）
/// - `pan` a=往右拖幾像素
/// - `full` 整個檔
/// - `tap` a=x、b=y：點名字欄選那列，點波形放游標
/// - `scroll` a=捲幾列（正的往下）
/// - `toggle` a=訊號 id：勾或取消
/// - `edge` a=1 往後、0 往前：游標跳到選的那條（沒選就全部看得到的）下一個變化
/// - `board-edge` a=1 往後、0 往前：游標跳到板子上下一個有變化的地方
/// - `board-play` a=1 是剛按播放：往後一步，已經在最後就從頭；沒有下一步時回的多一個 `stop`
/// - `board-first` 游標回到檔頭
/// - `board-tap` a=x、b=y：點零件，那幾條加進波形、選起來
/// - 自己撥開關（在撥的時候，`board-edge` 一拍一拍走、`board-tap` 點到輸入就撥過去）：`play-on` 開始撥（第一次先跑
///   一次）、`play-off` 回原來的波形、`play-run` 跑一次、`play-more` 多跑幾拍、`play-stop` 不等了、`play-clear` 全部清掉、
///   `play-remove` a=拿掉第幾次；回的 `play.busy` 是 true 就接著叫 chipPlay
/// - 動手題：`lab-go` a=第幾題、`lab-peek` 先看波形、`lab-off` 回一般的波形、`lab-look` 停到那一刻（答完了的）
/// - 自己寫（#1194）：`write-on`、`write-off`、`write-send` 送出（回的 `write.busy` 是 true 就接著叫 chipWrite）、
///   `write-stop` 不等了、`write-reset` 放回起頭；框裡的字用 chipWriteCode 給
/// - `close` 關掉檔
pub fn act(what: &str, a: f64, b: f64) -> Value {
    let mut g = lock(&STATE);
    // 改數值、動手題跟自己寫搶同一塊：開了那邊就收起這邊
    if what == "sweep-on" || what.starts_with("lab-") && what != "lab-off" {
        if let Some(p) = &mut g.write {
            p.off();
        }
    }
    if what == "close" || what.starts_with("lab-") {
        journey::drill_do(if what == "close" { "lab-off" } else { what }, a);
    }
    if what == "close" {
        // 還在下載別步的也不要了：回清單後不會又被拉回去
        ROUND.fetch_add(1, Ordering::SeqCst);
        g.doc = None;
        g.sch = None;
        return view_of(&mut g);
    }
    if what == "lab-off" {
        if let Some(p) = &mut g.sweep {
            p.off();
        }
    } else if what.starts_with("lab-") {
        sweep::lab(&mut g, what == "lab-go");
    }
    if what.starts_with("sweep-") {
        sweep::act(&mut g, what, a, b);
        return view_of(&mut g);
    }
    if what.starts_with("play-") {
        play::act(&mut g, what, a);
        return view_of(&mut g);
    }
    if what.starts_with("write-") {
        write::act(&mut g, what);
        return view_of(&mut g);
    }
    let Chip { doc, play, .. } = &mut *g;
    let on =
        (doc.as_ref()).is_some_and(|d| (play.as_ref()).is_some_and(|x| x.on(&d.path).is_some()));
    let play = play.as_mut().filter(|_| on).map(|x| &mut x.p);
    if let Some(Body::Sch(s)) = doc.as_mut().map(|d| &mut d.body) {
        let walked = s.walk(what, a);
        let list = (what == "sch-points").then(|| s.points());
        match walked {
            None => s.act(what, a, b),
            Some(Ok(())) => {}
            Some(Err(why)) => g.note = Some(why),
        }
        let mut v = view_of(&mut g);
        if let Some(l) = list {
            v["list"] = l;
        }
        return v;
    }
    let Some(Body::Wave(o)) = doc.as_mut().map(|d| &mut d.body) else {
        return view_of(&mut g);
    };
    let (mut note, mut stop) = (None, false);
    match what {
        "zoom" if b.is_finite() && b > 0.0 => {
            let at = time_at(o, a).unwrap_or((o.win.0 + o.win.1) / 2);
            // core 的倍數是窗變幾倍寬；手指張開（b>1）是拉近，窗要變窄
            o.win = cw::zoom(o.win, at, 1.0 / b, o.range);
        }
        "pan" if a.is_finite() => {
            let pw = o.plot_w();
            o.win = cw::pan(o.win, a, pw, o.range);
        }
        "full" => o.win = cw::full_window(o.range),
        "tap" => {
            if a < o.label_w() {
                let row = o.shown.as_ref().and_then(|s| s.0.row_at(b));
                let id = row.and_then(|r| o.picked.get(o.top + r).copied());
                o.sel = if id == o.sel { None } else { id };
            } else if b >= dw::AXIS_H {
                o.cursor = time_at(o, a);
            }
        }
        "radix" => {
            let ids = o.aim();
            let next = ids.first().map_or(Radix::Hex, |&i| o.rx(i)).next();
            o.radix.extend(ids.into_iter().map(|i| (i, next)));
        }
        "scroll" if a.is_finite() => {
            let n = o.picked.len();
            let to = (o.top as f64 + a.round()).max(0.0) as usize;
            o.top = to.min(n.saturating_sub(1));
        }
        "toggle" => {
            let id = a as SigId;
            if o.tree.iter().any(|m| m.signals.iter().any(|s| s.id == id)) {
                match o.picked.iter().position(|&p| p == id) {
                    Some(i) => {
                        o.picked.remove(i);
                        if o.sel == Some(id) {
                            o.sel = None;
                        }
                    }
                    None => o.picked.push(id),
                }
            }
        }
        "board-edge" if on => {
            let from = o.now();
            let to = play.and_then(|p| p.turn_beat(from, a > 0.5, o.range.1));
            if let Some(t) = to {
                o.cursor = Some(t);
                o.win = cw::show(o.win, t, o.range);
            } else if a > 0.5 {
                note = Some("到最後一拍了；按「多跑幾拍」再往後看".to_string());
            }
        }
        "board-edge" | "board-play" => {
            let from = o.now();
            let ids = cb::ids(&o.slots, o.machine.as_ref());
            let got = if what == "board-play" {
                cb::play(&mut o.wave, &ids, from, o.range)
            } else {
                o.wave.edge(&ids, from, a > 0.5)
            };
            let to = match got {
                Ok(None) if what == "board-play" && a > 0.5 => Some(o.start),
                Ok(None) if what == "board-play" => None,
                Ok(None) => {
                    note = Some("那個方向沒有變化了".to_string());
                    None
                }
                Ok(t) => t,
                Err(e) => {
                    note = Some(e);
                    None
                }
            };
            stop = to.is_none();
            if let Some(t) = to {
                o.cursor = Some(t);
                o.win = cw::show(o.win, t, o.range);
            }
        }
        "lab-look" | "lab-go" => {
            if let Some(look) = journey::drill_look() {
                let (t, sigs) = look.at(&o.tree, o.range);
                o.cursor = Some(t);
                o.win = cw::show(o.win, t, o.range);
                sigs.into_iter().for_each(|id| o.show(id));
            }
        }
        "board-first" => {
            o.cursor = Some(o.start);
            o.win = cw::show(o.win, o.start, o.range);
        }
        "board-tap" => {
            let hit = (o.board.as_ref()).and_then(|(d, w, k)| d.hit(*w, a / k, b / k));
            // 點狀態：跳到下一次走進去的那一刻
            if let (Some(bench::Hit::State(i)), Some(m)) = (hit, &o.machine) {
                match m.enter(i, o.now()) {
                    Some(t) => {
                        o.cursor = Some(t);
                        o.win = cw::show(o.win, t, o.range);
                    }
                    None => note = Some(format!("這段波形沒走進「{}」", m.states[i].name)),
                }
            }
            let hit = match hit {
                Some(bench::Hit::Part(i, bit)) => Some((i, bit)),
                _ => None,
            };
            let input = hit.and_then(|(i, bit)| Some((o.slots.get(i)?, bit?)));
            if let (Some(p), Some((s, bit))) = (play, input) {
                if let Some(i) = p.input(&o.tree, s) {
                    p.flip(i, bit as u32, o.now());
                }
            }
            let sigs = hit
                .and_then(|(i, _)| o.slots.get(i))
                .map(|s| s.sigs.clone());
            // 倒著來：最後選起的是第一條
            for id in sigs.into_iter().flatten().rev() {
                o.show(id);
            }
        }
        "edge" => {
            let ids = match o.sel {
                Some(s) => vec![s],
                None => o.picked.clone(),
            };
            let from = o.cursor.unwrap_or(o.win.0);
            match o.wave.edge(&ids, from, a > 0.5) {
                Ok(Some(t)) => {
                    o.cursor = Some(t);
                    o.win = cw::show(o.win, t, o.range);
                }
                Ok(None) => note = Some("那個方向沒有變化了".to_string()),
                Err(e) => note = Some(e),
            }
        }
        _ => {}
    }
    if note.is_some() {
        g.note = note;
    }
    let mut v = view_of(&mut g);
    if stop {
        v["stop"] = true.into();
    }
    v
}

/// 畫面上 x（CSS 像素）是哪個時間：照上次畫的那張換算
fn time_at(o: &Opened, x: f64) -> Option<u64> {
    let (v, w, _) = o.shown.as_ref()?;
    // 上次畫完後窗動過（連續捏合）：照現在的窗換算，不用舊的
    let v = dw::WaveView {
        t0: o.win.0,
        t1: o.win.1,
        ..v.clone()
    };
    v.time_at(*w, x)
}

/// core 的結果換成 nook-draw 的型別（欄位一樣；跟電腦版 chip.rs 的 to_draw 同一段）
fn to_draw(v: cw::WaveView) -> dw::WaveView {
    let val = |v: cw::Val| match v {
        cw::Val::Bit(b) => dw::Val::Bit(b),
        cw::Val::X => dw::Val::X,
        cw::Val::Z => dw::Val::Z,
        cw::Val::Bus(s) => dw::Val::Bus(s),
        cw::Val::Text(s) => dw::Val::Text(s),
        cw::Val::Dense => dw::Val::Dense,
    };
    dw::WaveView {
        t0: v.t0,
        t1: v.t1,
        unit: v.unit,
        cursor: v.cursor,
        cursor2: None,
        sel: None,
        marks: Vec::new(),
        rows: (v.rows.into_iter())
            .map(|r| dw::Row {
                name: r.name,
                width: r.width,
                value: r.value,
                segs: (r.segs.into_iter())
                    .map(|s| dw::Seg {
                        t0: s.t0,
                        t1: s.t1,
                        v: val(s.v),
                    })
                    .collect(),
            })
            .collect(),
    }
}

// ---- JNI ----

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipMine<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(mine())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipAgain<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: JString<'l>,
) -> jstring {
    call(env, |env| {
        let id: String = env.get_string(&id)?.into();
        Ok(text(again(&id)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipExamples<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(examples())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipExFind<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    q: JString<'l>,
    source: JString<'l>,
    wave: jboolean,
) -> jstring {
    call(env, |env| {
        let (q, s) = (string(env, &q)?, string(env, &source)?);
        Ok(text(find(&q, &s, wave != 0)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipExLevel<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    lv: JString<'l>,
) -> jstring {
    call(env, |env| {
        let l = string(env, &lv)?;
        Ok(text(level(&l)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipLeafOn<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    key: JString<'l>,
) {
    crate::guard(&mut env, (), |env| {
        leaf_on(&string(env, &key)?);
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipLeaf<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    key: JString<'l>,
) -> jstring {
    call(env, |env| {
        let k = string(env, &key)?;
        Ok(text(leaf(&k)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipExTrack<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    key: JString<'l>,
) -> jstring {
    call(env, |env| {
        let k = string(env, &key)?;
        Ok(text(track(&k)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipExMore<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    lv: JString<'l>,
) -> jstring {
    call(env, |env| {
        let l = string(env, &lv)?;
        Ok(text(more(&l)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipExPage<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    lv: JString<'l>,
) -> jstring {
    call(env, |env| {
        let l = string(env, &lv)?;
        Ok(text(page(&l)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipOpenAt<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    design: JString<'l>,
    file: JString<'l>,
    time: JString<'l>,
    sig: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (d, f) = (string(env, &design)?, string(env, &file)?);
        let at = cw::Point {
            time: opt_string(env, &time)?,
            sig: opt_string(env, &sig)?,
        };
        Ok(text(open_at(&d, &f, &at)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipOpen<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: JString<'l>,
    file: jint,
) -> jstring {
    call(env, |env| {
        let id = string(env, &id)?;
        Ok(text(open_example(&id, i64::from(file))))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipLabs<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: JString<'l>,
    lab: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (id, lab) = (string(env, &id)?, opt_string(env, &lab)?);
        Ok(text(open_labs(&id, lab.as_deref())))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipView<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(view())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    a: jdouble,
    b: jdouble,
) -> jstring {
    call(env, |env| {
        let what = string(env, &what)?;
        Ok(text(act(&what, a, b)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipPlay<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(play::step())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipWrite<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(write::step())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipWriteCode<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    code: JString<'l>,
) -> jstring {
    call(env, |env| {
        let code = string(env, &code)?;
        Ok(text(write::code(&code)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipWriteWave<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(write::wave())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipBoard<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    w: jdouble,
    dpr: jdouble,
    max_h: jdouble,
) -> jbyteArray {
    guard(
        &mut env,
        std::ptr::null_mut(),
        |env| match std::panic::catch_unwind(|| board_png(w, dpr, max_h))
            .ok()
            .flatten()
        {
            Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
            None => Ok(std::ptr::null_mut()),
        },
    )
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipSweep<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    w: jdouble,
    h: jdouble,
    dpr: jdouble,
) -> jbyteArray {
    guard(
        &mut env,
        std::ptr::null_mut(),
        |env| match std::panic::catch_unwind(|| sweep::png(w, h, dpr))
            .ok()
            .flatten()
        {
            Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
            None => Ok(std::ptr::null_mut()),
        },
    )
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipCircuit<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    w: jdouble,
    h: jdouble,
    dpr: jdouble,
) -> jbyteArray {
    guard(
        &mut env,
        std::ptr::null_mut(),
        |env| match std::panic::catch_unwind(|| sweep::circuit_png(w, h, dpr))
            .ok()
            .flatten()
        {
            Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
            None => Ok(std::ptr::null_mut()),
        },
    )
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipCircuitFrame<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    dt: jdouble,
    seek: jdouble,
    w: jdouble,
    h: jdouble,
) -> jstring {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let v =
            std::panic::catch_unwind(|| sweep::circuit_frame(dt, seek, w, h)).unwrap_or_default();
        Ok(env.new_string(v.to_string())?.into_raw())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipSch<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    w: jdouble,
    h: jdouble,
    dpr: jdouble,
) -> jbyteArray {
    guard(
        &mut env,
        std::ptr::null_mut(),
        |env| match std::panic::catch_unwind(|| sch::sch_png(w, h, dpr))
            .ok()
            .flatten()
        {
            Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
            None => Ok(std::ptr::null_mut()),
        },
    )
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipWave<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    w: jdouble,
    h: jdouble,
    dpr: jdouble,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        // 壞的波形讓畫的時候 panic：當成畫不出來，不要丟到 Kotlin 的背景執行緒
        match std::panic::catch_unwind(|| wave_png(w, h, dpr))
            .ok()
            .flatten()
        {
            Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
            None => Ok(std::ptr::null_mut()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 按返回_還在下載的那次作廢() {
        let _g = crate::test_global();
        forget();
        let round = ROUND.load(Ordering::SeqCst);
        assert_eq!(act("close", 0., 0.)["kind"], "none");
        assert_ne!(ROUND.load(Ordering::SeqCst), round);
        // 作廢的那次失敗不跳「打不開」；登入過期照說；沒作廢的照樣說
        assert_eq!(unless_stale(round, fail("斷線"))["stale"], true);
        let login = api_err(nook_core::api::ApiError::Unauthorized);
        assert_eq!(unless_stale(round, login)["login"], true);
        let now = ROUND.load(Ordering::SeqCst);
        assert_eq!(unless_stale(now, fail("斷線"))["error"], "斷線");
    }

    #[test]
    fn 給natasha看開著的檔() {
        let _g = crate::test_global();
        forget();
        assert_eq!(seen(None, None), None);
        {
            let mut g = lock(&STATE);
            g.full = vec![Example {
                id: "counter".into(),
                title: "計數器".into(),
                design: Some("counter".into()),
                ..Default::default()
            }];
            g.doc = Some(Doc {
                ex: Some("counter".into()),
                path: "/x/eda/1/counter.v".into(),
                body: Body::Src(colored("module counter;\nendmodule")),
            });
        }
        let s = seen(Some(0..1), None).unwrap();
        assert_eq!((s.line, s.selection), (None, None));
        assert_eq!((&*s.design, &*s.file), ("counter", "counter.v"));
        // 內容跟著送，寫明畫面上看到哪
        assert_eq!(
            s.text.as_deref(),
            Some("共 2 行，畫面上看到第 1–1 行\n1: module counter;\n2: endmodule\n")
        );
        // 沒登記設計的範例：用標題
        lock(&STATE).full[0].design = None;
        assert_eq!(seen(None, None).unwrap().design, "計數器");
        // 選了字：「1  module counter;\n2  endmodule」裡的 counter
        let s = seen(None, Some(10..17)).unwrap();
        assert_eq!((s.line, s.selection.as_deref()), (Some(1), Some("counter")));
        forget();
    }

    const LAMP: &str = "$timescale 1ns $end
$scope module tb $end
$var reg 1 ! clk $end
$var reg 1 a go $end
$var wire 2 b out [1:0] $end
$scope module u $end
$var wire 1 a go $end
$var reg 2 c out [1:0] $end
$upscope $end
$upscope $end
$enddefinitions $end
#0
0!
0a
b0 b
b0 c
#5
1!
#10
0!
1a
#20
b11 b
b11 c
#30
1!
";

    // mutation：播放不看有沒有放游標 → 第一步不是 10；停了不回 stop → 畫面一直按下一步
    #[test]
    fn 板子一步一步走_走完會停_點零件選那條() {
        let _g = crate::test_global();
        forget();
        let dir = std::env::temp_dir().join(format!("nook-board-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lamp_tb.vcd");
        std::fs::write(&path, LAMP).unwrap();
        let body = load(&path, None).unwrap();
        lock(&STATE).doc = Some(Doc {
            ex: None,
            path,
            body,
        });
        assert_eq!(view()["wave"]["board"], json!(["go", "out"]));
        let png = board_png(360., 2., 0.).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let at = |v: &Value| v["wave"]["cursor"].as_str().map(str::to_owned);
        // 時脈在 5 變過，板子上沒有它：第一步就到 10
        let v = act("board-play", 1., 0.);
        assert_eq!((at(&v).as_deref(), v.get("stop")), (Some("10 ns"), None));
        assert_eq!(at(&act("board-play", 0., 0.)).as_deref(), Some("20 ns"));
        let v = act("board-play", 0., 0.);
        assert_eq!(
            (at(&v).as_deref(), &v["stop"]),
            (Some("20 ns"), &json!(true))
        );
        // 停在最後再按播放：從頭來
        assert_eq!(at(&act("board-play", 1., 0.)).as_deref(), Some("0 ns"));
        // 點開關：沒勾的加進波形，選起那條
        let (go, x, y) = {
            let mut g = lock(&STATE);
            let Some(Body::Wave(o)) = g.doc.as_mut().map(|d| &mut d.body) else {
                panic!("不是波形");
            };
            o.picked.clear();
            let (b, w, _) = o.board.as_ref().unwrap();
            let hit = (0..90).find_map(|y| {
                (0..360)
                    .find(|&x| {
                        b.hit(*w, x.into(), y.into())
                            .is_some_and(|h| matches!(h, bench::Hit::Part(0, _)))
                    })
                    .map(|x| (x, y))
            });
            let (x, y) = hit.unwrap();
            (o.slots[0].sigs[0], x, y)
        };
        act("board-tap", x.into(), y.into());
        if let Some(Body::Wave(o)) = lock(&STATE).doc.as_ref().map(|d| &d.body) {
            assert_eq!((o.sel, &o.picked), (Some(go), &vec![go]));
        }
        forget();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // mutation：wave_png 照舊寫 16 進位 → 畫出來是 FFFE1；seen 沒帶進位 → Natasha 讀到的不是 -31
    #[test]
    fn 換進位_負的看得出來_選了就只換那條_她讀到的一樣() {
        let _g = crate::test_global();
        forget();
        let dir = std::env::temp_dir().join(format!("nook-jni-radix-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sum_tb.vcd");
        let vcd = "$timescale 1ns $end\n$scope module tb $end\n$var wire 20 a sum $end\n\
                   $var wire 8 b x $end\n$upscope $end\n$enddefinitions $end\n\
                   #0\nb11111111111111100001 a\nb11111111 b\n#20\nb0 b\n";
        std::fs::write(&path, vcd).unwrap();
        let ex: Example = serde_json::from_value(json!({"id": "sum", "title": "累加"})).unwrap();
        let body = load(&path, None).unwrap();
        {
            let mut g = lock(&STATE);
            g.full = vec![ex];
            g.doc = Some(Doc {
                ex: Some("sum".into()),
                path,
                body,
            });
        }
        let drawn = || {
            wave_png(400., 300., 1.).unwrap();
            let g = lock(&STATE);
            let Some(Body::Wave(o)) = g.doc.as_ref().map(|d| &d.body) else {
                panic!("不是波形");
            };
            format!("{:?}", o.shown.as_ref().unwrap().0)
        };
        assert_eq!(view()["wave"]["radix"], "16 進位");
        assert!(drawn().contains("FFFE1"));
        act("radix", 0., 0.);
        assert_eq!(act("radix", 0., 0.)["wave"]["radix"], "有號 10 進位");
        let all = drawn();
        assert!(all.contains("-31") && !all.contains("FF"), "{all}");
        assert!(seen(None, None).unwrap().text.unwrap().contains("-31"));
        // 選起第二條：只換它
        if let Some(Body::Wave(o)) = lock(&STATE).doc.as_mut().map(|d| &mut d.body) {
            o.sel = Some(o.picked[1]);
        }
        assert_eq!(act("radix", 0., 0.)["wave"]["radix"], "2 進位");
        let one = drawn();
        assert!(one.contains("-31") && one.contains("11111111"), "{one}");
        forget();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // mutation：點狀態不動游標 → 還是 None；自己撥的波形不換訊號名 → state 是 null；doing 沒帶 → 那一行不見
    #[test]
    fn 狀態圖_點狀態跳過去_那一行跟著換_自己撥的也有() {
        let _g = crate::test_global();
        forget();
        let dir = std::env::temp_dir().join(format!("nook-fsm-jni-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ex: Example = serde_json::from_value(json!({
            "id": "lamp", "title": "燈", "files": [{"name": "lamp_tb.vcd"}],
            "fsm": {"wave": "lamp_tb.vcd", "sig": "tb.u.go",
                "states": [{"v": 0, "name": "關"}, {"v": 1, "name": "開", "note": "燈亮"}],
                "edges": [{"from": 0, "to": 1, "when": "撥上去"}]},
            "play": {"design": "lamp", "step": 5, "inputs": [{"sig": "tb.go", "name": "go", "width": 1, "init": 0}]}
        }))
        .unwrap();
        lock(&STATE).full = vec![ex.clone()];
        for name in ["lamp_tb.vcd", "wave.vcd"] {
            let path = dir.join(name);
            std::fs::write(&path, LAMP).unwrap();
            let body = load(&path, Some(&ex)).unwrap();
            lock(&STATE).doc = Some(Doc {
                ex: Some("lamp".into()),
                path,
                body,
            });
            let v = view();
            assert_eq!(v["wave"]["state"], "現在在「關」；接著去「開」：撥上去");
            assert!(v["wave"]["board"]
                .as_array()
                .unwrap()
                .contains(&json!("狀態圖")));
            assert_eq!(&board_png(360., 1., 40.).unwrap()[1..4], b"PNG");
            let (x, y) = {
                let g = lock(&STATE);
                let Some(Body::Wave(o)) = g.doc.as_ref().map(|d| &d.body) else {
                    panic!("不是波形");
                };
                // 限高 40 會整張縮小：點的是畫面上的座標
                let (b, w, k) = o.board.as_ref().unwrap();
                assert!(*k < 1.0, "{k}");
                (0..500)
                    .flat_map(|y| (0..360).map(move |x| (f64::from(x), f64::from(y))))
                    .find(|&(x, y)| b.hit(*w, x / k, y / k) == Some(bench::Hit::State(1)))
                    .unwrap()
            };
            let v = act("board-tap", x, y);
            assert_eq!(v["wave"]["cursor"], "10 ns");
            assert!(v["wave"]["state"]
                .as_str()
                .unwrap()
                .starts_with("現在在「開」（燈亮），剛從「關」過來：撥上去"));
            let (_, say) = doing().unwrap();
            assert!(say.iter().any(|s| s.starts_with("狀態圖：現在在「開」")));
        }
        forget();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // mutation：撥到輸出、燈也當開關 → 多一筆；換了波形不照原本的時間 → 游標不見；在看原始碼還換 → kind 變 wave
    #[test]
    fn 自己撥開關_先跑一次_撥了再跑_停在同一拍() {
        use nook_core::play::Got;
        let _g = crate::test_global();
        forget();
        let dir = std::env::temp_dir().join(format!("nook-play-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, new) = (dir.join("lamp_tb.vcd"), dir.join("wave.vcd"));
        std::fs::write(&path, LAMP).unwrap();
        std::fs::write(&new, LAMP).unwrap();
        let ex: Example = serde_json::from_value(json!({
            "id": "lamp", "title": "燈", "files": [{"name": "lamp_tb.vcd"}],
            "board": {"wave": "lamp_tb.vcd", "parts": [
                {"kind": "switch", "sig": "tb.go", "name": "開關"}, {"kind": "led", "sig": "tb.out", "name": "燈"}]},
            "play": {"design": "lamp", "step": 5, "inputs": [{"sig": "tb.go", "name": "開關 go", "width": 1, "init": 0}]}
        }))
        .unwrap();
        let body = load(&path, Some(&ex)).unwrap();
        {
            let mut g = lock(&STATE);
            g.full = vec![ex];
            g.doc = Some(Doc {
                ex: Some("lamp".into()),
                path: path.clone(),
                body,
            });
        }
        assert_eq!(view()["play"]["on"], false);
        let v = act("play-on", 0., 0.);
        assert_eq!(
            (&v["play"]["on"], &v["play"]["busy"]),
            (&json!(false), &json!(true))
        );
        let done = |p: &Path| {
            let mut g = lock(&STATE);
            let x = g.play.as_mut().unwrap();
            let was = x.p.wave().map(Path::to_owned);
            let (want, _) = x.p.ask().unwrap();
            assert!(x.p.got(&want, Ok(Got::Wave(p.to_owned()))));
            play::arrived(&mut g, was);
        };
        // 第一次跑的時候去看原始碼了：跑完不拉回來，回波形再按「自己撥」就看得到
        let wave = {
            let mut g = lock(&STATE);
            let d = g.doc.as_mut().unwrap();
            let src = Body::Src(colored("module lamp;"));
            let wave = (d.path.clone(), std::mem::replace(&mut d.body, src));
            d.path = dir.join("lamp.v");
            wave
        };
        done(&new);
        assert_eq!(view()["file"], "lamp.v");
        {
            let mut g = lock(&STATE);
            let d = g.doc.as_mut().unwrap();
            (d.path, d.body) = wave;
        }
        let v = act("play-on", 0., 0.);
        assert_eq!(
            (&v["play"]["on"], &v["file"]),
            (&json!(true), &json!("lamp_tb.vcd"))
        );
        assert_eq!(v["title"], "自己撥：燈");
        assert_eq!(act("board-edge", 1., 0.)["play"]["beat"], "第 1 拍（5 ns）");

        // 點開關那格撥過去；點燈不算
        board_png(360., 1., 0.).unwrap();
        let spot = |part: usize| {
            let g = lock(&STATE);
            let Some(Body::Wave(o)) = g.doc.as_ref().map(|d| &d.body) else {
                panic!("不是波形");
            };
            let (b, w, _) = o.board.as_ref().unwrap();
            (0..120)
                .flat_map(|y| (0..360).map(move |x| (f64::from(x), f64::from(y))))
                .find(|&(x, y)| {
                    b.hit(*w, x, y)
                        .is_some_and(|h| matches!(h, bench::Hit::Part(p, Some(_)) if p == part))
                })
                .unwrap()
        };
        let (x, y) = spot(1);
        assert_eq!(act("board-tap", x, y)["play"]["pokes"], json!([]));
        let (x, y) = spot(0);
        let v = act("board-tap", x, y);
        assert_eq!(v["play"]["pokes"], json!(["第 1 拍 開關 go 撥成 1"]));
        assert_eq!(v["play"]["tone"], "stale");

        act("play-run", 0., 0.);
        done(&new);
        let v = view();
        assert_eq!(
            (&v["play"]["tone"], &v["wave"]["cursor"]),
            (&json!("calm"), &json!("5 ns"))
        );

        // 回原來的；再按一次接著撥，不重跑
        let v = act("play-off", 0., 0.);
        assert_eq!(
            (&v["play"]["on"], &v["title"]),
            (&json!(false), &json!("燈"))
        );
        let v = act("play-on", 0., 0.);
        assert_eq!(
            (&v["play"]["on"], &v["play"]["busy"]),
            (&json!(true), &json!(false))
        );

        // 跑的時候回原來的：跑完不拉回來，要看再按
        act("play-more", 0., 0.);
        act("play-off", 0., 0.);
        done(&new);
        assert_eq!(view()["play"]["on"], false);
        let v = act("play-on", 0., 0.);
        assert_eq!(
            (&v["play"]["on"], &v["play"]["busy"]),
            (&json!(true), &json!(false))
        );

        // 跑的時候去看原始碼：不拉回來
        act("play-more", 0., 0.);
        lock(&STATE).doc = Some(Doc {
            ex: Some("lamp".into()),
            path: dir.join("lamp.v"),
            body: Body::Src(colored("module lamp;")),
        });
        done(&new);
        assert_eq!(view()["kind"], "src");
        forget();
        assert!(lock(&STATE).play.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // mutation：沒答完就給那一刻 → 答案先被看到；關掉檔題目還開著 → 開別的波形也冒出題目
    #[test]
    fn 動手題_先蓋著_答完停在那一刻_換別的檔就沒有() {
        let _g = crate::test_global();
        forget();
        journey::forget();
        let dir = std::env::temp_dir().join(format!("nook-labs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lamp_tb.vcd");
        std::fs::write(&path, LAMP).unwrap();
        let ex: Example = serde_json::from_value(json!({
            "id": "lamp", "title": "燈", "files": [{"name": "lamp.v"}, {"name": "lamp_tb.vcd"}],
            "labs": [
                {"id": "on", "kind": "predict", "wave": "lamp_tb.vcd", "q": "會亮嗎？", "options": ["會", "不會"],
                 "look": {"t": 20, "sigs": ["tb.out"]}, "wiki": "a/燈"},
                {"id": "fix", "kind": "debug", "wave": "lamp_tb.vcd", "q": "哪一行？", "code": "a\nb", "options": ["1", "2"]}
            ]
        }))
        .unwrap();
        let body = load(&path, None).unwrap();
        *lock(&STATE) = Chip {
            browse: None,
            full: vec![ex],
            doc: Some(Doc {
                ex: Some("lamp".into()),
                path,
                body,
            }),
            note: None,
            sch: None,
            play: None,
            sweep: None,
            write: None,
            leaf: None,
            own: None,
        };
        let v = view();
        assert_eq!((&v["labs"], &v["drill"]), (&json!(true), &Value::Null));

        let d = &open_labs("lamp", None)["drill"];
        assert_eq!(
            (&d["covered"], &d["settled"]),
            (&json!(true), &json!(false))
        );
        assert_eq!(d["wiki"], json!({"slug": "a/燈", "title": "燈"}));
        assert_eq!(d["next"], json!({"at": 1, "lab": "fix", "here": true}));
        assert!(d["prev"].is_null() && d["ask"].is_null());
        assert!(act("lab-look", 0., 0.)["wave"]["cursor"].is_null());
        assert_eq!(act("lab-peek", 0., 0.)["drill"]["covered"], false);

        journey::tests::judged("on", 0, true);
        let v = act("lab-look", 0., 0.);
        assert_eq!(v["wave"]["cursor"], "20 ns");
        assert_eq!(v["drill"]["lab"]["options"][0]["mark"], true);
        assert!(v["drill"]["ask"].as_str().unwrap().contains("我答「會」"));
        let (what, say) = doing().unwrap();
        assert_eq!(what, Doing::Told);
        assert!(say.iter().any(|l| l.starts_with("他答「會」")));

        let d = &act("lab-go", 1., 0.)["drill"];
        assert_eq!(
            (&d["lab"]["code"], &d["covered"]),
            (&json!("a\nb"), &json!(false))
        );
        assert!(act("lab-off", 0., 0.)["drill"].is_null());
        assert_eq!(doing(), Some((Doing::Look, vec![])));
        assert_eq!(
            open_labs("lamp", None)["drill"]["place"],
            "第 2／2 題",
            "從上次那題接"
        );
        // 今天再考：開到期的那題，之前的答案清掉
        let mut b = ExBrowse::default();
        let labs = json!({"total": 2, "right": 1, "again": ["on"]});
        b.got_labs(serde_json::from_value(json!({ "lamp": labs })).unwrap());
        lock(&STATE).browse = Some(b);
        let d = &again("lamp")["drill"];
        assert_eq!(
            (&d["place"], &d["settled"], &d["covered"]),
            (&json!("第 1／2 題"), &json!(false), &json!(true))
        );
        act("close", 0., 0.);
        assert!(journey::drill_view("lamp", "lamp_tb.vcd").is_null());
        forget();
        journey::forget();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 選的字換回第幾行_行號不算() {
        // 10 行：行號補成 2 位，每行前面 4 個字
        let mut l = vec!["a😀b".to_string(), String::new(), "  c;".into()];
        l.resize(10, "x".into());
        let pick = |a, b| picked(&l, a..b);
        // 「 1  a😀b\n 2  \n 3    c;\n 4  x…」：😀 佔兩個 UTF-16
        assert_eq!(pick(5, 7), Some((1, Some("😀".into()))));
        assert_eq!(pick(7, 22), Some((1, Some("b\n\n  c;".into()))));
        // 從換行、空行、下一行的行號選起：算到有字的那行
        assert_eq!(pick(8, 22), Some((3, Some("c;".into()))));
        // 只選到行號：知道是哪行，沒有字
        assert_eq!(pick(0, 2), Some((1, None)));
        assert_eq!(pick(500, 510), None);
    }

    #[test]
    fn 範例四步_手機缺波形叫人去電腦版() {
        let mut e = Example {
            files: vec![nook_core::eda::ExampleFile {
                name: "a.v".into(),
                ..Default::default()
            }],
            design: Some("a".into()),
            ..Default::default()
        };
        let v = steps_json(&e);
        // 沒有 SystemC 模型、也沒寫原因：那行不列
        assert_eq!(v[0]["key"], "rtl");
        assert_eq!(v[0]["file"], 0);
        assert_eq!(v[1]["file"], -1);
        assert_eq!(v[1]["why"], "在電腦版按跑模擬產生");
        assert_eq!(v[3]["why"], "這個範例還沒有");
        e.steps.insert(
            "wave".into(),
            eda::StepInfo {
                state: "skip".into(),
                reason: Some("不用模擬".into()),
                ..Default::default()
            },
        );
        e.steps.insert(
            "circuit".into(),
            eda::StepInfo {
                state: "ok".into(),
                run: Some("yosys".into()),
                ..Default::default()
            },
        );
        let v = steps_json(&e);
        assert_eq!(v[1]["why"], "不用模擬");
        assert_eq!(v[2]["file"], CIRCUIT); // 按了就去合成
    }

    // mutation：清單沒帶只看有波形的、個數、每個有沒有波形 → 紅
    #[test]
    fn 範例四步_類比電路只列電路圖() {
        let file = |n: &str| nook_core::eda::ExampleFile {
            name: n.into(),
            ..Default::default()
        };
        let mut e = Example {
            files: vec![file("a.sch")],
            ..Default::default()
        };
        let v = steps_json(&e);
        assert_eq!((v.len(), &v[0]["key"]), (1, &json!("circuit")));
        // 還有別的步驟的照舊都列（SystemC 沒有就不列），缺的寫原因
        e.files.push(file("a.v"));
        assert_eq!(steps_json(&e).len(), 4);
    }

    #[test]
    fn 範例清單_兩條路線才給得換() {
        let step = |id: &str, track| Example {
            id: id.into(),
            path: Some(eda::PathStep {
                no: 1,
                track,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut b = ExBrowse::default();
        let mut got = |path| {
            let page = eda::ExPage {
                path: Some(path),
                ..Default::default()
            };
            b.got_head(b.gen, page);
            list_json(&b, None)
        };
        let v = got(vec![step("a", eda::Track::Digital)]);
        assert_eq!(v["tracks"], json!([]));
        got(vec![
            step("b", eda::Track::Circuit),
            step("a", eda::Track::Digital),
        ]);
        let v = list_json(&b, None);
        assert_eq!(
            v["tracks"],
            json!([{"key":"digital","name":"數位"},{"key":"circuit","name":"電路"}])
        );
        assert_eq!(v["path"][0]["id"], "a");
        b.set_track(eda::Track::Circuit);
        let v = list_json(&b, None);
        assert_eq!(
            (&v["track"], &v["path"][0]["id"]),
            (&json!("circuit"), &json!("b"))
        );
    }

    #[test]
    fn 範例清單帶波形() {
        let mut x = Example {
            id: "a".into(),
            ..Default::default()
        };
        assert_eq!(item_json(&x)["wave"], false);
        x.steps.insert(
            "wave".into(),
            eda::StepInfo {
                state: "ok".into(),
                ..Default::default()
            },
        );
        assert_eq!(item_json(&x)["wave"], true);
        let mut b = ExBrowse::default();
        b.set_wave(true);
        b.waves = 4;
        let v = list_json(&b, None);
        assert_eq!(
            (v["wave"].clone(), v["waves"].clone()),
            (json!(true), json!(4))
        );
    }

    #[test]
    fn 檔名分種類() {
        assert_eq!(kind_of("a.VCD"), "wave");
        assert_eq!(kind_of("top.sv"), "src");
        assert_eq!(kind_of("adder.cpp"), "src");
        assert_eq!(kind_of("inv.gds"), "gds");
        assert_eq!(kind_of("inv.sym"), "sch");
        assert_eq!(kind_of("LICENSE"), "other");
        // 手機不畫的檔還沒下載也先開得了；要畫的不行
        assert!(matches!(
            load(Path::new("/x/inv.gds"), None),
            Ok(Body::Later(_))
        ));
        assert!(load(Path::new("/x/top.sv"), None).is_err());
    }

    #[test]
    fn 登出後晚到的清單不放回去() {
        let _g = crate::test_global();
        let login = LOGIN.load(Ordering::SeqCst);
        assert!(browsing(login, |_| ()).is_ok());
        forget();
        assert!(browsing(login, |_| ()).is_err());
        assert!(lock(&STATE).browse.is_none());
    }

    #[test]
    fn 原始碼上色_拼回去跟原文一樣() {
        let src = "module top; // 註解\n  assign y = 8'hff;\nendmodule";
        let lines = colored(src);
        let back: Vec<String> = lines
            .iter()
            .map(|l| l.iter().map(|(s, _)| s.as_str()).collect())
            .collect();
        assert_eq!(back.join("\n"), src);
        assert!(lines[0].iter().any(|(s, k)| s == "module" && *k == "kw"));
        assert!(lines[0].iter().any(|(_, k)| *k == "cmt"));
    }

    #[test]
    fn 開波形_畫圖_點和縮放() {
        let _g = crate::test_global(); // 登出、換帳號的測試會 chip::forget() 清掉開著的檔
        let dir = std::env::temp_dir().join(format!("nook-chip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.vcd");
        std::fs::write(
            &p,
            "$timescale 1ns $end\n$scope module top $end\n$var wire 1 ! clk $end\n\
             $var wire 4 \" cnt $end\n$upscope $end\n$enddefinitions $end\n\
             #0\n0!\nb0000 \"\n#5\n1!\n#10\n0!\nb0001 \"\n#15\n1!\n#20\n0!\nb0010 \"\n",
        )
        .unwrap();
        let body = load(&p, None).unwrap();
        {
            let mut g = lock(&STATE);
            g.doc = Some(Doc {
                ex: None,
                path: p.clone(),
                body,
            });
        }
        let v = view();
        assert_eq!(v["kind"], "wave");
        assert_eq!(v["wave"]["rows"], 2);
        let png = wave_png(400.0, 120.0, 2.0).expect("畫得出來");
        assert_eq!(&png[1..4], b"PNG");
        // 點波形中間放游標：值要算出來
        let v = act("tap", dw::label_w(400.0) + 116.0, 60.0);
        assert!(v["wave"]["cursor"].is_string(), "{v}");
        // 窄畫布名字欄縮了：寬螢幕名字欄以內、窄欄以外的點是放游標，不是選列
        assert!(dw::label_w(400.0) < dw::LABEL_W - 10.0);
        let before = v["wave"]["cursor"].clone();
        let v = act("tap", dw::LABEL_W - 10.0, dw::AXIS_H + 2.0);
        assert_ne!(v["wave"]["cursor"], before, "{v}");
        assert!(
            matches!(&lock(&STATE).doc.as_ref().unwrap().body, Body::Wave(o) if o.sel.is_none())
        );
        // 拉近兩倍：窗變窄
        act("zoom", dw::label_w(400.0) + 116.0, 2.0);
        let (a, b) = match &lock(&STATE).doc.as_ref().unwrap().body {
            Body::Wave(o) => o.win,
            _ => unreachable!(),
        };
        assert!(b - a <= 11, "{a}..{b}");
        act("full", 0.0, 0.0);
        // 點名字欄第 1 列：選起來，再點一次取消
        act("tap", 10.0, dw::AXIS_H + 2.0);
        assert!(
            matches!(&lock(&STATE).doc.as_ref().unwrap().body, Body::Wave(o) if o.sel.is_some())
        );
        act("tap", 10.0, dw::AXIS_H + 2.0);
        assert!(
            matches!(&lock(&STATE).doc.as_ref().unwrap().body, Body::Wave(o) if o.sel.is_none())
        );
        // Natasha 的連結：游標到那一刻、那條訊號勾起來選起來；沒有的說一聲
        let at = |t: &str, s: &str| cw::Point {
            time: Some(t.into()),
            sig: Some(s.into()),
        };
        act("zoom", dw::label_w(400.0) + 1.0, 8.0);
        let v = point(&at("15ns", "top.cnt")).unwrap();
        assert_eq!(
            (&v["wave"]["cursor"], &v["note"]),
            (&json!("15 ns"), &json!(null))
        );
        match &lock(&STATE).doc.as_ref().unwrap().body {
            Body::Wave(o) => {
                assert!((o.win.0..=o.win.1).contains(&15), "{:?}", o.win);
                assert_eq!(o.sel, Some(o.tree[0].signals[1].id));
            }
            _ => unreachable!(),
        }
        let v = point(&at("99ns", "nope")).unwrap();
        assert_eq!(v["wave"]["cursor"], "20 ns");
        assert_eq!(v["note"], "波形裡沒有 99ns，波形裡沒有 nope");
        // 取消勾一條
        let id = v["wave"]["modules"][0]["signals"][0]["id"]
            .as_f64()
            .unwrap();
        let v = act("toggle", id, 0.0);
        assert_eq!(v["wave"]["rows"], 1);
        forget();
        assert_eq!(view()["kind"], "none");
        let _ = std::fs::remove_dir_all(dir);
    }
}
