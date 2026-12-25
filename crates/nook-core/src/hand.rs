//! 舉手問老師（#643）：上課黑板的每一張都能問。規則照網頁 useAsks／seatLearning.pollAsk／askPanel.askBody
//! （同一支 API、同一個 slide_key 算法，網頁和 App 問過的題互相看得到）；桌面、手機同一份，計時和畫在各平台。
//!
//! 流程：翻到這張 → [`Client::slide_asks`]（先收尾再讀）→ [`Hand::loaded`]；送出 → [`Client::ask_tutor`] → [`Hand::sent`]；
//! 之後各平台照 [`Hand::wait_ms`] 問 [`Hand::due`]，有回 id 就 [`Client::ask_poll`] → [`Hand::status`]。

use serde::{Deserialize, Serialize};

use crate::api::{check_detail, Client, Result};
use crate::classroom::url_seg;
use crate::lesson::{lecture_lines, Figure, Slide};
use crate::natasha::{mood_at, MoodAt, Speech};
use crate::seat::{self, Seat};
use crate::typing;

/// 沒有額度暫停卻一直沒答完，多久就不盯了（同網頁）
pub const GIVE_UP_MS: u64 = 360_000;
/// 額度暫停中多久問一次（同網頁 HOLD_POLL_MS）；不算進 GIVE_UP_MS
pub const HOLD_POLL_MS: u64 = 15_000;
/// 問出去還沒回來時，最久多久就當作沒回、再問一次
const ASKING_MS: u64 = 60_000;
/// 問題最多幾個字（後端 AskIn.question）
pub const QUESTION_MAX: usize = 800;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Queued,
    Thinking,
    Writing,
    Done,
    Failed,
    /// 後端之後加的階段：當成還在跑，照樣問
    #[serde(other)]
    Other,
}

/// 這題問錯科，老師轉給了誰（#821）；還沒轉、舊後端沒這欄都是 None
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Forwarded {
    /// 轉給的那科（「韓文」）；後端沒給就不寫是哪科
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// 老師回答裡、黑板上的圖：`{"tool","src" 或 "svg"}`，舊回答是一段 `<svg>` 字。結構圖只有 Mermaid 原稿，用 Wiki 頁那套畫；
/// svg 一律過 [`crate::wiki::safe_svg`]，擋掉的、App 不會畫的 svg 是 None（回答寫 [`Ask::figure_line`]，黑板寫 what）
pub(crate) fn drawn<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Figure>, D::Error> {
    use serde_json::Value;
    let mut v = Value::deserialize(d)?;
    if let Value::String(svg) = v {
        v = serde_json::json!({ "tool": "sketch", "svg": svg });
    }
    let src = (v["tool"] == "diagram").then(|| v["src"].as_str().map(str::to_owned));
    let Ok(mut f) = serde_json::from_value::<Figure>(v) else {
        return Ok(None);
    };
    if let Some(src) = src.flatten().filter(|_| f.svg.is_none()) {
        let none = Default::default();
        let (_, figs, _) = crate::wiki::prepare(&format!("```mermaid\n{src}\n```\n"), &none, &none);
        f.svg = figs.into_iter().next();
    }
    f.svg = f.svg.filter(|s| crate::wiki::safe_svg(s));
    Ok(Some(f))
}

/// GET／POST settle `.../asks/{id}` 回的進度（只取畫面用得到的）
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct AskStatus {
    pub phase: Phase,
    #[serde(default)]
    pub answer: Option<String>,
    #[serde(default)]
    pub partial: Option<String>,
    /// 念到 answer 哪裡換什麼語氣（還在寫時對 partial）
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub moods: Vec<MoodAt>,
    #[serde(default)]
    pub ahead: Option<u32>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub doing: Option<String>,
    /// 這份是第幾版：帶著它再問，後端等到有新的才回；不會等的後端沒有
    #[serde(default)]
    pub rev: Option<String>,
    /// 額度暫停到什麼時候（ISO UTC）
    #[serde(default)]
    pub hold_until: Option<String>,
    /// 答案好了、老師還在外面找推薦書：繼續問到沒了
    #[serde(default)]
    pub more: bool,
    #[serde(default)]
    pub questions: Vec<String>,
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub forwarded: Option<Forwarded>,
    #[serde(default, deserialize_with = "drawn")]
    pub figure: Option<Figure>,
    /// 出處：回答裡的 https 只有這些點得開（[`crate::spot::opens`]）
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub sources: Vec<crate::spot::Source>,
}

impl AskStatus {
    /// 答完或失敗，不會再寫了
    fn ended(&self) -> bool {
        matches!(self.phase, Phase::Done | Phase::Failed)
    }
}

/// 這張問過的一題（GET `.../asks?slide_key=` 的一筆，或剛送出的）
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Ask {
    pub id: i64,
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub answer: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub quote: Option<String>,
    /// 回答後的延伸問題（想一想）
    #[serde(default)]
    pub questions: Vec<String>,
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub forwarded: Option<Forwarded>,
    /// 老師畫的圖，畫在回答下面
    #[serde(default, deserialize_with = "drawn")]
    pub figure: Option<Figure>,
    /// 出處：回答裡的 https 只有這些點得開（[`crate::spot::opens`]）
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub sources: Vec<crate::spot::Source>,
    /// 正在盯：最新的進度
    #[serde(skip)]
    pub live: Option<AskStatus>,
    /// 等太久不盯了
    #[serde(skip)]
    pub gave_up: bool,
    /// 什麼時候開始等的（[`Hand::due`] 的時鐘）
    #[serde(skip)]
    pub since: Option<u64>,
    /// 邊寫邊出字：顯示到 partial 的第幾個 byte
    #[serde(skip)]
    pub shown: usize,
}

#[derive(Deserialize)]
struct AsksResp {
    #[serde(default)]
    asks: Vec<Ask>,
}

#[derive(Deserialize)]
struct Sent {
    id: i64,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Serialize)]
