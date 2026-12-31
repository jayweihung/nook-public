//! Wiki（第 4 步）：看一頁、搜尋、書目，桌面和 Android 共用。
//! 網頁 /engine/wiki 是 iframe 開 Quartz 的靜態站（`/wiki/…`），App 不嵌網頁，
//! 改打後端的 /knowledge/wiki：page／search（#5876，#5901 加 targets、slug、snippet）和網頁也在用的 /history，拿 markdown 自己畫。
//! #5901 起 Nook 金鑰也讀得到 /wiki/…（Quartz 建好的站）：左欄的探索樹讀 `/knowledge/wiki/tree`（[`Client::wiki_index`]，#5911：
//! 網頁 Explorer 那份 contentIndex 的精簡版，不帶全文）。
//! 頁裡的站內圖（`![說明](相對路徑)`）用 [`images`] 找出來、[`Client::wiki_image`] 帶金鑰拿；外站的圖不拿。
//! [`prepare`] 把 `[[連結]]` 換成 `wiki:` 連結、拿掉 App 畫不了的內嵌 HTML，畫的那邊不執行任何 HTML。

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufReader, Read};

use crate::api::{check, copy_limited, lenient, lenient_one, ApiError, Client, Result};
use crate::look::{mix, readable, Tokens};
use crate::math::{Math, Maths};
use crate::wiki_read::{or_none, Prereq, Source};

/// 一頁（GET /knowledge/wiki/page/{slug}）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Page {
    pub slug: String,
    pub title: String,
    /// 原文（frontmatter 已拿掉），先過 [`prepare`] 再畫
    pub markdown: String,
    /// 原稿的 frontmatter（tags、日期這些，[`Page::tags`]、[`Page::date`]）
    #[serde(default)]
    pub frontmatter: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub headings: Vec<Heading>,
    #[serde(default)]
    pub links: Vec<String>,
    #[serde(default)]
    pub backlinks: Vec<String>,
    /// `[[目標]]` → 解好的 slug（null 是找不到這頁）；後端解，App 不猜
    #[serde(default)]
    pub targets: HashMap<String, Option<String>>,
    /// links、backlinks 裡各頁的標題（#5904 起）
    #[serde(default)]
    pub titles: HashMap<String, String>,
    /// 頁裡音檔的 src → 解好的網址（null 是解不出、站外；#5906 起）
    #[serde(default)]
    pub audio: HashMap<String, Option<String>>,
    /// 網頁標題下那行的日期（ISO）、閱讀分鐘，後端讀 Quartz 產的 HTML（#5911 起）；資料夾頁、還沒 build 的是 null
    #[serde(default)]
    pub modified: Option<String>,
    #[serde(default)]
    pub minutes: Option<u32>,
    /// 最近一次驗收；沒驗收過、舊後端是 None
    #[serde(default, deserialize_with = "lenient_one")]
    pub depth: Option<Depth>,
    /// 晶片頁有哪幾課在動手做這頁講的（#1452）；沒有、舊後端是空的
    #[serde(default, deserialize_with = "lenient")]
    pub tries: Vec<Try>,
}

/// 這頁的哪一節有課可以動手：範例的代號、標題
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Try {
    pub example: String,
    pub title: String,
    /// 沒寫、對不到的放最上面
    pub anchor: Option<String>,
}

const TRY_URL: &str = "try:";

/// `try:` 連結的範例代號；不是、代號不對就 None
pub fn try_id(url: &str) -> Option<&str> {
    url.strip_prefix(TRY_URL)
        .filter(|id| crate::links::safe_id(id).is_ok())
}

/// 在 `tries` 說的那幾節標題底下加一行「動手試：…」連結；`md` 是 [`prepare`] 過的
pub fn with_tries(md: &str, headings: &[Heading], tries: &[Try]) -> String {
    if tries.is_empty() {
        return md.to_owned();
    }
    let secs = sections(md);
    let anchors = crate::wiki_read::anchors(&secs, headings);
    let at = |t: &Try| {
        let hit = |a: &Option<String>| a.is_some() && *a == t.anchor;
        anchors.iter().position(hit).unwrap_or(0)
    };
    let mut out = String::with_capacity(md.len());
    for (k, s) in secs.iter().enumerate() {
        // 有標題的放標題底下，開頭那段沒標題的放最前面
        let (head, body) = match s.level {
            0 => ("", s.md.as_str()),
            _ => s.md.split_at(s.md.find('\n').map_or(s.md.len(), |i| i + 1)),
        };
        out.push_str(head);
        for t in tries.iter().filter(|t| at(t) == k) {
            let url = format!("{TRY_URL}{}", t.example);
            if try_id(&url).is_none() {
                continue;
            }
            let name: String = (t.title.chars())
                .filter(|c| !c.is_control() && !"[]<>\\`*_$|".contains(*c))
                .collect();
            out.push_str(&format!("\n[動手試：{}](<{url}>)\n\n", name.trim()));
        }
        out.push_str(body);
    }
    out
}

/// 一頁寫得夠不夠深（#827）：另一位編纂只看這頁答幾題，答不出的派單補寫。涵蓋表的單元也帶（沒有 missed）
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Depth {
    pub asked: u32,
    pub correct: u32,
    /// ok、queued、writing、rewritten（補寫交了、還沒重考）、failed
    pub state: String,
    /// 答不出的題。別人寫的字，當純文字畫
    #[serde(deserialize_with = "lenient")]
    pub missed: Vec<String>,
}

impl Depth {
    /// 「驗收答對 8/10 題，補寫中」
    pub fn line(&self) -> Option<String> {
        if self.asked == 0 {
            return None;
        }
        let next = match self.state.as_str() {
            "queued" => "，等補寫",
            "writing" => "，補寫中",
            "rewritten" => "，補寫好了等重考",
            "failed" => "，補寫沒成功",
            _ => "",
        };
        let correct = self.correct.min(self.asked);
        Some(format!("驗收答對 {correct}/{} 題{next}", self.asked))
    }

    /// 展開答不出的題那顆鈕的字；都答得出來就沒有。補寫好的寫「上次」，免得以為現在還沒補
    pub fn missed_label(&self) -> Option<String> {
        let n = self.missed.len();
        let last = if self.state == "rewritten" {
            "上次"
        } else {
            ""
        };
        (n > 0).then(|| format!("{last}答不出的 {n} 題"))
    }
}

impl Page {
    /// 內文第一行就是頁名（`# 頁名`）時拿掉，連同目錄那一筆：頁名畫面自己會畫在最上面
    fn drop_title(&mut self) {
        let md = self.markdown.trim_start();
        let (first, rest) = md.split_once('\n').unwrap_or((md, ""));
        if first.strip_prefix("# ").map(str::trim) != Some(self.title.trim()) {
            return;
        }
        self.markdown = rest.trim_start_matches(['\r', '\n']).to_owned();
        if matches!(self.headings.first(), Some(h) if h.level == 1 && h.text.trim() == self.title.trim())
        {
            self.headings.remove(0);
        }
    }

    /// frontmatter 的 tags（`tag` 也收）：陣列或逗號分隔的字串（同 Quartz），去掉開頭的 #、重複的
    pub fn tags(&self) -> Vec<String> {
        let v = self
            .frontmatter
            .get("tags")
            .or_else(|| self.frontmatter.get("tag"));
        let raw: Vec<String> = match v {
            Some(serde_json::Value::Array(a)) => a
                .iter()
                .filter_map(|x| match x {
                    serde_json::Value::String(s) => Some(s.clone()),
                    serde_json::Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect(),
            Some(serde_json::Value::String(s)) => s.split(',').map(str::to_owned).collect(),
            _ => Vec::new(),
        };
        let mut out: Vec<String> = Vec::new();
        for t in raw {
            let t = t.trim().trim_start_matches('#').trim();
            if !t.is_empty() && !out.iter().any(|o| o == t) {
                out.push(t.to_owned());
            }
        }
        out
    }

    /// 誰核對過（#585）：runner 寫的 `check`（tool｜role）和 `verified_by`。沒有這兩個鍵的舊頁不標
    pub fn checked(&self) -> Option<String> {
        let key = |k: &str| self.frontmatter.get(k)?.as_str();
        crate::items::checked(key("check")?, key("verified_by"))
    }

    /// 頁的日期（只取 YYYY-MM-DD）：後端給了網頁那行的 `modified` 就用它（跟網頁一樣，含 git 修改時間）；
    /// 沒有才照 Quartz created-modified-date 外掛猜：frontmatter 的 modified、lastmod、updated、last-modified，再 date、created、ingested_at
    pub fn date(&self) -> Option<String> {
        let ymd = |s: &str| {
            let d = s.trim().get(..10)?;
            let b = d.as_bytes();
            (b.iter().enumerate().all(|(i, c)| {
                if i == 4 || i == 7 {
                    *c == b'-'
                } else {
                    c.is_ascii_digit()
                }
            }))
            .then(|| d.to_owned())
        };
        if let Some(d) = self.modified.as_deref().and_then(ymd) {
            return Some(d);
        }
        [
            "modified",
            "lastmod",
            "updated",
            "last-modified",
            "date",
            "created",
            "ingested_at",
        ]
        .iter()
        .find_map(|k| ymd(self.frontmatter.get(*k)?.as_str()?))
    }
}

/// 閱讀時間（分鐘）：照網頁 Quartz 的 content-meta，用 reading-time 套件的算法、每分鐘 200 字、無條件進位。
/// 中日韓一個字算一個字（後面的標點、空白跳過），其他用空白分開的算一個字。
/// 網頁算的是 contentIndex 的 content（純文字）；後端 /page、/tree 會給網頁算好的，這支只在沒給時用 markdown 原文估
pub fn reading_minutes(text: &str) -> u32 {
    let bound = |c: char| matches!(c, ' ' | '\n' | '\r' | '\t');
    let cjk = |c: char| matches!(c as u32, 0x3040..=0x309F | 0x4E00..=0x9FFF | 0xAC00..=0xD7A3 | 0x20000..=0x2EBE0);
    let punct = |c: char| matches!(c as u32, 0x21..=0x2F | 0x3A..=0x40 | 0x5B..=0x60 | 0x7B..=0x7E | 0x3000..=0x303F | 0xFF00..=0xFFEF);
    let cs: Vec<char> = text.trim_matches(bound).chars().collect();
    let (mut words, mut i) = (0u32, 0);
    while i < cs.len() {
        let (c, next) = (cs[i], cs.get(i + 1).copied().unwrap_or('\n'));
        if cjk(c) || (!bound(c) && (bound(next) || cjk(next))) {
            words += 1;
        }
        if cjk(c) {
            while cs.get(i + 1).is_some_and(|&n| punct(n) || bound(n)) {
                i += 1;
            }
        }
        i += 1;
    }
    words.div_ceil(200)
}

#[derive(Debug, Clone, Deserialize)]
pub struct Heading {
    pub level: u8,
    pub text: String,
    pub anchor: String,
}

/// 搜尋結果一筆
#[derive(Debug, Clone, Deserialize)]
pub struct Hit {
    /// 檔案路徑（`xxx.md`）
    pub path: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub snippet: Option<String>,
}

impl Hit {
    /// 要開的那頁：後端給了 slug 用 slug，沒給用檔案路徑去掉 .md（/page 也收檔案路徑）
    pub fn target(&self) -> &str {
        self.slug
            .as_deref()
            .unwrap_or_else(|| self.path.strip_suffix(".md").unwrap_or(&self.path))
    }

    pub fn label(&self) -> &str {
        self.title.as_deref().unwrap_or_else(|| self.target())
    }

    /// 在哪個分類、哪本書底下（「健康 › 聰明睡眠」）；最上層的頁沒有。樹還沒拿到就用路徑上的字
    pub fn place(&self, pages: Option<&BTreeMap<String, Entry>>) -> Option<String> {
        let names: Vec<String> = ancestors(norm_slug(self.target()))
            .into_iter()
            .map(|a| {
                pages
                    .and_then(|ps| ps.get(&a))
                    .map(|e| e.title.trim())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| a.rsplit('/').next().unwrap_or(&a))
                    .to_owned()
            })
            .collect();
        (!names.is_empty()).then(|| names.join(" › "))
    }

    /// 摘要拿掉數學式和 markdown 的記號：標題的 `##`、引用的 `>`（兩邊有英數的是比大小，留著）、連結和粗體
    pub fn excerpt(&self) -> Option<String> {
        let s = crate::math::brief(self.snippet.as_deref()?);
        let words: Vec<&str> = s.split_whitespace().collect();
        let ascii = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '$');
        let kept: Vec<&str> = (words.iter().enumerate())
            .filter(|&(i, w)| {
                let quote = *w == ">"
                    && !ascii(i.checked_sub(1).and_then(|p| words[p].chars().last()))
                    && !ascii(words.get(i + 1).and_then(|n| n.chars().next()));
                !quote && !(w.len() <= 6 && w.bytes().all(|b| b == b'#'))
            })
            .map(|(_, w)| *w)
            .collect();
        Some(plain(&kept.join(" "))).filter(|s| !s.is_empty())
    }
}

#[derive(Deserialize)]
struct Hits {
    results: Vec<Hit>,
}

/// 書目的一本（/history 的 books；pages 是建議的閱讀順序）
#[derive(Debug, Clone, Deserialize)]
pub struct Book {
    pub book: String,
    pub title: String,
    #[serde(default)]
    pub pages: Vec<String>,
    #[serde(default)]
    pub titles: HashMap<String, String>,
    /// 程度：入門、基礎、中階、進階
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub prereqs: Vec<Prereq>,
    /// 原書、原音檔；書庫已經刪掉的是 None
    #[serde(default, deserialize_with = "or_none")]
    pub source: Option<Source>,
}

/// 百分比編碼（英數和 `-._~` 以外都編）
pub(crate) fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// slug 放進路徑：一段一段百分比編碼，擋空段、`.`、`..`；空的（首頁）是 index
pub(crate) fn slug_path(slug: &str) -> Result<String> {
    let slug = slug.trim_matches('/');
    if slug.is_empty() {
        return Ok("index".into());
    }
    slug.split('/')
        .map(|s| {
            if s.is_empty() || s == "." || s == ".." {
                return Err(ApiError::Parse(format!("wiki 頁名不對：{slug:?}")));
            }
            Ok(pct(s))
        })
        .collect::<Result<Vec<_>>>()
        .map(|v| v.join("/"))
}

/// 一頁打不開時寫給使用者看的那句。404 是那一頁不在（沒寫、改名）：再試也一樣，不寫「打不開」（畫面就不放「再試一次」）
pub fn page_note(e: &ApiError) -> String {
    match e {
        ApiError::Http(404) | ApiError::Refused(404, _) => "這一頁還沒有人寫，或是改了名字".into(),
        e => format!("打不開這頁：{e}"),
    }
}

impl Client {
    /// 一頁；slug 空的是首頁（[`crate::wiki_home`] 組的，不拿後端那份整站索引）
    pub fn wiki_page(&self, slug: &str) -> Result<Page> {
        if norm_slug(slug).is_empty() {
            return self.wiki_home();
        }
        let mut p: Page =
            self.get_json(&format!("/knowledge/wiki/page/{}", slug_path(slug)?), &[])?;
        p.drop_title();
        Ok(p)
    }

    pub fn wiki_search(&self, q: &str) -> Result<Vec<Hit>> {
        let q: String = q.trim().chars().take(200).collect();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let h: Hits = self.get_json(
            "/knowledge/wiki/search",
            &[("q", q), ("limit", "20".into())],
        )?;
        Ok(h.results)
    }

    /// 書目（同網頁 WikiReading 的書架）
    pub fn wiki_books(&self) -> Result<Vec<Book>> {
        Ok(self.wiki_history()?.books)
    }
}

/// 連結先看一眼的小卡：那頁的名字、讀幾分鐘、開頭那一段
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Peek {
    pub title: String,
    pub minutes: u32,
    pub text: String,
}

impl Peek {
    pub fn new(p: &Page) -> Self {
        Self {
            title: p.title.clone(),
            minutes: p.minutes.unwrap_or_else(|| reading_minutes(&p.markdown)),
            text: opening(&p.markdown, &p.targets),
        }
    }

    /// 頁名下面那行，寫法同頁首
    pub fn meta(&self) -> Option<String> {
        (self.minutes > 0).then(|| format!("閱讀時間約 {} 分鐘", self.minutes))
    }
}

/// 小卡最多幾個字
const PEEK: usize = 160;
/// 只看原稿開頭這麼多 byte：書摘一頁可以到 2.5 MB
const PEEK_SRC: usize = 16 * 1024;

/// 一頁開頭那段的純文字：到第一個小標題為止，圖、表格、程式碼、K 線圖都跳過；太長收成「…」。
/// 開頭就是小標題的，用第一個有字的那段；頁首的引用多半是「適用對象」這類提醒，只有引用時才用它
pub fn opening(md: &str, targets: &HashMap<String, Option<String>>) -> String {
    let mut end = md.len().min(PEEK_SRC);
    while !md.is_char_boundary(end) {
        end -= 1;
    }
    // 程式碼區塊先拿掉，prepare 就不會去畫 mermaid
    let text: String = split_fences(&md[..end]).into_iter().step_by(2).collect();
    let (text, ..) = prepare(&text, targets, &HashMap::new());
    let text = crate::wiki_read::explain_text(&text);
    let body = first_words(&text, false);
    if body.is_empty() {
        first_words(&text, true)
    } else {
        body
    }
}

fn first_words(text: &str, quotes: bool) -> String {
    let mut out = String::new();
    for line in text.lines() {
        if !quotes && line.trim_start().starts_with('>') {
            continue;
        }
        let l = line.trim_start_matches(['>', ' ', '\t']);
        if heading(l).is_some() {
            if !out.is_empty() {
                break;
            }
            continue;
        }
        let l = l
            .strip_prefix("- ")
            .or_else(|| l.strip_prefix("* "))
            .unwrap_or(l);
        if l.starts_with(['|', '<']) || l.starts_with("[!") || l.starts_with("---") {
            continue;
        }
        let l = plain(&no_images(l));
        let l = l.trim();
        // 英文斷行補一格，中文直接接
        let gap = |c: Option<char>| c.is_some_and(|c| c.is_ascii());
        if gap(out.chars().last()) && gap(l.chars().next()) {
            out.push(' ');
        }
        out.push_str(l);
        if out.chars().count() > PEEK {
            let mut cut: String = out.chars().take(PEEK).collect();
            cut.push('…');
            return cut;
        }
    }
    out
}

/// 拿掉一行裡的 `![說明](網址)`
fn no_images(l: &str) -> String {
    let (mut out, mut rest) = (String::new(), l);
    while let Some(i) = rest.find("![") {
        let end = (rest[i..].find("](")).and_then(|j| rest[i + j..].find(')').map(|k| i + j + k));
        let Some(end) = end else { break };
        out.push_str(&rest[..i]);
        rest = &rest[end + 1..];
    }
    out + rest
}

/// 左欄探索樹（#5911）：每頁 slug、標題、tags、閱讀分鐘、日期、原稿路徑；後端給 ETag
const INDEX_PATH: &str = "/knowledge/wiki/tree";
/// 最多收多大：2026-12 實測約 1MB（4510 頁），抓 16 倍
const MAX_INDEX: u64 = 16 * 1024 * 1024;

