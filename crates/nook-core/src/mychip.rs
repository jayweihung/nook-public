//! 我的晶片（#1452）：自己的一份設計檔，改了自動存，模擬、合成、版圖都從它跑；改了前面，後面標「要重跑」。
//! 存在後端，換一台看到的是同一顆。電腦、手機同一份：下一步要連什麼（[`Mine::wait`]、[`Mine::next`]，連網在
//! [`Client::eda_mine`]）、回來了（[`Mine::got`]）、每一站現在怎樣（[`Mine::stage`]）。
//!
//! 還沒存上去的字先放這台（`<eda 資料夾>/mychip/`），登出一起清。他寫的字不進 log，也不給 Natasha（[`Mine::seen`]）。

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::{check_detail, lenient, ApiError, Client, Result};
use crate::eda::{error_text, log_text, safe_name, Run, Worker};
use crate::flow::{self, Choices};
use crate::llm::map::Fetch;
use crate::write::{Port, Tone};

pub const FLOW: &str = "chip";
/// 後端的上限（eda_text.py、eda_chip.py）
pub const MAX_LINES: usize = 1000;
pub const MAX_BYTES: usize = 32 * 1024;
pub const MAX_CHIPS: usize = 10;
const MAX_NAME: usize = 60;
const MAX_POKES: usize = 64;
pub const MAX_BEAT: u32 = 255;
/// 停手多久才存；在跑的多久看一次（看了 [`QUICK`] 次還沒好就放慢）；讀不到過多久再試
const REST_MS: u64 = 800;
const LOOK_MS: (u64, u64) = (1000, 4000);
const QUICK: u32 = 20;
const AGAIN_MS: u64 = 5000;
static TURN: AtomicU64 = AtomicU64::new(1);

/// 一顆晶片的四個分頁；後三個是站
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    #[default]
    Code,
    Sim,
    Synth,
    Layout,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Code, Tab::Sim, Tab::Synth, Tab::Layout];
    pub const RUNS: [Tab; 3] = [Tab::Sim, Tab::Synth, Tab::Layout];

    /// 後端的代號；`code` 只有畫面用
    pub fn key(self) -> &'static str {
        match self {
            Tab::Code => "code",
            Tab::Sim => "sim",
            Tab::Synth => "synth",
            Tab::Layout => "layout",
        }
    }

    pub fn of(key: &str) -> Option<Tab> {
        Tab::ALL.into_iter().find(|t| t.key() == key)
    }

    pub fn name(self) -> &'static str {
        match self {
            Tab::Code => "寫程式",
            Tab::Sim => "模擬",
            Tab::Synth => "合成",
            Tab::Layout => "版圖",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Tab::Code => "",
            Tab::Sim => "照下面撥的跑一次，看波形對不對",
            Tab::Synth => "把程式變成真的元件和線，看用了多少顆",
            Tab::Layout => "一路走到可以送廠的版圖：擺位、時脈樹、繞線、簽核。計數器大約一分半，大一點的要幾分鐘",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Running,
    Ok,
    Failed,
    /// 前面改過，要重跑
    Stale,
    /// 沒跑過；不認得的也當沒跑過
    #[default]
    #[serde(other)]
    None,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Stage {
    pub key: String,
    pub state: State,
    /// 最近一筆
    pub run: Option<String>,
    /// 最近成功、拿來看的那筆
    pub shown: Option<String>,
    /// 看的那筆是改之前的
    pub shown_stale: bool,
}

/// 清單上的一顆
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Brief {
    pub id: String,
    pub name: String,
    pub top: String,
    #[serde(deserialize_with = "lenient")]
    pub stages: Vec<Stage>,
}

impl Brief {
    /// `模擬 過了 · 合成 要重跑`；都沒跑過是「還沒跑過」
    pub fn line(&self) -> String {
        let v: Vec<String> = (Tab::RUNS.iter())
            .filter_map(|t| {
                let s = self.stages.iter().find(|s| s.key == t.key())?;
                (s.state != State::None).then(|| format!("{} {}", t.name(), s.state.word()))
            })
            .collect();
        match v.is_empty() {
            true => "還沒跑過".into(),
            false => v.join(" · "),
        }
    }
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::None => "還沒跑",
            State::Running => "在跑",
            State::Ok => "過了",
            State::Failed => "沒過",
            State::Stale => "要重跑",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Workers {
    eda: Worker,
    layout: Worker,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct List {
    #[serde(deserialize_with = "lenient")]
    pub chips: Vec<Brief>,
    /// 可以從哪幾個範例複製
    #[serde(deserialize_with = "lenient")]
    pub from: Vec<String>,
    #[serde(deserialize_with = "crate::api::lenient_one")]
    pub choices: Option<Choices>,
    worker: Workers,
}

/// 起點範例的名字；不認得就照原樣
pub fn start_name(id: &str) -> &str {
    match id {
        "counter-4bit" => "4 位元計數器",
        "sync-fifo" => "先進先出佇列",
        "uart" => "UART 收發",
        "mac-unit" => "乘加單元",
        "handshake" => "握手",
        "axi-lite" => "AXI-Lite",
        id => id,
    }
}

/// 第幾拍、哪支輸入、什麼值；照拍數排，同一拍同一支只有一筆
pub type Poke = (u32, String, u64);

/// 撥動超過這麼多拍，先列前幾拍，其餘按了才展開
pub const FEW_BEATS: usize = 6;

/// 大的值寫 16 進位，才看得出是哪幾個位元
fn poke_value(v: u64) -> String {
    if v > 255 {
        format!("0x{v:X}")
    } else {
        v.to_string()
    }
}

/// 使用者改得到的那幾欄
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub name: String,
    pub top: String,
    /// 沒有時脈是 None
    pub clock: Option<String>,
    pub code: String,
    pub clock_ns: f64,
    pub util: f64,
    #[serde(deserialize_with = "lenient")]
    pub pokes: Vec<Poke>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Chip {
    id: String,
    version: String,
    #[serde(flatten)]
    saved: Draft,
    /// 有字＝存得起來、還不能跑
    problem: Option<String>,
    #[serde(deserialize_with = "lenient")]
    ports: Vec<Port>,
    ports_stale: bool,
    #[serde(deserialize_with = "lenient")]
    stages: Vec<Stage>,
}

/// 放在這台、還沒存上去的
#[derive(Serialize, Deserialize)]
struct Kept {
    base: String,
    /// 送出去存、還沒聽到回音的那份：打開時那邊是這份就不算別台改的
    sent: Option<Draft>,
    draft: Draft,
}

#[derive(Clone, Debug, Default)]
struct Open {
    chip: Chip,
    draft: Draft,
    /// 最近送去存的那份
    sent: Option<Draft>,
    /// 別台也改過：那邊的那份，等他選
    other: Option<Chip>,
    /// 拿過整份的結果
    runs: HashMap<String, Run>,
    /// 在跑的版圖做到哪
    live: flow::Live,
    /// 在跑的那筆還在排隊；跑它的那台
    queued: bool,
    worker: Option<Worker>,
    looks: u32,
}

/// 要做的一步（連網，交給 [`Client::eda_mine`]）
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    turn: u64,
    what: What,
}

#[derive(Clone, PartialEq)]
enum What {
    List,
    New(String, Option<String>),
    Read(String),
    Save(String, Value),
    Drop(String),
    Start(String, Tab),
    /// 讀到哪了：只有在跑的才帶
    Run(String, Option<usize>),
    Stop(String),
}

/// 不印他寫的字
impl std::fmt::Debug for What {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            What::List => "List",
            What::New(..) => "New",
            What::Read(_) => "Read",
            What::Save(..) => "Save",
            What::Drop(_) => "Drop",
            What::Start(..) => "Start",
            What::Run(..) => "Run",
            What::Stop(_) => "Stop",
        })
    }
}

pub struct Got(Back);

enum Back {
    List(List),
    Chip(Box<Chip>),
    Run(Box<Run>),
    Done,
}

/// 一站現在怎樣，畫面照這個寫
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub tone: Tone,
    pub say: String,
    pub about: &'static str,
    /// 在送、在跑：「跑」換成「取消」
    pub busy: bool,
    /// 按得下「跑」；不行的原因
    pub can: std::result::Result<(), String>,
    /// 編不過的（第幾行從 1 起，0 是沒說；說什麼）
    pub errors: Vec<(usize, String)>,
    /// 沒過又沒標哪一行：最後幾行訊息
    pub log: Vec<String>,
    /// 有結果可以看，是不是改之前的
    pub old: Option<bool>,
}

