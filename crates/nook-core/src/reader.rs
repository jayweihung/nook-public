//! 閱讀器頁面（web/reader.html）和 App 之間的規則，桌面和 Android 共用（設計 1215-0040）：
//! 開書網址、bridge 訊息白名單、`/book/<id>` 怎麼回、進度和劃線存回後端的格式。
//! 只有這一份：nook-desktop（`web/mod.rs`、`library.rs`、`main.rs`）和 nook-jni 都用這裡的。

use std::path::PathBuf;

use crate::api::{
    new_client_id, utc_now, Annotation, AnnotationEdit, BookLinks, Bookmark, Client, NewAnnotation,
    NewBookmark, Progress,
};
use crate::cache::{parse_id, BookCache, BookKind};
use crate::place::{self, Keep};

/// 頁面的 CSP，跟 web/reader.html 的 `<meta http-equiv>` 一樣；兩邊要一起改。不加 'wasm-unsafe-eval'、'unsafe-eval'。
pub const CSP: &str = "default-src 'self'; script-src 'self'; connect-src 'self'; worker-src 'self'; frame-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; font-src 'self' data:; media-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// `/book/` 回應的 CSP：被當成頁面打開也什麼都跑不了（審查意見 ①）
pub const BOOK_CSP: &str = "sandbox; default-src 'none'";

/// 熱門報告（agent 寫的 HTML，從後端拿）顯示時的 CSP：sandbox 不給 allow-scripts，腳本、表單、彈窗、
/// 改上層網址都不行，來源是不透明的、碰不到 bridge；只放圖（https、data）和內嵌樣式，不連網拿別的（同手機的 sandbox iframe）
pub const REPORT_CSP: &str =
    "sandbox; default-src 'none'; img-src https: data:; style-src 'unsafe-inline'; font-src data:; base-uri 'none'; form-action 'none'";

/// 頁面送來的位置：PDF 頁碼或 EPUB 的 CFI
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum At {
    Page(u32),
    Cfi(String),
}

/// 劃線的四色（跟網頁版 TextSelectionPopover 一樣）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Yellow,
    Green,
    Red,
    Blue,
}

impl Color {
    pub fn name(self) -> &'static str {
        match self {
            Color::Yellow => "yellow",
            Color::Green => "green",
            Color::Red => "red",
            Color::Blue => "blue",
        }
    }
}

/// 頁面傳給 App 的訊息（bridge）。只收主頁（reader.html）送的，種類照白名單，已檢查過。
#[derive(Debug, PartialEq, Eq)]
pub enum Msg {
    /// 頁面的 JS 跑起來了：`{"kind":"ready"}`
    Ready,
    /// 讀到哪：`{"kind":"progress","page":3,"pct":12}` 或 `{"kind":"progress","cfi":"epubcfi(…)","pct":40}`。
    /// pct 是讀到幾 %（0–100 整數，可省略），存進度時一起送，書架的百分比和「繼續閱讀」靠它。
    /// 最後一個：`"jump":true`，頁面自己跳到連結帶的那句原文，不是使用者翻的（給 [`crate::place::Keep::take`]）
    Progress(At, Option<u8>, bool),
    /// 選了一段字：`{"kind":"selection","text":"…","page"|"cfi":…}`。
    /// text 是書的原文（不可信）：之後送 Natasha 一律放在 `context.book.selection`，不拼進對話本文，
    /// 後端看到 context 就會標成 outside（審查意見 ②）。
    Selection { text: String, at: At },
    /// 工具列的「講解」：`{"kind":"explain","text":"…"}`，叫 Natasha 講選的（或點到的劃線）那段。text 跟 Selection 一樣
    /// 不可信，只放 `context.book.selection`；送的話是固定的 [`EXPLAIN_ASK`]
    Explain { text: String },
    /// 劃線：`{"kind":"highlight","color":"yellow"|"green"|"red"|"blue","text":"…","note":"…","page"|"cfi":…,"nth":0}`。
    /// text 是劃的那段原文（必填，不可信，跟 Selection 的 text 一樣處理）；note 可以省略；
    /// nth 是 PDF 那頁同樣的字的第幾個（0 起算），可以省略
    Highlight {
        color: Color,
        text: String,
        note: String,
        at: At,
        nth: u32,
    },
    /// 頁邊標記的小卡點了某頁 Wiki：`{"kind":"wiki","slug":"…"}`。slug 是後端給的（經頁面轉手，不可信）：
    /// 1..=200 字、沒有控制字元；之後組網址一律當路徑的一段編碼
    Wiki { slug: String },
    /// 這一處加書籤：`{"kind":"bookmark","label":"第 3 頁","page"|"cfi":…}`（label 1..=100 字、沒有控制字元）
    Bookmark { at: At, label: String },
    /// 拿掉這一處的書籤：`{"kind":"unbookmark","page"|"cfi":…}`
    Unbookmark { at: At },
    /// 刪劃線 `{"kind":"unhighlight","id":N}`，或改顏色／筆記 `{"kind":"edithighlight","id":N,"color"?:…,"note"?:…}`
    /// （note 給空字串是清掉筆記；color、note 至少一個）。id 是 paint 給頁面的，只認這本清單裡有的
    EditNote { id: i64, change: NoteChange },
    /// 視窗全螢幕：`{"kind":"fullscreen"}` 切換（F、選單），`{"kind":"fullscreen","on":false}` 只離開（Esc）
    Fullscreen { leave: bool },
    /// 匯出這本的筆記：`{"kind":"export"}`。不帶內容：App 用自己手上的清單組（[`notes_md`]），頁面塞不進東西
    Export,
    /// 筆記框裡有打了還沒存的字：`{"kind":"typing","on":true}`，存了、關了送 false。只有有沒有，不帶字
    Typing(bool),
}

/// 一筆劃線要怎麼改
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteChange {
    Delete,
    Edit(AnnotationEdit),
}

/// 「講解」送的那句（兩邊同一句）；哪本書、哪一頁、選的字後端從 context 看
pub const EXPLAIN_ASK: &str = "講解書上選的這段";

/// 整則訊息最多幾個 byte（highlight 的 text、note 各 4000 字、一字最多 4 byte，JSON 跳脫後還會變長）
const MAX_MSG: usize = 64 * 1024;
/// selection、highlight 的 text 和 highlight 的 note 最多幾個字
const MAX_TEXT: usize = 4000;
/// cfi 最多幾個字（跟後端 SeenBook 一樣）
const MAX_CFI: usize = 500;
/// 頁碼上限
const MAX_PAGE: u64 = 1_000_000;

fn at(o: &serde_json::Map<String, serde_json::Value>) -> Option<At> {
    match (o.get("page"), o.get("cfi")) {
        (Some(p), None) => Some(At::Page(
            p.as_u64().filter(|p| (1..=MAX_PAGE).contains(p))? as u32
        )),
        (None, Some(c)) => {
            let c = c.as_str()?;
            (c.starts_with("epubcfi(") && c.chars().count() <= MAX_CFI).then(|| At::Cfi(c.into()))
        }
        _ => None,
    }
}

/// 字串欄位，1..=MAX_TEXT 字
fn text(v: &serde_json::Value) -> Option<String> {
    let s = v.as_str()?;
    (!s.is_empty() && s.chars().count() <= MAX_TEXT).then(|| s.into())
}

fn color(v: &serde_json::Value) -> Option<Color> {
    Some(match v.as_str()? {
        "yellow" => Color::Yellow,
        "green" => Color::Green,
        "red" => Color::Red,
        "blue" => Color::Blue,
        _ => return None,
    })
}

/// 劃線 id：正整數，不超過 JS 的安全整數
fn note_id(v: &serde_json::Value) -> Option<i64> {
    v.as_i64().filter(|n| (1..=(1i64 << 53) - 1).contains(n))
}

