//! 程式練習（#1210）：LLM 課的小題（點積、矩陣乘、softmax…），自己寫 Python，後端在 CPU 沙箱跑、沙箱外判。
//! 題目和進度是 `GET /eda/code`（同晶片頁那支 eda API），送出是 `POST /eda/runs`（flow `code`），
//! 結果是 `GET /eda/runs/{id}` 的 `result`：一句結論、每個檢查對不對、錯在第幾行、像哪種常見錯法。
//! 電腦、手機同一份：送之前先擋（同 [`crate::write::check`]）、送出去和看進度（[`Code::ask`]、[`Code::got`]、
//! 連網在 [`Client::code_step`]）、結果整理成畫面要的（[`Code::view`]）。
//!
//! 他寫的字存在這台（[`save`]、[`saved`]，登出時跟 eda 資料夾一起刪），不寫進 log。[`Code::tell`] 只講題目和結果；
//! 他開著這一題問 Natasha 的那一次，才另外帶上框裡的字（[`crate::natasha::ChipAt::writing`]）。

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use serde_json::Value;

use crate::api::{check_detail, lenient, lenient_one, ApiError, Client, Result};
use crate::eda::{error_text, log_text, safe_name, Worker};
use crate::llm::parts::{Fill, Kept, Parts};
use crate::write::check;

pub const FLOW: &str = "code";
/// 送出去之後隔多久看一次；看了 [`QUICK`] 次還沒好就放慢
const LOOK_MS: (u64, u64) = (700, 3000);
const QUICK: u32 = 45;
/// 看了這麼多次還沒好（約 5 秒，平常 2–6 秒）：說比平常久
const SLOW: u32 = 8;
/// 存在這台的那份最多多大
const KEEP_MAX: usize = 64 * 1024;
static TURN: AtomicU64 = AtomicU64::new(1);

/// 一題（後端 public.json 的 code 欄位；不含答案、隱藏測試）
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Problem {
    pub id: String,
    pub title: String,
    pub task: String,
    /// `def dot(a: list[float], b: list[float]) -> float`
    pub signature: String,
    pub stub: String,
    /// 會測哪些情況（白話）
    #[serde(deserialize_with = "lenient")]
    pub tests: Vec<String>,
    /// 看得到的範例：怎麼叫、應該得到什麼
    #[serde(deserialize_with = "lenient")]
    pub examples: Vec<Example>,
    /// 寫好了接到哪（「注意力的分數 q·k 就是它」）
    pub connects: String,
    /// 可以 import 的、不能用的
    #[serde(deserialize_with = "lenient")]
    pub imports: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    pub ban: Vec<String>,
    /// 一個探針最多跑幾秒
    pub time_s: u32,
    /// 填空、選行、排順序；沒有就只能整段寫
    #[serde(deserialize_with = "lenient_one")]
    pub parts: Option<Parts>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Example {
    pub call: String,
    pub want: String,
}

impl Problem {
    fn ok(&self) -> bool {
        safe_name(&format!("{}.py", self.id)) && !self.title.is_empty()
    }

    /// 題目底下那行小字：可以 import 什麼、不能用什麼
    pub fn rules(&self) -> String {
        let can = if self.imports.is_empty() {
            "不能 import 任何東西".to_owned()
        } else {
            format!("可以 import：{}", self.imports.join("、"))
        };
        match self.ban.is_empty() {
            true => can,
            false => format!("{can}；不能用：{}", self.ban.join("、")),
        }
    }
}

/// 他的進度：過了的題、今天該再寫的題、每題送出幾次
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Progress {
    pub passed: HashMap<String, Value>,
    #[serde(deserialize_with = "lenient")]
    pub again: Vec<String>,
    pub tried: HashMap<String, Value>,
}

/// 清單上那題的記號
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    New,
    Tried,
    /// 過了，今天該再寫一次
    Again,
    Passed,
}

impl Progress {
    pub fn mark(&self, id: &str) -> Mark {
        if self.again.iter().any(|x| x == id) {
            Mark::Again
        } else if self.passed.contains_key(id) {
            Mark::Passed
        } else if self.tried.contains_key(id) {
            Mark::Tried
        } else {
            Mark::New
        }
    }
}

/// `GET /eda/code`
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Board {
    #[serde(deserialize_with = "lenient")]
    pub problems: Vec<Problem>,
    #[serde(deserialize_with = "lenient_one")]
    pub progress: Option<Progress>,
    #[serde(deserialize_with = "lenient_one")]
    pub worker: Option<Worker>,
}

impl Board {
    pub fn problem(&self, id: &str) -> Option<&Problem> {
        self.problems.iter().find(|p| p.id == id)
    }

    pub fn mark(&self, id: &str) -> Mark {
        self.progress.as_ref().map_or(Mark::New, |p| p.mark(id))
    }

