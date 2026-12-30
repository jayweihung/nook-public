//! 影音（設計稿 v5 §2「影音」、§9 第 9 點）：清單、字幕 cues、播放位置，桌面和 Android 共用。
//! 打網頁 /engine/media 同一組端點（`/knowledge/video_assets…`）；cues、source_name、`?last=1` 是後端給 Nook 加在原本那支上的。
//! 播放規則照網頁 usePlaybackResume／useWorkbenchPlayer：開的時候跳到上次的位置（離結尾 5 秒內就從頭），
//! 播放中每 5 秒、暫停、換集、關掉時存；位置動不到 1 秒不存；單句循環播到句尾跳回句首。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::api::{check, copy_limited, lenient_vec, utc_now, ApiError, Client, Result};
use crate::natasha::VISIBLE_MAX;

/// 播放中多久存一次位置（同網頁 SAVE_INTERVAL_MS）
pub const SAVE_EVERY_MS: i64 = 5_000;
/// 上次停在離結尾這麼近，就當聽完了、從頭播（同網頁 RESUME_TAIL_S）
pub const RESUME_TAIL_S: f64 = 5.0;
/// 後端一次只收 0–600 秒的收聽秒數
pub const MAX_LISTENED_S: u32 = 600;
/// 卡片縮圖最大多少位元組
const MAX_THUMB_BYTES: u64 = 4 * 1024 * 1024;

/// 清單的一集（後端 VideoAssetResponse；只收畫面用得到的）
#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub id: i64,
    pub video_id: String,
    pub title: String,
    pub source: String,
    /// 來源的顯示名（podcast_sources.name，沒有就是後端的標籤，再沒有就是 source）
    #[serde(default)]
    pub source_name: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    /// 秒
    #[serde(default)]
    pub duration: Option<i64>,
    #[serde(default)]
    pub upload_date: Option<String>,
    /// `/static/…?exp=&sig=`（簽好的短效網址，6–12 小時）或外站 https；用 [`Client::media_url`] 換成完整網址
    #[serde(default)]
    pub audio_url: Option<String>,
    #[serde(default)]
    pub vtt_zh_url: Option<String>,
    /// 卡片縮圖（外站網址，網頁也是直接拿）；只收 https，見 [`Client::media_thumb`]
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    /// 原網站那一頁（卡片的外開連結）；只開 http(s)，見 [`Asset::webpage`]
    #[serde(default)]
    pub webpage_url: Option<String>,
    #[serde(default)]
    pub has_subtitle: bool,
    /// 整理進 wiki 的狀態，見 [`wiki_badge`]
    #[serde(default)]
    pub wiki_status: Option<String>,
    #[serde(default)]
    pub wiki_slug: Option<String>,
    /// `{done, total, …}`；單位由後端的整理程式定，這裡只做除法
    #[serde(default)]
    pub wiki_progress: Option<serde_json::Value>,
    /// 派給哪一科整理（#821，後端 6320），見 [`wiki_routed`]
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub wiki_routed: Option<crate::wiki_sources::Routed>,
    /// 只有 [`Client::media_one`]（`?fields=cues`）才有
    #[serde(default)]
    pub cues: Option<Vec<Cue>>,
    /// 中譯字幕，跟 cues 一句對一句；只有 [`Client::media_zh`]（`?fields=cues_zh`）才有，沒中譯是空的
    #[serde(default)]
    pub cues_zh: Option<Vec<Cue>>,
}

impl Asset {
    pub fn source_label(&self) -> &str {
        self.source_name.as_deref().unwrap_or(&self.source)
    }

    /// 能交給瀏覽器開的原網頁（網址是外面來的，只收 http、https）
    pub fn webpage(&self) -> Option<&str> {
        self.webpage_url.as_deref().filter(|u| {
            let u = u.to_ascii_lowercase();
            u.starts_with("https://") || u.starts_with("http://")
        })
    }

    /// 可以按「整理進 wiki」：有字幕、還沒排過或上次失敗（同網頁 VideoCard 的 ✦）
    pub fn can_ingest(&self) -> bool {
        self.has_subtitle && can_queue(self.wiki_status.as_deref())
    }

    /// 已經整理好、點徽章可以開的 wiki 頁（去掉 `.md`、`/index`，同網頁 wikiReaderUrl）
    pub fn wiki_page(&self) -> Option<&str> {
        wiki_page(self.wiki_status.as_deref(), self.wiki_slug.as_deref())
    }
}

/// 同 [`Asset::wiki_page`]，書也用這個
pub(crate) fn wiki_page<'a>(status: Option<&str>, slug: Option<&'a str>) -> Option<&'a str> {
    let s = slug?.trim_matches('/');
    let s = s.strip_suffix(".md").unwrap_or(s);
    let s = s.strip_suffix("/index").unwrap_or(s);
    (!s.is_empty() && status == Some("done")).then_some(s)
}

/// 有集在排隊、整理中時，多久重拿一次清單（同網頁 WIKI_POLL_MS）
pub const WIKI_POLL_MS: u64 = 20_000;

/// 卡片角落的 wiki 徽章（同網頁 WikiBadge）；沒排過、不認得的狀態不畫
pub fn wiki_badge(a: &Asset) -> Option<String> {
    wiki_label(a.wiki_status.as_deref(), a.wiki_progress.as_ref())
}

/// 這集派給哪一科整理那句（同 Wiki 來源的「照名冊派給科技：…」）；沒派過是 None
pub fn wiki_routed(a: &Asset) -> Option<String> {
    Some(a.wiki_routed.as_ref()?.line(&[]))
}

/// 排隊、整理中做到哪（後端算好的一句，#906）：「Wiki：前面還有 3 件」「Wiki：已寫 2 頁，1 頁進了 wiki」；沒給就沒有
pub fn wiki_step(a: &Asset) -> Option<String> {
    step_line(a.wiki_status.as_deref(), a.wiki_progress.as_ref())
}

/// 同 [`wiki_step`]，書也用這個
pub(crate) fn step_line(
    status: Option<&str>,
    progress: Option<&serde_json::Value>,
) -> Option<String> {
    let said = |k| Some(progress?.get(k)?.as_str()?.trim()).filter(|s| !s.is_empty());
    // 沒整理成：寫為什麼（跟整理名單同一句），不然只看到能再排一次，排了還是一樣
    if status == Some("failed") {
        return said("error").map(|e| format!("Wiki 沒整理成：{e}"));
    }
    // 停著、暫停的原因優先（排隊的也會有，例如「影音暫停中」），沒有才寫做到哪
    let line = said("wait").or_else(|| said("label"))?;
    wiki_running(status).then(|| format!("Wiki：{line}"))
}

/// 整理到一半停下來了（後端給了 wait，跟整理名單同一句）
fn stopped(progress: Option<&serde_json::Value>) -> bool {
    let w = progress.and_then(|p| p.get("wait")?.as_str());
    w.is_some_and(|w| !w.trim().is_empty())
}

/// 還沒排過、或上次整理失敗（W ✗）的才能再排：後端 /knowledge/wiki/ingest 只把排隊中、整理中、待指定的回原本那筆，
/// 失敗的會重排一筆新的（不然失敗的書、影片就沒有按鈕能重來，#692 行動 64）
pub(crate) fn can_queue(status: Option<&str>) -> bool {
    matches!(status, None | Some("failed"))
}

/// 同 [`wiki_badge`]，書也用這個
pub(crate) fn wiki_label(
    status: Option<&str>,
    progress: Option<&serde_json::Value>,
) -> Option<String> {
    Some(match status? {
        "pending" => "W 排隊".into(),
        "processing" if stopped(progress) => "W 停著".into(),
        "processing" => {
            let n = |k: &str| progress?.get(k)?.as_f64();
            match (n("done"), n("total")) {
                (Some(d), Some(t)) if t > 0. => {
                    format!("W {:.0}%", (d / t * 100.).clamp(0., 100.).round())
                }
                _ => "W 整理中".into(),
            }
        }
        "done" => "W ✓".into(),
        "failed" => "W ✗".into(),
        "unassigned" => "W 待指定".into(),
        _ => return None,
    })
}

/// 有集在排隊或整理中：清單要自己重拿，徽章才會動
pub fn wiki_busy(list: &[Asset]) -> bool {
    list.iter().any(|a| wiki_running(a.wiki_status.as_deref()))
}

pub(crate) fn wiki_running(status: Option<&str>) -> bool {
    matches!(status, Some("pending" | "processing"))
}

/// 網頁的影音頁：新增、刪除、立刻收集播客來源只能在那裡做（不開給 App 的金鑰）
pub const WEB_PAGE: &str = "/engine/media";

/// 403：這把金鑰是加權限前發的
pub const NO_RIGHT: &str = "這個連結還沒有這項權限，到設定按「重新連結」再試一次";

/// 排整理、回建議沒成功的說明
pub fn act_error(e: &ApiError) -> String {
    match e {
        ApiError::Http(403) => NO_RIGHT.into(),
        e => format!("沒成功：{e}"),
    }
}

/// 選集員挑的、等站長按「開始」才整理進 wiki 的一集
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Suggestion {
    pub id: i64,
    pub name: String,
    pub status: String,
}

fn proposed(mut v: serde_json::Value) -> Vec<Suggestion> {
    // 不用 v["items"]：回來的不是物件時 IndexMut 會 panic
    let items = v.get_mut("items").map(|i| i.take()).unwrap_or_default();
    let mut l: Vec<Suggestion> = lenient_vec(items);
    l.retain(|s| s.status == "proposed");
    l
}

/// 一句字幕。後端送 `[開始 ms, 長度 ms, 文字, 是不是廣告]`
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(from = "(i64, i64, String, bool)")]
pub struct Cue {
    pub start_ms: i64,
    pub dur_ms: i64,
    pub text: String,
    pub is_ad: bool,
}

impl From<(i64, i64, String, bool)> for Cue {
    fn from((start_ms, dur_ms, text, is_ad): (i64, i64, String, bool)) -> Self {
        Cue {
            start_ms,
            dur_ms,
            text,
            is_ad,
        }
    }
}

impl Cue {
    pub fn end_ms(&self) -> i64 {
        self.start_ms + self.dur_ms
    }
}

/// 字幕只有整句的起訖，每個字幾時念照長度分（同網頁 karaoke.ts）：字長＋1，句讀結尾再加 4
const PUNCTUATION_PAUSE: usize = 4;

/// 一句裡的一個字：在 `Cue::text` 的哪一段、幾時開始念（ms，可以有小數）
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub range: std::ops::Range<usize>,
    pub start_ms: f64,
    /// 這個字是哪個重點詞（傳進 [`split_cue`] 的 terms 的第幾個）
    pub term: Option<usize>,
}