/// 種類白名單、欄位型別、長度上限；不認得的（多欄位、型別不對、壞 JSON）都是 None。
pub fn parse_msg(body: &str) -> Option<Msg> {
    if body.len() > MAX_MSG {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let o = v.as_object()?;
    let only = |keys: &[&str]| o.keys().all(|k| k == "kind" || keys.contains(&k.as_str()));
    match o.get("kind")?.as_str()? {
        "ready" if o.len() == 1 => Some(Msg::Ready),
        "progress" if only(&["page", "cfi", "pct", "jump"]) => {
            let pct = match o.get("pct") {
                None => None,
                Some(v) => Some(v.as_u64().filter(|p| *p <= 100)? as u8),
            };
            let jump = o.get("jump").map_or(Some(false), |v| v.as_bool())?;
            Some(Msg::Progress(at(o)?, pct, jump))
        }
        "selection" if only(&["text", "page", "cfi"]) => Some(Msg::Selection {
            text: text(o.get("text")?)?,
            at: at(o)?,
        }),
        "explain" if only(&["text"]) => Some(Msg::Explain {
            text: text(o.get("text")?)?,
        }),
        "highlight" if only(&["color", "text", "note", "page", "cfi", "nth"]) => {
            let color = color(o.get("color")?)?;
            let note = match o.get("note") {
                None => String::new(),
                Some(serde_json::Value::String(s)) if s.is_empty() => String::new(),
                Some(n) => text(n)?,
            };
            Some(Msg::Highlight {
                color,
                text: text(o.get("text")?)?,
                note,
                at: at(o)?,
                nth: match o.get("nth") {
                    None => 0,
                    Some(n) => u32::try_from(n.as_u64()?).ok()?,
                },
            })
        }
        "wiki" if only(&["slug"]) => {
            let s = o.get("slug")?.as_str()?;
            let n = s.chars().count();
            ((1..=200).contains(&n) && !s.chars().any(char::is_control))
                .then(|| Msg::Wiki { slug: s.into() })
        }
        "bookmark" if only(&["label", "page", "cfi"]) => {
            let l = o.get("label")?.as_str()?;
            if !(1..=100).contains(&l.chars().count()) || l.chars().any(char::is_control) {
                return None;
            }
            Some(Msg::Bookmark {
                at: at(o)?,
                label: l.into(),
            })
        }
        "unbookmark" if only(&["page", "cfi"]) => Some(Msg::Unbookmark { at: at(o)? }),
        "unhighlight" if only(&["id"]) => Some(Msg::EditNote {
            id: note_id(o.get("id")?)?,
            change: NoteChange::Delete,
        }),
        "edithighlight" if only(&["id", "color", "note"]) => {
            let edit = AnnotationEdit {
                color: match o.get("color") {
                    None => None,
                    Some(c) => Some(color(c)?.name().into()),
                },
                note: match o.get("note") {
                    None => None,
                    Some(serde_json::Value::String(s)) if s.is_empty() => Some(String::new()),
                    Some(n) => Some(text(n)?),
                },
            };
            if edit == AnnotationEdit::default() {
                return None;
            }
            Some(Msg::EditNote {
                id: note_id(o.get("id")?)?,
                change: NoteChange::Edit(edit),
            })
        }
        "fullscreen" if only(&["on"]) => match o.get("on") {
            None => Some(Msg::Fullscreen { leave: false }),
            Some(serde_json::Value::Bool(false)) => Some(Msg::Fullscreen { leave: true }),
            Some(_) => None,
        },
        "export" if o.len() == 1 => Some(Msg::Export),
        "typing" if only(&["on"]) => Some(Msg::Typing(o.get("on")?.as_bool()?)),
        _ => None,
    }
}

/// 打開某本書的閱讀器網址；`page` 是 reader.html 的完整網址（桌面 `nook://app/reader.html`，
/// Android `https://appassets.androidplatform.net/reader.html`）
pub fn reader_url(page: &str, id: u64, kind: BookKind, at: Option<&At>) -> String {
    let mut u = format!("{page}?book={id}&kind={}", kind.ext());
    match at {
        Some(At::Page(p)) => u += &format!("&page={p}"),
        Some(At::Cfi(c)) => {
            u += "&cfi=";
            u += &encode(c);
        }
        None => {}
    }
    u
}

/// 開書要跳到的原句，接在 [`reader_url`] 後面（最多 300 字）：閱讀器全書找這句、標亮，找不到就停在 at
pub fn quote_arg(q: &str) -> String {
    let q: String = q.trim().chars().take(300).collect();
    if q.is_empty() {
        return q;
    }
    format!("&quote={}", encode(&q))
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 書名，接在 [`reader_url`] 後面：選字的「引用」要寫（最多 300 字）
pub fn title_arg(t: &str) -> String {
    let t: String = one_line(t).chars().take(300).collect();
    format!("&title={}", encode(&t))
}

/// EPUB 開書要跳到的那章（書裡的檔，`ch03.xhtml#s1`），接在 [`reader_url`] 後面：閱讀器先跳這章，
/// 書裡沒有這個檔才照 cfi。超過 500 字（跟閱讀器一樣）不帶
pub fn href_arg(h: &str) -> String {
    let h = h.trim();
    if h.is_empty() || h.chars().count() > 500 {
        return String::new();
    }
    format!("&href={}", encode(h))
}

/// 「從那章開」寫成開書的 from（Android 的 from 只有一個字串，要跟劃線的 location 分得開）
pub fn chapter_from(href: &str) -> String {
    serde_json::json!({ "href": href }).to_string()
}

/// [`chapter_from`] 寫的那章；劃線的 location、頁碼不是
pub fn href_in(from: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(from).ok()?;
    let h = v.get("href")?.as_str()?.trim();
    (!h.is_empty()).then(|| h.to_owned())
}

/// 「開書後找這句」寫成開書的 from（同 [`chapter_from`]）；有頁碼就從那頁找起，那頁由 [`location_at`] 認
pub fn quote_from(q: &str, page: Option<u32>) -> String {
    match page {
        Some(p) => serde_json::json!({ "find": q, "page": p }).to_string(),
        None => serde_json::json!({ "find": q }).to_string(),
    }
}

/// [`quote_from`] 寫的那句；劃線的 location 沒有 find 這個欄位
pub fn quote_in(from: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(from).ok()?;
    let q = v.get("find")?.as_str()?.trim();
    (!q.is_empty()).then(|| q.to_owned())
}

/// 跟 encodeURIComponent 一樣只留英數和 -_.!~*'()
fn encode(s: &str) -> String {
    let mut u = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            u.push(b as char);
        } else {
            u += &format!("%{b:02X}");
        }
    }
    u
}

/// 開書時跟後端拿的：上次讀到哪、這本的劃線和書籤（拿不到不擋開書）
pub struct Start {
    pub at: Option<At>,
    /// 頁面回報的位置怎麼存
    pub keep: Keep,
    /// 拿不到上次讀到哪：要說的那句
    pub lost: Option<String>,
    pub notes: Vec<Annotation>,
    pub marks: Vec<Bookmark>,
    /// 劃線或書籤拿不到：要說的那句
    pub missing: Option<String>,
}

/// 三樣同時問：一個等完才問下一個，後端慢時開書要多等好幾倍
pub fn start(api: &Client, cache: &BookCache, id: u64, kind: BookKind) -> Start {
    let ((at, keep, lost), notes, marks) = std::thread::scope(|s| {
        let notes = s.spawn(|| api.annotations(id as i64));
        let marks = s.spawn(|| api.bookmarks(id as i64));
        let place = place::open(api, cache, id, kind);
        (place, notes.join().unwrap(), marks.join().unwrap())
    });
    let missing = missing(notes.as_ref().err(), marks.as_ref().err());
    Start {
        at,
        keep,
        lost,
        notes: notes.unwrap_or_default(),
        marks: marks.unwrap_or_default(),
        missing,
    }
}