    /// 全圖那塊的一句：過了幾題、今天該再寫幾題
    pub fn summary(&self) -> String {
        let n = self.problems.len();
        let done = (self.problems.iter())
            .filter(|p| matches!(self.mark(&p.id), Mark::Passed | Mark::Again))
            .count();
        let again = (self.problems.iter())
            .filter(|p| self.mark(&p.id) == Mark::Again)
            .count();
        let mut s = format!("{n} 題，過了 {done} 題");
        if again > 0 {
            s += &format!("，今天該再寫 {again} 題");
        }
        s
    }
}

/// 一個檢查（探針）的結果；範例和錯的才帶 want、got
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Check {
    /// 怎麼叫的（`dot([1,2],[3,4])`）
    pub show: String,
    pub ok: bool,
    #[serde(deserialize_with = "null_str")]
    pub explain: String,
    pub want: Option<String>,
    pub got: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Mutant {
    pub title: String,
}

/// 判完的結果（沙箱外判的）
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Judged {
    pub ok: bool,
    /// run（試跑範例）、submit（送出）
    #[serde(deserialize_with = "null_str")]
    pub mode: String,
    /// 錯在第幾層（1 讀不懂、2 用了不能用的、3 丟例外、4 形狀、5 nan、6 值、7 改了輸入、8 效率）
    pub layer: Option<u8>,
    /// 錯在他程式的第幾行（從 1 起）
    pub line: Option<usize>,
    #[serde(deserialize_with = "null_str")]
    pub verdict: String,
    #[serde(deserialize_with = "lenient")]
    pub checks: Vec<Check>,
    #[serde(deserialize_with = "lenient_one")]
    pub mutant: Option<Mutant>,
    #[serde(deserialize_with = "null_str")]
    pub stdout: String,
}

/// `GET /eda/runs/{id}`（flow code）要的那幾欄
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Got {
    pub id: String,
    /// queued、running、done、failed、timeout、cancelled
    pub status: String,
    #[serde(deserialize_with = "lenient_one")]
    pub worker: Option<Worker>,
    #[serde(deserialize_with = "lenient_one")]
    pub result: Option<Judged>,
    pub log_tail: Option<String>,
}

impl Got {
    fn active(&self) -> bool {
        matches!(self.status.as_str(), "queued" | "running")
    }
}

fn null_str<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    Ok(Value::deserialize(d)?
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

/// 試跑（只跑看得到的範例）、送出（全部的檢查）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Run,
    Submit,
}

impl Mode {
    fn key(self) -> &'static str {
        match self {
            Mode::Run => "run",
            Mode::Submit => "submit",
        }
    }
}

/// 存在這台的哪裡：`<eda 資料夾>/code/<題號>.py`；題號不是安全的檔名就不存
fn keep_path(dir: &Path, id: &str) -> Option<PathBuf> {
    let name = format!("{id}.py");
    safe_name(&name).then(|| dir.join("code").join(name))
}

/// 他上次在這題寫到哪；沒寫過是 None
pub fn saved(dir: &Path, id: &str) -> Option<String> {
    let s = std::fs::read_to_string(keep_path(dir, id)?).ok()?;
    (s.len() <= KEEP_MAX).then_some(s)
}

/// 記下他寫的（只在這台）；存不了就算了，下次從起頭開始。
/// 跟起頭一樣就不留檔：留了的話，題目之後改起頭，他打開還是舊的
pub fn save(dir: &Path, id: &str, stub: &str, code: &str) {
    let Some(p) = keep_path(dir, id).filter(|_| code.len() <= KEEP_MAX) else {
        return;
    };
    if code == stub {
        let _ = std::fs::remove_file(p);
        return;
    }
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, code);
}

/// 填空那份跟整段寫的分開存：`<題號>.json`
fn fill_path(dir: &Path, id: &str) -> Option<PathBuf> {
    keep_path(dir, id).map(|p| p.with_extension("json"))
}

/// 他上次在這題填到哪；沒填過、讀不懂是 None
pub fn saved_fill(dir: &Path, id: &str) -> Option<Kept> {
    serde_json::from_slice(&std::fs::read(fill_path(dir, id)?).ok()?).ok()
}

pub fn save_fill(dir: &Path, id: &str, kept: &Kept) {
    let (Some(p), Ok(s)) = (fill_path(dir, id), serde_json::to_vec(kept)) else {
        return;
    };
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, s);
}

/// 要做的一步（連網，交給 [`Client::code_step`]）
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    turn: u64,
    what: What,
}

#[derive(Clone, PartialEq)]
enum What {
    Send(String, String, Mode),
    Look(String),
}

/// 不印他寫的字
impl std::fmt::Debug for What {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            What::Send(id, code, m) => {
                write!(f, "Send({id}, {} 字, {m:?})", code.chars().count())
            }
            What::Look(id) => write!(f, "Look({id})"),
        }
    }
}

#[derive(Clone)]
struct Live {
    id: Option<String>,
    code: String,
    mode: Mode,
    status: String,
    worker: Worker,
    looks: u32,
}

