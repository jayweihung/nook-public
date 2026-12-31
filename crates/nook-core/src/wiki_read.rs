//! Wiki 的閱讀：接回上次的位置、記閱讀時間、閱讀紀錄（書架進度、連續天數、下一頁、先修、難度）、
//! 每日複習卡、回原書。算法照網頁的 wikiReadingPosition.ts、wikiShelf.ts、wikiReview.ts，桌面和手機共用；
//! 資料是後端 /knowledge/wiki 的 progress、history、shelf、review、book-toc（Nook 金鑰都能用）。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};

use crate::api::{check, lenient, ApiError, Client, Result};
use crate::audio;
use crate::wiki::{
    attr, norm_slug, pct, replace_tag, split_fences, unescape, Book, Heading, Page, Section,
};

const DAY_MS: i64 = 24 * 3600 * 1000;

// ---- 讀到哪（/progress） ----

/// 每幾秒看一次讀到哪、累計閱讀時間
pub const POLL_S: u32 = 5;
/// 標題離上緣多近就算讀到了（沒縮放的長度）
pub const ANCHOR_TOP: f32 = 100.;

/// 讀到哪：頁（首頁是空字串）和標題錨點
#[derive(Debug, Clone, PartialEq)]
pub struct Position {
    pub path: String,
    pub anchor: Option<String>,
}

const PROGRESS: &str = "/knowledge/wiki/progress";

/// 後端不收空的頁名，首頁是 index
fn wire(path: &str) -> &str {
    match norm_slug(path) {
        "" => "index",
        p => p,
    }
}

/// 上緣附近最後一個捲過去的標題（頁裡的順序；top 是離捲動區上緣多遠）
pub fn pick_anchor<'a>(tops: impl Iterator<Item = (&'a str, f32)>) -> Option<&'a str> {
    tops.filter(|(a, top)| !a.is_empty() && *top <= ANCHOR_TOP)
        .last()
        .map(|(a, _)| a)
}

/// 第 i 段（[`crate::wiki::sections`]）在哪一小節，送給 Natasha 的 `wiki.anchor`。名字照後端 split_sections 的 title：
/// 一、二級標題是標題的字，三級前面帶它的二級（`刷新 › 為什麼要刷新`），四級以下算在外面那節，第一個標題前是「（開頭）」；
/// 只有標題、沒有內文的併進下一節。標題裡的粗體、連結記號 App 拿掉了，後端的還在
pub fn place(secs: &[Section], i: usize) -> Option<String> {
    const INTRO: &str = "（開頭）";
    let body = |s: &Section| s.md.lines().filter(|l| !l.trim().is_empty()).count();
    // 一節：從第幾段開始、名字、幾行（空行不算）
    let mut out: Vec<(usize, String, usize)> = Vec::new();
    let mut parent = "";
    for (k, s) in secs.iter().enumerate() {
        match (s.level, out.last_mut()) {
            (4.., Some(last)) => {
                last.2 += body(s);
                continue;
            }
            (1, _) => parent = "",
            (2, _) => parent = &s.title,
            _ => {}
        }
        let name = match s.level {
            1 | 2 => s.title.clone(),
            3 if parent.is_empty() => s.title.clone(),
            3 => format!("{parent} › {}", s.title),
            _ => INTRO.to_owned(),
        };
        out.push((k, name, body(s)));
    }
    let mut at = out.iter().rposition(|(k, ..)| *k <= i)?;
    while at + 1 < out.len() && out[at].2 <= 1 && out[at].1 != INTRO {
        at += 1;
    }
    let (_, name, lines) = out.swap_remove(at);
    (lines > 0 && !name.trim().is_empty()).then_some(name)
}

/// 每一段（[`crate::wiki::sections`]）的標題錨點；對不上的是 None。後端的 headings 是原稿的，
/// 數目一樣就照順序對，不一樣（少數圍欄寫法兩邊認的不同）才用標題的字找
pub fn anchors(sections: &[Section], headings: &[Heading]) -> Vec<Option<String>> {
    let same = sections.iter().filter(|s| s.level > 0).count() == headings.len();
    let mut rest = headings.iter();
    sections
        .iter()
        .map(|s| {
            if s.level == 0 {
                return None;
            }
            if same {
                return rest.next().map(|h| h.anchor.clone());
            }
            let mut look = rest.clone();
            let hit = look.find(|h| h.level == s.level && h.text == s.title)?;
            rest = look;
            Some(hit.anchor.clone())
        })
        .collect()
}

// ---- 閱讀時間（/history/tick） ----

/// 最近這麼久有捲動、點擊、按鍵才算在讀
pub const IDLE_S: u64 = 180;
/// 累計到幾秒送一次
const FLUSH_S: u32 = 30;

/// 正在累計的那頁
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Timer {
    path: String,
    secs: u32,
}

impl Timer {
    /// 過了 step 秒，現在在 path；active：真的在看。回要送出的（頁, 秒數）
    pub fn step(&mut self, path: &str, step: u32, active: bool) -> Option<(String, u32)> {
        let left = (self.path != path).then(|| self.leave()).flatten();
        if self.path != path {
            self.path = path.to_owned();
        }
        if active {
            self.secs += step;
        }
        if left.is_none() && self.secs >= FLUSH_S {
            return self.leave();
        }
        left
    }

    /// 離開 Wiki：還沒送的先送
    pub fn leave(&mut self) -> Option<(String, u32)> {
        let secs = std::mem::take(&mut self.secs);
        (secs > 0).then(|| (self.path.clone(), secs))
    }
}

// ---- 閱讀紀錄（/history） ----

/// 某一天讀某一頁幾秒
#[derive(Debug, Clone, Deserialize)]
pub struct Entry {
    pub path: String,
    /// YYYY-MM-DD（台北）
    pub day: String,
    #[serde(default)]
    pub seconds: u32,
}

/// 自己標的：想讀、讀完
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    Want,
    Done,
}

/// 這本 wiki 書的原書（書庫）或原音檔（影音）
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Source {
    /// book 或 video
    pub kind: String,
    pub id: String,
    /// 書摘頁的 slug
    #[serde(default)]
    pub page: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub file_type: Option<String>,
}

impl Source {
    pub fn is_video(&self) -> bool {
        self.kind == "video"
    }
}

/// 先修的一項：wiki 裡有那頁是 page，還沒有是 missing
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Prereq {
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub missing: Option<String>,
}

/// 讀不懂就當沒有（一個欄位壞掉不拖垮整本）
pub(crate) fn or_none<'de, D, T>(d: D) -> std::result::Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}

fn marks<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<HashMap<String, Mark>, D::Error> {
    let m: Option<HashMap<String, serde_json::Value>> = or_none(d)?;
    Ok(m.unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| Some((k, serde_json::from_value(v).ok()?)))
        .collect())
}

/// GET /history：近 120 天的紀錄（新的在前）、讀過的頁、標的書、全部的書（pages 是建議的閱讀順序）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct History {
    #[serde(default, deserialize_with = "lenient")]
    pub entries: Vec<Entry>,
    #[serde(default, deserialize_with = "lenient")]
    pub read_paths: Vec<String>,
    #[serde(default, deserialize_with = "marks")]
    pub shelf: HashMap<String, Mark>,
    #[serde(default, deserialize_with = "lenient")]
    pub books: Vec<Book>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Reading,
    Want,
    Done,
    New,
}

impl Status {
    /// 書架進度由上到下
    pub const ALL: [Status; 4] = [Status::Reading, Status::Want, Status::Done, Status::New];

    pub fn label(self) -> &'static str {
        match self {
            Status::Reading => "在讀",
            Status::Want => "想讀",
            Status::Done => "讀完",
            Status::New => "還沒開始",
        }
    }
}

