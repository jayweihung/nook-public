//! 跟 Natasha 的一串對話（qt-app、Nook 共用）：送一句、她寫到哪、收尾、停下、斷線再試。這裡不連網、沒有金鑰、不記 log。
//!
//! 後端是 `/knowledge/agents/chief` 那五支。畫面一串一個 [`Talk`]：照 [`Talk::next`] 說的，在背景把 [`Do::call`] 送出去，
//! 回來的用 [`Do::read`] 讀好交回 [`Talk::got`]，跑到 [`Next::Idle`] 為止。連線由 App 給，每一件要送時才去拿，
//! 不要一開始拿一次就一直用（Nook 換到本機檔時靠這個不連後端）。
//!
//! 她同一時間只回一句。連說兩句時哪一句先回由後端定：說完重讀整串，跟著它給的那一句，回完再重讀接下一句。
//! 她正在寫的字（[`Talk::writing`]）裡的連結和圖不能點；存好的那則（[`Talk::lines`]）只有 [`Line::sources`] 能點。

pub mod hold;
pub mod trail;
pub mod typing;

pub use hold::{go_on_only, hold_only};
use serde::Deserialize;
use serde_json::{json, Value};

/// 一句最多幾個字（後端 SAY_MAX）；圈起來的那段也是
pub const SAY_MAX: usize = 2000;
/// 排不進去：她下次醒來才回
pub const LATER: &str = "她現在沒辦法馬上回，晚一點會回在這裡";
pub const NO_REPLY: &str = "她這次沒有回出來，再問一次試試";
const GONE: &str = "這一句已經不在了";
const LOST: &str = "暫時讀不到她寫到哪，會自己再試";

const PATH: &str = "/knowledge/agents/chief";
const NATASHA: &str = "manager.chief";
/// 任務結果那幾則是 kit 放的（#1303）
const KIT: &str = "kit";
/// 被額度擋住時慢慢問；讀不到隔一下再試（她在寫時多久問一次在 [`typing::ask_again`]）
const PAUSED_EVERY: i64 = 30_000;
const RETRY: i64 = 5_000;
/// 在等她晚點回的時候，畫面開著多久重讀一次
const LOOK_EVERY: i64 = 30_000;
/// 多久沒讀，他正要說話時再讀一次（後端讀過算開著 10 分鐘）
const SOON: i64 = 5 * 60_000;

/// 出處
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Source {
    pub url: String,
    #[serde(default)]
    title: Option<String>,
}

impl Source {
    /// 標題，沒有就寫網站名
    pub fn label(&self) -> String {
        let t = self.title.as_deref().map(str::trim).unwrap_or_default();
        if !t.is_empty() {
            return t.into();
        }
        let rest = self.url.split_once("//").map_or(&*self.url, |x| x.1);
        rest.split('/').next().unwrap_or(rest).into()
    }
}

/// 她寫到手寫板上的，後端給的原樣。印出來（Debug）只有幾個記號，不印她寫的字和公式（#1300）
#[derive(Clone, PartialEq, Deserialize)]
#[serde(transparent)]
struct Board(Box<Value>);

impl std::fmt::Debug for Board {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = self.0["marks"].as_array().map_or(0, Vec::len);
        write!(f, "Board({n} 個記號)")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Line {
    pub id: i64,
    from: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    sources: Option<Vec<Source>>,
    /// 問的時候圈起來的那段
    #[serde(default)]
    pub selection: Option<String>,
    /// 誰放的（[`Line::result`] 才用：哪一格）
    #[serde(default)]
    pub from_label: Option<String>,
    /// 任務做到哪（[`Line::result`] 才有）：reply、done、returned，不認得的照字串留著
    #[serde(default)]
    pub state: Option<String>,
    /// 哪張任務卡（[`Line::result`] 才有）
    #[serde(default)]
    pub task: Option<i64>,
    /// 他那句附的圖（[`Line::pictured`]）
    #[serde(default)]
    attachments: Option<Vec<Value>>,
    /// 她那則寫到手寫板上的（[`Talk::board`]）
    #[serde(default)]
    board: Option<Board>,
}

impl Line {
    pub fn hers(&self) -> bool {
        self.from == NATASHA
    }

    /// 交出去的任務的結果、那一格回的話（#1303）：不是她說的，也不是他說的，畫成一行結果
    pub fn result(&self) -> bool {
        self.from == KIT
    }

    /// 他說的
    pub fn his(&self) -> bool {
        !self.hers() && !self.result()
    }

    /// 附了圖（手寫板）
    pub fn pictured(&self) -> bool {
        self.attachments.iter().flatten().next().is_some()
    }

    /// 能點的出處：只收 https
    pub fn sources(&self) -> impl Iterator<Item = &Source> {
        (self.sources.iter().flatten()).filter(|s| s.url.starts_with("https://"))
    }
}

#[derive(Debug, Deserialize)]
pub struct Chat {
    #[serde(default)]
    chat: Vec<Line>,
    #[serde(default)]
    live: Option<Job>,
}

#[derive(Debug, Deserialize)]
struct Job {
    job: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct Said {
    id: i64,
    /// None：排不進去
    job: Option<i64>,
}

/// 她寫到哪
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Live {
    #[serde(default)]
    status: String,
    #[serde(default)]
    partial: String,
    #[serde(default)]
    searching: Option<Vec<String>>,
    #[serde(default)]
    reading: Option<Vec<String>>,
    #[serde(default)]
    paused: Option<Paused>,
    /// 她在做什麼（「在看你的問題」）；舊的後端沒有
    #[serde(default)]
    doing: Option<String>,
    /// 寫到哪的記號：下次帶去，有新字才回；不會等的後端沒有
    #[serde(default)]
    rev: Option<String>,
    /// 念到 partial 哪裡換什麼語氣（[`mood_at`]）
    #[serde(default)]
    moods: Option<Vec<MoodAt>>,
    /// 她寫到手寫板上的，每次給整份（[`Talk::board`]）
    #[serde(default)]
    board: Option<Board>,
}

/// 人物的語氣從原文第 `at` 個字（不是 byte）起換成 `mood`，到下一筆為止；None 是平常的臉（#1043）
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct MoodAt {
    pub at: usize,
    #[serde(default)]
    pub mood: Option<String>,
}

/// 從 `text` 第 `byte` 個位元組起的那句用什麼語氣。前面的條列記號、空白、括號不算字，語氣標在它們後面也算這句的
pub fn mood_at(moods: &[MoodAt], text: &str, byte: usize) -> Option<String> {
    let rest = text.get(byte..)?;
    let first = byte + rest.find(char::is_alphanumeric).unwrap_or(0);
    let n = text[..first].chars().count();
    moods.iter().rev().find(|m| m.at <= n)?.mood.clone()
}

/// 人物現在的樣子（不念出來，嘴跟著字長）
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Face {
    #[default]
    Idle,
    /// 用講的：在聽他說
    Listening,
    Thinking,
    /// 正在寫的那句和它的語氣；字停下來等後端時是空的（嘴閉著）
    Speaking(String, Option<String>),
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
struct Paused {
    #[serde(default)]
    words: String,
}

impl Live {
    fn writing(&self) -> bool {
        matches!(&*self.status, "pending" | "running")
    }

    fn paused(&self) -> Option<&str> {
        (self.paused.as_ref())
            .map(|p| &*p.words)
            .filter(|w| !w.is_empty())
    }

    /// 下面那行小字：暫停中（後端寫好的字）、在查什麼、還沒開口
    fn doing(&self) -> String {
        if let Some(w) = self.paused() {
            return w.into();
        }
        let look: Vec<&str> = (self.searching.iter().flatten())
            .chain(self.reading.iter().flatten())
            .map(String::as_str)
            .collect();
        match (look.is_empty(), self.partial.trim().is_empty()) {
            (false, _) => format!("在查：{}", look.join("、")),
            (_, true) => match self.doing.as_deref().map(str::trim) {
                Some(d) if !d.is_empty() => format!("{d}…"),
                _ => "在想…".into(),
            },
            _ => String::new(),
        }
    }
}

/// 要送的一句
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    text: String,
    selection: Option<String>,
    topic: String,
    context: Value,
    board: i64,
}

/// 頭尾空白拿掉、最多 `max` 個字；沒有字是 None
pub fn cut(s: &str, max: usize) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.chars().take(max).collect())
}