/// 畫面上那句是哪種
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Calm,
    Busy,
    Good,
    Bad,
}

/// 畫面要的
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub tone: Tone,
    pub say: String,
    /// 在送、在跑的是哪一種（那顆鈕轉圈，兩顆都不能按）
    pub busy: Option<Mode>,
    /// 結果是照改之前那份跑的
    pub stale: bool,
    /// 每個檢查
    pub checks: Vec<Check>,
    /// 錯在第幾行（從 1 起；改過字就不標）
    pub line: Option<usize>,
    /// 他 print 的
    pub stdout: String,
    /// 跟起頭不一樣（「重來」才有用）
    pub moved: bool,
}

/// 一題寫到哪、送出去的那次跑到哪
#[derive(Clone)]
pub struct Code {
    pub problem: Problem,
    code: String,
    /// 題目挖好洞的那種作答；None 是只能整段寫（題目沒有洞，或沒叫 [`Code::holes`]）
    fill: Option<Fill>,
    /// 有洞的題他切到整段寫
    whole: bool,
    done: Option<(String, Box<Got>)>,
    live: Option<Live>,
    bad: Option<String>,
    turn: u64,
    asking: bool,
}

impl Code {
    /// `kept` 是這台存的那份；沒有就放起頭
    pub fn new(problem: Problem, kept: Option<String>) -> Code {
        let code = kept.unwrap_or_else(|| problem.stub.clone());
        Code {
            problem,
            code,
            fill: None,
            whole: false,
            done: None,
            live: None,
            bad: None,
            turn: 0,
            asking: false,
        }
    }

    /// 開洞那種作答（手機用）：題目沒給、對不上就不開。沒填過、可是整段寫過的（`wrote`），先停在整段寫
    pub fn holes(mut self, kept: Option<Kept>, wrote: bool) -> Code {
        if let Some(p) = self.problem.parts.as_ref().filter(|p| p.ok()) {
            self.whole = kept.as_ref().map_or(wrote, |k| k.whole);
            self.fill = Some(Fill::new(p, &kept.unwrap_or_default()));
        }
        self
    }

    pub fn id(&self) -> &str {
        &self.problem.id
    }

    /// 給 Natasha 的檔名：`M01.py`
    pub fn file(&self) -> String {
        format!("{}.py", self.id())
    }

    /// 整段寫的那份
    pub fn code(&self) -> &str {
        &self.code
    }

    /// 現在用洞作答：題目的洞、他填的
    pub fn filling(&self) -> Option<(&Parts, &Fill)> {
        (self.problem.parts.as_ref().zip(self.fill.as_ref())).filter(|_| !self.whole)
    }

    /// 這題兩種都行（畫面上才有得切）
    pub fn two_ways(&self) -> bool {
        self.fill.is_some()
    }