/// 樹的一頁：探索樹、麵包屑、Properties、站內圖的資料夾要的
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// 原稿路徑（保留大小寫，`AI-軟體/AI工程/index.md`）
    #[serde(default)]
    pub file: String,
    /// 閱讀時間（分鐘，網頁那行的；沒 build 出 HTML 的是 0）
    #[serde(default)]
    pub minutes: u32,
    /// 最近改的那天（YYYY-MM-DD，網頁那行的）
    #[serde(default)]
    pub day: Option<String>,
}

/// 網路上 /tree 的一筆（只取要的欄位，其他 serde 直接略過；null 當沒給）
#[derive(Deserialize)]
struct RawEntry {
    slug: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    minutes: Option<u32>,
    #[serde(default)]
    modified: Option<String>,
}

#[derive(Deserialize)]
struct RawTree {
    pages: Vec<RawEntry>,
}

/// 整站的頁（[`Client::wiki_index`]）；也是存在本機的格式
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Index {
    /// 下次帶 If-None-Match，沒變後端回 304 就用存的
    #[serde(default)]
    pub etag: Option<String>,
    /// slug（`a/b/index` 收成 `a/b`，首頁是空字串，同後端 norm_wiki_slug）→ 那頁
    pub pages: BTreeMap<String, Entry>,
}

/// `a/b/`、`a/b/index` 都是 `a/b`，`index` 是首頁（空字串）；同後端 norm_wiki_slug
pub fn norm_slug(s: &str) -> &str {
    let s = s.trim_matches('/');
    if s == "index" {
        return "";
    }
    s.strip_suffix("/index").unwrap_or(s)
}

/// 讀到超過上限就報錯（serde 從串流直接解，整份不先讀進記憶體）
struct Capped<R> {
    r: R,
    left: u64,
    over: bool,
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.left == 0 {
            // 上限剛好讀完：再讀得到東西就是超過
            let n = self.r.read(&mut [0u8; 1])?;
            self.over = n > 0;
            return if self.over {
                Err(std::io::Error::other("太大"))
            } else {
                Ok(0)
            };
        }
        let want = buf
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let n = self.r.read(&mut buf[..want])?;
        self.left -= n as u64;
        Ok(n)
    }
}

/// /knowledge/wiki/tree（串流）→ 各頁；超過 `max` byte 回 [`ApiError::TooLarge`]
pub fn parse_index(r: impl Read, max: u64) -> Result<BTreeMap<String, Entry>> {
    let mut c = Capped {
        r,
        left: max,
        over: false,
    };
    let raw: std::result::Result<RawTree, _> = serde_json::from_reader(BufReader::new(&mut c));
    if c.over {
        return Err(ApiError::TooLarge(max));
    }
    let raw = raw?;
    Ok(raw
        .pages
        .into_iter()
        .map(|e| {
            let entry = Entry {
                title: e.title.unwrap_or_default(),
                tags: e.tags.unwrap_or_default(),
                file: e.file.unwrap_or_default(),
                minutes: e.minutes.unwrap_or_default(),
                day: (e.modified.as_deref()).and_then(|m| m.get(..10).map(str::to_owned)),
            };
            (norm_slug(&e.slug).to_owned(), entry)
        })
        .collect())
}

impl Client {
    /// 整站的頁（/knowledge/wiki/tree）。存著上次的就帶 ETag 問，沒變（304）用存的；[`Client::last`] 的只讀存的、不連網。背景執行緒叫
    pub fn wiki_index(&self) -> Result<Index> {
        let slot = self.slot(INDEX_PATH, &[])?;
        let old: Option<Index> = (slot.as_ref())
            .and_then(|(name, kept, _)| kept.get(name))
            .and_then(|b| serde_json::from_slice(&b).ok());
        if self.only_kept() {
            return old.ok_or(ApiError::Network("沒有上次的內容".into()));
        }
        let auth = self.bearer()?;
        let resp = crate::api::again(|| {
            let mut req = self
                .agent()
                .get(self.url(INDEX_PATH))
                .header("Authorization", &auth);
            // 舊版存的沒有日期：不帶 ETag，整份重拿一次
            let dated = |i: &&Index| i.pages.values().any(|e| e.day.is_some());
            if let Some(tag) = (old.as_ref().filter(dated)).and_then(|i| i.etag.as_deref()) {
                req = req.header("If-None-Match", tag);
            }
            req.call()
        })?;
        if resp.status().as_u16() == 304 {
            if let Some(i) = old {
                return Ok(i);
            }
        }
        let mut resp = check(resp)?;
        if resp.body().content_length().is_some_and(|n| n > MAX_INDEX) {
            return Err(ApiError::TooLarge(MAX_INDEX));
        }
        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let pages = parse_index(resp.body_mut().as_reader(), MAX_INDEX)?;
        let got = Index { etag, pages };
        if let (Some((name, kept, round)), Ok(b)) = (&slot, serde_json::to_vec(&got)) {
            kept.put(name, *round, &b);
        }
        Ok(got)
    }
}

/// 一頁最多拿幾張站內圖、一張最多幾個 byte（交易室覆盤的 K 線圖 PNG 幾十 KB）
pub const MAX_IMGS: usize = 20;
const MAX_IMG: u64 = 10 * 1024 * 1024;

impl Client {
    /// 頁裡的站內圖（[`images`] 解好的 `/wiki/…` 路徑）；一段一段重新編碼，超過上限回 [`ApiError::TooLarge`]。背景執行緒叫
    pub fn wiki_image(&self, path: &str) -> Result<Vec<u8>> {
        let rest = path
            .strip_prefix("/wiki/")
            .filter(|r| !r.is_empty())
            .ok_or_else(|| ApiError::Parse(format!("不是站內的圖：{path:?}")))?;
        let resp = self.get(&format!("/wiki/{}", slug_path(rest)?), &[])?;
        let mut out = Vec::new();
        copy_limited(resp, &mut out, MAX_IMG)?;
        Ok(out)
    }
}

/// 站內圖拿不到時畫在原位的那塊：不寫的話，標題下面一片空白，看不出這裡有圖。
/// 剛放進 Wiki 的圖要等網站重建才拿得到。灰字在淺底、深底都看得到
pub const NO_IMAGE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="480" height="76" viewBox="0 0 480 76"><rect x="1" y="1" width="478" height="74" rx="10" fill="none" stroke="#7d7871" stroke-opacity=".45"/><g fill="#7d7871" font-family="sans-serif" text-anchor="middle"><text x="240" y="33" font-size="16">這張圖還拿不到</text><text x="240" y="57" font-size="13">剛放進 Wiki 的要等網站更新，晚點再打開這頁</text></g></svg>"##;

/// markdown（[`prepare`] 之前或之後都可以）裡的站內圖 `![說明](路徑)` → （網址原字, `/wiki/…`），照出現順序、不重複，最多 [`MAX_IMGS`] 張。
/// `dir` 是這頁原稿的資料夾（/tree 的 file 去掉檔名，保留大小寫：Quartz 輸出的圖照原稿路徑放）。
/// 外站（有 `:`）、`/` 開頭、跳出 wiki 根目錄、帶 `?` `#`、不是 png／jpg／jpeg／gif／webp 的不收；程式碼區塊裡的不算
pub fn images(md: &str, dir: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for part in split_fences(md).into_iter().step_by(2) {
        for (_, url) in image_urls(part) {
            if out.len() < MAX_IMGS && !out.iter().any(|(u, _)| u == url) {
                if let Some(p) = site_image(url, dir) {
                    out.push((url.to_owned(), p));
                }
            }
        }
    }
    out
}

/// [`images`] 收的圖，網址換成 `nook-img:N`（N 是在 `list` 的第幾張）：Android 轉 HTML 用
pub fn mark_images(md: &str, list: &[(String, String)]) -> String {
    let mut out = String::with_capacity(md.len());
    for (i, part) in split_fences(md).into_iter().enumerate() {
        let mut done = 0;
        for (at, url) in image_urls(if i % 2 == 0 { part } else { "" }) {
            if let Some(n) = list.iter().position(|(u, _)| u == url) {
                out.push_str(&part[done..at]);
                out.push_str(&format!("{IMG_URL}{n}"));
                done = at + url.len();
            }
        }
        out.push_str(&part[done..]);
    }
    out
}

/// [`mark_images`] 換成的網址開頭
pub const IMG_URL: &str = "nook-img:";

/// 一段 markdown（沒有程式碼區塊）裡每個 `![說明](網址)` 的網址和它在哪個 byte
fn image_urls(part: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(at) = part[pos..].find("![") {
        pos += at + 2;
        let Some(mid) = part[pos..].find("](") else {
            break;
        };
        // 說明裡不換行（不然是別的東西剛好有 ![）
        if part[pos..pos + mid].contains('\n') {
            continue;
        }
        let at = pos + mid + 2;
        let after = &part[at..];
        let got = match after.strip_prefix('<') {
            Some(a) => a.find('>').map(|j| (at + 1, &a[..j])),
            None => after.find([')', ' ', '\n']).map(|j| (at, &after[..j])),
        };
        if let Some((at, url)) = got {
            // 下一張從網址後面找：網址裡又有 ![ 時才不會疊在一起（mark_images 照位置切字串）
            pos = at + url.len();
            out.push((at, url));
        }
    }
    out
}

/// 一張圖的網址 → `/wiki/…`（見 [`images`]）
fn site_image(url: &str, dir: &str) -> Option<String> {
    let raw = crate::audio::percent_decode(url)?;
    if raw.is_empty() || raw.contains([':', '?', '#', '\\', '<', '>', '\n']) || raw.starts_with('/')
    {
        return None;
    }
    let ext = raw.rsplit_once('.')?.1.to_ascii_lowercase();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
        return None;
    }
    let mut segs: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for s in raw.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                segs.pop()?;
            }
            s => segs.push(s),
        }
    }
    Some(format!("/wiki/{}", segs.join("/")))
}

/// 探索樹的一格：資料夾（有 children）或一頁
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// 頁的 slug；資料夾是那段路徑
    pub slug: String,
    /// 頁名；資料夾用它 index 頁的標題，沒有就用那段 slug（同網頁 Explorer）
    pub title: String,
    /// 有這頁能開（資料夾要有 index.md 才有，/page 才拿得到）
    pub page: bool,
    pub children: Vec<Node>,
}

impl Node {
    pub fn folder(&self) -> bool {
        !self.children.is_empty()
    }
}

/// slug 照 `/` 切成資料夾樹（首頁、tags/ 不放，同網頁 Explorer）。
/// 排法照網頁的 sortFn：資料夾在前，再照標題（數字照大小、不分大小寫）；`/覆盤/` 底下的頁新的在前
pub fn tree(pages: &BTreeMap<String, Entry>) -> Vec<Node> {
    #[derive(Default)]
    struct B {
        kids: BTreeMap<String, B>,
        page: bool,
    }
    fn build(prefix: &str, b: B, pages: &BTreeMap<String, Entry>) -> Vec<Node> {
        let mut v: Vec<Node> = b
            .kids
            .into_iter()
            .map(|(seg, k)| {
                let slug = if prefix.is_empty() {
                    seg.clone()
                } else {
                    format!("{prefix}/{seg}")
                };
                let title = pages
                    .get(&slug)
                    .map(|e| e.title.trim())
                    .filter(|t| !t.is_empty())
                    .map_or(seg, str::to_owned);
                let page = k.page;
                Node {
                    children: build(&slug, k, pages),
                    slug,
                    title,
                    page,
                }
            })
            .collect();
        v.sort_by(|a, b| {
            let retro = |n: &Node| !n.folder() && n.slug.contains("/覆盤/");
            b.folder().cmp(&a.folder()).then_with(|| {
                let c = natural(&a.title, &b.title);
                if retro(a) && retro(b) {
                    c.reverse()
                } else {
                    c
                }
            })
        });
        v
    }
    let mut root = B::default();
    for slug in pages.keys() {
        if slug.is_empty() || slug == "tags" || slug.starts_with("tags/") {
            continue;
        }
        let mut n = &mut root;
        for seg in slug.split('/') {
            n = n.kids.entry(seg.to_owned()).or_default();
        }
        n.page = true;
    }
    build("", root, pages)
}

/// 家裡那份 Wiki 的左欄：[`tree`] 去掉維護 Wiki 用的頁（操作日誌、健檢報告、給程式看的慣例）
pub fn site_tree(pages: &BTreeMap<String, Entry>) -> Vec<Node> {
    let mut t = tree(pages);
    t.retain(|n| !crate::wiki_home::upkeep(&n.slug));
    t
}

/// 「第2章」排在「第10章」前面：數字一段照大小比，其他照字（不分大小寫）
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let chunks = |s: &str| {
        let mut out: Vec<(bool, String)> = Vec::new();
        for c in s.chars().flat_map(char::to_lowercase) {
            let d = c.is_ascii_digit();
            match out.last_mut() {
                Some((ld, t)) if *ld == d => t.push(c),
                _ => out.push((d, c.to_string())),
            }
        }
        out
    };
    let (x, y) = (chunks(a), chunks(b));
    for (p, q) in x.iter().zip(&y) {
        let o = match (p, q) {
            ((true, m), (true, n)) => {
                let (m, n) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                m.len().cmp(&n.len()).then_with(|| m.cmp(n))
            }
            _ => p.1.cmp(&q.1),
        };
        if o.is_ne() {
            return o;
        }
    }
    x.len().cmp(&y.len())
}