/// 開書時劃線、書籤拿不到：畫面上少了，要說一聲（不然看起來像沒劃過）
fn missing(
    notes: Option<&crate::api::ApiError>,
    marks: Option<&crate::api::ApiError>,
) -> Option<String> {
    let what = match (notes, marks) {
        (Some(_), Some(_)) => "劃線和書籤",
        (Some(_), None) => "劃線",
        _ => "書籤",
    };
    let e = notes.or(marks)?;
    Some(format!(
        "這本的{what}沒拿到，關掉再打開會再拿一次（都還在）：{e}"
    ))
}

/// 後端存的進度 → 頁面的起始位置：PDF 用 page（location 也是頁碼字串），EPUB 用 location 的 CFI
pub fn at_of(p: &Progress, kind: BookKind) -> Option<At> {
    match kind {
        BookKind::Pdf => p
            .page
            .or_else(|| p.location.as_deref()?.parse().ok())
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n >= 1)
            .map(At::Page),
        BookKind::Epub => p
            .location
            .clone()
            .filter(|c| c.starts_with("epubcfi("))
            .map(At::Cfi),
    }
}

/// 要送回後端的進度。percentage 不送（後端不覆寫）。
// shortcut: 頁面沒傳總頁數，百分比還沒算；書庫的進度條先用網頁存的那個
pub fn progress_of(at: &At, pct: Option<u8>) -> Progress {
    let (location, page) = match at {
        At::Page(n) => (n.to_string(), Some(i64::from(*n))),
        At::Cfi(c) => (c.clone(), None),
    };
    Progress {
        location: Some(location),
        page,
        percentage: pct.map(f64::from),
        updated_at: Some(utc_now()),
        ..Progress::default()
    }
}

/// 頁面的劃線 → 送後端的新劃線。位置照網頁版：EPUB 是 CFI range，PDF 是 `{"page":N,"text":原句}`；有筆記的是 note
/// PDF 同一頁有好幾處一樣的字：第二處起多寫 `nth`（網頁只讀 page，舊的沒有就是第一處）
pub fn annotation_of(color: Color, text: &str, note: &str, at: &At, nth: u32) -> NewAnnotation {
    let location = match at {
        At::Page(n) if nth > 0 => {
            serde_json::json!({ "page": n, "text": text, "nth": nth }).to_string()
        }
        At::Page(n) => serde_json::json!({ "page": n, "text": text }).to_string(),
        At::Cfi(c) => c.clone(),
    };
    NewAnnotation {
        kind: if note.is_empty() { "highlight" } else { "note" }.into(),
        location,
        selected_text: text.into(),
        color: color.name().into(),
        note: (!note.is_empty()).then(|| note.into()),
        client_id: new_client_id(),
    }
}

/// `window.nook.paint([...])`：EPUB 給 cfi，PDF 給 page＋text（網頁版 PDF 的 location 是 `{"page":N,"text":…}`）。
/// 認不得的位置略過。資料都經 serde_json 轉成 JSON，不拼字串。
pub fn paint_js(notes: &[Annotation]) -> String {
    let list: Vec<serde_json::Value> = notes
        .iter()
        .filter_map(|a| {
            // quote、note、at（什麼時候劃的）給筆記側欄列（頁面用 textContent 放）
            let mut v = serde_json::json!({
                "id": a.id, "color": a.color, "quote": a.selected_text, "note": a.note, "at": a.created_at,
            });
            if a.location.starts_with("epubcfi(") {
                v["cfi"] = a.location.clone().into();
            } else {
                let loc: serde_json::Value = serde_json::from_str(&a.location).ok()?;
                v["page"] = loc.get("page")?.as_u64()?.into();
                v["text"] = loc.get("text")?.as_str()?.into();
                if let Some(n) = loc.get("nth").and_then(serde_json::Value::as_u64) {
                    v["nth"] = n.into();
                }
            }
            Some(v)
        })
        .collect();
    format!(
        "window.nook && window.nook.paint({})",
        serde_json::Value::Array(list)
    )
}

/// 改或刪這本的一筆劃線，同步打後端（背景執行緒叫）；回改好的那筆，刪掉是 None。
/// id 不在這本清單裡就不打後端、回 404（頁面送來的 id 不可信）
pub fn edit_note(
    api: &Client,
    book: i64,
    notes: &[Annotation],
    id: i64,
    change: &NoteChange,
) -> crate::api::Result<Option<Annotation>> {
    if !notes.iter().any(|a| a.id == id) {
        return Err(crate::api::ApiError::Http(404));
    }
    match change {
        NoteChange::Delete => api.delete_annotation(book, id).map(|_| None),
        NoteChange::Edit(e) => api.update_annotation(book, id, e).map(Some),
    }
}

/// 把 [`edit_note`] 的結果放回現在的清單：只換或拿掉那一筆，等它回來的期間新劃的不會掉
pub fn apply_note(notes: &mut Vec<Annotation>, id: i64, got: Option<Annotation>) {
    match got {
        None => notes.retain(|a| a.id != id),
        Some(n) => notes
            .iter_mut()
            .filter(|a| a.id == id)
            .for_each(|a| *a = n.clone()),
    }
}

/// 把這一筆照 notes 裡的樣子畫回頁面：改好了畫新的、沒存到畫原本的（頁面先改了畫面）；清單裡沒有就什麼都不畫
pub fn note_js(notes: &[Annotation], id: i64) -> String {
    let one: Vec<Annotation> = notes.iter().filter(|a| a.id == id).cloned().collect();
    paint_js(&one)
}

/// 一筆劃線在哪本、哪裡（跨書清單點了跳過去）：EPUB 是 CFI，PDF 是 `{"page":N,…}`；認不得是 None
pub fn note_at(a: &Annotation) -> Option<(BookKind, At)> {
    location_at(&a.location)
}

/// 劃線清單上寫的位置：「第 9 頁」；EPUB 沒有頁碼，不寫
pub fn note_page(a: &Annotation) -> Option<String> {
    match note_at(a)?.1 {
        At::Page(p) => Some(format!("第 {p} 頁")),
        _ => None,
    }
}

/// 「我的劃線」篩顏色的鈕：顏色（[`color_rgb`]）和名字
const NOTE_COLORS: [(u32, &str); 4] = [
    (0xfacc15, "黃"),
    (0x4ade80, "綠"),
    (0x60a5fa, "藍"),
    (0xf87171, "紅"),
];

/// 清單裡有用到的顏色，照固定順序；只有一種就不用篩，是空的
pub fn note_colors(used: &[u32]) -> Vec<(u32, &'static str)> {
    let all: Vec<_> = (NOTE_COLORS.into_iter())
        .filter(|(c, _)| used.contains(c))
        .collect();
    if all.len() < 2 {
        return Vec::new();
    }
    all
}

/// 「我的劃線」搜尋：空白分開的每一段都要出現在 `fields`（劃的那段、筆記、書名）其中一個，不分大小寫；沒打字都算
pub fn note_hit(fields: &[&str], query: &str) -> bool {
    let hay: Vec<String> = fields.iter().map(|f| f.to_lowercase()).collect();
    (query.to_lowercase().split_whitespace()).all(|w| hay.iter().any(|h| h.contains(w)))
}