struct AskIn<'a> {
    slide_key: &'a str,
    slide_text: &'a str,
    source: Option<&'a str>,
    question: &'a str,
    /// 舉手時老師正講到第幾句（0 起算）：回答從那一句講起
    #[serde(skip_serializing_if = "Option::is_none")]
    sentence: Option<u32>,
}

/// 照 JS 的 `slice(0, n)`（UTF-16 單位）截：跟網頁算出同一把 key；不切開一個字
fn js_slice(s: &str, n: usize) -> &str {
    let mut used = 0;
    for (i, c) in s.char_indices() {
        used += c.len_utf16();
        if used > n {
            return &s[..i];
        }
    }
    s
}

/// 這張板書的 key（同網頁 SeatBar：`${lessonId ?? 0}:${slide.head}`.slice(0, 64)）
pub fn slide_key(lesson_id: Option<i64>, s: &Slide) -> String {
    js_slice(&format!("{}:{}", lesson_id.unwrap_or(0), s.head), 64).to_owned()
}

/// 送給老師、Natasha 的板書全文：網頁 colonyBoard.slideText 那些（標題、講解每一格、答案、選項、為什麼、要點），
/// 加上他現在看到的：題目、作答了沒、老師講到哪句、圖說。最多 2000 字、從尾巴截，所以加的都放在標題後面。沒有板書是空字串
pub fn slide_text(seat: &Seat) -> String {
    let Some(s) = seat.slide() else {
        return String::new();
    };
    let mut parts: Vec<String> = vec![s.head.clone()];
    if let Some(ask) = &s.ask {
        parts.push(format!("題目：{ask}"));
        if !seat.opened() {
            parts.push("（他還沒翻開答案，不要說破答案）".into());
        }
    }
    if let Some(q) = &s.quiz {
        parts.push(match seat.state.picked.get(&seat.at) {
            Some(p) => format!("他選 ({})，正解 ({})", p + 1, q.answer + 1),
            None => "（還沒作答，不要說破答案）".into(),
        });
    }
    parts.extend((lecture_lines(s).get(seat.line)).map(|l| format!("老師正講到這句：{l}")));
    let caption = |kind: &str, c: &str| (!c.is_empty()).then(|| format!("{kind}：{c}"));
    parts.extend(
        (s.figure.as_ref())
            .and_then(|f| f.what.as_deref())
            .and_then(|w| caption("圖", w)),
    );
    parts.extend(s.anim.as_ref().and_then(|a| caption("動畫", &a.caption)));
    parts.extend(s.blocks.iter().map(|b| format!("{}：{}", b.label, b.text)));
    parts.extend(s.body.clone());
    if let Some(q) = &s.quiz {
        parts.extend(
            q.choices
                .iter()
                .enumerate()
                .map(|(k, c)| format!("({}) {c}", k + 1)),
        );
        parts.extend(q.why.clone());
    }
    parts.extend(s.bullets.iter().cloned());
    let all = parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    js_slice(&all, 2000).to_owned()
}

/// 額度恢復的時間（台北）：今天「14:05」、明天「明天 14:05」、其他「12/22 14:05」（同網頁 holdClock）
pub fn hold_clock(iso: &str, now_ms: i64) -> Option<String> {
    let at = crate::trend::iso_ms(iso)? / 1000 + 8 * 3600;
    let today = (now_ms / 1000 + 8 * 3600).div_euclid(86_400);
    let day = at.div_euclid(86_400);
    let hm = format!(
        "{:02}:{:02}",
        at.rem_euclid(86_400) / 3600,
        at.rem_euclid(3600) / 60
    );
    Some(match day - today {
        0 => hm,
        1 => format!("明天 {hm}"),
        _ => {
            let (_, m, d) = crate::trend::civil(day);
            format!("{m}/{d} {hm}")
        }
    })
}

/// 舉手送不出去那一句：後端給了原話（額度、老師 AI 用完）照寫；403 是這把金鑰不能舉手（只有站長帳號可以）
pub fn send_failure(e: &crate::api::ApiError) -> String {
    use crate::api::ApiError;
    match e {
        ApiError::Refused(_, d) => d.clone(),
        ApiError::Http(403) => "這個帳號不能舉手（要站長的帳號）".into(),
        ApiError::Http(429) => "問得太快了：每分鐘一題、每天 30 題".into(),
        _ => "舉手沒有送出去，稍後再試".into(),
    }
}