/// 這集的 wiki 聽力頁（`/knowledge/coach/lesson_page`）：path 是 None 就是還沒整理進 wiki。
/// title、summary、key_sentences、例句、單字圖、語法重點、討論引子是後端 #6056 加的，舊後端沒有（都可以沒有）。
/// 畫的順序照聽力頁：摘要 → 詞彙（圖、例句）→ 重點句（notes）→ 語法重點 → 討論引子
#[derive(Debug, Clone, Deserialize)]
pub struct Lesson {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    /// 多行純文字，可能空
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub vocab: Vec<Term>,
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub key_sentences: Vec<Sentence>,
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub grammar: Vec<Grammar>,
    /// 討論引子
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub discussion: Vec<String>,
    /// 「問你」那句，放在討論引子最上面
    #[serde(default)]
    pub discussion_ask: Option<String>,
}

/// 語法重點：body 是 markdown
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Grammar {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
}

impl Lesson {
    /// 單字圖的 svg 不過 [`crate::wiki::safe_svg`] 的丟掉，只留 title 當文字
    pub fn drop_unsafe_svg(&mut self) {
        for i in self
            .vocab
            .iter_mut()
            .filter_map(|t| t.illustration.as_mut())
        {
            i.drop_unsafe();
        }
    }

    /// 教材開著時給 Natasha 的 [`Seeing::visible`](crate::natasha::Seeing)：單字、重點句各一條。
    /// 放不下時重點句先留 20 條的位置，單字用剩下的
    pub fn seen(&self) -> Vec<String> {
        let words = VISIBLE_MAX - self.key_sentences.len().min(20);
        let words = self.vocab.iter().take(words).map(|t| {
            let pos = Some(t.pos.trim()).filter(|p| !p.is_empty());
            let pos = pos.map_or(String::new(), |p| format!("（{p}）"));
            format!("單字：{}{pos} {}", t.word.trim(), t.zh.trim())
                .trim_end()
                .to_owned()
        });
        let keys = self.key_sentences.iter().map(|s| {
            let zh = s.zh.as_deref().unwrap_or("");
            format!("重點句：{} {}", s.en.trim(), zh.trim())
                .trim_end()
                .to_owned()
        });
        words.chain(keys).take(VISIBLE_MAX).collect()
    }
}

/// 重點詞：原形、詞性、中文、例句、單字圖
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Term {
    pub word: String,
    #[serde(default)]
    pub pos: String,
    #[serde(default)]
    pub zh: String,
    /// 壞的當沒有
    #[serde(default, deserialize_with = "lenient_opt")]
    pub example: Option<Sentence>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub illustration: Option<Illustration>,
}

impl Term {
    /// 聽發音的連結（[`crate::audio::fetch`] 收的 `say:`，用念稿念這個字，同 Wiki 單字卡沒剪好音檔時）；字不能念就 None
    pub fn sound(&self) -> Option<String> {
        Some(format!(
            "{}{}",
            crate::audio::SAY_URL,
            crate::wiki::pct(self.word.trim())
        ))
        .filter(|l| crate::audio::playable(l))
    }
}

/// 讀不懂就當 None（一個詞的例句或圖壞了，不拖垮整份）
fn lenient_opt<'de, D, T>(d: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}

/// 單字圖（wiki 整理 agent 畫的 `<svg data-illustration>`，自帶背景、不換主題色）：
/// title 是「詞：一句話記憶點」、desc 是圖畫了什麼；svg 是 None 就只顯示 title。
/// 沒有 svg 的詞，後端可能給一張 AI 畫的去背貼圖 image（`/static/….webp`，[`crate::api::Client::lesson_paint`] 拿）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Illustration {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub svg: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
}

impl Illustration {
    /// 不過 [`crate::wiki::safe_svg`] 的 svg 丟掉
    pub(crate) fn drop_unsafe(&mut self) {
        self.svg = (self.svg.take())
            .filter(|s| crate::wiki::safe_svg(s))
            .map(|s| crate::wiki::xml_mark(&s));
    }

    /// 圖底下那行；貼圖的 title 只是「詞：中文」，卡片上已經有，改說是 AI 畫的
    pub fn cap(&self) -> Option<&str> {
        match self.image {
            Some(_) => Some("AI 畫的"),
            None => Some(self.title.as_str()).filter(|c| !c.is_empty()),
        }
    }
}

/// 重點句、詞的例句（例句的英文欄位叫 sentence）：英文、中文；start／end 是這集的秒數（解不出是 None，不能點）
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Sentence {
    #[serde(alias = "sentence")]
    pub en: String,
    #[serde(default)]
    pub zh: Option<String>,
    #[serde(default)]
    pub start: Option<f64>,
    #[serde(default)]
    pub end: Option<f64>,
    /// 重點句底下的條列（例句沒有）
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub notes: Vec<String>,
}

impl Sentence {
    /// 點了要跳到哪（ms）；沒給、不是數字、負的都不能跳
    pub fn start_ms(&self) -> Option<i64> {
        self.start
            .filter(|s| s.is_finite() && *s >= 0.)
            .map(|s| (s * 1000.).round() as i64)
    }

    /// 念到哪（ms）；沒給、不是數字、不在開頭之後都是 None
    pub fn end_ms(&self) -> Option<i64> {
        let s = self.start_ms()?;
        self.end
            .filter(|e| e.is_finite())
            .map(|e| (e * 1000.).round() as i64)
            .filter(|&e| e > s)
    }

    /// 播到 ms 時正在念這句：開頭 ≤ ms ＜ 結尾（沒結尾的不標）
    pub fn playing(&self, ms: i64) -> bool {
        self.start_ms()
            .zip(self.end_ms())
            .is_some_and(|(s, e)| (s..e).contains(&ms))
    }
}

/// 詞彙表寫原形、字幕是實際念的，每段後面可以接這些詞尾（同網頁 termPattern，照這個順序試）
const TERM_SUFFIXES: [&str; 7] = ["s", "es", "d", "ed", "ing", "'s", ""];

/// 重點詞在（已轉小寫的）句子裡出現的範圍，不重疊（同網頁 termPattern 的 matchAll：
/// `(?<![a-z])` 各段＋可有詞尾、段間 `\s+`、`(?![a-z])`）
fn term_hits(lower: &str, term: &str) -> Vec<std::ops::Range<usize>> {
    let parts: Vec<String> = term.split_whitespace().map(str::to_lowercase).collect();
    if parts.is_empty() {
        return Vec::new();
    }
    let az = |i: usize| lower.as_bytes().get(i).is_some_and(u8::is_ascii_lowercase);
    let mut out = Vec::new();
    let mut from = 0;
    for (i, _) in lower.char_indices() {
        if i < from || (i > 0 && az(i - 1)) {
            continue;
        }
        if let Some(end) = term_rest(lower, &parts, i) {
            out.push(i..end);
            from = end;
        }
    }
    out
}

/// 重點詞在這句的哪裡（第一個）
pub(crate) fn term_hit(text: &str, term: &str) -> Option<std::ops::Range<usize>> {
    term_hits(&text.to_ascii_lowercase(), term)
        .into_iter()
        .next()
}

/// 從 `pos` 起對 `parts`，對到回結尾；詞尾照 [`TERM_SUFFIXES`] 的順序試（同 regex 的回溯）
fn term_rest(lower: &str, parts: &[String], pos: usize) -> Option<usize> {
    let (part, more) = parts.split_first()?;
    let after = pos + part.len();
    if !lower.get(pos..)?.starts_with(part.as_str()) {
        return None;
    }
    TERM_SUFFIXES.iter().find_map(|sfx| {
        let end = after + sfx.len();
        if !lower.get(after..)?.starts_with(sfx) {
            return None;
        }
        let tail = &lower[end..];
        if more.is_empty() {
            return (!tail.as_bytes().first().is_some_and(u8::is_ascii_lowercase)).then_some(end);
        }
        let gap = tail.len() - tail.trim_start().len();
        if gap == 0 {
            return None;
        }
        term_rest(lower, more, end + gap)
    })
}

/// 把一句拆成字、照字長加權分時間（同網頁 splitCue；字長照 JS 的 UTF-16 長度算）；
/// 有 terms 就把念到重點詞的字標上（長的先標：「social media」不會被「social」切開；廣告句傳空的）
pub fn split_cue(c: &Cue, terms: &[Term]) -> Vec<Word> {
    let t = &c.text;
    let mut ranges = Vec::new();
    let mut from = None;
    for (i, ch) in t.char_indices() {
        match (ch.is_whitespace(), from) {
            (true, Some(s)) => {
                ranges.push(s..i);
                from = None;
            }
            (false, None) => from = Some(i),
            _ => {}
        }
    }
    if let Some(s) = from {
        ranges.push(s..t.len());
    }
    let weight = |r: &std::ops::Range<usize>| {
        let w = &t[r.clone()];
        let pause = if w.ends_with([',', '.', ';', ':', '!', '?']) {
            PUNCTUATION_PAUSE
        } else {
            0
        };
        w.encode_utf16().count() + 1 + pause
    };
    let total: usize = ranges.iter().map(weight).sum();
    let mut elapsed = 0;
    let mut out: Vec<Word> = ranges
        .into_iter()
        .map(|range| {
            let start_ms = c.start_ms as f64 + c.dur_ms as f64 * (elapsed as f64 / total as f64);
            elapsed += weight(&range);
            Word {
                range,
                start_ms,
                term: None,
            }
        })
        .collect();
    // 只轉 ASCII 小寫，位元組位置才對得上原句（`[a-z]` 的判斷也只看 ASCII）
    let lower = t.to_ascii_lowercase();
    let mut order: Vec<usize> = (0..terms.len()).collect();
    order.sort_by_key(|&k| std::cmp::Reverse(terms[k].word.encode_utf16().count()));
    for k in order {
        for hit in term_hits(&lower, &terms[k].word) {
            let words: Vec<usize> = (0..out.len())
                .filter(|&i| out[i].range.start < hit.end && out[i].range.end > hit.start)
                .collect();
            if words.iter().any(|&i| out[i].term.is_some()) {
                continue;
            }
            for i in words {
                out[i].term = Some(k);
            }
        }
    }
    out
}

/// 到 `ms` 為止開始念的字數，正在念的那個也算（同網頁 saidCount）
pub fn said_count(words: &[Word], ms: f64) -> usize {
    words.iter().take_while(|w| w.start_ms <= ms).count()
}

// ---- 練習模式（同網頁 listening-practice：DictationMode、ClozeMode、listeningPracticeUtils） ----