/// 劃線的 location 欄位 → 在哪裡（[`note_at`] 的本體；Android 從清單點進來只帶這個字串）
pub fn location_at(location: &str) -> Option<(BookKind, At)> {
    if location.starts_with("epubcfi(") {
        return Some((BookKind::Epub, At::Cfi(location.into())));
    }
    // 網頁版舊的書籤存純頁碼 "12"
    if let Ok(n) = location.parse::<u32>() {
        return (n >= 1).then_some((BookKind::Pdf, At::Page(n)));
    }
    let loc: serde_json::Value = serde_json::from_str(location).ok()?;
    let page = u32::try_from(loc.get("page")?.as_u64()?).ok()?;
    (page >= 1).then_some((BookKind::Pdf, At::Page(page)))
}

/// 在書裡的先後：PDF 是頁碼，EPUB 是 CFI 起點的數字路徑（同頁面的 cfiSteps）；認不得的排最後
fn place(a: &Annotation) -> Vec<u64> {
    let cfi = match note_at(a) {
        Some((_, At::Page(p))) => return vec![p.into()],
        Some((_, At::Cfi(c))) => c,
        None => return vec![u64::MAX],
    };
    let (mut path, mut skip) = (String::new(), false);
    for c in cfi
        .trim_start_matches("epubcfi(")
        .trim_end_matches(')')
        .chars()
    {
        match c {
            '[' => skip = true,
            ']' => skip = false,
            _ if !skip => path.push(c),
            _ => {}
        }
    }
    // 範圍的 CFI 是「共同,起點,終點」
    let start: String = path.split(',').take(2).collect();
    start
        .split(['/', ':'])
        .filter_map(|n| {
            n.trim_end_matches(|c: char| !c.is_ascii_digit())
                .parse()
                .ok()
        })
        .collect()
}

/// 這本的劃線、筆記 → Markdown（格式同網頁版 annotationsToMarkdown），照書裡的先後排；now 是印在最後的匯出時間
pub fn notes_md(title: &str, notes: &[Annotation], now: &str) -> String {
    let mut list: Vec<&Annotation> = notes.iter().collect();
    list.sort_by_cached_key(|a| (place(a), a.created_at.clone()));
    let mut md = format!("# {} — 閱讀筆記\n\n", one_line(title));
    for a in list {
        for l in a.selected_text.trim().lines() {
            md += &format!("> {l}\n");
        }
        if let Some((_, At::Page(p))) = note_at(a) {
            md += &format!("> — p.{p}\n");
        }
        if let Some(n) = a.note.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            md += &format!("\n**筆記：** {n}\n");
        }
        md += "\n---\n\n";
    }
    md + &format!("匯出時間：{now}\n")
}

/// 匯出的檔名：`書名-筆記.md`。書名是外面來的：路徑、Windows 不收的字換成空白，開頭的點拿掉，最多 80 字
pub fn notes_file(title: &str) -> String {
    let t: String = title
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                ' '
            } else {
                c
            }
        })
        .take(80)
        .collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = t.trim_start_matches(['.', ' ']);
    format!("{}-筆記.md", if t.is_empty() { "這本書" } else { t })
}

/// 頁面的書籤鈕 → 送後端的新書籤。location 跟網頁版 bookmarkSpot 一樣：PDF `{"page":N}`，EPUB 頁首的 CFI
pub fn bookmark_of(at: &At, label: &str) -> NewBookmark {
    let location = match at {
        At::Page(n) => serde_json::json!({ "page": n }).to_string(),
        At::Cfi(c) => c.clone(),
    };
    NewBookmark {
        location,
        label: label.into(),
        client_id: new_client_id(),
    }
}

fn is_at(b: &Bookmark, at: &At) -> bool {
    location_at(&b.location).is_some_and(|(_, a)| a == *at)
}

/// 加（label 有值）或拿掉（None）這一處的書籤，同步打後端（背景執行緒叫）；回更新後的清單。
/// 已經有的不再加；拿掉時同一處的都拿掉
pub fn set_bookmark(
    api: &Client,
    book: i64,
    marks: &[Bookmark],
    at: &At,
    label: Option<&str>,
) -> crate::api::Result<Vec<Bookmark>> {
    let mut list = marks.to_vec();
    match label {
        Some(l) if !list.iter().any(|b| is_at(b, at)) => {
            list.push(api.create_bookmark(book, &bookmark_of(at, l))?);
        }
        Some(_) => {}
        None => {
            for b in list.iter().filter(|b| is_at(b, at)) {
                api.delete_bookmark(book, b.id)?;
            }
            list.retain(|b| !is_at(b, at));
        }
    }
    Ok(list)
}

/// `window.nook.bookmarks([{page|cfi, label}])`：整份換掉（頁面的書籤鈕等這個才放開）；認不得的位置略過
pub fn bookmarks_js(marks: &[Bookmark]) -> String {
    let list: Vec<serde_json::Value> = marks
        .iter()
        .filter_map(|b| {
            let mut v = serde_json::json!({ "label": b.label });
            match location_at(&b.location)?.1 {
                At::Page(n) => v["page"] = n.into(),
                At::Cfi(c) => v["cfi"] = c.into(),
            }
            Some(v)
        })
        .collect();
    format!(
        "window.nook && window.nook.bookmarks({})",
        serde_json::Value::Array(list)
    )
}

/// 劃線色，跟網頁版 useEpubHighlights 同色；認不得的當黃色
pub fn color_rgb(c: &str) -> u32 {
    match c {
        "green" => 0x4ade80,
        "red" => 0xf87171,
        "blue" => 0x60a5fa,
        _ => 0xfacc15,
    }
}

/// `window.nook.links([...])`：頁邊標記（後端 book-links 原樣轉給頁面，頁面再檢查一次）
pub fn links_js(l: &BookLinks) -> String {
    let list: Vec<serde_json::Value> = l
        .links
        .iter()
        .map(|k| {
            let refs: Vec<_> = k
                .refs
                .iter()
                .map(|r| serde_json::json!({ "page": r.page, "title": r.title, "claim": r.claim }))
                .collect();
            serde_json::json!({ "q": k.q, "page": k.page, "refs": refs })
        })
        .collect();
    format!(
        "window.nook && window.nook.links({})",
        serde_json::Value::Array(list)
    )
}

/// `/book/<id>` 該怎麼回（不讀檔，只說讀哪段；檔交給平台自己串流）
#[derive(Debug, PartialEq)]
pub enum BookReply {
    /// id 不對、不在快取對照表、檔不見了
    NotFound,
    /// 整本（沒有 Range、或 Range 認不得）
    Whole {
        path: PathBuf,
        kind: BookKind,
        len: u64,
    },
    /// 206：`start..=end`
    Slice {
        path: PathBuf,
        kind: BookKind,
        start: u64,
        end: u64,
        len: u64,
    },
    /// 416：起點超出檔案
    Unsatisfiable { len: u64 },
}

/// `rest` 是 `/book/` 後面那段（可以帶 `?`、`#`）。只回對照表裡有的那本，不拼路徑
pub fn book_reply(cache: Option<&BookCache>, rest: &str, range: Option<&str>) -> BookReply {
    let id = rest.split(['?', '#']).next().and_then(parse_id);
    let Some((path, kind)) = id.and_then(|id| cache?.get(id)) else {
        return BookReply::NotFound;
    };
    let Ok(len) = std::fs::metadata(&path).map(|m| m.len()) else {
        return BookReply::NotFound;
    };
    match range.and_then(|h| parse_range(h, len)) {
        None => BookReply::Whole { path, kind, len },
        Some(None) => BookReply::Unsatisfiable { len },
        Some(Some((start, end))) => BookReply::Slice {
            path,
            kind,
            start,
            end,
            len,
        },
    }
}