/// 樹上看得到的列（深度、那個節點）：`open` 裡的資料夾才往下展開
pub fn tree_rows<'a>(ns: &'a [Node], open: &HashSet<String>) -> Vec<(usize, &'a Node)> {
    fn walk<'a>(
        ns: &'a [Node],
        depth: usize,
        open: &HashSet<String>,
        out: &mut Vec<(usize, &'a Node)>,
    ) {
        for n in ns {
            out.push((depth, n));
            if n.folder() && open.contains(&n.slug) {
                walk(&n.children, depth + 1, open, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(ns, 0, open, &mut out);
    out
}

/// 開著 `slug` 時，樹上要展開的資料夾（每一層的前綴，不含自己）
pub fn ancestors(slug: &str) -> Vec<String> {
    let segs: Vec<&str> = slug.split('/').filter(|s| !s.is_empty()).collect();
    (1..segs.len()).map(|i| segs[..i].join("/")).collect()
}

/// `wiki:` 連結的頁名；不是就 None
pub fn link_slug(url: &str) -> Option<&str> {
    url.strip_prefix("wiki:")
}

/// 給畫面畫的 markdown：
/// - `[[目標#小節|別名]]` 照 [`Page::targets`] 換成 `[別名](<wiki:slug>)`，找不到的只留字；`![[嵌入]]` 只留名字
/// - 拿掉原句錨點 `<a class="src-anchor">`、圖片放大 `<details class="imgzoom">`（圖在外面，不連網拿）
/// - 朗讀 `<audio src>`、單字發音 `<span class="say" data-src>` 照 [`Page::audio`] 換成 `[▶ 朗讀](<audio:網址>)`、`[▶](<audio:網址>)`
///   （點了用 [`crate::audio`] 播）；解不出網址的拿掉
/// - K 線圖 `<div class="wiki-chart">` 換成 ```` ```wiki-chart <種類> ```` 區塊（裡面一行 payload JSON），畫面用 [`blocks`] 切出來畫
/// - 老師畫的圖 `<figure><svg>…</svg><figcaption>…</figcaption></figure>`：SVG 過了 [`safe_svg`] 的放進第二個回傳值，
///   原處換成 `![圖說](nook-fig:N)` 加一行圖說（N 是第幾張）；沒過的只留圖說。沒包 figure 的 `<svg>`（聽力頁單字圖）一樣，圖說用 `<title>`
/// - 數學式 `$…$`、`$$…$$`：簡單的換成 Unicode，其他的排好放進第三個回傳值，原處換成 `![原文](nook-math:N)`（[`crate::math`]）
/// - 程式碼區塊（``` 圍起來的）原樣不動
pub fn prepare(
    md: &str,
    targets: &HashMap<String, Option<String>>,
    audio: &HashMap<String, Option<String>>,
) -> (String, Vec<String>, Vec<Math>) {
    // 先換 K 線圖：換出來的是程式碼區塊，後面的連結、HTML 處理就不會動到 JSON
    let md: String = split_fences(md)
        .into_iter()
        .enumerate()
        .map(|(i, p)| if i % 2 == 1 { p.into() } else { charts(p) })
        .collect();
    let mut res = String::with_capacity(md.len());
    let mut figs = Vec::new();
    let mut maths = Maths::default();
    // 整頁畫 mermaid 的總時間：用完了後面的都留原始碼
    let mut left = MERMAID_PAGE;
    for (i, part) in split_fences(&md).into_iter().enumerate() {
        if i % 2 == 1 {
            // ```mermaid 畫得出來、過得了白名單就換成圖，不然照原樣留原始碼；張數滿了、時間用完就不畫
            let t = std::time::Instant::now();
            let fig = (figs.len() < MAX_FIGS && !left.is_zero())
                .then(|| mermaid(part, figs.len(), left.min(MERMAID_ONE)))
                .flatten();
            left = left.saturating_sub(t.elapsed());
            match fig.filter(|(svg, _)| safe_svg(svg)) {
                Some((svg, alt)) => {
                    figs.push(svg);
                    res.push_str(&format!("\n\n![{alt}]({FIG_URL}{})\n\n", figs.len() - 1));
                }
                None => res.push_str(part),
            }
        } else {
            let part = maths.replace(&strip_html(part, &mut figs, audio));
            res.push_str(&crate::bold::bold(&links(&part, targets)));
        }
    }
    (res, figs, maths.list)
}

/// 後端存頁收的 mermaid 圖（同 quarktech backend/app/services/wiki_agent_page.py 的 MERMAID_KINDS）和畫面上的名字
const MERMAID_KINDS: &[(&str, &str)] = &[
    ("flowchart", "流程圖"),
    ("graph", "流程圖"),
    ("sequenceDiagram", "時序圖"),
    ("stateDiagram-v2", "狀態圖"),
    ("classDiagram", "類別圖"),
    ("erDiagram", "關聯圖"),
];
/// 一塊 mermaid 原始碼最多幾個 byte（太大的不畫，留原始碼）
const MAX_MERMAID: usize = 16 * 1024;
/// 一張 mermaid 最多畫多久、一頁全部加起來最多多久
const MERMAID_ONE: std::time::Duration = std::time::Duration::from_secs(2);
const MERMAID_PAGE: std::time::Duration = std::time::Duration::from_secs(5);

/// ```` ```mermaid ```` 區塊用 merman（純 Rust，不用瀏覽器、不連網）畫成 SVG，回 (SVG, 圖的名字)。
/// 只畫後端收的那幾種圖；不是 mermaid、沒收尾、太大、畫不出來、超過 `limit` 都回 None（呼叫的照原樣留原始碼）。
/// 畫出來的還要過 [`safe_svg`] 才放。顏色是主題變數（[`fig_svg`]、[`fig_html`] 再換），
/// id 用第 n 張圖分開（Android 一頁的圖嵌在同一份 HTML，marker 的 id 不能撞）
fn mermaid(fence: &str, n: usize, limit: std::time::Duration) -> Option<(String, &'static str)> {
    let (first, body) = fence.split_once('\n')?;
    if first.trim() != "```mermaid" {
        return None;
    }
    let src = body.trim_end().strip_suffix("```")?;
    if src.len() > MAX_MERMAID {
        return None;
    }
    let head = src.lines().map(str::trim).find(|l| !l.is_empty())?;
    let word = head.split_whitespace().next()?;
    let &(_, alt) = MERMAID_KINDS.iter().find(|(k, _)| *k == word)?;
    // 流程圖一格到 120 像素它就自己折行，折了中文（沒有空格的字）又認為字對不上、整張不畫，
    // 所以不讓它折，由 wrap_labels 先斷好
    let r = merman::Renderer::builder()
        .with_site_config(merman::MermaidConfig::from_value(serde_json::json!({
            "flowchart": { "wrappingWidth": 100_000 }
        })))
        .build()
        .ok()?;
    let start = std::time::Instant::now();
    let draw = |src: &str| {
        let mut req = r
            .default_svg_request()
            .with_background(merman::theme::Color::rgb(255, 255, 255));
        req.options.diagram_id = Some(format!("nook-mermaid-{n}"));
        let ctl =
            merman::OperationControl::new().with_deadline(limit.checked_sub(start.elapsed())?);
        // 套件出錯不能拖垮整頁：panic 也當畫不出來
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            r.render_svg_with(src, req, ctl)
        }))
        .ok()?
        .ok()
        .map(|o| o.svg().to_owned())
    };
    let svg = if alt == "流程圖" {
        let src = wrap_labels(&unloop(src));
        let svg = draw(&src)?;
        // 橫排太寬，縮進欄寬字就看不到：改直排，真的變窄才用
        let down = ["LR", "RL"].iter().find_map(|d| {
            let to = head.strip_suffix(d).filter(|w| w.trim() == word)?;
            Some(src.replacen(head, &format!("{to}TD"), 1))
        });
        down.filter(|_| svg_width(&svg) > WIDE)
            .and_then(|s| draw(&s))
            .filter(|s| svg_width(s) < svg_width(&svg))
            .unwrap_or(svg)
    } else if alt == "狀態圖" {
        // 線上的字（`S --> T: x > 0`）有 `>` 也不收；`S:::樣式` 的 : 不是字的開頭
        let rows = src.split_inclusive('\n').map(|l| {
            let from = l.replace(":::", "   ").find(':').unwrap_or(l.len());
            let (a, b) = l.split_at(from);
            a.to_owned() + &b.replace('>', GT.encode_utf8(&mut [0; 4]))
        });
        draw(&rows.collect::<String>())?
    } else {
        draw(src)?
    };
    let svg = svg.replace(AMP, "&amp;").replace(GT, "&gt;").replace(
        "&quot;trebuchet ms&quot;, &quot;verdana&quot;, &quot;arial&quot;, sans-serif",
        FIG_FONTS,
    );
    // 預設的顏色換成主題變數，跟頁裡別的圖一起照主題畫；作者自己指定的顏色留著（那張就照舊墊白）
    let svg = (MERMAID_INK.iter()).fold(svg, |s, (from, i)| {
        s.replace(from, &from.replace(hex(from), THEME[*i].0))
    });
    Some((svg, alt))
}

/// merman 預設的顏色 → [`THEME`] 第幾個
const MERMAID_INK: [(&str, usize); 14] = [
    ("fill=\"#FFFFFF\"", 2),
    ("fill=\"#ECECFF\"", 0),
    ("fill=\"#FFFFDE\"", 2),
    ("fill=\"#FFF5AD\"", 0),
    ("fill=\"#E8E8E8\"", 2),
    ("fill=\"rgb(241.09999999989,241.09999999989,255)\"", 0),
    ("fill=\"#333333\"", 4),
    ("fill=\"#000000\"", 4),
    ("fill=\"#131300\"", 4),
    ("fill=\"#9370DB\"", 1),
    ("stroke=\"#333333\"", 3),
    ("stroke=\"#000000\"", 4),
    ("stroke=\"#9370DB\"", 1),
    ("stroke=\"#AAAA33\"", 1),
];

/// `名字="值"` 的值
fn hex(attr: &str) -> &str {
    attr.split('"').nth(1).unwrap_or(attr)
}

/// 圖超過這麼寬（像素），縮進內文一欄字就不到六成大
const WIDE: f64 = 1100.0;

/// merman 畫的 SVG 有多寬（第一個 `width="…"`）
fn svg_width(svg: &str) -> f64 {
    let w = svg
        .split_once(" width=\"")
        .and_then(|(_, r)| r.split('"').next());
    w.and_then(|w| w.parse().ok()).unwrap_or(0.0)
}

/// 圖裡的字型：第一個就要有中文。電腦版缺字時隨便抓一個有那個字的（Windows 會抓到手寫體），不看清單後面的
pub(crate) const FIG_FONTS: &str =
    "Microsoft JhengHei, PingFang TC, Noto Sans CJK TC, Noto Sans TC, Arial, sans-serif";

/// 一個字大約幾個字寬（中文 1）
fn em(c: char) -> f64 {
    match c {
        'A'..='Z' | 'm' | 'w' | '@' | '%' | '&' => 0.72,
        c if c.is_ascii() => 0.56,
        _ => 1.0,
    }
}

/// 流程圖一格的字一行最多幾個字寬（一個中文字算 1）
const LABEL_EM: f64 = 12.0;

/// 流程圖連回自己的線（`S --> S`）merman 0.13.1 不收、整張不畫：拆成經過一格「回到自己」再連回來。
/// 一行只有一條線、兩頭各一格的才拆（`S --> S & T` 不動）
fn unloop(src: &str) -> String {
    // 代號可以有 `-`、`.`（read-file、a.b），到空白、格子的括號、`:::`、`;` 或線（`--`、`-.`、`==`）為止
    fn id(s: &str) -> &str {
        let s = s.trim();
        let end = s.find(|c: char| c.is_whitespace() || "[({<>|;:\"".contains(c));
        let s = &s[..end.unwrap_or(s.len())];
        let line = ["--", "-.", "=="].iter().filter_map(|l| s.find(l)).min();
        &s[..line.unwrap_or(s.len())]
    }
    // 線畫到哪為止（`-->|字|` 的字算線的）；不是連回自己的回 None
    let cut = |line: &str| {
        let at = line.rfind("->").max(line.rfind("=>"))?;
        let (from, to) = (&line[..at], &line[at + 2..]);
        if from.contains("->") || from.contains("=>") || from.matches('"').count() % 2 == 1 {
            return None;
        }
        if line.split('"').step_by(2).any(|s| s.contains(" & ")) {
            return None;
        }
        let label = match to.trim_start().strip_prefix('|') {
            Some(t) => to.len() - t.len() + t.find('|')? + 1,
            None => 0,
        };
        let me = id(line);
        (!me.is_empty() && me == id(&to[label..])).then_some(at + 2 + label)
    };
    let mut out = String::with_capacity(src.len());
    for (n, line) in src.split_inclusive('\n').enumerate() {
        match cut(line) {
            Some(at) => out.push_str(&format!(
                "{} nookloop{n}([\"回到自己\"])\nnookloop{n} -->{}",
                &line[..at],
                &line[at..]
            )),
            None => out.push_str(line),
        }
    }
    out
}

/// 流程圖的字裡有 `&`、`>`，merman 0.13.1 整張不畫（`p->next`、`x > 0`）：先換成這兩個沒人用的字，畫好再換回來
const AMP: char = '\u{e0f1}';
const GT: char = '\u{e0f2}';

/// `<`、`\` 畫好了 [`safe_svg`] 也不收，換成全形
fn soften(text: &str) -> String {
    (text.replace("&lt;", "<").replace("&gt;", ">"))
        .replace("&amp;", "&")
        .replace('&', AMP.encode_utf8(&mut [0; 4]))
        .replace('>', GT.encode_utf8(&mut [0; 4]))
        .replace('<', "＜")
        .replace('\\', "＼")
}

/// 線上的字：只換不能畫的，不斷行
fn soften_rows(text: &str) -> String {
    let text = text.replace("<br />", "<br/>").replace("<br>", "<br/>");
    let rows: Vec<String> = text.split("<br/>").map(soften).collect();
    rows.join("<br/>")
}

/// 流程圖每一格太長的字先斷好行（`<br/>`），理由見 [`mermaid`]。merman 0.13.1 也不收全形空白，換成一般空白。
/// 格子的字在 `[…]`、`(…)`、`{…}` 裡，有引號就到下一個引號；線上的字（`|字|`、`-- "字" -->`）不斷行
fn wrap_labels(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.split_inclusive('\n') {
        let mut rest = line;
        while let Some(i) = rest.find(['[', '(', '{', '|', '"']) {
            if let Some(q @ ('|' | '"')) = rest[i..].chars().next() {
                let Some(n) = rest[i + 1..].find(q) else {
                    break;
                };
                out.push_str(&rest[..=i]);
                out.push_str(&soften_rows(&rest[i + 1..i + 1 + n]));
                out.push(q);
                rest = &rest[i + n + 2..];
                continue;
            }
            let open = rest[i..].trim_start_matches(['[', '(', '{', '/', '\\']);
            let quoted = open.strip_prefix('"');
            let text = quoted.unwrap_or(open);
            let end = match quoted {
                Some(t) => t.find('"'),
                // 梯形 `[\字\]`、`[/字/]` 的斜線是框，不是字
                None => (text.find([']', ')', '}']))
                    .map(|e| text[..e].trim_end_matches(['/', '\\']).len()),
            };
            let Some(end) = end else {
                break;
            };
            out.push_str(&rest[..rest.len() - text.len()]);
            out.push_str(&wrap_label(&text[..end]));
            rest = &text[end..];
            // 收尾的括號、引號照抄，下一輪從後面找
            let tail = rest.len() - rest.trim_start_matches(['"', ']', ')', '}']).len();
            out.push_str(&rest[..tail]);
            rest = &rest[tail..];
        }
        out.push_str(rest);
    }
    out
}

/// 一格的字照 [`LABEL_EM`] 斷行：英文字不從中間斷，句讀、收尾括號不放行首，開頭括號不放行尾
fn wrap_label(text: &str) -> String {
    let text = text.replace('\u{3000}', " ");
    let text = text.replace("<br />", "<br/>").replace("<br>", "<br/>");
    let close = |c: char| "，。、；：！？）」』】〕〉》％…,.;:!?%/\\".contains(c);
    let open = |c: char| "（「『【〔〈《".contains(c);
    // 英文、數字和上下標（Aᵀb）
    let west = |c: char| c < '\u{2190}';
    let mut rows = Vec::new();
    for row in text.split("<br/>") {
        // 不能拆開的小段：一個中文字，或一串英文數字；句讀黏前一段、開頭括號黏後一段
        let mut parts: Vec<String> = Vec::new();
        for c in row.chars() {
            let glue = parts
                .last()
                .and_then(|p| p.chars().last())
                .is_some_and(|l| {
                    l != ' ' && c != ' ' && (close(c) || open(l) || (west(l) && west(c)))
                });
            match parts.last_mut() {
                Some(p) if glue => p.push(c),
                _ => parts.push(c.into()),
            }
        }
        let (mut line, mut used) = (String::new(), 0.0);
        for p in parts {
            let w: f64 = p.chars().map(em).sum();
            if used + w > LABEL_EM && !line.trim().is_empty() && p != " " {
                rows.push(line.trim().to_owned());
                (line, used) = (String::new(), 0.0);
            }
            line.push_str(&p);
            used += w;
        }
        rows.push(line.trim().to_owned());
    }
    let rows: Vec<String> = rows.iter().map(|r| soften(r)).collect();
    rows.join("<br/>")
}

/// [`prepare`] 換上的圖的網址開頭（後面接第幾張）
pub const FIG_URL: &str = "nook-fig:";

/// 站內圖放大看的連結開頭（後面接頁裡寫的網址）
pub const BIG_URL: &str = "nook-big:";

/// 自己一行的圖（[`prepare`] 寫的 `![圖說](nook-fig:N)`、頁裡的站內圖）包成連結：點了放大看
pub fn fig_links(md: &str) -> std::borrow::Cow<'_, str> {
    /// 這裡不知道頁在哪個資料夾，只看是不是站內圖：給一個夠深的，`../` 才不會被當成跑出去
    const DEEP: &str = "a/a/a/a/a/a/a/a/a/a";
    if !md.contains("![") {
        return md.into();
    }
    let line = |l: &str| {
        let url = l
            .strip_suffix(')')
            .filter(|l| l.starts_with("!["))
            .and_then(|l| Some(l.rsplit_once("](")?.1))
            .unwrap_or_default();
        let fig = url
            .strip_prefix(FIG_URL)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()));
        if fig {
            format!("[{l}]({url})")
        } else if !url.contains([' ', '(']) && site_image(url, DEEP).is_some() {
            format!("[{l}]({BIG_URL}{url})")
        } else {
            l.to_owned()
        }
    };
    let part = |(i, p): (usize, &str)| match i % 2 {
        0 => p.split('\n').map(line).collect::<Vec<_>>().join("\n"),
        _ => p.to_owned(),
    };
    (split_fences(md).into_iter().enumerate())
        .map(part)
        .collect::<String>()
        .into()
}

/// 一頁最多畫幾張圖、一張 SVG 最多幾個 byte（超過的只留圖說）
const MAX_FIGS: usize = 20;
const MAX_USE: usize = 64;
const MAX_SVG: usize = 256 * 1024;

/// 命名空間宣告只准這幾組（屬性名已轉小寫、網址照原樣），其他前綴或網址整張不畫（資安審查 #829）
const XMLNS_OK: [(&str, &str); 6] = [
    ("xmlns", "http://www.w3.org/2000/svg"),
    ("xmlns:xlink", "http://www.w3.org/1999/xlink"),
    ("xmlns:rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#"),
    ("xmlns:dc", "http://purl.org/dc/elements/1.1/"),
    ("xmlns:dcterms", "http://purl.org/dc/terms/"),
    ("xmlns:cc", "http://creativecommons.org/ns#"),
];
/// 帶冒號的標籤只准這幾種中繼資料前綴（同後端 wiki_figure.unsafe_svg，PR 6365）
const META_NS: [&str; 4] = ["rdf", "dc", "dcterms", "cc"];
/// 只准畫圖用的標籤（照 quarktech backend/app/services/tutor/wiki_figure.py 的 _SVG_TAGS，後端存頁時已擋過一次，這裡是第二道關；帶冒號的是 rdf/dc 中繼資料）
const SVG_TAGS: &[&str] = &[
    "svg",
    "g",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "text",
    "tspan",
    "title",
    "desc",
    "defs",
    "marker",
    "lineargradient",
    "radialgradient",
    "stop",
    "use",
    "clippath",
    "mask",
    "pattern",
    "symbol",
    "metadata",
    // 濾鏡（聽力頁單字圖的雜訊、模糊）；feImage 會讀外部圖，不收
    "filter",
    "feblend",
    "fecolormatrix",
    "fecomponenttransfer",
    "fecomposite",
    "feconvolvematrix",
    "fediffuselighting",
    "fedisplacementmap",
    "fedistantlight",
    "fedropshadow",
    "feflood",
    "fefunca",
    "fefuncb",
    "fefuncg",
    "fefuncr",
    "fegaussianblur",
    "femerge",
    "femergenode",
    "femorphology",
    "feoffset",
    "fepointlight",
    "fespecularlighting",
    "fespotlight",
    "fetile",
    "feturbulence",
];

/// 圖底下墊一塊白：顏色寫死的圖是照淺底畫的（深灰線、黑字），深色主題直接畫看不到。手機是 CSS 的白底卡片（.fig），
/// mermaid 自己畫白底；單字圖（data-illustration）有自己的背景，不墊
pub fn white_back(svg: &str) -> String {
    back(svg, "#fff")
}

fn back(svg: &str, color: &str) -> String {
    let mut quote = None;
    let end = svg.char_indices().find_map(|(i, c)| {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(i),
            (Some(q), c) if q == c => quote = None,
            _ => {}
        }
        None
    });
    let Some(end) = end.filter(|&i| !svg[..i].ends_with('/')) else {
        return svg.into();
    };
    let (root, rest) = svg.split_at(end + 1);
    if root.contains("data-illustration") {
        return svg.into();
    }
    // 百分比照 viewBox 的寬高算，左上角不一定是 0
    let at: Vec<f32> = attr(root, "viewBox")
        .unwrap_or_default()
        .split([' ', ','])
        .filter_map(|n| n.parse().ok())
        .collect();
    let (x, y) = if at.len() == 4 {
        (at[0], at[1])
    } else {
        (0., 0.)
    };
    format!(
        "{root}<rect x=\"{x}\" y=\"{y}\" width=\"100%\" height=\"100%\" fill=\"{color}\"/>{rest}"
    )
}

/// 圖放大幾倍：編纂畫的圖字是 12、13，放大後跟內文的 16 差不多大
const FIG_GROW: f32 = 1.4;

/// 電腦版內文用滿整欄，照圖原本的大小畫會縮在左邊一小塊：頁裡的圖寫上放大後的寬高（比欄寬的照舊縮進欄裡）。
/// 單字圖和 mermaid（字本來就是 16）不動；沒有 viewBox 的不知道多大，也不動
pub fn roomy(svg: &str) -> String {
    let Some((root, rest)) = svg.split_once('>') else {
        return svg.into();
    };
    let size: Vec<f32> = (attr(root, "viewBox").unwrap_or_default())
        .split([' ', ','])
        .filter_map(|n| n.parse().ok())
        .collect();
    let [_, _, w, h] = size[..] else {
        return svg.into();
    };
    if root.contains("data-illustration") || root.contains("nook-mermaid") || w <= 0. || h <= 0. {
        return svg.into();
    }
    let mut root = root.to_owned();
    for name in ["width", "height"] {
        if let Some(old) = attr(&root, name).map(|v| format!(" {name}=\"{v}\"")) {
            root = root.replacen(&old, "", 1);
        }
    }
    let (w, h) = (w * FIG_GROW, h * FIG_GROW);
    let root = root.replacen("<svg", &format!("<svg width=\"{w}\" height=\"{h}\""), 1);
    format!("{root}>{rest}")
}