    /// 用洞的那種作答叫什麼（切換鈕上的字）
    pub fn way(&self) -> &'static str {
        match &self.problem.parts {
            Some(p) if p.ordering() => "排順序",
            Some(p) if p.blanks.iter().all(|b| !b.options.is_empty()) => "選一個",
            _ => "填空",
        }
    }

    /// 要送出去的那份：用洞的是組好的程式
    pub fn program(&self) -> Cow<'_, str> {
        match self.filling() {
            Some((p, f)) => f.program(p).into(),
            None => Cow::Borrowed(&self.code),
        }
    }

    /// 切到整段寫、切回來：兩份各自留著
    pub fn write_whole(&mut self, on: bool) {
        if self.two_ways() && self.whole != on {
            self.whole = on;
            self.bad = None;
        }
    }

    /// 填一格、選一個
    pub fn put(&mut self, blank: usize, s: &str) {
        self.fill_in(|p, f| f.put(p, blank, s));
    }

    /// 排順序：點一行
    pub fn tap(&mut self, line: usize) {
        self.fill_in(|p, f| f.tap(p, line));
    }

    fn fill_in(&mut self, act: impl FnOnce(&Parts, &mut Fill)) {
        if let (Some(p), Some(f), false) = (&self.problem.parts, &mut self.fill, self.whole) {
            act(p, f);
            self.bad = None;
        }
    }

    /// 要存在這台的填空那份；題目沒有洞是 None
    pub fn kept(&self) -> Option<Kept> {
        let (p, f) = self.problem.parts.as_ref().zip(self.fill.as_ref())?;
        Some(f.keep(p, self.whole))
    }

    /// 打了字：換成新的；送不出去的那句是講舊的，收掉
    pub fn edit(&mut self, code: &str) {
        if code != self.code {
            self.code = code.to_owned();
            self.bad = None;
        }
    }

    /// 「重來」：放回起頭；用洞的是清空格子，整段寫的不動
    pub fn reset(&mut self) {
        if self.filling().is_some() {
            return self.fill_in(|_, f| f.clear());
        }
        let stub = self.problem.stub.clone();
        self.edit(&stub);
    }

    /// 試跑或送出；在跑、送之前就擋下的回 false（擋下的原因在 [`Self::view`]）
    pub fn send(&mut self, mode: Mode) -> bool {
        if self.live.is_some() {
            return false;
        }
        let missing = self.filling().and_then(|(p, f)| f.missing(p));
        let code = self.program().into_owned();
        if let Some(e) = missing.or_else(|| check(&code).err()) {
            self.bad = Some(e);
            return false;
        }
        self.bad = None;
        self.turn = TURN.fetch_add(1, Ordering::Relaxed);
        self.asking = false;
        self.live = Some(Live {
            id: None,
            code,
            mode,
            status: String::new(),
            worker: Worker::default(),
            looks: 0,
        });
        true
    }

    /// 不等了；回要取消哪一筆（還沒送到的是 None）
    pub fn stop(&mut self) -> Option<String> {
        self.turn = TURN.fetch_add(1, Ordering::Relaxed);
        self.asking = false;
        self.live.take()?.id
    }

    /// 下一步要做什麼、先等多久（毫秒）；沒有在跑、上一步還沒回來是 None
    pub fn ask(&mut self) -> Option<(Want, u64)> {
        let l = self.live.as_ref().filter(|_| !self.asking)?;
        self.asking = true;
        let (what, ms) = match &l.id {
            None => (
                What::Send(self.problem.id.clone(), l.code.clone(), l.mode),
                0,
            ),
            Some(id) => {
                let ms = if l.looks < QUICK {
                    LOOK_MS.0
                } else {
                    LOOK_MS.1
                };
                (What::Look(id.clone()), ms)
            }
        };
        Some((
            Want {
                turn: self.turn,
                what,
            },
            ms,
        ))
    }

    /// 一步回來了；跑完（不管對錯）回那次是試跑還是送出
    pub fn got(&mut self, want: &Want, got: Result<Got>) -> Option<Mode> {
        if want.turn != self.turn {
            return None;
        }
        self.asking = false;
        let l = self.live.as_mut()?;
        l.looks += 1;
        self.bad = None;
        match got {
            Ok(r) if r.active() => {
                l.id = Some(r.id);
                l.status = r.status;
                if let Some(w) = r.worker {
                    l.worker = w;
                }
                None
            }
            Ok(r) => {
                let (code, mode) = (std::mem::take(&mut l.code), l.mode);
                self.live = None;
                self.done = Some((code, Box::new(r)));
                Some(mode)
            }
            Err(e) if l.id.is_none() => {
                self.live = None;
                self.bad = Some(match e {
                    // 後端說哪裡不行（太長、控制字元、一小時送太多次）：照原話
                    ApiError::Refused(_, d) => d,
                    ApiError::Http(429) => "剛剛送太多次了，等前面的跑完再送".into(),
                    e => format!("沒送成：{}", error_text(&e)),
                });
                None
            }
            Err(e) => {
                l.looks = l.looks.max(QUICK);
                self.bad = Some(format!("讀不到結果（{}），過幾秒自己再試", error_text(&e)));
                None
            }
        }
    }

    pub fn busy(&self) -> bool {
        self.live.is_some()
    }

    fn live_say(l: &Live) -> String {
        match l.status.as_str() {
            "queued" if !l.worker.online || l.worker.busy => format!("排隊中。{}", l.worker.text()),
            "queued" => "排隊中，馬上就輪到".into(),
            _ if l.looks >= SLOW => "比平常久，還在跑：跑太久的那個檢查會自己停掉".into(),
            "running" => "在沙箱裡跑…通常幾秒".into(),
            _ => "送出去了…".into(),
        }
    }

    pub fn view(&self) -> View {
        let mut v = View {
            tone: Tone::Calm,
            say: "「試跑」只跑上面的範例；「送出」跑全部的檢查（含沒給你看的邊界情況）".into(),
            busy: self.live.as_ref().map(|l| l.mode),
            stale: false,
            checks: vec![],
            line: None,
            stdout: String::new(),
            moved: match self.filling() {
                Some((_, f)) => !f.is_empty(),
                None => self.code != self.problem.stub,
            },
        };
        if let Some(m) = self.filling().and_then(|(p, f)| f.missing(p)) {
            v.say = m;
        }
        if let Some((code, r)) = &self.done {
            v.stale = *code != self.program();
            (v.tone, v.say) = verdict(r);
            if let Some(j) = &r.result {
                v.checks = j.checks.clone();
                v.line = j.line.filter(|n| *n > 0 && !v.stale);
                v.stdout = j.stdout.trim_end().to_owned();
            }
        }
        if let Some(l) = &self.live {
            (v.tone, v.say) = (Tone::Busy, Self::live_say(l));
        }
        if let Some(b) = &self.bad {
            (v.tone, v.say) = (Tone::Bad, b.clone());
        }
        v
    }

    /// 給 Natasha 看的：在寫哪一題、結果怎樣。這裡不帶他寫的字
    pub fn tell(&self) -> Vec<String> {
        let p = &self.problem;
        let mut out = vec![format!("他在寫程式練習 {}：{}", p.id, p.title)];
        if !p.task.is_empty() {
            out.push(format!("題目：{}", p.task));
        }
        if !p.signature.is_empty() {
            out.push(format!("要寫的函式：{}", p.signature));
        }
        if let Some((p, _)) = self.filling() {
            let how = if p.ordering() {
                "把打散的行排成順序"
            } else {
                "填空，___ 是還沒填的"
            };
            out.push(format!("作答方式：{how}"));
        }
        out.push(format!("現在：{}", self.view().say));
        crate::natasha::fold(out)
    }
}

