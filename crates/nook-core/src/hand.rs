//! 舉手問老師（#643）：上課黑板的每一張都能問。規則照網頁 useAsks／seatLearning.pollAsk／askPanel.askBody
//! （同一支 API、同一個 slide_key 算法，網頁和 App 問過的題互相看得到）；桌面、手機同一份，計時和畫在各平台。
//!
//! 流程：翻到這張 → [`Client::slide_asks`]（先收尾再讀）→ [`Hand::loaded`]；送出 → [`Client::ask_tutor`] → [`Hand::sent`]；
//! 之後各平台照 [`Hand::wait_ms`] 問 [`Hand::due`]，有回 id 就 [`Client::ask_poll`] → [`Hand::status`]。

use std::ops::Range;

use common_pad::carry::{Frozen, Wrote};
use serde::{Deserialize, Serialize};

use crate::api::{check_detail, Client, Result};
use crate::classroom::url_seg;
use crate::lesson::{lecture_lines, Figure, Slide};
use crate::natasha::{mood_at, Cut, Follow, How, MoodAt, Speech};
use crate::picture::Picture;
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
    /// 併到後來問的那題一起答了（別台問的）
    Merged,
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
    let parts = (v["tool"] == "component").then(|| v["src"]["items"].take());
    let src = (v["tool"] == "diagram").then(|| v["src"].as_str().map(str::to_owned));
    let Ok(mut f) = serde_json::from_value::<Figure>(v) else {
        return Ok(None);
    };
    if let Some(src) = src.flatten().filter(|_| f.svg.is_none()) {
        let none = Default::default();
        let (_, figs, _) = crate::wiki::prepare(&format!("```mermaid\n{src}\n```\n"), &none, &none);
        // 黑板和回答的圖不跟主題換色：用淺色那套，自己有底
        f.svg = figs.first().map(|s| crate::wiki::unvar(s));
    }
    f.svg = f.svg.filter(|s| crate::wiki::safe_svg(s));
    f.parts = parts.map(crate::lesson::Piece::list).unwrap_or_default();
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
    /// 老師寫在板子上的（#1300）
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub board: Option<Wrote>,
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
    /// 問的時候帶的圖（手寫板），照 id 拿（[`Client::picture`]）
    #[serde(
        default,
        rename = "attachments",
        deserialize_with = "crate::api::lenient"
    )]
    pub pictures: Vec<Picture>,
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
    /// 答完了、字還在長（以前問過的整則直接顯示）
    #[serde(skip)]
    growing: bool,
    /// 用講的問（請老師先短短回）；排著還沒送的要記著
    #[serde(skip)]
    spoken: bool,
    /// 按下去那一刻的手寫板，還沒送到
    #[serde(skip)]
    ink: Option<Frozen>,
    /// 老師還沒出字他又問了：跟下一題一起答
    #[serde(skip)]
    merged: bool,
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
    /// 用講的問：老師先口語短答（同 Natasha）
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    spoken: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    attachment_ids: Option<[i64; 1]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    board: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    follow: Option<Follow>,
    /// 回應掉了會自己再送：後端看到同一個 key 回第一次那題，不會多問一題
    key: &'a str,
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
        // 選了之後講解那幾格就有為什麼，不寫兩次
        let told = |w: &&String| s.blocks.iter().any(|b| b.text == **w);
        parts.extend(q.why.as_ref().filter(|w| !told(w)).cloned());
    }
    parts.extend(s.bullets.iter().cloned());
    let all = parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    js_slice(&all, 2000).to_owned()
}