/// 整頁：清單、開著哪一顆、還沒做的事
#[derive(Clone, Debug, Default)]
pub struct Mine {
    pub at: Fetch,
    pub list: List,
    /// 想開哪一顆；拿到之前 [`Self::open`] 是 None
    want: Option<String>,
    open: Option<Open>,
    pub tab: Tab,
    /// 按了還沒做的，照順序
    todo: VecDeque<What>,
    /// 回清單時還在存的（每顆最後那次）：存成了，這台那份草稿才拿掉
    leaving: Vec<What>,
    /// 課裡按了「在我的晶片打開」：清單拿到了再看開哪一顆
    start: Option<String>,
    /// 回清單以後存成的，等 [`Self::keep`] 拿掉草稿
    stored: Vec<String>,
    /// 這次沒成的原因
    bad: Option<String>,
    /// 出過錯：自己要做的先停，等他改字或按「再試一次」
    hold: bool,
    asking: bool,
    /// 正在等的那次只是讀
    reading: bool,
    beat: u64,
    turn: u64,
}

impl Mine {
    // ───── 清單 ─────

    /// 開這頁、按「重新整理」
    pub fn reload(&mut self) {
        self.at = Fetch::Idle;
        self.retry();
    }

    /// 再試一次：停著的接著做。還在等的那次是讀的就不等了、重來；存、跑、刪一定等它回來
    pub fn retry(&mut self) {
        if self.asking && self.reading {
            self.turn = TURN.fetch_add(1, Ordering::Relaxed);
            self.asking = false;
        }
        (self.hold, self.bad) = (false, None);
    }

    pub fn bad(&self) -> Option<&str> {
        self.bad.as_deref()
    }

    /// 新的一顆：`from` 是範例，None 是空白。名字照起點取，之後再改
    pub fn create(&mut self, from: Option<&str>) {
        let head = from.map_or("我的晶片", start_name);
        let used = |s: &str| self.list.chips.iter().any(|c| c.name == s);
        let name = (1..)
            .map(|n| match n {
                1 => head.to_owned(),
                n => format!("{head} {n}"),
            })
            .find(|s| !used(s))
            .unwrap_or_default();
        self.retry();
        self.todo
            .push_back(What::New(name, from.map(str::to_owned)));
    }

    /// 課裡按「在我的晶片打開」：以前從同一個範例開過（名字沒改）就開那顆，沒有就開新的
    pub fn begin(&mut self, from: &str) {
        if self.on().is_some() {
            self.leave();
        }
        self.start = Some(from.into());
        self.reload();
    }

    fn begin_now(&mut self, from: &str) {
        let name = start_name(from);
        if let Some(c) = self.list.chips.iter().find(|c| c.name == name) {
            let id = c.id.clone();
            self.enter(&id);
        } else if !self.list.from.iter().any(|f| f == from) {
            self.bad = Some(format!("還沒有「{name}」這個起點，晚一點再試"));
        } else if self.full() {
            self.bad = Some(format!("已經有 {MAX_CHIPS} 顆了，刪掉一顆再開「{name}」"));
        } else {
            self.create(Some(from));
        }
    }

    pub fn full(&self) -> bool {
        self.list.chips.len() >= MAX_CHIPS
    }

    pub fn remove(&mut self, id: &str) {
        self.retry();
        self.todo.push_back(What::Drop(id.into()));
        if self.want.as_deref() == Some(id) {
            self.shut();
        }
    }

    pub fn enter(&mut self, id: &str) {
        self.retry();
        (self.want, self.open, self.tab) = (Some(id.into()), None, Tab::Code);
        self.turn = TURN.fetch_add(1, Ordering::Relaxed);
        self.asking = false;
    }

    /// 離開這頁：課裡按的那次還沒等到清單就不開了
    pub fn out(&mut self) {
        self.start = None;
    }

    /// 回清單。還沒存的順手存上去；沒存成也已經放在這台，下次打開接著存
    pub fn leave(&mut self) {
        // 同一份正在存的不再送一次
        let going = |o: &Open| o.sent.as_ref() == Some(&o.draft);
        let going = self.open.as_ref().is_some_and(going);
        let save = self.unsaved();
        if let Some(w @ What::Save(id, _)) = &save {
            self.forget_leaving(id);
            self.leaving.push(w.clone());
        }
        let save = save.filter(|_| !going);
        self.shut();
        self.reload();
        self.todo.extend(save);
    }

    fn forget_leaving(&mut self, id: &str) {
        (self.leaving).retain(|w| !matches!(w, What::Save(i, _) if i == id));
        self.stored.retain(|i| i != id);
    }

    /// 有改、存得起來、不用先選留哪一份
    fn unsaved(&self) -> Option<What> {
        let o = self.open.as_ref()?;
        let ok = o.other.is_none() && o.dirty() && o.draft.bad().is_none();
        ok.then(|| What::Save(o.chip.id.clone(), o.change()))
    }

    fn shut(&mut self) {
        (self.want, self.open) = (None, None);
        self.todo.retain(|w| matches!(w, What::Drop(_)));
        self.turn = TURN.fetch_add(1, Ordering::Relaxed);
        self.asking = false;
    }

    /// 開著（或正在打開）哪一顆
    pub fn on(&self) -> Option<&str> {
        self.want.as_deref()
    }

    // ───── 開著的那顆 ─────

    pub fn draft(&self) -> Option<&Draft> {
        self.open.as_ref().map(|o| &o.draft)
    }

    /// 改了草稿；跟原本一樣就不算
    pub fn edit(&mut self, f: impl FnOnce(&mut Draft)) {
        let Some(o) = &mut self.open else { return };
        let was = o.draft.clone();
        f(&mut o.draft);
        let bad = o.draft.bad().is_some();
        if o.draft != was {
            self.retry();
            if bad {
                self.unsend();
            }
        }
    }

    /// 按了「跑」還沒送出去的不送了
    fn unsend(&mut self) {
        self.todo.retain(|w| !matches!(w, What::Start(..)));
    }

    /// 存檔那行：`存好了`、`存檔中…`、為什麼還沒存
    pub fn saved(&self) -> Option<String> {
        let o = self.open.as_ref()?;
        Some(match (&o.other, o.dirty(), o.draft.bad()) {
            (Some(_), ..) => "這顆在別的地方也改過了，要留哪一份？".into(),
            (_, false, _) => "存好了".into(),
            (_, _, Some(why)) => format!("還沒存：{why}"),
            _ if self.hold => "還沒存上去，先放在這台".into(),
            _ => "存檔中…".into(),
        })
    }

    /// 別台也改過，等他選
    pub fn clash(&self) -> bool {
        self.open.as_ref().is_some_and(|o| o.other.is_some())
    }

    /// 選哪一份：`mine` 是用這台的蓋過去
    pub fn settle(&mut self, mine: bool) {
        let Some(o) = &mut self.open else { return };
        if let Some(x) = o.other.take() {
            if !mine {
                o.draft = x.saved.clone();
            }
            o.chip = x;
        }
        self.retry();
    }

    /// 接腳：上次合成或模擬讀出來的；後面是不是改之前的
    pub fn ports(&self) -> Option<(&[Port], bool)> {
        let c = &self.open.as_ref()?.chip;
        (!c.ports.is_empty()).then_some((&c.ports[..], c.ports_stale))
    }

    /// 可以撥的：輸入，時脈除外
    pub fn inputs(&self) -> Vec<&Port> {
        let Some(o) = &self.open else { return vec![] };
        (o.chip.ports.iter())
            .filter(|p| p.dir == "in" && Some(&p.name) != o.draft.clock.as_ref())
            .collect()
    }

    /// 第幾拍把哪支輸入撥成多少；超過寬度、太多次的說為什麼
    pub fn poke(&mut self, beat: u32, name: &str, value: u64) -> std::result::Result<(), String> {
        let w = (self.inputs().iter())
            .find(|p| p.name == name)
            .map(|p| p.width.clamp(1, 63))
            .ok_or("沒有這支輸入")?;
        if value >> w != 0 {
            return Err(format!("{name} 是 {w} 位元，最大 {}", (1u64 << w) - 1));
        }
        if beat > MAX_BEAT {
            return Err(format!("最晚撥到第 {MAX_BEAT} 拍"));
        }
        let had = |p: &Poke| p.0 == beat && p.1 == name;
        if self
            .draft()
            .is_some_and(|d| d.pokes.len() >= MAX_POKES && !d.pokes.iter().any(had))
        {
            return Err(format!("最多撥 {MAX_POKES} 次"));
        }
        self.edit(|d| {
            d.pokes.retain(|p| !had(p));
            let at = d.pokes.partition_point(|p| p.0 <= beat);
            d.pokes.insert(at, (beat, name.into(), value));
        });
        Ok(())
    }