/// 跑完的那筆：一句結論
fn verdict(r: &Got) -> (Tone, String) {
    match (r.status.as_str(), &r.result) {
        ("done", Some(j)) if j.ok => (Tone::Good, j.verdict.clone()),
        ("done", Some(j)) if !j.verdict.is_empty() => (Tone::Bad, j.verdict.clone()),
        ("done", _) => (Tone::Bad, "跑完了，可是沒拿到判題結果，再送一次".into()),
        ("failed", _) => {
            let log = r.log_tail.as_deref().unwrap_or_default();
            // 後端自己的話寫在 [worker] 那行
            let worker = (log.lines().rev()).find_map(|l| l.trim().strip_prefix("[worker]"));
            match worker {
                Some(w) => (Tone::Bad, format!("沒跑成：{}", log_text(w).trim())),
                None => (Tone::Bad, "沒跑成，再送一次".into()),
            }
        }
        ("timeout", _) => (
            Tone::Bad,
            "跑太久，先停掉了：看看有沒有停不下來的迴圈".into(),
        ),
        ("cancelled", _) => (Tone::Calm, "這次停掉了，改好再送".into()),
        (s, _) => (Tone::Bad, format!("沒跑成（{s}）")),
    }
}

impl Client {
    /// 程式練習的題目和他的進度
    pub fn code_board(&self) -> Result<Board> {
        self.get_json("/api/v1/eda/code", &[])
    }

    /// 送出去，或看跑到哪；POST 的 4xx 帶 detail 時是 [`ApiError::Refused`]（字照後端的寫）
    pub fn code_step(&self, want: &Want) -> Result<Got> {
        match &want.what {
            What::Send(id, code, mode) => {
                let body = serde_json::json!({ "design": id, "flow": FLOW, "code": code, "mode": mode.key() });
                (check_detail(self.post("/api/v1/eda/runs", &body)?)?.body_mut())
                    .read_json()
                    .map_err(Into::into)
            }
            What::Look(id) => {
                crate::links::safe_id(id)?;
                self.get_json(&format!("/api/v1/eda/runs/{id}"), &[])
            }
        }
    }
}

