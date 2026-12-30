//! Wiki（第 4 步，Android）：跟桌面同一支 /knowledge/wiki、同一份前處理（nook_core::wiki::prepare）。
//! 一頁轉成 HTML 給 Kotlin 放進關掉 JS 的 WebView（回應 header 帶 CSP）；搜尋、書目回 JSON，Kotlin 畫原生清單。

use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jbyteArray, jfloat, jint, jstring};
use jni::JNIEnv;
use markdown::{CompileOptions, Options, ParseOptions};
use nook_core::api::{ApiError, Client};
use nook_core::cache::BookKind;
use nook_core::math::{Math, MATH_URL};
use nook_core::reader;
use nook_core::wiki_read::{self, Chapter, History, Position, Timer, TocEntry};
use nook_core::{audio, wiki};
use serde_json::{json, Value};

use crate::{api, api_err, call, fail, guard, lock, string, text, LATE};

/// 解好等 Kotlin 讀的朗讀（取樣率、s16le 單聲道）；登出清掉
static CLIP: Mutex<Option<(u32, Cursor<Vec<u8>>)>> = Mutex::new(None);
/// 每登出一次加一：拿到一半登出的不放進 CLIP
static CLIP_ROUND: AtomicU64 = AtomicU64::new(0);

/// 點到的音檔連結（`audio:`、`say:`，nook_core::audio::fetch）：拿檔、解碼、切段，`{"rate"}`，接著 wikiAudioRead 讀；錯誤 `{"error"}`。
/// 逐句的小檔多 `"wave":[0–1…],"secs"`，畫聲波圖用
pub fn clip(link: &str) -> Value {
    if !audio::playable(link) {
        return fail("不是能播的音檔連結");
    }
    let mut wave = None;
    let mut v = keep_clip(|a| {
        let got = audio::fetch(a, link)
            .unwrap_or_else(|| Err(ApiError::Parse("不是能播的音檔連結".into())))?;
        if audio::is_line(link) && !got.1.is_empty() {
            wave = Some(line_wave(got.0, &got.1));
        }
        Ok(got)
    });
    if let (Some((bars, secs)), true) = (wave, v["rate"].is_number()) {
        v["wave"] = json!(bars);
        v["secs"] = json!(secs);
    }
    v
}

fn line_wave(rate: u32, pcm: &[u8]) -> (Vec<f32>, f64) {
    let secs = (pcm.len() / 2) as f64 / rate.max(1) as f64;
    (audio::bars(pcm, audio::BARS), secs)
}

/// 剛才那段從 `at`（0–1）再讀一次：`{"rate"}`；已經換掉、登出了是錯誤
pub fn clip_seek(at: f32) -> Value {
    match lock(&CLIP).as_mut() {
        Some((rate, c)) => {
            c.set_position(audio::byte_at(c.get_ref().len(), at) as u64);
            json!({ "rate": rate })
        }
        None => fail("這段聲音已經收掉了，再點一次播放"),
    }
}

/// 拿一段聲音（取樣率, s16le 單聲道）放好等 wikiAudioRead 讀：`{"rate"}` 或錯誤。測驗音檔也走這裡
pub fn keep_clip(get: impl FnOnce(&Client) -> Result<(u32, Vec<u8>), ApiError>) -> Value {
    let round = CLIP_ROUND.load(Ordering::SeqCst);
    *lock(&CLIP) = None;
    let a = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    match get(&a) {
        Ok((rate, pcm)) => {
            let mut g = lock(&CLIP);
            if CLIP_ROUND.load(Ordering::SeqCst) != round {
                return fail("播到一半登出了");
            }
            *g = Some((rate, Cursor::new(pcm)));
            json!({ "rate": rate })
        }
        Err(e) => api_err(e),
    }
}

/// 讀進 buf：讀到幾個 byte，0 是播完（或登出清掉了）
pub fn clip_read(buf: &mut [u8]) -> usize {
    lock(&CLIP)
        .as_mut()
        .map_or(0, |(_, c)| c.read(buf).unwrap_or(0))
}

/// 登出：清掉、還在拿的不放進來
fn forget_clip() {
    let mut g = lock(&CLIP);
    CLIP_ROUND.fetch_add(1, Ordering::SeqCst);
    *g = None;
}

/// 頁面自己的腳本不跑（default-src 'none'，WebView 平常也關掉 JS）、不拿外部資源（老師畫的 SVG 直接嵌進 HTML，不用拿）；
/// 樣式由 Kotlin 寫在頁裡。allow-scripts 只是讓 App 在使用者按「請 Natasha 講解」時讀得到選的字（Kotlin 的 WikiWeb）。
/// 站內圖只准 [`IMG_BASE`]：那個網址不連網，Kotlin 攔下來交給 [`image`]，金鑰只在 Rust
pub const PAGE_CSP: &str = "sandbox allow-scripts; default-src 'none'; \
    img-src https://appassets.androidplatform.net/wiki/img/; \
    style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'";

/// 頁裡站內圖的網址開頭，後面接 `<第幾次畫>/<第幾張>`
const IMG_BASE: &str = "https://appassets.androidplatform.net/wiki/img/";

/// 開著的那頁和探索樹；登出就清
#[derive(Default)]
struct State {
    /// 登出一次加一：拿到一半登出的不放回來
    round: u64,
    /// 畫一次加一，放在圖的網址裡：換頁後舊頁的圖對不上就不給
    seq: u64,
    /// 開一頁加一：卡住的那次晚回來，不蓋掉後來開的
    ask: u64,
    page: Option<wiki::Page>,
    /// 這次畫的：麵包屑、頁名下面那塊，和站內圖的原字（第 N 張）
    head: (String, String),
    imgs: Vec<String>,
    /// 這次畫的頁換好的 markdown（[`wiki::prepare`] 的結果）：拿站內圖時照它找，不用每張圖重跑 prepare（mermaid 會重畫）
    md: String,
    site: Option<Arc<Site>>,
    /// site 是這次問過後端的；false 是上次存的，還要再問
    fresh: bool,
    /// 樹上展開的資料夾
    open: HashSet<String>,
    /// 開著的那頁每段，跟 `<div id="sN">` 同順序
    marks: Vec<Sec>,
    /// 閱讀時間累計（同桌面，規則 nook_core::wiki_read::Timer）
    timer: Timer,
    /// 後端存著的位置：沒變不再送
    saved: Option<Position>,
    /// 閱讀紀錄（下一頁提醒、先修、原書）：第一次開頁時拿一次，拿不到就不顯示
    history: Option<History>,
    history_tried: bool,
    /// 按了「先不提醒」的書（下一頁）、書首頁（先修）
    quiet_next: Option<String>,
    quiet_pre: Option<String>,
    /// 書摘頁的原書目錄（書的 id）：「原書」跳到這章
    toc: Option<(String, Vec<TocEntry>)>,
}

/// 頁裡的一段：大約從幾成開始（照字數估）、一到三級標題的錨點、標題的字。
/// 頁面沒 JS 量不到標題在哪：讀到哪照捲到幾成估，接回時跳那段的 id 是準的
#[derive(Debug, Clone, PartialEq)]
struct Sec {
    start: f32,
    anchor: Option<String>,
    title: String,
}

/// 整站的頁和排好的樹
struct Site {
    index: wiki::Index,
    tree: Vec<wiki::Node>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// 樹一次只拿一份（圖和畫面同時要時，後來的等前面那份）；前面那份卡住超過 [`LOADING_WAIT`] 就自己拿
static LOADING: Mutex<()> = Mutex::new(());
const LOADING_WAIT: Duration = Duration::from_secs(8);
/// 閱讀紀錄最多讓頁等這麼久；晚到的下一頁再用
const HISTORY_WAIT: Duration = Duration::from_millis(800);

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    f(lock(&STATE).get_or_insert_with(State::default))
}

/// 登出、過期：開過的頁、樹都不留
pub fn forget() {
    with(|s| {
        *s = State {
            round: s.round + 1,
            seq: s.seq + 1,
            ask: s.ask + 1,
            ..State::default()
        }
    });
    forget_clip();
    crate::review::forget();
}

/// 整站的頁：手上有的、上次存的都沒有才連網（圖用）
fn site() -> Result<Arc<Site>, ApiError> {
    old_site().or_else(|_| new_site())
}

/// 手上的，沒有就用上次存的；不連網
fn old_site() -> Result<Arc<Site>, ApiError> {
    let (have, round) = with(|s| (s.site.clone(), s.round));
    match have {
        Some(s) => Ok(s),
        None => put_site(api()?.last().wiki_index()?, round, false),
    }
}