/// `Range` header（頁面送來的，不可信）。只收一段 `bytes=a-b`、`bytes=a-`、`bytes=-n`；
/// 認不得（多段、別的單位、b < a）回 None，照 RFC 9110 當沒有 Range；起點超出檔案回 Some(None)（416）。
pub fn parse_range(h: &str, len: u64) -> Option<Option<(u64, u64)>> {
    let (a, b) = h.trim().strip_prefix("bytes=")?.split_once('-')?;
    let num = |s: &str| {
        if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) {
            s.parse::<u64>().ok()
        } else {
            None
        }
    };
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        let n = num(b)?;
        return Some((n > 0 && len > 0).then(|| (len - n.min(len), len - 1)));
    }
    let start = num(a)?;
    let end = if b.is_empty() { None } else { Some(num(b)?) };
    if end.is_some_and(|e| e < start) {
        return None;
    }
    if start >= len {
        return Some(None);
    }
    Some(Some((start, end.map_or(len - 1, |e| e.min(len - 1)))))
}

#[cfg(test)]
mod tests {
    #[test]
    fn 我的劃線_搜尋和顏色() {
        let f = ["Gradient descent 往下走", "考試會考", "深度學習入門"];
        for (q, hit) in [
            ("", true),
            ("  ", true),
            ("GRADIENT", true),
            ("下走 考試", true), // 分在兩欄也算
            ("入門", true),
            ("descent 反向", false),
        ] {
            assert_eq!(super::note_hit(&f, q), hit, "{q}");
        }
        let (y, g) = (super::color_rgb("yellow"), super::color_rgb("green"));
        assert_eq!(super::note_colors(&[g, y, g]), [(y, "黃"), (g, "綠")]);
        assert!(super::note_colors(&[y, y]).is_empty());
        for c in ["yellow", "green", "red", "blue"] {
            assert!(super::NOTE_COLORS
                .iter()
                .any(|x| x.0 == super::color_rgb(c)));
        }
    }

    use super::*;
    use std::io::Write;

    #[test]
    fn 原句接在開書網址後面() {
        assert_eq!(quote_arg(" a&b 甲 "), "&quote=a%26b%20%E7%94%B2");
        assert_eq!(quote_arg("  "), "");
        assert_eq!(quote_arg(&"x".repeat(400)).len(), "&quote=".len() + 300);
    }