/// 這一張點了就問老師的幾句（電腦和手機同一份，同 [`crate::natasha::starters`]）。題目還沒答只給不破答案的；沒有板書是空的
pub fn starters(seat: &Seat) -> &'static [&'static str] {
    let Some(s) = seat.slide() else {
        return &[];
    };
    let open = match &s.quiz {
        Some(_) => seat.state.picked.contains_key(&seat.at),
        None => seat.opened(),
    };
    match s.quiz.is_some() || s.ask.is_some() {
        false => &["我聽不懂，換個說法講", "舉一個例子", "出一題讓我練"],
        true if open => &[
            "為什麼是這個答案？",
            "我聽不懂，換個說法講",
            "再出一題類似的讓我練",
        ],
        true => &[
            "給我一點提示，先不要說答案",
            "這一題在考什麼？",
            "題目裡的詞是什麼意思？",
        ],
    }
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
        ApiError::Http(429) => "問得太快了，過一分鐘再問".into(),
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
        Phase::Merged => "跟下一句一起回".into(),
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
            return if self.growing {
                typing::tidy(a, self.shown)
            } else if self.shown == 0 && a.contains("![") && typing::formatted_start(a) == Some(0) {
                "（圖片沒有說明文字）".into()
            } else {
                a.clone()
            };
        }
        if let Some(e) = &self.error {
            return format!("（老師沒答上來：{e}）");
        }
        let secs = (self.since).map_or(0, |t| (now_ms as u64).saturating_sub(t) / 1000);
        match &self.live {
            Some(_) if matches!(self.id, SENDING | LATER) => typing::waited("送出中", secs),
            Some(s) => match self.writing() {
                Some(_) if self.shown == 0 => typing::waited("老師在寫", secs),
                Some(p) => typing::tidy(p, self.shown),
                None => status_words(s, now_ms, secs),
            },
            None if self.merged => "跟下一句一起回".into(),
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
        (!self.figure.as_ref()?.shown()).then_some("（老師畫了一張圖，App 畫不出來）")
    }

    /// 老師寫到一半、已經顯示出來的字
    fn writing(&self) -> Option<&str> {
        let p = self.live.as_ref().filter(|_| self.running())?;
        p.partial.as_deref().filter(|p| !p.is_empty())
    }

    /// 還沒有字、在等的那一行（畫面讓它動一動，看得出還在處理）
    pub fn waiting(&self) -> bool {
        self.running() && (self.shown == 0 || self.writing().is_none())
    }

    /// 字還在長：在寫，或寫完了還沒全部出來
    pub fn growing(&self) -> bool {
        self.growing || self.running()
    }

    /// 還在跑（排隊、想、寫）
    pub fn running(&self) -> bool {
        self.live.as_ref().is_some_and(|s| !s.ended())
    }

    fn merge(&mut self, s: AskStatus) {
        self.forwarded = s.forwarded.clone().or(self.forwarded.take());
        if s.phase == Phase::Done {
            if let (None, Some(a)) = (&self.answer, &s.answer) {
                let p = self.live.as_ref().and_then(|l| l.partial.as_deref());
                self.shown = typing::resume(a, a, p.unwrap_or(""), self.shown);
                self.growing = self.live.is_some();
            }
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
        // 新一批可能讓原本的文字變成連結。沒有可見字就繼續等，有字則至少顯示第一個完整單位。
        if let Some(t) = self.answer.as_deref().or_else(|| self.writing()) {
            let first = typing::first_visible(t);
            self.shown = if first == 0 {
                0
            } else {
                self.shown.max(first).min(t.len())
            };
            if first == 0 && self.answer.is_some() {
                self.growing = false;
            }
        }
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
    /// 打斷過、併走的題：翻回來時後端還沒記到也不再盯、不再念
    cut: Vec<i64>,
    /// 併到正要送的那句的題：沒送成就回來接著等它
    over: Option<i64>,
    /// 念到一半被打斷的那題他聽到哪，跟著下一句送
    heard: Option<Cut>,
    /// 接下來念的換掉停下來的、念完的那題；不是就接在後面（排著的好幾題照順序念）
    renew: bool,
    /// 盯著時新寫完、還沒念的句子（[`Hand::take_say`] 拿走）
    say: Say,
    speech: Speech,
    /// 老師剛寫在手寫板上、畫面還沒拿的
    board: Option<Wrote>,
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
    /// 哪一題
    pub ask: i64,
    pub lines: Vec<SayLine>,
}

/// 念的一句：字、語氣、在那一題回答的原文哪一段（byte 範圍，畫面標出正在念的）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SayLine {
    pub text: String,
    pub feel: Option<String>,
    pub at: Range<usize>,
}

/// 剛按送出、後端還沒給編號的那一題
const SENDING: i64 = 0;
/// 前一句還在送，排著還沒送的
const LATER: i64 = -1;
/// 打斷時接在寫到一半的字後面，跟後端存的一樣
pub const CUT: &str = "（被你打斷）";