impl Ask {
    /// 沒打字、太長回一句原因。在哪一串、在看什麼用 [`Ask::at`] 補
    pub fn new(text: &str, selection: Option<&str>) -> Result<Ask, String> {
        let text = text.trim();
        match text.chars().count() {
            0 => return Err("先打要問的話".into()),
            n if n > SAY_MAX => return Err(format!("一句最多 {SAY_MAX} 字，現在 {n} 字")),
            _ => {}
        }
        Ok(Ask {
            text: text.into(),
            selection: selection.and_then(|s| cut(s, SAY_MAX)),
            topic: String::new(),
            context: Value::Null,
            board: 0,
        })
    }

    pub fn at(self, topic: &str, context: Value) -> Ask {
        Ask {
            topic: topic.into(),
            context,
            ..self
        }
    }

    /// 帶著手寫板問：App 自己編的號碼，送的時候照它找是哪一份。圖怎麼傳、板子長怎樣這裡不管
    pub fn with_board(self, no: i64) -> Ask {
        Ask { board: no, ..self }
    }

    /// 0：沒帶
    pub fn board(&self) -> i64 {
        self.board
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn selection(&self) -> Option<&str> {
        self.selection.as_deref()
    }
}

/// 要在背景跑的一件；數字是哪一句（job）
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    Load,
    Say(Ask),
    /// 帶上次的 `rev`：後端等到有新字才回
    Live(i64, Option<String>),
    Finish(i64),
    Stop(i64),
}

#[derive(Debug)]
pub enum Got {
    Chat(Chat),
    Said(Said),
    Live(Live),
    /// 收好了、停下了
    Done,
}

/// 一次要求：`body` 是 None 用 GET，有就 POST
#[derive(Debug, PartialEq)]
pub struct Call {
    pub path: String,
    pub body: Option<Value>,
}

impl Do {
    /// `topic`：重讀哪一串
    pub fn call(&self, topic: &str) -> Call {
        let (path, body) = match self {
            // 只要這兩塊；後端看到 live 就知道他打開對話了，先叫醒她（#1253）
            Do::Load => (format!("?topic={topic}&fields=chat,live"), None),
            Do::Live(j, rev) => {
                let q = typing::hold(rev.as_deref()).into_iter();
                let q: Vec<String> = q.map(|(k, v)| format!("{k}={v}")).collect();
                let q = if q.is_empty() {
                    String::new()
                } else {
                    format!("?{}", q.join("&"))
                };
                (format!("/live/{j}{q}"), None)
            }
            Do::Say(a) => (
                "/say".into(),
                Some(json!({"text": a.text, "topic": a.topic, "context": a.context})),
            ),
            Do::Finish(j) => (format!("/live/{j}/finish"), Some(json!({}))),
            Do::Stop(j) => (format!("/live/{j}/interrupt"), Some(json!({}))),
        };
        Call {
            path: format!("{PATH}{path}"),
            body,
        }
    }

    pub fn read(&self, v: Value) -> serde_json::Result<Got> {
        match self {
            Do::Load => serde_json::from_value(v).map(Got::Chat),
            Do::Live(..) => serde_json::from_value(v).map(Got::Live),
            Do::Say(_) => serde_json::from_value(v).map(Got::Said),
            Do::Finish(_) | Do::Stop(_) => Ok(Got::Done),
        }
    }
}

/// 沒成；字是給人看的原因
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    /// 404：那一句不在了
    Gone,
    /// 沒權限（金鑰被收回、重新連結過）：不再試
    Refused(String),
    /// 連不上、逾時、5xx：讀的會再試
    Lost(String),
}

impl Fail {
    fn why(&self) -> &str {
        match self {
            Fail::Gone => GONE,
            Fail::Refused(w) | Fail::Lost(w) => w,
        }
    }
}

/// 只有英數字、`.`、`-`、`_` 的才放進網址
fn rev_ok(r: &str) -> bool {
    !r.is_empty()
        && r.len() <= 40
        && (r.chars()).all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
}

/// 接下來做什麼
#[derive(Debug, PartialEq)]
pub enum Next {
    /// 在背景跑，結果帶著這個號碼交回 [`Talk::got`]
    Do(u32, Do),
    /// 過一下再問
    Wait,
    /// 沒事了，迴圈可以結束；開著畫面、送一句之後再跑起來
    Idle,
}

/// 一串對話
#[derive(Debug, Clone, Default)]
pub struct Talk {
    lines: Vec<Line>,
    /// 讀過了；`loaded_at` 上次讀到的時間
    loaded: bool,
    loaded_at: i64,
    /// 要重讀整串；畫面開著才讀
    stale: bool,
    open: bool,
    /// 在送的那句
    ask: Option<Ask>,
    /// 她正在回的
    job: Option<i64>,
    live: Live,
    /// 寫完了等收尾、按了停下
    end: bool,
    stop: bool,
    /// 剛收完尾：重讀回來要看她有沒有回
    ended: bool,
    /// 讀不到、沒回成的那句
    note: Option<String>,
    /// 沒送成的那句和原因：重讀後發現其實有收到就拿掉
    unsent: Option<(Ask, String)>,
    /// 在背景跑的那件：號碼、是不是寫入
    out: Option<(u32, bool)>,
    seq: u32,
    /// 那件什麼時候送的
    asked: i64,
    /// 最後那句什麼時候送的：等她開口時數秒；重開 App 才讀到的不知道
    since: Option<i64>,
    due: i64,
    /// 畫面長到她寫的第幾個 byte、上次長是什麼時候
    shown: usize,
    grew: i64,
    /// 寫完了、畫面還沒長完的那則
    tail: Option<Tail>,
    /// 送成功的最後一句的 id：畫面看到它變了就清空輸入框
    sent: i64,
}

/// 寫完的那則接著長完，不一次跳出整則（#1253）。長完之前 [`Talk::lines`] 不給它
#[derive(Debug, Clone, Default)]
struct Tail {
    /// 存好的那則；還沒重讀回來是 None，先留著寫到的字
    id: Option<i64>,
    text: String,
    shown: usize,
    /// 還沒讀回來時下面那行小字
    doing: String,
    moods: Vec<MoodAt>,
}

impl Talk {
    /// 每次畫都叫（面板開著）：剛打開、還沒讀過、在等她晚點回的就去讀。回要不要跑迴圈
    pub fn look(&mut self, now: i64) -> bool {
        if !std::mem::replace(&mut self.open, true) {
            (self.stale, self.due) = (true, 0);
        }
        let waiting = self.job.is_none() && self.said().is_some_and(Line::his);
        if !self.loaded && self.note.is_none()
            || waiting && !self.stale && now - self.loaded_at > LOOK_EVERY
        {
            self.stale = true;
        }
        self.stale || self.job.is_some() || self.tail.is_some()
    }

    /// 面板收起來：她在寫的照樣收完尾，整串等下次打開再讀
    pub fn close(&mut self) {
        (self.open, self.tail) = (false, None);
    }

    pub fn retry(&mut self) {
        (self.note, self.stale, self.due) = (None, true, 0);
    }

    /// 他正要說話（開始打字、按麥克風）：一陣子沒讀就再讀一次，後端看到就先叫醒她，第一句少等（#1253）
    pub fn soon(&mut self, now: i64) {
        self.stale |= self.job.is_none() && now - self.loaded_at > SOON;
    }