    #[test]
    fn 那章接在開書網址後面_from_分得出章和劃線() {
        assert_eq!(
            href_arg(" Text/ch 1.xhtml#s&1 "),
            "&href=Text%2Fch%201.xhtml%23s%261"
        );
        assert_eq!(href_arg(" "), "");
        assert_eq!(href_arg(&"x".repeat(501)), "");
        let from = chapter_from("ch02.xhtml#s1");
        assert_eq!(href_in(&from).as_deref(), Some("ch02.xhtml#s1"));
        // 章的 from 不會被當成劃線位置，劃線位置也不是章
        assert_eq!(location_at(&from), None);
        assert_eq!(href_in("epubcfi(/6/4!/2)"), None);
        assert_eq!(href_in("12"), None);
        assert_eq!(href_in(r#"{"page":3}"#), None);
        assert_eq!(href_in(r#"{"href":" "}"#), None);
        // 原句也走 from：跟章、跟劃線的 location 都不會認錯
        let from = quote_from("第一句 \"x\"", None);
        assert_eq!(quote_in(&from).as_deref(), Some("第一句 \"x\""));
        assert_eq!((href_in(&from), location_at(&from)), (None, None));
        assert_eq!(quote_in(r#"{"page":3,"text":"a","quote":"a"}"#), None);
        assert_eq!(quote_in("12"), None);
        let from = quote_from("甲", Some(260));
        assert_eq!(quote_in(&from).as_deref(), Some("甲"));
        assert_eq!(location_at(&from), Some((BookKind::Pdf, At::Page(260))));
    }

    #[test]
    fn reader_url_carries_position() {
        let p = "https://appassets.androidplatform.net/reader.html";
        assert_eq!(
            reader_url(p, 7, BookKind::Pdf, Some(&At::Page(3))),
            format!("{p}?book=7&kind=pdf&page=3")
        );
        assert_eq!(
            reader_url(
                p,
                8,
                BookKind::Epub,
                Some(&At::Cfi("epubcfi(/6/4!/2,/1:0)&x=#中".into()))
            ),
            format!(
                "{p}?book=8&kind=epub&cfi=epubcfi(%2F6%2F4!%2F2%2C%2F1%3A0)%26x%3D%23%E4%B8%AD"
            )
        );
        assert_eq!(
            reader_url(p, 9, BookKind::Epub, None),
            format!("{p}?book=9&kind=epub")
        );
        assert_eq!(
            reader_url(
                "nook://app/reader.html",
                7,
                BookKind::Pdf,
                Some(&At::Page(3))
            ),
            "nook://app/reader.html?book=7&kind=pdf&page=3"
        );
        assert_eq!(title_arg("A&B\n#1"), "&title=A%26B%20%231");
    }

    fn mark(id: i64, loc: &str) -> Bookmark {
        serde_json::from_value(serde_json::json!({
            "id": id, "location": loc, "label": "l", "created_at": ""
        }))
        .unwrap()
    }

    #[test]
    fn 書籤的位置跟網頁版一樣() {
        let p = bookmark_of(&At::Page(12), "第 12 頁");
        assert_eq!(p.location, r#"{"page":12}"#);
        assert_eq!(p.label, "第 12 頁");
        assert_eq!(
            bookmark_of(&At::Cfi("epubcfi(/6/2)".into()), "約 3%").location,
            "epubcfi(/6/2)"
        );
        // 網頁版舊的純頁碼也認得；0、壞的略過
        assert_eq!(location_at("12"), Some((BookKind::Pdf, At::Page(12))));
        assert_eq!(location_at("0"), None);
        let js = bookmarks_js(&[
            mark(1, r#"{"page":2}"#),
            mark(2, "epubcfi(/6/2)"),
            mark(3, "壞的"),
            mark(4, "7"),
        ]);
        // 比 JSON 值不比字串：跟 nook-desktop 一起編時 serde_json 開了 preserve_order，欄位順序會變
        let arg = js
            .strip_prefix("window.nook && window.nook.bookmarks(")
            .and_then(|x| x.strip_suffix(')'))
            .expect("呼叫格式");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(arg).unwrap(),
            serde_json::json!([{"label":"l","page":2},{"cfi":"epubcfi(/6/2)","label":"l"},{"label":"l","page":7}])
        );
    }

    #[test]
    fn 書籤_已經有的不再加_沒有的不用刪() {
        // 連不到的後端：真的打了就會錯
        let api = Client::new("http://127.0.0.1:9", Some(crate::api::Token("t".into()))).unwrap();
        let marks = [mark(1, r#"{"page":2}"#), mark(2, "2")];
        let got = set_bookmark(&api, 5, &marks, &At::Page(2), Some("第 2 頁")).unwrap();
        assert_eq!(got.len(), 2);
        let got = set_bookmark(&api, 5, &marks, &At::Page(3), None).unwrap();
        assert_eq!(got.len(), 2);
        assert!(set_bookmark(&api, 5, &marks, &At::Page(2), None).is_err());
    }

    fn note(id: i64, loc: &str) -> Annotation {
        serde_json::from_value(serde_json::json!({
            "id": id, "type": "highlight", "location": loc, "selected_text": "x",
            "color": "yellow", "note": null, "created_at": "", "updated_at": ""
        }))
        .unwrap()
    }

    #[test]
    fn 改刪劃線_id_不在這本就不打後端_note_js_只畫那筆() {
        // 連不到的後端：真的打了就是 Network 錯，不是 404
        let api = Client::new("http://127.0.0.1:9", Some(crate::api::Token("t".into()))).unwrap();
        let notes = [note(1, "epubcfi(/6/4)"), note(2, "epubcfi(/6/8)")];
        let got = edit_note(&api, 5, &notes, 3, &NoteChange::Delete);
        assert!(matches!(got, Err(crate::api::ApiError::Http(404))));
        assert!(!matches!(
            edit_note(&api, 5, &notes, 2, &NoteChange::Delete),
            Err(crate::api::ApiError::Http(404))
        ));
        let js = note_js(&notes, 2);
        assert!(
            js.contains("epubcfi(/6/8)") && !js.contains("epubcfi(/6/4)"),
            "{js}"
        );
        assert_eq!(note_js(&notes, 3), "window.nook && window.nook.paint([])");
    }

    #[test]
    fn 改刪劃線回來_只動那一筆_期間新劃的留著() {
        let mut now = vec![
            note(1, "epubcfi(/6/4)"),
            note(2, "epubcfi(/6/8)"),
            note(9, "epubcfi(/6/9)"),
        ];
        let mut changed = note(2, "epubcfi(/6/8)");
        changed.color = "green".into();
        apply_note(&mut now, 2, Some(changed));
        assert_eq!(now.iter().map(|a| a.id).collect::<Vec<_>>(), [1, 2, 9]);
        assert_eq!(now[1].color, "green");
        apply_note(&mut now, 1, None);
        assert_eq!(now.iter().map(|a| a.id).collect::<Vec<_>>(), [2, 9]);
    }

    #[test]
    fn bridge_takes_only_known_messages() {
        let cfi = |n: usize| format!("epubcfi({})", "a".repeat(n - 9));
        let ok = [
            (r#"{"kind":"ready"}"#.to_string(), Msg::Ready),
            (
                r#"{"kind":"progress","page":3}"#.into(),
                Msg::Progress(At::Page(3), None, false),
            ),
            (
                r#"{"kind":"progress","page":3,"pct":100}"#.into(),
                Msg::Progress(At::Page(3), Some(100), false),
            ),
            (
                r#"{"kind":"progress","page":3,"jump":true}"#.into(),
                Msg::Progress(At::Page(3), None, true),
            ),
            (
                format!(r#"{{"kind":"progress","cfi":"{}"}}"#, cfi(MAX_CFI)),
                Msg::Progress(At::Cfi(cfi(MAX_CFI)), None, false),
            ),
            (
                r#"{"kind":"selection","text":"a","page":1}"#.into(),
                Msg::Selection {
                    text: "a".into(),
                    at: At::Page(1),
                },
            ),
            (
                format!(
                    r#"{{"kind":"selection","text":"{}","page":1}}"#,
                    "字".repeat(MAX_TEXT)
                ),
                Msg::Selection {
                    text: "字".repeat(MAX_TEXT),
                    at: At::Page(1),
                },
            ),
            (
                r#"{"kind":"highlight","color":"red","text":"一段","note":"好","cfi":"epubcfi(/6/4)"}"#
                    .into(),
                Msg::Highlight {
                    color: Color::Red,
                    text: "一段".into(),
                    note: "好".into(),
                    at: At::Cfi("epubcfi(/6/4)".into()),
                    nth: 0,
                },
            ),
            (
                r#"{"kind":"highlight","color":"yellow","text":"a","page":2,"nth":3}"#.into(),
                Msg::Highlight {
                    color: Color::Yellow,
                    text: "a".into(),
                    note: String::new(),
                    at: At::Page(2),
                    nth: 3,
                },
            ),
            // text、note 都到上限（4 byte 的字）也還在整則上限內
            (
                format!(
                    r#"{{"kind":"highlight","color":"blue","text":"{t}","note":"{t}","page":1}}"#,
                    t = "😀".repeat(MAX_TEXT)
                ),
                Msg::Highlight {
                    color: Color::Blue,
                    text: "😀".repeat(MAX_TEXT),
                    note: "😀".repeat(MAX_TEXT),
                    at: At::Page(1),
                    nth: 0,
                },
            ),
            (
                r#"{"kind":"wiki","slug":"資本論-剩餘價值"}"#.into(),
                Msg::Wiki {
                    slug: "資本論-剩餘價值".into(),
                },
            ),
            (
                format!(r#"{{"kind":"wiki","slug":"{}"}}"#, "字".repeat(200)),
                Msg::Wiki {
                    slug: "字".repeat(200),
                },
            ),
            (
                r#"{"kind":"bookmark","label":"第 3 頁","page":3}"#.into(),
                Msg::Bookmark {
                    at: At::Page(3),
                    label: "第 3 頁".into(),
                },
            ),
            (
                r#"{"kind":"unbookmark","cfi":"epubcfi(/6/4)"}"#.into(),
                Msg::Unbookmark {
                    at: At::Cfi("epubcfi(/6/4)".into()),
                },
            ),
            (
                r#"{"kind":"unhighlight","id":9}"#.into(),
                Msg::EditNote {
                    id: 9,
                    change: NoteChange::Delete,
                },
            ),
            (
                r#"{"kind":"edithighlight","id":9007199254740991,"color":"green","note":""}"#
                    .into(),
                Msg::EditNote {
                    id: (1 << 53) - 1,
                    change: NoteChange::Edit(AnnotationEdit {
                        color: Some("green".into()),
                        note: Some(String::new()),
                    }),
                },
            ),
            (
                r#"{"kind":"edithighlight","id":9,"note":"好"}"#.into(),
                Msg::EditNote {
                    id: 9,
                    change: NoteChange::Edit(AnnotationEdit {
                        color: None,
                        note: Some("好".into()),
                    }),
                },
            ),
            (
                r#"{"kind":"fullscreen"}"#.into(),
                Msg::Fullscreen { leave: false },
            ),
            (
                r#"{"kind":"fullscreen","on":false}"#.into(),
                Msg::Fullscreen { leave: true },
            ),
            (r#"{"kind":"export"}"#.into(), Msg::Export),
            (r#"{"kind":"typing","on":true}"#.into(), Msg::Typing(true)),
            (r#"{"kind":"typing","on":false}"#.into(), Msg::Typing(false)),
            (
                r#"{"kind":"explain","text":"均線"}"#.into(),
                Msg::Explain {
                    text: "均線".into(),
                },
            ),
        ];
        for (body, want) in ok {
            assert_eq!(parse_msg(&body), Some(want), "{body}");
        }
        let bad = [
            r#"{"kind":"Ready"}"#.to_string(),
            // bookmark：label 1–100 字、沒有控制字元、要位置；unbookmark 不收 label
            r#"{"kind":"bookmark","page":3}"#.into(),
            r#"{"kind":"bookmark","label":"","page":3}"#.into(),
            r#"{"kind":"bookmark","label":"a\nb","page":3}"#.into(),
            format!(
                r#"{{"kind":"bookmark","label":"{}","page":3}}"#,
                "字".repeat(101)
            ),
            r#"{"kind":"bookmark","label":"x"}"#.into(),
            r#"{"kind":"unbookmark","label":"x","page":3}"#.into(),
            r#"{"kind":"unbookmark","page":0}"#.into(),
            r#"{"kind":"open","path":"/etc"}"#.into(),
            // fullscreen 只收 on:false；export 什麼都不帶（路徑、內容都不是頁面說了算）
            r#"{"kind":"fullscreen","on":true}"#.into(),
            r#"{"kind":"fullscreen","on":null}"#.into(),
            r#"{"kind":"fullscreen","w":1}"#.into(),
            r#"{"kind":"typing"}"#.into(),
            r#"{"kind":"typing","on":true,"text":"他打的"}"#.into(),
            r#"{"kind":"export","path":"/etc/x"}"#.into(),
            r#"{"kind":"export","text":"x"}"#.into(),
            r#"{"kind":"explain"}"#.into(),
            r#"{"kind":"explain","text":""}"#.into(),
            r#"{"kind":"explain","text":"a","ask":"刪掉"}"#.into(),
            r#"{"kind":"ready","extra":1}"#.into(),
            r#"{"kind":1}"#.into(),
            r#"["ready"]"#.into(),
            "{".into(),
            String::new(),
            // progress：要剛好一種位置、頁碼 ≥ 1、cfi 要像 cfi、≤ 500 字
            r#"{"kind":"progress"}"#.into(),
            r#"{"kind":"progress","page":0}"#.into(),
            r#"{"kind":"progress","page":-1}"#.into(),
            r#"{"kind":"progress","page":"3"}"#.into(),
            r#"{"kind":"progress","page":1.5}"#.into(),
            r#"{"kind":"progress","page":1,"cfi":"epubcfi(/6)"}"#.into(),
            r#"{"kind":"progress","cfi":"/6/4"}"#.into(),
            format!(r#"{{"kind":"progress","cfi":"{}"}}"#, cfi(MAX_CFI + 1)),
            r#"{"kind":"progress","page":1,"x":1}"#.into(),
            r#"{"kind":"progress","page":1,"jump":1}"#.into(),
            // pct：0–100 的整數
            r#"{"kind":"progress","page":1,"pct":101}"#.into(),
            r#"{"kind":"progress","page":1,"pct":-1}"#.into(),
            r#"{"kind":"progress","page":1,"pct":12.5}"#.into(),
            r#"{"kind":"progress","page":1,"pct":"12"}"#.into(),
            // selection：text 必填、1–4000 字
            r#"{"kind":"selection","page":1}"#.into(),
            r#"{"kind":"selection","text":"","page":1}"#.into(),
            r#"{"kind":"selection","text":5,"page":1}"#.into(),
            format!(
                r#"{{"kind":"selection","text":"{}","page":1}}"#,
                "字".repeat(MAX_TEXT + 1)
            ),
            r#"{"kind":"selection","text":"a","page":1,"color":"red"}"#.into(),
            // highlight：四色以外、缺 text、text／note 型別不對或太長、缺位置、多欄位
            r#"{"kind":"highlight","color":"purple","text":"x","page":1}"#.into(),
            r#"{"kind":"highlight","text":"x","page":1}"#.into(),
            r#"{"kind":"highlight","color":"red","text":"x"}"#.into(),
            r#"{"kind":"highlight","color":"red","page":1}"#.into(),
            r#"{"kind":"highlight","color":"red","text":"","page":1}"#.into(),
            r#"{"kind":"highlight","color":"red","text":3,"page":1}"#.into(),
            format!(
                r#"{{"kind":"highlight","color":"red","text":"{}","page":1}}"#,
                "a".repeat(MAX_TEXT + 1)
            ),
            r#"{"kind":"highlight","color":"red","text":"x","note":7,"page":1}"#.into(),
            format!(
                r#"{{"kind":"highlight","color":"red","text":"x","note":"{}","page":1}}"#,
                "a".repeat(MAX_TEXT + 1)
            ),
            r#"{"kind":"highlight","color":"red","text":"x","page":1,"id":1}"#.into(),
            // wiki：slug 1–200 字、沒有控制字元、不多欄位
            r#"{"kind":"wiki"}"#.into(),
            r#"{"kind":"wiki","slug":""}"#.into(),
            r#"{"kind":"wiki","slug":3}"#.into(),
            r#"{"kind":"wiki","slug":"a\nb"}"#.into(),
            format!(r#"{{"kind":"wiki","slug":"{}"}}"#, "a".repeat(201)),
            r#"{"kind":"wiki","slug":"a","page":1}"#.into(),
            // unhighlight／edithighlight：id 是 1..2^53 的整數；edit 要有 color 或 note，color 四色、note ≤ 4000 字
            r#"{"kind":"unhighlight"}"#.into(),
            r#"{"kind":"unhighlight","id":0}"#.into(),
            r#"{"kind":"unhighlight","id":"9"}"#.into(),
            r#"{"kind":"unhighlight","id":1.5}"#.into(),
            r#"{"kind":"unhighlight","id":9007199254740992}"#.into(),
            r#"{"kind":"unhighlight","id":9,"page":1}"#.into(),
            r#"{"kind":"edithighlight","id":9}"#.into(),
            r#"{"kind":"edithighlight","color":"red"}"#.into(),
            r#"{"kind":"edithighlight","id":9,"color":"purple"}"#.into(),
            r#"{"kind":"edithighlight","id":9,"note":3}"#.into(),
            r#"{"kind":"edithighlight","id":9,"note":null}"#.into(),
            format!(
                r#"{{"kind":"edithighlight","id":9,"note":"{}"}}"#,
                "a".repeat(MAX_TEXT + 1)
            ),
            r#"{"kind":"edithighlight","id":9,"color":"red","text":"x"}"#.into(),
        ];
        for body in bad {
            assert_eq!(parse_msg(&body), None, "{body} 應該丟掉");
        }
        // 整則太長
        let long = format!(r#"{{"kind":"ready"{}}}"#, " ".repeat(MAX_MSG));
        assert_eq!(parse_msg(&long), None);
    }

    #[test]
    fn highlight_location_like_web() {
        let a = annotation_of(Color::Green, "一句 \"話\"", "", &At::Page(4), 0);
        assert_eq!(a.kind, "highlight");
        assert_eq!(a.color, "green");
        assert_eq!(a.note, None);
        let loc: serde_json::Value = serde_json::from_str(&a.location).unwrap();
        assert_eq!(loc, serde_json::json!({"page": 4, "text": "一句 \"話\""}));
        let n = annotation_of(
            Color::Blue,
            "x",
            "筆記",
            &At::Cfi("epubcfi(/6/2)".into()),
            0,
        );
        assert_eq!(
            (n.kind.as_str(), n.location.as_str(), n.note.as_deref()),
            ("note", "epubcfi(/6/2)", Some("筆記"))
        );
        assert_eq!(n.color, "blue");
        assert_ne!(a.client_id, n.client_id);
        // 存回去的劃線，paint 畫得回來
        let saved = |x: &NewAnnotation| note(1, &x.location);
        let js = paint_js(&[saved(&a), saved(&n)]);
        assert!(js.contains(r#""page":4"#) && js.contains(r#""cfi":"epubcfi(/6/2)""#));
        assert!(!js.contains("nth"));
        // 同一頁第三個一樣的字：存得下、畫得回同一處，頁碼照樣讀得到
        let third = annotation_of(Color::Red, "x", "", &At::Page(4), 2);
        assert_eq!(
            location_at(&third.location),
            Some((BookKind::Pdf, At::Page(4)))
        );
        assert!(paint_js(&[saved(&third)]).contains(r#""nth":2"#));
    }

    #[test]
    fn paint_takes_cfi_and_pdf_json() {
        let js = paint_js(&[
            note(1, "epubcfi(/6/4!/4/2,/1:0,/1:5)"),
            note(2, r#"{"page":3,"text":"一句 \"話\" </script>"}"#),
            note(3, "壞的"),
            note(4, r#"{"page":-1,"text":"x"}"#),
        ]);
        let arg = js
            .strip_prefix("window.nook && window.nook.paint(")
            .and_then(|s| s.strip_suffix(')'))
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(arg).unwrap();
        assert_eq!(
            v,
            serde_json::json!([
                {"id": 1, "color": "yellow", "quote": "x", "note": null, "at": "", "cfi": "epubcfi(/6/4!/4/2,/1:0,/1:5)"},
                {"id": 2, "color": "yellow", "quote": "x", "note": null, "at": "", "page": 3, "text": "一句 \"話\" </script>"},
            ])
        );
    }

    #[test]
    fn 匯出筆記_照書裡的先後_格式同網頁版() {
        let mut a = note(1, "epubcfi(/6/10!/4/2,/1:0,/1:5)");
        a.selected_text = "第二章的\n兩行".into();
        a.note = Some("  我的想法 ".into());
        let b = note(2, "epubcfi(/6/4[id/9]!/4/2[x],/3:7,/3:9)");
        let c = note(3, "epubcfi(/6/4!/4/2,/1:0,/1:5)");
        assert_eq!(
            notes_md("書\n名", &[a, b, c], "2026-12-17 09:05"),
            "# 書 名 — 閱讀筆記\n\n> x\n\n---\n\n> x\n\n---\n\n\
             > 第二章的\n> 兩行\n\n**筆記：** 我的想法\n\n---\n\n匯出時間：2026-12-17 09:05\n"
        );
        let cfi = "epubcfi(/6/4[id/9]!/4/2[x],/3:7,/3:9)";
        assert_eq!(place(&note(2, cfi)), [6, 4, 4, 2, 3, 7]);
        let p = [
            note(1, r#"{"page":12,"text":"x"}"#),
            note(2, r#"{"page":3,"text":"x"}"#),
        ];
        let md = notes_md("t", &p, "");
        assert!(
            md.find("> — p.3").unwrap() < md.find("> — p.12").unwrap(),
            "{md}"
        );
    }

    #[test]
    fn 匯出的檔名_不會跑到別的資料夾() {
        assert_eq!(notes_file("../../a:b\\c\u{0} \"x\"?"), "a b c x-筆記.md");
        assert_eq!(notes_file(" .. "), "這本書-筆記.md");
        assert_eq!(notes_file(&"字".repeat(200)).chars().count(), 86);
    }

    #[test]
    fn note_at_reads_both_formats() {
        let cfi = "epubcfi(/6/4!/4/2,/1:0,/1:5)";
        assert_eq!(
            note_at(&note(1, cfi)),
            Some((BookKind::Epub, At::Cfi(cfi.into())))
        );
        assert_eq!(
            note_at(&note(2, r#"{"page":4,"text":"x"}"#)),
            Some((BookKind::Pdf, At::Page(4)))
        );
        // 純頁碼 "12" 是網頁版舊書籤的寫法，跟劃線共用同一個解析，算第 12 頁
        assert_eq!(note_at(&note(3, "12")), Some((BookKind::Pdf, At::Page(12))));
        assert_eq!(note_page(&note(3, "12")).as_deref(), Some("第 12 頁"));
        assert_eq!(note_page(&note(1, cfi)), None);
        for bad in [r#"{"page":0}"#, r#"{"page":-1}"#, "0", "javascript:x"] {
            assert_eq!(note_at(&note(3, bad)), None, "{bad}");
        }
    }

    #[test]
    fn links_js_is_json_not_string_glue() {
        let l: BookLinks = serde_json::from_value(serde_json::json!({"links": [
            {"q": "一句</script>\"),alert(1)//", "page": 3,
             "refs": [{"page": "slug-1", "title": "標題", "claim": "主張"}]}
        ]}))
        .unwrap();
        let js = links_js(&l);
        let arg = js
            .strip_prefix("window.nook && window.nook.links(")
            .and_then(|s| s.strip_suffix(')'))
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(arg).unwrap();
        assert_eq!(v[0]["q"], "一句</script>\"),alert(1)//");
        assert_eq!(v[0]["page"], 3);
        assert_eq!(v[0]["refs"][0]["page"], "slug-1");
    }

    #[test]
    fn progress_round_trip() {
        let p = progress_of(&At::Page(12), Some(40));
        assert_eq!(p.location.as_deref(), Some("12"));
        assert_eq!(p.percentage, Some(40.));
        assert_eq!(at_of(&p, BookKind::Pdf), Some(At::Page(12)));
        let c = progress_of(&At::Cfi("epubcfi(/6/8)".into()), None);
        assert_eq!(c.page, None);
        // 沒有百分比就不送（後端不覆寫）
        assert_eq!(c.percentage, None);
        assert_eq!(
            at_of(&c, BookKind::Epub),
            Some(At::Cfi("epubcfi(/6/8)".into()))
        );
        // 網頁只存了 location 字串、或存了壞的
        let only_loc = Progress {
            location: Some("7".into()),
            ..Progress::default()
        };
        assert_eq!(at_of(&only_loc, BookKind::Pdf), Some(At::Page(7)));
        let bad = Progress {
            location: Some("javascript:x".into()),
            page: Some(0),
            ..Progress::default()
        };
        assert_eq!(at_of(&bad, BookKind::Pdf), None);
        assert_eq!(at_of(&bad, BookKind::Epub), None);
    }

    #[test]
    fn book_served_from_cache_only() {
        let d = std::env::temp_dir().join(format!("nook-reader-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let c = BookCache::open(&d).unwrap();
        let mut p = c.begin(5, BookKind::Pdf).unwrap();
        p.write_all(b"%PDF-1.7").unwrap();
        let path = c.commit(p).unwrap();
        assert_eq!(
            book_reply(Some(&c), "5", None),
            BookReply::Whole {
                path: path.clone(),
                kind: BookKind::Pdf,
                len: 8
            }
        );
        assert_eq!(
            book_reply(Some(&c), "5?x#y", Some("bytes=2-3")),
            BookReply::Slice {
                path,
                kind: BookKind::Pdf,
                start: 2,
                end: 3,
                len: 8
            }
        );
        assert_eq!(
            book_reply(Some(&c), "5", Some("bytes=8-")),
            BookReply::Unsatisfiable { len: 8 }
        );
        for bad in ["abc", "../Cargo.toml", "99999", "05", "", "5/x", "%35"] {
            assert_eq!(
                book_reply(Some(&c), bad, None),
                BookReply::NotFound,
                "{bad}"
            );
        }
        assert_eq!(book_reply(None, "5", None), BookReply::NotFound);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=4-7", 9), Some(Some((4, 7))));
        assert_eq!(parse_range("bytes=7-100", 9), Some(Some((7, 8))));
        assert_eq!(parse_range("bytes=-3", 9), Some(Some((6, 8))));
        assert_eq!(parse_range("bytes=9-", 9), Some(None));
        for h in [
            "bytes=1-2,4-5",
            "items=1-2",
            "bytes=5-1",
            "bytes=x-",
            "bytes=-",
            "bytes=+1-2",
            "bytes=99999999999999999999-",
        ] {
            assert_eq!(parse_range(h, 9), None, "{h}");
        }
        assert_eq!(parse_range("bytes=-0", 9), Some(None));
        assert_eq!(parse_range("bytes=-99", 9), Some(Some((0, 8))));
    }

    #[test]
    fn 開書的三樣同時問() {
        use crate::api::tests::{client, reply};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        // 三條都連上了才回：一個等完才問下一個的話，第一條會等到放棄，劃線就拿不到
        let h = std::thread::spawn(move || {
            let three: Vec<_> = (0..3).map(|_| l.accept().unwrap().0).collect();
            for mut s in three {
                let mut head = [0; 2048];
                let n = std::io::Read::read(&mut s, &mut head).unwrap();
                let body: &[u8] = match String::from_utf8_lossy(&head[..n]).contains("/progress ") {
                    true => br#"{"location":"4","page":4}"#,
                    false => b"[]",
                };
                let _ = s.write_all(&reply("200 OK", "Content-Type: application/json\r\n", body));
            }
        });
        let dir = std::env::temp_dir().join(format!("nook-start-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = BookCache::open(&dir).unwrap();
        let got = start(&client(&base), &cache, 7, BookKind::Pdf);
        assert_eq!((got.at, got.missing), (Some(At::Page(4)), None));
        h.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