/// 書架進度的一本
#[derive(Debug, Clone, PartialEq)]
pub struct ShelfRow {
    pub book: String,
    pub title: String,
    pub read: usize,
    pub total: usize,
    pub status: Status,
    /// 照建議順序第一個還沒讀的頁
    pub next: Option<String>,
}

impl ShelfRow {
    /// 開 next 的那顆鈕寫什麼
    pub fn go(&self) -> &'static str {
        if self.read == 0 {
            "開始讀"
        } else {
            "接著讀"
        }
    }
}

/// 下一頁提醒
#[derive(Debug, Clone, PartialEq)]
pub struct NextStep {
    pub next: String,
    /// next 在建議順序裡是第幾步（1 起算）
    pub step: usize,
    pub total: usize,
    /// 這頁之前還沒讀的
    pub skipped: Vec<String>,
}

impl NextStep {
    /// 提醒條第一行：照順序讀的寫第幾步；跳著讀的寫這頁前面還有幾頁沒讀（next 會是最前面沒讀的那頁）
    pub fn head(&self, book: &str) -> String {
        if self.skipped.is_empty() {
            format!("{book} · 建議順序第 {}/{} 步", self.step, self.total)
        } else {
            format!("{book} · 這頁前面還有 {} 頁沒讀", self.skipped.len())
        }
    }

    /// 去 next 那顆鈕的字；label 是 next 的頁名
    pub fn go(&self, label: &str) -> String {
        if self.skipped.is_empty() {
            format!("下一頁：{label}")
        } else {
            format!("先補第 {} 步：{label}", self.step)
        }
    }

    /// 沒讀的那幾頁，只寫前四個名字；沒跳過是 None
    pub fn missed(&self, label: impl Fn(&str) -> String) -> Option<String> {
        if self.skipped.is_empty() {
            return None;
        }
        let names: Vec<String> = self.skipped.iter().take(4).map(|p| label(p)).collect();
        let more = if self.skipped.len() > 4 { "…" } else { "" };
        Some(format!("沒讀的：{}{more}", names.join("、")))
    }
}

/// 先修檢查的一項
#[derive(Debug, Clone, PartialEq)]
pub struct PrereqRow {
    /// None 是 wiki 裡還沒有這頁
    pub page: Option<String>,
    pub label: String,
    pub read: bool,
    /// 那頁屬於哪本書
    pub from: Option<String>,
}

/// 難度由左到右
pub const LEVELS: [&str; 4] = ["入門", "基礎", "中階", "進階"];
/// 標了程度、但不在 LEVELS 裡的（後端新加的級別、打錯字）放最右邊這欄，不從地圖消失
pub const OTHER_LEVEL: &str = "其他";

/// 難度地圖要畫的欄：LEVELS，有書落在「其他」才多一欄
pub fn map_levels(nodes: &[LevelNode]) -> Vec<&'static str> {
    let other = nodes.iter().any(|n| n.level == OTHER_LEVEL);
    LEVELS
        .into_iter()
        .chain(other.then_some(OTHER_LEVEL))
        .collect()
}

/// 難度地圖的一本
#[derive(Debug, Clone, PartialEq)]
pub struct LevelNode {
    pub book: String,
    pub title: String,
    pub level: String,
    pub started: bool,
    /// 先讀（別本書）、之後（把這本當先修的）
    pub pre: Vec<String>,
    pub post: Vec<String>,
}

impl LevelNode {
    /// 領域：最上層的資料夾
    pub fn domain(&self) -> &str {
        self.book.split('/').next().unwrap_or("")
    }
}

/// 台北的今天是 1970-01-01 起第幾天
pub fn taipei_day(now_ms: i64) -> i64 {
    (now_ms + 8 * 3600 * 1000).div_euclid(DAY_MS)
}

fn day_num(day: &str) -> Option<i64> {
    Some(crate::trend::iso_ms(&format!("{day}T00:00"))?.div_euclid(DAY_MS))
}

/// 第幾天（[`taipei_day`]）是星期幾：日、一…六
pub fn weekday(day: i64) -> &'static str {
    ["四", "五", "六", "日", "一", "二", "三"][day.rem_euclid(7) as usize] // 1970-01-01 是星期四
}

/// 0 分、不到 1 分、18 分、3 小時 12 分
pub fn duration(secs: u32) -> String {
    if secs == 0 {
        return "0 分".into();
    }
    if secs < 60 {
        return "不到 1 分".into();
    }
    let m = (f64::from(secs) / 60.).round() as u32;
    if m < 60 {
        format!("{m} 分")
    } else {
        format!("{} 小時 {} 分", m / 60, m % 60)
    }
}

fn owns(b: &Book, page: &str) -> bool {
    page == b.book
        || page
            .strip_prefix(b.book.as_str())
            .is_some_and(|r| r.starts_with('/'))
}

impl History {
    fn read(&self) -> HashSet<&str> {
        self.read_paths.iter().map(|p| norm_slug(p)).collect()
    }

    fn row(&self, b: &Book, read: &HashSet<&str>) -> ShelfRow {
        let n = b.pages.iter().filter(|p| read.contains(p.as_str())).count();
        let total = b.pages.len();
        let mark = self.shelf.get(&b.book);
        ShelfRow {
            book: b.book.clone(),
            title: b.title.clone(),
            read: n,
            total,
            status: if mark == Some(&Mark::Done) || (total > 0 && n == total) {
                Status::Done
            } else if n > 0 {
                Status::Reading
            } else if mark == Some(&Mark::Want) {
                Status::Want
            } else {
                Status::New
            },
            next: b.pages.iter().find(|p| !read.contains(p.as_str())).cloned(),
        }
    }

    pub fn rows(&self) -> Vec<ShelfRow> {
        let read = self.read();
        self.books.iter().map(|b| self.row(b, &read)).collect()
    }

    /// 頁屬於哪本書（還沒排進 pages 的新頁看資料夾）
    pub fn book_of(&self, path: &str) -> Option<&Book> {
        let p = norm_slug(path);
        self.books
            .iter()
            .find(|b| b.pages.iter().any(|x| x == p) || owns(b, p))
    }

    /// 書號是這個的原書（書庫的，不算影音）和它的書名
    pub fn source_of(&self, id: &str) -> Option<(&Source, &str)> {
        self.books.iter().find_map(|b| {
            let s = b.source.as_ref()?;
            (!s.is_video() && s.id == id).then_some((s, b.title.as_str()))
        })
    }

    /// 照建議順序下一頁該讀哪頁；不在書裡、整本讀完是 None。人在的這頁當讀過
    pub fn next_step(&self, path: &str) -> Option<NextStep> {
        let cur = norm_slug(path);
        let pages = &self
            .books
            .iter()
            .find(|b| b.pages.iter().any(|p| p == cur))?
            .pages;
        let mut read = self.read();
        read.insert(cur);
        let unread = |p: &&String| !read.contains(p.as_str());
        let i = pages.iter().position(|p| unread(&p))?;
        Some(NextStep {
            next: pages[i].clone(),
            step: i + 1,
            total: pages.len(),
            skipped: pages
                .iter()
                .take_while(|p| *p != cur)
                .filter(unread)
                .cloned()
                .collect(),
        })
    }

    /// 頁的名字：書首頁用書名、有標題用標題，再來是 slug 最後一段
    pub fn label(&self, path: &str) -> String {
        let p = norm_slug(path);
        if let Some(b) = self.books.iter().find(|b| b.book == p) {
            return b.title.clone();
        }
        self.books
            .iter()
            .find_map(|b| b.titles.get(p).filter(|t| !t.is_empty()).cloned())
            .unwrap_or_else(|| match p.rsplit('/').next() {
                Some("") | None => "首頁".into(),
                Some(s) => s.into(),
            })
    }