/// 還沒答完的那一題現在寫什麼（同網頁 askBody）
pub fn status_words(s: &AskStatus, now_ms: i64, secs: u64) -> String {
    match s.phase {
        Phase::Queued | Phase::Other => {
            let ahead = s
                .ahead
                .filter(|&n| n > 0)
                .map(|n| format!("（前面還有 {n} 件）"))
                .unwrap_or_default();
            match s.hold_until.as_deref().and_then(|h| hold_clock(h, now_ms)) {
                Some(at) => format!("老師今天能用的 AI 用量用完了，約 {at} 恢復{ahead}——答案出來會自動補上，可以先繼續上課"),
                // 後端寫了她在做什麼（「收到了，在叫老師」）就照寫
                None => typing::waited(
                    &(s.doing.clone())
                        .unwrap_or_else(|| format!("在等老師{ahead}")),
                    secs,
                ),
            }
        }
        Phase::Thinking | Phase::Writing => match s.partial.as_ref().filter(|p| !p.is_empty()) {
            Some(p) => p.clone(),
            None => typing::waited(
                &format!("老師{}", s.doing.as_deref().unwrap_or("在想")),
                secs,
            ),
        },
        Phase::Done => s.answer.clone().unwrap_or_default(),
        Phase::Failed => format!(
            "（老師沒答上來：{}）",
            s.error.as_deref().unwrap_or("不明原因")
        ),
    }
}

impl Ask {
    /// 答完可以點著問的延伸問題：鈕上不排 markdown，拿掉反引號這些記號
    pub fn follow(&self) -> Vec<String> {
        let l = self.answer.as_ref().map(|_| self.questions.iter().take(3));
        (l.into_iter().flatten())
            .map(|q| crate::wiki::plain(q))
            .collect()
    }

    /// 這一題下面寫的字：答案、錯誤、正在盯的進度、不盯了
    pub fn words(&self, now_ms: i64) -> String {
        if let Some(a) = self.answer.as_ref().filter(|a| !a.is_empty()) {
            return a.clone();
        }
        if let Some(e) = &self.error {
            return format!("（老師沒答上來：{e}）");
        }
        let secs = (self.since).map_or(0, |t| (now_ms as u64).saturating_sub(t) / 1000);
        match &self.live {
            Some(_) if self.id == SENDING => typing::waited("送出中", secs),
            Some(s) => match self.writing() {
                Some(p) => typing::tidy(p, self.shown),
                None => status_words(s, now_ms, secs),
            },
            None if self.gave_up => "老師還沒答完，晚點回到這張會自動補上".into(),
            None => "還沒有回答，回到這張會再看一次".into(),
        }
    }

    /// 老師轉給別科時，問題下面那行小字：「轉給韓文老師：問的是助詞」
    pub fn forward_line(&self) -> Option<String> {
        fn text(x: &Option<String>) -> Option<&str> {
            x.as_deref().map(str::trim).filter(|x| !x.is_empty())
        }
        let f = self.forwarded.as_ref()?;
        let why = text(&f.reason).map_or(String::new(), |w| format!("：{w}"));
        Some(format!("轉給{}老師{why}", text(&f.name).unwrap_or("別科")))
    }

    /// 老師畫了圖但 App 畫不出來（只有來源的那幾種、svg 沒過檢查）：回答下面寫這一行
    pub fn figure_line(&self) -> Option<&'static str> {
        (self.figure.as_ref()?.svg.is_none())
            .then_some("（老師畫了一張圖，App 畫不出來，請到網頁上看）")
    }

    /// 老師寫到一半、已經顯示出來的字
    fn writing(&self) -> Option<&str> {
        let p = self.live.as_ref().filter(|_| self.running())?;
        p.partial.as_deref().filter(|p| !p.is_empty())
    }

    /// 還沒有字、在等的那一行（畫面讓它動一動，看得出還在處理）
    pub fn waiting(&self) -> bool {
        self.running() && self.writing().is_none()
    }

    /// 還在跑（排隊、想、寫）
    pub fn running(&self) -> bool {
        self.live.as_ref().is_some_and(|s| !s.ended())
    }

    fn merge(&mut self, s: AskStatus) {
        self.forwarded = s.forwarded.clone().or(self.forwarded.take());
        if s.phase == Phase::Done {
            self.answer = s.answer.clone().or(self.answer.take());
            self.figure = s.figure.clone().or(self.figure.take());
            if !s.sources.is_empty() {
                self.sources = s.sources.clone();
            }
            if !s.questions.is_empty() {
                self.questions = s.questions.clone();
            }
        }
        if s.phase == Phase::Failed {
            self.error = Some(s.error.clone().unwrap_or_else(|| "不明原因".into()));
        }
        self.live = Some(s);
    }
}

/// 這張板書的舉手：問過的每一題（舊的在前）、正在盯哪一題
#[derive(Debug, Default)]
pub struct Hand {
    /// 現在這張的 key（空＝沒有板書）
    pub key: String,
    pub asks: Vec<Ask>,
    /// 歷史讀回來了沒（還沒讀回來時「這張還沒人問過」先不寫）
    pub loaded: bool,
    /// 歷史讀不到（沒權限、沒網路）：照樣能舉手
    pub load_failed: bool,
    /// 送出中或老師在答：送出鈕鎖住（額度暫停時不鎖）
    pub asking: bool,
    /// 送不出去的原因（額度、權限、網路），照後端原話
    pub note: Option<String>,
    /// 盯著時新寫完、還沒念的句子（[`Hand::take_say`] 拿走）
    say: Say,
    speech: Speech,
    watching: Option<i64>,
    /// 上次問的時間、那次帶的 rev：回來時算多久再問
    asked_at: u64,
    rev: Option<String>,
    next_at: u64,
}