/// 填空難度：簡單一句挖一個最長的字、中等 1–3 個、困難一半以上
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ClozeLevel {
    Easy,
    #[default]
    Medium,
    Hard,
}

/// 這些字不挖（同網頁 STOPWORDS）
const STOPWORDS: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "in", "on", "at", "to", "for", "of", "with", "by",
    "from", "is", "are", "was", "were", "be", "been", "being", "have", "has", "had", "do", "does",
    "did", "will", "would", "could", "should", "may", "might", "shall", "can", "need", "must",
    "it", "its", "i", "me", "my", "we", "us", "our", "you", "your", "he", "him", "his", "she",
    "her", "they", "them", "their", "this", "that", "these", "those", "what", "which", "who",
    "whom", "how", "not", "no", "so", "if", "then", "than", "too", "very", "just", "about", "up",
    "out", "as",
];

/// 只留英文字母、轉小寫（挑要挖哪個字用）
fn letters(w: &str) -> String {
    w.chars()
        .filter(char::is_ascii_alphabetic)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// 比對答案用：只留英文字母和 `'`、轉小寫（同網頁 `replace(/[^a-zA-Z']/g, '').toLowerCase()`）
fn answer_key(w: &str) -> String {
    w.chars()
        .filter(|c| c.is_ascii_alphabetic() || *c == '\'')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// 能挖的字：4 個字母以上、不是虛詞；一個都沒有再放寬到 3 個字母
fn candidates(words: &[&str]) -> Vec<usize> {
    for min in [4, 3] {
        let c: Vec<usize> = (0..words.len())
            .filter(|&i| {
                let w = letters(words[i]);
                w.len() >= min && !STOPWORDS.contains(&w.as_str())
            })
            .collect();
        if !c.is_empty() {
            return c;
        }
    }
    Vec::new()
}

/// 一句要挖哪幾個字（字是照空白切的第幾個；同網頁 getKeywordIndices）
pub fn cloze_blanks(text: &str, level: ClozeLevel) -> Vec<usize> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let c = candidates(&words);
    if c.is_empty() {
        return c;
    }
    let count = match level {
        ClozeLevel::Easy => {
            // 最長的那個，一樣長取前面的
            let mut best = c[0];
            let mut len = 0;
            for &i in &c {
                let l = letters(words[i]).len();
                if l > len {
                    len = l;
                    best = i;
                }
            }
            return vec![best];
        }
        ClozeLevel::Hard => c.len().div_ceil(2).max(1),
        ClozeLevel::Medium => c.len().min((words.len() / 5).clamp(1, 3)),
    };
    // 平均分散挑
    let step = c.len() as f64 / count as f64;
    (0..count).map(|i| c[(i as f64 * step) as usize]).collect()
}

/// 填空答對沒（大小寫、標點不算）
pub fn cloze_ok(answer: &str, word: &str) -> bool {
    answer_key(answer) == answer_key(word)
}

/// 聽寫簡單模式的提示：每個字留第一個字母，其他字母換成 `_`，標點留著（同網頁 generateHint）
pub fn hint(text: &str) -> String {
    text.split_whitespace()
        .map(|w| {
            let mut first = true;
            w.chars()
                .map(|ch| match ch.is_ascii_alphabetic() {
                    true if first => {
                        first = false;
                        ch
                    }
                    true => '_',
                    false => ch,
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 聽寫對答案：照位置一個字一個字比（同網頁 diffWords）；回正確句子的每個字和對不對
pub fn diff_words(input: &str, correct: &str) -> Vec<(String, bool)> {
    let got: Vec<&str> = input.split_whitespace().collect();
    correct
        .split_whitespace()
        .enumerate()
        .map(|(i, w)| {
            let ok = answer_key(w) == answer_key(got.get(i).copied().unwrap_or(""));
            (w.to_owned(), ok)
        })
        .collect()
}

/// 聽寫從哪句開始：第一句不是廣告的（全是廣告就第 0 句）
pub fn first_playable(cues: &[Cue]) -> usize {
    cues.iter().position(|c| !c.is_ad).unwrap_or(0)
}

/// 聽寫的下一句：跳過廣告；後面沒有了是 None
pub fn next_playable(cues: &[Cue], i: usize) -> Option<usize> {
    (i + 1..cues.len()).find(|&j| !cues[j].is_ad)
}

/// 某一天（YYYY-MM-DD，台北）聽看了幾秒
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Listened {
    pub day: String,
    pub seconds: u32,
}

/// 統計頁最下面那句：後端從這天才開始記收聽秒數
pub const LISTENED_SINCE: &str = "從 2026/12/15 開始記錄，更早的沒有資料";
/// 上面那天（年曆把更早的格子畫淡）
pub const LISTENED_SINCE_DAY: &str = "2026-12-15";

/// 統計頁給 Natasha 看的：近 30 天有聽的那幾天各幾分鐘（圖上沒有字，只收畫面的字會漏掉）
pub fn listened_days(days: &[Listened]) -> Vec<String> {
    days[days.len().saturating_sub(30)..]
        .iter()
        .filter(|d| d.seconds > 0)
        .map(|d| format!("{} 聽了 {} 分鐘", d.day, d.seconds.div_ceil(60)))
        .collect()
}

/// 統計頁上面那行：（哪一天, 多久）。day 是 None 或不在裡面就看今天（最後一筆）；一筆都沒有是 None
pub fn listened_line(days: &[Listened], day: Option<&str>) -> Option<(String, String)> {
    let last = days.last()?;
    let d = days
        .iter()
        .find(|d| Some(d.day.as_str()) == day)
        .unwrap_or(last);
    let mut date = d
        .day
        .splitn(3, '-')
        .skip(1)
        .map(|n| n.trim_start_matches('0'));
    let (m, n) = (date.next()?, date.next()?);
    let today = if d.day == last.day {
        "（今天）"
    } else {
        ""
    };
    let time = match d.seconds {
        0 if d.day.as_str() < LISTENED_SINCE_DAY => "沒有紀錄".into(),
        0 => "沒有聽".into(),
        s => crate::wiki_read::duration(s),
    };
    Some((format!("{m} 月 {n} 日{today}"), time))
}

/// 一集播到哪（GET 回的；沒播過是 0、None、None）
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Playback {
    #[serde(default)]
    pub position_seconds: f64,
    #[serde(default)]
    pub duration_seconds: Option<f64>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// 送出的播放位置。帶 updated_at：比伺服器那筆舊的不寫、回伺服器現值；listened_seconds 加進今天的收聽秒數
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SavePlayback {
    pub position_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
    pub updated_at: String,
    pub listened_seconds: u32,
}

/// 路徑裡的一段：只留 `[A-Za-z0-9-._~]`，其他照位元組轉成 `%XX`（video_id 可能是書名做的 slug，有中文、空白）
pub(crate) fn seg(s: &str) -> Result<String> {
    if s.is_empty() || s == "." || s == ".." {
        return Err(ApiError::Parse(format!("video_id 不對：{s:?}")));
    }
    Ok(s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect())
}

impl Client {
    /// 全部的集，新的在前（同網頁 VideoGrid：limit 2000）
    pub fn media_list(&self) -> Result<Vec<Asset>> {
        self.get_kept("/knowledge/video_assets", &[("limit", "2000".into())])
    }

    /// 一集，連字幕 cues；沒有這集是 None
    pub fn media_one(&self, video_id: &str) -> Result<Option<Asset>> {
        let list: Vec<Asset> = self.get_json(
            "/knowledge/video_assets",
            &[("video_id", video_id.into()), ("fields", "cues".into())],
        )?;
        Ok(list.into_iter().find(|a| a.video_id == video_id))
    }

    /// 這集的中譯字幕（跟 cues 一句對一句）；沒中譯、後端還不認得 cues_zh 都是空的。
    /// 跟 [`Client::media_one`] 分開要：舊後端看不懂 `fields=cues,cues_zh` 時才不會連英文字幕都拿不到
    pub fn media_zh(&self, video_id: &str) -> Result<Vec<Cue>> {
        let list: Vec<Asset> = self.get_json(
            "/knowledge/video_assets",
            &[("video_id", video_id.into()), ("fields", "cues_zh".into())],
        )?;
        Ok(list
            .into_iter()
            .find(|a| a.video_id == video_id)
            .and_then(|a| a.cues_zh)
            .unwrap_or_default())
    }

    /// 這集的聽力教材：重點詞（同網頁 VideoWorkbench：只來自 wiki 聽力頁的詞彙表）、摘要、重點句、單字圖
    pub fn lesson_page(&self, video_id: &str) -> Result<Lesson> {
        let mut l: Lesson = self.get_json(
            "/knowledge/coach/lesson_page",
            &[
                ("video_id", video_id.into()),
                (
                    "fields",
                    "vocab,vocab_detail,key_sentences,grammar,discussion,summary,title".into(),
                ),
                ("illustrations", "true".into()),
            ],
        )?;
        l.drop_unsafe_svg();
        Ok(l)
    }

    /// 選集員挑的影片（同網頁 VideoSuggestions）
    pub fn media_suggestions(&self) -> Result<Vec<Suggestion>> {
        Ok(proposed(self.get_json(
            "/knowledge/wiki/queue/recent",
            &[("kind", "video".into()), ("limit", "100".into())],
        )?))
    }

    /// 回一件建議：true 是「開始」（排給影音編纂），false 是「不要」
    pub fn answer_suggestion(&self, id: i64, start: bool) -> Result<()> {
        let what = if start { "start" } else { "cancel" };
        let resp = self.post(
            &format!("/knowledge/wiki/queue/{id}/{what}"),
            &serde_json::json!({}),
        )?;
        check(resp).map(drop)
    }

    /// 把這集排進 wiki 整理（卡片的 ✦）
    pub fn ingest_video(&self, video_id: &str) -> Result<()> {
        let resp = self.post(
            "/knowledge/wiki/ingest",
            &serde_json::json!({"kind": "video", "id": video_id}),
        )?;
        check(resp).map(drop)
    }

    /// 把書架上這本排進 wiki 整理（書架的「整理到 Wiki」），回排好的狀態：
    /// pending（排隊）或 unassigned（沒有對應的學院，等指定）。排過的後端回原本那筆、不會重排
    pub fn ingest_book(&self, book_id: i64) -> Result<String> {
        #[derive(Deserialize)]
        struct Queued {
            status: String,
        }
        let resp = self.post(
            "/knowledge/wiki/ingest",
            &serde_json::json!({"kind": "book", "id": book_id.to_string()}),
        )?;
        Ok(check(resp)?.body_mut().read_json::<Queued>()?.status)
    }

    /// 每集播到哪（video_id → 位置；同網頁 VideoGrid）
    pub fn media_playbacks(&self) -> Result<HashMap<String, Playback>> {
        self.get_kept("/knowledge/video_assets/playback", &[])
    }

    /// 近一年每天聽看了幾秒（台北的日子，舊到新，最後一筆是今天，沒聽的天是 0）；影音頁「統計」
    pub fn media_daily(&self) -> Result<Vec<Listened>> {
        #[derive(Deserialize)]
        struct Raw {
            daily: Vec<Listened>,
        }
        let r: Raw = self.get_json(
            "/knowledge/video_assets/playback",
            &[("daily", "366".into())],
        )?;
        Ok(r.daily)
    }

    pub fn playback(&self, video_id: &str) -> Result<Playback> {
        self.get_json(
            &format!("/knowledge/video_assets/{}/playback", seg(video_id)?),
            &[],
        )
    }

    /// 存播放位置，回伺服器現值（送的比伺服器舊就是伺服器那筆）
    pub fn save_playback(&self, video_id: &str, p: &SavePlayback) -> Result<Playback> {
        let resp = self.post(
            &format!("/knowledge/video_assets/{}/playback", seg(video_id)?),
            p,
        )?;
        Ok(check(resp)?.body_mut().read_json()?)
    }

    /// 卡片縮圖：只拿 https（不帶金鑰，外站看不到 Bearer）；其他網址回 [`ApiError::Insecure`]
    pub fn media_thumb(&self, url: &str) -> Result<Vec<u8>> {
        if !is_https(url) {
            return Err(ApiError::Insecure);
        }
        let resp = check(self.agent().get(url).call()?)?;
        let mut out = Vec::new();
        copy_limited(resp, &mut out, MAX_THUMB_BYTES)?;
        Ok(out)
    }

    /// 清單裡的 audio_url／vtt 換成能播的完整網址：`/static/…` 接在後端網址後面、外站只收 https，其他 None。
    /// 簽章在網址裡，播放器不用帶金鑰（後端的靜態檔也不收 Bearer）
    pub fn media_url(&self, u: &str) -> Option<String> {
        if u.starts_with("/static/") {
            Some(self.url(u))
        } else if is_https(u) {
            Some(u.to_owned())
        } else {
            None
        }
    }
}

fn is_https(u: &str) -> bool {
    u.get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
}

/// 「繼續播放」那集：清單裡有、最後播的（updated_at 最新；同網頁 resumeLastPlayed）
pub fn last_played<'a>(list: &'a [Asset], played: &HashMap<String, Playback>) -> Option<&'a Asset> {
    list.iter()
        .filter_map(|a| Some((a, played.get(&a.video_id)?.updated_at.as_deref()?)))
        .max_by(|x, y| x.1.cmp(y.1))
        .map(|(a, _)| a)
}

/// 清單上那一條的進度（0–1）：有長度才算
pub fn fraction(a: &Asset, p: Option<&Playback>) -> Option<f32> {
    let p = p?;
    let d = p.duration_seconds.or(a.duration.map(|d| d as f64))?;
    (d > 0.).then(|| (p.position_seconds / d).clamp(0., 1.) as f32)
}

/// `ms` 正在念的那句；在兩句中間（沒人講話）是 None
pub fn cue_at(cues: &[Cue], ms: i64) -> Option<usize> {
    let i = cues.partition_point(|c| c.start_ms <= ms).checked_sub(1)?;
    (ms < cues[i].end_ms()).then_some(i)
}

/// 給 Natasha 的「這句」：正在念的那句，兩句中間算剛念完的那句；還沒開始念、沒逐字稿是 None。
/// 前後一分鐘的字幕後端照位置自己讀，這裡只指出是哪一句
pub fn line_at(cues: &[Cue], ms: i64) -> Option<&str> {
    let i = cues.partition_point(|c| c.start_ms <= ms).checked_sub(1)?;
    Some(cues[i].text.trim()).filter(|s| !s.is_empty())
}

/// 影音「講解這句」送的那句（兩邊同一句）；那句字幕放 `context.media.selection`
pub const EXPLAIN_ASK: &str = "講解正在播的這句";

/// 開一集時從哪裡播（秒）：上次的位置；離結尾 5 秒內就從頭
pub fn resume_at(p: &Playback, duration: Option<f64>) -> f64 {
    let pos = p.position_seconds.max(0.);
    match p.duration_seconds.or(duration) {
        Some(d) if pos >= d - RESUME_TAIL_S => 0.,
        _ => pos,
    }
}

/// 循環：單句（cues 的第幾句）、A-B（先按 A 記起點，再按 B 定終點）
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Loop {
    #[default]
    Off,
    Cue(usize),
    /// 按了 A，還沒按 B（不循環）
    A(i64),
    Ab(i64, i64),
}

impl Loop {
    /// 按 B：前面要先按過 A，而且終點在起點後面；不然不變
    pub fn mark_b(self, ms: i64) -> Loop {
        match self {
            Loop::A(a) if ms > a => Loop::Ab(a, ms),
            l => l,
        }
    }

    /// 播到 `ms` 時要跳回哪裡（ms）；沒在循環、還沒到尾巴是 None
    pub fn back(self, cues: &[Cue], ms: i64) -> Option<i64> {
        let (a, b) = match self {
            Loop::Cue(i) => {
                let c = cues.get(i)?;
                (c.start_ms, c.end_ms())
            }
            Loop::Ab(a, b) => (a, b),
            Loop::Off | Loop::A(_) => return None,
        };
        (ms >= b).then_some(a)
    }
}

/// 跟讀兩次回報之間最多差多少（ms，播放時間）：差更多是拉進度條、跳句，不算「念過句尾」
const SHADOW_GAP_MS: i64 = 1000;

/// 跟讀（每句念完自動停，學 Language Reactor 的 auto-pause、LanguageShadow 的跟讀）：播放器邊播邊報位置，
/// 從句子裡面一路播過句尾就回 true 要停，讓人跟著念一遍再按播放。跳句、拉進度條不算；廣告句不停；
/// 單句、A-B 循環中不停（循環自己會跳回去）。桌面 media_tick、Android 播放服務共用這份
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Shadow {
    last: Option<i64>,
}

impl Shadow {
    /// 播到 `ms`（播放中才叫）：剛念完一句回 true
    pub fn tick(&mut self, cues: &[Cue], lp: Loop, ms: i64) -> bool {
        let Some(prev) = self.last.replace(ms) else {
            return false;
        };
        if matches!(lp, Loop::Cue(_) | Loop::Ab(..)) || ms <= prev || ms - prev > SHADOW_GAP_MS {
            return false;
        }
        let i = cues.partition_point(|c| c.end_ms() <= prev);
        cues[i..]
            .iter()
            .take_while(|c| c.end_ms() <= ms)
            .any(|c| !c.is_ad && c.start_ms <= prev)
    }

    /// 跳了位置（跳句、重聽、點句子）：下一次回報重新算，不會被當成念過句尾
    pub fn seeked(&mut self) {
        self.last = None;
    }
}

/// 什麼時候存播放位置。播放器每回報一次時間就叫 [`Saver::tick`]；暫停、換集、關掉叫 [`Saver::flush`]
#[derive(Debug)]
pub struct Saver {
    sent_pos: f64,
    sent_at: i64,
    /// 上次送出後實際播了多久（ms）
    listened_ms: i64,
    last_tick: Option<i64>,
}

impl Saver {
    /// 剛開一集：`now` 是牆上時間（ms），`pos` 是要從哪裡播（秒；開頭跳過去之前不會把 0 存回去）
    pub fn new(now: i64, pos: f64) -> Saver {
        Saver {
            sent_pos: pos,
            sent_at: now,
            listened_ms: 0,
            last_tick: None,
        }
    }

    /// 播放器回報一次。播放中滿 5 秒、位置動了 1 秒以上就回要送的那份
    pub fn tick(
        &mut self,
        now: i64,
        pos: f64,
        duration: Option<f64>,
        playing: bool,
    ) -> Option<SavePlayback> {
        if playing {
            // 兩次回報隔太久（App 被暫停、睡眠）不算在聽
            if let Some(t) = self.last_tick {
                self.listened_ms += (now - t).clamp(0, 1_000);
            }
            self.last_tick = Some(now);
        } else {
            self.last_tick = None;
        }
        if playing && now - self.sent_at >= SAVE_EVERY_MS {
            self.flush(now, pos, duration)
        } else {
            None
        }
    }

    /// 位置跟上次送的差 1 秒以上就回要送的那份
    pub fn flush(&mut self, now: i64, pos: f64, duration: Option<f64>) -> Option<SavePlayback> {
        if (pos - self.sent_pos).abs() < 1. {
            return None;
        }
        let secs = (self.listened_ms / 1_000).clamp(0, MAX_LISTENED_S as i64);
        self.listened_ms -= secs * 1_000;
        self.sent_pos = pos;
        self.sent_at = now;
        Some(SavePlayback {
            position_seconds: pos,
            duration_seconds: duration,
            updated_at: utc_now(),
            listened_seconds: secs as u32,
        })
    }
}

/// 桌面播放器頁（隱藏的內嵌網頁 player.html，只放一個 `<audio>`）的 CSP：只准自己的腳本和 https 的音檔
/// （後端 /static 簽好的網址、外站 podcast），不連網、不放框架。debug build 多准本機 http，接假後端
pub const PLAYER_CSP: &str = if cfg!(debug_assertions) {
    "default-src 'none'; script-src 'self'; media-src https: http://127.0.0.1:* http://localhost:*; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
} else {
    "default-src 'none'; script-src 'self'; media-src https:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
};

/// 播放器頁送來的（照白名單檢查過）
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerMsg {
    Ready,
    /// 現在播到哪（`audio.currentTime`，ms）、整集多長、是不是在播
    Time {
        ms: i64,
        dur_ms: Option<i64>,
        playing: bool,
    },
    Ended,
    /// `MediaError.code`（1 中斷、2 網路、3 解不了、4 格式不支援或網址過期）；0 是 play() 被擋
    Error(u8),
    /// 在播放器頁裡按了 Esc
    Esc,
}

/// 一集最長算 24 小時；超過的時間當壞訊息丟掉
const MAX_MS: i64 = 24 * 3_600_000;

pub fn parse_player_msg(body: &str) -> Option<PlayerMsg> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let o = v.as_object()?;
    let only = |keys: &[&str]| o.keys().all(|k| keys.contains(&k.as_str()));
    let ms = |k: &str| o.get(k)?.as_i64().filter(|n| (0..=MAX_MS).contains(n));
    match o.get("kind")?.as_str()? {
        "ready" if only(&["kind"]) => Some(PlayerMsg::Ready),
        "ended" if only(&["kind"]) => Some(PlayerMsg::Ended),
        "esc" if only(&["kind"]) => Some(PlayerMsg::Esc),
        "time" if only(&["kind", "ms", "dur", "playing"]) => Some(PlayerMsg::Time {
            ms: ms("ms")?,
            dur_ms: match o.get("dur") {
                None | Some(serde_json::Value::Null) => None,
                Some(_) => Some(ms("dur")?),
            },
            playing: o.get("playing")?.as_bool()?,
        }),
        "error" if only(&["kind", "code"]) => Some(PlayerMsg::Error(
            u8::try_from(o.get("code")?.as_u64()?)
                .ok()
                .filter(|c| *c <= 4)?,
        )),
        _ => None,
    }
}

/// 叫播放器頁從 `start_ms` 開始播 `url`（網址先經過 [`Client::media_url`]，用 JSON 轉義，不拼字串）
pub fn play_js(url: &str, start_ms: i64, rate: f32, hold: bool) -> String {
    format!(
        "window.nook && window.nook.play({}, {}, {}, {hold})",
        serde_json::Value::from(url),
        start_ms.max(0),
        rate
    )
}

/// 音量 0–1（靜音就是 0）
pub fn volume_js(v: f32) -> String {
    format!("window.nook && window.nook.volume({})", v.clamp(0., 1.))
}

/// `1:05`、`1:02:03`
pub fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1_000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// 來源按鈕裡「聽過」那顆的 source（後端的來源沒有冒號）
pub const HEARD: &str = ":heard";

/// 聽過的，最近聽的在前；只點開沒播的不算
pub fn heard<'a>(list: &'a [Asset], played: &HashMap<String, Playback>) -> Vec<&'a Asset> {
    let mut out: Vec<(&Asset, &Playback)> = (list.iter())
        .filter_map(|a| Some((a, played.get(&a.video_id)?)))
        .filter(|(_, p)| p.position_seconds > 0.)
        .collect();
    out.sort_by(|x, y| y.1.updated_at.cmp(&x.1.updated_at));
    out.into_iter().map(|(a, _)| a).collect()
}

/// 來源按鈕：(source, 顯示名, 幾集)，聽過的在最前，再來多的在前、一樣多照 source 排
/// （同網頁 buildSourceButtons；「全部」由畫面自己加）
pub fn sources(list: &[Asset], played: &HashMap<String, Playback>) -> Vec<(String, String, usize)> {
    let mut by: Vec<(String, String, usize)> = Vec::new();
    for a in list {
        match by.iter_mut().find(|s| s.0 == a.source) {
            Some(s) => s.2 += 1,
            None => by.push((a.source.clone(), a.source_label().to_owned(), 1)),
        }
    }
    by.sort_by(|x, y| y.2.cmp(&x.2).then_with(|| x.0.cmp(&y.0)));
    let n = heard(list, played).len();
    if n > 0 {
        by.insert(0, (HEARD.into(), "聽過".into(), n));
    }
    by
}

/// 選了某個來源時，它底下有哪些分類（同網頁：沒選來源就沒有）
pub fn categories(list: &[Asset], source: Option<&str>) -> Vec<String> {
    let Some(src) = source else { return Vec::new() };
    let mut c: Vec<String> = list
        .iter()
        .filter(|a| a.source == src)
        .filter_map(|a| a.category.clone())
        .collect();
    c.sort();
    c.dedup();
    c
}

/// 照來源（或 [`HEARD`]）、分類（None 是全部）和搜尋的字篩：每個字都要在片名或來源名裡，不分大小寫
pub fn pick<'a>(
    list: &'a [Asset],
    played: &HashMap<String, Playback>,
    source: Option<&str>,
    category: Option<&str>,
    query: &str,
) -> Vec<&'a Asset> {
    let words: Vec<String> = (query.split_whitespace()).map(str::to_lowercase).collect();
    let from = match source {
        Some(HEARD) => heard(list, played),
        s => (list.iter())
            .filter(|a| s.is_none_or(|s| a.source == s))
            .collect(),
    };
    from.into_iter()
        .filter(|a| category.is_none_or(|c| a.category.as_deref() == Some(c)))
        .filter(|a| {
            words.is_empty() || {
                let text = format!("{}\n{}", a.title, a.source_label()).to_lowercase();
                words.iter().all(|w| text.contains(w))
            }
        })
        .collect()
}