impl Hand {
    /// 翻到這張：不同張就清掉、停止盯舊的，回 true＝要去讀這張的歷史
    pub fn open(&mut self, key: String) -> bool {
        if key == self.key {
            return false;
        }
        let left = self.asks.iter().any(|a| a.id == LATER);
        *self = Hand {
            key,
            cut: std::mem::take(&mut self.cut),
            note: left.then(|| "翻到別張了，排著的那句沒送".into()),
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
        // 沒答案、後面又有問的：那時併到後面那句一起答了
        for i in 1..past.len() {
            let a = &mut past[i - 1];
            a.merged = a.answer.is_none() && a.error.is_none();
        }
        past.retain(|p| !self.asks.iter().any(|a| a.id == p.id));
        let latest = past
            .last()
            .filter(|a| a.answer.is_none() && a.error.is_none() && !self.cut.contains(&a.id))
            .map(|a| a.id);
        past.append(&mut self.asks);
        self.asks = past;
        self.loaded = true;
        if let (Some(id), None) = (latest, self.watching) {
            self.renew = true;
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

    /// 送出前：沒字、沒板書就不送；回整理好的問題
    pub fn can_send(&self, raw: &str) -> Option<String> {
        let q = raw.trim();
        (!q.is_empty() && !self.key.is_empty()).then(|| q.chars().take(QUESTION_MAX).collect())
    }

    /// 要問的一題：馬上看得到自己問的。老師還在送、在答上一題就排在後面，輪到了 [`Hand::send_next`] 才拿得到
    pub fn line_up(&mut self, question: &str, spoken: bool, now_ms: u64) {
        self.note = None;
        self.renew |= !self.asking && !self.asks.iter().any(|a| a.id == LATER);
        self.asks.push(Ask {
            id: LATER,
            question: question.to_owned(),
            live: Some(AskStatus::default()),
            since: Some(now_ms),
            spoken,
            ..Ask::default()
        });
    }

    /// 剛排的那一題帶著這塊手寫板（接在 [`Hand::line_up`] 後面叫）；`temp`：上傳好之前畫面用的圖的 id
    pub fn attach(&mut self, ink: Frozen, temp: i64) {
        if let Some(a) = self.asks.last_mut().filter(|a| a.id == LATER) {
            a.ink = Some(ink);
            a.pictures = vec![Picture { id: temp }];
        }
    }

    /// 送出中那一題帶的手寫板，和 [`Hand::attach`] 給的暫時的 id
    pub fn sending_ink(&self) -> Option<(i64, Frozen)> {
        let a = &self.asks[self.sending_at()?];
        a.pictures.first().map(|p| p.id).zip(a.ink.clone())
    }

    /// 撤權只拿掉還沒送到的板子，回傳要一起移除的暫時縮圖。已送達的問答不動。
    pub fn forget_pending_ink(&mut self) -> Vec<i64> {
        let mut temps = Vec::new();
        for a in &mut self.asks {
            if a.ink.take().is_some() {
                temps.extend(a.pictures.drain(..).map(|p| p.id));
            }
        }
        temps
    }

    /// [`Hand::sent`] 的那一題帶的圖傳好了，是這張；回原本暫時的 id
    pub fn pictured(&mut self, id: i64, picture: i64) -> Option<i64> {
        let a = self.asks.iter_mut().find(|a| a.id == id)?;
        let p = a.pictures.first_mut()?;
        Some(std::mem::replace(&mut p.id, picture))
    }

    /// 現在該送的一題（問題、怎麼問的），拿了就算送出中；前一句還在送、沒有排著的是 None
    pub fn send_next(&mut self) -> Option<(String, How)> {
        if self.asking {
            return None;
        }
        let a = self.asks.iter_mut().find(|a| a.id == LATER)?;
        a.id = SENDING;
        self.asking = true;
        let follow = Follow {
            merge: true,
            cut: self.heard.take(),
        };
        let spoken = a.spoken;
        Some((a.question.clone(), How { spoken, follow }))
    }

    /// 念到一半要停了：第 `id` 題的回答他聽到第 `end` 個 byte（[`SayLine::at`]）。要在 [`Hand::cut`] 之前叫
    pub fn hear_to(&mut self, id: i64, end: usize) {
        let a = self.asks.iter().find(|a| a.id == id);
        let text = a.and_then(|a| a.answer.as_deref().or_else(|| a.writing()));
        self.heard = text.map(|t| Cut::at(id, t, end));
    }

    /// 沒在念的時候要停了：正在寫的那題他看到（聽到）第 `end` 個 byte
    pub fn seen_to(&mut self, end: usize) {
        if let Some(id) = self.watching.filter(|_| self.writing()) {
            self.hear_to(id, end);
        }
    }

    /// 他又問了一句（接著叫 [`Hand::line_up`]）：老師手上那題寫到一半就停掉，回要跟後端說打斷的；
    /// 還沒寫出字的收起來，跟新的這句一起答（#1474，人對談就是這樣，不會先把上一句答完）
    pub fn take_over(&mut self) -> Option<i64> {
        let cut = self.cut();
        let left = self.watching.filter(|id| {
            let a = self.asks.iter().find(|a| a.id == *id);
            a.is_some_and(|a| a.answer.is_none())
        });
        if let Some(id) = left {
            self.merge(id);
            self.over = Some(id);
        }
        cut
    }

    /// 這題跟下一句一起答，不再盯。後端可能剛好已經開始寫了：說他一個字都沒聽到
    fn merge(&mut self, id: i64) {
        self.drop_ask(id);
        self.heard = Some(Cut { job: id, heard: 0 });
        if let Some(a) = self.asks.iter_mut().find(|a| a.id == id) {
            (a.live, a.merged) = (None, true);
        }
    }

    /// 不再盯、不再念這題
    fn drop_ask(&mut self, id: i64) {
        self.cut.push(id);
        if self.cut.len() > 16 {
            self.cut.remove(0);
        }
        (self.watching, self.board) = (None, None);
        self.asking = false;
        (self.speech, self.say) = Default::default();
    }

    /// 有排著的一題，現在就輪到它（[`Hand::send_next`] 拿得到）
    pub fn queued(&self) -> bool {
        !self.asking && self.asks.iter().any(|a| a.id == LATER)
    }

    /// 老師正在寫、已經看得到字了（這時再問就是打斷）
    pub fn writing(&self) -> bool {
        (self.watching)
            .is_some_and(|id| (self.asks.iter()).any(|a| a.id == id && a.writing().is_some()))
    }

    /// 老師寫到一半被打斷：寫到的留著、不再盯，回要跟後端說打斷的那題。
    /// 還沒寫出字（在送、在想、排著）不算打斷，回 None；他真的又問了走 [`Hand::take_over`]。
    /// 不管哪一種，念到一半的都停了：接下來答的那題從頭念
    pub fn cut(&mut self) -> Option<i64> {
        self.renew = true;
        let id = self.watching?;
        let a = self.asks.iter_mut().find(|a| a.id == id)?;
        a.answer = Some(format!("{}{CUT}", a.writing()?));
        a.live = None;
        self.drop_ask(id);
        Some(id)
    }

    /// 送出回來：排進佇列就開始盯；後端當下就回錯（沒排進去）就把錯寫在那一題
    pub fn sent(&mut self, key: &str, id: i64, question: String, error: Option<String>) {
        if key != self.key {
            return;
        }
        let failed = error.is_some();
        // 換在原位：後面可能還有排著的
        let i = self.sending_at();
        let was = i.map(|i| self.asks.remove(i)).unwrap_or_default();
        // 問過的題還在讀時就送，讀回來的可能已經有這題
        if !self.asks.iter().any(|a| a.id == id) {
            let new = Ask {
                id,
                question,
                error,
                since: was.since,
                pictures: was.pictures,
                ..Ask::default()
            };
            self.asks.insert(i.unwrap_or(self.asks.len()), new);
        }
        self.asking = false;
        if failed {
            return self.unmerge();
        }
        self.over = None;
        // 送的時候他又說了一句：馬上送那句，兩句一起答
        if self.queued() {
            self.merge(id);
            self.over = Some(id);
        } else {
            self.watch(id);
        }
    }

    /// 那句沒送成：併過去的那題後端還會答，回來接著等；後面還有排著的就併給它
    fn unmerge(&mut self) {
        if let Some(id) = self
            .over
            .take_if(|_| !self.asks.iter().any(|a| a.id == LATER))
        {
            self.cut.retain(|c| *c != id);
            self.heard = None;
            self.watch(id);
        }
    }

    /// 「送出中」是第幾題
    fn sending_at(&self) -> Option<usize> {
        self.asks.iter().position(|a| a.id == SENDING)
    }

    /// 送不出去（429 額度、403 權限、網路）
    pub fn send_failed(&mut self, key: &str, why: String) {
        if key == self.key {
            if let Some(i) = self.sending_at() {
                self.asks.remove(i);
            }
            self.asking = false;
            self.unmerge();
            self.note = Some(why);
        }
    }

    /// 一次只盯一題
    fn watch(&mut self, id: i64) {
        self.watching = Some(id);
        (self.rev, self.next_at) = (None, 0);
        (self.speech, self.say) = Default::default();
        self.say = Say {
            ask: id,
            ..Say::default()
        };
        self.asking = true;
        if let Some(a) = self.asks.iter_mut().find(|a| a.id == id) {
            (a.gave_up, a.merged) = (false, false);
            a.live = Some(AskStatus::default());
            (a.shown, a.growing) = (0, false);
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
        let mut grew = false;
        for a in self.asks.iter_mut().filter(|a| a.growing) {
            let text = a.answer.as_deref().unwrap_or("");
            a.shown = typing::step(text, a.shown, ms);
            a.growing = a.shown < text.len();
            grew = true;
        }
        let Some(a) = self.asks.iter_mut().find(|a| a.running()) else {
            return grew;
        };
        if let Some(to) = a
            .writing()
            .filter(|_| a.shown > 0)
            .map(|p| typing::step(p, a.shown, ms))
        {
            a.shown = to;
        }
        true
    }

    /// 進度回來：畫上去；答完（且沒在找書）、失敗就不盯了。換了張、換盯別題才回來的丟掉
    pub fn status(&mut self, key: &str, id: i64, mut s: AskStatus, now_ms: u64) {
        if key != self.key || self.watching != Some(id) {
            return;
        }
        if let Some(b) = s.board.take() {
            self.board = Some(b);
        }
        let hold = s.hold_until.is_some();
        if s.phase == Phase::Merged {
            // 別台又問了一句：這題不會有字，翻回來看得到那一句
            self.merge(id);
            self.heard = None;
            return;
        }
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
                (self.say.lines).extend(new.map(|(text, at)| SayLine {
                    feel: mood_at(&moods, t, at.start),
                    text,
                    at,
                }));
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
        let ask = self.say.ask;
        let rest = Say {
            ask,
            ..Say::default()
        };
        let first = std::mem::take(&mut self.renew);
        Say {
            first,
            ..std::mem::replace(&mut self.say, rest)
        }
    }

    /// 老師剛寫在手寫板上的；拿一次就沒了。被打斷的、換了張的不會有
    pub fn take_board(&mut self) -> Option<Wrote> {
        self.board.take()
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
    /// 舉手：排進佇列就回 (id, 當下的錯)。429＝額度、409＝老師 AI 用完，原話在 Refused 裡
    pub fn ask_tutor(
        &self,
        tutor: &str,
        key: &str,
        now: &seat::Now,
        question: &str,
        how: impl Into<How>,
        // 手寫板的圖和 [`Packed::board`](common_pad::carry::Packed)
        board: impl Fn() -> Option<(i64, serde_json::Value)>,
    ) -> Result<(i64, Option<String>)> {
        let request = uuid::Uuid::new_v4().to_string();
        let how = how.into();
        let body = || {
            let (picture, data) = board().unzip();
            AskIn {
                slide_key: key,
                slide_text: if now.text.is_empty() { key } else { &now.text },
                source: now.source.as_deref().map(|s| js_slice(s, 500)),
                question,
                // 超過後端的上限整個舉手會 422：不帶就好
                sentence: now.sentence.filter(|n| *n <= 10_000),
                spoken: how.spoken,
                follow: how.follow.some(),
                attachment_ids: picture.map(|id| [id]),
                board: data,
                key: &request,
            }
        };
        let path = format!("/knowledge/agents/tutor/{}/ask", url_seg(tutor));
        let r: Sent = self.post_brisk(&path, body, check_detail)?;
        Ok((r.id, r.error))
    }

    /// 這一題的進度：GET 只讀，帶上次的 `rev` 後端等到有新的才回；答完、失敗再 POST settle 收尾
    /// （回的同一個形狀），收不成就用讀到的
    pub fn ask_poll(&self, tutor: &str, id: i64, rev: Option<&str>) -> Result<AskStatus> {
        let path = format!("/knowledge/agents/tutor/{}/asks/{id}", url_seg(tutor));
        let now: AskStatus = self.get_brisk(&path, &typing::hold(rev), typing::held(rev))?;
        if !now.ended() {
            return Ok(now);
        }
        let settle = format!("{path}/settle");
        Ok(self
            .post_brisk(&settle, crate::api::empty_object, check_detail)
            .unwrap_or(now))
    }

    /// 打斷正在寫的那一題：後端留下寫到的字；打兩次沒關係，舊後端沒有這支就算了
    pub fn ask_interrupt(&self, tutor: &str, id: i64) -> Result<()> {
        let path = format!(
            "/knowledge/agents/tutor/{}/asks/{id}/interrupt",
            url_seg(tutor)
        );
        check_detail(self.post(&path, &crate::api::empty_object())?)?;
        Ok(())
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

    fn first_reply(phase: Phase, text: &str) -> Hand {
        let mut h = Hand::default();
        h.open("k".into());
        h.sent("k", 1, "問".into(), None);
        let mut reply = AskStatus {
            phase,
            ..Default::default()
        };
        if phase == Phase::Writing {
            reply.partial = Some(text.into());
        } else {
            reply.answer = Some(text.into());
        }
        h.status("k", 1, reply, 10);
        h
    }

    #[test]
    fn first_visible_word_after_formatting() {
        let mut blank = Vec::new();
        for phase in [Phase::Writing, Phase::Done] {
            for text in [
                "熱鍋再下菜",
                "**熱鍋**再下菜",
                "## 熱鍋",
                " 熱鍋再下菜",
                "- 熱鍋",
                "[熱鍋](abc)",
            ] {
                let h = first_reply(phase, text);
                let a = &h.asks[0];
                if a.waiting() || !a.words(10).contains('熱') || a.words(10).contains("再下菜")
                {
                    blank.push((phase, text));
                }
            }
        }
        assert!(blank.is_empty(), "{blank:?}");
    }

    #[test]
    fn wait_for_the_first_link_to_be_complete() {
        let mut h = Hand::default();
        h.open("k".into());
        h.sent("k", 1, "問".into(), None);
        for text in ["**", "## ", "[熱鍋](", "## [熱鍋](", "[熱鍋](abc)再下菜"] {
            h.status(
                "k",
                1,
                AskStatus {
                    phase: Phase::Writing,
                    partial: Some(text.into()),
                    ..Default::default()
                },
                1,
            );
            if text.ends_with("下菜") {
                assert!(!h.asks[0].waiting());
                assert_eq!(h.asks[0].words(1), "[熱鍋](abc)");
            } else {
                h.step(50);
                assert!(h.asks[0].waiting());
                assert!(h.asks[0].words(1).starts_with("老師在寫"));
            }
        }
    }

    #[test]
    fn first_word_shows_before_the_next_tick() {
        for phase in [Phase::Writing, Phase::Done] {
            let mut h = first_reply(phase, "熱鍋再下菜");
            assert_eq!(h.asks[0].words(10), "熱");
            assert!(h.asks[0].growing());
            h.step(50);
            assert_eq!(h.asks[0].words(60), "熱鍋再");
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
            "火候\n（還沒作答，不要說破答案）\n老師正講到這句：控制熱\n是什麼：控制熱\n答案\n(1) 甲\n(2) 乙\n因為\n要點一"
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
                link: None,
                parts: Vec::new(),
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
    fn 點了就問的幾句_沒作答前不破答案() {
        let hint = "給我一點提示，先不要說答案";
        assert!(starters(&Seat::default()).is_empty());
        // 選擇題、練習題：選了、翻開了才問為什麼
        let mut q = seat(slide());
        assert_eq!(starters(&q)[0], hint);
        q.state.picked.insert(0, 1);
        assert_eq!(starters(&q)[0], "為什麼是這個答案？");
        let mut d = seat(Slide {
            quiz: None,
            ask: Some("三張表？".into()),
            ..slide()
        });
        assert_eq!(starters(&d)[0], hint);
        d.reveal = true;
        assert_eq!(starters(&d)[0], "為什麼是這個答案？");
        // 講解的那張
        let p = seat(Slide {
            quiz: None,
            ask: None,
            ..slide()
        });
        assert_eq!(starters(&p).last(), Some(&"出一題讓我練"));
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
        // 零件：名字和部位留著查自己的表；像路徑的、太多個的整份不要，符號照畫
        let parts = |items: serde_json::Value| {
            let a =
                ask(serde_json::json!({"tool": "component", "src": {"items": items}, "svg": svg}));
            assert!(has(&a));
            a.figure.unwrap().parts
        };
        let one = serde_json::json!({"id": "led", "name": "LED", "label": "", "symbol": "led", "mark": ["anode"]});
        let p = parts(serde_json::json!([one, {"id": "resistor"}]));
        assert_eq!((p[0].id.as_str(), p[0].mark[0].as_str()), ("led", "anode"));
        assert_eq!((p.len(), p[1].mark.len()), (2, 0));
        assert!(parts(serde_json::json!([one, {"id": "../led"}])).is_empty());
        assert!(parts(serde_json::json!([{"id": "led", "mark": ["https://a"]}])).is_empty());
        assert!(parts(serde_json::json!([one, one, one, one, one])).is_empty());
        assert!(parts(serde_json::json!("led")).is_empty());
        // 結構圖：Mermaid 原稿在 App 畫
        let a = ask(
            serde_json::json!({"tool": "diagram", "src": "flowchart TD\n  A[\"取指令\"] --> B[\"解碼\"]"}),
        );
        assert!(has(&a), "{a:?}");
        // 黑板不換主題變數：留著就整張黑
        assert!(!format!("{a:?}").contains("var(--"), "{a:?}");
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
        h.line_up("新的", false, 0);
        let (q, how) = h.send_next().unwrap();
        assert_eq!((&*q, how.spoken, how.follow.cut), ("新的", false, None));
        assert_eq!(h.send_next(), None);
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
        assert!((0..20).all(|_| h.step(50)), "還在寫：一直叫");
        assert_eq!(h.asks[2].words(0), "因為**熱**");
        assert_eq!(h.take_say(), Say::default(), "一句還沒寫完：不念");
        assert_eq!(h.due(500), None);
        assert_eq!(h.due(1100), Some((9, None)));
        // 寫完一句就念一句；後端會等的，帶著 rev 馬上再問
        h.status("1:a", 9, writing("因為**熱**。所以", Some("4")), 1150);
        let say = h.take_say();
        assert!(say.first);
        assert_eq!((say.ask, say.lines[0].text.as_str()), (9, "因為熱。"));
        assert_eq!(say.lines[0].at, 0.."因為**熱**。".len(), "標得出原文哪一段");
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
        assert_eq!(
            h.asks[2].words(0),
            "因為**熱**",
            "寫完了也接著長，不一次跳出來"
        );
        assert!((0..100).any(|_| !h.step(50)), "長完就停");
        assert_eq!(h.asks[2].words(0), "因為**熱**。所以好了");
        let say = h.take_say();
        assert!(!say.first, "接在念過的後面");
        assert_eq!(say.lines[0].text, "所以好了");
        assert_eq!(say.lines[0].feel.as_deref(), Some("happy"));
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

    /// 手寫板跟著那一題：排著時還在，送到了換成正式的圖；被打斷、換了張，老師寫的不會跑到板上
    #[test]
    fn 板子跟著那一題_打斷後寫的不上板() {
        let mut pad = crate::picture::board("d");
        pad.down(10., 10., 0, 400., common_pad::Tool::Pen);
        pad.drag(60., 40., 16, 400.);
        pad.up();
        let ink = common_pad::carry::Carry::default().freeze(&pad, 0).unwrap();
        let wrote = || AskStatus {
            phase: Phase::Writing,
            partial: Some("先說。".into()),
            board: serde_json::from_str(r#"{"id":"b","marks":[]}"#).ok(),
            ..AskStatus::default()
        };
        assert!(wrote().board.is_some());
        let mut h = Hand::default();
        h.open("1:a".into());
        h.line_up("一", false, 0);
        h.attach(ink.clone(), -1);
        assert_eq!(h.asks[0].pictures[0].id, -1);
        h.send_next();
        assert_eq!(h.sending_ink(), Some((-1, ink)));
        h.sent("1:a", 1, "一".into(), None);
        assert_eq!(h.pictured(1, 77), Some(-1));
        assert_eq!(h.asks[0].pictures[0].id, 77);
        h.status("1:a", 1, wrote(), 0);
        assert!(h.take_board().is_some());
        assert!(h.take_board().is_none(), "拿一次就沒了");
        h.status("1:a", 1, wrote(), 0);
        h.cut();
        assert!(h.take_board().is_none(), "打斷了");
        h.status("1:a", 1, wrote(), 0);
        assert!(h.take_board().is_none(), "打斷後才回來的");
    }

    /// 一直聊：老師還沒開口就再問，兩句一起答；寫到一半再問是打斷，送他聽到哪；打斷過、併走的翻回來不再盯
    #[test]
    fn 老師在答時再問_沒寫字一起答_寫一半打斷() {
        let writing = |p: &str| AskStatus {
            phase: Phase::Writing,
            partial: Some(p.into()),
            ..AskStatus::default()
        };
        let mut h = Hand::default();
        h.open("1:a".into());
        h.line_up("一", true, 0);
        assert!(h.send_next().unwrap().1.spoken);
        h.sent("1:a", 1, "一".into(), None);
        assert_eq!(h.take_over(), None, "還沒寫出字，不用叫停");
        h.line_up("二", true, 0);
        let (q, how) = h.send_next().expect("馬上送，不等上一題");
        assert_eq!(q, "二");
        let none = Some(Cut { job: 1, heard: 0 });
        assert_eq!((how.follow.merge, how.follow.cut), (true, none));
        assert_eq!(h.asks[0].words(3000), "跟下一句一起回");
        // 上一題的字這時才到：不出現、不念
        h.status("1:a", 1, writing("一的答案。"), 0);
        assert_eq!(h.asks[0].words(3000), "跟下一句一起回");
        assert_eq!(h.take_say(), Say::default());
        h.sent("1:a", 2, "二".into(), None);
        h.status("1:a", 2, writing("先說。再"), 0);
        let say = h.take_say();
        assert!(say.first && say.ask == 2, "只念這一則");
        // 寫到一半打斷：字留著，馬上可以送下一題；晚到的進度不蓋掉
        h.hear_to(2, "先說。".len());
        assert_eq!(h.take_over(), Some(2));
        assert_eq!(h.asks[1].words(0), "先說。再（被你打斷）");
        h.line_up("三", true, 0);
        let cut = h.send_next().unwrap().1.follow.cut;
        assert_eq!(cut, Some(Cut { job: 2, heard: 3 }));
        h.status("1:a", 2, writing("先說。再說。"), 0);
        assert_eq!(h.asks[1].words(0), "先說。再（被你打斷）");
        assert_eq!(h.take_say(), Say::default());
        h.sent("1:a", 3, "三".into(), None);
        h.status("1:a", 3, writing("三號。"), 0);
        assert!(h.take_say().first, "打斷之後問的換掉上一題的");
        // 還在送的時候又問：照問的順序排
        h.line_up("五", true, 0);
        let order =
            |h: &Hand| -> Vec<String> { h.asks.iter().map(|a| a.question.clone()).collect() };
        assert_eq!(order(&h), ["一", "二", "三", "五"]);
        let mut g = Hand::default();
        g.open("1:a".into());
        g.line_up("一", true, 0);
        g.send_next();
        g.line_up("二", true, 0);
        g.sent("1:a", 1, "一".into(), None);
        assert_eq!(order(&g), ["一", "二"]);
        // 排著的翻到別張：說一聲沒送
        h.line_up("四", true, 0);
        h.open("1:b".into());
        assert!(h.note.as_ref().is_some_and(|n| n.contains("沒送")));
        assert!(
            h.asks.is_empty() && h.send_next().is_none(),
            "不送到新的那張"
        );
        h.open("1:a".into());
        let past = Ask {
            id: 2,
            question: "二".into(),
            ..Ask::default()
        };
        h.loaded("1:a", vec![past]);
        assert!(!h.watching(), "打斷過的，後端還沒記到也不再盯");
    }

    fn at(phase: Phase, words: &str) -> AskStatus {
        let words = Some(words.to_owned());
        match phase {
            Phase::Done => AskStatus {
                phase,
                answer: words,
                ..AskStatus::default()
            },
            _ => AskStatus {
                phase,
                partial: words,
                ..AskStatus::default()
            },
        }
    }

    /// 送出排著的下一題、答完，回這題念的是不是換掉前面的
    fn answered(h: &mut Hand, id: i64) -> bool {
        let (q, _) = h.send_next().expect("輪到了");
        h.sent("1:a", id, q, None);
        h.status("1:a", id, at(Phase::Done, "好。"), 0);
        let say = h.take_say();
        assert_eq!((say.ask, say.lines.len()), (id, 1), "要念");
        say.first
    }

    fn asked(qs: &[&str]) -> Hand {
        let mut h = Hand::default();
        h.open("1:a".into());
        for q in qs {
            h.line_up(q, true, 0);
        }
        h
    }

    /// 一句話斷成三段（#1474）：前一段還在送就又說了，只有最後一則回答
    #[test]
    fn 連說三段_只回最後一則() {
        let mut h = asked(&["一", "二", "三"]);
        for id in [1, 2] {
            let (q, how) = h.send_next().expect("送到了就換下一段");
            assert!(how.follow.merge);
            h.sent("1:a", id, q, None);
            assert!(!h.watching() && !h.asking);
        }
        assert!(answered(&mut h, 3));
        let said: Vec<_> = h.asks[..2].iter().map(|a| a.words(0)).collect();
        assert_eq!(said, ["跟下一句一起回"; 2]);
        // 答完了在念，他又說：換掉，帶他聽到哪
        h.hear_to(3, 0);
        assert_eq!(h.take_over(), None);
        h.line_up("四", true, 0);
        assert!(answered(&mut h, 4));
        assert_eq!(h.asks[2].answer.as_deref(), Some("好。"), "答完的照樣留著");
    }

    /// 併過去的那句沒送成：上一題後端還會答，回來接著等；翻回來時後端沒答案的不當成沒答上來
    #[test]
    fn 併過去的沒送成_上一題接著等() {
        for busy in [false, true] {
            let mut h = asked(&["一"]);
            let (q, _) = h.send_next().unwrap();
            h.sent("1:a", 1, q, None);
            h.take_over();
            h.line_up("二", true, 0);
            h.send_next().unwrap();
            if busy {
                h.sent("1:a", 2, "二".into(), Some("老師不在".into()));
            } else {
                h.send_failed("1:a", "斷線".into());
            }
            assert!(h.watching(), "{busy}");
            h.status("1:a", 1, at(Phase::Done, "好。"), 0);
            assert_eq!(h.asks[0].answer.as_deref(), Some("好。"));
            assert!(h.take_say().first);
        }
        let ask = |id| Ask {
            id,
            question: "問".into(),
            ..Ask::default()
        };
        let mut h = Hand::default();
        h.open("1:a".into());
        // 後端新的在前
        h.loaded("1:a", vec![ask(2), ask(1)]);
        assert_eq!(h.asks[0].words(0), "跟下一句一起回");
        assert!(h.watching(), "盯最後那題");
        // 別台又問了一句：這題不會有字
        h.status("1:a", 2, at(Phase::Merged, ""), 0);
        assert!(!h.watching() && !h.asking);
        assert_eq!(h.asks[1].words(0), "跟下一句一起回");
    }

    /// 「換我說」：還在想的不動；他真的說了才一起答
    #[test]
    fn 換我說時還在想的照等_說了才一起答() {
        let mut h = asked(&["一"]);
        assert!(answered(&mut h, 1));
        h.line_up("二", true, 0);
        let (q, _) = h.send_next().unwrap();
        h.sent("1:a", 2, q, None);
        assert_eq!(h.cut(), None);
        assert!(h.watching());
        assert_eq!(h.take_over(), None);
        assert!(!h.watching());
        h.line_up("三", true, 0);
        assert!(answered(&mut h, 3));
    }

    /// 資安條件 7：打斷以後才到的整份答案，不蓋掉寫到一半的字、也不念
    #[test]
    fn 打斷後才到的完整答案不蓋不念() {
        let mut h = asked(&["一"]);
        let (q, _) = h.send_next().unwrap();
        h.sent("1:a", 1, q, None);
        h.status("1:a", 1, at(Phase::Writing, "先說。再"), 0);
        h.take_say();
        h.cut();
        h.status("1:a", 1, at(Phase::Done, "先說。再說。說完了。"), 0);
        assert_eq!(h.asks[0].words(0), "先說。再（被你打斷）");
        assert_eq!(h.take_say(), Say::default());
        assert!(!h.watching() && !h.asking);
    }

    #[test]
    fn finished_fragment_is_not_blank() {
        for text in ["[0, 1]", "[甲](", "**"] {
            let mut h = Hand::default();
            h.open("k".into());
            h.sent("k", 1, "問".into(), None);
            h.status(
                "k",
                1,
                AskStatus {
                    phase: Phase::Done,
                    answer: Some(text.into()),
                    ..Default::default()
                },
                10,
            );
            assert!(!h.asks[0].growing());
            assert_eq!(h.asks[0].words(10), text);
        }
    }

    #[test]
    fn plain_brackets_do_not_stall() {
        let mut stuck = Vec::new();
        for phase in [Phase::Writing, Phase::Done] {
            for text in [
                "[0, 1] 是閉區間。",
                "[1] 先熱鍋再下菜",
                "[甲]與乙",
                "[熱鍋](abc)再下菜",
            ] {
                let mut h = first_reply(phase, text);
                let wait = h.asks[0].waiting();
                let words = h.asks[0].words(10);
                for _ in 0..30 {
                    h.step(50);
                }
                let later = h.asks[0].words(1510);
                if wait || words.trim().is_empty() || later != text {
                    stuck.push((phase, text, wait, words, later));
                }
            }
        }
        assert!(stuck.is_empty(), "{stuck:?}");
    }

    #[test]
    fn partial_link_never_hides_the_first_word() {
        for text in [
            "[複習 f(x，y)](abc)接下來",
            "[複習 f(x,y)](abc)接下來",
            "[練習](abc)接下來",
            "[0，1) 是半開區間。",
            "[0, 1) 是半開區間。",
            "[0, 1) 的定義](abc)接下來",
        ] {
            for (i, _) in text.char_indices().skip(1) {
                let mut h = first_reply(Phase::Writing, &text[..i]);
                if text.starts_with("[複習") && i < text.find("接").unwrap() {
                    assert!(h.asks[0].waiting(), "{}", &text[..i]);
                }
                h.step(50);
                h.status(
                    "k",
                    1,
                    AskStatus {
                        phase: Phase::Writing,
                        partial: Some(text.into()),
                        ..Default::default()
                    },
                    70,
                );
                assert!(
                    !h.asks[0].waiting() && !h.asks[0].words(70).trim().is_empty(),
                    "{}",
                    &text[..i]
                );
            }
        }
        let mut h = first_reply(Phase::Writing, "[0, 1)");
        h.status(
            "k",
            1,
            AskStatus {
                phase: Phase::Writing,
                partial: Some("[0, 1) 的定義](".into()),
                ..Default::default()
            },
            10,
        );
        assert!(h.asks[0].waiting());
        h.status(
            "k",
            1,
            AskStatus {
                phase: Phase::Done,
                answer: Some("[0, 1) 的定義](x)後文".into()),
                ..Default::default()
            },
            20,
        );
        assert_eq!(h.asks[0].words(20), "[0, 1) 的定義](x)");
    }

    #[test]
    fn adjacent_intervals_keep_typing() {
        for text in [
            "[0, 1) 是半開區間，它包含於閉區間 [0, 1]",
            "[0，1) 是半開區間，包含左端點，不包含右端點。",
            "[0, 1) 是半開區間，另一個半開區間則是 (0, 1]",
        ] {
            let mut h = first_reply(Phase::Writing, text);
            for _ in 0..8 {
                h.step(50);
            }
            let shown = h.asks[0].words(410);
            assert!(text.starts_with(&shown) && shown.contains("半開區間"));
            h.status(
                "k",
                1,
                AskStatus {
                    phase: Phase::Done,
                    answer: Some(text.into()),
                    ..Default::default()
                },
                411,
            );
            assert_eq!(h.asks[0].words(411), shown);
            assert_ne!(shown, text);
        }
    }

    #[test]
    fn complete_link_keeps_typing_pace() {
        let mut h = Hand::default();
        h.open("k".into());
        h.sent("k", 1, "問".into(), None);
        for s in ["[鍋](", "[鍋](abc)甲乙丙丁戊己庚辛壬癸"] {
            h.status(
                "k",
                1,
                AskStatus {
                    phase: Phase::Writing,
                    partial: Some(s.into()),
                    ..Default::default()
                },
                10,
            );
            if s.ends_with('(') {
                assert!(h.asks[0].waiting());
                h.step(50);
                assert!(h.asks[0].waiting());
            }
        }
        assert_eq!(h.asks[0].words(10), "[鍋](abc)");
        h.step(50);
        assert_eq!(h.asks[0].words(60), "[鍋](abc)甲乙");
        h.status(
            "k",
            1,
            AskStatus {
                phase: Phase::Done,
                answer: Some("[鍋](abc)甲乙丙丁戊己庚辛壬癸".into()),
                ..Default::default()
            },
            61,
        );
        assert_eq!(h.asks[0].words(61), "[鍋](abc)甲乙");
        h.step(50);
        assert_eq!(h.asks[0].words(111), "[鍋](abc)甲乙丙丁");
    }
    #[test]
    fn code_interval_keeps_typing() {
        let mut h = Hand::default();
        h.open("k".into());
        h.sent("k", 1, "問".into(), None);
        let text = "`[0, 1)` 是半開區間，左閉右開。";
        h.status(
            "k",
            1,
            AskStatus {
                phase: Phase::Writing,
                partial: Some(text.into()),
                ..Default::default()
            },
            10,
        );
        let wait = h.asks[0].waiting();
        let initial = h.asks[0].words(10);
        h.step(50);
        let after = h.asks[0].words(60);
        h.status(
            "k",
            1,
            AskStatus {
                phase: Phase::Done,
                answer: Some(text.into()),
                ..Default::default()
            },
            61,
        );
        let done = h.asks[0].words(61);
        assert!(
            !wait && initial.contains('[') && after.contains('0') && !done.contains("左閉右開"),
            "{wait}, {initial:?}, {after:?}, {done:?}"
        );
    }
    #[test]
    fn teacher_multiline_interval() {
        for sep in ["", "\n"] {
            let paragraph = format!("[0, 1) 是半開區間。{sep}接著說明左閉右開，左端點屬於這個區間，右端點不屬於這個區間。");
            let text = paragraph.as_str();
            let mut h = first_reply(Phase::Writing, text);
            for _ in 0..8 {
                h.step(50);
            }
            let wait = h.asks[0].waiting();
            let after = h.asks[0].words(410);
            h.status(
                "k",
                1,
                AskStatus {
                    phase: Phase::Done,
                    answer: Some(text.into()),
                    ..Default::default()
                },
                411,
            );
            let done = h.asks[0].words(411);
            assert!(
                !wait && after.contains("半開區間") && !done.contains("右端點"),
                "{wait}, {after:?}, {done:?}"
            );
        }
    }
}