    /// 近 7 天每天幾秒，最後一格是今天（[`taipei_day`]）
    pub fn week(&self, today: i64) -> [u32; 7] {
        let mut out = [0u32; 7];
        for e in &self.entries {
            if let Some(i) = day_num(&e.day)
                .and_then(|d| usize::try_from(d - today + 6).ok())
                .filter(|i| *i < 7)
            {
                out[i] = out[i].saturating_add(e.seconds);
            }
        }
        out
    }

    /// 連續幾天有讀；今天還沒讀不算斷
    pub fn streak(&self, today: i64) -> u32 {
        let days: HashSet<i64> = self
            .entries
            .iter()
            .filter(|e| e.seconds > 0)
            .filter_map(|e| day_num(&e.day))
            .collect();
        let start = if days.contains(&today) {
            today
        } else {
            today - 1
        };
        (0..).take_while(|i| days.contains(&(start - i))).count() as u32
    }

    /// 送出一段閱讀後先記成讀過，不必等下一次拿
    pub fn mark_read(&mut self, path: &str) {
        let p = norm_slug(path);
        if !self.read_paths.iter().any(|x| norm_slug(x) == p) {
            self.read_paths.push(p.to_owned());
        }
    }

    /// 照建議順序從 from 翻到下一頁 to：from 算讀過（還沒滿 [`POLL_S`] 就翻頁的，不然新的一頁會叫人回頭補它）。
    /// 回 true 是這次才算的，呼叫端再送後端一秒
    pub fn follow(&mut self, from: &str, to: &str) -> bool {
        let new = !self.read().contains(norm_slug(from))
            && (self.next_step(from))
                .is_some_and(|s| s.skipped.is_empty() && s.next == norm_slug(to));
        if new {
            self.mark_read(from);
        }
        new
    }

    /// 書首頁的先修檢查：（程度, 每一項）；不是書首頁、沒有先修是 None
    pub fn prereqs(&self, path: &str) -> Option<(Option<&str>, Vec<PrereqRow>)> {
        let cur = norm_slug(path);
        let b = self.books.iter().find(|b| b.book == cur)?;
        let read = self.read();
        let rows: Vec<PrereqRow> = b
            .prereqs
            .iter()
            .filter_map(|p| match (&p.page, &p.missing) {
                (Some(page), _) => Some(PrereqRow {
                    page: Some(page.clone()),
                    label: self.label(page),
                    read: read.contains(page.as_str()),
                    from: self
                        .books
                        .iter()
                        .find(|b| owns(b, page))
                        .map(|b| b.title.clone())
                        // 先修就是那本書的首頁：不重複寫書名
                        .filter(|t| *t != self.label(page)),
                }),
                (None, Some(m)) => Some(PrereqRow {
                    page: None,
                    label: m.clone(),
                    read: false,
                    from: None,
                }),
                _ => None,
            })
            .collect();
        (!rows.is_empty()).then_some((b.level.as_deref(), rows))
    }

    /// 難度地圖：標了程度的書；書 A 的先修頁在書 B 裡，B 就是 A 的先修
    pub fn level_map(&self) -> Vec<LevelNode> {
        let read = self.read();
        let mut out: Vec<LevelNode> = self
            .books
            .iter()
            .filter_map(|b| {
                let level = b
                    .level
                    .as_deref()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())?;
                let level = if LEVELS.contains(&level) {
                    level
                } else {
                    OTHER_LEVEL
                }
                .to_string();
                let mut pre: Vec<String> = Vec::new();
                for page in b.prereqs.iter().filter_map(|p| p.page.as_deref()) {
                    if let Some(o) = self.books.iter().find(|o| owns(o, page)) {
                        if o.book != b.book && !pre.contains(&o.book) {
                            pre.push(o.book.clone());
                        }
                    }
                }
                let r = self.row(b, &read);
                Some(LevelNode {
                    book: b.book.clone(),
                    title: b.title.clone(),
                    level,
                    started: r.read > 0 || r.status == Status::Done,
                    pre,
                    post: Vec::new(),
                })
            })
            .collect();
        let edges: Vec<(String, String)> = out
            .iter()
            .flat_map(|n| n.pre.iter().map(|p| (p.clone(), n.book.clone())))
            .collect();
        for (p, n) in edges {
            if let Some(x) = out.iter_mut().find(|x| x.book == p) {
                x.post.push(n);
            }
        }
        out
    }
}

// ---- 回原書 ----

/// 句子旁的 ↗ 換成的連結開頭（後面是 [`Quote`]：`書號:` 可有可無，再來是百分比編碼的原句）
pub const QUOTE_URL: &str = "nook-quote:";

/// 一個 ↗ 指的原句
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quote {
    pub text: String,
    /// 寫明是哪一本（別本書的主張併進這頁）的書號；沒有就是這頁所屬的書
    pub book: Option<String>,
}

fn book_no(s: &str) -> bool {
    (1..=9).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

/// 主張結尾的原句錨點 `<a class="src-anchor" data-q="原句" data-book="書號">↗</a>`（data-book 可有可無）
/// 換成 `[↗](<nook-quote:…>)`，
/// 再交給 [`crate::wiki::prepare`]（它會拿掉沒換的）；程式碼區塊不動
pub fn quote_links(md: &str) -> String {
    let link = |a: &str| match attr(a, "data-q").map(unescape) {
        Some(q) if !q.trim().is_empty() => {
            let book = attr(a, "data-book").filter(|b| book_no(b));
            let book = book.map_or(String::new(), |b| format!("{b}:"));
            format!("[↗](<{QUOTE_URL}{book}{}>)", pct(q.trim()))
        }
        _ => String::new(),
    };
    split_fences(md)
        .into_iter()
        .enumerate()
        .map(|(i, part)| match i % 2 {
            1 => part.to_owned(),
            _ => replace_tag(part, "<a class=\"src-anchor\"", "</a>", |_, a| link(a)),
        })
        .collect()
}

/// 點到的 ↗ → 原句
pub fn link_quote(url: &str) -> Option<Quote> {
    let rest = url.strip_prefix(QUOTE_URL)?;
    // 原句裡的冒號編碼過，露在外面的只有書號後面那個
    let (book, q) = match rest.split_once(':') {
        Some((b, q)) if book_no(b) => (Some(b.to_owned()), q),
        _ => (None, rest),
    };
    let text = audio::percent_decode(q).filter(|q| !q.is_empty())?;
    Some(Quote { text, book })
}

/// 一段裡的每個 ↗：（在這段的幾分之幾, 原句）
fn quotes(md: &str) -> Vec<(f32, Quote)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = md[at..].find(QUOTE_URL) {
        let start = at + i;
        let end = md[start..].find('>').map_or(md.len(), |j| start + j);
        if let Some(q) = link_quote(&md[start..end]) {
            out.push((start as f32 / md.len() as f32, q));
        }
        at = end;
    }
    out
}

/// 頁首「請 Natasha 講解」送的那句（電腦版、Android 同一句）：選了字講選的，沒選講畫面上那段（section 是那段標題，
/// 頁首、沒標題的開頭段給 None 就講整頁）。選的字或那段的內文另外放在 seeing 的 wiki.selection
pub fn explain_ask(page: &str, section: Option<&str>, selected: bool) -> String {
    let page = page.trim();
    match section.map(str::trim).filter(|s| !s.is_empty()) {
        _ if selected => format!("講解我在「{page}」選的這段"),
        Some(sec) => format!("講解「{page}」的〈{sec}〉這一段"),
        None => format!("講解「{page}」這頁在講什麼"),
    }
}