    /// 他打的字：第幾拍、值，值可以寫 `0x1F`
    pub fn poke_typed(
        &mut self,
        beat: &str,
        name: &str,
        value: &str,
    ) -> std::result::Result<(), String> {
        let why = "第幾拍、值都要填 0 以上的整數，值也可以寫 0x1F";
        let value = value.trim().replace('_', "");
        let hex = (value.strip_prefix("0x")).or_else(|| value.strip_prefix("0X"));
        let value = match hex {
            Some(h) if !h.starts_with('+') => u64::from_str_radix(h, 16),
            Some(_) => return Err(why.into()),
            None => value.parse(),
        };
        let (Ok(beat), Ok(value)) = (beat.trim().parse::<u64>(), value) else {
            return Err(why.into());
        };
        self.poke(u32::try_from(beat).unwrap_or(u32::MAX), name, value)
    }

    /// 撥動照拍數分組：第幾拍、那拍的每一筆（`unpoke` 要的編號、`a = 3`）
    pub fn beats(&self) -> Vec<(u32, Vec<(usize, String)>)> {
        let mut out: Vec<(u32, Vec<_>)> = vec![];
        let pokes = self.draft().map_or(&[][..], |d| &d.pokes);
        for (i, (at, name, v)) in pokes.iter().enumerate() {
            let one = (i, format!("{name} = {}", poke_value(*v)));
            match out.last_mut().filter(|b| b.0 == *at) {
                Some(b) => b.1.push(one),
                None => out.push((*at, vec![one])),
            }
        }
        out
    }

    pub fn unpoke(&mut self, i: usize) {
        self.edit(|d| {
            if i < d.pokes.len() {
                d.pokes.remove(i);
            }
        });
    }

    /// 開始跑這一站：先存再送
    pub fn run(&mut self, t: Tab) {
        let Some(id) = self.want.clone().filter(|_| self.stage(t).can.is_ok()) else {
            return;
        };
        self.retry();
        self.todo.push_back(What::Start(id, t));
    }

    pub fn stop(&mut self, t: Tab) {
        self.todo
            .retain(|w| !matches!(w, What::Start(_, x) if *x == t));
        if let Some(id) = self.at(t).filter(|s| s.state == State::Running) {
            let id = id.run.clone();
            self.todo.extend(id.map(What::Stop));
        }
    }

    /// 分頁上那兩三個字；寫程式、還沒跑過的沒有
    pub fn mark(&self, t: Tab) -> Option<(&'static str, Tone)> {
        if t == Tab::Code {
            return None;
        }
        let tone = self.stage(t).tone;
        Some(match tone {
            Tone::Busy => ("在跑", tone),
            Tone::Good => ("過了", tone),
            Tone::Bad => ("沒過", tone),
            Tone::Calm if self.state(t) == State::None => return None,
            Tone::Calm => ("要重跑", tone),
        })
    }

    /// 編不過、又還沒改的那幾行（從 1 起）
    pub fn marks(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self.faults().into_iter().map(|(n, _)| n).collect();
        v.dedup();
        v
    }