/// 讀進來的題目：壞的（沒題號、題號不能當檔名、沒標題）略過
pub fn clean(mut b: Board) -> Board {
    b.problems.retain(Problem::ok);
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};

    // mutation：program 不看 filling → 送的是起頭；write_whole 清掉格子 → 切回來變空的；view 不比 program → stale 不會變
    #[test]
    fn 用洞作答_送的是組好的程式_切到整段寫各留各的() {
        use crate::llm::parts::tests::{blanks, order};
        let p = Problem {
            id: "M03".into(),
            title: "softmax".into(),
            stub: "def softmax(x):\n    ...\n".into(),
            parts: Some(blanks()),
            ..Default::default()
        };
        assert!(
            !Code::new(p.clone(), None).two_ways(),
            "沒開的（電腦版）照舊"
        );
        let mut c = Code::new(p.clone(), None).holes(None, false);
        assert!(c.two_ways() && c.filling().is_some());
        assert_eq!(c.view().say, "還有 2 格沒填");
        assert!(!c.send(Mode::Run));
        assert_eq!((c.view().tone, c.view().moved), (Tone::Bad, false));
        c.put(0, "x - x.max()");
        c.put(1, "e");
        assert!(c.view().moved && c.view().tone == Tone::Calm);
        let full = "def softmax(x):\n    z = x - x.max()\n    return e\n";
        assert_eq!(c.program(), full);
        assert!(c.send(Mode::Submit));
        let (w, _) = c.ask().unwrap();
        assert!(matches!(&w.what, What::Send(id, s, _) if id == "M03" && s == full));
        let r = got(
            serde_json::json!({"id": "r", "status": "done", "result": {"ok": false, "verdict": "錯", "line": 3}}),
        );
        assert_eq!(c.got(&w, Ok(r)), Some(Mode::Submit));
        assert_eq!((c.view().line, c.view().stale), (Some(3), false));
        assert!(c.tell().iter().any(|s| s.starts_with("作答方式：填空")));
        // 整段寫的是另一份：結果是照格子那份跑的，標成舊的
        c.write_whole(true);
        assert_eq!(c.program(), p.stub.as_str());
        assert!(c.view().stale && !c.view().moved);
        c.put(0, "切走時不收");
        c.edit("def softmax(x):\n    return x\n");
        let dir = std::env::temp_dir().join(format!("nook-holes-{}", std::process::id()));
        save_fill(&dir, "M03", &c.kept().unwrap());
        save_fill(&dir, "../x", &c.kept().unwrap());
        c.write_whole(false);
        assert_eq!(c.program(), full);
        c.reset();
        assert!(!c.view().moved);
        assert_eq!(c.code(), "def softmax(x):\n    return x\n", "重來只清格子");
        // 再開：停在上次那種，格子都在
        let mut c = Code::new(p.clone(), None).holes(saved_fill(&dir, "M03"), true);
        assert!(c.filling().is_none());
        c.write_whole(false);
        assert_eq!(c.program(), full);
        assert!(saved_fill(&dir, "M01").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
        // 整段寫過、沒填過的先停在整段寫；洞對不上的題目照舊
        assert!(Code::new(p.clone(), Some("x".into()))
            .holes(None, true)
            .filling()
            .is_none());
        let mut bad = p.clone();
        bad.parts.as_mut().unwrap().template = "沒有洞".into();
        assert!(!Code::new(bad, None).holes(None, false).two_ways());
        let ord = Problem {
            parts: Some(order()),
            ..p
        };
        let mut c = Code::new(ord, None).holes(None, false);
        assert!(!c.send(Mode::Run));
        assert_eq!(c.way(), "排順序");
        c.tap(1);
        assert!(c.send(Mode::Run));
    }

    const STUB: &str = "def dot(a, b):\n    total = 0.0\n    ...\n    return total\n";
    const MINE: &str = "def dot(a, b):\n    return sum(x * y for x, y in zip(a, b))  # 祕密\n";

    /// 正式站 GET /eda/code 回的樣子（M01 照抄，多一個壞的）
    fn board() -> Board {
        clean(
            serde_json::from_value(serde_json::json!({
                "problems": [
                    {"lang": "python", "entry": ["dot"], "stage": "M", "id": "M01", "title": "點積（純 Python）",
                     "task": "兩個一樣長的 list，對應位置相乘再全部加起來。", "signature": "def dot(a: list[float], b: list[float]) -> float",
                     "stub": STUB, "tests": ["小例子", "空的 list"], "imports": [], "ban": [], "uses": [], "slot": null,
                     "model": [], "time_s": 5, "phone": "fill", "connects": "注意力的分數 q·k 就是它。",
                     "examples": [{"call": "dot([1, 2, 3], [4, 5, 6])", "want": "32"}, "壞的"]},
                    {"id": "M03", "title": "softmax", "imports": ["numpy"], "ban": ["scipy"], "stub": "def softmax(x):\n    ...\n"},
                    {"id": "../x", "title": "壞的"},
                    {"id": "M09"}
                ],
                "progress": {"passed": {"M03": {"sha": "a", "at": "2026-12-25"}}, "again": ["M03"], "tried": {"M01": 2}},
                "worker": {"online": true, "busy": false, "reason": ""}
            }))
            .unwrap(),
        )
    }

    fn got(json: serde_json::Value) -> Got {
        serde_json::from_value(json).unwrap()
    }

    fn ran(c: &mut Code, mode: Mode, last: serde_json::Value) {
        assert!(c.send(mode));
        let (a, ms) = c.ask().unwrap();
        assert_eq!(ms, 0);
        assert!(
            matches!(&a.what, What::Send(id, s, m) if id == "M01" && s == c.code() && *m == mode)
        );
        assert_eq!(c.view().busy, Some(mode));
        let q =
            got(serde_json::json!({"id": "r1", "status": "queued", "worker": {"online": true}}));
        assert_eq!(c.got(&a, Ok(q)), None);
        assert_eq!(c.view().say, "排隊中，馬上就輪到");
        let (a, ms) = c.ask().unwrap();
        assert_eq!((&a.what, ms), (&What::Look("r1".into()), LOOK_MS.0));
        assert!(c.ask().is_none(), "上一步還沒回來");
        // 機器忙著時不能說「馬上就輪到」：照後端給的原因講
        let busy = serde_json::json!({"id": "r1", "status": "queued",
            "worker": {"online": true, "busy": true, "reason": "主機忙（load 高）"}});
        assert_eq!(c.got(&a, Ok(got(busy))), None);
        assert_eq!(c.view().say, "排隊中。模擬機忙：主機忙（load 高）");
        let (a, _) = c.ask().unwrap();
        assert_eq!(c.got(&a, Ok(got(last))), Some(mode));
        assert!(!c.busy());
    }

    #[test]
    fn 題目和進度讀得懂_壞的略過() {
        let b = board();
        assert_eq!(b.problems.len(), 2);
        let p = b.problem("M01").unwrap();
        assert_eq!(p.examples.len(), 1);
        assert_eq!(p.examples[0].want, "32");
        assert_eq!(p.rules(), "不能 import 任何東西");
        assert_eq!(
            b.problem("M03").unwrap().rules(),
            "可以 import：numpy；不能用：scipy"
        );
        assert_eq!(
            (b.mark("M01"), b.mark("M03"), b.mark("M02")),
            (Mark::Tried, Mark::Again, Mark::New)
        );
        assert_eq!(b.summary(), "2 題，過了 1 題，今天該再寫 1 題");
        let empty: Board = serde_json::from_str(r#"{"problems": 3, "progress": "x"}"#).unwrap();
        assert_eq!((empty.problems.len(), empty.mark("M01")), (0, Mark::New));
    }

    #[test]
    fn 試跑對了_送出全對() {
        let p = board().problem("M01").unwrap().clone();
        let mut c = Code::new(p, Some(MINE.into()));
        assert!(c.view().moved);
        ran(
            &mut c,
            Mode::Run,
            serde_json::json!({"id": "r1", "status": "done", "mode": "run",
            "result": {"ok": true, "mode": "run", "layer": null, "verdict": "範例 3 個都對了：按「送出」跑全部的檢查",
                       "checks": [{"probe": "p1", "show": "dot([1, 2, 3], [4, 5, 6])", "ok": true, "layer": null, "explain": "", "line": null, "want": "32", "got": "32"}],
                       "mutant": null, "perf": {"ms": 1.2, "probes": 3}, "stdout": "hi\n"}}),
        );
        let v = c.view();
        assert_eq!(v.tone, Tone::Good);
        assert!(v.say.starts_with("範例 3 個都對了"));
        assert_eq!((v.checks.len(), v.stdout.as_str(), v.line), (1, "hi", None));
        ran(
            &mut c,
            Mode::Submit,
            serde_json::json!({"id": "r2", "status": "done",
            "result": {"ok": true, "mode": "submit", "verdict": "全對！6 個檢查都過了。", "checks": []}}),
        );
        assert_eq!(
            (c.view().tone, c.view().say.as_str()),
            (Tone::Good, "全對！6 個檢查都過了。")
        );
        c.edit("def dot(a, b):\n    pass\n");
        assert!(c.view().stale);
        c.reset();
        assert_eq!((c.code(), c.view().moved), (STUB, false));
    }

    #[test]
    fn 錯了照後端那句_標第幾行_改了字就不標() {
        let p = board().problem("M01").unwrap().clone();
        let mut c = Code::new(p, Some(MINE.into()));
        ran(
            &mut c,
            Mode::Submit,
            serde_json::json!({"id": "r1", "status": "done",
            "result": {"ok": false, "mode": "submit", "layer": 3, "line": 2,
                       "verdict": "跟「沒檢查長度」這種常見錯法一模一樣：長度不一樣時沒丟 ValueError",
                       "checks": [{"show": "dot([1, 2], [1, 2, 3])", "ok": false, "layer": 6, "explain": "這種輸入要丟 ValueError，你回了 5", "want": "丟 ValueError", "got": "5"},
                                  {"show": "隱藏", "ok": true, "explain": null}],
                       "mutant": {"id": "zip_no_check", "title": "沒檢查長度"}}}),
        );
        let v = c.view();
        assert_eq!(v.tone, Tone::Bad);
        assert!(v.say.contains("沒檢查長度"));
        assert_eq!(v.line, Some(2));
        assert_eq!(v.checks[0].got.as_deref(), Some("5"));
        assert_eq!(v.checks[1].explain, "");
        c.edit("x");
        assert_eq!(c.view().line, None, "改過字行號可能對不上");
    }

    #[test]
    fn 沒跑成_跑太久_停掉() {
        let p = board().problem("M01").unwrap().clone();
        for (last, want) in [
            (
                serde_json::json!({"id": "r", "status": "failed", "log_tail": "x\n[worker] 沙箱起不來\n"}),
                "沒跑成：沙箱起不來",
            ),
            (
                serde_json::json!({"id": "r", "status": "failed"}),
                "沒跑成，再送一次",
            ),
            (
                serde_json::json!({"id": "r", "status": "done", "result": "壞的"}),
                "跑完了，可是沒拿到判題結果，再送一次",
            ),
            (
                serde_json::json!({"id": "r", "status": "timeout"}),
                "跑太久，先停掉了：看看有沒有停不下來的迴圈",
            ),
        ] {
            let mut c = Code::new(p.clone(), Some(MINE.into()));
            ran(&mut c, Mode::Submit, last);
            assert_eq!(c.view().say, want);
        }
        let mut c = Code::new(p, Some(MINE.into()));
        assert!(c.send(Mode::Run));
        let (a, _) = c.ask().unwrap();
        assert_eq!(c.stop(), None, "還沒送到");
        assert_eq!(
            c.got(
                &a,
                Ok(got(serde_json::json!({"id": "r", "status": "done"})))
            ),
            None,
            "停掉後晚回來的丟掉"
        );
        assert!(!c.busy());
        // 按「不等了」後馬上再送：前一次晚回來不能算成這一次的
        assert!(c.send(Mode::Run));
        let (first, _) = c.ask().unwrap();
        c.stop();
        assert!(c.send(Mode::Submit));
        let (now, _) = c.ask().unwrap();
        let late = got(serde_json::json!({"id": "r", "status": "done"}));
        assert_eq!(c.got(&first, Ok(late)), None);
        assert_eq!(c.view().busy, Some(Mode::Submit), "這一次還在跑");
        let q = got(serde_json::json!({"id": "r2", "status": "queued"}));
        assert_eq!(c.got(&now, Ok(q)), None);
        assert!(c.busy());
    }

    #[test]
    fn 送之前先擋_後端拒收照原話() {
        let p = board().problem("M01").unwrap().clone();
        let mut c = Code::new(p, None);
        c.edit(" \n");
        assert!(!c.send(Mode::Submit));
        assert_eq!(c.view().say, "框裡還沒有東西，寫好再送");
        c.edit(MINE);
        assert!(c.send(Mode::Submit));
        assert!(!c.send(Mode::Run), "在跑不能再送");
        let (a, _) = c.ask().unwrap();
        c.got(
            &a,
            Err(ApiError::Refused(429, "這個帳號一小時內送太多次了".into())),
        );
        assert_eq!(
            (c.view().tone, c.view().say.as_str()),
            (Tone::Bad, "這個帳號一小時內送太多次了")
        );
        assert!(!c.busy());
    }

    #[test]
    fn 給_natasha_的不帶他寫的字() {
        let p = board().problem("M01").unwrap().clone();
        let c = Code::new(p, Some(MINE.into()));
        let t = c.tell().join("\n");
        assert!(t.contains("M01") && t.contains("點積") && !t.contains("祕密"));
        assert!(
            !format!("{:?}", What::Send("M01".into(), MINE.into(), Mode::Run)).contains("祕密")
        );
    }

    #[test]
    fn 存在這台_題號怪的不存() {
        let dir = std::env::temp_dir().join(format!("nook-code-{}", std::process::id()));
        save(&dir, "M01", "", MINE);
        assert_eq!(saved(&dir, "M01").as_deref(), Some(MINE));
        save(&dir, "../x", "", MINE);
        assert!(!dir.join("x.py").exists());
        assert_eq!(saved(&dir, "../x"), None);
        assert_eq!(saved(&dir, "M02"), None);
        // 只動了格子、整段沒寫過（或按了重來）：不留起頭，題目改起頭才看得到新的
        save(&dir, "M01", MINE, MINE);
        assert_eq!(saved(&dir, "M01"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 連網_題目_送出帶_mode_看結果() {
        let json = |code: &str, body: &str| {
            let ct = "Content-Type: application/json\r\n";
            reply(code, ct, body.as_bytes())
        };
        let (base, asked) = serve_many(vec![
            json(
                "200 OK",
                r#"{"problems": [{"id": "M01", "title": "點積", "stub": "x"}], "progress": {"passed": {}, "again": [], "tried": {}}}"#,
            ),
            json("202 Accepted", r#"{"id": "r-1", "status": "queued"}"#),
            json(
                "200 OK",
                r#"{"id": "r-1", "status": "done", "result": {"ok": true, "verdict": "全對"}}"#,
            ),
            json(
                "422 Unprocessable Entity",
                r#"{"detail": "太長了：最多 300 行、8 KB"}"#,
            ),
        ]);
        let c = client(&base);
        assert_eq!(c.code_board().unwrap().problems[0].id, "M01");
        let send = Want {
            turn: 1,
            what: What::Send("M01".into(), "x".into(), Mode::Run),
        };
        assert_eq!(c.code_step(&send).unwrap().id, "r-1");
        let look = Want {
            turn: 1,
            what: What::Look("r-1".into()),
        };
        assert!(c.code_step(&look).unwrap().result.unwrap().ok);
        assert!(
            matches!(c.code_step(&send), Err(ApiError::Refused(422, d)) if d.starts_with("太長了"))
        );
        let bad = Want {
            turn: 1,
            what: What::Look("../x".into()),
        };
        assert!(c.code_step(&bad).is_err());
        let h = asked.join().unwrap();
        assert!(h[0].starts_with("get /api/v1/eda/code "), "{h:?}");
        assert!(h[1].starts_with("post /api/v1/eda/runs "));
        let body: serde_json::Value =
            serde_json::from_str(&h[1][h[1].find('{').unwrap()..]).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"design": "M01", "flow": "code", "code": "x", "mode": "run"})
        );
        assert!(h[2].starts_with("get /api/v1/eda/runs/r-1 "));
    }
}