/// 沒選字時給 Natasha 看的那段：拿掉圖的內部佔位 `![圖說](nook-fig:N)`（圖說另有一行留著），
/// 排成圖的數學式換回 LaTeX 原文，連續空行併成一行（電腦版、Android 同一段）
pub fn explain_text(md: &str) -> String {
    let md = &crate::math::each_alt(md, |a| format!("${}$", crate::math::unescape(a)));
    let mut s = String::with_capacity(md.len());
    let mut rest = md.as_str();
    while let Some(i) = rest.find("![") {
        let tail = &rest[i..];
        // 圖說裡沒有 [ ]：前面一個沒收尾的 `![`（程式碼的 `#![allow]`、參照式圖）不會吃到後面的佔位
        let end = (tail.find("]("))
            .filter(|&j| !tail[2..j].contains(['[', ']']))
            .filter(|&j| tail[j + 2..].starts_with(crate::wiki::FIG_URL))
            .and_then(|j| tail[j..].find(')').map(|k| j + k + 1))
            .filter(|&e| !tail[..e].contains('\n'));
        let take = end.map_or(i + 2, |_| i);
        s.push_str(&rest[..take]);
        rest = &rest[end.map_or(take, |e| i + e)..];
    }
    s.push_str(rest);
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for l in s.lines() {
        blank = if l.trim().is_empty() { blank + 1 } else { 0 };
        if blank < 2 {
            out.push_str(l.trim_end());
            out.push('\n');
        }
    }
    out.trim().to_owned()
}

/// 畫面上第一個露出來的 ↗ 的原句（↗ 在每條主張的結尾，所以就是正在讀的那條）；
/// 畫面上沒有就用剛捲過去的最後一個。top、bottom 是（第幾段, 那段的幾分之幾）
/// shortcut: 位置照字數估，一段裡圖或表格很多時會差一兩條；畫面元件給得出每個連結的位置再改
pub fn quote_in_view(secs: &[Section], top: (usize, f32), bottom: (usize, f32)) -> Option<Quote> {
    let mut above = None;
    for (i, s) in secs.iter().enumerate().take(bottom.0 + 1) {
        for (f, q) in quotes(&s.md) {
            if (i, f) > bottom {
                return above;
            }
            if (i, f) >= top {
                return Some(q);
            }
            above = Some(q);
        }
    }
    above
}

/// 原書目錄的一列：PDF 有頁碼、EPUB 有 href
#[derive(Debug, Clone, Deserialize)]
pub struct TocEntry {
    pub title: String,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub href: Option<String>,
}

/// 「原書 · 本章」要跳去的地方
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chapter {
    /// PDF 的第幾頁
    Page(u32),
    /// EPUB 書裡的檔（`ch03.xhtml#s1`），閱讀器只認這本書有的
    Href(String),
}

/// 章名比對用：章號統一成 `ch<n>`，拿掉空白和標點、小寫
fn norm_title(s: &str) -> String {
    let c: Vec<char> = s.to_lowercase().chars().collect();
    let digits = |mut i: usize| {
        let a = i;
        while c.get(i).is_some_and(char::is_ascii_digit) {
            i += 1;
        }
        (a, i)
    };
    // 「Chapter 03」「ch. 3」「ch3」的（數字開始, 數字結束）
    let chapter = |i: usize| {
        let word = |w: &str| c[i..].iter().copied().take(w.len()).eq(w.chars());
        if !word("ch") || (i > 0 && (c[i - 1].is_ascii_alphanumeric() || c[i - 1] == '_')) {
            return None;
        }
        let mut j = i + if word("chapter") { 7 } else { 2 };
        while c.get(j).is_some_and(|x| x.is_whitespace()) {
            j += 1;
        }
        if c.get(j) == Some(&'.') {
            j += 1;
        }
        while c.get(j).is_some_and(|x| x.is_whitespace()) {
            j += 1;
        }
        Some(digits(j)).filter(|(a, b)| a < b)
    };
    let num = |(a, b): (usize, usize)| {
        let n: String = c[a..b].iter().collect();
        let t = n.trim_start_matches('0');
        format!("ch{}", if t.is_empty() { "0" } else { t })
    };
    let mut out = String::new();
    let mut i = 0;
    // 開頭的「3.」「03 」也是章號
    let head = digits(0);
    if (1..=3).contains(&(head.1 - head.0))
        && c.get(head.1)
            .is_some_and(|x| x.is_whitespace() || ".．、:：)".contains(*x))
    {
        out.push_str(&num(head));
        i = head.1;
    }
    while i < c.len() {
        if let Some(d) = chapter(i) {
            out.push_str(&num(d));
            i = d.1;
            continue;
        }
        if !c[i].is_whitespace() && !"・·:：,，.。、-—–_{}「」『』\"'“”".contains(c[i])
        {
            out.push(c[i]);
        }
        i += 1;
    }
    out
}

/// needle 在 hay 裡，而且後面不是緊接著數字（「ch1」不算在「ch12」裡）
fn contains_title(hay: &str, needle: &str) -> bool {
    hay.match_indices(needle)
        .any(|(i, _)| !hay[i + needle.len()..].starts_with(|c: char| c.is_ascii_digit()))
}

/// 書摘頁的章名 → 原書的那章（PDF 頁碼、EPUB href）：完全一樣 → 目錄標題包在章名裡（取最長）→
/// 章號一樣 → 章名自己寫的 p.N（只有 PDF）
pub fn chapter_at(heading: &str, toc: &[TocEntry], file_type: Option<&str>) -> Option<Chapter> {
    let is = |t: &str| file_type.is_some_and(|f| f.eq_ignore_ascii_case(t));
    let at = |e: &TocEntry| -> Option<Chapter> {
        if is("pdf") {
            e.page.filter(|p| *p > 0).map(Chapter::Page)
        } else {
            let h = e.href.as_deref().map(str::trim).filter(|h| !h.is_empty())?;
            Some(Chapter::Href(h.into()))
        }
    };
    if !is("pdf") && !is("epub") {
        return None;
    }
    let h = norm_title(heading);
    if h.is_empty() {
        return None;
    }
    let toc: Vec<(String, &TocEntry)> = toc.iter().map(|e| (norm_title(&e.title), e)).collect();
    let exact = toc.iter().find(|(n, _)| *n == h);
    let inside = || {
        let mut best: Option<&(String, &TocEntry)> = None;
        for e in &toc {
            let len = e.0.chars().count();
            if len >= 3
                && contains_title(&h, &e.0)
                && best.is_none_or(|b| len > b.0.chars().count())
            {
                best = Some(e);
            }
        }
        best
    };
    // 到第一個章號為止（「第壹篇ch2」）
    let by_number = || {
        let i = h
            .match_indices("ch")
            .find(|(i, _)| h[i + 2..].starts_with(|c: char| c.is_ascii_digit()))?
            .0
            + 2;
        let n = h[i..].bytes().take_while(u8::is_ascii_digit).count();
        let key = &h[..i + n];
        toc.iter().find(|(n, _)| {
            n.strip_prefix(key)
                .is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_digit()))
        })
    };
    if let Some(e) = exact.or_else(inside).or_else(by_number) {
        return at(e.1);
    }
    if !is("pdf") {
        return None;
    }
    let low = heading.to_lowercase();
    let rest = low[low.find("p.")? + 2..].trim_start();
    let n = rest.bytes().take_while(u8::is_ascii_digit).count();
    rest[..n].parse().ok().filter(|p| *p > 0).map(Chapter::Page)
}

// ---- 每日複習卡（/review） ----