    /// 同 [`Mine::marks`]，連那行錯什麼一起（寫程式那段列在下面）
    pub fn faults(&self) -> Vec<(usize, String)> {
        let Some(o) = &self.open else { return vec![] };
        let (a, b) = (&o.draft, &o.chip.saved);
        if (&a.top, &a.clock, &a.code) != (&b.top, &b.clock, &b.code) {
            return vec![];
        }
        let mut v: Vec<_> = (o.chip.stages.iter())
            .filter(|s| s.state == State::Failed)
            .filter_map(|s| o.runs.get(s.run.as_ref()?))
            .flat_map(|r| r.errors.iter().map(|e| (e.line, e.text.clone())))
            .filter(|(n, _)| *n > 0)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    fn at(&self, t: Tab) -> Option<&Stage> {
        let c = &self.open.as_ref()?.chip;
        c.stages.iter().find(|s| s.key == t.key())
    }

    pub fn state(&self, t: Tab) -> State {
        self.at(t).map_or(State::None, |s| s.state)
    }

    /// 這一站最近一次成功的結果（拿到了才有）
    pub fn result(&self, t: Tab) -> Option<&Run> {
        let id = self.at(t)?.shown.as_ref()?;
        self.open.as_ref()?.runs.get(id)
    }

    pub fn stage(&self, t: Tab) -> Look {
        let mut v = Look {
            tone: Tone::Calm,
            say: String::new(),
            about: t.about(),
            busy: false,
            can: self.can(t),
            errors: vec![],
            log: vec![],
            old: None,
        };
        let (Some(o), Some(s)) = (&self.open, self.at(t)) else {
            return v;
        };
        v.old = s.shown.as_ref().map(|_| s.shown_stale || o.moved(t));
        if (self.todo.iter()).any(|w| matches!(w, What::Start(_, x) if *x == t)) {
            (v.tone, v.say, v.busy) = (Tone::Busy, "送出中…".into(), true);
            return v;
        }
        let run = s.run.as_ref().and_then(|id| o.runs.get(id));
        match s.state {
            State::None if t == Tab::Layout && !self.list.worker.layout.online => {
                v.say = "還沒跑過。版圖機器還沒開，可以先排隊，開了就自己跑".into();
            }
            State::None => v.say = "還沒跑過".into(),
            State::Running => {
                (v.tone, v.busy) = (Tone::Busy, true);
                v.say = self.running(o, s, t);
            }
            _ if s.state == State::Stale || (s.state == State::Ok && o.moved(t)) => {
                v.say = "前面改過了，要重跑".into();
            }
            State::Ok => (v.tone, v.say) = (Tone::Good, "過了".into()),
            _ => {
                v.tone = Tone::Bad;
                (v.say, v.errors, v.log) = run.map_or(("沒過".into(), vec![], vec![]), broken);
            }
        }
        v
    }

    fn running(&self, o: &Open, s: &Stage, t: Tab) -> String {
        let w = &self.list.worker;
        let (w, who) = match t {
            Tab::Layout => (&w.layout, "版圖機器"),
            _ => (&w.eda, "模擬機"),
        };
        let w = o.worker.as_ref().unwrap_or(w);
        let mine = s.run.as_deref() == Some(o.live.id.as_str());
        match () {
            _ if mine && o.queued && !w.online => format!("排隊中：{who}還沒開，開了就自己跑"),
            _ if mine && o.queued => "排隊中，輪到就跑".into(),
            _ if t == Tab::Layout && mine => {
                format!("做到「{}」，可以先去看別的，回來還在", o.live.step())
            }
            _ => "在跑…".into(),
        }
    }

    fn can(&self, t: Tab) -> std::result::Result<(), String> {
        let o = self.open.as_ref().ok_or("還沒打開")?;
        if t == Tab::Code {
            return Err(String::new());
        }
        if o.other.is_some() {
            return Err("先選要留哪一份程式".into());
        }
        if let Some(why) = o.draft.bad() {
            return Err(why);
        }
        if o.draft.code.trim().is_empty() {
            return Err("還沒有程式，先到「寫程式」寫一點".into());
        }
        if let Some(p) = o.chip.problem.as_ref().filter(|_| !o.dirty()) {
            return Err(log_text(p));
        }
        let synth = self.at(Tab::Synth);
        if t == Tab::Layout && (synth.is_none_or(|s| s.state != State::Ok) || o.moved(Tab::Synth)) {
            return Err("先跑合成，過了才能走版圖".into());
        }
        match self.at(t).is_some_and(|s| s.state == State::Running) {
            true => Err("在跑了".into()),
            false => Ok(()),
        }
    }

    /// 給 Natasha：只說每一站怎樣。他寫的程式、名字、錯誤訊息都不帶（t9 #1452）
    pub fn seen(&self) -> Vec<String> {
        if self.open.is_none() {
            return vec![format!(
                "我的晶片：自己設計的有 {} 顆",
                self.list.chips.len()
            )];
        }
        let v: Vec<_> = (Tab::RUNS.iter())
            .map(|&t| format!("{}：{}", t.name(), self.state(t).word()))
            .collect();
        vec![format!(
            "我的晶片：在看「{}」。{}",
            self.tab.name(),
            v.join("、")
        )]
    }

    // ───── 連網 ─────

    /// 下一步是什麼、先等多久
    fn plan(&self) -> Option<(What, u64)> {
        let start = |w: &What| matches!(w, What::Start(..));
        if let Some(w) = self.todo.front().filter(|w| !start(w)) {
            return Some((w.clone(), 0));
        }
        if let Some(w) = self.todo.front() {
            return Some((self.unsaved().unwrap_or_else(|| w.clone()), 0));
        }
        if !self.hold {
            if self.at == Fetch::Idle {
                return Some((What::List, 0));
            }
            if let (Some(id), None) = (&self.want, &self.open) {
                return Some((What::Read(id.clone()), 0));
            }
            if let Some(w) = self.unsaved() {
                return Some((w, REST_MS));
            }
            // 看得到的那一站：成功的那筆、沒過的那筆要整份
            let o = self.open.as_ref()?;
            let need = self.at(self.tab).and_then(|s| {
                let last = s.run.as_ref().filter(|_| s.state == State::Failed);
                (s.shown.iter().chain(last)).find(|id| !o.runs.contains_key(*id))
            });
            if let Some(id) = need {
                return Some((What::Run(id.clone(), None), 0));
            }
        }
        // 在跑的：看著的那站讀它的進度，不然只問每站的狀態
        let o = self.open.as_ref()?;
        let on = |s: &&Stage| s.state == State::Running;
        o.chip.stages.iter().find(on)?;
        let ms = match (self.hold, o.looks < QUICK) {
            (true, _) => AGAIN_MS,
            (_, true) => LOOK_MS.0,
            _ => LOOK_MS.1,
        };
        let here = self.at(self.tab).filter(on).and_then(|s| s.run.clone());
        Some(match here {
            Some(id) => {
                let since = if o.live.id == id { o.live.len } else { 0 };
                (What::Run(id, Some(since)), ms)
            }
            None => (What::Read(o.chip.id.clone()), ms),
        })
    }

    /// 要等多久再做下一步、等到的是哪一次（動過就換一次，舊的等完不做）。沒事做是 None
    pub fn wait(&mut self) -> Option<(u64, u64)> {
        let (_, ms) = self.plan().filter(|_| !self.asking)?;
        self.beat += 1;
        Some((self.beat, ms))
    }

    /// 等完了：真的要送的那一步。中間又動過的是 None
    pub fn next(&mut self, beat: u64) -> Option<Want> {
        if self.asking || beat != self.beat {
            return None;
        }
        let (what, _) = self.plan()?;
        if self.todo.front() == Some(&what) {
            self.todo.pop_front();
        }
        match (&what, &mut self.open) {
            (What::List, _) => self.at = Fetch::Wait,
            (What::Save(..), Some(o)) => o.sent = Some(o.draft.clone()),
            _ => {}
        }
        self.asking = true;
        self.reading = matches!(what, What::List | What::Read(_) | What::Run(..));
        let turn = self.turn;
        Some(Want { turn, what })
    }

    pub fn got(&mut self, want: &Want, got: Result<Got>) {
        // 換了一顆、回清單之後才回來的丟掉；刪掉、新開的還是要算
        let late = want.turn != self.turn;
        if !late {
            self.asking = false;
        }
        let got = match got {
            Ok(g) => g.0,
            Err(e) => return self.failed(want, late, &e),
        };
        match (&want.what, got) {
            (What::List, Back::List(l)) => {
                (self.at, self.list) = (Fetch::Done, l);
                if let Some(from) = self.start.take() {
                    self.begin_now(&from);
                }
            }
            (What::New(..), Back::Chip(c)) if !late => {
                self.at = Fetch::Idle;
                self.enter(&c.id.clone());
                self.open = Some(Open::new(*c));
            }
            (What::New(..) | What::Drop(_), _) => self.at = Fetch::Idle,
            // 回清單以後才存成
            (What::Save(id, body), Back::Chip(c)) if late || self.open.is_none() => {
                if self.leaving.contains(&want.what) {
                    self.forget_leaving(id);
                    // 又打開同一顆：草稿先留著，等拿到那邊的再比
                    if self.want.as_ref() != Some(id) {
                        self.stored.push(id.clone());
                    }
                }
                // 又打開同一顆、拿到的還是存之前那版：換成存好的，草稿照舊
                let old = |o: &&mut Open| o.chip.id == *id && body["base"] == o.chip.version;
                if let Some(o) = self.open.as_mut().filter(old) {
                    o.chip = *c;
                }
            }
            _ if late => {}
            (What::Read(_), Back::Chip(c)) => self.read(*c),
            (What::Save(..), Back::Chip(c)) => {
                self.bad = None;
                let Some(o) = &mut self.open else { return };
                // 後端可能把字修過（換行）；存的時候又打了字就留著，等下一次存
                let still = o.sent.take().as_ref() == Some(&o.draft);
                if still && !o.draft.same(&c.saved) {
                    o.draft = c.saved.clone();
                }
                o.chip = *c;
            }
            (What::Start(_, t), Back::Run(r)) => {
                let Some(o) = &mut self.open else { return };
                if let Some(s) = o.chip.stages.iter_mut().find(|s| s.key == t.key()) {
                    (s.state, s.run) = (State::Running, Some(r.id.clone()));
                }
                (o.looks, o.queued, o.worker) = (0, true, r.worker.clone());
                o.live = flow::Live::of(&r.id);
            }
            (What::Run(id, since), Back::Run(r)) => {
                self.bad = None;
                let Some(o) = &mut self.open else { return };
                o.looks += 1;
                if !r.active() {
                    // 沒帶 since 拿的才是整份；在跑的那筆跑完了，狀態再問一次
                    if since.is_none() {
                        o.runs.insert(id.clone(), *r);
                    } else {
                        self.todo.push_back(What::Read(o.chip.id.clone()));
                    }
                    return;
                }
                if o.live.id != *id {
                    o.live = flow::Live::of(id);
                }
                o.live.read(&r);
                o.queued = r.status == "queued";
                o.worker = r.worker.clone().or(o.worker.take());
            }
            (What::Stop(_), _) => {
                if let Some(o) = &self.open {
                    self.todo.push_back(What::Read(o.chip.id.clone()));
                }
            }
            _ => {}
        }
    }

    fn failed(&mut self, want: &Want, late: bool, e: &ApiError) {
        let why = match e {
            ApiError::Refused(_, d) => log_text(d),
            e => error_text(e),
        };
        match &want.what {
            // 已經又送了一次：聽新的那次
            What::List if late && self.asking => {
                self.at = Fetch::Idle;
                return;
            }
            What::List => {
                self.at = match e {
                    ApiError::Http(404) | ApiError::Refused(404, _) => Fetch::Gone,
                    _ => Fetch::Fail(why),
                };
                return;
            }
            // 剛好跑完了、別台先停了：狀態再問一次
            What::Stop(_) if matches!(e, ApiError::Http(409) | ApiError::Refused(409, _)) => {
                if let Some(o) = &self.open {
                    self.todo.push_back(What::Read(o.chip.id.clone()));
                }
                return;
            }
            _ if late => return,
            // 離開時順手存的那次
            What::Save(..) if self.open.is_none() => {
                self.bad = Some(format!("還沒存上去，先放在這台，打開那顆會再存：{why}"));
                return;
            }
            // 別台先改過：讀那邊的，讓他選
            What::Save(id, _) if matches!(e, ApiError::Http(409) | ApiError::Refused(409, _)) => {
                self.unsend();
                self.todo.push_front(What::Read(id.clone()));
                return;
            }
            _ => {}
        }
        // 沒送成的「跑」不自己重送：他再按一次
        self.unsend();
        self.hold = true;
        self.bad = Some(match &want.what {
            What::New(..) => format!("沒開成：{why}"),
            What::Drop(_) => format!("沒刪成：{why}"),
            What::Read(_) if self.open.is_none() => format!("打不開：{why}"),
            What::Save(..) => format!("還沒存上去：{why}"),
            What::Start(..) => format!("沒送成：{why}"),
            What::Stop(_) => format!("沒取消成：{why}"),
            _ => format!("讀不到進度（{why}），過幾秒自己再試；跑的那邊不受影響"),
        });
    }

    /// 後端那份回來了：沒動過就整份換；動過、那邊又換了版本，就讓他選
    fn read(&mut self, c: Chip) {
        self.bad = None;
        let Some(o) = &mut self.open else {
            self.open = Some(Open::new(c));
            return;
        };
        o.looks += 1;
        if o.draft.same(&c.saved) {
            (o.chip, o.other) = (c, None);
        } else if !o.dirty() {
            o.draft = c.saved.clone();
            (o.chip, o.other) = (c, None);
        } else if c.version == o.chip.version || o.sent.as_ref() == Some(&c.saved) {
            // 那邊沒變，或就是這台送去的那份（存成了、回音沒收到）：草稿留著接著存
            o.chip = c;
        } else {
            o.other = Some(c);
        }
        // 換版以後用不到的結果放掉
        let keep: Vec<_> = (o.chip.stages.iter())
            .flat_map(|s| s.run.iter().chain(&s.shown).cloned())
            .collect();
        o.runs.retain(|id, _| keep.contains(id));
    }

    // ───── 放在這台的草稿 ─────

    /// 畫面改了字、存好了、打開一顆之後叫：還沒存的寫下來，存好的拿掉
    pub fn keep(&mut self, dir: &Path) {
        for p in self.stored.drain(..).filter_map(|id| kept_path(dir, &id)) {
            let _ = std::fs::remove_file(p);
        }
        let Some(o) = &self.open else { return };
        let Some(p) = kept_path(dir, &o.chip.id) else {
            return;
        };
        if !o.dirty() {
            let _ = std::fs::remove_file(p);
            return;
        }
        let k = Kept {
            base: o.chip.version.clone(),
            sent: o.sent.clone(),
            draft: o.draft.clone(),
        };
        if let (Some(d), Ok(s)) = (p.parent(), serde_json::to_string(&k)) {
            let _ = std::fs::create_dir_all(d);
            let _ = std::fs::write(p, s);
        }
    }

    /// 剛打開：上次沒存上去的接回來。那邊之後又改過就讓他選
    pub fn restore(&mut self, dir: &Path) {
        let Some(o) = self.open.as_mut().filter(|o| !o.dirty()) else {
            return;
        };
        let k = kept_path(dir, &o.chip.id).and_then(|p| std::fs::read_to_string(p).ok());
        let Some(k) = k.and_then(|s| serde_json::from_str::<Kept>(&s).ok()) else {
            return;
        };
        if k.draft != o.chip.saved {
            if k.base != o.chip.version && k.sent.as_ref() != Some(&o.chip.saved) {
                o.other = Some(o.chip.clone());
            }
            o.draft = k.draft;
        }
    }
}

fn kept_path(dir: &Path, id: &str) -> Option<PathBuf> {
    let name = format!("{id}.json");
    safe_name(&name).then(|| dir.join("mychip").join(name))
}

impl Draft {
    /// 存起來一樣：名字前後的空白後端會拿掉，不算改（正在打字時也不去動他的框）
    fn same(&self, o: &Draft) -> bool {
        let rest = |d: &Draft| Draft {
            name: d.name.trim().to_owned(),
            ..d.clone()
        };
        rest(self) == rest(o)
    }