/// 解開常見的 HTML entity（&amp; &lt; &gt; &quot; &apos; &#N; &#xH;），SVG 檢查和 K 線圖的 data-payload 都用（同後端 html.unescape）
pub(crate) fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        // 只往後看 11 個字（entity 最長 10）：沒有 ; 的長串不會讓每個 & 都掃到結尾
        let end = after.bytes().take(11).position(|c| c == b';');
        let got = end.and_then(|j| {
            let e = &after[..j];
            let c = match e {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let n = match e.strip_prefix("#x").or_else(|| e.strip_prefix("#X")) {
                        Some(h) => u32::from_str_radix(h, 16).ok()?,
                        None => e.strip_prefix('#')?.parse().ok()?,
                    };
                    char::from_u32(n)?
                }
            };
            Some((c, j))
        });
        match got {
            Some((c, j)) => {
                out.push(c);
                rest = &after[j + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 嵌在頁裡的 SVG 能不能畫：要 `<svg` 開頭、`</svg>` 結尾、不太大；解開 entity 之後只准畫圖的標籤，
/// 不准事件屬性（on…=）、javascript:／vbscript:／data:、指到 # 以外的連結（同後端 unsafe_svg，寧可多擋）
pub fn safe_svg(svg: &str) -> bool {
    let svg = svg.trim();
    if svg.len() > MAX_SVG || !svg.starts_with("<svg") || !svg.ends_with("</svg>") {
        return false;
    }
    let d = unescape(svg);
    let s = d.to_ascii_lowercase();
    let b = s.as_bytes();
    // 解完還剩參照不畫：具名的（&tab; &colon; &lpar;…，資安審查 #6061）、沒分號的數字（u&#114l(，審查 547e53a）
    // WebView 會再解一次，繞過下面的字樣檢查
    if s.contains("&#")
        || s.match_indices('&').any(|(i, _)| {
            let n = s[i + 1..]
                .bytes()
                .take_while(u8::is_ascii_alphanumeric)
                .count();
            n > 0 && s[i + 1 + n..].starts_with(';')
        })
    {
        return false;
    }
    // <use> 一層層引用會展開成很大，一頁卡住（資安審查 15ac6f5）
    if s.matches("<use").count() > MAX_USE {
        return false;
    }
    // 註解要收尾（Android 嵌進 HTML，沒收尾的會吃掉後面）；CDATA、<!DOCTYPE、<? 不收
    if s.matches("<!--").count() > s.matches("-->").count() {
        return false;
    }
    // 標籤名，結束標籤也查（</p> 嵌進 HTML 會跳出 SVG，審查 15ac6f5）
    for (i, _) in s.match_indices('<') {
        // < 後面接空白在 HTML 是字、在 XML 不合法，都不是標籤：說明文字的「&lt; MIN_ELEMENTS」解開後不算（布林運算式那張被誤擋）；
        // </ 後面的空白照跳（</ span> 嵌進 HTML 是假註解，會吃掉後面）
        let rest = &s[i + 1..];
        if rest.starts_with(|c: char| c.is_ascii_whitespace()) {
            continue;
        }
        if rest.starts_with('?') || (rest.starts_with('!') && !rest.starts_with("!--")) {
            return false;
        }
        let rest = rest.strip_prefix('/').unwrap_or(rest).trim_start();
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '.' | '_' | '-'))
            .collect();
        // 帶冒號的只放中繼資料 rdf: dc: dcterms: cc:（同後端 PR 6365），去掉前綴是 include 的（XInclude）也不畫，
        // 不靠下面 href 的規則；換前綴綁 XInclude 命名空間的由下面的 xinclude 字樣擋（資安審查 #829）
        let bad_name = match name.split_once(':') {
            Some((pre, local)) => !META_NS.contains(&pre) || local == "include",
            None => !SVG_TAGS.contains(&name.as_str()),
        };
        if rest.starts_with(|c: char| c.is_ascii_alphabetic()) && bad_name {
            return false;
        }
    }
    // 命名空間釘死（資安審查 #829）：xmlns／xmlns:前綴 只准 XMLNS_OK 那幾組、網址完全相符（分大小寫，從沒轉小寫的 d 拿）。
    // 不然 rdf 綁到 XHTML，圖被當 XML 檔打開時 rdf:script 就是真的 script。s 只轉 ASCII 大小寫，位置跟 d 一樣
    for (i, _) in s.match_indices("xmlns") {
        let after = &s[i + 5..];
        let pre_len = after.strip_prefix(':').map_or(0, |r| {
            1 + r
                .bytes()
                .take_while(|c| c.is_ascii_alphanumeric() || b"._-".contains(c))
                .count()
        });
        let rest = after[pre_len..].trim_start();
        let Some(v) = rest.strip_prefix('=') else {
            continue;
        };
        let v = v.trim_start();
        let at = s.len() - v.len();
        let Some(q) = v.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            return false;
        };
        let Some(n) = d[at + 1..].find(q) else {
            return false;
        };
        let pair = (&s[i..i + 5 + pre_len], &d[at + 1..at + 1 + n]);
        if !XMLNS_OK.contains(&pair) {
            return false;
        }
    }
    // \ 是 CSS 跳脫（u\72l( 繞過下面的 url( 檢查）、image-set 用字串給網址（審查 f6d3ba8）
    // xinclude：換前綴宣告 XInclude 命名空間（xmlns:foo=…）就繞得過上面 xi: 那道（審查 c338944）
    if [
        "javascript:",
        "vbscript:",
        "data:",
        "\\",
        "image-set",
        "xinclude",
    ]
    .iter()
    .any(|x| s.contains(x))
    {
        return false;
    }
    // on…= ：前面是空白、/、引號或 =
    for (i, _) in s.match_indices("on") {
        let before = i.checked_sub(1).map(|j| b[j]);
        if !matches!(before, Some(c) if c.is_ascii_whitespace() || b"/\"'=".contains(&c)) {
            continue;
        }
        let rest = &s[i + 2..];
        let letters = rest.bytes().take_while(u8::is_ascii_lowercase).count();
        if letters > 0 && rest[letters..].trim_start().starts_with('=') {
            return false;
        }
    }
    // href=（含 xlink:href）的值只能 # 開頭
    for (i, _) in s.match_indices("href") {
        let rest = s[i + 4..].trim_start();
        let Some(v) = rest.strip_prefix('=') else {
            continue;
        };
        let v = v.trim_start();
        let v = v.strip_prefix(['"', '\'']).unwrap_or(v).trim_start();
        if !v.is_empty() && !v.starts_with(['#', '"', '\'', '>']) {
            return false;
        }
    }
    // fill=url(…)、style 裡的 mask:url(…) 只准指圖內 #id：Android 的 Wiki 頁嵌在 WebView，外部網址會被抓（審查 #6061）
    for (i, _) in s.match_indices("url(") {
        let v = s[i + 4..].trim_start();
        if !v.strip_prefix(['"', '\'']).unwrap_or(v).starts_with('#') {
            return false;
        }
    }
    true
}

/// [`prepare`] 後的 markdown 切成文字和圖
#[derive(Debug, Clone, PartialEq)]
pub enum Block<'a> {
    Md(&'a str),
    /// 網頁 wiki-chart 的 `data-chart`（kline、chips、sector）和 `data-payload`（JSON，已反跳脫）
    Chart {
        kind: &'a str,
        payload: &'a str,
    },
}

/// 文字和圖分開（圖要另外畫）；只有空白的文字不回
pub fn blocks(md: &str) -> Vec<Block<'_>> {
    let mut out = Vec::new();
    let lines: Vec<&str> = md.split_inclusive('\n').collect();
    let (mut start, mut pos, mut fenced, mut i) = (0, 0, false, 0);
    while i < lines.len() {
        let line = lines[i];
        let chart = (!fenced)
            .then(|| line.trim_end().strip_prefix(CHART_FENCE))
            .flatten()
            .zip(lines.get(i + 1))
            .filter(|_| lines.get(i + 2).is_some_and(|l| l.trim_end() == "```"));
        if let Some((kind, payload)) = chart {
            out.push(Block::Md(&md[start..pos]));
            out.push(Block::Chart {
                kind,
                payload: payload.trim_end(),
            });
            pos += line.len() + payload.len() + lines[i + 2].len();
            (start, i) = (pos, i + 3);
            continue;
        }
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        pos += line.len();
        i += 1;
    }
    out.push(Block::Md(&md[start..]));
    out.retain(|b| !matches!(b, Block::Md(s) if s.trim().is_empty()));
    out
}

/// 一塊字最多大約幾個 byte：排得快，而且小於 TextView 當場排版的上限（4 KB），第一次量就準
const CUT: usize = 2500;

/// 很長的一段字切成幾塊，畫面只排附近的。只切在兩個地方：空行後面、下一行是一般段落；
/// 同一個清單的兩條之間（最外層的、編號接得上的，見 [`in_list`]）。表格、引用、程式碼不切開
pub fn cut(md: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut pos, mut fenced, mut blank) = (0, 0, false, false);
    // 現在這個清單的符號、下一條會編成幾號
    let mut list: Option<(char, u32)> = None;
    for line in md.split_inclusive('\n') {
        let plain = line.starts_with("**")
            || line.starts_with(|c: char| {
                !c.is_whitespace() && !c.is_ascii_digit() && !"-*+>|<#`~[=_:$\\".contains(c)
            });
        let item = item(line).filter(|_| !fenced);
        let next = match (item, list) {
            (Some((a, n)), Some((b, m))) if a == b => {
                list = Some((b, m + 1));
                matches!(a, '-' | '*' | '+') || n == m
            }
            (Some((a, n)), _) => {
                list = Some((a, n + 1));
                false
            }
            // 縮排的、接著上一行寫的還在同一條裡
            (None, _) => {
                if !fenced && !line.starts_with([' ', '\t', '\n', '\r']) && (blank || !plain) {
                    list = None;
                }
                blank && plain
            }
        };
        if pos - start >= CUT && !fenced && next {
            out.push(&md[start..pos]);
            start = pos;
        }
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        blank = line.trim().is_empty();
        pos += line.len();
    }
    out.push(&md[start..]);
    out
}

/// 一行是不是最外層清單的一條：符號（`-*+` 或編號後面的 `.`、`)`）和編號
fn item(line: &str) -> Option<(char, u32)> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let mut rest = line[digits..].chars();
    let mark = rest.next()?;
    let ok = match digits {
        // `- - -`、`* * *` 是分隔線
        0 => {
            matches!(mark, '-' | '*' | '+')
                && line.chars().any(|c| c != mark && c != ' ' && c != '\n')
        }
        1..=9 => matches!(mark, '.' | ')'),
        _ => false,
    };
    (ok && rest.next() == Some(' ')).then(|| (mark, line[..digits].parse().unwrap_or(0)))
}

/// [`cut`] 切出來的這塊是接著上一塊的清單（中間只空清單兩條之間那麼多）
pub fn in_list(md: &str) -> bool {
    item(md.lines().next().unwrap_or("")).is_some()
}

/// 還沒排版的字估高度用：字寬（一個中文字算 1、英文數字算半個）和行數；連結只算看得到的字
pub fn extent(md: &str) -> (f32, f32) {
    let (mut ems, mut lines) = (0., 0.);
    for line in md.lines().filter(|l| !l.trim().is_empty()) {
        lines += 1.;
        let mut rest = line;
        while let Some(i) = rest.find("](") {
            ems += width(&rest[..i]);
            rest = &rest[i + 2..];
            rest = rest.find(')').map_or("", |i| &rest[i + 1..]);
        }
        ems += width(rest);
    }
    (ems, lines)
}

fn width(s: &str) -> f32 {
    s.chars().map(|c| if c.is_ascii() { 0.5 } else { 1. }).sum()
}

const CHART_FENCE: &str = "```wiki-chart ";

/// `<div class="wiki-chart" data-chart=… data-payload=…>` 換成圖的區塊；種類或內容不對就換成一行說明
fn charts(s: &str) -> String {
    replace_tag(s, "<div class=\"wiki-chart\"", "</div>", |_, div| {
        let tag = &div[..div.find('>').unwrap_or(div.len())];
        let kind = attr(tag, "data-chart").unwrap_or("kline");
        let payload = attr(tag, "data-payload").map(unescape).unwrap_or_default();
        if kind.is_empty()
            || !kind.bytes().all(|b| b.is_ascii_lowercase())
            || payload.trim().is_empty()
            || payload.contains(['\n', '\r'])
            || payload.contains("```")
        {
            return "\n（圖：請在網頁看）\n".into();
        }
        format!("\n{CHART_FENCE}{kind}\n{payload}\n```\n")
    })
}

/// 標籤裡 `name="…"` 的值（原樣，沒反跳脫）
pub(crate) fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let i = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let rest = &tag[i..];
    Some(&rest[..rest.find('"')?])
}

/// 一頁切成的一段：從一個標題到下一個標題前（第一段可能沒有標題，level 0）
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub level: u8,
    /// 標題的字（連結、粗體這類記號拿掉），給目錄用
    pub title: String,
    /// 這段的 markdown（含標題那行）
    pub md: String,
}

/// 照標題切段（[`prepare`] 之後的 markdown），畫面一段一段畫、目錄點了捲到那段；程式碼區塊裡的 # 不算
/// shortcut: 參考式連結（`[x][1]` 定義在別段）、註腳會斷，wiki 沒在用；用到再整頁一起畫
pub fn sections(md: &str) -> Vec<Section> {
    let mut out = vec![Section {
        level: 0,
        title: String::new(),
        md: String::new(),
    }];
    let mut fenced = false;
    for line in md.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        let head = (!fenced).then(|| heading(line)).flatten();
        if let Some((level, title)) = head {
            out.push(Section {
                level,
                title,
                md: String::new(),
            });
        }
        out.last_mut().expect("至少一段").md.push_str(line);
    }
    if out[0].md.trim().is_empty() && out.len() > 1 {
        out.remove(0);
    }
    out
}

/// `## 標題 ##` → (2, "標題")；不是標題行是 None
fn heading(line: &str) -> Option<(u8, String)> {
    let l = line.trim_end();
    let hashes = l.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) || !l[hashes..].starts_with([' ', '\t']) {
        return None;
    }
    let text = l[hashes..].trim().trim_end_matches('#').trim();
    // 標題裡排成圖的數學式，目錄上放原文
    let text = crate::math::each_alt(text, str::to_owned);
    Some((hashes as u8, plain(&text)))
}

/// 目錄上顯示的字（手機版影音的語法重點也用）：`[字](網址)` 只留字，拿掉 `*` `_` `` ` `` 和跳脫的 \；
/// `[0,1]` 的括號、程式碼裡的和字中間的底線（`mt76_probe`）是內容，留著
pub fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("](") {
        // `[字](<wiki:a(b)>)` 的網址用 <> 包，裡面可能有 )
        let end = if rest[i + 2..].starts_with('<') {
            ">)"
        } else {
            ")"
        };
        let close = rest[i..].find(end).map(|j| i + j + end.len());
        // 跟這個 ] 成對的那個 [
        let mut depth = 0;
        let open = rest[..i].char_indices().rev().find(|&(_, c)| {
            depth += i32::from(c == ']') - i32::from(c == '[');
            depth < 0
        });
        let (before, text) = open.map_or((&rest[..i], ""), |(o, _)| (&rest[..o], &rest[o + 1..i]));
        out.push_str(before);
        out.push_str(text);
        rest = close.map_or("", |c| &rest[c..]);
    }
    out.push_str(rest);
    // 留下的字，和它是不是記號 `_`（跳脫的、程式碼裡的不是）
    let mut kept: Vec<(char, bool)> = Vec::with_capacity(out.len());
    let (mut esc, mut code) = (false, false);
    for c in out.chars() {
        match c {
            '\\' if !esc && !code => esc = true,
            '`' if !esc => code = !code,
            '*' if !esc && !code => {}
            c => {
                kept.push((c, c == '_' && !esc && !code));
                esc = false;
            }
        }
    }
    let mut res = String::with_capacity(out.len());
    let mut open = 0;
    let mut at = 0;
    while at < kept.len() {
        let n = run(&kept, at);
        if n == 0 {
            res.push(kept[at].0);
            at += 1;
            continue;
        }
        // 成對的才是斜體、粗體；`__ieee80211_x` 開頭那兩個沒有收尾，是名字
        if !inner(&kept, at, n) && open == n {
            open = 0;
        } else if open == 0 && !inner(&kept, at, n) && closed(&kept, at + n, n) {
            open = n;
        } else {
            res.extend(std::iter::repeat_n('_', n));
        }
        at += n;
    }
    res
}

/// 從 at 起連著幾個記號 `_`
fn run(s: &[(char, bool)], at: usize) -> usize {
    s[at..].iter().take_while(|c| c.1).count()
}

/// 夾在英數字中間的（`mt76_probe`）
fn inner(s: &[(char, bool)], at: usize, n: usize) -> bool {
    let word = |c: Option<&(char, bool)>| c.is_some_and(|c| c.0.is_ascii_alphanumeric());
    at > 0 && word(s.get(at - 1)) && word(s.get(at + n))
}

/// 後面有沒有一樣長的收尾
fn closed(s: &[(char, bool)], mut at: usize, n: usize) -> bool {
    while at < s.len() {
        let k = run(s, at);
        if k == n && !inner(s, at, k) {
            return true;
        }
        at += k.max(1);
    }
    false
}

/// 依 ``` 圍欄切開：偶數段是一般內容，奇數段是程式碼區塊（含圍欄那兩行）
pub(crate) fn split_fences(md: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut fenced, mut pos) = (0, false, 0);
    for line in md.split_inclusive('\n') {
        let is_fence = line.trim_start().starts_with("```");
        if is_fence && !fenced {
            parts.push(&md[start..pos]);
            start = pos;
            fenced = true;
        } else if is_fence && fenced {
            parts.push(&md[start..pos + line.len()]);
            start = pos + line.len();
            fenced = false;
        }
        pos += line.len();
    }
    parts.push(&md[start..]);
    parts
}