/// 同一張縮圖出現 3 次以上的網址（來源的預設圖，網頁 VideoGrid 不畫）
pub fn dup_thumbs(list: &[Asset]) -> std::collections::HashSet<&str> {
    let mut n: HashMap<&str, usize> = HashMap::new();
    for u in list.iter().filter_map(|a| a.thumbnail_url.as_deref()) {
        *n.entry(u).or_default() += 1;
    }
    n.into_iter()
        .filter(|(_, c)| *c >= 3)
        .map(|(u, _)| u)
        .collect()
}

/// 卡片上的日期 `MM/DD`：upload_date 是 yt-dlp 的 `YYYYMMDD`，或 ISO 開頭的 `YYYY-MM-DD`
pub fn date_short(d: &str) -> Option<String> {
    let digits: String = d.chars().take(10).filter(char::is_ascii_digit).collect();
    let (m, day) = (digits.get(4..6)?, digits.get(6..8)?);
    let ok = |x: &str, hi: u32| x.parse::<u32>().is_ok_and(|n| (1..=hi).contains(&n));
    (ok(m, 12) && ok(day, 31)).then(|| format!("{m}/{day}"))
}

/// ←→ 跳句：上一句／下一句的開頭（同網頁：在第一句或還沒開始時 ← 回第一句，最後一句 → 不動）
pub fn cue_step(cues: &[Cue], ms: i64, forward: bool) -> Option<i64> {
    let last = cues.len().checked_sub(1)?;
    let cur = cues.partition_point(|c| c.start_ms <= ms).checked_sub(1);
    let i = match (cur, forward) {
        (None, _) => 0,
        (Some(i), true) => (i + 1).min(last),
        (Some(i), false) => i.saturating_sub(1),
    };
    Some(cues[i].start_ms)
}