/// 要用老師的聲音念的句子（切好、拿掉 markdown 記號）和每句的語氣
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Say {
    /// 這一題的頭幾句：換掉上一題的；不是就接在後面
    pub first: bool,
    pub lines: Vec<(String, Option<String>)>,
}

/// 剛按送出、後端還沒給編號的那一題
const SENDING: i64 = 0;

impl Hand {
    /// 翻到這張：不同張就清掉、停止盯舊的，回 true＝要去讀這張的歷史
    pub fn open(&mut self, key: String) -> bool {
        if key == self.key {
            return false;
        }
        *self = Hand {
            key,
            ..Hand::default()
        };
        !self.key.is_empty()
    }

    /// 這張的歷史讀回來（後端新的在前）。換了張才回來的丟掉；讀回來之前就舉了手的，新的留在最後。
    /// 最新一題還沒答完（沒答案也沒錯誤）就接回去盯
    pub fn loaded(&mut self, key: &str, mut past: Vec<Ask>) {
        if key != self.key {
            return;
        }
        past.reverse();
        past.retain(|p| !self.asks.iter().any(|a| a.id == p.id));
        let latest = past
            .last()
            .filter(|a| a.answer.is_none() && a.error.is_none())
            .map(|a| a.id);
        past.append(&mut self.asks);
        self.asks = past;
        self.loaded = true;
        if let (Some(id), None) = (latest, self.watching) {
            self.watch(id);
        }
    }

    /// 這張的歷史讀不到
    pub fn load_failed(&mut self, key: &str) {
        self.load_failed |= key == self.key;
    }