/// 拿掉從 `open` 開頭到 `close` 結尾的每一段，換成 `with(中間那段)`
/// with(前面已經換好的字, 整個標籤)
pub(crate) fn replace_tag(
    s: &str,
    open: &str,
    close: &str,
    mut with: impl FnMut(&str, &str) -> String,
) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(open) {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        match after.find(close) {
            Some(j) => {
                let w = with(&out, &after[..j + close.len()]);
                out.push_str(&w);
                rest = &after[j + close.len()..];
            }
            None => {
                // 沒有收尾：後面都不要（寧可少畫，也不讓半個標籤吃掉版面）
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// `<figcaption>` 裡的字（去掉裡面的標籤）
fn caption(fig: &str) -> String {
    let Some(i) = fig.find("<figcaption") else {
        return "（圖）".into();
    };
    let inner = &fig[i..];
    let inner = inner.find('>').map_or("", |j| &inner[j + 1..]);
    let inner = inner.find("</figcaption>").map_or(inner, |j| &inner[..j]);
    let mut text = String::new();
    let mut in_tag = false;
    for c in inner.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = text.trim();
    if text.is_empty() {
        "（圖）".into()
    } else {
        format!("（圖：{text}）")
    }
}

/// `<figure>` 裡的 SVG 能畫就記進 figs，換成圖加圖說；不能畫只留圖說
fn figure(fig: &str, figs: &mut Vec<String>) -> String {
    let svg = fig
        .find("<svg")
        .zip(fig.rfind("</svg>"))
        .filter(|(a, b)| a < b)
        .map(|(a, b)| &fig[a..b + "</svg>".len()]);
    place(svg, caption(fig), figs)
}

/// 單字圖開頭的 `data-illustration` 沒有值，HTML 認、XML 不認，resvg 整張畫不出來：補成空字串
pub(crate) fn xml_mark(svg: &str) -> String {
    match svg.trim_start().strip_prefix("<svg data-illustration") {
        Some(rest) if !rest.starts_with('=') => format!("<svg data-illustration=\"\"{rest}"),
        _ => svg.into(),
    }
}

/// 沒包 `<figure>` 的 SVG（英語聽力頁的單字圖 `<svg data-illustration>`）：圖說用它自己的 `<title>`
fn bare_svg(svg: &str, figs: &mut Vec<String>) -> String {
    let title = svg.find("<title").and_then(|a| {
        let t = &svg[a..];
        let (from, to) = (t.find('>')? + 1, t.find("</title>")?);
        (from <= to).then(|| unescape(t[from..to].trim()))
    });
    let cap = match title.filter(|t| !t.is_empty() && !t.contains('<')) {
        Some(t) => format!("（圖：{t}）"),
        None => "（圖）".into(),
    };
    place(Some(svg), cap, figs)
}

/// 圖用的九個顏色，照 [`THEME`] 的順序
type Ink = [u32; THEME.len()];

/// 網站存頁前（wiki runner 的 wiki_svg_theme.py）把圖的顏色換成 Quartz 的主題變數，網頁有定義所以看得到；
/// App 沒有這些變數（手機 WebView 算成沒顏色、電腦版 resvg 不認 var()），線和字就不見了。
/// 右邊是淺色那欄的顏色（同 wiki_svg_theme.py 的 HEX_TO_VAR）；深色主題用 [`dark_ink`]
const THEME: [(&str, u32); 9] = [
    (
        "color-mix(in srgb, var(--light) 94%, var(--dark))",
        0xf1eded,
    ),
    ("color-mix(in srgb, var(--gray) 55%, var(--dark))", 0x8f8f8f),
    ("var(--light)", 0xfaf8f8),
    ("var(--darkgray)", 0x4e4e4e),
    ("var(--dark)", 0x2b2b2b),
    ("var(--lightgray)", 0xe5e5e5),
    ("var(--gray)", 0xb8b8b8),
    ("var(--secondary)", 0x284b63),
    ("var(--tertiary)", 0x84a59d),
];

/// 深色主題的那九個顏色：底、字、線照 App 的主題，藍和綠同網站的深色（看不清楚就往字色靠）
fn dark_ink(t: &Tokens) -> Ink {
    let gray = mix(t.line, t.muted, 0.5);
    let on = |c| readable(c, t.fg, &[t.bg]);
    [
        mix(t.fg, t.bg, 0.94),
        mix(t.fg, gray, 0.55),
        t.bg,
        on(mix(t.fg, t.muted, 0.4)),
        t.fg,
        t.line,
        gray,
        on(0x7b97aa),
        on(0x84a59d),
    ]
}

/// 一個顏色寫成 CSS：第幾個、半透明的帶透明度
fn css(ink: &Ink, i: usize, alpha: Option<f32>) -> String {
    match alpha {
        None => format!("#{:06x}", ink[i]),
        Some(a) => format!("rgba({},{a})", rgb3(ink[i])),
    }
}

fn rgb3(c: u32) -> String {
    format!("{},{},{}", c >> 16 & 0xff, c >> 8 & 0xff, c & 0xff)
}

/// 頁裡的圖在電腦版怎麼畫：深色主題、顏色都是主題變數的照 App 的顏色，其他換回淺色墊白
pub fn fig_svg(svg: &str, t: &Tokens) -> String {
    if !(t.dark && themed(svg)) {
        return white_back(&unvar(svg));
    }
    let ink = dark_ink(t);
    let svg = paint(svg, |i, a| css(&ink, i, a));
    let Some((root, rest)) = svg.split_once('>') else {
        return svg;
    };
    // 沒寫顏色的字和線、currentColor 預設是黑的
    let mut own = String::new();
    for name in ["fill", "color"] {
        if attr(root, name).is_none() && !root.contains(&format!("{name}:")) {
            own.push_str(&format!(" {name}=\"#{:06x}\"", t.fg));
        }
    }
    let root = root.replacen("<svg", &format!("<svg{own}"), 1);
    back(&format!("{root}>{rest}"), &format!("#{:06x}", t.bg))
}

/// 頁裡的圖在手機的頁面裡怎麼寫：(圖, 跟著主題換色嗎)。跟著換的顏色寫成 [`fig_css`] 定的變數
pub fn fig_html(svg: &str) -> (String, bool) {
    if !themed(svg) {
        return (unvar(svg), false);
    }
    let var = |i, a| match a {
        None => format!("rgb(var(--f{i}))"),
        Some(a) => format!("rgba(var(--f{i}),{a})"),
    };
    (paint(svg, var), true)
}

/// 手機頁面裡 `.fig.own` 的樣式：九個顏色；深色主題連底和沒寫顏色的字一起換
pub fn fig_css(t: &Tokens) -> String {
    let (ink, own) = if t.dark {
        let own = format!(
            "background:#{:06x};color:#{1:06x};fill:#{1:06x};",
            t.bg, t.fg
        );
        (dark_ink(t), own)
    } else {
        (THEME.map(|(_, c)| c), String::new())
    };
    let vars: String = (ink.iter().enumerate())
        .map(|(i, c)| format!("--f{i}:{};", rgb3(*c)))
        .collect();
    format!(".fig.own{{{own}{vars}}}")
}

/// 顏色全是主題變數或 currentColor 的圖：有一個寫死的就不算，那種是照淺底配的
fn themed(svg: &str) -> bool {
    if svg.contains("data-illustration")
        || !(svg.contains("var(--") || svg.contains("currentColor"))
    {
        return false;
    }
    let plain = unvar(svg);
    if plain.contains("var(--") || plain.contains("color-mix(") {
        return false;
    }
    let names = [
        "fill",
        "stroke",
        "stop-color",
        "flood-color",
        "lighting-color",
        "color",
    ];
    names.iter().all(|name| {
        svg.match_indices(name).all(|(i, _)| {
            let word = |c: char| c.is_alphanumeric() || c == '-';
            let tail = svg[i + name.len()..].trim_start();
            if svg[..i].ends_with(word) || !tail.starts_with(['=', ':']) {
                return true;
            }
            let v = tail[1..].trim_start_matches([' ', '"', '\'']);
            let ok = [
                "none",
                "var(--",
                "color-mix(",
                "url(",
                "currentColor",
                "inherit",
                "transparent",
            ];
            ok.iter().any(|k| v.starts_with(k))
        })
    })
}

/// 換回淺色
pub(crate) fn unvar(svg: &str) -> String {
    let light = THEME.map(|(_, c)| c);
    paint(svg, |i, a| css(&light, i, a))
}

/// 把主題變數換成 `ink` 給的顏色：半透明的 `color-mix(in srgb, <變數> N%, transparent)` 帶透明度，其他照 [`THEME`]
fn paint(svg: &str, ink: impl Fn(usize, Option<f32>) -> String) -> String {
    if !svg.contains("var(--") {
        return svg.into();
    }
    let mut s = svg.to_string();
    for (i, (var, _)) in THEME.iter().enumerate() {
        let head = format!("color-mix(in srgb, {var} ");
        // 一個一個看，接到新字串（不在原字串裡換：每換一次後面整段要搬）
        // 混別的顏色（不是 transparent）的照抄，留給下面整串換
        let mut out = String::with_capacity(s.len());
        let mut rest = s.as_str();
        while let Some(k) = rest.find(&head) {
            out.push_str(&rest[..k]);
            let tail = &rest[k + head.len()..];
            // 百分比只看前 16 個字（33.33333 這種也夠）：沒有 % 的長串不會每個都掃到結尾
            let pct = tail.bytes().take(16).position(|c| c == b'%').and_then(|n| {
                let p = tail[..n].trim().parse::<f32>().ok()?;
                tail[n..].starts_with("%, transparent)").then_some((n, p))
            });
            match pct {
                Some((n, p)) => {
                    let a = (p / 100.).clamp(0., 1.);
                    out.push_str(&ink(i, Some(a)));
                    rest = &tail[n + "%, transparent)".len()..];
                }
                None => {
                    out.push_str(&head);
                    rest = tail;
                }
            }
        }
        out.push_str(rest);
        s = out;
    }
    for (i, (var, _)) in THEME.iter().enumerate() {
        s = s.replace(var, &ink(i, None));
    }
    s
}

fn place(svg: Option<&str>, cap: String, figs: &mut Vec<String>) -> String {
    match svg {
        Some(svg) if figs.len() < MAX_FIGS && safe_svg(svg) => {
            figs.push(xml_mark(svg));
            let alt = escape_text(cap.trim_start_matches('（').trim_end_matches('）'));
            format!("\n\n![{alt}]({FIG_URL}{})\n\n{cap}", figs.len() - 1)
        }
        _ => cap,
    }
}

fn strip_html(s: &str, figs: &mut Vec<String>, audio: &HashMap<String, Option<String>>) -> String {
    let s = replace_tag(s, "<a class=\"src-anchor\"", "</a>", |_, _| String::new());
    // 後端 audio 的鍵是原稿裡的 src 原字（反跳脫前）
    let play = |src: Option<&str>| match src.and_then(|k| audio.get(k)?.as_deref()) {
        Some(u) if crate::audio::linkable(u) => Some(format!("{}{u}", crate::audio::AUDIO_URL)),
        _ => None,
    };
    let s = replace_tag(&s, "<audio", "</audio>", |_, t| {
        play(attr(t, "src")).map_or_else(String::new, |u| format!("[▶ 朗讀](<{u}>)"))
    });
    // 單字沒剪好音檔（空的 span、檔不在）：跟網頁一樣退回念那個字（表格那格裡 span 前面的字）
    let s = replace_tag(&s, "<span class=\"say\"", "</span>", |before, t| {
        // 從那格開頭、或同一格前一個 ▶ 連結（`>)` 收尾）後面算起
        let cell = before.rfind(['|', '\n']).map_or(0, |i| i + 1);
        let word = before[cell.max(before.rfind(">)").map_or(0, |i| i + 2))..].trim();
        let say = format!("{}{}", crate::audio::SAY_URL, pct(word));
        play(attr(t, "data-src"))
            .or_else(|| crate::audio::say_text(&say).map(|_| say))
            .map_or_else(String::new, |u| format!("[▶](<{u}>)"))
    });
    let s = replace_tag(&s, "<details class=\"imgzoom\"", "</details>", |_, _| {
        String::new()
    });
    let s = replace_tag(&s, "<figure", "</figure>", |_, f| figure(f, figs));
    // 只認聽力頁的 data-illustration：內文提到 `<svg>`（沒收尾）時 replace_tag 會丟掉後文（審查 1ee1561）
    let s = replace_tag(&s, "<svg data-illustration", "</svg>", |_, svg| {
        bare_svg(svg, figs)
    });
    line_svgs(&s, figs)
}

/// 舊頁裡沒包 `<figure>` 的 SVG（wiki runner 直接寫進頁的數線、流程圖，網站照畫）：
/// 只認頂格一行開頭（縮排的 markdown 當程式碼）、`</svg>` 收尾前沒有空行、沒有巢狀的；
/// 內文中間提到 `<svg>`、沒收尾的都不動
fn line_svgs(s: &str, figs: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut from, mut at) = (0, 0);
    // 下一個 `</svg>` 的結尾：記住重用，很多個 `<svg` 也只掃一遍（同「很多沒收尾的」那條測試）
    let mut close = 0;
    while let Some(k) = s[at..].find("<svg") {
        let i = at + k;
        at = i + "<svg".len();
        if !(i == 0 || s[..i].ends_with('\n')) || !s[at..].starts_with([' ', '\t', '\r', '\n', '>'])
        {
            continue;
        }
        if close < at {
            match s[at..].find("</svg>") {
                Some(j) => close = at + j + "</svg>".len(),
                None => break,
            }
        }
        // 收尾前有空行：這段裡別的 `<svg` 也一樣收不到，跳到空行後面
        let mut line = i;
        let blank = s[i..close].split_inclusive('\n').find_map(|l| {
            line += l.len();
            l.trim().is_empty().then_some(line)
        });
        if let Some(b) = blank {
            at = b;
            continue;
        }
        // 巢狀的 svg：第一個 </svg> 是裡面那張的，整段當文字留著（不畫半張、不留半截標籤）
        if s[at..close].contains("<svg") {
            at = close;
            continue;
        }
        out.push_str(&s[from..i]);
        out.push_str(&bare_svg(&s[i..close], figs));
        (from, at) = (close, close);
    }
    out.push_str(&s[from..]);
    out
}

/// markdown 連結文字裡要跳脫的字
pub(crate) fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '[' | ']' | '\\' | '*' | '_' | '`' | '<' | '>') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn links(s: &str, targets: &HashMap<String, Option<String>>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("[[") {
        let Some(j) = rest[i + 2..].find("]]") else {
            break;
        };
        let inner = &rest[i + 2..i + 2 + j];
        // 一個連結不跨行；跨行的當一般文字
        if inner.contains('\n') {
            out.push_str(&rest[..i + 2]);
            rest = &rest[i + 2..];
            continue;
        }
        let embed = rest[..i].ends_with('!');
        out.push_str(&rest[..if embed { i - 1 } else { i }]);
        let (target_part, alias) = match inner.split_once('|') {
            Some((t, a)) => (t, Some(a)),
            None => (inner, None),
        };
        let target = target_part.split('#').next().unwrap_or("").trim();
        let shown = escape_text(alias.unwrap_or(target_part).trim());
        match targets.get(target).and_then(|s| s.as_deref()) {
            Some(slug) if !embed => {
                // <> 包起來，slug 有空白、括號也不會斷；slug 裡不會有 < > 換行（後端正規化過），有就不連
                if slug.contains(['<', '>', '\n']) {
                    out.push_str(&shown);
                } else {
                    out.push_str(&format!("[{shown}](<wiki:{slug}>)"));
                }
            }
            _ => out.push_str(&shown),
        }
        rest = &rest[i + 2 + j + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：對不到的節整行不見、代號沒檢查、標題裡的 ] 把連結弄斷、沒有課也改了內文 → 紅
    #[test]
    fn 動手試放在那一節標題底下() {
        let md = "# 整流電路\n\n前言\n\n## 濾波\n\n內文\n";
        let p: Page = serde_json::from_str(
            r#"{"slug":"a","title":"整流電路","markdown":"","headings":[
            {"level":1,"text":"整流電路","anchor":"top"},{"level":2,"text":"濾波","anchor":"lv"}],
            "tries":[{"example":"rect-bridge","title":"橋式[整流]","anchor":"lv"},
            {"example":"rect-half","title":"半波","anchor":"改名了"},{"example":"../x","title":"壞的"}]}"#,
        )
        .unwrap();
        let out = with_tries(md, &p.headings, &p.tries);
        assert_eq!(
            out,
            "# 整流電路\n\n[動手試：半波](<try:rect-half>)\n\n\n前言\n\n## 濾波\n\n\
             [動手試：橋式整流](<try:rect-bridge>)\n\n\n內文\n"
        );
        // 多的不是標題：小節照樣對得到
        assert_eq!(sections(&out).len(), sections(md).len());
        assert_eq!(with_tries(md, &p.headings, &[]), md);
        assert_eq!(try_id("try:rect-half"), Some("rect-half"));
        for bad in ["try:", "try:a/b", "wiki:a", "rect-half"] {
            assert_eq!(try_id(bad), None);
        }
    }

    fn t() -> HashMap<String, Option<String>> {
        HashMap::from([
            ("均線".to_owned(), Some("財經投資/技術分析/均線".to_owned())),
            ("RSI".to_owned(), Some("財經投資/rsi".to_owned())),
            ("不存在".to_owned(), None),
        ])
    }

    #[test]
    fn hit_says_where_and_reads_clean() {
        let hit = |path: &str, snippet: &str| Hit {
            path: path.into(),
            slug: None,
            title: None,
            snippet: Some(snippet.into()),
        };
        let pages: BTreeMap<String, Entry> =
            [("health/sleep-smarter", "聰明睡眠"), ("health", " ")]
                .map(|(k, t)| {
                    let e = Entry {
                        title: t.into(),
                        ..Entry::default()
                    };
                    (k.to_owned(), e)
                })
                .into();
        let h = hit("health/sleep-smarter/synthesis.md", "");
        assert_eq!(h.place(Some(&pages)).unwrap(), "health › 聰明睡眠");
        assert_eq!(h.place(None).unwrap(), "health › sleep-smarter");
        // 書自己的首頁寫它在哪個分類，不把自己再寫一次
        let own = hit("health/sleep-smarter/index.md", "");
        assert_eq!(own.place(None).unwrap(), "health");
        assert_eq!(hit("index.md", "").place(None), None);

        let clean = |s: &str| hit("a.md", s).excerpt();
        assert_eq!(
            clean("建議。  ## 它不是壞人 > 皮質醇 **已經** 變成話題").unwrap(),
            "建議。 它不是壞人 皮質醇 已經 變成話題"
        );
        assert_eq!(
            clean("上限 200 毫克 ([英國 NHS](https://www.nhs.uk/preg…").unwrap(),
            "上限 200 毫克 (英國 NHS"
        );
        assert_eq!(clean("當 a > b 時").unwrap(), "當 a > b 時");
        assert_eq!(clean("C# 和 #標籤").unwrap(), "C# 和 #標籤");
        assert_eq!(clean("## >"), None);
        // 摘要從公式中間切開：真的從正式站拿到的樣子
        assert_eq!(
            clean(r"的 vin。 $$ -v_1 + v_{in} = 0 $$ $$ v_{in} = R_F\, i $$ 第二步，$i_d$ 是 $\frac{V}{R}$，付 $20 $$ \fra").unwrap(),
            "的 vin。 −v₁ + vᵢₙ = 0 v_in = R_F i 第二步，i_d 是 …，付 $20 …"
        );
        assert_eq!(
            clean(r"…k\Omega}$$ 第三步： $$i_d = \frac{v_i}{r_d+R} = \frac{0.1\sin").unwrap(),
            "… 第三步： …"
        );
        // 前半條沒有指令、程式碼裡的 $$：後面的字都要在
        assert_eq!(
            clean("+ v_{in} = 0 $$ 第二步，後面的字 $$ x = 1 $$ 完").unwrap(),
            "+ v_{in} = 0 第二步，後面的字 x = 1 完"
        );
        assert_eq!(
            clean("用 `$$` 取得行程編號，後面還有字").unwrap(),
            "用 $$ 取得行程編號，後面還有字"
        );
    }

    #[test]
    fn 驗收那行_沒驗收過不寫() {
        let d = |v: serde_json::Value| {
            let page = serde_json::json!({"slug": "a", "title": "a", "markdown": "", "depth": v});
            serde_json::from_value::<Page>(page).unwrap().depth
        };
        assert_eq!(d(serde_json::Value::Null), None);
        assert_eq!(d(serde_json::json!("壞的")), None);
        let x = d(serde_json::json!({"asked": 10, "correct": 8, "missed": ["為什麼", "何時"], "at": "x", "state": "writing"}))
            .unwrap();
        assert_eq!(x.line().as_deref(), Some("驗收答對 8/10 題，補寫中"));
        assert_eq!(x.missed_label().as_deref(), Some("答不出的 2 題"));
        let x = d(serde_json::json!({"asked": 5, "correct": 5, "missed": null, "state": "ok"}))
            .unwrap();
        assert_eq!(
            (x.line().as_deref(), x.missed_label()),
            (Some("驗收答對 5/5 題"), None)
        );
        let x =
            d(serde_json::json!({"asked": 5, "correct": 4, "missed": ["q"], "state": "rewritten"}))
                .unwrap();
        assert_eq!(x.missed_label().as_deref(), Some("上次答不出的 1 題"));
        // 答對的不會比問的多
        let x = d(serde_json::json!({"asked": 5, "correct": 9, "state": "ok"})).unwrap();
        assert_eq!(x.line().as_deref(), Some("驗收答對 5/5 題"));
        assert_eq!(Depth::default().line(), None);
    }

    #[test]
    fn 連結先看一眼_只拿開頭那段的字() {
        let t = HashMap::from([
            ("shrinkage".to_owned(), Some("財經/shrinkage".to_owned())),
            ("沒有這頁".to_owned(), None),
        ]);
        let o = |md: &str| opening(md, &t);
        assert_eq!(
            o("\n**均線**是一段時間的平均價，見 [[shrinkage|收縮]]、[[沒有這頁]]。 <a class=\"src-anchor\" data-q=\"q\">↗</a>\n第二行接著。\n\n## 定義\n不該出現"),
            "均線是一段時間的平均價，見 收縮、沒有這頁。第二行接著。"
        );
        // 開頭就是小標題、圖、表格、程式碼：找第一段有字的
        assert_eq!(
            o("## 是什麼\n![圖](a.png)![x](b.png)\n| a | b |\n|---|---|\n```mermaid\ngraph TD\n```\n> [!note] 提醒\n> 先看這句\nand this\n## 下一節\n不要"),
            "and this"
        );
        // 頁首的提醒跳過；整頁只有引用才用它
        assert_eq!(o("> ⚠️ 適用對象：成人。\n\n定義在這。"), "定義在這。");
        assert_eq!(o("> [!note] 提醒\n> 先看這句"), "先看這句");
        assert_eq!(o("one\ntwo $x_1$"), "one two x₁");
        assert_eq!(o(""), "");
        let long = o(&"字".repeat(500_000));
        assert_eq!(long.chars().count(), PEEK + 1);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn 開頭跟頁名一樣的標題拿掉() {
        let page = |title: &str, md: &str, first: &str| {
            let mut p: Page = serde_json::from_value(serde_json::json!({
                "slug": "a", "title": title, "markdown": md,
                "headings": [{"level": 1, "text": first, "anchor": "t"}, {"level": 2, "text": "定義", "anchor": "d"}],
            }))
            .unwrap();
            p.drop_title();
            (p.markdown, p.headings.len())
        };
        assert_eq!(
            page("譜半徑", "\n# 譜半徑 \r\n\r\n前言\n\n## 定義\n", "譜半徑"),
            ("前言\n\n## 定義\n".into(), 1)
        );
        // 不一樣的、只是開頭像的、不在第一行的都留著
        for (title, md) in [
            ("索引", "# QuarkTech Wiki 索引\n\n文"),
            ("譜", "# 譜半徑\n"),
            ("譜半徑", "前言\n\n# 譜半徑\n"),
            ("譜半徑", "## 譜半徑\n"),
        ] {
            assert_eq!(page(title, md, "別的"), (md.to_owned(), 2), "{md}");
        }
        assert_eq!(page("譜半徑", "# 譜半徑", "譜半徑").0, "");
    }

    #[test]
    fn 內嵌圖墊白底_左上角照_viewbox_單字圖不動() {
        let back = |x: &str, y: &str| {
            format!("<rect x=\"{x}\" y=\"{y}\" width=\"100%\" height=\"100%\" fill=\"#fff\"/>")
        };
        let svg = r#"<svg aria-label="a > b" viewBox="-12.5 -3 40 20"><g/></svg>"#;
        let got = white_back(svg);
        assert_eq!(
            got,
            svg.replacen("><g/>", &format!(">{}<g/>", back("-12.5", "-3")), 1)
        );
        assert!(safe_svg(&got));
        assert_eq!(
            white_back("<svg><g/></svg>"),
            format!("<svg>{}<g/></svg>", back("0", "0"))
        );
        for same in [
            r#"<svg data-illustration viewBox="0 0 9 9"><g/></svg>"#,
            "<svg/>",
            "<svg",
        ] {
            assert_eq!(white_back(same), same);
        }
    }

    #[test]
    fn 很多沒收尾的_and_不會慢() {
        // 每個 & 往後找 ; 只看 10 個字：沒有 ; 的長串不能變成每個 & 都掃到結尾（二次方）
        let svg = format!("<svg>{}</svg>", "&".repeat(MAX_SVG - 20));
        let t = std::time::Instant::now();
        assert!(safe_svg(&svg));
        assert!(
            t.elapsed() < std::time::Duration::from_millis(1500), // 偵錯版約 0.3 秒，二次方時約 5 秒
            "{:?}",
            t.elapsed()
        );
        assert_eq!(unescape("a&amp;b&#x41;&lt"), "a&bA&lt");
        // 直接給 unescape 一百萬個 &：線性一下就好，二次方要掃 5×10¹¹ 個位元組，
        // CI 的 Linux 機器再快也過不了（256 KB 那個在快機器上擋不住舊寫法，審查 92e2a33 時）
        let t = std::time::Instant::now();
        assert_eq!(unescape(&"&".repeat(1 << 20)).len(), 1 << 20);
        assert!(
            t.elapsed() < std::time::Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
        // unvar 也一樣：很多沒有 % 的開頭、很多要換的半透明，都不能每個掃（或搬）到結尾
        for one in [
            "color-mix(in srgb, var(--dark) ",
            "color-mix(in srgb, var(--dark) 5%, transparent)",
        ] {
            let svg = one.repeat(MAX_SVG / one.len());
            let t = std::time::Instant::now();
            let out = unvar(&svg);
            assert!(
                t.elapsed() < std::time::Duration::from_millis(1500),
                "{:?}",
                t.elapsed()
            );
            assert!(!out.contains("var(--"));
        }
        // 行首裸 SVG：一長行很多 `<svg `、很多段收不到（空行隔開、最後才有 </svg>），都不能每個掃到結尾
        let mut s = format!("x{}", "<svg ".repeat(1 << 18));
        s.push_str(&"<svg \n\n".repeat(1 << 17));
        s.push_str("</svg>");
        let t = std::time::Instant::now();
        let mut figs = vec![];
        assert_eq!(line_svgs(&s, &mut figs), s);
        assert!(
            figs.is_empty() && t.elapsed() < std::time::Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
    }

    #[test]
    fn 深色主題照_app_的顏色畫圖_寫死顏色的照舊墊白() {
        let t = |k: &str| &crate::look::themes().iter().find(|t| t.key == k).unwrap().t;
        let (dark, light) = (t("nook-dark"), t("nook-light"));
        let (bg, fg) = (format!("#{:06x}", dark.bg), format!("#{:06x}", dark.fg));
        let own = concat!(
            "<svg viewBox=\"0 0 9 9\"><g fill=\"none\" stroke=\"var(--dark)\"/>",
            "<rect style=\"fill:color-mix(in srgb, var(--secondary) 10%, transparent)\"/>",
            "<path marker-end=\"url(#a)\" fill-opacity=\"0.5\"/></svg>"
        );
        let s = fig_svg(own, dark);
        assert!(
            s.contains(&format!("height=\"100%\" fill=\"{bg}\"/>")),
            "{s}"
        );
        assert!(
            s.contains(&format!("<svg fill=\"{fg}\" color=\"{fg}\" viewBox")),
            "{s}"
        );
        assert!(s.contains(&format!("stroke=\"{fg}\"")), "{s}");
        assert!(!s.contains("var(") && !s.contains("#fff\""), "{s}");
        assert_eq!(fig_svg(own, light), white_back(&unvar(own)));
        // 手機：同一份 HTML，換主題只換 CSS
        let (h, yes) = fig_html(own);
        assert!(yes && h.contains("stroke=\"rgb(var(--f4))\""), "{h}");
        assert!(h.contains("fill:rgba(var(--f7),0.1)"), "{h}");
        assert!(fig_css(dark).contains(&format!("background:{bg};color:{fg};fill:{fg};--f0:")));
        assert!(fig_css(light).starts_with(".fig.own{--f0:241,237,237;"));
        // currentColor 的也跟著換；有寫死的、認不得的變數、單字圖、沒寫顏色的不換
        assert!(themed("<svg><g stroke=\"currentColor\"/></svg>"));
        for no in [
            "<svg><g fill=\"var(--dark)\"/><g fill=\"#fff\"/></svg>",
            "<svg><g style=\"stroke:var(--dark);fill: white\"/></svg>",
            "<svg><g fill=\"var(--dark)\" stroke=\"var(--other)\"/></svg>",
            "<svg data-illustration=\"1\"><g fill=\"var(--dark)\"/></svg>",
            "<svg><text>1</text></svg>",
        ] {
            assert!(!themed(no), "{no}");
            assert_eq!(fig_svg(no, dark), white_back(&unvar(no)));
            assert_eq!(fig_html(no), (unvar(no), false));
        }
        // 每一組深色主題：字、藍、綠在底色上都看得清楚
        for p in crate::look::themes().iter().filter(|p| p.t.dark) {
            for i in [3, 7, 8] {
                let c = dark_ink(&p.t)[i];
                assert_eq!(readable(c, p.t.fg, &[p.t.bg]), c, "{} {i}", p.key);
            }
        }
    }

    #[test]
    fn 網站換成主題變數的圖_換回淺色() {
        // 正式站〈互斥或與同位〉的邏輯閘圖就是這樣存的（wiki_svg_theme.py 換過）
        let md = concat!(
            "<figure><svg viewBox=\"0 0 9 9\"><circle r=\"4\" style=\"stroke:var(--dark);fill:none\"/>",
            "<rect style=\"fill:color-mix(in srgb, var(--light) 94%, var(--dark))\"/>",
            "<rect style=\"fill:color-mix(in srgb, var(--secondary) 10%, transparent)\"/>",
            "<text style=\"fill:var(--darkgray);stroke:var(--other)\">x</text></svg>",
            "<figcaption>閘</figcaption></figure>"
        );
        let (_, figs, _) = prepare(md, &HashMap::new(), &HashMap::new());
        assert!(safe_svg(&figs[0]));
        let f = &unvar(&figs[0]);
        assert!(f.contains("stroke:#2b2b2b;fill:none"), "{f}");
        assert!(f.contains("fill:#f1eded"), "{f}");
        assert!(f.contains("fill:rgba(40,75,99,0.1)"), "{f}");
        assert!(f.contains("fill:#4e4e4e;stroke:var(--other)"), "{f}");
        assert!(safe_svg(f));
        assert_eq!(unvar("<svg><g/></svg>"), "<svg><g/></svg>");
        // 同一個變數先出現混別色的、後面才是透明的：後面那個也要換到（審查 66b13d1）
        let two = unvar(concat!(
            "<svg><rect style=\"fill:color-mix(in srgb, var(--light) 94%, var(--dark))\"/>",
            "<rect style=\"fill:color-mix(in srgb, var(--light) 50%, transparent)\"/></svg>"
        ));
        assert!(two.contains("fill:#f1eded"), "{two}");
        assert!(two.contains("fill:rgba(250,248,248,0.5)"), "{two}");
        // 百分比帶很多位小數也要換（審查 92e2a33：33.33333% 超過原本看的 8 個字）
        let third = unvar(
            "<svg><g fill=\"color-mix(in srgb, var(--dark) 33.33333%, transparent)\"/></svg>",
        );
        assert!(third.contains("fill=\"rgba(43,43,43,0.3333"), "{third}");
        assert!(!two.contains("var(--"), "{two}");
    }

    #[test]
    fn 圖放大到字跟內文一樣大_單字圖和mermaid不動() {
        assert_eq!(
            roomy("<svg viewBox=\"0 0 400 500\" role=\"img\"><g/></svg>"),
            "<svg width=\"560\" height=\"700\" viewBox=\"0 0 400 500\" role=\"img\"><g/></svg>"
        );
        // 原本寫的寬高換掉，不留兩份
        let got = roomy(
            "<svg width=\"100%\" height=\"50\" viewBox=\"0,0,100,50\"><rect width=\"9\"/></svg>",
        );
        assert!(
            got.starts_with("<svg width=\"140\" height=\"70\" viewBox="),
            "{got}"
        );
        assert!(
            got.ends_with("><rect width=\"9\"/></svg>") && !got.contains('%'),
            "{got}"
        );
        for same in [
            "<svg><g/></svg>",
            "<svg viewBox=\"0 0 0 0\"></svg>",
            "<svg data-illustration=\"x\" viewBox=\"0 0 9 9\"></svg>",
            "<svg id=\"nook-mermaid-0\" viewBox=\"0 0 9 9\"></svg>",
        ] {
            assert_eq!(roomy(same), same);
        }
    }

    #[test]
    fn mermaid_畫成圖_過白名單_畫不出來留原始碼() {
        let none = HashMap::new();
        let srcs = [
            "flowchart LR\n  A[讀書] --> B{懂了?}\n  B -->|是| C[寫筆記]\n  B -->|否| A",
            "graph TD\n  x --> y",
            "sequenceDiagram\n  Alice->>Bob: 你好\n  Bob-->>Alice: 收到",
            "stateDiagram-v2\n  [*] --> 待辦\n  待辦 --> 完成\n  完成 --> [*]",
            "classDiagram\n  class 書 {\n    +String 名字\n    +讀()\n  }\n  書 <|-- 電子書",
            "erDiagram\n  讀者 ||--o{ 劃線 : 寫",
            // 會用到別種顏色的：外框、便條、啟動條、迴圈、標色的箭頭、表的欄位
            "flowchart LR\n A[甲] -->|標| B{乙}\n subgraph 組\n C((丙)) -.-> D[(丁)]\n end\n B ==> C",
            "sequenceDiagram\n participant A as 甲\n A->>B: 問\n activate B\n Note over A,B: 註\n B-->>A: 答\n loop 每天\n A->>A: 想\n end\n alt 好\n A->>B: x\n else 壞\n A->>B: y\n end",
            "stateDiagram-v2\n [*] --> S1\n S1 --> S2: 走\n state S3 {\n a --> b\n }\n S2 --> S3\n note right of S1: 註\n S3 --> [*]",
            "classDiagram\n A <|-- B\n A : +int x\n A : f()\n note for A \"註\"",
            "erDiagram\n A ||--o{ B : has\n A { int id\n string n }",
        ];
        for (n, src) in srcs.iter().enumerate() {
            let (md, figs, _) =
                prepare(&format!("前\n\n```mermaid\n{src}\n```\n\n後"), &none, &none);
            assert_eq!(figs.len(), 1, "{src}\n{md}");
            assert!(
                md.contains("](nook-fig:0)") && md.contains("前") && md.contains("後"),
                "{md}"
            );
            assert!(!md.contains("```"), "{md}");
            // 顏色全跟主題走（一個寫死的都不剩）、每張圖自己的 id（同頁多張不撞）
            assert!(
                themed(&figs[0]) && !figs[0].contains("\"#"),
                "{n} {}",
                figs[0]
            );
            assert!(figs[0].contains("id=\"nook-mermaid-0\""), "{n}");
            // 每段字的字型第一個都要有中文（Windows 缺字會抓到手寫體）
            assert!(
                figs[0].contains(FIG_FONTS) && !figs[0].contains("trebuchet"),
                "{src}"
            );
        }
        // 作者自己指定顏色的：照淺色畫、墊白
        let (_, figs, _) = prepare(
            "```mermaid\nflowchart LR\n A --> B\n style A fill:#fdd\n```\n",
            &none,
            &none,
        );
        assert!(
            figs[0].contains("#FFDDDD") && !themed(&figs[0]),
            "{}",
            figs[0]
        );
        // 後端不收的種類、壞掉的語法、沒收尾：照原樣留原始碼
        for md in [
            "```mermaid\npie\n  \"a\": 1\n```\n",
            "```mermaid\nflowchart LR\n  A -->\n```\n",
            "```mermaid\nflowchart LR\n  A --> B\n",
            "```rust\nflowchart LR\n```\n",
        ] {
            let (got, figs, _) = prepare(md, &none, &none);
            assert!(figs.is_empty() && got == md, "{md:?} → {got:?}");
        }
    }

    // mutation：拿掉 unloop、只收沒字的線 → 畫不出來，紅；動到引號裡的箭頭、好幾段的線 → 紅
    #[test]
    fn mermaid_流程圖連回自己的線畫得出來() {
        for line in [
            "S --> S",
            "S[\"更新\"] -- \"狀態變了，對下一列再呼叫\" --> S;",
            "S -->|再試| S",
            "S -.-> S",
            "S ==> S",
            "S --> S[\"更新\"]",
            "S-->S",
            "S-.->S;",
            "read-file --> read-file",
            "a.b[\"讀 & 寫\"] --> a.b:::x",
        ] {
            let src = format!("flowchart TD\n  A --> S\n  {line}\n  S --> B");
            let got = mermaid(&format!("```mermaid\n{src}\n```"), 0, MERMAID_ONE);
            assert!(
                got.is_some_and(|(svg, _)| svg.contains("回到自己")),
                "{line}"
            );
        }
        for same in [
            "A --> B\n",
            "  S --> B --> S\n",
            "S1 --> S\n",
            "S[\"a --> S\"]\n",
            "%% S --> S\n",
            // 代號前半段一樣，不是同一格
            "read-file --> read-buf\n",
            "read --> read-file\n",
            "a.b --> a.c\n",
            "主-1 --> 主-2\n",
            "S & T --> S\n",
            "S --> S & T\n",
        ] {
            assert_eq!(unloop(same), same);
        }
    }

    // mutation：拿掉 soften → 畫不出來，紅；不換回來 → 圖上看不到原本的字，紅
    #[test]
    fn mermaid_流程圖的字有程式符號也畫得出來() {
        for (label, seen) in [
            ("p->next", "p-&gt;next"),
            ("a && b", "a &amp;&amp; b"),
            ("a &lt; b", "a ＜ b"),
            ("b &amp;&amp; c", "b &amp;&amp; c"),
            ("x<<1", "x＜＜1"),
            ("printf(\\n)", "printf(＼n)"),
        ] {
            for line in [
                format!("S[\"{label}\"] --> B"),
                format!("S -->|\"{label}\"| B"),
                format!("S -- \"{label}\" --> B"),
            ] {
                let got = mermaid(
                    &format!("```mermaid\nflowchart TD\n  {line}\n```"),
                    0,
                    MERMAID_ONE,
                );
                let svg = got.unwrap_or_else(|| panic!("{line}")).0;
                assert!(svg.contains(seen) && safe_svg(&svg), "{line}");
            }
        }
        assert_eq!(
            wrap_labels("A[\\字\\] --> B[/x>0/]\n")
                .matches('\\')
                .count(),
            2
        );
        for from in ["S", "S:::hot"] {
            let src = format!("stateDiagram-v2\n  {from} --> T: cnt > 0\n  T --> S");
            let got = mermaid(&format!("```mermaid\n{src}\n```"), 0, MERMAID_ONE);
            assert!(got.is_some_and(|(svg, _)| svg.contains("cnt &gt; 0") && safe_svg(&svg)));
        }
    }

    // mutation：少算一個字、句讀放行首、拆英文字、動到線上的字 → 紅
    #[test]
    fn mermaid_一格的字先斷行() {
        for (src, want) in [
            // 剛好 12 個字不動，13 個字才斷
            ("A[一二三四五六七八九十甲乙]", "A[一二三四五六七八九十甲乙]"),
            (
                "A[一二三四五六七八九十甲乙丙]",
                "A[一二三四五六七八九十甲乙<br/>丙]",
            ),
            // 句讀不放行首、開頭括號不放行尾、英文字不拆
            (
                "A[\"一二三四五六七八九十甲乙，丙\"]",
                "A[\"一二三四五六七八九十甲<br/>乙，丙\"]",
            ),
            (
                "A(一二三四五六七八九十甲（丙）)",
                "A(一二三四五六七八九十甲<br/>（丙）)",
            ),
            (
                "A{一二三四五六七 Kubernetes 部署}",
                "A{一二三四五六七<br/>Kubernetes 部署}",
            ),
            (
                "A[一二三四五六七八九十 AᵀAx]",
                "A[一二三四五六七八九十<br/>AᵀAx]",
            ),
            // 本來就有的 <br> 留著、全形空白換掉
            ("A[\"甲<br>乙　丙<br />丁\"]", "A[\"甲<br/>乙 丙<br/>丁\"]"),
            // 線上的字不動；引號裡的括號是字；同一行好幾格
            (
                "A -->|一二三四五六七八九十甲乙丙丁（[戊]| B([\"甲[1]\"]) --> C[(乙)]",
                "A -->|一二三四五六七八九十甲乙丙丁（[戊]| B([\"甲[1]\"]) --> C[(乙)]",
            ),
            (
                "A -->|[一二三四五六七八九十甲乙丙丁]| B",
                "A -->|[一二三四五六七八九十甲乙丙丁]| B",
            ),
            // 沒收尾的照抄
            ("A[甲\nB|乙\nC[\"丙", "A[甲\nB|乙\nC[\"丙"),
        ] {
            assert_eq!(wrap_labels(src), want);
        }
    }

    // mutation：沒先斷行、只斷有引號的、全形空白沒換 → 留原始碼，紅
    #[test]
    fn mermaid_中文長字的流程圖畫得出來() {
        let none = HashMap::new();
        for src in [
            "flowchart LR\n  S[內部文件／API／外部來源與各種資料] --> A[資料攝取]",
            "flowchart TD\n  A[\"① 查帳：每樣都有秤、有記？作弊有沒有做錯？\"] -->|過門檻| B{\"超過哪一級門檻？要不要通知值班的人來看\"}",
            "flowchart LR\n  subgraph H[host：你用的 AI 應用（Claude Code、桌面 app、Cowork）]\n    M[模型]\n  end\n  M --> R[(專案資料夾)]",
            "flowchart LR\n  A[認出霍納氏綜合徵了] --> B[MODEL-DRIVEN DESIGN]",
            "flowchart TD\n  A1[\"Phase A ①　PS 初步支撐<br/>第一次嘗試　必然失敗\"] --> B[乙]",
        ] {
            let (_, figs, _) = prepare(&format!("```mermaid\n{src}\n```\n"), &none, &none);
            assert_eq!(figs.len(), 1, "{src}");
        }
    }

    // mutation：不改直排、短的也改、直排更寬還換 → 紅
    #[test]
    fn mermaid_橫排太寬改直排() {
        let chain = |dir: &str, n: usize| {
            let mut s = format!("flowchart {dir}\n");
            for i in 0..n {
                s += &format!("  a{i}[第幾步要做什麼] --> a{}[下一步]\n", i + 1);
            }
            let (svg, _) = mermaid(&format!("```mermaid\n{s}```"), 0, MERMAID_ONE).unwrap();
            svg
        };
        let lr = chain("LR", 3);
        assert!(svg_width(&lr) > svg_width(&chain("TD", 3)), "三格還是橫的");
        for dir in ["LR", "RL"] {
            assert_eq!(chain(dir, 10), chain("TD", 10), "{dir} 十格改直排");
        }
        // 一格接很多格：直排更寬，照原樣
        let fan = |dir: &str| {
            let mut s = format!("flowchart {dir}\n");
            for i in 0..12 {
                s += &format!("  a[起點] -->|一二三四五六七八九十甲乙| b{i}[終] --> c{i}[終終終終終終終終終終終終] --> d{i}[終終終終終終終終終終終終] --> e{i}[終終終終終終終終終終終終]\n");
            }
            let (svg, _) = mermaid(&format!("```mermaid\n{s}```"), 0, MERMAID_ONE).unwrap();
            svg_width(&svg)
        };
        assert!(fan("LR") > WIDE && fan("LR") < fan("TD"));
    }

    /// 對抗輸入（資安審查 4d6fc0a）：在 2MB 堆疊的執行緒上畫，不能爆堆疊、不能 panic、要在時間內回來；
    /// catch_unwind 擋不住堆疊溢位，這裡爆了整個測試程式會掛掉
    #[test]
    fn mermaid_對抗輸入_2mb堆疊不爆_有時間上限() {
        let run = || {
            let none = HashMap::new();
            let fence = |src: &str| format!("```mermaid\n{src}\n```\n");
            let mut cases: Vec<(&str, String)> = Vec::new();
            // 深層巢狀 subgraph（塞到 16KB 上限附近）
            let (mut open, mut close) = (String::from("flowchart TD\n"), String::new());
            let mut d = 0;
            while open.len() + close.len() + 32 < MAX_MERMAID {
                open += &format!("subgraph s{d}\n");
                close += "end\n";
                d += 1;
            }
            cases.push(("巢狀 subgraph", format!("{open}x\n{close}")));
            // 上千節點的鏈
            let mut chain = String::from("flowchart LR\n");
            for i in 0..1200 {
                chain += &format!("n{i}-->n{}\n", i + 1);
            }
            cases.push(("千節點鏈", chain));
            // 超長標籤
            cases.push((
                "超長標籤",
                format!("flowchart LR\nA[\"{}\"] --> B", "長".repeat(5000)),
            ));
            // 時序圖深層巢狀 loop
            let (mut open, mut close) = (String::from("sequenceDiagram\n"), String::new());
            while open.len() + close.len() + 32 < MAX_MERMAID {
                open += "loop x\n";
                close += "end\n";
            }
            cases.push(("巢狀 loop", format!("{open}A->>B: hi\n{close}")));
            for (name, src) in &cases {
                assert!(src.len() <= MAX_MERMAID, "{name} {}", src.len());
                let t = std::time::Instant::now();
                let (_, figs, _) = prepare(&fence(src), &none, &none);
                let ms = t.elapsed().as_millis();
                eprintln!(
                    "{name}：{} byte，{ms} ms，{}",
                    src.len(),
                    if figs.is_empty() {
                        "留原始碼"
                    } else {
                        "畫成圖"
                    }
                );
                assert!(figs.iter().all(|f| safe_svg(f)), "{name}");
                assert!(ms < 4000, "{name} 花了 {ms} ms");
            }
            // 一頁 30 張大圖：最多 MAX_FIGS 張，總時間有上限（5 秒＋最後一張的 2 秒）
            let page: String = (0..30).map(|_| fence(&cases[1].1)).collect();
            let t = std::time::Instant::now();
            let (_, figs, _) = prepare(&page, &none, &none);
            let ms = t.elapsed().as_millis();
            eprintln!("一頁 30 張千節點鏈：畫了 {} 張，{ms} ms", figs.len());
            assert!(
                figs.len() <= MAX_FIGS && ms < 9000,
                "{} 張 {ms} ms",
                figs.len()
            );
        };
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(run)
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn 連結照後端解的換() {
        let md =
            "看 [[均線]]、[[RSI#背離|背離]]、[[不存在]]、[[沒列]]，還有 ![[圖.png]]、![[均線]]。";
        assert_eq!(
            prepare(md, &t(), &Default::default()).0,
            "看 [均線](<wiki:財經投資/技術分析/均線>)、[背離](<wiki:財經投資/rsi>)、不存在、沒列，還有 圖.png、均線。"
        );
    }

    #[test]
    fn 程式碼區塊和跨行不碰() {
        let md = "```\n[[均線]] <audio src=x></audio>\n```\n[[均\n線]] [[均線]]";
        assert_eq!(
            prepare(md, &t(), &Default::default()).0,
            "```\n[[均線]] <audio src=x></audio>\n```\n[[均\n線]] [均線](<wiki:財經投資/技術分析/均線>)"
        );
    }

    #[test]
    fn 畫不了的內嵌拿掉() {
        let md = concat!(
            "一句話<a class=\"src-anchor\" data-q=\"x\">↗</a>。\n",
            "<audio src=\"/wiki/a.mp3#t=1,2\" controls></audio>\n",
            "<figure><svg><text>1</text></svg><figcaption>均線 <b>交叉</b></figcaption></figure>\n",
            "<details class=\"imgzoom\"><summary>放大</summary><img src=\"x\"></details>\n",
            "<figure>沒有收尾"
        );
        let (got, figs, _) = prepare(md, &t(), &Default::default());
        assert_eq!(
            got,
            "一句話。\n\n\n\n![圖：均線 交叉](nook-fig:0)\n\n（圖：均線 交叉）\n\n"
        );
        assert_eq!(figs, vec!["<svg><text>1</text></svg>".to_string()]);
    }

    #[test]
    fn 朗讀和單字發音換成音檔連結_沒檔的單字改念字_朗讀解不出的拿掉() {
        let md = concat!(
            "<audio controls src=\"say/t-1-2.mp3#t=1,2\"></audio>\n",
            "| go <span class=\"say\" data-src=\"say/go.mp3\"></span> |\n",
            "| look up <span class=\"say\"></span> | v. |\n",
            "| 早 <span class=\"say\" data-src=\"x.mp3\"></span> |\n",
            "| <span class=\"say\"></span> |\n",
            "| go <span class=\"say\" data-src=\"say/go.mp3\"></span> went <span class=\"say\"></span> |\n",
            "<audio src=\"x.mp3\"></audio><audio src=\"y.mp3\"></audio><audio src=\"z.mp3\"></audio>"
        );
        let audio: HashMap<String, Option<String>> = [
            (
                "say/t-1-2.mp3#t=1,2",
                Some("/wiki/財經/say/t-1-2.mp3#t=1,2"),
            ),
            ("say/go.mp3", Some("/static/go.mp3")),
            ("x.mp3", None),
            ("y.mp3", Some("https://e.com/y.mp3")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.map(str::to_string)))
        .collect();
        assert_eq!(
            prepare(md, &t(), &audio).0,
            concat!(
                "[▶ 朗讀](<audio:/wiki/財經/say/t-1-2.mp3#t=1,2>)\n",
                "| go [▶](<audio:/static/go.mp3>) |\n",
                "| look up [▶](<say:look%20up>) | v. |\n",
                "| 早 [▶](<say:%E6%97%A9>) |\n",
                "|  |\n",
                "| go [▶](<audio:/static/go.mp3>) went [▶](<say:went>) |\n",
            )
        );
    }

    #[test]
    fn svg_白名單() {
        let ok = [
            r##"<svg viewBox="0 0 10 10"><defs><marker id="a"/></defs><path d="M0 0" marker-end="url(#a)"/></svg>"##,
            r##"<svg><use xlink:href="#a"/><use href = '#b'/><text>S&amp;P 一個 on 字 button</text></svg>"##,
            r#"<svg><rdf:RDF/><circle r="1" fill="red"/></svg>"#,
            r#"<svg><metadata><rdf:RDF><cc:Work><dc:title>甲</dc:title><dcterms:created>2026</dcterms:created></cc:Work></rdf:RDF></metadata></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink='http://www.w3.org/1999/xlink'><metadata xmlns:rdf = "http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:cc="http://creativecommons.org/ns#"><rdf:RDF/></metadata><text>xmlns 這個字</text></svg>"#,
            r#"<svg><text>i &lt; MIN_ELEMENTS or MAX &lt;	i, MIN &lt;= i</text></svg>"#,
            r##"<svg><filter id="t"><feTurbulence baseFrequency=".9"/><feColorMatrix values="0"/></filter><rect filter="url(#t)"/></svg>"##,
            r##"<svg><rect fill="url( '#g' )" style="mask:url(#m)"/></svg>"##,
        ];
        for s in ok {
            assert!(safe_svg(s), "{s}");
        }
        let bad = [
            r#"<svg><script>x</script></svg>"#,
            r#"<svg><foreignObject/></svg>"#,
            r##"<svg><filter id="f"><feImage href="#a"/></filter></svg>"##,
            r#"<svg><image href="x.png"/></svg>"#,
            r#"<svg onload="x()"></svg>"#,
            r#"<svg><rect/ONCLICK = "x"></svg>"#,
            r#"<svg><a href="https://x">a</a></svg>"#,
            r#"<svg><use href="https://x/y.svg#a"/></svg>"#,
            r#"<svg><use xlink:href=/etc/x /></svg>"#,
            r#"<svg><rect fill="url(data:x)"/></svg>"#,
            r#"<svg><rect fill="url(https://x/a.svg#g)"/></svg>"#,
            r#"<svg><rect style="mask: URL( 'x.svg#m')"/></svg>"#,
            r#"<svg><set to="java&#9;script:x"/></svg>"#,
            r#"<svg><rect style="mask:url&lpar;https://x/m.svg)"/></svg>"#,
            r#"<svg><a href="java&Tab;script&colon;x">a</a></svg>"#,
            r#"<svg><rect style="fill:u\72l(https://x)"/></svg>"#,
            r#"<svg style="background-image:image-set('https://x' 1x)"></svg>"#,
            // 資安審查要的樣本（手機 Wiki 頁嵌 WebView，只靠這一道）
            r#"<svg><a><animate attributeName="href" to="javascript:x"/></a></svg>"#,
            r#"<svg><set attributeName="href" to="java&Tab;script&colon;x"/></svg>"#,
            r#"<svg><style>@import url(//x/a.css);</style></svg>"#,
            // XInclude：就算 href 是圖內 #id 也不畫（資安審查 6356）
            r##"<svg><xi:include href="#a"/></svg>"##,
            r#"<svg><XI:include/></svg>"#,
            r#"<svg></xi:fallback></svg>"#,
            r##"<svg xmlns:foo="http://www.w3.org/2001/XInclude"><foo:include href="#a"/></svg>"##,
            r##"<svg><x:include href="#a"/></svg>"##,
            r#"<svg><foo:bar/></svg>"#,
            r#"<svg><rdf:include/></svg>"#,
            // 命名空間釘死（資安審查 #829）：rdf 綁 XHTML、rdf 綁 SVG、別的前綴、大小寫、entity、同一元素多個、沒引號
            r#"<svg><rdf:script xmlns:rdf="http://www.w3.org/1999/xhtml">x</rdf:script></svg>"#,
            r#"<svg xmlns:dc="http://www.w3.org/1999/xhtml"><dc:iframe/></svg>"#,
            r#"<svg><rdf:script xmlns:rdf="http://www.w3.org/2000/svg">x</rdf:script></svg>"#,
            r#"<svg xmlns:foo="http://www.w3.org/2000/svg"></svg>"#,
            r#"<svg xmlns="http://www.w3.org/1999/xhtml"></svg>"#,
            r#"<svg xmlns:rdf="http://www.w3.org/1999/02/22-RDF-syntax-ns#"></svg>"#,
            r#"<svg XmLnS:rdf="http://www.w3.org/1999/xhtml"></svg>"#,
            r#"<svg xmlns:rdf="http://www.w3.org/1999/&#120;html"></svg>"#,
            r#"<svg xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:rdf="http://www.w3.org/1999/xhtml"></svg>"#,
            r#"<svg xmlns=http://www.w3.org/2000/svg></svg>"#,
            r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink"#,
            r#"<svg xmlns:a="http://www.w3.org/2001/&#88;Include"><a:b/></svg>"#,
            r#"<svg xmlns:a="http://www.w3.org/2001/&#x58;INCLUDE"><a:b/></svg>"#,
            r#"<!DOCTYPE svg [<!ENTITY e SYSTEM "file:///etc/passwd">]><svg>&e;</svg>"#,
            r#"<svg><!DOCTYPE svg></svg>"#,
            r#"<svg><!ENTITY e SYSTEM "https://x/a"></svg>"#,
            r#"<svg><rect fill="url(//x/a.svg#g)"/></svg>"#,
            r#"<svg><rect style="fill:url('\6a avascript:x')"/></svg>"#,
            r#"<svg><rect fill="u&#114l(https://x)"/></svg>"#,
            r#"<svg style="background:image&#45set('https://x' 1x)"></svg>"#,
            r#"<svg><text>&#106;avascript:x</text></svg>"#,
            r#"<svg>&lt;style&gt;</svg>"#,
            r#"<svg><g>沒收尾"#,
            r#"<div><svg></svg></div>"#,
            r#"<svg><g></p></g></svg>"#,
            r#"<svg></ span></svg>"#,
            r#"<svg></ xi:include></svg>"#,
            r#"<svg>&lt; x &lt;script></svg>"#,
            r#"<svg><!-- 沒收尾</svg>"#,
            r#"<svg><![CDATA[x]]></svg>"#,
            r#"<svg><?xml x?></svg>"#,
        ];
        for s in bad {
            assert!(!safe_svg(s), "{s} 應該擋");
        }
        assert!(!safe_svg(&format!("<svg>{}</svg>", "a".repeat(MAX_SVG))));
        assert!(safe_svg(r#"<svg><!-- 註解 --><g></g></svg>"#));
        let uses = |n: usize| format!("<svg>{}</svg>", r##"<use href="#a"/>"##.repeat(n));
        assert!(safe_svg(&uses(MAX_USE)));
        assert!(!safe_svg(&uses(MAX_USE + 1)));
        // 不安全的只留圖說
        let md = r#"<figure><svg onload="x"></svg><figcaption>甲</figcaption></figure>"#;
        assert_eq!(
            prepare(md, &t(), &Default::default()),
            ("（圖：甲）".to_string(), vec![], vec![])
        );
        // 沒包 figure 的單字圖（英語聽力頁）：圖說用 <title>；不安全的一樣只留圖說
        let ok = r#"<svg data-illustration viewBox="0 0 480 300" role="img"><title id="a">intriguing：吊起好奇心 &amp; 興趣</title><desc>兩人</desc><rect width="480" height="300"/></svg>"#;
        let (got, figs, _) = prepare(
            &format!("詞\n\n{ok}\n\n<svg data-illustration><image href=\"https://x\"/></svg>"),
            &t(),
            &Default::default(),
        );
        // 沒有值的屬性 XML 不認，補成空字串（不補 resvg 整張畫不出來）
        let xml = ok.replacen("illustration ", "illustration=\"\" ", 1);
        assert_eq!(xml_mark(&xml), xml);
        assert_eq!(figs, vec![xml]);
        assert_eq!(
            got,
            "詞\n\n\n\n![圖：intriguing：吊起好奇心 & 興趣](nook-fig:0)\n\n（圖：intriguing：吊起好奇心 & 興趣）\n\n（圖）"
        );
        // 內文提到 <svg> 沒收尾，後文要留著（審查 1ee1561）
        let (got, figs, _) = prepare("用 <svg> 畫圖\n\n後文還在", &t(), &Default::default());
        assert!(figs.is_empty() && got.contains("後文還在"), "{got}");
        // 舊頁行首的裸 SVG（多行、後面一行斜體圖說）：照畫，圖說用 <title>
        let svg = "<svg viewBox=\"0 0 9 9\" role=\"img\" aria-labelledby=\"n-title\">\n<title id=\"n-title\">數線</title><g><text>i &lt; MIN</text></g>\n</svg>";
        let (got, figs, _) = prepare(
            &format!("- 在範圍外：`i < MIN`\n\n{svg}\n\n*圖說：上下兩條*\n\n<svg><g/></svg>\n"),
            &t(),
            &Default::default(),
        );
        assert_eq!(figs, vec![svg.to_string(), "<svg><g/></svg>".to_string()]);
        assert!(
            got.contains("![圖：數線](nook-fig:0)\n\n（圖：數線）\n\n*圖說：上下兩條*")
                && got.contains("![圖](nook-fig:1)")
                && !got.contains("<svg"),
            "{got}"
        );
        // 不在行首、縮排（markdown 的程式碼）、沒收尾、收尾前有空行、巢狀、<svgx>：都當內文留著
        for md in [
            "前文 <svg><g/></svg> 後文",
            "    <svg><g/></svg>",
            "  <svg><g/></svg>",
            "<svg> 是向量圖\n\n後文",
            "<svg viewBox=\"0 0 9 9\">\n\n說明</svg>",
            "<svg><svg><g/></svg></svg>",
            "<svgx>\n</svg>",
        ] {
            let (got, figs, _) = prepare(md, &t(), &Default::default());
            assert!(figs.is_empty() && got.contains("svg"), "{md} → {got}");
        }
    }

    #[test]
    fn k線圖換成區塊再切出來() {
        let md = concat!(
            "前面 [[均線]]\n",
            "<div class=\"wiki-chart\" data-chart=\"kline\" data-payload=\"{&quot;title&quot;:&quot;A&amp;B [[x]]&quot;}\" role=\"img\"></div>\n",
            "後面\n",
            "<div class=\"wiki-chart\" data-chart=\"Bad\" data-payload=\"{}\"></div>\n",
            "<div class=\"wiki-chart\" data-chart=\"kline\" data-payload=\"{&quot;title&quot;:&quot;```&quot;}\"></div>\n",
            "```\n<div class=\"wiki-chart\" data-chart=\"kline\" data-payload=\"{}\"></div>\n```\n",
        );
        let (out, ..) = prepare(md, &t(), &Default::default());
        // payload 裡的 [[x]] 不被當連結換掉
        assert!(out.contains("\n```wiki-chart kline\n{\"title\":\"A&B [[x]]\"}\n```\n"));
        // 種類不對、payload 有 ```（會把區塊提前關掉）都只留一行說明
        assert_eq!(out.matches("（圖：請在網頁看）").count(), 2);
        let b = blocks(&out);
        assert_eq!(
            b[1],
            Block::Chart {
                kind: "kline",
                payload: "{\"title\":\"A&B [[x]]\"}"
            }
        );
        assert!(matches!(b[0], Block::Md(s) if s.starts_with("前面 [均線]")));
        // 原本就在程式碼區塊裡的不算圖
        assert_eq!(
            b.iter()
                .filter(|x| matches!(x, Block::Chart { .. }))
                .count(),
            1
        );
        assert!(matches!(b.last(), Some(Block::Md(s)) if s.contains("```\n<div")));
        assert_eq!(blocks("只有字\n"), vec![Block::Md("只有字\n")]);
    }

    #[test]
    fn 照標題切段() {
        let md = "前言\n## 均線 ##\n內容\n```\n# 不是標題\n```\n### [黃金交叉](<wiki:a>) 與 *死亡*\n尾\n#沒空白\n";
        let s = sections(md);
        let heads: Vec<_> = s.iter().map(|x| (x.level, x.title.as_str())).collect();
        assert_eq!(heads, vec![(0, ""), (2, "均線"), (3, "黃金交叉 與 死亡")]);
        assert_eq!(s.iter().map(|x| x.md.as_str()).collect::<String>(), md);
        assert!(s[1].md.contains("# 不是標題"));
        // 沒有前言就不留空的第一段
        assert_eq!(sections("# A\nx\n")[0].title, "A");
        assert_eq!(sections("").len(), 1);
        assert_eq!(plain(r"a\_b\*c"), "a_b*c");
        assert_eq!(plain("[均線](<wiki:a(b)>) 用法"), "均線 用法");
        // 括號、識別字的底線是內容；連結的字裡可以有括號
        assert_eq!(
            plain("[0,1] 之間，見 [區間 [0,1]](u) 和 [b](v)"),
            "[0,1] 之間，見 區間 [0,1] 和 b"
        );
        assert_eq!(
            plain("`mt76_probe`、mt76_init、`_x*`、_斜體_、__粗__"),
            "mt76_probe、mt76_init、_x*、斜體、粗"
        );
        // 沒有成對的底線是名字的一部分
        assert_eq!(plain("__ieee80211_x 和 foo_"), "__ieee80211_x 和 foo_");
        // 收尾要一樣長，也不能夾在字中間
        assert_eq!(plain("__x_"), "__x_");
        assert_eq!(plain("_foo a_b"), "_foo a_b");
        assert_eq!(plain("__init__、_a_b_ 和 __x"), "init、a_b 和 __x");
    }

    #[test]
    fn 很長的字切成小塊_接回去一字不差() {
        let para = "這是一段很長的內文。".repeat(40) + "\n\n"; // 約 1.2 KB
                                                               // 表格、程式碼裡的空行不切；清單只切在兩條之間
        let list = "- 甲\n\n- 乙\n\n1. 丙\n\n| a |\n|---|\n\n";
        let code = "```\nfn a() {}\n\nfn b() {}\n```\n\n";
        let md = [&para, &para, &para, list, code, &para, &para, &para].concat();
        let got = cut(&md);
        assert_eq!(got.concat(), md);
        let heads: Vec<_> = got
            .iter()
            .map(|c| c.chars().take(3).collect::<String>())
            .collect();
        assert_eq!(heads, ["這是一", "- 乙"]);
        let table = format!("{}{code}", "| a |\n|---|\n\n> 引用\n\n".repeat(200));
        assert_eq!(cut(&table), [table.as_str()]);
        assert_eq!(cut(""), [""]);
    }

    #[test]
    fn 長清單切在兩條之間_編號接得上才切() {
        let many = |f: &dyn Fn(usize) -> String| (1..=60).map(f).collect::<String>();
        let text = "這是清單裡的一條，寫得比較長。".repeat(5);
        let numbered = many(&|n| format!("{n}. {text}\n   - 裡面的\n"));
        let got = cut(&numbered);
        assert_eq!(got.concat(), numbered);
        assert!(got.len() > 3);
        assert!(got.iter().all(|c| in_list(c) && c.contains("。\n   - ")));
        let dots = many(&|_| format!("- {text}\n\n"));
        assert!(cut(&dots).len() > 3);
        // 全寫 1. 的畫出來是 1、2、3…，切開會從 1 重來
        let ones = many(&|_| format!("1. {text}\n"));
        assert_eq!(cut(&ones), [ones.as_str()]);
        // 換成另一個清單、分隔線、程式碼裡的不算同一個清單
        let mixed = many(&|n| format!("{} {text}\n", ["-", "*"][n % 2]));
        assert_eq!(cut(&mixed), [mixed.as_str()]);
        let code = format!("- 甲\n\n```\n{}```\n", many(&|_| format!("- {text}\n")));
        assert_eq!(cut(&code), [code.as_str()]);
        assert!(!in_list("* * *\n") && !in_list("**粗體** 開頭") && !in_list("2026 年"));
    }

    #[test]
    fn 估高度的字數_連結的網址不算() {
        assert_eq!(extent("中文ab\n\n第二行"), (6., 2.));
        assert_eq!(extent("句子[↗](book:4#q=very%20long)尾"), (4.5, 1.));
        assert_eq!(extent("沒關的](x"), (3., 1.));
    }

    #[test]
    fn 別名裡的符號跳脫() {
        let md = "[[均線|[a]*b*]]";
        assert_eq!(
            prepare(md, &t(), &Default::default()).0,
            "[\\[a\\]\\*b\\*](<wiki:財經投資/技術分析/均線>)"
        );
    }

    #[test]
    fn 頁名放進路徑() {
        assert_eq!(slug_path("").unwrap(), "index");
        assert_eq!(slug_path("/").unwrap(), "index");
        assert_eq!(slug_path("a/b c").unwrap(), "a/b%20c");
        assert_eq!(slug_path("均線").unwrap(), "%E5%9D%87%E7%B7%9A");
        for bad in ["a//b", "a/../b", "./a", "a/.."] {
            assert!(slug_path(bad).is_err(), "{bad}");
        }
        assert_eq!(link_slug("wiki:a/b"), Some("a/b"));
        assert_eq!(link_slug("https://x"), None);
    }

    #[test]
    fn contentindex_解成資料夾樹() {
        let json = r#"{"pages": [
            {"slug": "", "title": "首頁", "tags": [], "minutes": null, "modified": null},
            {"slug": "遊戲", "title": "遊戲", "tags": [], "minutes": 3},
            {"slug": "遊戲/歧路旅人2/概念/角色與職業/盜賊", "file": "遊戲/歧路旅人2/概念/角色與職業/盜賊.md",
                "title": "盜賊", "tags": ["遊戲", "遊戲/角色與職業"], "minutes": 1, "modified": "2026-10-24T20:48:07.000Z"},
            {"slug": "遊戲/歧路旅人2/概念/角色與職業/index", "title": "角色與職業"},
            {"slug": "遊戲/第10章", "title": "第10章"},
            {"slug": "遊戲/第2章", "title": "第2章", "tags": null},
            {"slug": "交易室/覆盤/2026-08-27-a", "title": "2026-08-27 a"},
            {"slug": "交易室/覆盤/2026-09-04-b", "title": "2026-09-04 b"},
            {"slug": "tags/遊戲", "title": "遊戲"}
        ]}"#;
        let pages = parse_index(json.as_bytes(), 10_000).unwrap();
        assert!(pages.contains_key("") && pages.contains_key("遊戲/歧路旅人2/概念/角色與職業"));
        assert_eq!(
            pages["遊戲/歧路旅人2/概念/角色與職業/盜賊"],
            Entry {
                title: "盜賊".into(),
                tags: vec!["遊戲".into(), "遊戲/角色與職業".into()],
                file: "遊戲/歧路旅人2/概念/角色與職業/盜賊.md".into(),
                minutes: 1,
                day: Some("2026-10-24".into()),
            }
        );
        let t = tree(&pages);
        // 首頁、tags 不放；資料夾在前
        let top: Vec<_> = t.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(top, vec!["交易室", "遊戲"]);
        let game = &t[1];
        assert!(game.page && game.folder());
        let kids: Vec<_> = game.children.iter().map(|n| n.title.as_str()).collect();
        // 資料夾在前（沒有 index 用那段 slug），數字照大小
        assert_eq!(kids, vec!["歧路旅人2", "第2章", "第10章"]);
        assert!(!game.children[0].page);
        let job = &game.children[0].children[0].children[0];
        assert_eq!((job.title.as_str(), job.page), ("角色與職業", true));
        assert_eq!(job.children[0].slug, "遊戲/歧路旅人2/概念/角色與職業/盜賊");
        // 覆盤新的在前
        let retro: Vec<_> = t[0].children[0]
            .children
            .iter()
            .map(|n| n.title.as_str())
            .collect();
        assert_eq!(retro, vec!["2026-09-04 b", "2026-08-27 a"]);
        assert_eq!(ancestors("a/b/c"), vec!["a", "a/b"]);
        assert!(ancestors("a").is_empty());
        assert!(matches!(
            parse_index(json.as_bytes(), 100),
            Err(ApiError::TooLarge(100))
        ));
        // 剛好等於上限不算超過
        assert!(parse_index(json.as_bytes(), json.len() as u64).is_ok());
        assert_eq!(pages["遊戲"].minutes, 3);
        assert_eq!(pages[""].minutes, 0);
        // 舊的 contentIndex 格式（沒有 pages）不當成空樹
        assert!(matches!(
            parse_index(r#"{"index": {"title": "首頁"}}"#.as_bytes(), 10_000),
            Err(ApiError::Parse(_))
        ));
    }

    #[test]
    fn 閱讀時間照_reading_time_算() {
        assert_eq!(reading_minutes(""), 0);
        assert_eq!(reading_minutes("  hello world  "), 1);
        // 中文一字一個，標點、空白不算；「go,」算一個字
        let zh = "盜賊是職業。".repeat(40); // 200 字
        assert_eq!(reading_minutes(&zh), 1);
        assert_eq!(reading_minutes(&format!("{zh}多")), 2);
        assert_eq!(reading_minutes(&"go, ".repeat(201)), 2);
        assert_eq!(reading_minutes(&"go, ".repeat(200)), 1);
        // 英文貼著中文：英文那段算一個
        assert_eq!(reading_minutes(&"AI工程".repeat(66)), 1); // 66×3 = 198
        assert_eq!(reading_minutes(&"AI工程".repeat(67)), 2); // 201
    }

    #[test]
    fn frontmatter_的_tags_和日期() {
        let p: Page = serde_json::from_str(
            r##"{"slug":"a","title":"A","markdown":"","frontmatter":
                {"title":"盜賊","ingested_at":"2026-10-15","tags":["遊戲","#遊戲/角色與職業","遊戲",3]}}"##,
        )
        .unwrap();
        assert_eq!(p.tags(), vec!["遊戲", "遊戲/角色與職業", "3"]);
        assert_eq!(p.date().as_deref(), Some("2026-10-15"));
        let p: Page = serde_json::from_str(
            r#"{"slug":"a","title":"A","markdown":"","frontmatter":
                {"tag":"a, #b ,","date":"2026-01-02T03:04:05","ingested_at":"2026-10-15","updated":"昨天"}}"#,
        )
        .unwrap();
        assert_eq!(p.tags(), vec!["a", "b"]);
        // updated 不是日期，跳過；date 比 ingested_at 優先
        assert_eq!(p.date().as_deref(), Some("2026-01-02"));
        let p: Page = serde_json::from_str(r#"{"slug":"a","title":"A","markdown":""}"#).unwrap();
        assert!(p.tags().is_empty() && p.date().is_none());
        // 後端給了網頁那行的 modified 就用它，不看 frontmatter
        let p: Page = serde_json::from_str(
            r#"{"slug":"a","title":"A","markdown":"","modified":"2026-10-24T20:48:07.000Z","minutes":2,
                "frontmatter":{"date":"2026-01-02"}}"#,
        )
        .unwrap();
        assert_eq!(
            (p.date().as_deref(), p.minutes),
            (Some("2026-10-24"), Some(2))
        );
        let p: Page = serde_json::from_str(
            r#"{"slug":"a","title":"A","markdown":"","modified":null,"frontmatter":{"date":"2026-01-02"}}"#,
        )
        .unwrap();
        assert_eq!(p.date().as_deref(), Some("2026-01-02"));
    }

    #[test]
    fn 核對標示_舊頁和不完整的不標() {
        let of = |fm: &str| {
            let p = format!(r#"{{"slug":"a","title":"A","markdown":"","frontmatter":{fm}}}"#);
            serde_json::from_str::<Page>(&p).unwrap().checked()
        };
        for (fm, want) in [
            (r#"{"check":"tool","verified_by":null}"#, Some("程式檢查過")),
            (
                r#"{"check":"role","verified_by":"fact-checker"}"#,
                Some("查核員核過（自報）"),
            ),
            (
                r#"{"check":"role","verified_by":"teacher-korean"}"#,
                Some("老師核過（自報）"),
            ),
            (
                r#"{"check":"role","verified_by":"librarian"}"#,
                Some("圖書館員核過（自報）"),
            ),
            (r#"{"check":"role","verified_by":null}"#, None),
            (r#"{"verified_by":"fact-checker"}"#, None),
            ("{}", None),
        ] {
            assert_eq!(of(fm).as_deref(), want, "{fm}");
        }
    }

    #[test]
    fn 站內圖照原稿資料夾找_外站和跳出去的不收() {
        let md = concat!(
            "![K 線：MA20 跌破 MA60](2026-09-04-3413-京鼎-kline.png)\n",
            "![a](<sub dir/a b.JPG> \"標題\") ![b](../上層.webp) ![c](./c.gif)\n",
            "![重複](2026-09-04-3413-京鼎-kline.png) ![x](https://e.com/x.png) ![y](/abs.png)\n",
            "![z](../../../../跳出去.png) ![svg](a.svg) ![q](a.png?x=1) ![p](%E5%9C%96.png)\n",
            "![圖](nook-fig:0) <img src=\"https://e.com/y.png\">\n",
            "```\n![code](in-code.png)\n```\n",
        );
        let got: Vec<_> = images(md, "交易室/覆盤")
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        assert_eq!(
            got,
            vec![
                "/wiki/交易室/覆盤/2026-09-04-3413-京鼎-kline.png",
                "/wiki/交易室/覆盤/sub dir/a b.JPG",
                "/wiki/交易室/上層.webp",
                "/wiki/交易室/覆盤/c.gif",
                "/wiki/交易室/覆盤/圖.png",
            ]
        );
        assert_eq!(images(md, "交易室/覆盤")[1].0, "sub dir/a b.JPG");
        // 首頁那層
        assert_eq!(images("![a](a.png)", "")[0].1, "/wiki/a.png");
        let many: String = (0..30).map(|i| format!("![a](a{i}.png)")).collect();
        assert_eq!(images(&many, "").len(), MAX_IMGS);
    }

    #[test]
    fn 站內圖換成編號_別的照原文() {
        let md = "甲 ![a](a.png) ![b](<b c.png> \"標題\") ![x](https://e.com/a.png) [連結](a.png)\n```\n![a](a.png)\n```\n![a](a.png)";
        assert_eq!(
            mark_images(md, &images(md, "")),
            "甲 ![a](nook-img:0) ![b](<nook-img:1> \"標題\") ![x](https://e.com/a.png) [連結](a.png)\n```\n![a](a.png)\n```\n![a](nook-img:0)"
        );
        // 網址裡又有一張圖：不能疊在一起（審查 5c7357b，原本會 panic）
        for md in [
            "![a](x![b](a.png) ![c](a.png)",
            "![a](<x![b](a.png> ![c](a.png)",
        ] {
            let list = images(md, "");
            assert_eq!(list.len(), 2, "{list:?}");
            assert!(mark_images(md, &list).ends_with("![c](nook-img:1)"));
        }
    }

    #[test]
    fn 沒寫的頁不說打不開() {
        assert!(!page_note(&ApiError::Http(404)).starts_with("打不開"));
        let refused = ApiError::Refused(404, "x".into());
        assert_eq!(page_note(&refused), page_note(&ApiError::Http(404)));
        assert_eq!(
            page_note(&ApiError::Http(500)),
            "打不開這頁：伺服器回 HTTP 500"
        );
    }

    #[test]
    fn 搜尋結果開哪頁() {
        let h: Hit = serde_json::from_str(r#"{"path":"財經投資/均線.md","content":"x"}"#).unwrap();
        assert_eq!((h.target(), h.label()), ("財經投資/均線", "財經投資/均線"));
        let h: Hit = serde_json::from_str(r#"{"path":"a.md","slug":"a-1","title":"甲"}"#).unwrap();
        assert_eq!((h.target(), h.label()), ("a-1", "甲"));
    }

    // mutation：整頁都換 → 外站圖、句子裡提到的、程式碼裡的也變成點了沒反應的連結
    #[test]
    fn 頁裡的圖包成連結_別的圖不動() {
        let md = "前\n\n![圖：a](b)](nook-fig:0)\n\n（圖說）\n![站內](/x.png)\n字 ![圖](nook-fig:1)\n![圖](nook-fig:x)";
        assert_eq!(
            fig_links(md),
            "前\n\n[![圖：a](b)](nook-fig:0)](nook-fig:0)\n\n（圖說）\n![站內](/x.png)\n字 ![圖](nook-fig:1)\n![圖](nook-fig:x)"
        );
        assert_eq!(
            fig_links("![AI 畫的](../ai-7c.webp)\n![外站](https://a.b/c.png)\n句中 ![a](b.png)\n```\n![a](b.png)\n```"),
            "[![AI 畫的](../ai-7c.webp)](nook-big:../ai-7c.webp)\n![外站](https://a.b/c.png)\n句中 ![a](b.png)\n```\n![a](b.png)\n```"
        );
        assert_eq!(fig_links("沒有圖"), "沒有圖");
    }
}