    /// 後端一定不收的，先說白話
    fn bad(&self) -> Option<String> {
        let n = self.name.trim().chars().count();
        if n == 0 || self.name.chars().count() > MAX_NAME {
            return Some(format!("名字要有字，最多 {MAX_NAME} 個字"));
        }
        let word = |s: &str| {
            s.len() <= 32
                && s.starts_with(|c: char| c.is_ascii_alphabetic())
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        };
        if !word(&self.top) {
            return Some(
                "最外層模組的名字要英文字母開頭，只用英文、數字、底線，最多 32 個字".into(),
            );
        }
        if self.clock.as_deref().is_some_and(|c| !word(c)) {
            return Some("時脈那支腳的名字要英文字母開頭，只用英文、數字、底線".into());
        }
        let lines = self.code.lines().count();
        if lines > MAX_LINES {
            return Some(format!("程式最多 {MAX_LINES} 行，現在有 {lines} 行"));
        }
        if self.code.len() > MAX_BYTES {
            let kb = self.code.len() as f64 / 1024.;
            return Some(format!(
                "程式最多 {} KB，現在有 {kb:.1} KB",
                MAX_BYTES / 1024
            ));
        }
        None
    }
}

impl Open {
    fn new(chip: Chip) -> Open {
        Open {
            draft: chip.saved.clone(),
            chip,
            ..Open::default()
        }
    }

    fn dirty(&self) -> bool {
        !self.draft.same(&self.chip.saved)
    }

    /// 還沒存的改動會讓這一站的結果過期（跟後端 eda_chip.py 的 EATS 同一張表）
    fn moved(&self, t: Tab) -> bool {
        let (a, b) = (&self.draft, &self.chip.saved);
        let code = (&a.top, &a.clock, &a.code) != (&b.top, &b.clock, &b.code);
        match t {
            Tab::Code => false,
            Tab::Sim => code || a.pokes != b.pokes,
            Tab::Synth => code || a.clock_ns != b.clock_ns,
            Tab::Layout => code || a.clock_ns != b.clock_ns || a.util != b.util,
        }
    }