    /// 送一句；上一句還在送就不收。她已經開口了就先打斷（寫到的後端會留），還在想、在查的不打斷，她照順序回
    pub fn say(&mut self, a: Ask) -> bool {
        let ok = self.ask.is_none();
        if ok {
            self.cut_in();
            self.show_all();
            (self.ask, self.note, self.unsent) = (Some(a), None, None);
        }
        ok
    }

    /// 停下她正在回的
    pub fn stop(&mut self) {
        self.stop = self.job.is_some();
        self.show_all();
    }

    /// 存好的那則不慢慢長了，整則給他看；還沒讀回來的先留著寫到的字
    fn show_all(&mut self) {
        self.tail = self.tail.take().filter(|t| t.id.is_none());
    }

    /// 他又說了一句：她開口了才停
    fn cut_in(&mut self) {
        self.stop |= self.job.is_some() && !self.end && !self.live.partial.trim().is_empty();
    }

    pub fn next(&mut self, now: i64) -> Next {
        if matches!(self.out, Some((_, true))) {
            return Next::Wait;
        }
        // 送出、停下不等正在讀的那件（它回來時號碼對不上，丟掉）
        let what = if let (true, Some(j)) = (self.stop, self.job) {
            Do::Stop(j)
        } else if let Some(a) = &self.ask {
            Do::Say(a.clone())
        } else if self.out.is_some() {
            return Next::Wait;
        } else {
            let read = self.stale && self.open;
            match self.job {
                _ if now < self.due && (read || self.job.is_some()) => return Next::Wait,
                Some(j) if self.end => Do::Finish(j),
                _ if read => Do::Load,
                Some(j) => Do::Live(j, self.live.rev.clone().filter(|r| rev_ok(r))),
                None if self.tail.is_some() => return Next::Wait,
                None => return Next::Idle,
            }
        };
        self.seq += 1;
        self.asked = now;
        self.out = Some((self.seq, !matches!(what, Do::Load | Do::Live(..))));
        Next::Do(self.seq, what)
    }

    pub fn got(&mut self, seq: u32, what: &Do, got: Result<Got, Fail>, now: i64) {
        if self.out.is_none_or(|o| o.0 != seq) {
            return;
        }
        self.out = None;
        self.due = 0;
        let e = match got {
            Ok(g) => return self.ok(what, g, now),
            Err(e) => e,
        };
        let gone = matches!(e, Fail::Refused(_));
        match what {
            Do::Say(a) => {
                self.ask = None;
                self.unsent = Some((a.clone(), format!("沒有送出：{}", e.why())));
                // 回應斷在路上的，後端可能收到了
                self.stale |= !gone;
            }
            Do::Load => {
                self.note = Some(format!("讀不到對話：{}", e.why()));
                (self.stale, self.due) = (!gone, now + RETRY);
                self.tail = self.tail.take().filter(|_| !gone);
            }
            Do::Stop(_) | Do::Live(..) | Do::Finish(_) if e == Fail::Gone => {
                self.forget_job();
                self.stale = true;
            }
            Do::Stop(_) => {
                self.stop = false;
                self.note = Some(format!("沒有停下來：{}", e.why()));
            }
            // 沒權限了（重新連結過、被收回）：不再問
            _ if gone => {
                self.forget_job();
                self.note = Some(e.why().into());
            }
            _ => {
                self.note = Some(LOST.into());
                self.due = now + RETRY;
            }
        }
    }

    fn forget_job(&mut self) {
        (self.job, self.live, self.shown) = (None, Live::default(), 0);
        (self.end, self.stop) = (false, false);
    }

    fn ok(&mut self, what: &Do, got: Got, now: i64) {
        if self.note.as_deref() == Some(LOST) {
            self.note = None;
        }
        match got {
            Got::Chat(c) => {
                (self.loaded, self.loaded_at, self.stale) = (true, now, false);
                self.note = None;
                let newest = self.lines.iter().map(|l| l.id).max().unwrap_or(0);
                self.lines = c.chat;
                self.tail = self.tail.take().and_then(|t| self.settle(t));
                if let Some((a, _)) = &self.unsent {
                    let got = |l: &&Line| l.id > newest && l.his() && l.body == a.text;
                    if let Some(id) = self.lines.iter().rev().find(got).map(|l| l.id) {
                        (self.sent, self.unsent) = (id, None);
                    }
                }
                if let Some(j) = c.live.and_then(|l| l.job) {
                    if self.job != Some(j) {
                        self.forget_job();
                        self.job = Some(j);
                    }
                }
                let answered = self.said().is_some_and(Line::hers);
                if answered {
                    self.since = None;
                }
                if std::mem::take(&mut self.ended) && self.job.is_none() && !answered {
                    self.note = Some(NO_REPLY.into());
                } else if self.job.is_none() && self.said().is_some_and(Line::his) {
                    self.note = Some(LATER.into());
                }
            }
            Got::Said(s) => {
                let a = self.ask.take();
                self.forget_job();
                self.tail = None;
                (self.sent, self.job, self.stale) = (s.id, s.job, true);
                self.since = Some(self.asked);
                self.note = s.job.is_none().then(|| LATER.into());
                self.lines.push(Line {
                    id: s.id,
                    body: a.as_ref().map(|a| a.text.clone()).unwrap_or_default(),
                    // 讀回來前先當一張，畫面才寫得出這句帶了手寫板
                    attachments: (a.as_ref().filter(|a| a.board != 0)).map(|_| vec![Value::Null]),
                    selection: a.and_then(|a| a.selection),
                    ..Line::default()
                });
            }
            Got::Live(l) => {
                self.end = !l.writing();
                if self.end {
                    // 寫到的留著，等收尾完重讀才換成存好的那則；最後這次多寫的也接著長
                    if l.partial.len() > self.live.partial.len() {
                        (self.live.partial, self.live.moods) = (l.partial, l.moods);
                    }
                    self.live.board = l.board.or(self.live.board.take());
                    return;
                }
                self.due = now
                    + if l.paused().is_some() {
                        PAUSED_EVERY
                    } else {
                        let was = match what {
                            Do::Live(_, r) => r.as_deref(),
                            _ => None,
                        };
                        let took = (now - self.asked).max(0) as u64;
                        typing::ask_again(was, l.rev.as_deref(), took) as i64
                    };
                self.live = l;
            }
            Got::Done => {
                if self.open && matches!(what, Do::Finish(_)) {
                    self.tail = self.writing().map(|(_, doing)| Tail {
                        id: None,
                        text: std::mem::take(&mut self.live.partial),
                        shown: self.shown,
                        doing,
                        moods: self.live.moods.take().unwrap_or_default(),
                    });
                }
                self.forget_job();
                (self.stale, self.ended) = (true, matches!(what, Do::Finish(_)));
            }
        }
    }

    /// 重讀回來了：她這次回的那則從畫面長到的地方接著長。沒有回答、已經長完的不用
    fn settle(&self, t: Tail) -> Option<Tail> {
        let was = t.id.unwrap_or(self.sent);
        let l = self.said().filter(|l| l.hers())?;
        let new = if t.id.is_some() {
            l.id == was
        } else {
            l.id > was
        };
        (new && t.shown < l.body.len()).then(|| Tail {
            id: Some(l.id),
            text: l.body.clone(),
            doing: String::new(),
            ..t
        })
    }

    // ── 畫面 ──

    /// 她那則還在長：那則和排在它後面的任務結果，等長完才給
    pub fn lines(&self) -> &[Line] {
        let id = self.tail.as_ref().and_then(|t| t.id);
        let at = id.and_then(|id| self.lines.iter().rposition(|l| l.id == id));
        &self.lines[..at.unwrap_or(self.lines.len())]
    }

    /// 他和她最後說的那句：任務結果隨時會插進來，不算
    fn said(&self) -> Option<&Line> {
        self.lines.iter().rev().find(|l| !l.result())
    }