/// 這次問過後端的；存著的沒變後端只回「沒變」（約 1MB 不重抓）
fn new_site() -> Result<Arc<Site>, ApiError> {
    let from = Instant::now();
    let _one = loop {
        match LOADING.try_lock() {
            Ok(g) => break Some(g),
            Err(TryLockError::Poisoned(g)) => break Some(g.into_inner()),
            Err(TryLockError::WouldBlock) if from.elapsed() > LOADING_WAIT => break None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let (have, round) = with(|s| (s.site.clone().filter(|_| s.fresh), s.round));
    if let Some(s) = have {
        return Ok(s);
    }
    put_site(api()?.wiki_index()?, round, true)
}

#[cfg(test)]
pub(crate) fn is_fresh() -> bool {
    with(|s| s.fresh)
}

/// 上次存的不蓋手上的；登出途中回來的不放
fn put_site(index: wiki::Index, round: u64, fresh: bool) -> Result<Arc<Site>, ApiError> {
    let got = Arc::new(Site {
        tree: wiki::site_tree(&index.pages),
        index,
    });
    with(|s| {
        if s.round != round {
            return Err(ApiError::Unauthorized);
        }
        if let (false, Some(have)) = (fresh, &s.site) {
            return Ok(have.clone());
        }
        s.site = Some(got.clone());
        s.fresh = fresh;
        Ok(got)
    })
}

/// 已經拿到的整站頁裡這個 slug 的標題（不連網）；目錄不列的頁（英語聽力），開著的話用它自己的標題
pub fn title_of(slug: &str) -> Option<String> {
    with(|s| {
        (s.site.as_ref().and_then(|x| x.index.pages.get(slug)))
            .map(|e| &e.title)
            .or_else(|| s.page.as_ref().filter(|p| p.slug == slug).map(|p| &p.title))
            .cloned()
    })
}

/// 已經拿到的整站頁（slug、標題），給搜尋／跳到比對；還沒拿就是空的，不在這裡連網（畫面開時另外叫 wikiTree 拿）
pub fn titles() -> Vec<(String, String)> {
    with(|s| s.site.clone()).map_or_else(Vec::new, |s| {
        s.index
            .pages
            .iter()
            .map(|(k, e)| (k.clone(), e.title.clone()))
            .collect()
    })
}

/// 這頁原稿的資料夾（大小寫照原稿）；樹還沒到先用 slug 的上一層（同桌面 wiki_images）
fn dir<'a>(slug: &'a str, site: Option<&'a Site>) -> &'a str {
    let file = site
        .and_then(|s| s.index.pages.get(slug))
        .map(|e| e.file.as_str())
        .filter(|f| !f.is_empty())
        .unwrap_or(slug);
    file.rsplit_once('/').map_or("", |(d, _)| d)
}

/// 這頁所在的每一層分類：(slug, 名字, 有自己的頁)，外層在前。首頁、最上層的頁是空的
fn place(p: &wiki::Page, site: Option<&Site>) -> Vec<(String, String, bool)> {
    (wiki::ancestors(&p.slug).into_iter())
        .map(|a| {
            let e = site.and_then(|s| s.index.pages.get(&a));
            let name = e
                .map(|e| e.title.as_str())
                .or_else(|| p.titles.get(&a).map(String::as_str))
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| leaf(&a))
                .to_owned();
            (a, name, e.is_some())
        })
        .collect()
}

/// 麵包屑 Home › 財經 › 這頁（首頁沒有）；資料夾有自己的頁才能點。規則同桌面 wiki_crumbs
fn crumbs(p: &wiki::Page, title: &str, site: Option<&Site>) -> String {
    if p.slug.is_empty() {
        return String::new();
    }
    let mut out = String::from("<p class=\"crumbs\"><a href=\"wiki:\">Home</a>");
    for (a, name, page) in place(p, site) {
        out.push_str(" › ");
        out.push_str(&match page {
            true => format!("<a href=\"wiki:{}\">{}</a>", esc(&a), esc(&name)),
            false => esc(&name),
        });
    }
    out + &format!(" › {}</p>\n", esc(title))
}

/// 頁名下面：日期、閱讀時間、標籤。標籤和分鐘有樹就用樹的（跟網頁同一份），同桌面 wiki_props
fn props(p: &wiki::Page, site: Option<&Site>) -> String {
    // 首頁是 App 自己組的，樹上那筆是後端的整站索引
    let e = (site.and_then(|s| s.index.pages.get(&p.slug))).filter(|_| !p.slug.is_empty());
    let minutes = e.map(|e| e.minutes).or(p.minutes);
    let minutes = minutes.unwrap_or_else(|| wiki::reading_minutes(&p.markdown));
    let tags = e.map(|e| e.tags.clone()).filter(|t| !t.is_empty());
    let meta: Vec<String> = p
        .date()
        .into_iter()
        .chain((minutes > 0).then(|| format!("閱讀時間約 {minutes} 分鐘")))
        .chain(p.checked().map(|c| esc(&c)))
        .chain(p.depth.as_ref().and_then(|d| d.line()))
        .collect();
    let mut out = String::new();
    if !meta.is_empty() {
        out.push_str(&format!("<p class=\"meta\">{}</p>\n", meta.join(" · ")));
    }
    let tags: String = tags
        .unwrap_or_else(|| p.tags())
        .iter()
        .map(|t| format!("<span>#{}</span>", esc(t)))
        .collect();
    if !tags.is_empty() {
        out.push_str(&format!("<p class=\"tags\">{tags}</p>\n"));
    }
    // 驗收答不出的題，點了展開（同桌面 wiki_missed）；題目是別人寫的，跳脫過
    if let Some((label, d)) = (p.depth.as_ref()).and_then(|d| Some((d.missed_label()?, d))) {
        let rows: String = (d.missed.iter())
            .map(|q| format!("<li>{}</li>", esc(q)))
            .collect();
        out.push_str(&format!(
            "<details class=\"missed\"><summary>{label}</summary><ul>{rows}</ul></details>\n"
        ));
    }
    out
}

/// 把開著的那頁畫成 HTML：`{"slug","title","html","csp","toc","place"}`；place 是這頁所在的分類名（外層在前，手機窄的時候分類列用）
fn draw(s: &mut State) -> Value {
    let Some(p) = &s.page else {
        return Value::Null;
    };
    let site = s.site.as_deref();
    let title = if p.title.is_empty() { "Wiki" } else { &p.title };
    let (md, figs, maths) = wiki::prepare(&p.markdown, &p.targets, &p.audio);
    let md = wiki::with_tries(&md, &p.headings, &p.tries);
    let imgs = wiki::images(&md, dir(&p.slug, site));
    let marked = wiki::mark_images(&md, &imgs);
    s.md = md;
    let md = marked;
    s.seq += 1;
    s.head = (crumbs(p, title, site), props(p, site));
    s.marks = marks(&md, &p.headings);
    s.imgs = imgs.into_iter().map(|(u, _)| u).collect();
    let html = page_html(title, &md, &figs, &maths, &p.backlinks)
        // 頁名跳脫過，第一個 </h1> 就是頁名的
        .replacen("</h1>\n", &format!("</h1>\n{}", s.head.1), 1)
        // 內文的 " 都跳脫過，只有 markdown 轉出來的 <img> 會有這串
        .replace(
            &format!("<img src=\"{}", wiki::IMG_URL),
            &format!("<img class=\"site\" src=\"{IMG_BASE}{}/", s.seq),
        );
    json!({
        "slug": p.slug,
        "title": title,
        "html": format!("{}{html}", s.head.0),
        "csp": PAGE_CSP,
        "toc": toc(&md),
        "place": place(p, site).into_iter().map(|(_, n, _)| n).collect::<Vec<_>>(),
        "strip": strip(s),
        "pre": prereqs(s),
        "origin": origin_json(&p.frontmatter),
    })
}

/// 從 repo／網站整理的頁（#765，同桌面 wiki_origin）：`{"label","help","links":[{"label","url"}]}`；
/// 只有一個連結就直接開、多個讓人挑。網址在 nook_core 核過（GitHub 的 owner／repo／sha、網站同一個主機），Kotlin 直接開。不是這種頁是 null
fn origin_json(fm: &std::collections::HashMap<String, Value>) -> Value {
    nook_core::wiki_sources::origin(fm).map_or(Value::Null, |o| {
        json!({
            "label": o.label, "help": o.help,
            "links": o.links.iter().map(|(l, u)| json!({"label": l, "url": u})).collect::<Vec<_>>(),
        })
    })
}

/// 這頁屬於一本書（同桌面 wiki_strip）：`{"book","step":"…建議順序第 N/M 步","next":{"slug","label"},"skipped","source":"原書"|"原書 · 本章"|"原音檔"}`；
/// 下一頁按了先不提醒、整本讀完就沒有 next；沒書是 null
fn strip(s: &State) -> Value {
    let (Some(h), Some(p)) = (s.history.as_ref(), s.page.as_ref()) else {
        return Value::Null;
    };
    let Some(b) = h.book_of(&p.slug) else {
        return Value::Null;
    };
    let step = h
        .next_step(&p.slug)
        .filter(|_| s.quiet_next.as_ref() != Some(&b.book));
    let source = b.source.as_ref().map(|x| {
        if x.is_video() {
            "原音檔"
        } else if x.page == p.slug {
            "原書 · 本章"
        } else {
            "原書"
        }
    });
    if step.is_none() && source.is_none() {
        return Value::Null;
    }
    let skipped = step.as_ref().and_then(|x| x.missed(|p| h.label(p)));
    json!({
        "book": b.title,
        "step": step.as_ref().map(|x| x.head(&b.title)),
        "next": step.as_ref().map(|x| json!({ "slug": x.next, "label": x.go(&h.label(&x.next)) })),
        "skipped": skipped,
        "source": source,
    })
}

/// 書首頁的先修（同桌面 wiki_prereqs）：`{"head":"程度：… · 讀之前要會（n/m）","rows":[{"label","slug"|null,"read"}]}`；沒有是 null
fn prereqs(s: &State) -> Value {
    let (Some(h), Some(p)) = (s.history.as_ref(), s.page.as_ref()) else {
        return Value::Null;
    };
    if s.quiet_pre.as_ref() == Some(&p.slug) {
        return Value::Null;
    }
    let Some((level, rows)) = h.prereqs(&p.slug) else {
        return Value::Null;
    };
    let done = rows.iter().filter(|r| r.read).count();
    json!({
        "head": format!("程度：{} · 讀之前要會（{done}/{}）", level.unwrap_or("未標"), rows.len()),
        "rows": rows.iter().map(|r| json!({
            "label": match &r.from { Some(f) => format!("{}（{f}）", r.label), None => r.label.clone() },
            "slug": r.page,
            "read": r.read,
        })).collect::<Vec<_>>(),
    })
}

/// 「先不提醒」：next 是這本書的下一頁提醒、pre 是這頁的先修。回 `{"strip","pre"}`（頁不用重載）
pub fn quiet(what: &str) -> Value {
    with(|s| {
        let page = s.page.as_ref().map(|p| p.slug.clone());
        match what {
            "next" => {
                s.quiet_next =
                    page.and_then(|p| Some(s.history.as_ref()?.book_of(&p)?.book.clone()));
            }
            "pre" => s.quiet_pre = page,
            _ => {}
        }
        json!({ "strip": strip(s), "pre": prereqs(s) })
    })
}

/// 「原書」：書摘頁開在正在讀的這章（原書目錄比對章名，同桌面），不然開在上次讀到的地方；原音檔到影音播那一集。
/// `{"book":{id,kind,title},"from":頁碼|EPUB 的章（[`reader::chapter_from`]）|null}`、`{"media":id,"title"}` 或 `{"error"}`
pub fn source(scroll: f32, height: f32) -> Value {
    let got = with(|s| {
        let p = s.page.as_ref()?;
        let b = s.history.as_ref()?.book_of(&p.slug)?;
        Some((b.source.clone()?, b.title.clone(), p.slug.clone()))
    });
    let Some((src, title, slug)) = got else {
        return fail("找不到這頁的原書");
    };
    let title = src.name.clone().unwrap_or(title);
    if src.is_video() {
        return json!({ "media": src.id, "title": title });
    }
    let kind = src
        .file_type
        .as_deref()
        .and_then(|f| BookKind::from_ext(&f.to_lowercase()));
    let (Some(kind), Ok(id)) = (kind, src.id.parse::<u64>()) else {
        return fail("這本書的格式 App 還打不開，請到網頁看");
    };
    // 書摘頁才比對章名（概念頁的小標題不是原書的章）；目錄拿不到就開整本，不用說
    let here = slug == src.page;
    if here && with(|s| s.toc.as_ref().is_none_or(|(i, _)| *i != src.id)) {
        if let Ok(t) = api().and_then(|a| a.wiki_book_toc(&src.id)) {
            with(|s| s.toc = Some((src.id.clone(), t)));
        }
    }
    let from = with(|s| {
        let (_, toc) = s.toc.as_ref().filter(|(i, _)| here && *i == src.id)?;
        let m = sec_at(&s.marks, scroll, height)?;
        match wiki_read::chapter_at(&m.title, toc, src.file_type.as_deref())? {
            Chapter::Page(p) => Some(p.to_string()),
            Chapter::Href(h) => Some(reader::chapter_from(&h)),
        }
    });
    json!({ "book": { "id": id, "kind": kind.ext(), "title": title }, "from": from })
}

/// 拿整站的樹（`last` 只用上次存的、不連網）：`{"page"}`，開著的那頁因為樹到了要重畫（麵包屑、標籤、圖）才有，沒變是 null
pub fn load_tree(last: bool) -> Value {
    if let Err(e) = if last { old_site() } else { new_site() } {
        return api_err(e);
    }
    with(|s| {
        let (seq, head, imgs) = (s.seq, s.head.clone(), s.imgs.clone());
        let mut page = draw(s);
        if (head, imgs) == (s.head.clone(), s.imgs.clone()) {
            s.seq = seq; // 沒變：畫面上那份的圖照舊
            page = Value::Null;
        }
        json!({ "page": page })
    })
}

/// 樹現在看得到的列（不連網）：`[{"slug","title","page":能開,"folder","open","depth"}]`，還沒拿到樹是 null；
/// toggle 是要收合、展開的資料夾（空的不動）
pub fn tree_rows(toggle: &str) -> Value {
    with(|s| {
        if !toggle.is_empty() && !s.open.remove(toggle) {
            s.open.insert(toggle.to_owned());
        }
        s.site.as_ref().map_or(Value::Null, |site| {
            wiki::tree_rows(&site.tree, &s.open)
                .into_iter()
                .map(|(depth, n)| {
                    json!({
                        "slug": n.slug, "title": n.title, "page": n.page,
                        "folder": n.folder(), "open": n.folder() && s.open.contains(&n.slug), "depth": depth,
                    })
                })
                .collect()
        })
    })
}

/// 分類樹現在看得到的標題（給 Natasha 的 visible）；樹還沒到是空的
pub(crate) fn tree_titles() -> Vec<String> {
    with(|s| {
        let Some(site) = &s.site else {
            return Vec::new();
        };
        wiki::tree_rows(&site.tree, &s.open)
            .into_iter()
            .take(nook_core::natasha::VISIBLE_MAX)
            .map(|(_, n)| n.title.clone())
            .collect()
    })
}

/// 給 Natasha 的 wiki.anchor：`slug` 那頁捲到 scroll、整頁高 height 時在哪一小節（[`wiki_read::place`]）；開著的不是那頁就不給
pub(crate) fn place_at(slug: &str, scroll: f32, height: f32) -> Option<String> {
    with(|s| {
        s.page.as_ref().filter(|p| p.slug == slug)?;
        let k = part_at(&s.marks, scroll, height);
        wiki_read::place(&wiki::sections(&s.md), k)
    })
}

/// 頁裡的一張站內圖，`path` 是 [`IMG_BASE`] 後面那段；帶金鑰拿，看檔頭不是 png／jpeg／gif／webp 的不給。
/// 這頁真的有、但拿不到的給 [`wiki::NO_IMAGE`]（唯一會給的 SVG）；不是這頁的是 None
pub fn image(path: &str) -> Option<Vec<u8>> {
    let (seq, n) = path.split_once('/')?;
    let (seq, n): (u64, usize) = (seq.parse().ok()?, n.parse().ok()?);
    let (url, md, slug) = with(|s| {
        (s.seq == seq).then(|| {
            Some((
                s.imgs.get(n)?.clone(),
                s.md.clone(),
                s.page.as_ref()?.slug.clone(),
            ))
        })
    })??;
    // 圖照原稿的資料夾放：等樹到；樹拿不到就用 slug 猜
    let site = site().ok();
    let (_, path) = wiki::images(&md, dir(&slug, site.as_deref()))
        .into_iter()
        .find(|(u, _)| *u == url)?;
    let got = api().and_then(|a| a.wiki_image(&path)).ok();
    let known = |b: &Vec<u8>| {
        let webp = b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP";
        webp || b.starts_with(b"\x89PNG\r\n\x1a\n")
            || b.starts_with(&[0xFF, 0xD8, 0xFF])
            || b.starts_with(b"GIF8")
    };
    Some(got.filter(known).unwrap_or_else(|| wiki::NO_IMAGE.into()))
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn leaf(slug: &str) -> &str {
    slug.rsplit('/').next().unwrap_or(slug)
}

/// 不是 Wiki 頁、排法一樣的（晶片課的推導）：`{"html","csp"}`；站內圖不拿
pub fn plain_page(title: &str, md: &str) -> Value {
    let none = Default::default();
    let (md, figs, maths) = wiki::prepare(md, &none, &Default::default());
    json!({ "html": page_html(title, &md, &figs, &maths, &[]), "csp": PAGE_CSP })
}

/// 頁內容的 HTML（標題、內文、連到這頁的）。原始 HTML 一律跳脫；
/// 要留 wiki: 連結得開 allow_dangerous_protocol（javascript: 也會留下，但頁面沒 JS、CSP 擋腳本，Kotlin 只處理 wiki: 和 https）。
/// figs 是 prepare 挑出來、過了白名單的 SVG，maths 是排好的數學式：`<img src="nook-fig:N" …>`、
/// `<img src="nook-math:N" …>` 換成第 N 張（換不到的圖 CSP 本來就擋）
pub fn page_html(
    title: &str,
    md: &str,
    figs: &[String],
    maths: &[Math],
    backlinks: &[String],
) -> String {
    let opts = Options {
        parse: ParseOptions::gfm(),
        compile: CompileOptions {
            allow_dangerous_protocol: true,
            ..CompileOptions::gfm()
        },
    };
    let mut out = format!("<h1>{}</h1>\n", esc(title));
    // 照 nook_core::wiki::sections 一段一段包 <div id="sN">（同桌面一段一段畫），目錄跳到那段
    let mut n = 0;
    for (k, sec) in wiki::sections(md).iter().enumerate() {
        out.push_str(&format!("<div id=\"s{k}\">\n"));
        for b in wiki::blocks(&sec.md) {
            match b {
                // gfm 的 markdown 不會出錯（沒開 mdx）；真的錯了就當純文字
                wiki::Block::Md(md) => out.push_str(&cell_widths(
                    &markdown::to_html_with_options(md, &opts)
                        .unwrap_or_else(|_| format!("<pre>{}</pre>", esc(md))),
                )),
                wiki::Block::Chart { kind, payload } => {
                    out.push_str(&chart_html(n, kind, payload));
                    n += 1;
                }
            }
        }
        out.push_str("</div>\n");
    }
    let mut out = inline_svg(&out, figs, maths);
    if !backlinks.is_empty() {
        out.push_str("\n<h2 class=\"back\">連到這頁的</h2>\n<ul class=\"back\">");
        for s in backlinks {
            // 跟 prepare 一樣：slug 有 < > " 換行就不連（後端正規化過，不會有）
            if s.contains(['<', '>', '"', '\n']) {
                continue;
            }
            out.push_str(&format!(
                "<li><a href=\"wiki:{}\">{}</a></li>",
                esc(s),
                esc(leaf(s))
            ));
        }
        out.push_str("</ul>");
    }
    out
}

/// 表格的每一格照字數給最小寬度，最多 7 個字寬：手機上三、四欄不會擠到一欄剩一兩個字，放不下就左右捲。
/// 單位用 lh（格子的行高是 1.6 個字），跟著 textZoom 走；內文的 `<` 都跳脫過，`<td`、`<th` 一定是真的格子
fn cell_widths(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find("<t") {
        // `<table>`、`<tr>`、`<thead>` 不是格子
        let cell =
            (rest[i + 2..].strip_prefix(['d', 'h'])).is_some_and(|r| r.starts_with(['>', ' ']));
        let head = i + if cell { 3 } else { 2 };
        out.push_str(&rest[..head]);
        rest = &rest[head..];
        if !cell {
            continue;
        }
        let cell = &rest[..rest.find("</t").unwrap_or(rest.len())];
        let (mut tag, mut em) = (true, 0.0_f64);
        for c in cell.chars() {
            match c {
                '<' => tag = true,
                '>' => tag = false,
                _ if !tag => em += if c.is_ascii() { 0.6 } else { 1.0 },
                _ => {}
            }
        }
        // 往上進位：2 個字是 1.25lh，寫成 1.2 就差一點放不下，變成一字一行
        let lh = (em.min(7.0) / 1.6 * 10.0).ceil() / 10.0;
        out.push_str(&format!(" style=\"min-width:{lh:.1}lh\""));
    }
    out.push_str(rest);
    out
}

/// 圖本來多寬（px）：`width`，沒寫或寫百分比就看 `viewBox`
fn svg_width(svg: &str) -> Option<f32> {
    let tag = &svg[..svg.find('>')?];
    let attr = |name: &str| tag[tag.find(name)? + name.len()..].split('"').next();
    let px = |v: &str| v.trim_end_matches("px").trim().parse::<f32>().ok();
    attr(" width=\"")
        .and_then(px)
        .or_else(|| {
            px(attr(" viewBox=\"")?
                .split([' ', ','])
                .filter(|x| !x.is_empty())
                .nth(2)?)
        })
        .filter(|w| w.is_finite() && *w > 0.)
}

/// markdown 轉出來的 `<img src="nook-…:N" alt="…">` 換成內嵌的 SVG，從頭到尾掃一次（有的頁幾百條數學式）。
/// 標題、內文、alt 的 `<` `"` 都跳脫過，不會有假的 `<img src="`；alt 裡的 `>` 也是 `&gt;`
fn inline_svg(html: &str, figs: &[String], maths: &[Math]) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find("<img src=\"nook-") {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find('>').map_or(rest.len(), |j| j + 1);
        let tag = &rest[..end];
        let attr = |name: &str| {
            let v = &tag[tag.find(name)? + name.len()..];
            v.split('"').next()
        };
        let url = attr("src=\"").unwrap_or("");
        let nth = |p: &str| url.strip_prefix(p)?.parse::<usize>().ok();
        if let Some(svg) = nth(wiki::FIG_URL).and_then(|n| figs.get(n)) {
            // 寬圖縮到七成五還放不下就在框裡左右捲（CSS 的 --w），字才看得清楚
            let w = svg_width(svg).map_or(String::new(), |w| {
                format!(" style=\"--w:{}px\"", (w * 0.75).round())
            });
            let (svg, own) = wiki::fig_html(svg);
            let own = if own { " own" } else { "" };
            out.push_str(&format!("<span class=\"fig{own}\"{w}>{svg}</span>"));
        } else if let Some(m) = nth(MATH_URL).and_then(|n| maths.get(n)) {
            let class = if m.block { "math block" } else { "math" };
            out.push_str(&format!(
                "<span class=\"{class}\" role=\"img\" aria-label=\"{}\">{}</span>",
                esc(&m.tex),
                m.svg_em()
            ));
        } else {
            out.push_str(tag);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Wiki 的 K 線圖寫成內嵌 SVG（頁面 CSP 不准外部、data: 圖，內嵌的 SVG 不算資源）；畫不出來寫一行說明
/// shortcut: Rust 不知道 WebView 多寬，固定照 520 寬畫、CSS 縮到滿版（字跟著縮放）；要準再讓 Kotlin 把寬度傳進來
fn chart_html(id: usize, kind: &str, payload: &str) -> String {
    use nook_draw::wiki_chart::{EstMeasurer, Palette, TextMeasurer, WikiChart};
    let m = || Box::new(EstMeasurer) as Box<dyn TextMeasurer>;
    let Some(mut c) = WikiChart::new(kind, payload, &Palette::neutral(), 520.0, &m) else {
        return "<p>（圖：請在網頁看）</p>\n".into();
    };
    let svg = c.svg(id).replacen(
        "<svg ",
        "<svg style=\"width:100%;height:auto;display:block\" role=\"img\" ",
        1,
    );
    let title = if c.title.is_empty() {
        String::new()
    } else {
        format!(
            "<div style=\"font-size:14px;font-weight:600\">{}</div>",
            esc(&c.title)
        )
    };
    format!("<div class=\"chart\" style=\"margin:16px 0\">{title}{svg}</div>\n")
}

/// 目錄：有標題的段 `[{"id":"sN","level","title"}]`，id 對到 page_html 的 `<div id>`
fn toc(md: &str) -> Vec<Value> {
    wiki::sections(md)
        .iter()
        .enumerate()
        .filter(|(_, s)| s.level > 0 && !s.title.is_empty())
        .map(|(k, s)| json!({ "id": format!("s{k}"), "level": s.level, "title": s.title }))
        .collect()
}

/// 一頁打不開：`error` 是整句（沒寫的頁不說打不開），Kotlin 照寫
fn page_err(e: ApiError) -> Value {
    let note = wiki::page_note(&e);
    let mut v = api_err(e);
    v["error"] = json!(note);
    v
}

/// 長按連結先看一眼（連網，不換頁、不算讀過）：`{"title","meta"?,"text"}` 或錯誤
pub fn peek(slug: &str) -> Value {
    match api().and_then(|a| a.wiki_page(slug)) {
        Ok(p) => {
            let k = wiki::Peek::new(&p);
            json!({ "title": k.title, "meta": k.meta(), "text": k.text })
        }
        Err(e) => page_err(e),
    }
}

/// 一頁（空的是首頁）：`{"slug","title","html","csp","toc"}`；樹上展開到這頁。
/// `anchor` 是要停在哪一節：有這節就多一個 `"jump":"sN"`（同 [`start`]）
pub fn page(slug: &str, anchor: Option<&str>) -> Value {
    let ask = ask();
    let mut v = match get_page(ask, |a| a.wiki_page(slug)) {
        Ok(v) => v,
        Err(e) => return page_err(e),
    };
    if let Some(k) = anchor.and_then(|a| with(|s| (s.ask == ask).then(|| jump(&s.marks, a))?)) {
        v["jump"] = json!(k);
    }
    v
}

/// 那一節在頁上的 id（page_html 的 `<div id>`）
fn jump(marks: &[Sec], anchor: &str) -> Option<String> {
    let k = (marks.iter()).position(|m| m.anchor.as_deref() == Some(anchor))?;
    Some(format!("s{k}"))
}

fn ask() -> u64 {
    with(|s| {
        s.ask += 1;
        s.ask
    })
}

/// `get` 拿到的那頁畫出來；ask 之後又開了別頁就不放
fn get_page(
    ask: u64,
    get: impl FnOnce(&Arc<Client>) -> Result<wiki::Page, ApiError>,
) -> Result<Value, ApiError> {
    let round = with(|s| s.round);
    let a = api()?;
    // 閱讀紀錄只拿一次，跟頁一起拿；拿不到就不顯示下一頁提醒、先修
    let history = (!with(|s| std::mem::replace(&mut s.history_tried, true))).then(|| {
        let (a, (tx, rx)) = (a.clone(), std::sync::mpsc::channel());
        std::thread::spawn(move || {
            let h = a.wiki_history();
            with(|s| {
                if s.round == round && s.history.is_none() {
                    s.history = h.ok();
                }
            });
            let _ = tx.send(());
        });
        rx
    });
    let p = get(&a)?;
    if let Some(rx) = history {
        let _ = rx.recv_timeout(HISTORY_WAIT);
    }
    with(|s| {
        if s.round != round {
            return Err(ApiError::Unauthorized);
        }
        if s.ask != ask {
            return Err(ApiError::Network(LATE.into()));
        }
        s.open.extend(wiki::ancestors(&p.slug));
        s.open.insert(p.slug.clone());
        if let (Some(old), Some(h)) = (&s.page, s.history.as_mut()) {
            if h.follow(&old.slug, &p.slug) {
                let (a, from) = (a.clone(), old.slug.clone());
                // 沒存到只是下次又提醒一次，不打擾
                std::thread::spawn(move || a.wiki_tick(&from, 1).is_ok());
            }
        }
        s.page = Some(p);
        Ok(draw(s))
    })
}

/// 閱讀紀錄（連網，每次打開重拿）：格式看 [`crate::wiki_log::view`]
pub fn log() -> Value {
    let round = with(|s| s.round);
    match api().and_then(|a| a.wiki_history()) {
        Ok(h) => keep_history(round, |s| s.history = Some(h)),
        Err(e) => api_err(e),
    }
}

/// 標想讀、讀完，None 是取消（連網）；存到了才改這裡的，回同 [`log`]
pub fn mark(book: &str, mark: Option<wiki_read::Mark>) -> Value {
    let round = with(|s| s.round);
    match api().and_then(|a| a.wiki_mark(book, mark)) {
        Ok(()) => keep_history(round, |s| {
            if let Some(h) = s.history.as_mut() {
                match mark {
                    Some(m) => h.shelf.insert(book.into(), m),
                    None => h.shelf.remove(book),
                };
            }
        }),
        Err(e) => api_err(e),
    }
}

/// 還是同一個帳號才改，改完畫出來
fn keep_history(round: u64, f: impl FnOnce(&mut State)) -> Value {
    with(|s| {
        if s.round != round {
            return api_err(ApiError::Unauthorized);
        }
        f(s);
        match &s.history {
            Some(h) => crate::wiki_log::view(h, wiki_read::taipei_day(crate::now_ms())),
            None => json!({ "error": "閱讀紀錄還沒拿到，重新打開再試" }),
        }
    })
}

/// 每段的字數權重：圖、內嵌 SVG 算固定這麼多字（大約一張圖的高度）
const FIG_CHARS: usize = 400;
/// 頁名、麵包屑、日期那塊
const HEAD_CHARS: usize = 120;

/// 每段大約從幾成開始（0–1）和標題錨點；只留一到三級標題的錨點（同網頁、桌面）
fn marks(md: &str, headings: &[wiki::Heading]) -> Vec<Sec> {
    let secs = wiki::sections(md);
    let anchors = wiki_read::anchors(&secs, headings);
    let weight = |m: &str| -> usize {
        wiki::blocks(m)
            .iter()
            .map(|b| match b {
                wiki::Block::Md(t) => {
                    t.chars().count() + t.matches(wiki::FIG_URL).count() * FIG_CHARS
                }
                wiki::Block::Chart { .. } => FIG_CHARS,
            })
            .sum()
    };
    let ws: Vec<usize> = secs.iter().map(|x| weight(&x.md)).collect();
    let total = (HEAD_CHARS + ws.iter().sum::<usize>()).max(1) as f32;
    let mut at = HEAD_CHARS;
    secs.iter()
        .zip(anchors)
        .zip(ws)
        .map(|((sec, a), w)| {
            let start = at as f32 / total;
            at += w;
            Sec {
                start,
                anchor: a.filter(|_| sec.level <= 3),
                title: sec.title.clone(),
            }
        })
        .collect()
}

/// 捲到 scroll、整頁高 height 時，上緣附近最後一個捲過去的段（規則 wiki_read::pick_anchor）
fn sec_at(marks: &[Sec], scroll: f32, height: f32) -> Option<&Sec> {
    if height <= 0. {
        return None;
    }
    let a = wiki_read::pick_anchor(
        marks
            .iter()
            .filter_map(|m| Some((m.anchor.as_deref()?, m.start * height - scroll))),
    )?;
    marks.iter().find(|m| m.anchor.as_deref() == Some(a))
}

/// 頁首和選字選單的「請 Natasha 講解」：sel 是選的字（沒選是空的），沒選講畫面上緣那段（還在頁首、沒量到高度是第一段）。
/// `{"ask","text"}`：ask 是送她的那句（同電腦版），text 放進 seeing 的 wiki.selection；沒開頁是 `{}`
pub fn explain(scroll: f32, height: f32, sel: &str) -> Value {
    with(|s| {
        let Some(p) = &s.page else {
            return json!({});
        };
        let title = if p.title.is_empty() { "Wiki" } else { &p.title };
        explain_of(title, &s.md, &s.marks, scroll, height, sel)
    })
}

/// 捲到 scroll、整頁高 height 時上緣在第幾段（沒標題的段也算）；還在頁首、沒量到高度是第一段
fn part_at(marks: &[Sec], scroll: f32, height: f32) -> usize {
    (height > 0.)
        .then(|| {
            marks
                .iter()
                .rposition(|m| m.start * height - scroll <= wiki_read::ANCHOR_TOP)
        })
        .flatten()
        .unwrap_or(0)
}

fn explain_of(title: &str, md: &str, marks: &[Sec], scroll: f32, height: f32, sel: &str) -> Value {
    let sel = sel.trim();
    if !sel.is_empty() {
        return json!({ "ask": wiki_read::explain_ask(title, None, true), "text": sel });
    }
    // marks 跟 sections 同順序（講解不用錨點）
    let k = part_at(marks, scroll, height);
    let secs = wiki::sections(md);
    let sec = secs.get(k);
    json!({
        "ask": wiki_read::explain_ask(title, sec.map(|x| x.title.as_str()), false),
        "text": sec.map_or(String::new(), |x| wiki_read::explain_text(&x.md)),
    })
}

/// 捲到 scroll（頁的 CSS px）、整頁高 height 時，上緣附近最後一個捲過去的標題
fn anchor_at(marks: &[Sec], scroll: f32, height: f32) -> Option<String> {
    sec_at(marks, scroll, height).and_then(|m| m.anchor.clone())
}

/// 第一次進 Wiki：接回上次讀到的頁（別台讀的也接）；上次那頁不見了（404）開首頁。
/// 同 wikiPage，多一個 `"jump":"sN"` 是上次讀到的那段（Kotlin 載入時帶在 # 後面）
pub fn start() -> Value {
    let ask = ask();
    let mut pos = None;
    let got = get_page(ask, |a| {
        let (at, page) = a.wiki_start()?;
        pos = at;
        page
    });
    let got = match got {
        Err(ApiError::Http(404)) if pos.as_ref().is_some_and(|p| !p.path.is_empty()) => {
            return get_page(ask, |a| a.wiki_page("")).unwrap_or_else(page_err)
        }
        r => r,
    };
    let mut v = match got {
        Ok(v) => v,
        Err(e) => return page_err(e),
    };
    let Some(pos) = pos else { return v };
    with(|s| {
        if s.ask != ask {
            return; // 畫好後又開了別頁：段落、位置都不是這頁的
        }
        if let Some(k) = pos.anchor.as_deref().and_then(|a| jump(&s.marks, a)) {
            v["jump"] = json!(k);
        }
        s.saved = Some(pos);
    });
    v
}

/// 每 5 秒（Kotlin 排）：scroll、height 是頁的 CSS px；active 是最近 3 分鐘動過、App 在前面；seen 是看得到這頁
/// （切走、看清單、複習卡時是 false，累計的先送）；hold 是剛接回還沒自己動過（不存位置）。`{}` 或 `{"login":true}`
/// slug 是量的那時畫面上那頁：剛換頁時量到的還是上一頁的，不能記到新的這頁
pub fn tick(slug: &str, scroll: f32, height: f32, active: bool, seen: bool, hold: bool) -> Value {
    let got = with(|s| {
        let p = s.page.as_ref()?;
        let path = p.slug.clone();
        let sent = match s.timer.step(&path, wiki_read::POLL_S, active && seen) {
            None if !seen => s.timer.leave(),
            x => x,
        };
        // 送出一段就當讀過：下一頁提醒、先修跟著變（下次開頁時）
        if let (Some((p, _)), Some(h)) = (&sent, s.history.as_mut()) {
            h.mark_read(p);
        }
        let now = Position {
            anchor: anchor_at(&s.marks, scroll, height),
            path,
        };
        let save =
            (seen && !hold && now.path == slug && s.saved.as_ref() != Some(&now)).then(|| {
                s.saved = Some(now.clone());
                now
            });
        Some((sent, save))
    });
    let Some((sent, save)) = got else {
        return json!({});
    };
    let a = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    // 存不到只是少記一段、下次接到前一段，不打擾（同桌面）
    let res = [
        sent.map(|(path, secs)| a.wiki_tick(&path, secs)),
        save.map(|p| a.save_wiki_progress(&p)),
    ];
    if res
        .iter()
        .any(|r| matches!(r, Some(Err(ApiError::Unauthorized))))
    {
        return api_err(ApiError::Unauthorized);
    }
    json!({})
}

/// 搜尋：`{"hits":[{"slug","label","place","snippet"}]}`（place 是在哪個分類、哪本書底下）
pub fn search(q: &str) -> Value {
    match api().and_then(|a| a.wiki_search(q)) {
        Ok(hits) => {
            let site = old_site().ok();
            let pages = site.as_ref().map(|s| &s.index.pages);
            json!({
                "hits": hits
                    .iter()
                    .map(|h| json!({
                        "slug": h.target(),
                        "label": h.label(),
                        "place": h.place(pages),
                        "snippet": h.excerpt(),
                    }))
                    .collect::<Vec<_>>()
            })
        }
        Err(e) => api_err(e),
    }
}

/// 書目：`{"books":[{"title","pages":[{"slug","name"}]}]}`（pages 照建議的閱讀順序）
pub fn books() -> Value {
    match api().and_then(|a| a.wiki_books()) {
        Ok(books) => json!({
            "books": books
                .iter()
                .map(|b| json!({
                    "title": b.title,
                    "pages": b.pages.iter().map(|s| json!({
                        "slug": s,
                        "name": b.titles.get(s).map(String::as_str).unwrap_or_else(|| leaf(s)),
                    })).collect::<Vec<_>>(),
                }))
                .collect::<Vec<_>>()
        }),
        Err(e) => api_err(e),
    }
}

// ---- JNI ----

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiPage<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    slug: JString<'l>,
    anchor: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (slug, at) = (string(env, &slug)?, string(env, &anchor)?);
        Ok(text(page(
            &slug,
            Some(at.as_str()).filter(|a| !a.is_empty()),
        )))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiPeek<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    slug: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(peek(&string(env, &slug)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiStart<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(start())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiTick<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    slug: JString<'l>,
    scroll: jfloat,
    height: jfloat,
    active: jboolean,
    seen: jboolean,
    hold: jboolean,
) -> jstring {
    call(env, |env| {
        let slug = string(env, &slug)?;
        Ok(text(tick(
            &slug,
            scroll,
            height,
            active != 0,
            seen != 0,
            hold != 0,
        )))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiQuiet<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(quiet(&string(env, &what)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiSource<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    scroll: jfloat,
    height: jfloat,
) -> jstring {
    call(env, |_| Ok(text(source(scroll, height))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiExplain<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    scroll: jfloat,
    height: jfloat,
    sel: JString<'l>,
) -> jstring {
    call(env, |env| {
        Ok(text(explain(scroll, height, &string(env, &sel)?)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiAudio<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    link: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(clip(&string(env, &link)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiAudioSeek<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    at: jfloat,
) -> jstring {
    call(env, |_| Ok(text(clip_seek(at))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiAudioRead<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    buf: JByteArray<'l>,
) -> jint {
    guard(&mut env, 0, |env| {
        let len = env.get_array_length(&buf)? as usize;
        let mut b = vec![0u8; len];
        let n = clip_read(&mut b);
        // jbyte 是 i8
        let s: Vec<i8> = b[..n].iter().map(|&x| x as i8).collect();
        env.set_byte_array_region(&buf, 0, &s)?;
        Ok(n as jint)
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiSearch<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    q: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(search(&string(env, &q)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiBooks<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(books())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiTree<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(load_tree(false))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiTreeRows<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    toggle: JString<'l>,
) -> jstring {
    call(env, |env| {
        let rows = tree_rows(&string(env, &toggle)?);
        Ok(text(json!({ "rows": rows })))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiImage<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    path: JString<'l>,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        Ok(match image(&string(env, &path)?) {
            Some(b) => env.byte_array_from_slice(&b)?.into_raw(),
            None => std::ptr::null_mut(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 指定的那一節才有_jump() {
        let sec = |a: Option<&str>| super::Sec {
            start: 0.,
            anchor: a.map(Into::into),
            title: String::new(),
        };
        let m = [sec(None), sec(Some("a")), sec(Some("b"))];
        assert_eq!(super::jump(&m, "b").as_deref(), Some("s2"));
        assert_eq!(super::jump(&m, "沒有"), None);
    }

    #[test]
    fn 表格每格照字數給最小寬度() {
        let h = page_html(
            "t",
            "| 欄位 | b |\n|---|--:|\n| 四個中文 | **這一格的字很多很多**，要折行 |\n\n`<td>`",
            &[],
            &[],
            &[],
        );
        assert!(h.contains("<thead>"), "{h}");
        assert!(h.contains("<th style=\"min-width:1.3lh\">欄位</th>"), "{h}");
        assert!(
            h.contains("<td style=\"min-width:2.5lh\">四個中文</td>"),
            "{h}"
        );
        assert!(
            h.contains("<td style=\"min-width:4.4lh\" align=\"right\"><strong>"),
            "{h}"
        );
        assert_eq!(h.matches("min-width").count(), 4, "{h}");
    }

    #[test]
    fn 音檔連結_不是站內的回錯_登出或過期後讀不到() {
        let _g = crate::test_global();
        for bad in ["wiki:x", "audio:/api/v1/x.mp3", "say:"] {
            assert_eq!(clip(bad)["error"], "不是能播的音檔連結", "{bad}"); // 沒登入也先認連結
        }
        *lock(&CLIP) = Some((8000, Cursor::new(vec![1, 2, 3, 4])));
        assert_eq!(clip_read(&mut [0u8; 8]), 4);
        // 聲波圖點一半：從第二個樣本再讀
        assert_eq!(clip_seek(0.5)["rate"], 8000);
        let mut b = [0u8; 8];
        assert_eq!((clip_read(&mut b), &b[..2]), (2, &[3u8, 4][..]));
        crate::set_token("http://127.0.0.1:9", None).unwrap(); // 過期走這條（按登出也會叫 forget）
        assert_eq!(clip_read(&mut [0u8; 8]), 0);
        assert!(clip_seek(0.)["error"].is_string());
        assert_eq!(line_wave(4, &[0; 16]).1, 2.);
    }

    #[test]
    fn 讀到哪_照捲到幾成估標題_四級以下不算() {
        let h = |level, text: &str, anchor: &str| wiki::Heading {
            level,
            text: text.into(),
            anchor: anchor.into(),
        };
        let body = "字".repeat(380);
        let md = format!("前言{body}\n\n## 甲\n\n{body}\n\n#### 丁\n\n{body}\n\n## 乙\n\n{body}\n");
        let m = marks(
            &md,
            &[h(2, "甲", "jia"), h(4, "丁", "ding"), h(2, "乙", "yi")],
        );
        assert_eq!(m.len(), 4);
        let a: Vec<_> = m.iter().map(|x| x.anchor.as_deref()).collect();
        assert_eq!(a, [None, Some("jia"), None, Some("yi")]);
        assert_eq!(m[3].title, "乙");
        assert!(
            m.windows(2).all(|w| w[0].start < w[1].start) && m[0].start > 0.,
            "{m:?}"
        );
        // 整頁 4000 高：還在前言是 None；捲到甲那段附近是甲；捲過丁還是甲；捲到乙是乙
        let at = |f: f32| anchor_at(&m, f * 4000., 4000.);
        assert_eq!(at(0.), None);
        assert_eq!(at(m[1].start).as_deref(), Some("jia"));
        assert_eq!(at(m[2].start + 0.05).as_deref(), Some("jia"));
        assert_eq!(at(m[3].start).as_deref(), Some("yi"));
        assert_eq!(anchor_at(&m, 100., 0.), None); // 還沒量到高度
    }

    #[test]
    fn 請natasha講解_選的字_畫面上那段_頁首講整頁() {
        let h = |text: &str, anchor: &str| wiki::Heading {
            level: 2,
            text: text.into(),
            anchor: anchor.into(),
        };
        let body = "字".repeat(380);
        let md = format!("前言{body}\n\n## 甲\n\n甲的{body}\n\n## 乙\n\n乙的{body}\n");
        let m = marks(&md, &[h("甲", "jia"), h("乙", "yi")]);
        let ex = |f: f32, sel: &str| explain_of("均線", &md, &m, f * 4000., 4000., sel);
        let v = ex(0., " 選的字 ");
        assert_eq!(
            (&v["ask"], &v["text"]),
            (&json!("講解我在「均線」選的這段"), &json!("選的字"))
        );
        let v = ex(m[2].start, "");
        assert_eq!(v["ask"], "講解「均線」的〈乙〉這一段");
        assert!(v["text"].as_str().unwrap().contains("乙的"));
        assert_eq!(
            ex(m[1].start + 0.05, "")["ask"],
            "講解「均線」的〈甲〉這一段"
        );
        // 還在頁首、前言那段沒標題：講整頁；沒量到高度也一樣
        assert_eq!(ex(0., "")["ask"], "講解「均線」這頁在講什麼");
        assert_eq!(
            explain_of("均線", &md, &m, 900., 0., "")["ask"],
            "講解「均線」這頁在講什麼"
        );
    }

    #[test]
    fn 接回上次那段_沒動不存_閱讀時間累計到_30_秒才送() {
        let _g = crate::test_global();
        let replies: Vec<&'static str> = vec![
            r#"{"path":"fin/ma","anchor":"yi"}"#,
            r#"{"slug":"fin/ma","title":"均線","markdown":"前言\n\n## 甲\n\n內文\n\n## 乙\n\n內文\n",
                "headings":[{"level":2,"text":"甲","anchor":"jia"},{"level":2,"text":"乙","anchor":"yi"}]}"#,
            " {}", // 閱讀紀錄（沒有書）
            "{}",  // 讀到哪（捲回甲）
            "{}",  // 閱讀時間 30 秒
        ];
        let (site, h) = serve_seq(replies);
        crate::set_token(&site, Some("k".into())).unwrap();
        let v = start();
        assert_eq!((&v["slug"], &v["jump"]), (&json!("fin/ma"), &json!("s2")));
        // 剛接回、還沒動：不存；位置沒變也不存；5 秒一次，累計不到 30 秒不送
        assert_eq!(tick("fin/ma", 0., 1000., true, true, true), json!({}));
        assert_eq!(tick("fin/ma", 900., 1000., true, true, false), json!({}));
        // 量的時候畫面上還是別頁：不記到這頁
        assert_eq!(tick("a", 800., 1000., false, true, false), json!({}));
        // 捲回甲（頁很短，甲在八成多）：存；第 6 次（30 秒）送閱讀時間
        for _ in 0..3 {
            tick("fin/ma", 800., 1000., true, true, false);
        }
        tick("fin/ma", 800., 1000., true, true, false);
        let reqs = h.join().unwrap();
        assert!(
            reqs[0].starts_with("GET /knowledge/wiki/progress"),
            "{reqs:?}"
        );
        assert!(
            reqs[2].starts_with("GET /knowledge/wiki/history "),
            "{reqs:?}"
        );
        assert!(
            reqs[3].contains(r#""anchor":"jia""#) && reqs[3].contains(r#""path":"fin/ma""#),
            "{reqs:?}"
        );
        assert!(
            reqs[4].contains("/history/tick") && reqs[4].contains(r#""seconds":30"#),
            "{reqs:?}"
        );
        crate::set_token("http://127.0.0.1:9", None).unwrap();
        assert_eq!(tick("fin/ma", 0., 1000., true, false, false), json!({})); // 登出：沒有頁，不連網
    }

    #[test]
    fn 一段一段包_id_目錄對得上() {
        let md = "前言\n\n## 甲 [x](<wiki:a>)\n\n內文\n\n```\n## 不是標題\n```\n\n### 乙\n";
        let h = page_html("t", md, &[], &[], &[]);
        assert!(h.contains("<div id=\"s0\">\n<p>前言</p>"), "{h}");
        assert!(h.contains("<div id=\"s1\">\n<h2>甲"), "{h}");
        assert!(h.contains("<div id=\"s2\">\n<h3>乙</h3>"), "{h}");
        assert_eq!(h.matches("<div id=").count(), 3, "{h}");
        let t = toc(md);
        assert_eq!(t.len(), 2);
        assert_eq!(
            (
                t[0]["id"].as_str(),
                t[0]["title"].as_str(),
                t[0]["level"].as_u64()
            ),
            (Some("s1"), Some("甲 x"), Some(2))
        );
        assert_eq!(t[1]["id"], "s2");
    }

    #[test]
    fn 原始_html_跳脫_wiki_連結留著() {
        let h = page_html(
            "<均線>",
            "看 [均線](<wiki:財經/均線>)\n\n<script>alert(1)</script>\n\n[x](javascript:alert(1))",
            &[],
            &[],
            &["a/b\"c".into(), "財經/rsi".into()],
        );
        assert!(h.starts_with("<h1>&lt;均線&gt;</h1>"));
        assert!(
            h.contains("<a href=\"wiki:%E8%B2%A1%E7%B6%93/%E5%9D%87%E7%B7%9A\">均線</a>")
                || h.contains("<a href=\"wiki:財經/均線\">均線</a>"),
            "{h}"
        );
        assert!(!h.contains("<script>"), "{h}");
        assert!(h.contains("&lt;script&gt;"), "{h}");
        // 反向連結：有 " 的不連，正常的連
        assert!(!h.contains("a/b"), "{h}");
        assert!(
            h.contains("<li><a href=\"wiki:財經/rsi\">rsi</a></li>"),
            "{h}"
        );
    }

    #[test]
    fn 圖本來多寬() {
        assert_eq!(svg_width("<svg width=\"900\" height=\"3\">"), Some(900.));
        assert_eq!(
            svg_width("<svg viewBox=\"0 0 720 3\" stroke-width=\"2\">"),
            Some(720.)
        );
        assert_eq!(
            svg_width("<svg width=\"100%\" viewBox=\"0,0,640,3\">"),
            Some(640.)
        );
        assert_eq!(svg_width("<svg><rect width=\"9\"/></svg>"), None);
        let h = inline_svg(
            "<img src=\"nook-fig:0\">",
            &["<svg width=\"900\"></svg>".into()],
            &[],
        );
        assert_eq!(
            h,
            "<span class=\"fig\" style=\"--w:675px\"><svg width=\"900\"></svg></span>"
        );
    }

    #[test]
    fn 內嵌圖換成_svg_別的圖照舊() {
        let (md, figs, maths) = wiki::prepare(
            "<figure><svg><text>1</text></svg><figcaption>甲</figcaption></figure>\n\n![x](https://e/x.png)",
            &Default::default(),
            &Default::default(),
        );
        let h = page_html("t", &md, &figs, &maths, &[]);
        assert!(
            h.contains("<span class=\"fig\"><svg><text>1</text></svg></span>"),
            "{h}"
        );
        assert!(!h.contains("nook-fig:"), "{h}");
        assert!(h.contains("https://e/x.png"), "{h}");
    }

    #[test]
    fn 數學式換成跟著字級的_svg() {
        let (md, figs, maths) = wiki::prepare(
            "因為 $\\hat y<1$ 和 $\\hat y<1$：\n\n$$\\frac{a}{b}$$\n\n![x](nook-math:9)",
            &Default::default(),
            &Default::default(),
        );
        let h = page_html("t", &md, &figs, &maths, &[]);
        let inline = "<span class=\"math\" role=\"img\" aria-label=\"\\hat y&lt;1\"><svg ";
        assert_eq!(h.matches(inline).count(), 2, "{h}");
        assert!(
            h.contains(
                "<p><span class=\"math block\" role=\"img\" aria-label=\"\\frac{a}{b}\"><svg "
            ),
            "{h}"
        );
        assert!(h.contains("fill=\"currentColor\""), "{h}");
        // 沒有的那張留著 <img，CSS 不顯示
        assert_eq!(h.matches("nook-math:").count(), 1, "{h}");
    }

    #[test]
    fn k線圖寫成內嵌_svg_字有跳脫() {
        let md = concat!(
            "前面\n\n```wiki-chart kline\n",
            r#"{"title":"<script>x</script>","t":["2024-01-02","2024-01-03"],"o":[1,2],"h":[2,3],"l":[1,2],"c":[2,3],"marks":[{"t":"2024-01-03","kind":"note","short":"<b>"}]}"#,
            "\n```\n\n```wiki-chart kline\n壞掉\n```\n後面\n"
        );
        let h = page_html("t", md, &[], &[], &[]);
        assert!(
            h.contains("<p>前面</p>") && h.contains("<p>後面</p>"),
            "{h}"
        );
        assert_eq!(h.matches("<svg style=").count(), 1, "{h}");
        assert!(
            h.contains("&lt;script&gt;x&lt;/script&gt;") && !h.contains("<script>"),
            "{h}"
        );
        assert!(!h.contains("<b>") && h.contains("&lt;b&gt;"), "{h}");
        assert!(h.contains("（圖：請在網頁看）"), "{h}");
        assert!(!h.contains("wiki-chart"), "{h}");
    }

    #[test]
    fn csp_不跑腳本不拿外部資源() {
        assert!(PAGE_CSP.starts_with("sandbox allow-scripts; default-src 'none';"));
        assert!(!PAGE_CSP.contains("script-src") && !PAGE_CSP.contains("allow-same-origin"));
        // 圖只准自家那段網址（不連網、Kotlin 攔下來的）
        assert!(PAGE_CSP.contains(&format!("img-src {IMG_BASE};")));
        assert!(IMG_BASE.starts_with(crate::ORIGIN));
    }

    /// 假後端：照順序回 replies，第 i 個是第 i 則回給誰（第一行和內文，去掉空白、換行）；
    /// 閱讀紀錄、讀到哪（`{"path"` 開頭的那則）跟頁一起拿、先後不一定：那兩則只給它們；
    /// 一起先拿的首頁沒有準備回的（分類、多問一次的閱讀紀錄）回 404
    fn serve_seq(replies: Vec<&'static str>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::Write;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let mut got = vec![String::new(); replies.len()];
            while got.iter().any(String::is_empty) {
                let (mut s, _) = l.accept().unwrap();
                let (mut req, mut b) = (String::new(), [0u8; 4096]);
                let whole = |r: &str| {
                    r.split_once("\r\n\r\n").is_some_and(|(h, b)| {
                        match h.to_ascii_lowercase().split("content-length: ").nth(1) {
                            Some(n) => b.len() >= n.lines().next().unwrap().trim().parse().unwrap(),
                            None => true,
                        }
                    })
                };
                while !whole(&req) {
                    let k = s.read(&mut b).unwrap();
                    req.push_str(&String::from_utf8_lossy(&b[..k]));
                }
                let kind = |r: &str| match r {
                    r if r.starts_with(' ') => "history ",
                    r if r.starts_with(r#"{"path""#) => "progress ",
                    _ => "",
                };
                let ask = req.strip_prefix("GET /knowledge/wiki/").unwrap_or("");
                let want = (["history ", "progress ", "tree "].into_iter())
                    .find(|k| ask.starts_with(k))
                    .unwrap_or("");
                let Some(i) =
                    (0..replies.len()).find(|&i| got[i].is_empty() && kind(replies[i]) == want)
                else {
                    write!(
                        s,
                        "HTTP/1.1 404 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap();
                    continue;
                };
                let body = replies[i];
                write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                let (head, body) = req.split_once("\r\n\r\n").unwrap();
                got[i] = format!(
                    "{} {}",
                    head.lines().next().unwrap(),
                    body.replace([' ', '\n'], "")
                );
            }
            got
        });
        (site, h)
    }

    #[test]
    fn 書的頁_下一頁提醒_先修_原書開到這章() {
        let _g = crate::test_global();
        let page = |slug: &str, md: &str, heads: &str| -> &'static str {
            format!(
                r#"{{"slug":"{slug}","title":"{slug}","markdown":"{md}","headings":[{heads}]}}"#
            )
            .leak()
        };
        let (site, h) = serve_seq(vec![
            page("fin", "首頁", ""),
            r#" {"read_paths":[],"books":[
                {"book":"fin","title":"技術分析","pages":["fin","fin/ma","fin/kd"],"titles":{"fin/ma":"均線","fin/kd":"KD"},
                 "level":"入門","prereqs":[{"page":"base"},{"missing":"微積分"}],
                 "source":{"kind":"book","id":"7","page":"fin/ma","name":"原書","file_type":"pdf"}},
                {"book":"base","title":"基礎","pages":["base"],"source":{"kind":"video","id":"m9","page":"base"}}]}"#,
            page("fin/kd", "KD", ""),
            page(
                "fin/ma",
                r"前言\n\n## 第1章 起\n\n內文\n\n## 第2章 均線\n\n內文\n",
                r#"{"level":2,"text":"第1章 起","anchor":"c1"},{"level":2,"text":"第2章 均線","anchor":"c2"}"#,
            ),
            r#"{"toc":[{"title":"第1章 起","page":3},{"title":"第2章 均線","page":15}]}"#,
            page("base", "基礎", ""),
        ]);
        crate::set_token(&site, Some("k".into())).unwrap();
        forget();
        let v = super::page("fin", None);
        assert_eq!(
            v["strip"],
            json!({"book":"技術分析","step":"技術分析 · 建議順序第 2/3 步",
                "next":{"slug":"fin/ma","label":"下一頁：均線"},"skipped":null,"source":"原書"})
        );
        assert_eq!(
            v["pre"],
            json!({"head":"程度：入門 · 讀之前要會（0/2）","rows":[
                {"label":"基礎","slug":"base","read":false},{"label":"微積分","slug":null,"read":false}]})
        );
        assert_eq!(quiet("pre")["pre"], Value::Null);
        // 跳著讀：前面沒讀的列出來；先不提醒之後同一本書都不提，原書鈕還在
        let v = super::page("fin/kd", None);
        assert_eq!(v["strip"]["skipped"], json!("沒讀的：技術分析、均線"));
        assert_eq!(v["strip"]["next"]["slug"], json!("fin"));
        assert_eq!(v["strip"]["next"]["label"], json!("先補第 1 步：技術分析"));
        assert_eq!(
            v["strip"]["step"],
            json!("技術分析 · 這頁前面還有 2 頁沒讀")
        );
        let q = quiet("next");
        assert_eq!(
            (&q["strip"]["next"], &q["strip"]["source"]),
            (&Value::Null, &json!("原書"))
        );
        // 書摘頁：捲到第 2 章，原書開在目錄那章的頁
        let v = super::page("fin/ma", None);
        assert_eq!(v["strip"]["source"], json!("原書 · 本章"));
        assert_eq!(
            source(1000., 1000.),
            json!({"book":{"id":7,"kind":"pdf","title":"原書"},"from":"15"})
        );
        assert_eq!(source(0., 1000.)["from"], Value::Null, "還在前言：開整本");
        // 原音檔到影音
        super::page("base", None);
        assert_eq!(source(0., 1000.), json!({"media":"m9","title":"基礎"}));
        let reqs = h.join().unwrap();
        assert!(
            reqs[4].starts_with("GET /knowledge/wiki/book-toc/7 "),
            "{reqs:?}"
        );
        crate::set_token("http://127.0.0.1:9", None).unwrap();
        assert!(source(0., 1000.)["error"].is_string());
    }

    /// 閱讀紀錄卡著不回：頁最多多等 [`HISTORY_WAIT`]，照樣打開
    #[test]
    fn 閱讀紀錄卡住_頁照開() {
        use std::io::Write;
        let _g = crate::test_global();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        let (over, held) = std::sync::mpsc::channel::<()>();
        let h = std::thread::spawn(move || {
            let mut stuck = None;
            for _ in 0..2 {
                let (mut s, _) = l.accept().unwrap();
                let mut b = [0u8; 4096];
                let k = s.read(&mut b).unwrap();
                if b[..k].starts_with(b"GET /knowledge/wiki/history ") {
                    stuck = Some(s);
                    continue;
                }
                let body = r#"{"slug":"fin","title":"財經","markdown":"內文"}"#;
                write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            let _ = held.recv_timeout(Duration::from_secs(20));
            stuck.is_some()
        });
        crate::set_token(&site, Some("k".into())).unwrap();
        forget();
        let from = Instant::now();
        let v = super::page("fin", None);
        assert!(v["html"].is_string(), "{v}");
        assert!(
            from.elapsed() < Duration::from_secs(5),
            "{:?}",
            from.elapsed()
        );
        over.send(()).unwrap();
        assert!(h.join().unwrap());
        crate::set_token("http://127.0.0.1:9", None).unwrap();
    }

    /// 假後端：照路徑回，記下每個請求的路徑和有沒有帶金鑰
    fn serve(n: usize) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::Write;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            (0..n)
                .map(|_| {
                    let (mut s, _) = l.accept().unwrap();
                    let (mut req, mut b) = (Vec::new(), [0u8; 4096]);
                    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                        let k = s.read(&mut b).unwrap();
                        req.extend_from_slice(&b[..k]);
                    }
                    let req = String::from_utf8_lossy(&req).into_owned();
                    let path = req.split(' ').nth(1).unwrap().to_owned();
                    assert!(req.to_lowercase().contains("authorization: bearer k"), "{req}");
                    let body: &[u8] = if path.ends_with("/wiki/tree") {
                        r#"{"pages":[{"slug":"fin","title":"財經","file":"Fin/index.md"},
                            {"slug":"fin/ma","title":"均線","tags":["技術分析","<b>"],"minutes":3,"file":"Fin/Sub/ma.md"},
                            {"slug":"dev/rust","title":"Rust"}]}"#.as_bytes()
                    } else if path.contains("/wiki/page/") {
                        r#"{"slug":"fin/ma","title":"均線","modified":"2026-12-01T08:00:00",
                            "frontmatter":{"check":"role","verified_by":"<b>x"},
                            "depth":{"asked":10,"correct":9,"missed":["為什麼 <img onerror=1>"],"state":"writing"},
                            "markdown":"看圖 ![k](k.png) ![x](https://e.com/x.png) ![h](h.png)\n\n## 進場\n黃金交叉。"}"#.as_bytes()
                    } else if path.ends_with("/k.png") {
                        b"\x89PNG\r\n\x1a\nabc"
                    } else {
                        b"<html>"
                    };
                    write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                    s.write_all(body).unwrap();
                    path
                })
                .collect()
        });
        (site, h)
    }

    #[test]
    fn 樹到了補麵包屑和標籤_圖照原稿資料夾拿_登出就清() {
        let _g = crate::test_global();
        let (site, h) = serve(6);
        crate::set_token(&site, Some("k".into())).unwrap();
        forget();
        assert_eq!(tree_rows(""), Value::Null);
        // 先看一眼：只有字，不換頁
        assert_eq!(
            peek("fin/ma"),
            json!({"title": "均線", "meta": "閱讀時間約 1 分鐘", "text": "看圖"})
        );
        assert!(with(|s| s.page.is_none()));
        let j = page("fin/ma", None);
        let html = j["html"].as_str().unwrap();
        // 樹還沒到：資料夾先寫 slug、不能點；分鐘自己估
        assert!(html.starts_with("<p class=\"crumbs\"><a href=\"wiki:\">Home</a> › fin › 均線</p>\n<h1>均線</h1>\n<p class=\"meta\">2026-12-01 · 閱讀時間約 1 分鐘 · &lt;b&gt;x 核過（自報） · 驗收答對 9/10 題，補寫中</p>"), "{html}");
        // 題目是別人寫的：跳脫過
        assert!(
            html.contains(
                "<summary>答不出的 1 題</summary><ul><li>為什麼 &lt;img onerror=1&gt;</li></ul>"
            ),
            "{html}"
        );
        assert_eq!(j["place"], json!(["fin"]));
        let j = load_tree(false);
        assert_eq!(
            j["page"]["place"],
            json!(["財經"]),
            "手機的分類列跟麵包屑同一份名字"
        );
        let html = j["page"]["html"].as_str().unwrap();
        assert!(
            html.contains("› <a href=\"wiki:fin\">財經</a> › 均線"),
            "{html}"
        );
        assert!(
            html.contains("閱讀時間約 3 分鐘")
                && html.contains("<span>#技術分析</span><span>#&lt;b&gt;</span>"),
            "{html}"
        );
        // 只有站內圖換成自家網址；金鑰不在頁裡
        assert_eq!(html.matches("class=\"site\"").count(), 2, "{html}");
        assert!(html.contains("<img src=\"https://e.com/x.png\""), "{html}");
        let at = html.find(IMG_BASE).unwrap() + IMG_BASE.len();
        let seq = &html[at..at + html[at..].find('/').unwrap()];
        assert_eq!(load_tree(false)["page"], Value::Null); // 沒變不重畫，也不再連網
        assert!(image(&format!("{seq}/0")).unwrap().starts_with(b"\x89PNG"));
        // 回來的不是圖：原位寫拿不到
        assert_eq!(
            image(&format!("{seq}/1")).unwrap(),
            wiki::NO_IMAGE.as_bytes()
        );
        for bad in ["0/0", "x/0", "../../x", "", &format!("{seq}/9")] {
            assert!(image(bad).is_none(), "{bad}");
        }
        assert_eq!(
            h.join().unwrap()[4..],
            ["/wiki/Fin/Sub/k.png", "/wiki/Fin/Sub/h.png"]
        );
        // 樹：開著的那頁的資料夾展開；按一下收起來
        let names = |v: Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|r| format!("{}{}", r["depth"], r["title"].as_str().unwrap()))
                .collect()
        };
        assert_eq!(names(tree_rows("")), ["0dev", "0財經", "1均線"]);
        // 給 Natasha 的：捲到哪一小節、分類樹看得到的；不是開著的那頁不報位置
        let see = |here: Value| serde_json::to_value(crate::natasha::seeing(&here).fit()).unwrap();
        assert_eq!(
            see(json!({"screen":"wiki","wiki":"fin/ma","scroll":0,"height":1000})),
            json!({"screen":"wiki","wiki":{"slug":"fin/ma","anchor":"（開頭）"}})
        );
        assert_eq!(
            see(
                json!({"screen":"wiki","wiki":"fin/ma","scroll":999.5,"height":1000,"selection":"黃金","list":"tree"})
            ),
            json!({"screen":"wiki","wiki":{"slug":"fin/ma","anchor":"進場","selection":"黃金"},"visible":["dev","財經","均線"]})
        );
        assert_eq!(place_at("fin", 999., 1000.), None);
        assert_eq!(names(tree_rows("fin")), ["0dev", "0財經"]);
        assert_eq!(tree_titles(), ["dev", "財經"]);
        crate::set_token(&site, None).unwrap();
        assert_eq!(tree_rows(""), Value::Null);
        assert!(image(&format!("{seq}/0")).is_none());
    }
}