    /// 「舉手問老師」旁邊那行小字：讀不到、還沒問過；還在讀、有問過的不寫
    pub fn past_line(&self) -> Option<&'static str> {
        if self.load_failed {
            return Some("問過的題讀取失敗，翻到別張再回來會重讀");
        }
        (self.loaded && self.asks.is_empty()).then_some("這張還沒問過")
    }

    /// 送出前：沒字、沒板書、老師還在答上一題就不送；回整理好的問題
    pub fn can_send(&self, raw: &str) -> Option<String> {
        let q = raw.trim();
        (!q.is_empty() && !self.key.is_empty() && !self.asking)
            .then(|| q.chars().take(QUESTION_MAX).collect())
    }

    /// 送出鈕按下去（還沒回來）
    pub fn sending(&mut self, question: &str, now_ms: u64) {
        self.asking = true;
        self.note = None;
        // 馬上看得到自己問的和「送出中」，不等後端回
        self.asks.push(Ask {
            id: SENDING,
            question: question.to_owned(),
            live: Some(AskStatus::default()),
            since: Some(now_ms),
            ..Ask::default()
        });
    }

    /// 送出回來：排進佇列就開始盯；後端當下就回錯（沒排進去）就把錯寫在那一題
    pub fn sent(&mut self, key: &str, id: i64, question: String, error: Option<String>) {
        if key != self.key {
            return;
        }
        let failed = error.is_some();
        let since = self.sending_done();
        // 問過的題還在讀時就送，讀回來的可能已經有這題
        if !self.asks.iter().any(|a| a.id == id) {
            self.asks.push(Ask {
                id,
                question,
                error,
                since,
                ..Ask::default()
            });
        }
        self.asking = false;
        if !failed {
            self.watch(id);
        }
    }

    /// 拿掉「送出中」那一題，回它是什麼時候送的
    fn sending_done(&mut self) -> Option<u64> {
        let i = self.asks.iter().position(|a| a.id == SENDING)?;
        self.asks.remove(i).since
    }

    /// 送不出去（429 額度、403 權限、網路）
    pub fn send_failed(&mut self, key: &str, why: String) {
        if key == self.key {
            self.sending_done();
            self.asking = false;
            self.note = Some(why);
        }
    }

    /// 一次只盯一題
    fn watch(&mut self, id: i64) {
        self.watching = Some(id);
        (self.rev, self.next_at) = (None, 0);
        (self.speech, self.say) = Default::default();
        self.say.first = true;
        self.asking = true;
        if let Some(a) = self.asks.iter_mut().find(|a| a.id == id) {
            a.gave_up = false;
            a.live = Some(AskStatus::default());
            a.shown = 0;
        }
    }

    /// 現在要不要問進度：回要問的那一題 id 和帶去的 rev（等太久就不盯了）
    pub fn due(&mut self, now_ms: u64) -> Option<(i64, Option<String>)> {
        let id = self.watching?;
        if now_ms < self.next_at {
            return None;
        }
        let a = self.asks.iter_mut().find(|a| a.id == id)?;
        if now_ms - *a.since.get_or_insert(now_ms) > GIVE_UP_MS {
            self.watching = None;
            self.asking = false;
            a.live = None;
            a.gave_up = true;
            return None;
        }
        // 問的這段時間不要再問一次（回來時 status 會重排下一次）
        (self.asked_at, self.next_at) = (now_ms, now_ms + ASKING_MS);
        Some((id, self.rev.clone()))
    }

    /// 過了 `ms`：寫到一半的字再長出來一點。回還有沒有要動的（在等、還沒追上），沒有就不用再叫
    pub fn step(&mut self, ms: u64) -> bool {
        let Some(a) = self.asks.iter_mut().find(|a| a.running()) else {
            return false;
        };
        if let Some(to) = a.writing().map(|p| typing::step(p, a.shown, ms)) {
            a.shown = to;
        }
        true
    }

    /// 進度回來：畫上去；答完（且沒在找書）、失敗就不盯了。換了張、換盯別題才回來的丟掉
    pub fn status(&mut self, key: &str, id: i64, s: AskStatus, now_ms: u64) {
        if key != self.key || self.watching != Some(id) {
            return;
        }
        let hold = s.hold_until.is_some();
        let finished = s.ended();
        let stop = (s.phase == Phase::Done && !s.more) || s.phase == Phase::Failed;
        let took = now_ms.saturating_sub(self.asked_at);
        self.next_at = now_ms
            + if hold {
                HOLD_POLL_MS
            } else {
                typing::ask_again(self.rev.as_deref(), s.rev.as_deref(), took)
            };
        self.rev.clone_from(&s.rev);
        if let Some(a) = self.asks.iter_mut().find(|a| a.id == id) {
            if hold {
                a.since = Some(now_ms);
            }
            // 答案好了還在找書（more）會再來幾次：念過了就不再念
            let fresh = a.answer.is_none();
            let moods = s.moods.clone();
            a.merge(s);
            // 邊寫邊念：寫完一句就交一句
            let text = match &a.answer {
                Some(t) => (fresh && finished).then_some(t.as_str()),
                None => a.writing(),
            };
            if let Some(t) = text {
                let new = self.speech.feed_at(t, finished).into_iter();
                (self.say.lines).extend(new.map(|(l, r)| (l, mood_at(&moods, t, r.start))));
            }
        }
        // 額度暫停要等幾個小時：不鎖送出鈕，可以先問別的（新的一題會接手盯）
        self.asking = !hold && !finished;
        if stop {
            self.watching = None;
        }
    }

    /// 新寫完、還沒念的句子；拿一次就沒了，舊的題不念
    pub fn take_say(&mut self) -> Say {
        if self.say.lines.is_empty() {
            return Say::default();
        }
        std::mem::take(&mut self.say)
    }

    /// 問進度失敗（網路斷）：下一秒再問，不等
    pub fn status_failed(&mut self, key: &str, id: i64, now_ms: u64) {
        if key == self.key && self.watching == Some(id) {
            (self.rev, self.next_at) = (None, now_ms + typing::POLL_MS);
        }
    }

    /// 正在盯（要排下一次問）
    pub fn watching(&self) -> bool {
        self.watching.is_some()
    }

    /// 盯著時再過多久該問進度（手機排計時器用；不盯是 None）
    pub fn wait_ms(&self, now_ms: u64) -> Option<u64> {
        self.watching.map(|_| self.next_at.saturating_sub(now_ms))
    }
}

impl Client {
    /// 舉手：排進佇列就回 (id, 當下的錯)。429＝額度（每分鐘 1 題、每天 30 題）、409＝老師 AI 用完，原話在 Refused 裡
    pub fn ask_tutor(
        &self,
        tutor: &str,
        key: &str,
        now: &seat::Now,
        question: &str,
    ) -> Result<(i64, Option<String>)> {
        let body = AskIn {
            slide_key: key,
            slide_text: if now.text.is_empty() { key } else { &now.text },
            source: now.source.as_deref().map(|s| js_slice(s, 500)),
            question,
            // 超過後端的上限整個舉手會 422：不帶就好
            sentence: now.sentence.filter(|n| *n <= 10_000),
        };
        let path = format!("/knowledge/agents/tutor/{}/ask", url_seg(tutor));
        let r: Sent = check_detail(self.post(&path, &body)?)?
            .body_mut()
            .read_json()?;
        Ok((r.id, r.error))
    }

    /// 這一題的進度：GET 只讀，帶上次的 `rev` 後端等到有新的才回；答完、失敗再 POST settle 收尾
    /// （回的同一個形狀），收不成就用讀到的
    pub fn ask_poll(&self, tutor: &str, id: i64, rev: Option<&str>) -> Result<AskStatus> {
        let path = format!("/knowledge/agents/tutor/{}/asks/{id}", url_seg(tutor));
        let now: AskStatus = self.get_json(&path, &typing::hold(rev))?;
        if !now.ended() {
            return Ok(now);
        }
        Ok(self
            .post(&format!("{path}/settle"), &crate::api::empty_object())
            .and_then(check_detail)
            .and_then(|mut r| Ok(r.body_mut().read_json()?))
            .unwrap_or(now))
    }