    /// 還沒讀到、也沒出錯
    pub fn loading(&self) -> bool {
        !self.loaded && self.note.is_none()
    }

    /// 讀不到整串（畫重試）
    pub fn unread(&self) -> bool {
        !self.loaded && self.note.is_some()
    }

    pub fn note(&self) -> Option<&str> {
        (self.unsent.as_ref().map(|u| &*u.1)).or(self.note.as_deref())
    }

    pub fn sending(&self) -> Option<&Ask> {
        self.ask.as_ref()
    }

    pub fn sent(&self) -> i64 {
        self.sent
    }

    /// 每 [`typing::TICK_MS`] 叫一次：後端一段一段給的字平滑長出來。回畫面要不要重畫
    pub fn grow(&mut self, now: i64) -> bool {
        let was = self.waited();
        let ms = (now - std::mem::replace(&mut self.grew, now)).clamp(0, 250) as u64;
        if let Some(t) = &mut self.tail {
            let more = t.shown < t.text.len();
            if more {
                t.shown = typing::step(&t.text, t.shown, ms.max(1));
            }
            let end = t.id.is_some() && t.shown >= t.text.len();
            if end {
                self.tail = None;
            }
            return more || end;
        }
        let more = self.shown < self.live.partial.len();
        if more {
            self.shown = typing::step(&self.live.partial, self.shown, ms.max(1));
        }
        more || self.waited() != was
    }

    /// 還沒開口時等了幾秒
    fn waited(&self) -> Option<u64> {
        let quiet = self.job.is_some()
            && self.live.partial.trim().is_empty()
            && self.live.paused().is_none();
        Some((self.grew - self.since.filter(|_| quiet)?).max(0) as u64 / 1000)
    }

    /// 還有沒長出來的字
    pub fn growing(&self) -> bool {
        match &self.tail {
            Some(t) => t.shown < t.text.len(),
            None => self.shown < self.live.partial.len(),
        }
    }

    /// 她正在回：長到哪的字（不露寫到一半的記號）、下面那行小字
    pub fn writing(&self) -> Option<(String, String)> {
        if let Some(t) = &self.tail {
            return Some((typing::tidy(&t.text, t.shown), t.doing.clone()));
        }
        self.job.map(|_| {
            let t = typing::tidy(&self.live.partial, self.shown);
            let doing = self.live.doing();
            match self.waited() {
                Some(s) => (t, typing::waited(doing.trim_end_matches('…'), s)),
                None => (t, doing),
            }
        })
    }

    /// 要念出來的那則：回哪一句的、她寫到哪（原文）、寫完了沒。這次開著 App 問的才有，以前的不念
    pub fn reply(&self) -> Option<(i64, &str, bool)> {
        if self.sent == 0 {
            return None;
        }
        if self.job.is_some() {
            return Some((self.sent, &self.live.partial, false));
        }
        if let Some(Tail { id: None, text, .. }) = &self.tail {
            return Some((self.sent, text, false));
        }
        let l = self.said()?;
        (l.hers() && l.id > self.sent).then_some((self.sent, &*l.body, true))
    }

    /// 她寫到手寫板上的（後端給的整段，App 交給板子）：只認他最後那句的，以前的回答重讀回來不算
    pub fn board(&self) -> Option<&Value> {
        if self.job.is_some() && self.sent != 0 {
            return self.live.board.as_ref().map(|b| &*b.0);
        }
        let l = self.said().filter(|l| self.sent != 0 && l.id > self.sent)?;
        l.board.as_ref().filter(|_| l.hers()).map(|b| &*b.0)
    }

    /// 人物現在的樣子：在送、還沒開口是在想，字在長是在講，額度用完在等就閒著
    pub fn face(&self) -> Face {
        let l = &self.live;
        let (text, shown, moods) = match &self.tail {
            Some(t) => (&t.text, t.shown, &t.moods[..]),
            None if self.job.is_none() => {
                return match self.ask {
                    Some(_) => Face::Thinking,
                    None => Face::Idle,
                };
            }
            None if l.paused().is_some() => return Face::Idle,
            None => (&l.partial, self.shown, l.moods.as_deref().unwrap_or(&[])),
        };
        let done = text.get(..shown).unwrap_or("");
        if done.trim().is_empty() {
            return Face::Thinking;
        }
        // 正在長的那句從哪開始
        let body = done.trim_end_matches(ends);
        let from = (body.rfind(ends)).map_or(0, |i| {
            i + body[i..].chars().next().map_or(0, char::len_utf8)
        });
        let words = match self.growing() {
            true => done[from..].trim().to_owned(),
            false => String::new(),
        };
        let mood = mood_at(moods, text, from);
        Face::Speaking(words, mood)
    }

    /// 按了停下、還沒停好
    pub fn stopping(&self) -> bool {
        self.stop
    }
}