    /// 只送改了的欄
    fn change(&self) -> Value {
        let (a, b) = (&self.draft, &self.chip.saved);
        let mut v = json!({ "base": self.chip.version });
        let mut put = |k: &str, on: bool, x: Value| {
            if on {
                v[k] = x;
            }
        };
        put("name", a.name.trim() != b.name.trim(), json!(a.name.trim()));
        put("top", a.top != b.top, json!(a.top));
        put("clock", a.clock != b.clock, json!(a.clock));
        put("code", a.code != b.code, json!(a.code));
        put("clock_ns", a.clock_ns != b.clock_ns, json!(a.clock_ns));
        // 利用率後端收整數
        put("util", a.util != b.util, json!(a.util as u32));
        put("pokes", a.pokes != b.pokes, json!(a.pokes));
        v
    }
}

/// 沒過的那筆：一句話、第幾行、最後幾行訊息
fn broken(r: &Run) -> (String, Vec<(usize, String)>, Vec<String>) {
    // 版圖停在半路：那筆算跑完，原因在每一站的結果裡
    if let Some(why) = r.stages.as_ref().and_then(|s| s.stopped()) {
        return (why, vec![], vec![]);
    }
    let errors: Vec<_> = (r.errors.iter())
        .map(|e| (e.line, log_text(&e.text).trim().to_owned()))
        .filter(|e| !e.1.is_empty())
        .collect();
    if !errors.is_empty() {
        let mut at: Vec<_> = errors.iter().map(|e| e.0).filter(|n| *n > 0).collect();
        at.sort_unstable();
        at.dedup();
        let at: Vec<_> = at.iter().map(usize::to_string).collect();
        let say = match at.is_empty() {
            true => "沒過：看下面的說明".into(),
            false => format!("沒過：第 {} 行要改", at.join("、")),
        };
        return (say, errors, vec![]);
    }
    let log = crate::write::tail(r.log_tail.as_deref().unwrap_or_default());
    let say = match r.status.as_str() {
        "timeout" => "時間到了還沒跑完，先停掉：看看有沒有停不下來的迴圈，或把寬度、深度改小",
        _ if log.is_empty() => "沒過，那邊沒有留下訊息，再跑一次",
        _ => "沒過：下面是最後幾行訊息",
    };
    (say.into(), vec![], log)
}

impl Client {
    /// 做一步
    pub fn eda_mine(&self, want: &Want) -> Result<Got> {
        const CHIPS: &str = "/api/v1/eda/chips";
        let one = |id: &str| match safe_name(id) {
            true => Ok(format!("{CHIPS}/{id}")),
            false => Err(ApiError::Parse("晶片編號不對".into())),
        };
        Ok(Got(match &want.what {
            What::List => Back::List(self.get_json(CHIPS, &[])?),
            What::New(name, from) => {
                let mut body = json!({ "name": name });
                if let Some(f) = from {
                    body["from"] = json!(f);
                }
                let mut r = check_detail(self.post(CHIPS, &body)?)?;
                Back::Chip(r.body_mut().read_json()?)
            }
            What::Read(id) => Back::Chip(self.get_json(&one(id)?, &[])?),
            What::Save(id, body) => {
                let mut r = check_detail(self.put(&one(id)?, body)?)?;
                Back::Chip(r.body_mut().read_json()?)
            }
            What::Drop(id) => {
                let r = (self.agent().delete(self.url(&one(id)?)))
                    .header("Authorization", self.bearer()?)
                    .call()?;
                // 別台先刪了：一樣是沒有了
                match check_detail(r) {
                    Ok(_) | Err(ApiError::Http(404) | ApiError::Refused(404, _)) => Back::Done,
                    Err(e) => return Err(e),
                }
            }
            What::Start(id, t) => {
                let body = json!({ "design": id, "flow": FLOW, "stage": t.key() });
                let mut r = check_detail(self.post("/api/v1/eda/runs", &body)?)?;
                Back::Run(r.body_mut().read_json()?)
            }
            What::Run(id, None) => Back::Run(Box::new(self.eda_run(id)?)),
            What::Run(id, Some(n)) => Back::Run(Box::new(self.eda_run_since(id, *n)?)),
            What::Stop(id) => {
                self.eda_cancel(id)?;
                Back::Done
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};

    fn chip(version: &str, code: &str, stages: Value) -> Chip {
        serde_json::from_value(json!({
            "id": "c1", "name": "我的計數器", "version": version, "top": "counter", "clock": "clk",
            "code": code, "clock_ns": 10.0, "util": 50, "pokes": [], "problem": null,
            "ports": [{"name": "clk", "dir": "in", "width": 1}, {"name": "d", "dir": "in", "width": 4},
                      {"name": "q", "dir": "out", "width": 4}],
            "ports_stale": false, "stages": stages, "updated_at": "2026-12-30T17:46:40"
        }))
        .unwrap()
    }

    fn at(sim: &str, synth: &str, layout: &str) -> Value {
        let s = |k: &str, s: &str| {
            let run = (s != "none").then(|| format!("{k}-1"));
            let shown = matches!(s, "ok" | "stale").then(|| format!("{k}-1"));
            json!({"key": k, "state": s, "run": run, "shown": shown, "shown_stale": s == "stale"})
        };
        json!([s("sim", sim), s("synth", synth), s("layout", layout)])
    }

    fn run(id: &str, stage: &str, status: &str) -> Run {
        serde_json::from_value(
            json!({"id": id, "design": "c1", "flow": "chip", "status": status, "stage": stage}),
        )
        .unwrap()
    }

    fn refused(code: u16) -> ApiError {
        ApiError::Refused(code, "這顆晶片在別的地方改過了，先重新讀取".into())
    }

    /// 做一步：要送的是什麼、先等了多久
    fn step(m: &mut Mine) -> Option<(Want, u64)> {
        let (beat, ms) = m.wait()?;
        m.next(beat).map(|w| (w, ms))
    }

    fn want(m: &mut Mine) -> Want {
        step(m).expect("還有事要做").0
    }

    /// 清單讀好、打開 c1
    fn opened(stages: Value) -> Mine {
        let mut m = Mine::default();
        let w = want(&mut m);
        assert_eq!(w.what, What::List);
        let l = json!({"chips": [{"id": "c1", "name": "我的計數器", "stages": at("ok", "stale", "none")}],
            "from": ["counter-4bit"], "choices": {"clock_ns": [2, 5], "util": [40, 50]},
            "worker": {"eda": {"online": true}, "layout": {"online": true}}});
        m.got(&w, Ok(Got(Back::List(serde_json::from_value(l).unwrap()))));
        assert_eq!(m.list.chips[0].line(), "模擬 過了 · 合成 要重跑");
        m.enter("c1");
        let w = want(&mut m);
        assert_eq!(w.what, What::Read("c1".into()));
        m.got(
            &w,
            Ok(Got(Back::Chip(Box::new(chip("v1", "原本", stages))))),
        );
        m
    }

    // mutation：不看名字直接開新的 → 每按一次課就多一顆；起點、顆數不查 → 後端退回，他只看到一行錯
    #[test]
    fn 課裡打開同一顆不會越開越多() {
        let list = |chips: Value, from: Value| {
            let l = json!({"chips": chips, "from": from});
            Ok(Got(Back::List(serde_json::from_value(l).unwrap())))
        };
        let go = |chips: Value, from: Value| {
            let mut m = Mine::default();
            m.begin("mac-unit");
            let w = want(&mut m);
            assert_eq!(w.what, What::List, "先看有哪幾顆");
            m.got(&w, list(chips, from));
            m
        };
        let mut m = go(json!([]), json!(["mac-unit"]));
        let w = want(&mut m);
        assert_eq!(
            w.what,
            What::New("乘加單元".into(), Some("mac-unit".into()))
        );

        let mine = json!([{"id": "a", "name": "別的"}, {"id": "b", "name": "乘加單元"}]);
        let m = go(mine, json!(["mac-unit"]));
        assert_eq!(m.on(), Some("b"), "開過的那顆");

        let mut m = go(json!([]), json!(["uart"]));
        assert_eq!(step(&mut m), None);
        assert_eq!(m.on(), None);
        assert!(m.bad().unwrap().contains("還沒有「乘加單元」"));

        let ten: Vec<Value> = (0..MAX_CHIPS)
            .map(|i| json!({"id": format!("c{i}"), "name": format!("第 {i} 顆")}))
            .collect();
        let m = go(json!(ten), json!(["mac-unit"]));
        assert!(m.bad().unwrap().contains("刪掉一顆"));

        // 還沒等到清單就走了：之後拿到清單也不自己開
        let mut m = Mine::default();
        m.begin("mac-unit");
        let w = want(&mut m);
        m.out();
        m.got(&w, list(json!([]), json!(["mac-unit"])));
        assert_eq!(step(&mut m), None);
        assert_eq!(m.on(), None);
    }

    #[test]
    fn typing_saves_by_itself_and_keeps_what_was_typed_meanwhile() {
        let mut m = opened(at("none", "none", "none"));
        assert_eq!(m.saved().unwrap(), "存好了");
        assert_eq!(m.wait(), None);
        m.edit(|d| d.code = "一".into());
        // 又打了字：前一次等的不算
        let (old, ms) = m.wait().unwrap();
        assert_eq!(ms, REST_MS);
        m.edit(|d| d.code = "一二".into());
        let (new, _) = m.wait().unwrap();
        assert_eq!(m.next(old), None);
        let w = m.next(new).unwrap();
        let What::Save(id, body) = &w.what else {
            panic!()
        };
        // 只送改的那欄
        assert_eq!(
            (id.as_str(), body),
            ("c1", &json!({"base": "v1", "code": "一二"}))
        );
        m.edit(|d| d.code = "一二三".into());
        // 一次只有一個在外面
        assert_eq!(m.wait(), None);
        m.got(
            &w,
            Ok(Got(Back::Chip(Box::new(chip(
                "v2",
                "一二",
                at("none", "none", "none"),
            ))))),
        );
        assert_eq!(m.draft().unwrap().code, "一二三");
        let What::Save(_, body) = want(&mut m).what else {
            panic!()
        };
        assert_eq!(body, json!({"base": "v2", "code": "一二三"}));
    }

    #[test]
    fn a_space_after_the_name_is_not_a_change() {
        let mut m = opened(at("none", "none", "none"));
        m.edit(|d| d.name = "我的計數器 ".into());
        assert_eq!((m.wait(), m.saved().unwrap().as_str()), (None, "存好了"));
        // 換行被後端改掉：跟著換，不會一直存
        m.edit(|d| d.code = "a\r\nb".into());
        let w = want(&mut m);
        m.got(
            &w,
            Ok(Got(Back::Chip(Box::new(chip("v2", "a\nb", json!([])))))),
        );
        assert_eq!(m.draft().unwrap().code, "a\nb");
        assert_eq!(m.wait(), None);
    }

    #[test]
    fn run_saves_first_then_follows_it_to_the_end() {
        let mut m = opened(at("ok", "stale", "none"));
        m.tab = Tab::Synth;
        // 成功過的那筆要整份
        let w = want(&mut m);
        assert_eq!(w.what, What::Run("synth-1".into(), None));
        m.got(
            &w,
            Ok(Got(Back::Run(Box::new(run("synth-1", "synth", "done"))))),
        );
        let v = m.stage(Tab::Synth);
        assert_eq!((v.say.as_str(), v.old), ("前面改過了，要重跑", Some(true)));
        // 合成沒過就不能走版圖
        assert_eq!(
            m.stage(Tab::Layout).can.unwrap_err(),
            "先跑合成，過了才能走版圖"
        );

        m.edit(|d| d.code = "新的".into());
        m.run(Tab::Synth);
        assert_eq!(m.stage(Tab::Synth).say, "送出中…");
        let (w, ms) = step(&mut m).unwrap();
        assert!(matches!(w.what, What::Save(..)) && ms == 0);
        m.got(
            &w,
            Ok(Got(Back::Chip(Box::new(chip(
                "v2",
                "新的",
                at("stale", "stale", "none"),
            ))))),
        );
        let w = want(&mut m);
        assert_eq!(w.what, What::Start("c1".into(), Tab::Synth));
        m.got(
            &w,
            Ok(Got(Back::Run(Box::new(run("synth-2", "synth", "queued"))))),
        );
        let v = m.stage(Tab::Synth);
        assert!(v.busy && v.can.is_err());
        // 在跑：帶著讀到哪去看
        let (w, ms) = step(&mut m).unwrap();
        assert_eq!(
            (&w.what, ms),
            (&What::Run("synth-2".into(), Some(0)), LOOK_MS.0)
        );
        let mut r = run("synth-2", "synth", "running");
        (r.log_tail, r.log_len) = (Some("abc".into()), Some(3));
        m.got(&w, Ok(Got(Back::Run(Box::new(r)))));
        let w = want(&mut m);
        assert_eq!(w.what, What::Run("synth-2".into(), Some(3)));
        // 跑完了：狀態再問一次，結果拿整份
        m.got(
            &w,
            Ok(Got(Back::Run(Box::new(run("synth-2", "synth", "done"))))),
        );
        let w = want(&mut m);
        assert_eq!(w.what, What::Read("c1".into()));
        let mut st = at("stale", "ok", "none");
        (st[1]["run"], st[1]["shown"]) = (json!("synth-2"), json!("synth-2"));
        m.got(&w, Ok(Got(Back::Chip(Box::new(chip("v2", "新的", st))))));
        let w = want(&mut m);
        assert_eq!(w.what, What::Run("synth-2".into(), None));
        m.got(
            &w,
            Ok(Got(Back::Run(Box::new(run("synth-2", "synth", "done"))))),
        );
        assert_eq!(m.result(Tab::Synth).unwrap().id, "synth-2");
        assert_eq!((m.stage(Tab::Synth).say.as_str(), m.wait()), ("過了", None));
        assert!(m.stage(Tab::Layout).can.is_ok());
        // 還沒存的改動也馬上標過期
        m.edit(|d| d.code = "又改".into());
        assert_eq!(m.stage(Tab::Synth).say, "前面改過了，要重跑");
        assert!(m.stage(Tab::Layout).can.is_err());
        m.edit(|d| (d.code, d.util) = ("新的".into(), 40.));
        assert_eq!(m.stage(Tab::Synth).say, "過了");
    }

    #[test]
    fn changed_elsewhere_asks_which_one_and_never_runs_the_other() {
        for mine in [true, false] {
            let mut m = opened(at("none", "none", "none"));
            m.edit(|d| d.code = "這台".into());
            m.run(Tab::Sim);
            let w = want(&mut m);
            m.got(&w, Err(refused(409)));
            let w = want(&mut m);
            assert_eq!(w.what, What::Read("c1".into()));
            m.got(
                &w,
                Ok(Got(Back::Chip(Box::new(chip(
                    "v9",
                    "那台",
                    at("none", "none", "none"),
                ))))),
            );
            assert!(m.clash() && m.stage(Tab::Sim).can.is_err());
            // 沒選之前什麼都不送
            assert_eq!(m.wait(), None);
            m.settle(mine);
            if mine {
                let What::Save(_, body) = want(&mut m).what else {
                    panic!()
                };
                assert_eq!(body, json!({"base": "v9", "code": "這台"}));
            } else {
                assert_eq!(m.draft().unwrap().code, "那台");
                assert_eq!(m.wait(), None);
            }
        }
    }

    #[test]
    fn a_failed_save_stops_until_he_types_or_retries() {
        let mut m = opened(at("none", "none", "none"));
        m.edit(|d| d.code = "一".into());
        m.run(Tab::Sim);
        let w = want(&mut m);
        m.got(&w, Err(ApiError::Http(502)));
        assert!(m.bad().unwrap().starts_with("還沒存上去"));
        assert_eq!(m.saved().unwrap(), "還沒存上去，先放在這台");
        // 沒送成的「跑」不會之後自己跑起來
        assert!(m.wait().is_none() && !m.stage(Tab::Sim).busy);
        m.retry();
        assert!(matches!(want(&mut m).what, What::Save(..)));
    }

    #[test]
    fn again_does_not_wait_for_a_stuck_read_but_waits_for_a_write() {
        let mut m = Mine::default();
        let old = want(&mut m);
        assert!(m.wait().is_none());
        m.reload();
        let new = want(&mut m);
        assert!(matches!(new.what, What::List));
        // 舊的這時才失敗：不蓋掉新的，也不多送一次
        m.got(&old, Err(ApiError::Http(502)));
        assert!(m.at == Fetch::Idle && m.wait().is_none());
        m.got(&new, Err(ApiError::Http(502)));
        assert!(matches!(m.at, Fetch::Fail(_)));

        let mut m = opened(at("none", "none", "none"));
        m.edit(|d| d.code = "一".into());
        assert!(matches!(want(&mut m).what, What::Save(..)));
        m.retry();
        assert!(m.wait().is_none());
    }

    #[test]
    fn leaving_saves_what_is_not_saved_yet_and_still_reads_the_list() {
        let mut m = opened(at("none", "none", "none"));
        m.leave();
        assert!(matches!(want(&mut m).what, What::List), "沒改就不存");
        for ok in [true, false] {
            let mut m = opened(at("none", "none", "none"));
            m.edit(|d| d.code = "一".into());
            m.leave();
            let w = want(&mut m);
            assert!(matches!(&w.what, What::Save(_, v) if v["code"] == "一"));
            match ok {
                true => m.got(
                    &w,
                    Ok(Got(Back::Chip(Box::new(chip(
                        "v2",
                        "一",
                        at("none", "none", "none"),
                    ))))),
                ),
                false => m.got(&w, Err(ApiError::Http(502))),
            }
            assert_eq!(m.bad().is_some(), !ok);
            assert!(m.on().is_none() && matches!(want(&mut m).what, What::List));
        }
    }

    #[test]
    fn what_the_server_would_refuse_is_said_here_and_not_sent() {
        let mut m = opened(at("none", "none", "none"));
        m.edit(|d| d.top = "4bit".into());
        assert!(m.saved().unwrap().contains("英文字母開頭") && m.wait().is_none());
        assert!(m.stage(Tab::Sim).can.is_err());
        m.edit(|d| (d.top, d.code) = ("a".into(), "x\n".repeat(MAX_LINES + 1)));
        assert!(m.saved().unwrap().contains("最多 1000 行"));
        m.edit(|d| (d.code, d.clock) = ("字".repeat(MAX_BYTES / 3 + 1), None));
        assert!(m.saved().unwrap().contains("最多 32 KB"));
    }

    #[test]
    fn pokes_stay_sorted_one_per_beat_and_fit_the_pin() {
        let mut m = opened(at("none", "none", "none"));
        assert_eq!(
            m.inputs()
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["d"]
        );
        m.poke(4, "d", 3).unwrap();
        m.poke(1, "d", 15).unwrap();
        m.poke(4, "d", 7).unwrap();
        assert_eq!(
            m.draft().unwrap().pokes,
            [(1, "d".into(), 15), (4, "d".into(), 7)]
        );
        assert_eq!(m.poke(0, "d", 16).unwrap_err(), "d 是 4 位元，最大 15");
        assert!(m.poke(256, "d", 1).is_err() && m.poke(0, "clk", 1).is_err());
        let What::Save(_, body) = want(&mut m).what else {
            panic!()
        };
        assert_eq!(body["pokes"], json!([[1, "d", 15], [4, "d", 7]]));
    }

    /// 跑之前就看得到、同一拍排一組；打的字認得 16 進位
    #[test]
    fn 撥動照拍數分組_值可以打十六進位() {
        let mut m = opened(at("none", "none", "none"));
        m.poke_typed("4", "d", "0xF").unwrap();
        m.poke_typed(" 1 ", "d", "1_0").unwrap();
        assert_eq!(
            m.poke_typed("4", "d", "0x1F").unwrap_err(),
            "d 是 4 位元，最大 15"
        );
        for bad in ["", "-1", "1.5", "0x", "0xG", "0x-1", "0x+1", "+0x1"] {
            assert!(m.poke_typed("1", "d", bad).is_err(), "{bad}");
        }
        assert!(
            m.poke_typed("", "d", "1").is_err() && m.poke_typed("99999999999", "d", "1").is_err()
        );
        m.edit(|d| {
            d.pokes = vec![
                (0, "rst".into(), 1),
                (1, "rst".into(), 0),
                (1, "data".into(), 0xDEAD_BEEF),
                (9, "a".into(), 255),
            ];
        });
        let one = |i: usize, s: &str| (i, s.to_owned());
        assert_eq!(
            m.beats(),
            [
                (0, vec![one(0, "rst = 1")]),
                (1, vec![one(1, "rst = 0"), one(2, "data = 0xDEADBEEF")]),
                (9, vec![one(3, "a = 255")]),
            ]
        );
    }

    #[test]
    fn a_failed_run_says_which_line() {
        let mut m = opened(at("failed", "none", "none"));
        m.tab = Tab::Sim;
        let w = want(&mut m);
        let mut r = run("sim-1", "sim", "failed");
        r.errors = serde_json::from_value(json!([{"line": 3, "text": "syntax error"}])).unwrap();
        m.got(&w, Ok(Got(Back::Run(Box::new(r)))));
        let v = m.stage(Tab::Sim);
        assert_eq!((v.say.as_str(), v.tone), ("沒過：第 3 行要改", Tone::Bad));
        assert_eq!(v.errors, [(3, "syntax error".to_owned())]);
        assert!(v.can.is_ok() && v.old.is_none());
        assert_eq!(m.marks(), [3]);
        assert_eq!(m.faults(), [(3, "syntax error".to_owned())]);
        m.edit(|d| d.code = "改了".into());
        assert_eq!(m.marks(), Vec::<usize>::new());
    }

    #[test]
    fn unsent_words_stay_on_this_device_and_come_back() {
        let dir = std::env::temp_dir().join(format!("nook-mychip-{}", std::process::id()));
        let mut m = opened(at("none", "none", "none"));
        m.edit(|d| d.code = "還沒存".into());
        m.keep(&dir);
        let mut n = opened(at("none", "none", "none"));
        n.restore(&dir);
        assert_eq!(n.draft().unwrap().code, "還沒存");
        assert!(!n.clash() && matches!(want(&mut n).what, What::Save(..)));
        // 送出去了、沒聽到回音就關掉：那邊已經是這份的前一版，不算別台改的
        m.next(0);
        let _ = want(&mut m);
        m.edit(|d| d.code = "還沒存，又多打".into());
        m.keep(&dir);
        for (theirs, clash) in [("還沒存", false), ("別台寫的", true)] {
            let mut n = Mine::default();
            n.enter("c1");
            n.open = Some(Open::new(chip("v5", theirs, json!([]))));
            n.restore(&dir);
            assert_eq!(
                (n.clash(), n.draft().unwrap().code.as_str()),
                (clash, "還沒存，又多打")
            );
        }
        // 存好就拿掉
        let mut n = opened(at("none", "none", "none"));
        n.keep(&dir);
        assert!(!dir.join("mychip/c1.json").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn 回清單以後才存成的_草稿也拿掉_沒存成的留著() {
        let dir = std::env::temp_dir().join(format!("nook-mychip-left-{}", std::process::id()));
        let file = dir.join("mychip/c1.json");
        let ok = |v, code| Ok(Got(Back::Chip(Box::new(chip(v, code, json!([]))))));
        let none = || at("none", "none", "none");
        // 剛打完就返回；存到一半時返回
        for going in [false, true] {
            let mut m = opened(none());
            m.edit(|d| d.code = "這台".into());
            m.keep(&dir);
            let sent = going.then(|| want(&mut m));
            m.leave();
            let w = sent.unwrap_or_else(|| want(&mut m));
            assert!(matches!(w.what, What::Save(..)));
            m.keep(&dir);
            assert!(file.exists(), "還沒存成");
            m.got(&w, Err(ApiError::Http(502)));
            m.keep(&dir);
            assert!(file.exists(), "沒存成");
            m.got(&w, ok("v2", "這台"));
            m.keep(&dir);
            assert!(!file.exists());
        }
        // 存到一半又多打才返回：先存成的是前一份，多打的還在
        let mut m = opened(none());
        m.edit(|d| d.code = "這台".into());
        let w = want(&mut m);
        m.edit(|d| d.code = "這台，又多打".into());
        m.keep(&dir);
        m.leave();
        m.got(&w, ok("v2", "這台"));
        m.keep(&dir);
        assert!(file.exists());
        // 存成以前又打開同一顆，拿到的是舊版：接回來的字不會跟自己存的那版打架
        let mut m = opened(none());
        m.edit(|d| d.code = "這台".into());
        m.keep(&dir);
        let base = m.open.as_ref().unwrap().chip.clone();
        m.leave();
        let w = want(&mut m);
        m.enter("c1");
        m.open = Some(Open::new(base));
        m.restore(&dir);
        m.edit(|d| d.code += "，再打");
        m.got(&w, ok("v2", "這台"));
        m.read(chip("v2", "這台", json!([])));
        assert!(!m.clash());
        assert_eq!(m.draft().unwrap().code, "這台，再打");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn leaving_drops_late_answers_and_new_names_do_not_repeat() {
        let mut m = opened(at("none", "none", "none"));
        m.edit(|d| d.code = "一".into());
        let w = want(&mut m);
        m.leave();
        m.got(&w, Err(ApiError::Http(500)));
        assert!(m.bad().is_none() && m.on().is_none());
        assert_eq!(want(&mut m).what, What::List);
        m.list.chips[0].name = "4 位元計數器".into();
        m.create(Some("counter-4bit"));
        assert_eq!(
            m.todo[0],
            What::New("4 位元計數器 2".into(), Some("counter-4bit".into()))
        );
        m.create(None);
        assert_eq!(m.todo[1], What::New("我的晶片".into(), None));
    }

    /// 給 Natasha 的、除錯印出來的都沒有他寫的字（t9 #1452）
    #[test]
    fn his_words_reach_neither_natasha_nor_the_log() {
        let mut m = opened(at("failed", "ok", "stale"));
        m.edit(|d| (d.name, d.code) = ("祕密計畫".into(), "祕密的寫法".into()));
        let said = m.seen().join("\n");
        assert!(
            said.contains("模擬：沒過") && said.contains("版圖：要重跑"),
            "{said}"
        );
        let w = want(&mut m);
        for s in [said, format!("{w:?}")] {
            assert!(!s.contains("祕密") && !s.contains("原本"), "{s}");
        }
    }

    #[test]
    fn talks_to_the_same_api_the_website_uses() {
        let one = serde_json::to_string(&json!({"id": "c1", "version": "v", "name": "n"})).unwrap();
        let (base, seen) = serve_many(vec![
            reply("200 OK", "", one.as_bytes()),
            reply("200 OK", "", one.as_bytes()),
            reply(
                "202 Accepted",
                "",
                br#"{"id":"r1","status":"queued","stage":"sim"}"#,
            ),
            reply("404 Not Found", "", b"{}"),
        ]);
        let c = client(&base);
        let w = |what| Want { turn: 0, what };
        let go = |what| c.eda_mine(&w(what));
        assert!(go(What::New("n".into(), Some("uart".into()))).is_ok());
        assert!(go(What::Save("c1".into(), json!({"base": "v"}))).is_ok());
        assert!(go(What::Start("c1".into(), Tab::Sim)).is_ok());
        assert!(go(What::Drop("c1".into())).is_ok());
        assert!(go(What::Read("../me".into())).is_err());
        let seen: Vec<String> = seen.join().unwrap();
        for (s, head) in [
            (&seen[0], "post /api/v1/eda/chips "),
            (&seen[1], "put /api/v1/eda/chips/c1 "),
            (&seen[2], "post /api/v1/eda/runs "),
            (&seen[3], "delete /api/v1/eda/chips/c1 "),
        ] {
            assert!(s.starts_with(head), "{s}");
        }
    }
}