/// R 重聽：正在念（或剛念完）那句的開頭
pub fn cue_replay(cues: &[Cue], ms: i64) -> Option<i64> {
    let i = cues.partition_point(|c| c.start_ms <= ms).checked_sub(1)?;
    Some(cues[i].start_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 教材給_natasha_的_單字和重點句都排得進() {
        let l = |words: usize, keys: usize| -> Lesson {
            serde_json::from_value(serde_json::json!({
                "vocab": (0..words).map(|i| serde_json::json!({"word": format!("w{i}"), "pos": "n.", "zh": "字"})).collect::<Vec<_>>(),
                "key_sentences": (0..keys).map(|i| serde_json::json!({"en": format!("S{i}."), "zh": "句"})).collect::<Vec<_>>(),
            }))
            .unwrap()
        };
        assert_eq!(l(1, 1).seen(), ["單字：w0（n.） 字", "重點句：S0. 句"]);
        let count = |v: Vec<String>| {
            let words = v.iter().filter(|x| x.starts_with("單字")).count();
            (words, v.len() - words)
        };
        assert_eq!(count(l(80, 8).seen()), (42, 8));
        assert_eq!(count(l(80, 40).seen()), (30, 20));
        assert_eq!(count(l(5, 60).seen()), (5, 45));
        assert_eq!(count(l(0, 0).seen()), (0, 0));
        // 沒有詞性、中文的不留空括號
        let bare: Lesson = serde_json::from_value(serde_json::json!({
            "vocab": [{"word": "cat"}], "key_sentences": [{"en": "Hi."}],
        }))
        .unwrap();
        assert_eq!(bare.seen(), ["單字：cat", "重點句：Hi."]);
    }

    // mutation：跳句也停、廣告句也停、循環中也停、念過句尾沒停 → 紅
    #[test]
    fn shadow_stops_after_each_line() {
        let c = cues();
        let mut s = Shadow::default();
        assert!(!s.tick(&c, Loop::Off, 200), "第一次回報只記位置");
        assert!(!s.tick(&c, Loop::Off, 900));
        assert!(s.tick(&c, Loop::Off, 1050), "念過 a 的句尾");
        assert!(!s.tick(&c, Loop::Off, 1100), "停了按播放，不再停同一句");
        assert!(!s.tick(&c, Loop::Off, 1600));
        assert!(!s.tick(&c, Loop::Off, 2550), "b 是廣告句不停");
        assert!(s.tick(&c, Loop::Off, 3020), "c 念完停");
        s.seeked();
        assert!(!s.tick(&c, Loop::Off, 400));
        assert!(!s.tick(&c, Loop::Off, 2600), "拉進度條跨過 a 的句尾不算");
        let mut s = Shadow::default();
        s.tick(&c, Loop::Off, 2000);
        assert!(
            !s.tick(&c, Loop::Off, 2700),
            "從句子中間之前就在的才算：b 沒停、c 還沒完"
        );
        let mut s = Shadow::default();
        s.tick(&c, Loop::Cue(0), 900);
        assert!(!s.tick(&c, Loop::Cue(0), 1050), "單句循環中不停");
        assert!(!s.tick(&c, Loop::Ab(0, 2000), 1050));
        assert!(!s.tick(&[], Loop::Off, 2000), "沒逐字稿");
    }

    fn cues() -> Vec<Cue> {
        serde_json::from_str(r#"[[0,1000,"a",false],[1500,1000,"b",true],[2500,500,"c",false]]"#)
            .unwrap()
    }

    #[test]
    fn 清單和_cues_的格式() {
        let a: Vec<Asset> = serde_json::from_str(
            r#"[{"id":1,"video_id":"v1","title":"t","source":"voa","source_name":"VOA",
                 "audio_url":"/static/video_assets/a.mp3?exp=1&sig=ab","cues":[[0,1000,"hi",false]],
                 "thumbnail_url":"https://i.example/a.jpg",
                 "wiki_status":null,"extra":1}]"#,
        )
        .unwrap();
        assert_eq!(a[0].source_label(), "VOA");
        assert_eq!(a[0].cues.as_ref().unwrap()[0].text, "hi");
        assert_eq!(
            a[0].thumbnail_url.as_deref(),
            Some("https://i.example/a.jpg")
        );
        assert!(a[0].cues_zh.is_none());
        // 中譯格式跟 cues 一樣；後端還沒上線時沒這欄或是空的
        let z: Vec<Asset> = serde_json::from_str(
            r#"[{"id":1,"video_id":"v1","title":"t","source":"voa","cues_zh":[[0,1000,"嗨",false]]},
                {"id":2,"video_id":"v2","title":"t","source":"voa","cues_zh":[]}]"#,
        )
        .unwrap();
        assert_eq!(z[0].cues_zh.as_ref().unwrap()[0].text, "嗨");
        assert!(z[1].cues_zh.as_ref().unwrap().is_empty());
        let p: HashMap<String, Playback> = serde_json::from_str(
            r#"{"v1":{"position_seconds":12.5,"duration_seconds":null,"updated_at":"2026-12-15T01:00:00"}}"#,
        )
        .unwrap();
        assert_eq!(p["v1"].position_seconds, 12.5);
        let s = serde_json::to_value(SavePlayback {
            position_seconds: 3.,
            duration_seconds: None,
            updated_at: "x".into(),
            listened_seconds: 2,
        })
        .unwrap();
        assert_eq!(
            s,
            serde_json::json!({"position_seconds":3.0,"updated_at":"x","listened_seconds":2})
        );
    }

    #[test]
    fn 繼續播放和進度() {
        let a = |v: &str, d: Option<i64>| Asset {
            id: 1,
            video_id: v.into(),
            title: v.into(),
            source: "s".into(),
            source_name: None,
            category: None,
            duration: d,
            upload_date: None,
            audio_url: None,
            vtt_zh_url: None,
            thumbnail_url: None,
            webpage_url: None,
            has_subtitle: false,
            wiki_status: None,
            wiki_slug: None,
            wiki_progress: None,
            wiki_routed: None,
            cues_zh: None,
            cues: None,
        };
        let list = vec![a("x", Some(100)), a("y", None), a("z", None)];
        let p = |pos, at: Option<&str>| Playback {
            position_seconds: pos,
            duration_seconds: None,
            updated_at: at.map(Into::into),
        };
        let played: HashMap<_, _> = [
            ("x".to_string(), p(50., Some("2026-12-15T01:00:00"))),
            ("y".to_string(), p(5., Some("2026-12-16T01:00:00"))),
            ("gone".to_string(), p(5., Some("2026-12-17T01:00:00"))),
            ("z".to_string(), p(5., None)),
        ]
        .into();
        assert_eq!(last_played(&list, &played).unwrap().video_id, "y");
        assert_eq!(
            last_played(&list, &HashMap::new()).map(|a| &a.video_id),
            None
        );
        assert_eq!(fraction(&list[0], played.get("x")), Some(0.5));
        assert_eq!(fraction(&list[1], played.get("y")), None);
        assert_eq!(fraction(&list[0], None), None);
        // 聽過的照最近聽的排；沒播過、點開沒播的不算；清單沒有的那集也不算
        let ids = |v: Vec<&Asset>| v.iter().map(|a| a.video_id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(heard(&list, &played)), ["y", "x", "z"]);
        let mut zero = played.clone();
        zero.insert("x".into(), p(0., Some("2026-12-18T01:00:00")));
        assert_eq!(ids(heard(&list, &zero)), ["y", "z"]);
        assert_eq!(sources(&list, &played)[0], (HEARD.into(), "聽過".into(), 3));
        assert_eq!(sources(&list, &HashMap::new()).len(), 1);
        assert_eq!(
            ids(pick(&list, &played, Some(HEARD), None, "")),
            ["y", "x", "z"]
        );
        assert_eq!(ids(pick(&list, &played, Some(HEARD), None, "X")), ["x"]);
    }

    #[test]
    fn 影音搜尋_每個字都要有_片名和來源都找() {
        let of = |v: &str, title: &str, source: &str| -> Asset {
            serde_json::from_value(serde_json::json!({
                "id": 1, "video_id": v, "title": title, "source": source, "source_name": format!("{source} 節目"),
            }))
            .unwrap()
        };
        let list = [
            of("a", "How to enjoy Winter", "bbc"),
            of("b", "Winter sales fall", "voa"),
            of("c", "聽懂天氣預報", "voa"),
        ];
        let find = |src: Option<&str>, q: &str| {
            let got = pick(&list, &HashMap::new(), src, None, q);
            got.iter().map(|a| a.video_id.clone()).collect::<String>()
        };
        assert_eq!(find(None, "  "), "abc");
        assert_eq!(find(None, "winter"), "ab");
        assert_eq!(find(None, "winter BBC"), "a");
        assert_eq!(find(Some("voa"), "winter"), "b");
        assert_eq!(find(None, "天氣"), "c");
        assert_eq!(find(None, "沒有的字"), "");
    }

    #[test]
    fn 正在念哪句() {
        let c = cues();
        assert_eq!(cue_at(&c, 0), Some(0));
        assert_eq!(cue_at(&c, 999), Some(0));
        assert_eq!(cue_at(&c, 1200), None);
        assert_eq!(cue_at(&c, 1500), Some(1));
        assert_eq!(cue_at(&c, 2999), Some(2));
        assert_eq!(cue_at(&c, 3000), None);
        assert_eq!(cue_at(&c, -5), None);
        assert_eq!(cue_at(&[], 0), None);
        // 講解這句：兩句中間算剛念完的；還沒開始念、沒逐字稿沒有
        assert_eq!(line_at(&c, 1200), line_at(&c, 0));
        assert_eq!(line_at(&c, 0), Some(c[0].text.trim()));
        assert_eq!(line_at(&c, 9000), Some(c.last().unwrap().text.trim()));
        assert_eq!((line_at(&c, -5), line_at(&[], 0)), (None, None));
    }

    #[test]
    fn 重點詞照原形加詞尾標字_長的先標() {
        let term = |w: &str| Term {
            word: w.into(),
            pos: String::new(),
            zh: String::new(),
            example: None,
            illustration: None,
        };
        let terms = [
            term("media"),
            term("social media"),
            term("cat"),
            term("look up"),
        ];
        let c = Cue {
            start_ms: 0,
            dur_ms: 1000,
            text: "Social  media cats looked up; scatter Cat's media, catalog bobcat".into(),
            is_ad: false,
        };
        let w = split_cue(&c, &terms);
        let got: Vec<(&str, Option<usize>)> = w
            .iter()
            .map(|w| (&c.text[w.range.clone()], w.term))
            .collect();
        assert_eq!(
            got,
            vec![
                ("Social", Some(1)),
                ("media", Some(1)),
                ("cats", Some(2)),
                ("looked", Some(3)),
                ("up;", Some(3)),
                // 前面有字母、後面有字母的都不算
                ("scatter", None),
                ("Cat's", Some(2)),
                ("media,", Some(0)),
                ("catalog", None),
                // 只有前面接字母（後面沒有）也不算
                ("bobcat", None),
            ]
        );
        assert_eq!(term_hits("cases", "case"), vec![0..5]);
        assert_eq!(
            term_hits("casing", "case"),
            Vec::<std::ops::Range<usize>>::new()
        );
        assert!(term_hits("anything", " ").is_empty());
        let lesson: Lesson = serde_json::from_str(
            r#"{"video_id":"v","path":null,"vocab":[{"word":"cat","pos":"n.","zh":"貓"}]}"#,
        )
        .unwrap();
        assert_eq!(lesson.path, None);
        assert_eq!(lesson.vocab[0].zh, "貓");
        assert_eq!(lesson.vocab[0].illustration, None);
        assert!(lesson.key_sentences.is_empty() && lesson.summary.is_none());
    }

    #[test]
    fn 聽力教材新欄位能解_壞圖丟掉_沒秒數不能跳() {
        let mut l: Lesson = serde_json::from_str(
            r#"{"video_id":"v","path":"英語聽力/a/b","title":"T","summary":"一\n二",
            "vocab":[
              {"word":"cat","pos":"n.","zh":"貓",
               "example":{"sentence":"A cat.","zh":"一隻貓。","audio":"https://x/a.mp3","start":3.5,"end":4},
               "illustration":{"title":"cat：貓","desc":"一隻貓","svg":"<svg viewBox=\"0 0 480 300\"><rect/></svg>"}},
              {"word":"dog","pos":"n.","zh":"狗","example":{"zh":"缺英文"},
               "illustration":{"title":"dog：狗","desc":"","svg":"<svg onload=\"x()\"><script/></svg>"}},
              {"word":"cow","example":null,"illustration":null},
              {"word":"cup","illustration":{"title":"cup：杯子","desc":"AI 畫的示意圖：杯子","svg":null,"image":"/static/c.webp","ai":true}}],
            "key_sentences":[{"en":"Hi.","zh":"嗨。","audio":null,"start":1.25,"end":2,"notes":["n"]},
              {"en":"No time.","zh":null,"start":null},{"en":"Bad.","start":-1},{"zh":"壞的一筆"}],
            "grammar":[{"title":"G","body":"**b**"}],"discussion":["Q1?"],"discussion_ask":"你呢？"}"#,
        )
        .unwrap();
        l.drop_unsafe_svg();
        assert_eq!(l.title.as_deref(), Some("T"));
        assert_eq!(l.summary.as_deref(), Some("一\n二"));
        let ill = |i: usize| l.vocab[i].illustration.as_ref();
        assert!(ill(0).unwrap().svg.is_some());
        assert_eq!(ill(1).unwrap().svg, None);
        assert_eq!(ill(1).unwrap().title, "dog：狗");
        assert_eq!(ill(2), None);
        assert_eq!(ill(0).unwrap().cap(), Some("cat：貓"));
        assert_eq!(ill(3).unwrap().image.as_deref(), Some("/static/c.webp"));
        assert_eq!(ill(3).unwrap().cap(), Some("AI 畫的"));
        let ex = l.vocab[0].example.as_ref().unwrap();
        assert_eq!((ex.en.as_str(), ex.start_ms()), ("A cat.", Some(3500)));
        assert_eq!(l.vocab[1].example, None);
        assert_eq!(l.vocab[0].sound().as_deref(), Some("say:cat"));
        let t = |w: &str| Term {
            word: w.into(),
            ..l.vocab[0].clone()
        };
        assert_eq!(t("give up").sound().as_deref(), Some("say:give%20up"));
        assert_eq!(t("  ").sound(), None);
        // 少了 en 的那筆跳過，其他照樣有
        let at: Vec<_> = l.key_sentences.iter().map(Sentence::start_ms).collect();
        assert_eq!(at, vec![Some(1250), None, None]);
        let k = &l.key_sentences[0];
        assert_eq!(k.end_ms(), Some(2000));
        assert!(!k.playing(1249) && k.playing(1250) && k.playing(1999) && !k.playing(2000));
        // 沒開頭、結尾在開頭前的都不標
        assert!(!l.key_sentences[1].playing(0));
        let back = Sentence {
            end: Some(1.),
            ..k.clone()
        };
        assert_eq!(back.end_ms(), None);
        assert_eq!(l.key_sentences[0].notes, vec!["n"]);
        assert_eq!(l.grammar[0].body, "**b**");
        assert_eq!(l.discussion, vec!["Q1?"]);
        assert_eq!(l.discussion_ask.as_deref(), Some("你呢？"));
    }

    #[test]
    fn 逐字變色照字長和句讀分時間() {
        let c = Cue {
            start_ms: 1000,
            dur_ms: 1800,
            text: " Hi, my  dog".into(),
            is_ad: false,
        };
        let w = split_cue(&c, &[]);
        // 權重：「Hi,」3+1+4=8、「my」3、「dog」4，共 15
        let got: Vec<(&str, f64)> = w
            .iter()
            .map(|w| (&c.text[w.range.clone()], w.start_ms.round()))
            .collect();
        assert_eq!(got, vec![("Hi,", 1000.), ("my", 1960.), ("dog", 2320.)]);
        assert_eq!(said_count(&w, 999.), 0);
        assert_eq!(said_count(&w, 1000.), 1);
        assert_eq!(said_count(&w, 2000.), 2);
        assert_eq!(said_count(&w, 9999.), 3);
        let empty = Cue {
            text: "  ".into(),
            ..c
        };
        assert!(split_cue(&empty, &[]).is_empty());
    }

    #[test]
    fn 填空挖哪些字() {
        let t = "The quick brown fox jumps over the lazy dog, and then it sleeps.";
        // 候選（4 個字母以上、不是虛詞）：quick brown jumps over lazy sleeps → 1 2 4 5 7 12
        assert_eq!(cloze_blanks(t, ClozeLevel::Easy), vec![12]);
        // 13 個字 → 13/5=2 個，step 3
        assert_eq!(cloze_blanks(t, ClozeLevel::Medium), vec![1, 5]);
        // 6 個候選挖 3 個，step 2
        assert_eq!(cloze_blanks(t, ClozeLevel::Hard), vec![1, 4, 7]);
        // 沒有 4 個字母的就放寬到 3 個
        assert_eq!(cloze_blanks("I saw a cat", ClozeLevel::Medium), vec![1]);
        assert_eq!(
            cloze_blanks("it is to be", ClozeLevel::Hard),
            Vec::<usize>::new()
        );
        assert_eq!(cloze_blanks("", ClozeLevel::Easy), Vec::<usize>::new());
        // 一樣長取前面的
        assert_eq!(cloze_blanks("house mouse", ClozeLevel::Easy), vec![0]);
        assert!(cloze_ok(" Dog ", "dog,"));
        assert!(!cloze_ok("dont", "don't"));
        assert!(cloze_ok("Don't", "don't."));
    }

    #[test]
    fn 聽寫提示和對答案() {
        assert_eq!(hint("Hello, world! It's 9am."), "H____, w____! I_'_ 9a_.");
        assert_eq!(hint("  "), "");
        assert_eq!(
            diff_words("the Quick  fox", "The quick brown fox."),
            vec![
                ("The".to_owned(), true),
                ("quick".to_owned(), true),
                ("brown".to_owned(), false),
                ("fox.".to_owned(), false),
            ]
        );
        let c: Vec<Cue> = serde_json::from_str(
            r#"[[0,1,"ad",true],[1,1,"a",false],[2,1,"ad",true],[3,1,"b",false],[4,1,"ad",true]]"#,
        )
        .unwrap();
        assert_eq!(first_playable(&c), 1);
        assert_eq!(next_playable(&c, 1), Some(3));
        assert_eq!(next_playable(&c, 3), None);
        assert_eq!(first_playable(&c[..1]), 0);
    }

    #[test]
    fn 統計那一行() {
        let d = |day: &str, seconds| Listened {
            day: day.into(),
            seconds,
        };
        let days = [
            d("2026-12-05", 0),
            d("2026-12-22", 0),
            d("2026-12-23", 30),
            d("2026-12-24", 1260),
        ];
        let line = |day| listened_line(&days, day).unwrap();
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(line(None), s("12 月 24 日（今天）", "21 分"));
        assert_eq!(line(Some("2026-12-24")), line(None));
        assert_eq!(line(Some("2020-01-01")), line(None));
        assert_eq!(line(Some("2026-12-23")), s("12 月 23 日", "不到 1 分"));
        // 開始記錄（12/15）以前沒數字是沒紀錄，之後才是沒聽
        assert_eq!(line(Some("2026-12-05")), s("12 月 5 日", "沒有紀錄"));
        assert_eq!(line(Some("2026-12-22")), s("12 月 22 日", "沒有聽"));
        assert_eq!(listened_line(&[], None), None);
        assert_eq!(listened_line(&[d("壞的", 1)], None), None);
        let mut month: Vec<_> = (0..31).map(|_| d("2026-11-01", 0)).collect();
        month[0].seconds = 600; // 第 31 天前的不算
        month[30] = d("2026-12-01", 61);
        assert_eq!(listened_days(&month), ["2026-12-01 聽了 2 分鐘"]);
        assert!(listened_days(&[]).is_empty());
    }

    #[test]
    fn 續播_離結尾5秒內從頭() {
        let p = |pos, d| Playback {
            position_seconds: pos,
            duration_seconds: d,
            updated_at: None,
        };
        assert_eq!(resume_at(&p(30., Some(100.)), None), 30.);
        assert_eq!(resume_at(&p(96., Some(100.)), None), 0.);
        assert_eq!(resume_at(&p(96., None), Some(100.)), 0.);
        assert_eq!(resume_at(&p(96., None), None), 96.);
        assert_eq!(resume_at(&p(-1., None), None), 0.);
    }

    #[test]
    fn 循環_單句和_ab() {
        let c = cues();
        assert_eq!(Loop::Cue(1).back(&c, 2400), None);
        assert_eq!(Loop::Cue(1).back(&c, 2500), Some(1500));
        assert_eq!(Loop::Cue(9).back(&c, 9999), None);
        assert_eq!(Loop::A(100).back(&c, 9999), None);
        assert_eq!(Loop::A(100).mark_b(50), Loop::A(100));
        assert_eq!(Loop::Off.mark_b(50), Loop::Off);
        let ab = Loop::A(100).mark_b(900);
        assert_eq!(ab, Loop::Ab(100, 900));
        assert_eq!(ab.back(&c, 899), None);
        assert_eq!(ab.back(&c, 900), Some(100));
        assert_eq!(Loop::Off.back(&c, 9999), None);
    }

    #[test]
    fn 存位置的節奏() {
        let mut s = Saver::new(0, 30.);
        // 開頭跳過去之前回報的 0 秒不會馬上存
        assert_eq!(s.tick(100, 0., None, true), None);
        // 播了 5 秒（每 0.5 秒回報一次）：到 5 秒存一次，收聽秒數照實際播的
        let mut got = None;
        for i in 1..=10 {
            got = got.or(s.tick(100 + i * 500, 30. + i as f64 * 0.5, Some(100.), true));
        }
        let g = got.unwrap();
        assert_eq!(g.position_seconds, 35.);
        assert_eq!(g.listened_seconds, 5);
        assert_eq!(g.duration_seconds, Some(100.));
        // 暫停：動不到 1 秒不存；動了就存，剩下的收聽毫秒留到下次
        assert_eq!(s.flush(6_000, 35.5, Some(100.)), None);
        assert_eq!(s.flush(6_000, 40., Some(100.)).unwrap().listened_seconds, 0);
        // 暫停中不算收聽；睡了很久才回報只算 1 秒
        let mut s = Saver::new(0, 0.);
        s.tick(0, 0., None, true);
        assert_eq!(s.tick(60_000, 0.5, None, true), None);
        assert_eq!(s.flush(60_000, 9., None).unwrap().listened_seconds, 1);
        s.tick(61_000, 9., None, false);
        s.tick(70_000, 9., None, false);
        assert_eq!(s.flush(70_000, 20., None).unwrap().listened_seconds, 0);
    }

    #[test]
    fn 路徑段和播放網址() {
        assert_eq!(seg("abc-_.~9").unwrap(), "abc-_.~9");
        assert_eq!(seg("a b/中").unwrap(), "a%20b%2F%E4%B8%AD");
        assert_eq!(seg("../x").unwrap(), "..%2Fx");
        for bad in ["", ".", ".."] {
            assert!(seg(bad).is_err());
        }
        let c = Client::new("https://www.quarktech.org/", None).unwrap();
        assert_eq!(
            c.media_url("/static/video_assets/a.mp3?exp=1&sig=2")
                .as_deref(),
            Some("https://www.quarktech.org/static/video_assets/a.mp3?exp=1&sig=2")
        );
        assert_eq!(
            c.media_url("HTTPS://cdn.example/a.mp3").as_deref(),
            Some("HTTPS://cdn.example/a.mp3")
        );
        for bad in [
            "http://cdn.example/a.mp3",
            "javascript:x",
            "/api/x",
            "data:x",
        ] {
            assert_eq!(c.media_url(bad), None, "{bad}");
            assert!(
                matches!(c.media_thumb(bad), Err(ApiError::Insecure)),
                "{bad}"
            );
        }
    }

    #[test]
    fn 播放器頁的訊息只收白名單() {
        assert_eq!(
            parse_player_msg(r#"{"kind":"ready"}"#),
            Some(PlayerMsg::Ready)
        );
        assert_eq!(
            parse_player_msg(r#"{"kind":"time","ms":1500,"dur":null,"playing":true}"#),
            Some(PlayerMsg::Time {
                ms: 1500,
                dur_ms: None,
                playing: true
            })
        );
        assert_eq!(
            parse_player_msg(r#"{"kind":"time","ms":0,"dur":90000,"playing":false}"#),
            Some(PlayerMsg::Time {
                ms: 0,
                dur_ms: Some(90000),
                playing: false
            })
        );
        assert_eq!(parse_player_msg(r#"{"kind":"esc"}"#), Some(PlayerMsg::Esc));
        assert_eq!(
            parse_player_msg(r#"{"kind":"error","code":4}"#),
            Some(PlayerMsg::Error(4))
        );
        for bad in [
            r#"{"kind":"ready","x":1}"#,
            r#"{"kind":"time","ms":1,"dur":null,"playing":true,"x":1}"#,
            r#"{"kind":"time","ms":-1,"dur":null,"playing":true}"#,
            r#"{"kind":"time","ms":1.5,"dur":null,"playing":true}"#,
            r#"{"kind":"time","ms":1,"dur":"x","playing":true}"#,
            r#"{"kind":"time","ms":1,"playing":"yes"}"#,
            r#"{"kind":"time","ms":99999999999,"playing":true}"#,
            r#"{"kind":"error","code":9}"#,
            r#"{"kind":"eval","js":"x"}"#,
            "[]",
            "nope",
        ] {
            assert_eq!(parse_player_msg(bad), None, "{bad}");
        }
    }

    #[test]
    fn 播放的_js_用_json_轉義() {
        assert_eq!(
            play_js("https://q/a.mp3?x=1&y=\"'</script>", 1500, 1.25, false),
            r#"window.nook && window.nook.play("https://q/a.mp3?x=1&y=\"'</script>", 1500, 1.25, false)"#
        );
        assert!(play_js("u", -5, 1., true).contains(", 0, 1, true)"));
        assert!(volume_js(1.5).ends_with("volume(1)") && volume_js(-1.).ends_with("volume(0)"));
        assert!(!PLAYER_CSP.contains("unsafe"));
    }

    #[test]
    fn 時間顯示() {
        assert_eq!(clock(65_000), "1:05");
        assert_eq!(clock(3_723_000), "1:02:03");
        assert_eq!(clock(-1), "0:00");
    }

    fn asset(v: &str, src: &str, label: Option<&str>, cat: Option<&str>) -> Asset {
        Asset {
            id: 1,
            video_id: v.into(),
            title: v.into(),
            source: src.into(),
            source_name: label.map(Into::into),
            category: cat.map(Into::into),
            duration: None,
            upload_date: None,
            audio_url: None,
            vtt_zh_url: None,
            thumbnail_url: None,
            webpage_url: None,
            has_subtitle: false,
            wiki_status: None,
            wiki_slug: None,
            wiki_progress: None,
            wiki_routed: None,
            cues_zh: None,
            cues: None,
        }
    }

    #[test]
    fn 來源分類篩選() {
        let l = vec![
            asset("1", "voa", Some("VOA"), Some("news")),
            asset("2", "ted", None, None),
            asset("3", "voa", Some("VOA"), Some("easy")),
            asset("4", "bbc", None, None),
            asset("5", "voa", Some("VOA"), Some("news")),
        ];
        assert_eq!(
            sources(&l, &HashMap::new()),
            vec![
                ("voa".into(), "VOA".into(), 3),
                ("bbc".into(), "bbc".into(), 1),
                ("ted".into(), "ted".into(), 1)
            ]
        );
        assert_eq!(categories(&l, None), Vec::<String>::new());
        assert_eq!(categories(&l, Some("voa")), vec!["easy", "news"]);
        let ids = |v: Vec<&Asset>| v.iter().map(|a| a.video_id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(pick(&l, &HashMap::new(), None, None, "")).len(), 5);
        assert_eq!(
            ids(pick(&l, &HashMap::new(), Some("voa"), None, "")),
            vec!["1", "3", "5"]
        );
        assert_eq!(
            ids(pick(&l, &HashMap::new(), Some("voa"), Some("news"), "")),
            vec!["1", "5"]
        );
    }

    #[test]
    fn 影片卡寫派給哪一科() {
        // 6320 影片列表的 wiki_routed：同書卡、Wiki 來源那一句；壞掉不拖垮整集
        let parse = |routed: serde_json::Value| -> Asset {
            serde_json::from_value(serde_json::json!({
                "id": 1, "video_id": "bbc-1", "title": "t", "source": "bbc", "wiki_routed": routed,
            }))
            .unwrap()
        };
        let a = parse(
            serde_json::json!({"by": "roster", "to": "media", "to_name": "影音", "why": "來源：BBC"}),
        );
        assert_eq!(
            wiki_routed(&a).as_deref(),
            Some("照名冊派給影音：來源：BBC")
        );
        assert_eq!(wiki_routed(&parse(serde_json::json!("壞"))), None);
        assert_eq!(wiki_routed(&parse(serde_json::Value::Null)), None);
    }

    #[test]
    fn wiki_徽章和能不能整理() {
        let w = |status: Option<&str>, progress: serde_json::Value| Asset {
            has_subtitle: true,
            wiki_status: status.map(Into::into),
            wiki_slug: Some("/media/x/index.md".into()),
            wiki_progress: Some(progress),
            ..asset("1", "s", None, None)
        };
        let null = serde_json::Value::Null;
        let badge = |s, p| wiki_badge(&w(s, p));
        assert_eq!(badge(None, null.clone()), None);
        assert_eq!(badge(Some("新狀態"), null.clone()), None);
        assert_eq!(badge(Some("pending"), null.clone()).unwrap(), "W 排隊");
        let p = |d, t| serde_json::json!({"done": d, "total": t});
        for (prog, want) in [
            (p(1, 3), "W 33%"),
            (p(9, 3), "W 100%"),
            (p(1, 0), "W 整理中"),
            (serde_json::json!({"done": "1"}), "W 整理中"),
            (null.clone(), "W 整理中"),
        ] {
            assert_eq!(badge(Some("processing"), prog).unwrap(), want);
        }
        let step = |s, l: serde_json::Value| wiki_step(&w(s, serde_json::json!({ "label": l })));
        let l = || serde_json::json!("前面還有 3 件");
        assert_eq!(step(Some("pending"), l()).unwrap(), "Wiki：前面還有 3 件");
        assert!(step(Some("processing"), l()).is_some());
        assert_eq!(step(Some("done"), l()), None, "做完了不留舊的那句");
        assert_eq!(step(Some("pending"), serde_json::json!(" ")), None);
        assert_eq!(step(Some("pending"), serde_json::json!(3)), None);
        assert_eq!(wiki_step(&w(Some("pending"), null.clone())), None);
        // 做到一半停下來：不說整理中；排隊的還是排隊，那行一樣寫原因
        let stop = serde_json::json!({"label": "已寫 2 頁", "done": 1, "total": 3, "wait": "停著，12/22 23:10 之後沒有動"});
        let a = w(Some("processing"), stop.clone());
        assert_eq!(wiki_badge(&a).as_deref(), Some("W 停著"));
        assert_eq!(
            wiki_step(&a).as_deref(),
            Some("Wiki：停著，12/22 23:10 之後沒有動")
        );
        let a = w(Some("pending"), stop);
        assert_eq!(wiki_badge(&a).as_deref(), Some("W 排隊"));
        let a = w(Some("pending"), serde_json::json!({"wait": "影音暫停中"}));
        assert_eq!(wiki_step(&a).as_deref(), Some("Wiki：影音暫停中"));
        // 沒整理成：寫為什麼；沒給原因、或後來做完了就不寫
        let why = serde_json::json!({"label": "已寫 2 頁", "error": "這個檔打不開"});
        let a = wiki_step(&w(Some("failed"), why.clone()));
        assert_eq!(a.as_deref(), Some("Wiki 沒整理成：這個檔打不開"));
        assert_eq!(step(Some("failed"), l()), None);
        let a = wiki_step(&w(Some("done"), why));
        assert_eq!(a, None);
        let done = w(Some("done"), null.clone());
        assert_eq!(wiki_badge(&done).unwrap(), "W ✓");
        assert_eq!(done.wiki_page(), Some("media/x"));
        assert!(!done.can_ingest());
        assert!(
            w(Some("failed"), null.clone()).can_ingest(),
            "失敗的可以重排"
        );
        assert!(!w(Some("unassigned"), null.clone()).can_ingest());
        let new = w(None, null.clone());
        assert!(new.can_ingest() && new.wiki_page().is_none());
        assert!(!asset("1", "s", None, None).can_ingest(), "沒字幕不能整理");
        assert!(wiki_busy(&[done.clone(), w(Some("pending"), null.clone())]));
        assert!(!wiki_busy(&[done, w(Some("failed"), null)]));
    }

    #[test]
    fn 外開連結只收網頁() {
        let u = |u: &str| Asset {
            webpage_url: Some(u.into()),
            ..asset("1", "s", None, None)
        };
        assert!(u("https://www.ted.com/x").webpage().is_some());
        for bad in ["", "file:///etc/passwd", "javascript:alert(1)", "ssh://x"] {
            assert_eq!(u(bad).webpage(), None, "{bad}");
        }
    }

    #[test]
    fn 建議只留等人按的() {
        let l = proposed(serde_json::json!({"items": [
            {"id": 1, "kind": "video", "name": "A", "status": "proposed", "progress": null},
            {"id": 2, "kind": "video", "name": "B", "status": "done"},
            {"id": 3, "status": "proposed"},
        ]}));
        assert_eq!(l.iter().map(|s| s.id).collect::<Vec<_>>(), [1]);
        assert!(proposed(serde_json::json!([])).is_empty());
        assert!(act_error(&ApiError::Http(403)).contains("重新連結"));
        assert!(act_error(&ApiError::Http(409)).contains("409"));
    }

    #[test]
    fn 重複的縮圖不畫() {
        let t = |v: &str, u: Option<&str>| Asset {
            thumbnail_url: u.map(Into::into),
            ..asset(v, "s", None, None)
        };
        let l = vec![
            t("1", Some("https://x/d.jpg")),
            t("2", Some("https://x/d.jpg")),
            t("3", Some("https://x/a.jpg")),
            t("4", Some("https://x/d.jpg")),
            t("5", None),
            t("6", Some("https://x/a.jpg")),
        ];
        assert_eq!(dup_thumbs(&l), ["https://x/d.jpg"].into());
    }

    #[test]
    fn 卡片日期() {
        assert_eq!(date_short("20261203").as_deref(), Some("12/03"));
        assert_eq!(date_short("2026-01-09T10:00:00").as_deref(), Some("01/09"));
        assert_eq!(date_short("2026"), None);
        assert_eq!(date_short("20261340"), None);
        assert_eq!(date_short(""), None);
    }

    #[test]
    fn 跳句和重聽() {
        let c = cues(); // 0–1000、1500–2500、2500–3000
        assert_eq!(cue_step(&c, 1700, true), Some(2500));
        assert_eq!(cue_step(&c, 1700, false), Some(0));
        assert_eq!(cue_step(&c, 200, false), Some(0));
        assert_eq!(cue_step(&c, 2800, true), Some(2500));
        assert_eq!(cue_step(&c, 1200, true), Some(1500)); // 兩句中間算前一句
        assert_eq!(cue_step(&[], 0, true), None);
        assert_eq!(cue_replay(&c, 1700), Some(1500));
        assert_eq!(cue_replay(&c, 1200), Some(0));
        assert_eq!(cue_replay(&c, -5), None);
    }
}