/// 一句的結尾
fn ends(c: char) -> bool {
    "。！？!?\n".contains(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOPIC: &str = "daily:2026-12-24";

    fn line(id: i64, from: &str, body: &str) -> Value {
        json!({"id": id, "ids": [id], "from": from, "from_label": "", "kind": "chat", "body": body,
               "reply_to": null, "at": "12/24 08:10", "moods": [], "sources": []})
    }
    fn chat(lines: Vec<Value>, live: Option<i64>) -> Got {
        let live = live.map(|j| json!({"job": j, "status": "running", "partial": "", "moods": []}));
        Got::Chat(
            serde_json::from_value(
                json!({"topic": TOPIC, "chat": lines, "live": live, "wait": null}),
            )
            .unwrap(),
        )
    }
    fn live(v: Value) -> Got {
        Got::Live(serde_json::from_value(v).unwrap())
    }
    fn ask(t: &str) -> Ask {
        Ask::new(t, None).unwrap().at(TOPIC, json!({}))
    }
    /// 該做的那件拿出來，順便確認是 `want`
    fn take(c: &mut Talk, now: i64, want: Do) -> u32 {
        match c.next(now) {
            Next::Do(n, d) if d == want => n,
            x => panic!("要 {want:?}，拿到 {x:?}"),
        }
    }
    /// 開好、讀過、對話是 `lines`
    fn open(lines: Vec<Value>) -> Talk {
        let mut c = Talk::default();
        assert!(c.look(0));
        let n = take(&mut c, 0, Do::Load);
        c.got(n, &Do::Load, Ok(chat(lines, None)), 0);
        c
    }
    /// 字都長出來
    fn grown(c: &mut Talk) {
        let mut now = 0;
        while c.growing() {
            now += typing::TICK_MS as i64;
            assert!(c.grow(now));
        }
        assert!(!c.grow(now));
    }
    fn say(c: &mut Talk, t: &str, now: i64, id: i64, job: Option<i64>) {
        assert!(c.say(ask(t)));
        let d = Do::Say(ask(t));
        let n = take(c, now, d.clone());
        c.got(n, &d, Ok(Got::Said(Said { id, job })), now);
    }

    #[test]
    fn asks_watches_her_write_then_keeps_the_saved_reply() {
        let mut c = open(vec![]);
        assert!(!c.loading() && c.lines().is_empty());
        assert_eq!(c.next(0), Next::Idle);

        say(&mut c, "先看哪檔？", 0, 11, Some(7));
        assert_eq!((c.sent(), c.lines()[0].body.as_str()), (11, "先看哪檔？"));
        assert_eq!(c.writing(), Some(("".into(), "在想…".into())));
        let n = take(&mut c, 0, Do::Load);
        c.got(
            n,
            &Do::Load,
            Ok(chat(vec![line(11, "jay", "先看哪檔？")], Some(7))),
            0,
        );

        let n = take(&mut c, 0, Do::Live(7, None));
        c.got(n, &Do::Live(7, None), Ok(live(json!({"status": "running", "partial": "先看", "searching": ["台積電"], "reading": ["12/23 日報"]}))), 0);
        grown(&mut c);
        assert_eq!(
            c.writing(),
            Some(("先看".into(), "在查：台積電、12/23 日報".into()))
        );
        assert_eq!(c.next(999), Next::Wait);
        let n = take(&mut c, 1_000, Do::Live(7, None));
        // done 回來時 partial 可能是空的：寫到的字留著，等存好的那則換上
        c.got(
            n,
            &Do::Live(7, None),
            Ok(live(json!({"status": "done"}))),
            1_000,
        );
        assert_eq!(c.writing().unwrap().0, "先看");
        let n = take(&mut c, 1_000, Do::Finish(7));
        c.got(n, &Do::Finish(7), Ok(Got::Done), 1_000);
        let n = take(&mut c, 1_000, Do::Load);
        let all = vec![
            line(11, "jay", "先看哪檔？"),
            line(12, NATASHA, "先看 2330。"),
        ];
        c.got(n, &Do::Load, Ok(chat(all, None)), 1_000);
        assert_eq!(c.reply(), Some((11, "先看 2330。", true)), "念的不等字長完");
        grown(&mut c);
        assert!(c.lines()[1].hers() && c.writing().is_none() && c.note().is_none());
        assert_eq!(c.next(1_000), Next::Idle);
    }

    /// 她一下子就寫完（短答不到一秒，或整份一次給）：字照樣一點一點長，不跳出整則；按停下、又問一句才整則給他看
    #[test]
    fn a_reply_finished_at_once_still_grows() {
        let body = "今天漲最多的是半導體，台積電量比平常大，外資連買三天。".repeat(4);
        for (first, end) in [("", "長完"), ("今天漲", "長完"), ("", "停下"), ("", "再問")]
        {
            let mut c = open(vec![]);
            say(&mut c, "一", 0, 11, Some(7));
            go(&mut c, chat(vec![line(11, "jay", "一")], Some(7)), 0);
            if !first.is_empty() {
                let l = json!({"status": "running", "partial": first, "rev": "1"});
                go(&mut c, live(l), 0);
                grown(&mut c);
            }
            c.grow(1_000);
            let all = json!({"status": "done", "partial": body});
            go(&mut c, live(all), 1_000);
            let mut seen = vec![c.writing().unwrap().0.len()];
            go(&mut c, Got::Done, 1_000);
            assert!(c.look(1_000), "還沒長完，迴圈要跑");
            assert!(
                c.writing().unwrap().0.len() >= seen[0],
                "讀回來之前字不見了"
            );
            let saved = vec![line(11, "jay", "一"), line(12, NATASHA, &body)];
            go(&mut c, chat(saved, None), 1_000);
            assert_eq!(c.reply(), Some((11, &*body, true)), "念的不等字長完");
            match end {
                "停下" => c.stop(),
                "再問" => assert!(c.say(ask("二"))),
                _ => {}
            }
            let mut now = 1_000;
            while let Some((t, _)) = c.writing() {
                assert_eq!(c.lines().len(), 1, "長的時候不能又有整則");
                assert_eq!(c.next(now), Next::Wait, "還沒長完就停，字會卡在一半");
                seen.push(t.len());
                now += typing::TICK_MS as i64;
                assert!(c.grow(now));
            }
            assert_eq!(c.lines()[1].body, body);
            assert!(!c.growing());
            let most = seen.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0);
            match end {
                "長完" => {
                    assert!(most < body.len() / 8, "{first}：一次跳出 {most} 位元組");
                    assert!((1_500..4_000).contains(&(now - 1_000)), "{now}");
                    assert!(!c.look(now) && c.next(now) == Next::Idle);
                }
                _ => assert_eq!(now, 1_000, "{end}：要馬上整則"),
            }
        }
    }

    /// 印出來只有幾個記號：當機回報、錯誤訊息裡不會有她寫的字（#1300）
    #[test]
    fn printing_never_shows_what_she_drew() {
        let b = json!({"id": "b1", "marks": [{"kind": "tex", "tex": "E=mc^2"}, {"kind": "text", "text": "密"}]});
        let mut l = line(2, NATASHA, "看這裡");
        l["board"] = b.clone();
        let mut c = open(vec![line(1, "jay", "舊的"), l.clone()]);
        say(&mut c, "這題？", 0, 11, Some(7));
        let got = live(json!({"status": "running", "partial": "看", "board": b}));
        let all = format!("{got:?} {:?}", chat(vec![l], None));
        go(&mut c, got, 0);
        assert!(c.board().is_some());
        let all = format!("{all} {c:?}");
        assert_eq!(all.matches("Board(2 個記號)").count(), 4, "{all}");
        assert!(
            !all.contains("mc^2") && !all.contains('密') && !all.contains("b1"),
            "{all}"
        );
    }

    /// 帶著手寫板問：號碼跟著那句走、不送給後端；她寫到板上的邊寫邊給，寫完、存好都還在；下一句、以前的回答不算
    #[test]
    fn what_she_drew_on_the_board_belongs_to_the_last_question() {
        let drew = |n: i64| json!({"id": "b1", "marks": [{"kind": "text", "text": n.to_string()}]});
        let hers = |id: i64, b: Value| {
            let mut l = line(id, NATASHA, "看這裡");
            l["board"] = b;
            l
        };
        let mut c = open(vec![line(1, "jay", "舊的"), hers(2, drew(1))]);
        assert_eq!(c.board(), None, "以前的回答不寫回板上");

        let a = ask("這題？").with_board(3);
        assert_eq!(a.board(), 3);
        let body = Do::Say(a.clone()).call("").body.unwrap();
        assert_eq!(body, Do::Say(ask("這題？")).call("").body.unwrap());
        assert!(c.say(a.clone()));
        let d = Do::Say(a);
        let n = take(&mut c, 0, d.clone());
        let id = 11;
        c.got(n, &d, Ok(Got::Said(Said { id, job: Some(7) })), 0);
        assert!(c.lines()[2].pictured() && !c.lines()[0].pictured());
        let mut his = line(11, "jay", "這題？");
        his["attachments"] = json!([{"id": 5}]);
        go(&mut c, chat(vec![his.clone()], Some(7)), 0);
        assert!(c.lines()[0].pictured());

        let l = json!({"status": "running", "partial": "看", "board": drew(2)});
        go(&mut c, live(l), 0);
        assert_eq!(c.board(), Some(&drew(2)));
        go(&mut c, live(json!({"status": "done"})), 2_000);
        assert_eq!(c.board(), Some(&drew(2)), "收尾那次沒帶也不能不見");
        go(&mut c, Got::Done, 2_000);
        go(&mut c, chat(vec![his, hers(12, drew(4))], None), 2_000);
        assert_eq!(c.board(), Some(&drew(4)));
        say(&mut c, "下一句", 3_000, 13, Some(8));
        assert_eq!(c.board(), None);
        assert!(!c.lines().last().unwrap().pictured());

        // 這次打開還沒問過：她還在寫的是以前那句的，也不寫回板上
        let mut c = Talk::default();
        assert!(c.look(0));
        go(&mut c, chat(vec![line(1, "jay", "舊的")], Some(7)), 0);
        let l = json!({"status": "running", "partial": "看", "board": drew(2)});
        go(&mut c, live(l), 0);
        assert_eq!(c.board(), None);
    }

    /// 還在長就收起來、她其實沒回：不留著半則
    #[test]
    fn a_growing_reply_is_dropped_when_closed_or_not_saved() {
        for closed in [true, false] {
            let mut c = open(vec![]);
            say(&mut c, "一", 0, 11, Some(7));
            go(&mut c, chat(vec![line(11, "jay", "一")], Some(7)), 0);
            go(
                &mut c,
                live(json!({"status": "done", "partial": "寫到一半"})),
                0,
            );
            go(&mut c, Got::Done, 0);
            if closed {
                c.close();
                assert_eq!(c.next(0), Next::Idle);
            } else {
                go(&mut c, chat(vec![line(11, "jay", "一")], None), 0);
                assert_eq!(c.note(), Some(NO_REPLY));
            }
            assert!(c.writing().is_none() && c.face() == Face::Idle);
        }
    }

    /// 後端會等新字的：帶上次的記號馬上再問；字平滑長出來，寫到一半的粗體不露星號
    #[test]
    fn her_words_grow_smoothly_and_the_next_look_waits_for_new_ones() {
        let mut c = open(vec![]);
        say(&mut c, "先看哪檔？", 0, 11, Some(7));
        let n = take(&mut c, 0, Do::Load);
        c.got(
            n,
            &Do::Load,
            Ok(chat(vec![line(11, "jay", "先看哪檔？")], Some(7))),
            0,
        );
        let d = Do::Live(7, None);
        let n = take(&mut c, 0, d.clone());
        let l = json!({"status": "running", "partial": "", "rev": "a1", "doing": "在看你的問題"});
        c.got(n, &d, Ok(live(l)), 0);
        assert_eq!(c.writing().unwrap().1, "在看你的問題…");
        let d = Do::Live(7, Some("a1".into()));
        assert_eq!(
            d.call("").path,
            "/knowledge/agents/chief/live/7?rev=a1&wait=8"
        );
        let n = take(&mut c, 60, d.clone());
        let l = json!({"status": "running", "partial": "先看 **2330** 這檔", "rev": "a2", "doing": "在寫"});
        c.got(n, &d, Ok(live(l)), 3_000);
        assert_eq!(c.writing().unwrap(), (String::new(), String::new()));
        let mut now = 3_000;
        while c.growing() {
            now += 50;
            c.grow(now);
            let t = c.writing().unwrap().0;
            assert!(t.matches('*').count().is_multiple_of(4), "{t}");
        }
        assert!(now < 4_000, "{now}");
        assert_eq!(c.writing().unwrap().0, "先看 **2330** 這檔");
        take(&mut c, now, Do::Live(7, Some("a2".into())));
        // 記號不是英數字的不放進網址
        assert!(!rev_ok("a&wait=0") && !rev_ok("") && rev_ok("12.f-0"));
    }

    /// 她先去查資料：收尾之後後端排了下一段，要接著看
    #[test]
    fn follows_the_next_job_after_finishing_one() {
        let mut c = open(vec![]);
        say(&mut c, "查一下", 0, 11, Some(7));
        let n = take(&mut c, 0, Do::Load);
        c.got(
            n,
            &Do::Load,
            Ok(chat(vec![line(11, "jay", "查一下")], None)),
            0,
        );
        assert!(
            c.writing().is_some(),
            "寫完還沒收尾時 live 是空的，不能當成沒在回"
        );
        let n = take(&mut c, 0, Do::Live(7, None));
        c.got(
            n,
            &Do::Live(7, None),
            Ok(live(json!({"status": "done"}))),
            0,
        );
        let n = take(&mut c, 0, Do::Finish(7));
        c.got(n, &Do::Finish(7), Ok(Got::Done), 0);
        let n = take(&mut c, 0, Do::Load);
        c.got(
            n,
            &Do::Load,
            Ok(chat(vec![line(11, "jay", "查一下")], Some(8))),
            0,
        );
        assert_eq!(c.note(), None);
        take(&mut c, 0, Do::Live(8, None));
    }

    #[test]
    fn a_new_question_goes_out_while_a_read_is_in_flight() {
        let mut c = open(vec![]);
        say(&mut c, "一", 0, 11, Some(7));
        let old = take(&mut c, 0, Do::Load);
        assert!(c.say(ask("二")));
        assert!(!c.say(ask("三")), "上一句還在送");
        let n = take(&mut c, 0, Do::Say(ask("二")));
        c.got(old, &Do::Load, Ok(chat(vec![], None)), 0); // 過期的回應不算
        assert_eq!(c.next(0), Next::Wait);
        c.got(
            n,
            &Do::Say(ask("二")),
            Ok(Got::Said(Said {
                id: 13,
                job: Some(9),
            })),
            0,
        );
        let bodies: Vec<_> = c.lines().iter().map(|l| &*l.body).collect();
        assert_eq!(bodies, ["一", "二"]);
        let n = take(&mut c, 0, Do::Load);
        c.got(
            n,
            &Do::Load,
            Ok(chat(vec![line(13, "jay", "二")], Some(9))),
            0,
        );
        take(&mut c, 0, Do::Live(9, None));
    }

    #[test]
    fn stops_her_and_reads_what_was_kept() {
        let mut c = open(vec![]);
        c.stop();
        assert!(!c.stopping(), "她沒在回就沒得停");
        say(&mut c, "一", 0, 11, Some(7));
        c.stop();
        assert!(c.stopping());
        let n = take(&mut c, 0, Do::Stop(7));
        c.got(n, &Do::Stop(7), Ok(Got::Done), 0);
        assert!(!c.stopping() && c.writing().is_none());
        take(&mut c, 0, Do::Load);
    }

    #[test]
    fn paused_shows_the_reason_and_asks_slowly() {
        let mut c = open(vec![]);
        say(&mut c, "一", 0, 11, Some(7));
        let n = take(&mut c, 0, Do::Load);
        c.got(
            n,
            &Do::Load,
            Ok(chat(vec![line(11, "jay", "一")], Some(7))),
            0,
        );
        let n = take(&mut c, 0, Do::Live(7, None));
        c.got(n, &Do::Live(7, None), Ok(live(json!({"status": "pending", "partial": "", "paused": {"reason": "quota", "until": "10:00", "words": "額度用完了，10:00 接著回"}}))), 0);
        assert_eq!(c.writing().unwrap().1, "額度用完了，10:00 接著回");
        assert_eq!(c.next(29_999), Next::Wait);
        take(&mut c, 30_000, Do::Live(7, None));
    }

    /// 任務結果（from=kit）插在哪裡都不影響：她回完了不說「晚點回」、還沒回的照樣等、字照樣長、照樣念
    #[test]
    fn a_task_result_is_neither_hers_nor_his() {
        const DONE: &str = "#1310 做完了";
        let kit = |id: i64| {
            json!({"id": id, "ids": [id], "from": "kit", "from_label": "nook-app", "kind": "result",
                   "body": DONE, "state": "done", "task": 1310, "reply_to": 11, "at": "12/28 01:00"})
        };
        // 她回過了，後面接一行結果：不是在等她
        let mut c = open(vec![
            line(11, "jay", "一"),
            line(12, NATASHA, "好"),
            kit(13),
        ]);
        let l = &c.lines()[2];
        assert!(l.result() && !l.hers() && !l.his());
        assert_eq!(
            (l.from_label.as_deref(), l.state.as_deref(), l.task),
            (Some("nook-app"), Some("done"), Some(1310))
        );
        assert_eq!(c.note(), None);
        assert!(!c.look(30_001), "沒有在等她，不用一直重讀");
        // 剛問的、她還沒回：結果排在後面也照樣說晚點回、照樣去看
        say(&mut c, "二", 0, 14, None);
        let n = take(&mut c, 0, Do::Load);
        c.got(
            n,
            &Do::Load,
            Ok(chat(vec![line(14, "jay", "二"), kit(15)], None)),
            0,
        );
        assert_eq!(c.note(), Some(LATER));
        assert!(c.look(30_001));
        // 沒問過、只有結果：不是他說的，不用說晚點回
        let c = open(vec![kit(13)]);
        assert_eq!(c.note(), None);

        // 她寫完那則和結果一起讀回來：字接著長、念的是她那則、結果等長完才出現
        let mut c = open(vec![]);
        say(&mut c, "三", 0, 21, Some(7));
        let n = take(&mut c, 0, Do::Load);
        let asked = chat(vec![line(21, "jay", "三")], Some(7));
        c.got(n, &Do::Load, Ok(asked), 0);
        let n = take(&mut c, 0, Do::Live(7, None));
        c.got(
            n,
            &Do::Live(7, None),
            Ok(live(json!({"status": "done", "partial": "先看這裡。"}))),
            0,
        );
        let n = take(&mut c, 0, Do::Finish(7));
        c.got(n, &Do::Finish(7), Ok(Got::Done), 0);
        let n = take(&mut c, 0, Do::Load);
        let all = vec![
            line(21, "jay", "三"),
            line(22, NATASHA, "先看這裡。"),
            kit(23),
        ];
        c.got(n, &Do::Load, Ok(chat(all, None)), 0);
        assert_eq!(c.note(), None);
        assert_eq!(c.reply(), Some((21, "先看這裡。", true)));
        assert!(
            c.writing().is_some() && c.lines().len() == 1,
            "還在長，先不給後面的"
        );
        grown(&mut c);
        assert_eq!(c.lines().len(), 3);

        // 一樣的字是結果說的，不當成他那句送到了
        let mut c = open(vec![]);
        c.unsent = Some((ask(DONE), String::new()));
        c.ok(&Do::Load, chat(vec![kit(31)], None), 0);
        assert!(c.unsent.is_some());
    }

    #[test]
    fn no_job_means_later_and_the_page_keeps_looking() {
        let mut c = open(vec![]);
        say(&mut c, "一", 0, 11, None);
        assert_eq!(c.note(), Some(LATER));
        let n = take(&mut c, 0, Do::Load);
        c.got(n, &Do::Load, Ok(chat(vec![line(11, "jay", "一")], None)), 0);
        assert_eq!(c.note(), Some(LATER));
        assert_eq!(c.next(0), Next::Idle);
        assert!(!c.look(30_000));
        assert!(c.look(30_001));
        let n = take(&mut c, 30_001, Do::Load);
        c.got(
            n,
            &Do::Load,
            Ok(chat(
                vec![line(11, "jay", "一"), line(12, NATASHA, "好")],
                None,
            )),
            30_001,
        );
        assert_eq!(c.note(), None);
        assert!(!c.look(90_000), "她回過了就不用再看");
    }

    #[test]
    fn nothing_came_back_says_so() {
        let mut c = open(vec![]);
        say(&mut c, "一", 0, 11, Some(7));
        let n = take(&mut c, 0, Do::Load);
        c.got(
            n,
            &Do::Load,
            Ok(chat(vec![line(11, "jay", "一")], Some(7))),
            0,
        );
        let n = take(&mut c, 0, Do::Live(7, None));
        c.got(
            n,
            &Do::Live(7, None),
            Ok(live(json!({"status": "failed"}))),
            0,
        );
        let n = take(&mut c, 0, Do::Finish(7));
        c.got(n, &Do::Finish(7), Ok(Got::Done), 0);
        let n = take(&mut c, 0, Do::Load);
        c.got(n, &Do::Load, Ok(chat(vec![line(11, "jay", "一")], None)), 0);
        assert_eq!(c.note(), Some(NO_REPLY));
    }

    #[test]
    fn a_failed_send_keeps_the_words_unless_it_did_arrive() {
        let other = || Fail::Lost("連不上".into());
        for arrived in [false, true] {
            let mut c = open(vec![line(5, NATASHA, "早")]);
            c.say(ask("一"));
            let n = take(&mut c, 0, Do::Say(ask("一")));
            c.got(n, &Do::Say(ask("一")), Err(other()), 0);
            assert_eq!((c.note(), c.sent()), (Some("沒有送出：連不上"), 0));
            let n = take(&mut c, 0, Do::Load);
            let mut all = vec![line(5, NATASHA, "早")];
            all.extend(arrived.then(|| line(11, "jay", "一")));
            c.got(n, &Do::Load, Ok(chat(all, arrived.then_some(7))), 0);
            assert_eq!(c.sent(), if arrived { 11 } else { 0 });
            assert_eq!(c.note(), (!arrived).then_some("沒有送出：連不上"));
        }
    }

    #[test]
    fn read_errors_retry_and_refusals_do_not() {
        let mut c = Talk::default();
        c.look(0);
        let n = take(&mut c, 0, Do::Load);
        c.got(n, &Do::Load, Err(Fail::Lost("連不上".into())), 0);
        assert!(c.unread());
        assert_eq!((c.look(1), c.next(4_999)), (true, Next::Wait));
        let n = take(&mut c, 5_000, Do::Load);
        c.got(n, &Do::Load, Err(Fail::Refused("沒有權限。".into())), 5_000);
        assert_eq!((c.look(99_000), c.next(99_000)), (false, Next::Idle));
        c.retry();
        take(&mut c, 99_000, Do::Load);
    }

    /// 換了金鑰或那句被收掉：不能一直問下去
    #[test]
    fn a_job_that_is_gone_is_dropped() {
        let mut c = open(vec![]);
        say(&mut c, "一", 0, 11, Some(7));
        let n = take(&mut c, 0, Do::Load);
        c.got(
            n,
            &Do::Load,
            Ok(chat(vec![line(11, "jay", "一")], Some(7))),
            0,
        );
        let n = take(&mut c, 0, Do::Live(7, None));
        c.got(n, &Do::Live(7, None), Err(Fail::Lost("斷線".into())), 0);
        assert_eq!(c.note(), Some(LOST));
        assert_eq!(c.next(1), Next::Wait);
        let n = take(&mut c, 5_000, Do::Live(7, None));
        c.got(n, &Do::Live(7, None), Err(Fail::Gone), 5_000);
        assert!(c.writing().is_none());
        take(&mut c, 5_000, Do::Load);
    }

    /// 面板收起來：她寫完照樣收尾（不收尾那則就不會存進對話），整串等再打開才讀
    #[test]
    fn opening_again_reads_what_was_said_elsewhere() {
        let mut c = open(vec![line(1, "user", "a"), line(2, NATASHA, "b")]);
        assert!(!c.look(1_000), "開著、她回完了：不一直讀");
        c.close();
        assert!(c.look(2_000));
        let n = take(&mut c, 2_000, Do::Load);
        let more = vec![line(3, "user", "在別台問的")];
        c.got(n, &Do::Load, Ok(chat(more, Some(9))), 2_000);
        assert_eq!(c.lines().last().unwrap().body, "在別台問的");
        let n = take(&mut c, 2_000, Do::Live(9, None));
        // 額度暫停時很久才問一次：重開不等那段時間，不然看到的、停下的是上一句
        let p = json!({"job": 9, "status": "pending", "partial": "", "moods": [],
                       "paused": {"reason": "quota", "until": "10:00", "words": "額度用完了"}});
        c.got(n, &Do::Live(9, None), Ok(live(p)), 2_000);
        assert_eq!(c.next(3_000), Next::Wait);
        c.close();
        assert!(c.look(3_000));
        take(&mut c, 3_000, Do::Load);
    }

    /// 輪到的那件（不管哪件）收到 `got`
    fn go(c: &mut Talk, got: Got, now: i64) {
        match c.next(now) {
            Next::Do(n, d) => c.got(n, &d, Ok(got), now),
            x => panic!("{x:?}"),
        }
    }

    /// 她查了很久還沒開口：寫等了幾秒；開口了就不寫。重開 App 才讀到的不亂寫
    #[test]
    fn waiting_says_how_long() {
        let mut c = Talk::default();
        c.look(0);
        go(&mut c, chat(vec![], None), 0);
        assert!(c.say(ask("先看哪檔")));
        go(
            &mut c,
            Got::Said(serde_json::from_value(json!({"id": 5, "job": 9})).unwrap()),
            1_000,
        );
        go(
            &mut c,
            chat(vec![line(5, "jay", "先看哪檔")], Some(9)),
            1_000,
        );
        c.grow(2_000);
        assert_eq!(c.writing().unwrap().1, "在想…");
        assert!(c.grow(13_000), "換一秒就要重畫");
        assert!(!c.grow(13_100));
        assert_eq!(c.writing().unwrap().1, "在想…（12 秒）");
        let l = json!({"status": "running", "partial": "先看"});
        go(
            &mut c,
            Got::Live(serde_json::from_value(l).unwrap()),
            14_000,
        );
        assert_eq!(c.writing().unwrap().1, "");

        let mut c = Talk::default();
        c.look(0);
        go(
            &mut c,
            chat(vec![line(5, "jay", "先看哪檔")], Some(9)),
            50_000,
        );
        c.grow(60_000);
        assert_eq!(c.writing().unwrap().1, "在想…");
    }

    /// 她開口了再說一句＝打斷她；還在想就排著，兩句都會回
    #[test]
    fn talking_over_her_cuts_her_off() {
        for (partial, cut) in [("", false), ("先看", true)] {
            let mut c = Talk::default();
            c.look(0);
            go(&mut c, chat(vec![line(5, "jay", "先看哪檔")], Some(9)), 0);
            let l = json!({"status": "running", "partial": partial});
            go(&mut c, Got::Live(serde_json::from_value(l).unwrap()), 0);
            assert!(c.say(ask("不是，看大盤")));
            let mut did = Vec::new();
            for _ in 0..2 {
                if let Next::Do(n, what) = c.next(9_000) {
                    c.got(n, &what, Ok(Got::Done), 9_000);
                    did.push(what);
                }
            }
            assert_eq!(did.first() == Some(&Do::Stop(9)), cut, "{did:?}");
            assert!(matches!(did[cut as usize], Do::Say(_)), "{did:?}");
        }
    }

    #[test]
    fn about_to_speak_after_a_while_reads_again() {
        let mut c = open(vec![line(1, "jay", "a"), line(2, NATASHA, "b")]);
        c.soon(SOON);
        assert_eq!(c.next(SOON), Next::Idle, "剛讀過");
        c.soon(SOON + 1);
        assert!(c.look(SOON + 1) && c.lines().len() == 2, "字還在");
        let n = take(&mut c, SOON + 1, Do::Load);
        c.got(n, &Do::Load, Ok(chat(vec![], None)), SOON + 1);
        c.soon(SOON + 2);
        assert_eq!(c.next(SOON + 2), Next::Idle);
    }

    #[test]
    fn closed_panel_still_finishes_her_reply() {
        let mut c = open(vec![]);
        say(&mut c, "一", 0, 11, Some(7));
        c.close();
        let n = take(&mut c, 0, Do::Live(7, None));
        c.got(
            n,
            &Do::Live(7, None),
            Ok(live(json!({"status": "done"}))),
            0,
        );
        let n = take(&mut c, 0, Do::Finish(7));
        c.got(n, &Do::Finish(7), Ok(Got::Done), 0);
        assert_eq!(c.next(0), Next::Idle);
        assert!(c.look(0));
        take(&mut c, 0, Do::Load);
    }

    /// 連說兩句、她還沒開口：後端照順序回（先說的先），不能只跟著後說的那句
    #[test]
    fn two_questions_before_she_starts_are_answered_in_order() {
        let mut c = open(vec![]);
        say(&mut c, "一", 0, 11, Some(7));
        say(&mut c, "二", 0, 12, Some(9));
        let two = || vec![line(11, "jay", "一"), line(12, "jay", "二")];
        for (live, next) in [(7, 9), (9, 0)] {
            let n = take(&mut c, 0, Do::Load);
            c.got(n, &Do::Load, Ok(chat(two(), Some(live))), 0);
            let n = take(&mut c, 0, Do::Live(live, None));
            c.got(
                n,
                &Do::Live(live, None),
                Ok(self::live(json!({"status": "done"}))),
                0,
            );
            let n = take(&mut c, 0, Do::Finish(live));
            c.got(n, &Do::Finish(live), Ok(Got::Done), 0);
            assert!(next == 9 || c.lines().len() == 2);
        }
        go(&mut c, chat(two(), None), 0);
        assert!(c.writing().is_none());
    }

    #[test]
    fn calls_are_the_five_the_backend_has() {
        let a = Ask::new(" 為什麼？ ", Some("  "))
            .unwrap()
            .at(TOPIC, json!({"screen": "x"}));
        assert_eq!(a.selection(), None);
        let post = |p: &str, b: Value| (format!("/knowledge/agents/chief{p}"), Some(b));
        let get = |p: &str| (format!("/knowledge/agents/chief{p}"), None);
        for (d, want) in [
            (Do::Load, get("?topic=daily:2026-12-24&fields=chat,live")),
            (Do::Live(7, None), get("/live/7")),
            (
                Do::Say(a),
                post(
                    "/say",
                    json!({"text": "為什麼？", "topic": TOPIC, "context": {"screen": "x"}}),
                ),
            ),
            (Do::Finish(7), post("/live/7/finish", json!({}))),
            (Do::Stop(7), post("/live/7/interrupt", json!({}))),
        ] {
            let c = d.call(TOPIC);
            assert_eq!((c.path, c.body), want);
        }
    }

    #[test]
    fn words_are_trimmed_and_capped() {
        let long = "字".repeat(2_001);
        let a = Ask::new("看", Some(&long)).unwrap();
        assert_eq!(a.selection().unwrap().chars().count(), 2_000);
        assert_eq!(
            Ask::new(&long, None).unwrap_err(),
            "一句最多 2000 字，現在 2001 字"
        );
        assert!(Ask::new(" \n", None).is_err());
    }

    #[test]
    fn only_https_sources_open() {
        let l: Line = serde_json::from_value(json!({"id": 1, "from": NATASHA, "body": "", "sources": [
            {"title": "", "url": "https://www.twse.com.tw/a/b"}, {"title": "壞", "url": "javascript:x"},
            {"title": "公告", "url": "https://mops.tw/"}, {"title": "舊", "url": "http://a/"}]}))
        .unwrap();
        let labels: Vec<_> = l.sources().map(Source::label).collect();
        assert_eq!(labels, ["www.twse.com.tw", "公告"]);
    }

    /// 人物的臉跟著她在做什麼換；語氣照念到哪一句
    #[test]
    fn her_face_follows_what_she_is_doing() {
        let mut c = open(vec![]);
        assert_eq!(c.face(), Face::Idle);
        say(&mut c, "一", 0, 11, Some(7));
        assert_eq!(c.face(), Face::Thinking, "還沒開口");
        let n = take(&mut c, 0, Do::Load);
        let l = vec![line(11, "jay", "一")];
        c.got(n, &Do::Load, Ok(chat(l, Some(7))), 0);
        let n = take(&mut c, 0, Do::Live(7, None));
        let p = json!({"job": 7, "status": "running", "partial": "漲了。但要小心",
                       "moods": [{"at": 0, "mood": "happy"}, {"at": 3, "mood": "worried"}]});
        c.got(n, &Do::Live(7, None), Ok(live(p)), 0);
        assert!(c.grow(typing::TICK_MS as i64));
        let first = Face::Speaking("漲了".into(), Some("happy".into()));
        assert!(
            matches!(c.face(), Face::Speaking(w, m) if !w.is_empty() && first == Face::Speaking("漲了".into(), m.clone()))
        );
        grown(&mut c);
        // 字都長完了，在等後端：嘴閉著，臉照最後那句
        assert_eq!(
            c.face(),
            Face::Speaking(String::new(), Some("worried".into()))
        );
    }

    #[test]
    fn mood_skips_marks_before_the_words() {
        let m = [
            MoodAt {
                at: 0,
                mood: Some("happy".into()),
            },
            MoodAt { at: 5, mood: None },
        ];
        assert_eq!(mood_at(&m, "好。\n- 壞", 0), Some("happy".into()));
        assert_eq!(mood_at(&m, "好。\n- 壞", "好。\n".len()), None);
        assert_eq!(mood_at(&m, "好", 99), None);
    }
}