/// 劃線卡在原書的哪裡
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct CardAt {
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub find: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Card {
    pub key: String,
    #[serde(default)]
    pub book_title: String,
    #[serde(default)]
    pub heading: String,
    /// 章卡：這章的重點；單字卡：意思、例句；劃線卡：第一個是原句
    #[serde(default, deserialize_with = "lenient")]
    pub claims: Vec<String>,
    /// 書摘頁、聽力頁；劃線卡是空的
    #[serde(default)]
    pub page: String,
    #[serde(default)]
    pub is_new: bool,
    /// word、highlight；沒有是章卡
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub audio: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// 劃線的顏色（yellow、green、red、blue）
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default, deserialize_with = "or_none")]
    pub source: Option<Source>,
    #[serde(default, deserialize_with = "or_none")]
    pub at: Option<CardAt>,
}

impl Card {
    pub fn word(&self) -> bool {
        self.kind.as_deref() == Some("word")
    }

    pub fn highlight(&self) -> bool {
        self.kind.as_deref() == Some("highlight")
    }

    /// 上課沒答對的字、老師排的卡不能退出（後端也擋）
    pub fn can_retire(&self) -> bool {
        !self.key.starts_with("en:") && !self.key.starts_with("tutor:")
    }

    /// 單字卡的發音（[`crate::audio::fetch`] 收的連結）：有剪好的用剪好的，沒有就念那個字
    pub fn sound(&self) -> Option<String> {
        self.word()
            .then(|| card_sound(self.audio.as_deref(), &self.heading))?
    }
}

pub(crate) fn card_sound(audio: Option<&str>, word: &str) -> Option<String> {
    match audio.filter(|a| audio::linkable(a)) {
        Some(a) => Some(format!("{}{a}", audio::AUDIO_URL)),
        None => Some(format!("{}{}", audio::SAY_URL, pct(word))),
    }
    .filter(|l| audio::playable(l))
}

/// GET /review：今天到期的和新的；pool 是 0 代表還沒讀過有卡的書
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Deck {
    #[serde(default, deserialize_with = "lenient")]
    pub cards: Vec<Card>,
    #[serde(default)]
    pub pool: u32,
    /// 單字還有幾張（在單字庫複習）；舊的後端沒有
    #[serde(default)]
    pub words_left: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grade {
    Again,
    Hard,
    Good,
    /// 不再出
    Retire,
}

impl Grade {
    /// 三顆評分鈕，由左到右
    pub const ALL: [Grade; 3] = [Grade::Again, Grade::Hard, Grade::Good];

    pub fn label(self) -> &'static str {
        match self {
            Grade::Again => "忘了",
            Grade::Hard => "猶豫",
            Grade::Good => "記得",
            Grade::Retire => "不再出",
        }
    }

    pub(crate) fn wire(self) -> &'static str {
        match self {
            Grade::Again => "again",
            Grade::Hard => "hard",
            Grade::Good => "good",
            Grade::Retire => "retire",
        }
    }
}

impl Deck {
    /// 評完第一張：忘了的排到這一輪最後面，其他拿掉。回剛評的那張
    pub fn grade(&mut self, g: Grade) -> Option<Card> {
        if self.cards.is_empty() {
            return None;
        }
        let c = self.cards.remove(0);
        if g == Grade::Again {
            self.cards.push(Card {
                is_new: false,
                ..c.clone()
            });
        }
        Some(c)
    }

    /// 復原：放回最前面
    pub fn restore(&mut self, card: Card) {
        self.cards.retain(|c| c.key != card.key);
        self.cards.insert(0, card);
    }
}

// ---- 連線 ----

impl Client {
    fn wiki_put(&self, path: &str, body: &serde_json::Value) -> Result<()> {
        let resp = self
            .agent()
            .put(self.url(path))
            .header("Authorization", self.bearer()?)
            .send_json(body)?;
        check(resp).map(|_| ())
    }