    /// 坐回這張：先收掉畫面不在時跑完的（收不成照樣讀），再讀這張問過的每一題（新的在前）
    pub fn slide_asks(&self, tutor: &str, key: &str) -> Result<Vec<Ask>> {
        let path = format!("/knowledge/agents/tutor/{}/asks", url_seg(tutor));
        let _ = self.bearer().and_then(|auth| {
            Ok(self
                .agent()
                .post(self.url(&format!("{path}/settle")))
                .header("Authorization", auth)
                .query("slide_key", key)
                .send_json(crate::api::empty_object())?)
        });
        let r: AsksResp = self.get_json(&path, &[("slide_key", key.to_owned())])?;
        Ok(r.asks.into_iter().filter(|a| a.id > 0).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lesson::{Anim, Block, Kind, Quiz};

    fn slide() -> Slide {
        Slide {
            head: "火候".into(),
            blocks: vec![Block {
                label: "是什麼".into(),
                text: "控制熱".into(),
                moods: Vec::new(),
            }],
            body: Some("答案".into()),
            bullets: vec!["要點一".into()],
            quiz: Some(Quiz {
                choices: vec!["甲".into(), "乙".into()],
                answer: 0,
                why: Some("因為".into()),
                hints: vec![],
                level: 1,
                qi: 0,
            }),
            ..Slide::default()
        }
    }

    #[test]
    fn forwarded_says_who_answers() {
        let ask = |v| serde_json::from_value::<Ask>(v).unwrap();
        let json = serde_json::json!({"id": 1, "forwarded": {"to": "ko", "name": "韓文", "reason": "問的是助詞", "at": "x"}});
        let line = |a: &Ask| a.forward_line();
        assert_eq!(line(&ask(json)).unwrap(), "轉給韓文老師：問的是助詞");
        assert_eq!(
            line(&ask(serde_json::json!({"id": 1, "forwarded": null}))),
            None
        );
        // 盯著時才轉的也看得到；之後那次沒帶也不收掉
        let mut h = Hand::default();
        h.open("k".into());
        h.sent("k", 1, "問".into(), None);
        let st = |v| serde_json::from_value::<AskStatus>(v).unwrap();
        h.status(
            "k",
            1,
            st(serde_json::json!({"phase": "queued", "forwarded": {"to": "ko"}})),
            0,
        );
        assert_eq!(line(&h.asks[0]).unwrap(), "轉給別科老師");
        h.status(
            "k",
            1,
            st(serde_json::json!({"phase": "done", "answer": "答"})),
            0,
        );
        assert!(line(&h.asks[0]).is_some());
    }

    #[test]
    fn key_and_text_match_web() {
        let s = slide();
        assert_eq!(slide_key(Some(42), &s), "42:火候");
        assert_eq!(slide_key(None, &s), "0:火候");
        let long = Slide {
            head: "字".repeat(100),
            ..Slide::default()
        };
        assert_eq!(slide_key(Some(7), &long).chars().count(), 64);
        // emoji 佔兩個 UTF-16 單位：照 JS 算，不切開
        let emo = Slide {
            head: "😀".repeat(40),
            ..Slide::default()
        };
        assert_eq!(slide_key(Some(1), &emo), format!("1:{}", "😀".repeat(31)));
        assert_eq!(
            slide_text(&seat(s)),
            "火候\n（還沒作答，不要說破答案）\n是什麼：控制熱\n答案\n(1) 甲\n(2) 乙\n因為\n要點一"
        );
        assert_eq!(slide_text(&Seat::default()), "");
    }

    fn seat(s: Slide) -> Seat {
        Seat {
            slides: vec![s],
            ..Seat::default()
        }
    }

    #[test]
    fn 板書帶作答_題目_圖說_講到哪句() {
        // 選擇題：選了才寫選哪個、正解
        let mut q = seat(slide());
        q.state.picked.insert(0, 1);
        let t = slide_text(&q);
        assert!(t.starts_with("火候\n他選 (2)，正解 (1)\n"), "{t}");
        assert!(!t.contains("不要說破"));
        // 回顧：題目在 ask，翻開或自評過才算看過答案
        let mut r = seat(Slide {
            kind: Kind::Recap,
            head: "上一節還記得嗎？".into(),
            ask: Some("三張表？".into()),
            body: Some("損益".into()),
            ..Slide::default()
        });
        assert_eq!(
            slide_text(&r),
            "上一節還記得嗎？\n題目：三張表？\n（他還沒翻開答案，不要說破答案）\n損益"
        );
        r.reveal = true;
        assert_eq!(slide_text(&r), "上一節還記得嗎？\n題目：三張表？\n損益");
        // 講解很長、講到最後一句：那句、圖說還在，截掉的是後面
        let mut p = seat(Slide {
            blocks: vec![Block {
                label: "是什麼".into(),
                text: format!("{}。最後一句。", "長".repeat(3000)),
                moods: Vec::new(),
            }],
            figure: Some(Figure {
                tool: "wave".into(),
                svg: None,
                url: None,
                depth: None,
                what: Some("時脈".into()),
            }),
            anim: Some(Anim {
                id: 1,
                caption: "水滾".into(),
                src: "/a.mp4".into(),
                poster: None,
            }),
            quiz: None,
            ..slide()
        });
        p.line = 1;
        let t = slide_text(&p);
        assert!(
            t.starts_with("火候\n老師正講到這句：最後一句。\n圖：時脈\n動畫：水滾\n是什麼：長"),
            "{}",
            t.chars().take(60).collect::<String>()
        );
        assert_eq!(t.chars().count(), 2000);
    }

    #[test]
    fn 回答裡老師畫的圖_過了白名單才畫() {
        let ask = |fig: serde_json::Value| {
            serde_json::from_value::<Ask>(
                serde_json::json!({"id": 1, "answer": "答", "figure": fig}),
            )
            .unwrap()
        };
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><circle r="4"/></svg>"#;
        let has = |a: &Ask| a.figure.as_ref().is_some_and(|f| f.svg.is_some());
        // 工具畫好的、舊回答直接一段 svg
        for fig in [
            serde_json::json!({"tool": "plot", "src": {"kind": "line"}, "svg": svg}),
            serde_json::json!(svg),
        ] {
            let a = ask(fig);
            assert_eq!(a.figure.as_ref().unwrap().svg.as_deref(), Some(svg));
            assert_eq!(a.figure_line(), None);
        }
        // 結構圖：Mermaid 原稿在 App 畫
        let a = ask(
            serde_json::json!({"tool": "diagram", "src": "flowchart TD\n  A[\"取指令\"] --> B[\"解碼\"]"}),
        );
        assert!(has(&a), "{a:?}");
        // 只有來源的、沒過白名單的：不畫，寫一行
        for fig in [
            serde_json::json!({"tool": "wave", "src": {"signal": []}}),
            serde_json::json!({"tool": "diagram", "src": "pie\n \"a\": 1"}),
            serde_json::json!({"tool": "sketch", "svg": "<svg onload=\"x\"></svg>"}),
            serde_json::json!("<svg><script>x</script></svg>"),
        ] {
            let a = ask(fig);
            assert!(!has(&a) && a.figure_line().is_some(), "{a:?}");
        }
        // 沒畫、看不懂的形狀：什麼都不寫，整題照樣讀得到
        for fig in [serde_json::json!(null), serde_json::json!(3)] {
            let a = ask(fig);
            assert!(a.figure.is_none() && a.figure_line().is_none());
        }
        // 盯到答完：圖跟著回答一起接上
        let mut h = Hand::default();
        h.open("k".into());
        h.sent("k", 1, "問".into(), None);
        h.due(0);
        let done = serde_json::json!({"phase": "done", "answer": "答", "figure": {"tool": "sketch", "svg": svg}});
        h.status("k", 1, serde_json::from_value(done).unwrap(), 0);
        assert!(has(&h.asks[0]));
    }

    #[test]
    fn 問過的題讀取失敗_不寫還沒問過() {
        let mut h = Hand::default();
        h.open("1:a".into());
        assert_eq!(h.past_line(), None, "還在讀");
        h.load_failed("1:b");
        assert_eq!(h.past_line(), None, "別張的不算");
        h.load_failed("1:a");
        assert!(h.past_line().unwrap().contains("讀取失敗"));
        assert!(h.can_send("問").is_some(), "照樣能舉手");
        // 翻到別張：重來
        h.open("1:b".into());
        h.loaded("1:b", Vec::new());
        assert_eq!(h.past_line(), Some("這張還沒問過"));
    }

    #[test]
    fn 延伸問題的鈕_答完才有_不露記號() {
        let mut a = Ask {
            questions: ["`is_mt76()` 認**哪個**？", "二", "三", "四"]
                .map(Into::into)
                .into(),
            ..Ask::default()
        };
        assert!(a.follow().is_empty());
        a.answer = Some("好".into());
        assert_eq!(a.follow(), ["is_mt76() 認哪個？", "二", "三"]);
    }

    #[test]
    fn words_follow_phase() {
        let now = crate::trend::iso_ms("2026-12-20T04:00:00Z").unwrap();
        let q = AskStatus {
            ahead: Some(2),
            ..AskStatus::default()
        };
        assert_eq!(status_words(&q, now, 0), "在等老師（前面還有 2 件）…");
        let hold = AskStatus {
            hold_until: Some("2026-12-20T06:30:00Z".into()),
            ..AskStatus::default()
        };
        assert!(status_words(&hold, now, 9).contains("約 14:30 恢復"));
        let tmr = AskStatus {
            hold_until: Some("2026-12-20T17:00:00Z".into()),
            ..AskStatus::default()
        };
        assert!(status_words(&tmr, now, 9).contains("約 明天 01:00 恢復"));
        let t = AskStatus {
            phase: Phase::Thinking,
            doing: Some("在翻《料理》".into()),
            ..AskStatus::default()
        };
        assert_eq!(status_words(&t, now, 5), "老師在翻《料理》…（5 秒）");
        let w = AskStatus {
            phase: Phase::Writing,
            partial: Some("先".into()),
            ..AskStatus::default()
        };
        assert_eq!(status_words(&w, now, 9), "先");
        let f = AskStatus {
            phase: Phase::Failed,
            ..AskStatus::default()
        };
        assert_eq!(status_words(&f, now, 9), "（老師沒答上來：不明原因）");
        let odd: AskStatus = serde_json::from_str(r#"{"phase":"reading"}"#).unwrap();
        assert_eq!(odd.phase, Phase::Other);
    }

    #[test]
    fn hand_watches_one_ask_to_the_end() {
        let mut h = Hand::default();
        assert!(h.open("1:a".into()));
        assert!(!h.open("1:a".into()));
        // 讀回來之前就舉了手
        h.sending("新的", 0);
        assert!(h.can_send("再問").is_none());
        assert_eq!(h.asks[0].question, "新的", "馬上看得到自己問的");
        assert_eq!(h.asks[0].words(4000), "送出中…（4 秒）");
        assert!(h.asks[0].waiting() && h.step(50));
        h.sent("1:a", 9, "新的".into(), None);
        assert_eq!(h.asks.len(), 1, "送出中那一題換成有編號的");
        assert!(h.asking);
        // 歷史：後端新的在前；最新那題沒答完，但已經在盯新的，不換
        let past = vec![
            Ask {
                id: 8,
                question: "舊二".into(),
                ..Ask::default()
            },
            Ask {
                id: 7,
                question: "舊一".into(),
                answer: Some("答".into()),
                ..Ask::default()
            },
        ];
        h.loaded("1:a", past);
        assert_eq!(h.asks.iter().map(|a| a.id).collect::<Vec<_>>(), [7, 8, 9]);
        h.sent("1:a", 9, "新的".into(), None);
        assert_eq!(h.asks.len(), 3, "讀回來的已經有這題，不列兩次");
        assert_eq!(h.due(0), Some((9, None)));
        assert_eq!(h.due(10), None, "問的時候不再問");
        let writing = |p: &str, rev: Option<&str>| AskStatus {
            phase: Phase::Writing,
            partial: Some(p.into()),
            rev: rev.map(str::to_owned),
            ..AskStatus::default()
        };
        h.status("1:a", 9, writing("因為**熱", None), 100);
        assert!(h.step(50));
        assert_eq!(h.asks[2].words(0), "因為", "一點一點長出來，記號不露");
        assert!(!h.asks[2].waiting());
        assert!(h.step(1000));
        assert_eq!(h.asks[2].words(0), "因為**熱**");
        assert_eq!(h.take_say(), Say::default(), "一句還沒寫完：不念");
        assert_eq!(h.due(500), None);
        assert_eq!(h.due(1100), Some((9, None)));
        // 寫完一句就念一句；後端會等的，帶著 rev 馬上再問
        h.status("1:a", 9, writing("因為**熱**。所以", Some("4")), 1150);
        let say = h.take_say();
        assert!(say.first);
        assert_eq!(say.lines, [("因為熱。".into(), None)]);
        assert_eq!(h.due(1250), Some((9, Some("4".into()))));
        // 換張才回來的丟掉
        h.status("1:b", 9, AskStatus::default(), 1300);
        let done = AskStatus {
            phase: Phase::Done,
            answer: Some("因為**熱**。所以好了".into()),
            moods: serde_json::from_str(r#"[{"at":8,"mood":"happy"}]"#).unwrap(),
            sources: serde_json::from_str(r#"[{"title":"甲","url":"https://a.com"}]"#).unwrap(),
            ..AskStatus::default()
        };
        h.status("1:a", 9, done, 1400);
        assert_eq!(h.asks[2].sources[0].url, "https://a.com");
        assert!(!h.asking && !h.watching());
        assert_eq!(h.asks[2].words(0), "因為**熱**。所以好了");
        let say = h.take_say();
        assert!(!say.first, "接在念過的後面");
        assert_eq!(say.lines, [("所以好了".into(), Some("happy".into()))]);
        assert_eq!(h.take_say(), Say::default(), "只念一次");
        assert!(!h.step(50), "沒有要動的了");
        assert_eq!(h.can_send("  下一題 ").as_deref(), Some("下一題"));
    }

    #[test]
    fn hand_resumes_unfinished_and_gives_up() {
        let mut h = Hand::default();
        h.open("2:x".into());
        h.loaded(
            "2:x",
            vec![Ask {
                id: 3,
                question: "q".into(),
                ..Ask::default()
            }],
        );
        assert!(h.asking && h.watching());
        // 額度暫停：不鎖送出、放慢、不算次數
        let hold = AskStatus {
            hold_until: Some("2026-12-20T06:30:00Z".into()),
            ..AskStatus::default()
        };
        assert_eq!(h.due(0), Some((3, None)));
        h.status("2:x", 3, hold, 0);
        assert!(!h.asking);
        assert_eq!(h.due(typing::POLL_MS), None);
        assert_eq!(h.due(HOLD_POLL_MS), Some((3, None)));
        h.status_failed("2:x", 3, HOLD_POLL_MS);
        // 一直沒回：過了 GIVE_UP_MS 就不盯
        assert!(h.due(GIVE_UP_MS).is_some());
        h.status_failed("2:x", 3, GIVE_UP_MS);
        assert_eq!(h.due(GIVE_UP_MS + 1000), None);
        assert!(!h.watching() && h.asks[0].gave_up);
        // 換張：清掉
        assert!(h.open("2:y".into()));
        assert!(h.asks.is_empty() && !h.asking);
        // 當下就回錯的不盯
        h.sent("2:y", 5, "q".into(), Some("老師不在".into()));
        assert!(!h.watching() && !h.asking);
        assert_eq!(h.asks[0].words(0), "（老師沒答上來：老師不在）");
    }
}