    /// 上次讀到哪；還沒讀過是 None
    pub fn wiki_progress(&self) -> Result<Option<Position>> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            path: Option<String>,
            #[serde(default)]
            anchor: Option<String>,
        }
        let r: Raw = self.get_kept(PROGRESS, &[])?;
        Ok(r.path.filter(|p| !p.is_empty()).map(|p| Position {
            path: norm_slug(&p).to_owned(),
            anchor: r.anchor.filter(|a| !a.is_empty()),
        }))
    }

    pub fn save_wiki_progress(&self, p: &Position) -> Result<()> {
        // 後端的錨點最多 200 字，超過整筆退回：不帶錨點，至少記得住頁
        let body = serde_json::json!({ "path": wire(&p.path),
            "anchor": p.anchor.as_deref().filter(|a| a.chars().count() <= 200) });
        self.wiki_put(PROGRESS, &body)?;
        // 下次開 Wiki 先拿這頁（[`Client::wiki_start`]）
        if let Some((name, kept, round)) = self.slot(PROGRESS, &[])? {
            kept.put(&name, round, body.to_string().as_bytes());
        }
        Ok(())
    }

    /// 第一次進 Wiki：上次讀到哪，和那一頁（沒讀過是首頁）。問的同時先拿這台記得的那頁，
    /// 猜對就只等一輪；問不到（不是登入過期）就用這台記得的
    pub fn wiki_start(self: &Arc<Client>) -> Result<(Option<Position>, Result<Page>)> {
        let path = |p: &Option<Position>| p.as_ref().map_or(String::new(), |p| p.path.clone());
        let last = self.last().wiki_progress().ok().flatten();
        let guess = path(&last);
        let (tx, rx) = std::sync::mpsc::channel();
        let (api, slug) = (self.clone(), guess.clone());
        // 猜錯就不等它，所以不用 scope
        std::thread::spawn(move || {
            let _ = tx.send(api.wiki_page(&slug));
        });
        let pos = match self.wiki_progress() {
            Err(ApiError::Unauthorized) => return Err(ApiError::Unauthorized),
            r => r.unwrap_or(last),
        };
        let slug = path(&pos);
        let page = match (slug == guess).then(|| rx.recv()) {
            Some(Ok(p)) => p,
            _ => self.wiki_page(&slug),
        };
        Ok((pos, page))
    }

    /// 記這頁讀了幾秒
    pub fn wiki_tick(&self, path: &str, seconds: u32) -> Result<()> {
        let body = serde_json::json!({ "path": wire(path), "seconds": seconds });
        check(self.post("/knowledge/wiki/history/tick", &body)?).map(|_| ())
    }

    pub fn wiki_history(&self) -> Result<History> {
        self.get_json("/knowledge/wiki/history", &[])
    }

    /// 標想讀、讀完；None 是取消
    pub fn wiki_mark(&self, book: &str, mark: Option<Mark>) -> Result<()> {
        self.wiki_put(
            "/knowledge/wiki/shelf",
            &serde_json::json!({ "book": book, "status": mark }),
        )
    }

    /// 原書的目錄；id 不是數字（不是書庫的書）是空的
    pub fn wiki_book_toc(&self, id: &str) -> Result<Vec<TocEntry>> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default, deserialize_with = "lenient")]
            toc: Vec<TocEntry>,
        }
        let Ok(id) = id.parse::<u64>() else {
            return Ok(Vec::new());
        };
        let r: Raw = self.get_json(&format!("/knowledge/wiki/book-toc/{id}"), &[])?;
        Ok(r.toc)
    }

    /// 書的章、劃線、老師排的；單字在單字庫複習（[`crate::words`]）
    pub fn wiki_review(&self) -> Result<Deck> {
        self.get_json("/knowledge/wiki/review", &[("words", "none".into())])
    }

    /// 評一張。「不再出」回退出前的到期日（原本是新卡是 None），復原時原樣交回
    pub fn wiki_grade(&self, key: &str, g: Grade) -> Result<Option<String>> {
        let body = serde_json::json!({ "key": key, "grade": g.wire() });
        let v: serde_json::Value = check(self.post("/knowledge/wiki/review", &body)?)?
            .body_mut()
            .read_json()
            .map_err(ApiError::from)?;
        Ok(v.get("prev_due").and_then(|d| d.as_str()).map(Into::into))
    }

    /// 復原「不再出」
    pub fn wiki_unretire(&self, key: &str, prev_due: Option<&str>) -> Result<()> {
        let body = serde_json::json!({ "key": key, "grade": "unretire", "prev_due": prev_due });
        check(self.post("/knowledge/wiki/review", &body)?).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 後端 /history 的形狀（wiki.py get_wiki_history）：null、壞的那筆都要吃得下
    fn hist(read: &[&str], shelf: &str) -> History {
        let v = serde_json::json!({
            "entries": [], "read_paths": read,
            "shelf": serde_json::from_str::<serde_json::Value>(shelf).unwrap(),
            "books": [{"book": "財經/x", "title": "X 書", "level": "基礎",
                "prereqs": [{"page": "財經/y/a", "missing": null}, {"page": null, "missing": "統計"}],
                "source": {"kind": "book", "id": "7", "page": "財經/x/書摘", "file": "a.md", "name": null, "file_type": "pdf"},
                "pages": ["財經/x", "財經/x/書摘", "財經/x/a", "財經/x/b"],
                "titles": {"財經/x/a": "甲頁"}},
              {"book": "財經/y", "title": "Y 書", "level": "入門", "prereqs": null, "source": null,
                "pages": ["財經/y"], "titles": {}},
              {"title": "壞的"}],
        });
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn 請natasha講解_選字_這段_整頁() {
        assert_eq!(
            explain_ask("RISC-V", Some("暫存器"), true),
            "講解我在「RISC-V」選的這段"
        );
        assert_eq!(
            explain_ask(" RISC-V ", Some(" 暫存器 "), false),
            "講解「RISC-V」的〈暫存器〉這一段"
        );
        assert_eq!(
            explain_ask("RISC-V", Some("  "), false),
            "講解「RISC-V」這頁在講什麼"
        );
        assert_eq!(
            explain_ask("RISC-V", None, false),
            "講解「RISC-V」這頁在講什麼"
        );
    }

    #[test]
    fn 請natasha講解_那段拿掉圖的佔位() {
        let md = "這是 mt76 頁。\n\n\n\n![圖：RC 充電](nook-fig:0)\n\n（圖：RC 充電）\n\n\n\n![外面](https://e.com/a.png) ![圖](nook-fig:1) 後面\n![沒收尾](nook-fig:2\n)";
        assert_eq!(
            explain_text(md),
            "這是 mt76 頁。\n\n（圖：RC 充電）\n\n![外面](https://e.com/a.png)  後面\n![沒收尾](nook-fig:2\n)"
        );
        assert_eq!(explain_text("  "), "");
        assert_eq!(
            explain_text("`#![allow(x)]` 和 ![a][ref] 再 ![圖](nook-fig:0)。"),
            "`#![allow(x)]` 和 ![a][ref] 再 。"
        );
        // 粗體旁邊隔開用的看不見的字不送（crate::bold）
        let (md, ..) = crate::wiki::prepare("**`reg`**這個", &HashMap::new(), &HashMap::new());
        assert!(md.contains("&#8203;"), "{md}");
        assert_eq!(explain_text(&md), "**`reg`**這個");
    }

    #[test]
    fn 書架進度_狀態和下一頁() {
        let h = hist(&["財經/x/", "財經/x/a"], "{}");
        assert_eq!(h.books.len(), 2, "壞的那本跳過");
        let r = &h.rows()[0];
        assert_eq!((r.read, r.total, r.status), (2, 4, Status::Reading));
        assert_eq!(r.next.as_deref(), Some("財經/x/書摘"));
        let status = |read: &[&str], s: &str| hist(read, s).rows()[0].status;
        assert_eq!(status(&[], r#"{"財經/x":"want"}"#), Status::Want);
        assert_eq!(status(&[], r#"{"財經/x":"?"}"#), Status::New);
        assert_eq!(status(&["財經/x"], r#"{"財經/x":"done"}"#), Status::Done);
        let all = ["財經/x", "財經/x/書摘", "財經/x/a", "財經/x/b"];
        assert_eq!(status(&all, "null"), Status::Done);
    }

    #[test]
    fn 下一頁_跳過的_整本讀完沒有() {
        let s = hist(&["財經/x"], "{}").next_step("/財經/x/b").unwrap();
        assert_eq!((s.step, s.total, s.next.as_str()), (2, 4, "財經/x/書摘"));
        assert_eq!(s.skipped, ["財經/x/書摘", "財經/x/a"]);
        assert_eq!(
            hist(&[], "{}").next_step("財經/x").unwrap().next,
            "財經/x/書摘"
        );
        assert!(hist(&[], "{}").next_step("交易室/2330").is_none());
        let most = ["財經/x", "財經/x/書摘", "財經/x/a"];
        assert!(hist(&most, "{}").next_step("財經/x/b").is_none());
        // 照順序翻的那頁馬上算讀過；跳著點、已經讀過、往回翻的不算
        let mut h = hist(&[], "{}");
        assert!(!h.follow("財經/x", "財經/x/a"));
        assert!(h.follow("財經/x", "/財經/x/書摘"));
        assert!(h.next_step("財經/x/書摘").unwrap().skipped.is_empty());
        assert!(!h.follow("財經/x", "財經/x/書摘"));
        assert!(!h.follow("財經/x/書摘", "財經/x"));
        assert!(!h.follow("財經/x/b", "財經/x/書摘"));
        assert_eq!(h.read_paths, ["財經/x"]);
    }

    #[test]
    fn 頁名_書的頁_先修_難度地圖() {
        let mut h = hist(&[], "{}");
        assert_eq!(h.label("財經/x"), "X 書");
        assert_eq!(h.label("財經/x/a"), "甲頁");
        assert_eq!(h.label("財經/x/b"), "b");
        assert_eq!(h.label("index"), "首頁");
        assert_eq!(h.book_of("財經/x/新頁").unwrap().title, "X 書");
        assert!(h.book_of("財經/xy").is_none());
        h.mark_read("財經/y/a/index");
        h.mark_read("財經/y/a");
        assert_eq!(h.read_paths, ["財經/y/a"]);
        let (level, rows) = h.prereqs("財經/x/").unwrap();
        assert_eq!(level, Some("基礎"));
        assert!(rows[0].read && rows[0].from.as_deref() == Some("Y 書"));
        assert_eq!(
            (rows[1].page.as_ref(), rows[1].label.as_str()),
            (None, "統計")
        );
        assert!(h.prereqs("財經/y").is_none());
        let m = h.level_map();
        assert_eq!(m[0].pre, ["財經/y"]);
        assert_eq!((m[1].post[0].as_str(), m[1].domain()), ("財經/x", "財經"));
        assert_eq!(map_levels(&m), LEVELS, "沒有不認得的就不多畫一欄");
        // 不認得的級別放「其他」，不從地圖消失；空白當沒標
        h.books[0].level = Some(" 專家 ".into());
        h.books[1].level = Some(" ".into());
        let m = h.level_map();
        assert_eq!((m.len(), m[0].level.as_str()), (1, OTHER_LEVEL));
        assert_eq!(map_levels(&m).last(), Some(&OTHER_LEVEL));
    }

    #[test]
    fn 近七天_連續天數_跨月() {
        let mut h = History::default();
        let e = |day: &str, seconds| Entry {
            path: "p".into(),
            day: day.into(),
            seconds,
        };
        h.entries = vec![
            e("2026-10-01", 60),
            e("2026-09-30", 30),
            e("2026-09-30", 5),
            e("2026-09-20", 9),
            e("壞的", 9),
        ];
        // 台北 2026-10-02 00:30 ＝ UTC 前一天 16:30
        let today = taipei_day(crate::trend::iso_ms("2026-10-01T16:30:00Z").unwrap());
        assert_eq!(h.week(today), [0, 0, 0, 0, 35, 60, 0]);
        assert_eq!(h.streak(today), 2, "今天還沒讀不算斷");
        assert_eq!(h.streak(today + 2), 0);
        assert_eq!(
            [0, 20, 18 * 60, 3 * 3600 + 12 * 60].map(duration),
            ["0 分", "不到 1 分", "18 分", "3 小時 12 分"]
        );
    }

    #[test]
    fn 閱讀時間_三十秒送一次_換頁先送舊的_沒在看不算() {
        let mut t = Timer::default();
        for _ in 0..5 {
            assert_eq!(t.step("a", 5, true), None);
        }
        assert_eq!(t.step("a", 5, true), Some(("a".into(), 30)));
        assert_eq!(t.step("a", 5, false), None);
        t.step("a", 5, true);
        assert_eq!(t.step("b", 5, true), Some(("a".into(), 5)));
        assert_eq!(t.leave(), Some(("b".into(), 5)));
        assert_eq!((t.leave(), t.step("c", 5, false)), (None, None));
    }

    #[test]
    fn 讀到哪個標題_和段落的錨點() {
        let tops = [("a", -50.), ("", 10.), ("b", 100.), ("c", 101.)];
        assert_eq!(pick_anchor(tops.into_iter()), Some("b"));
        assert_eq!(pick_anchor([("a", 300.)].into_iter()), None);
        let sec = crate::wiki::sections("前言\n\n## 甲 [x](<wiki:a>)\n\n內文\n\n### 乙\n");
        let h = |level, text: &str, anchor: &str| Heading {
            level,
            text: text.into(),
            anchor: anchor.into(),
        };
        let some = |s: &str| Some(s.to_string());
        let all = [h(2, "甲 [[a|x]]", "甲-ax"), h(3, "乙", "乙")];
        assert_eq!(anchors(&sec, &all), [None, some("甲-ax"), some("乙")]);
        // 數目不一樣：用字找，找不到的空著
        let more = [h(1, "多的", "多的"), h(2, "甲", "甲"), h(3, "乙", "乙")];
        assert_eq!(anchors(&sec, &more), [None, None, some("乙")]);
    }

    #[test]
    fn 原句連結_程式碼不動_畫面上第一個() {
        let a = |q: &str| format!(r#"<a class="src-anchor" data-q="{q}">↗</a>"#);
        let md = format!(
            "一{}\n\n```\n{}\n```\n{}",
            a("A &amp; “B”) >"),
            a("x"),
            a("")
        );
        let out = quote_links(&md);
        assert!(
            out.contains("<a class=\"src-anchor\" data-q=\"x\">"),
            "{out}"
        );
        assert_eq!(out.matches("[↗](<nook-quote:").count(), 1, "{out}");
        let q = quotes(&out);
        assert_eq!(q[0].1.text, "A & “B”) >");
        assert_eq!(q[0].1.book, None);
        // 畫面的前處理過了還在，標題、目錄照舊
        let (md, ..) = crate::wiki::prepare(&out, &HashMap::new(), &HashMap::new());
        assert!(
            md.contains(QUOTE_URL) && !md.contains("data-q=\"\""),
            "{md}"
        );

        let sec = |md: String| Section {
            level: 2,
            title: String::new(),
            md,
        };
        let l = |q: &str| quote_links(&a(q));
        let s = [
            sec(format!("{}{}{}", l("1"), "字".repeat(90), l("2"))),
            sec("沒有".into()),
            sec(l("3")),
        ];
        let at = |t, b| quote_in_view(&s, t, b).map(|q| q.text);
        assert_eq!(at((0, 0.), (1, 1.)).as_deref(), Some("1"));
        assert_eq!(at((0, 0.3), (1, 1.)).as_deref(), Some("2"));
        assert_eq!(
            at((1, 0.), (1, 1.)).as_deref(),
            Some("2"),
            "畫面上沒有用上面的"
        );
        assert_eq!(at((1, 0.), (2, 1.)).as_deref(), Some("3"));
        assert_eq!(quote_in_view(&s[1..2], (0, 0.), (0, 1.)), None);
    }

    #[test]
    fn 原句寫明別本書_帶著書號() {
        let a = |book: &str| {
            quote_links(&format!(
                r#"一 <a class="src-anchor" data-q="12:30 開始"{book}>↗</a>"#
            ))
        };
        let q = |md: String| quotes(&md).remove(0).1;
        let want = |book: Option<&str>| Quote {
            text: "12:30 開始".into(),
            book: book.map(Into::into),
        };
        assert_eq!(q(a(r#" data-book="3403""#)), want(Some("3403")));
        // 沒寫：這頁所屬的書；原句裡的「12:」不會看成書號
        assert_eq!(q(a("")), want(None));
        // 不像書號的不理
        for bad in ["", "3403x", "1234567890", "../1"] {
            assert_eq!(q(a(&format!(r#" data-book="{bad}""#))), want(None), "{bad}");
        }

        let h: History = serde_json::from_value(serde_json::json!({ "books": [
            {"book": "a", "title": "影音", "source": {"kind": "video", "id": "7"}},
            {"book": "b", "title": "乙", "source": {"kind": "book", "id": "7", "file_type": "pdf"}},
        ]}))
        .unwrap();
        let (s, title) = h.source_of("7").unwrap();
        assert_eq!((s.kind.as_str(), title), ("book", "乙"), "影音同號不算");
        assert_eq!(h.source_of("8"), None);
    }

    #[test]
    fn 章名對到原書的頁或_epub_的檔() {
        let t = |title: &str, page| TocEntry {
            title: title.into(),
            page: Some(page),
            href: None,
        };
        let toc = [
            t("第壹篇 交易篇", 5),
            t("第二章 進場的時機", 20),
            t("Chapter 1 Investment versus Speculation", 30),
            t("12. Later", 90),
        ];
        let at = |h: &str| chapter_at(h, &toc, Some("pdf"));
        let p = |n| Some(Chapter::Page(n));
        assert_eq!(at("第二章・進場的時機"), p(20));
        assert_eq!(at("第壹篇 交易篇・第二章 進場的時機（p.12–24）"), p(20));
        assert_eq!(at("Ch1：投資 vs 投機"), p(30));
        assert_eq!(at("12 別的"), p(90));
        assert_eq!(at("Ch2：沒有這章"), None);
        assert_eq!(at("掃描檔 p. 25"), p(25));
        // EPUB：同樣比對，回 href；沒 href 的、p.N 都不算
        assert_eq!(chapter_at("第二章 進場的時機", &toc, Some("epub")), None);
        let e = |title: &str, href: &str| TocEntry {
            title: title.into(),
            page: None,
            href: Some(href.into()),
        };
        let epub = [
            e("Chapter 1 Investment", "Text/ch01.xhtml"),
            e("第二章 進場的時機", "ch02.xhtml#s1"),
            e("空的", " "),
        ];
        let h = |s: &str| Some(Chapter::Href(s.into()));
        assert_eq!(
            chapter_at("Ch1：投資", &epub, Some("EPUB")),
            h("Text/ch01.xhtml")
        );
        assert_eq!(
            chapter_at("第二章・進場的時機", &epub, Some("epub")),
            h("ch02.xhtml#s1")
        );
        assert_eq!(chapter_at("空的", &epub, Some("epub")), None);
        assert_eq!(chapter_at("掃描檔 p. 25", &epub, Some("epub")), None);
        assert_eq!(chapter_at("第二章 進場的時機", &epub, Some("mobi")), None);
        assert_eq!(norm_title("Chapter 03: A"), norm_title("3. A"));
    }

    #[test]
    fn 複習卡_欄位是空的也吃得下_評分和復原() {
        let mut d: Deck = serde_json::from_value(serde_json::json!({ "pool": 9, "reviewed_total": 1, "cards": [
            {"key": "x#1", "book": "b", "book_title": "X", "heading": "第一章", "claims": ["甲"], "page": "x", "is_new": true},
            {"key": "en:v#habit", "kind": "word", "heading": "habit", "claims": [], "page": "y", "is_new": false, "audio": null},
            {"key": "hl:3", "kind": "highlight", "claims": ["原句"], "page": "", "note": null, "color": "green",
             "source": {"kind": "book", "id": "7", "name": null, "file_type": "epub"},
             "at": {"location": "epubcfi(/6/4)", "find": "原句"}},
            {"沒有": "key"}]})).unwrap();
        assert_eq!(d.cards.len(), 3);
        assert_eq!(d.cards[1].sound().as_deref(), Some("say:habit"));
        assert!(!d.cards[1].can_retire() && d.cards[2].can_retire());
        assert_eq!(d.cards[2].at.as_ref().unwrap().page, None);
        let first = d.grade(Grade::Again).unwrap();
        assert!(first.is_new && !d.cards[2].is_new);
        assert_eq!(d.cards[2].key, "x#1");
        d.grade(Grade::Good);
        let hl = d.grade(Grade::Retire).unwrap();
        assert_eq!(d.cards.len(), 1);
        d.restore(hl);
        assert_eq!(d.cards[0].key, "hl:3");
        assert!(Deck::default().grade(Grade::Good).is_none());
    }

    #[test]
    fn 停在哪一節_名字同後端切的() {
        let md = "前言\n\n## 刷新\n\n### 為什麼\n漏電。\n\n#### 溫度\n越熱越快。\n\n### 多久一次\n64 ms。\n\n\
                  ## 時序\n說明。\n\n# 附錄\n文。\n\n### 表\n一。\n\n## 最後\n";
        let secs = crate::wiki::sections(md);
        let at = |i| place(&secs, i);
        let names: Vec<_> = (0..secs.len()).map(|i| at(i).unwrap()).collect();
        assert_eq!(
            names,
            [
                "（開頭）",
                "刷新 › 為什麼", // 「## 刷新」只有標題：後端併進下一節
                "刷新 › 為什麼",
                "刷新 › 為什麼", // 四級標題不自成一節
                "刷新 › 多久一次",
                "時序",
                "附錄",
                "表",   // 一級標題底下的三級不帶前面的二級
                "最後", // 最後剩下的光標題自成一節
            ]
        );
        assert_eq!(at(99).as_deref(), Some("最後"));
        assert_eq!(place(&crate::wiki::sections(""), 0), None);
        assert_eq!(place(&[], 0), None);
        // 開頭就是四級標題：後端也算開頭
        let secs = crate::wiki::sections("#### 小\n字\n");
        assert_eq!(place(&secs, 0).as_deref(), Some("（開頭）"));
    }

    /// 開 Wiki：問「上次讀到哪」的同時就先拿這台記得的那頁，猜對只等一輪；別台讀到別頁照後端的；
    /// 問不到用這台記得的；登入過期照樣往外報
    #[test]
    fn 開_wiki_先拿記得的那頁() {
        use crate::api::Token;
        use std::io::{Read as _, Write as _};
        use std::sync::mpsc::{channel, Receiver};
        use std::time::Duration;
        // 每輪換一種回法：讀到哪回什麼；`hold`：等到有人來拿頁才回讀到哪（一起拿的才過得了）
        fn site(progress: &'static str, hold: bool) -> (String, Receiver<String>) {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", l.local_addr().unwrap());
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let (go, wait) = channel::<()>();
                let wait = Arc::new(std::sync::Mutex::new(wait));
                for s in l.incoming() {
                    let (mut s, tx, go, wait) = (s.unwrap(), tx.clone(), go.clone(), wait.clone());
                    std::thread::spawn(move || {
                        let (mut head, mut b) = (String::new(), [0u8; 4096]);
                        // 存的那次讀到內文（一個 JSON）收完，沒讀完就關對方會當成斷線
                        while !head.contains("\r\n\r\n")
                            || head.starts_with("PUT") && !head.contains('}')
                        {
                            let n = s.read(&mut b).unwrap();
                            head.push_str(&String::from_utf8_lossy(&b[..n]));
                        }
                        let path = head.split(' ').nth(1).unwrap_or("").to_owned();
                        let body = match path.strip_prefix("/knowledge/wiki/").unwrap_or("") {
                            "progress" if head.starts_with("PUT") => "{}".into(),
                            "progress" => {
                                if hold {
                                    let w = wait.lock().unwrap();
                                    w.recv_timeout(Duration::from_secs(10))
                                        .expect("頁沒有一起拿");
                                }
                                progress.to_owned()
                            }
                            p => {
                                let _ = go.send(());
                                let p = p.strip_prefix("page/").unwrap_or(p);
                                format!(r#"{{"slug":"{p}","title":"{p}","markdown":"字"}}"#)
                            }
                        };
                        let _ = tx.send(path);
                        let head = match body.as_str() {
                            "401" => "401 X",
                            "500" => "500 X",
                            _ => "200 OK",
                        };
                        let n = body.len();
                        let _ = write!(s, "HTTP/1.1 {head}\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n{body}");
                    });
                }
            });
            (base, rx)
        }
        let d = std::env::temp_dir().join(format!("nook-wiki-start-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let books = crate::cache::BookCache::open(&d).unwrap();
        let client = |base: &str| {
            let c = Client::new(base, Some(Token("k".into()))).unwrap();
            Arc::new(c.keep_in(books.kept()))
        };
        let at = |p: &str| Position {
            path: p.into(),
            anchor: Some("s".into()),
        };
        // 記得的跟後端一樣：頁和「讀到哪」同時在拿，頁只拿一次
        let (base, seen) = site(r#"{"path":"fin/a","anchor":"s"}"#, true);
        let a = client(&base);
        a.save_wiki_progress(&at("fin/a")).unwrap();
        let (pos, page) = a.wiki_start().unwrap();
        assert_eq!(
            (pos, page.unwrap().slug),
            (Some(at("fin/a")), "fin/a".into())
        );
        let seen: Vec<_> = seen.try_iter().collect();
        assert_eq!(
            seen.iter().filter(|p| p.ends_with("fin/a")).count(),
            1,
            "{seen:?}"
        );
        // 別台讀到 fin/b：照後端的
        let (base, _seen) = site(r#"{"path":"fin/b","anchor":"s"}"#, false);
        let a = client(&base);
        a.save_wiki_progress(&at("fin/a")).unwrap();
        let (pos, page) = a.wiki_start().unwrap();
        assert_eq!(
            (pos, page.unwrap().slug),
            (Some(at("fin/b")), "fin/b".into())
        );
        // 後端壞掉：用這台記得的
        let (base, _seen) = site("500", false);
        let a = client(&base);
        a.save_wiki_progress(&at("fin/a")).unwrap();
        let (pos, page) = a.wiki_start().unwrap();
        assert_eq!(
            (pos, page.unwrap().slug),
            (Some(at("fin/a")), "fin/a".into())
        );
        let (base, _seen) = site("401", false);
        let got = client(&base).wiki_start();
        assert!(matches!(got, Err(ApiError::Unauthorized)));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
