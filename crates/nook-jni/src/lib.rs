//! Android 經 JNI 用 nook-core（設計稿 v5 §1：Kotlin 不自己打 HTTP、不自己判斷白名單）。
//! Java 宣告在 `java/org/quarktech/nook/NativeNook.java`。回傳照 qt-jni 的 NativeCore：JSON 字串，
//! 錯誤是 `{"error":"…"}`，金鑰失效要重新登入的多一個 `"login":true`。
//!
//! 狀態放在 Rust（設計稿 §3.2：摺開、摺合不丟狀態）：書的快取、這把金鑰的連線、正在讀的那本（劃線、還沒送的位置）。
//! 會連網的（books、cover、openBook、message、flush、closeBook、loginExchange）不要在 UI 執行緒叫；
//! openBook、message、flush、closeBook 在同一條背景執行緒照順序叫（Kotlin 的 `net`）。

use std::collections::{BTreeMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock, Weak};

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jbyteArray, jfloat, jlong, jstring};
use jni::JNIEnv;
use nook_core::api::{
    Annotation, ApiError, AppRelease, Book, BookFormat, Bookmark, Client, Domain, Domains, Got,
    Token, APP_ANDROID, MAX_BOOK_BYTES,
};
use nook_core::cache::{BookCache, BookKind};
use nook_core::look::{self, Look};
pub(crate) use nook_core::picture::raster;
use nook_core::place::{self, Keep};
use nook_core::reader::{self, At, BookReply, Msg, NoteChange, Start};
use nook_core::shelf::{self, Filter, Sort};
use serde_json::{json, Value};

mod anna;
mod avatar;
mod catalog;
mod chat;
mod chip;
mod chip_map;
mod classroom;
mod deep;
mod find;
mod hold;
mod journey;
mod lab;
mod lesson;
mod links;
mod llm;
mod llm_code;
mod llm_map;
mod llm_math;
mod media;
mod mychip;
mod natasha;
mod podcast;
mod prop;
mod review;
mod rich;
mod study;
mod thread;
mod trend;
mod upload;
mod wiki;
mod wiki_log;
mod wiki_src;
mod words;

/// 閱讀器頁面（Google 保留給 App 的網域，WebViewAssetLoader 供應，不往外連）
pub const ORIGIN: &str = "https://appassets.androidplatform.net";

/// appassets 網域底下有的檔：網址路徑（WebViewAssetLoader 給的，"/" 後面那段）、APK assets 裡的檔
/// （gradle 把 repo 的 web/ 放進 assets）、Content-Type。跟桌面版 web/mod.rs 的 FILES 同一張；表外的一律 404
const ASSETS: &[(&str, &str, &str)] = &[
    ("reader.html", "reader.html", "text/html"),
    ("reader.js", "reader.js", "text/javascript"),
    ("pdf.mjs", "vendor/pdf.min.mjs", "text/javascript"),
    (
        "pdf.worker.mjs",
        "vendor/pdf.worker.min.mjs",
        "text/javascript",
    ),
    ("epub.js", "vendor/epub.min.js", "text/javascript"),
    ("jszip.js", "vendor/jszip.min.js", "text/javascript"),
];

static CACHE: OnceLock<BookCache> = OnceLock::new();
/// 正在下載的書各收到多少（[`fetch_progress`]）；下載完那筆就讀不到了
static GOT: Mutex<BTreeMap<u64, Weak<Got>>> = Mutex::new(BTreeMap::new());
static API: RwLock<Option<Arc<Client>>> = RwLock::new(None);
static OPEN: Mutex<Option<Open>> = Mutex::new(None);
/// 書架上次拿到的書，搜尋和篩選都在這份上做（不每打一個字就連網）
static SHELF: Mutex<Vec<Book>> = Mutex::new(Vec::new());
/// 書架清掉一次加 1：books() 拿到一半登出或換金鑰，回來時對不上就不寫回（同書的快取的登出輪數）
static SHELF_ROUND: AtomicU64 = AtomicU64::new(0);
/// 拿書架的號碼（先問的小）和寫進 [`SHELF`] 的那次：卡住的那次晚回來，不蓋掉後來拿到的
static SHELF_ASK: AtomicU64 = AtomicU64::new(0);
static SHELF_GOT: AtomicU64 = AtomicU64::new(0);

/// 清掉書架（登出、過期、換金鑰）；在鎖裡加輪數，books() 寫回前看得到
fn forget_shelf() {
    let mut g = lock(&SHELF);
    SHELF_ROUND.fetch_add(1, Ordering::SeqCst);
    g.clear();
    catalog::forget();
}

/// 書架上那本的書名（「在聊：…」用）；書架還沒拿到是 None
pub(crate) fn book_title_of(id: &str) -> Option<String> {
    let id: i64 = id.parse().ok()?;
    (lock(&SHELF).iter().find(|b| b.id == id)).map(|b| b.title().to_owned())
}

/// 正在讀的那本
struct Open {
    id: u64,
    /// 頁面 ready 時畫回去
    notes: Vec<Annotation>,
    marks: Vec<Bookmark>,
    /// 頁面報的最新位置，flush 才送（Kotlin 等 1.5 秒沒再翻頁才叫）
    unsent: Option<(At, Option<u8>)>,
    /// 頁面回報的位置怎麼存
    keep: Keep,
    /// 開書時劃線或書籤沒拿到的那句；匯出會少，先不給匯出
    missing: Option<String>,
    kind: BookKind,
    /// 拿過頁邊標記的頁（EPUB 記 0 = 全本）
    linked: HashSet<u32>,
    /// 給 Natasha 的 context：現在在哪（開書的位置、之後頁面報的）、最後選的字
    at: Option<At>,
    /// 頁面報過位置沒有；報過的，有沒有照常記（true 就是再開會接回那裡）
    told: Option<bool>,
    selection: Option<String>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn open() -> MutexGuard<'static, Option<Open>> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// 後來又拿了一次，這次的不要了（Kotlin 照它自己的號碼丟掉，看不到這句）
const LATE: &str = "已經換成後來那次了";

fn fail(msg: impl Into<String>) -> Value {
    json!({ "error": msg.into() })
}

fn api_err(e: ApiError) -> Value {
    json!({ "error": e.to_string(), "login": matches!(e, ApiError::Unauthorized) })
}

fn api() -> Result<Arc<Client>, ApiError> {
    API.read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or(ApiError::Unauthorized)
}

/// 書的快取放 `dir`（App 的私人資料夾）。開一次就好，之後再叫不做事
pub fn init(dir: &str) -> Result<(), String> {
    if CACHE.get().is_none() {
        let c = BookCache::open(dir).map_err(|e| format!("開不了書的快取：{e}"))?;
        let _ = CACHE.set(c);
    }
    chip::set_dir(dir);
    Ok(())
}

/// 換金鑰（None 是登出）
pub fn set_token(site: &str, token: Option<String>) -> Result<(), String> {
    forget_shelf(); // 換金鑰或登出：上一個金鑰拿到的書不留
    let c = match token {
        Some(t) => Some(Arc::new({
            let c = Client::new(site, Some(Token(t))).map_err(|e| e.to_string())?;
            match CACHE.get() {
                Some(b) => c.keep_in(b.kept()),
                None => c,
            }
        })),
        None => {
            media::forget();
            natasha::forget();
            study::forget();
            wiki::forget(); // 過期也走這條，不只按登出
            words::forget();
            None
        }
    };
    let out = c.is_none();
    let mut g = API.write().unwrap_or_else(|e| e.into_inner());
    let same = matches!((&*g, &c), (Some(a), Some(b)) if a.same_login(b));
    let now = c.clone();
    *g = c;
    drop(g);
    if let Some(a) = &now {
        words::bind(a); // 這台記的單字、還沒送的是別人的就清掉
    }
    if !same {
        chip::forget(); // 換帳號：上一個帳號開的範例不留
        llm::forget_train(); // 送去訓練的那筆也不再看
        journey::forget();
        chip_map::forget();
        lab::forget();
        mychip::forget();
        llm_map::forget();
        llm_code::forget();
        lesson::forget(); // 同一把再設一次（Activity 重建）時，上到一半的課留著
        natasha::drop_figures();
        natasha::drop_cards();
        nook_core::chat::forget(); // 量過的回音也不留給下一個帳號（同電腦版 natasha_reset）
        natasha::stop_board_sync();
        common_pad_jni::forget(); // 上一個帳號的手寫板
        words::forget();
    }
    if out {
        natasha::stop_models();
        // 過期也清下載的書和讀到哪（同電腦版 login::forget）：換另一個帳號登入時，不能把上一個帳號沒送的位置送過去
        if let Err(e) = nook_core::sign_out(None, CACHE.get(), chip::dir()) {
            eprintln!("nook: {e}");
        }
        let _ = trend::forget(); // 金鑰拿掉之後才清；登出（sign_out）那條會回報錯誤
    }
    Ok(())
}

/// 一鍵授權第一步：`{"url","verifier","state"}`，App 存 verifier、state，用瀏覽器開 url
pub fn login_start(site: &str, client: &str, device: &str) -> Value {
    let p = qt_auth::Pkce::new();
    let url = qt_auth::authorize_url_for(client, site, &p, device);
    json!({ "url": url, "verifier": p.verifier, "state": p.state })
}

/// 一鍵授權第二步：`{"key":"qtk_…"}` 或 `{"error":"…"}`
pub fn login_exchange(site: &str, code: &str, verifier: &str) -> Value {
    match qt_auth::exchange(site, code, verifier) {
        Ok(key) => json!({ "key": key }),
        Err(e) => fail(e),
    }
}

fn book_json(b: &Book) -> Value {
    json!({
        "id": b.id,
        "title": b.title(),
        "author": b.author,
        "kind": b.file_type.as_deref().and_then(BookKind::from_ext).map(BookKind::ext),
        "percent": shelf::percent(b),
        "done": shelf::finished(b),
        "wiki": shelf::wiki_badge(b),
        // 排隊、整理中做到哪那句
        "step": shelf::wiki_step(b),
        "page": shelf::wiki_page(b),
        // 派給哪一科整理（照名冊派給科技：…）；長按選單第一行
        "routed": shelf::wiki_routed(b),
        // 還沒排進 Wiki：長按選單有「整理到 Wiki」
        "ingest": shelf::can_ingest(b),
        // 下載原檔的預設檔名（同桌面）
        "save": b.save_name(),
    })
}

/// 篩選列：`{"top":[{id,name,count,subs:[{id,name,count}]}],"levels":[{key,label,count}],"natures":[…],"total"}`；書架和圖書館都用
fn domains_json(d: &Domains) -> Value {
    let n = |x: &Domain| json!({ "id": x.id, "name": x.name, "count": x.book_count });
    let counts = |all: &[(&str, &str)], m: &std::collections::HashMap<String, i64>| {
        all.iter()
            .map(|(k, l)| json!({ "key": k, "label": l, "count": m.get(*k).copied().unwrap_or(0) }))
            .collect::<Vec<_>>()
    };
    json!({
        "top": d.domains.iter().filter(|x| x.parent_id.is_none()).map(|x| {
            let mut v = n(x);
            v["subs"] = d.domains.iter().filter(|c| c.parent_id == Some(x.id)).map(n).collect();
            v
        }).collect::<Vec<_>>(),
        "levels": counts(&d.levels(), &d.level_counts),
        "natures": counts(&d.natures(), &d.nature_counts),
        "total": d.total_count,
    })
}

/// 排序那排：`[{key,label}]`
fn keyed(all: &[(&str, &str)]) -> Value {
    all.iter()
        .map(|(k, l)| json!({ "key": k, "label": l }))
        .collect()
}

/// 書架：連網拿書和分類，存在 SHELF，回 [`shelf_pick`] 沒篩選時的樣子，再加
/// `"domains"`（[`domains_json`]；分類拿不到不擋書架，回 null）、`"sorts":[{key,label}]`、
/// `"poll"`：有書在整理進 wiki，過這麼多毫秒再拿一次（0 是不用）
/// catch_up：先補送上次沒送成的讀到哪（只在存進度的那條執行緒上用，才不會跟正在存的搶）；分類另外拿（[`shelf_domains`]）
pub fn books(catch_up: bool) -> Value {
    let ask = SHELF_ASK.fetch_add(1, Ordering::SeqCst) + 1;
    let round = SHELF_ROUND.load(Ordering::SeqCst); // 先記輪數再拿金鑰：兩步中間換金鑰也比得出來
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    // 上次沒送成的讀到哪先補送，拿回來的書架才是新的
    if let Some(c) = CACHE.get().filter(|_| catch_up) {
        let reading = open().as_ref().map(|b| b.id);
        place::catch_up(&api, c, reading);
    }
    let list = match api.list_books() {
        Ok(l) => l,
        Err(e) => return api_err(e),
    };
    shelf_put(list, ask, round)
}

/// 開頁先放上次存的那份（`page`：books、domains、media、classroom〔`arg` 是老師，沒有就是整頁〕、vocab），
/// 樣子跟拿新的那支一樣；沒存過是 `{"error"}`，Kotlin 就照舊等。不連網
pub fn last(page: &str, arg: Option<&str>, width: f32) -> Value {
    let round = SHELF_ROUND.load(Ordering::SeqCst);
    let a = match api() {
        Ok(a) => a.last(),
        Err(e) => return api_err(e),
    };
    match page {
        "books" => match a.list_books() {
            Ok(l) => shelf_put(l, 0, round),
            Err(e) => api_err(e),
        },
        "domains" => json!({ "domains": a.shelf_domains().ok().as_ref().map(domains_json) }),
        "media" => media::list_of(&a),
        "classroom" => classroom::classroom_of(&a, arg, width),
        "vocab" => study::vocab_of(&a),
        "wiki" => wiki::load_tree(true),
        "chip" => chip::examples_of(&a),
        _ => fail("沒有這一頁"),
    }
}

/// 拿到的書寫進 [`SHELF`]，回 [`books`] 那份。`ask` 0 是上次存的：已經有書就不蓋
fn shelf_put(list: Vec<Book>, ask: u64, round: u64) -> Value {
    {
        let mut g = lock(&SHELF);
        if SHELF_ROUND.load(Ordering::SeqCst) != round {
            return fail("拿書架的途中換了帳號，請重新整理"); // 不寫回上一個金鑰拿到的書
        }
        if ask == 0 {
            if g.is_empty() {
                *g = list;
            }
        } else if ask > SHELF_GOT.load(Ordering::SeqCst) {
            SHELF_GOT.store(ask, Ordering::SeqCst);
            *g = list;
        }
    }
    let busy = shelf::wiki_busy(&lock(&SHELF));
    let mut v = shelf_pick("", &Filter::default(), "recent");
    v["sorts"] = keyed(&shelf::SORTS.map(|(k, _, l)| (k, l)));
    v["poll"] = json!(if busy {
        nook_core::media::WIKI_POLL_MS
    } else {
        0
    });
    v
}

/// 書架篩選列的分類（連網）：`{"domains"}`；拿不到是 `{"domains":null}`，篩選列就不出。跟書分開拿，慢了書先出來
pub fn shelf_domains() -> Value {
    let got = api().and_then(|a| a.shelf_domains());
    json!({ "domains": got.ok().as_ref().map(domains_json) })
}

/// 在上次拿到的書上搜尋、篩選、排序（同桌面 shelf::pick）：
/// `{"books":[{id,title,author,kind,percent,done,wiki:徽章的字,page:點徽章開的 wiki 頁}],"resume":[…最多 3 本],"total","reads":[{key,label,count}]（讀到哪那排，都沒讀過是空的）}`；有搜尋或篩選時 resume 是空的
pub fn shelf_pick(query: &str, f: &Filter, sort: &str) -> Value {
    let sort = shelf::SORTS
        .iter()
        .find(|(k, ..)| *k == sort)
        .map_or(Sort::Recent, |(_, s, _)| *s);
    let all = lock(&SHELF);
    let filtering = !query.trim().is_empty() || !f.is_empty();
    json!({
        "books": shelf::pick(&all, query, f, sort).into_iter().map(book_json).collect::<Vec<_>>(),
        "resume": if filtering { Vec::new() } else { shelf::continue_reading(&all, 3).into_iter().map(book_json).collect() },
        "total": all.len(),
        "reads": shelf::read_counts(&all).into_iter().map(|(key, _, label, count)| json!({ "key": key, "label": label, "count": count })).collect::<Vec<_>>(),
    })
}

/// 封面：只回 PNG、JPEG、WebP、GIF（看檔頭），其他（例如 SVG）和拿不到的都是 None
pub fn cover(id: i64) -> Option<Vec<u8>> {
    api().ok()?.thumbnail(id).ok().filter(|b| raster(b))
}

fn kind_of(f: BookFormat) -> BookKind {
    match f {
        BookFormat::Pdf => BookKind::Pdf,
        BookFormat::Epub => BookKind::Epub,
    }
}

/// 書檔不在這支手機上就下載（大本的要好一陣子）
fn fetch(
    api: &Client,
    cache: &BookCache,
    id: u64,
    kind: BookKind,
) -> std::result::Result<(), Value> {
    if cache.get(id).is_some() {
        return Ok(());
    }
    let seen = Arc::new(Got::default());
    lock(&GOT).insert(id, Arc::downgrade(&seen));
    let mut part = cache
        .begin(id, kind)
        .map_err(|e| fail(format!("存不了書：{e}")))?;
    match api.download_book(id as i64, &mut part, MAX_BOOK_BYTES, &seen) {
        Ok(got) if kind_of(got) == kind => {}
        Ok(_) => return Err(fail("書檔的格式跟書庫寫的不一樣")),
        Err(ApiError::Unauthorized) => return Err(api_err(ApiError::Unauthorized)),
        Err(e) => return Err(json!({ "error": format!("下載失敗：{e}"), "gone": e.gone() })),
    }
    cache
        .commit(part)
        .map(|_| ())
        .map_err(|e| fail(format!("存不了書：{e}")))
}

/// 這本正在下載的話，收到多少那一句（「下載中… 12 / 80 MB」）；不連網，UI 執行緒可以叫
pub fn fetch_progress(id: i64) -> Option<String> {
    let id = u64::try_from(id).ok()?;
    let seen = lock(&GOT).get(&id)?.upgrade()?;
    Some(json!({"line": seen.line()?, "stalled": seen.stalled()}).to_string())
}

/// 打開之前先把書檔抓好：不動開著的那本，可以跟別的呼叫同時跑。`{}` 或錯誤
pub fn fetch_book(id: i64, kind: &str) -> Value {
    let (Some(kind), Ok(id)) = (BookKind::from_ext(kind), u64::try_from(id)) else {
        return fail("只開得了 PDF、EPUB");
    };
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let Some(cache) = CACHE.get() else {
        return fail("開不了書的快取");
    };
    fetch(&api, cache, id, kind)
        .err()
        .unwrap_or_else(|| json!({}))
}

/// 打開一本：快取沒有就下載，再拿上次位置和劃線（這兩個拿不到不擋開書）。回 `{"url":閱讀器網址}`。
/// `from` 是從我的劃線點進來的那筆的 location，有就從那裡開、不用上次位置；Wiki「原書 · 本章」的
/// EPUB 章是 [`reader::chapter_from`]，閱讀器先跳那章，書裡沒有才開在上次位置
pub fn open_book(id: i64, kind: &str, from: Option<&str>) -> Value {
    let (Some(kind), Ok(id)) = (BookKind::from_ext(kind), u64::try_from(id)) else {
        return fail("只開得了 PDF、EPUB");
    };
    // 上一本還沒送的位置先送
    let _ = close_book();
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let Some(cache) = CACHE.get() else {
        return fail("開不了書的快取");
    };
    if let Err(e) = fetch(&api, cache, id, kind) {
        return e;
    }
    let Start {
        at,
        keep,
        lost,
        notes,
        marks,
        missing,
    } = reader::start(&api, cache, id, kind);
    let jump = from
        .and_then(reader::location_at)
        .filter(|(k, _)| *k == kind)
        .map(|(_, at)| at);
    let href = from
        .and_then(reader::href_in)
        .filter(|_| kind == BookKind::Epub);
    let quote = from.and_then(reader::quote_in);
    let (keep, lost) = if jump.is_some() || href.is_some() || quote.is_some() {
        place::peek(at.as_ref(), keep)
    } else {
        (keep, lost)
    };
    let at = jump.or(at);
    let said: Vec<String> = lost.into_iter().chain(missing.clone()).collect();
    *open() = Some(Open {
        id,
        notes,
        marks,
        unsent: None,
        keep,
        missing,
        kind,
        linked: HashSet::new(),
        at: at.clone(),
        told: None,
        selection: None,
    });
    let page = format!("{ORIGIN}/reader.html");
    let url = reader::reader_url(&page, id, kind, at.as_ref());
    let url = url + &href.as_deref().map(reader::href_arg).unwrap_or_default();
    let url = url + &quote.as_deref().map(reader::quote_arg).unwrap_or_default();
    // note：進度、劃線沒拿到，開好之後說一聲
    json!({ "url": url, "note": (!said.is_empty()).then(|| said.join("。")) })
}

/// 從出處、劃線開的書（from），畫面重建後要從哪裡開：翻過的地方記下了就不用（None，照平常接回去）；
/// 沒記的（只是來看一段）是現在這頁；頁面還沒報過位置就照原本的 from
pub fn book_from(from: &str) -> Option<String> {
    let g = open();
    match g.as_ref().map(|b| (b.told, &b.at)) {
        Some((Some(true), _)) => None,
        Some((Some(false), Some(At::Page(p)))) => Some(p.to_string()),
        Some((Some(false), Some(At::Cfi(c)))) => Some(c.clone()),
        _ => Some(from.into()),
    }
}

/// 頁面送來的一則訊息（Kotlin 已確認是 appassets 來源、主框架）。不認得的、沒有開著的書回 None（丟掉）。
/// 回 `{"eval":js}`（ready：把劃線畫回去）、`{"later":true}`（位置記下了，等一下叫 flush）、`{"saved":true}`、`{}`、錯誤
pub fn message(body: &str) -> Option<Value> {
    let msg = reader::parse_msg(body)?;
    let mut g = open();
    let book = g.as_mut()?;
    Some(match msg {
        Msg::Ready => {
            let paint = reader::paint_js(&book.notes);
            let marks = reader::bookmarks_js(&book.marks);
            let epub = book.kind == BookKind::Epub;
            drop(g);
            let links = if epub { links_js(None) } else { None };
            // 幾段是各自的運算式，中間要 ;（沒有標記時多一個 ; 無妨）
            json!({ "eval": format!("{paint};{marks};{}", links.unwrap_or_default()) })
        }
        Msg::Progress(at, pct, jump) => {
            let page = match at {
                At::Page(p) => Some(p),
                At::Cfi(_) => None,
            };
            book.at = Some(at.clone());
            let keep = book.keep.take(jump);
            book.told = Some(keep || book.told == Some(true));
            if keep {
                book.unsent = Some((at, pct));
            }
            drop(g);
            // EPUB 是全本一次；開書那次沒拿到的，翻頁再試
            match links_js(page) {
                Some(js) => json!({ "later": true, "eval": js }),
                None => json!({ "later": true }),
            }
        }
        // 選字：問 Natasha 時一起帶
        Msg::Selection { text, .. } => {
            book.selection = Some(text);
            json!({})
        }
        // 工具列的「講解」：選的字一樣放 context，Kotlin 叫她出來、送這句
        Msg::Explain { text } => {
            book.selection = Some(text);
            json!({ "explain": reader::EXPLAIN_ASK })
        }
        // 頁邊標記點了 Wiki：Kotlin 切到 Wiki 開那頁
        Msg::Wiki { slug } => json!({ "wiki": slug }),
        Msg::Highlight {
            color,
            text,
            note,
            at,
            nth,
        } => {
            let id = book.id;
            drop(g);
            let a = reader::annotation_of(color, &text, &note, &at, nth);
            match api().and_then(|api| api.create_annotation(id as i64, &a)) {
                Ok(saved) => {
                    // 再畫一次：頁面拿到 id 和筆記，側欄才列得完整
                    let js = reader::paint_js(std::slice::from_ref(&saved));
                    if let Some(b) = open().as_mut().filter(|b| b.id == id) {
                        b.notes.push(saved);
                    }
                    json!({ "saved": true, "eval": js })
                }
                Err(e) => with_why("劃線沒存到", e),
            }
        }
        Msg::Bookmark { at, label } => {
            let (id, marks) = (book.id, book.marks.clone());
            drop(g);
            set_bookmark(id, marks, at, Some(label))
        }
        Msg::Unbookmark { at } => {
            let (id, marks) = (book.id, book.marks.clone());
            drop(g);
            set_bookmark(id, marks, at, None)
        }
        Msg::EditNote { id: note, change } => {
            let (id, notes) = (book.id, book.notes.clone());
            drop(g);
            edit_note(id, notes, note, change)
        }
        // 全螢幕（藏系統列和 App 的標題列）、存檔（系統的「存到哪」）都是 Kotlin 做；匯出的內容另外叫 notes_export
        Msg::Fullscreen { leave } => json!({ "full": if leave { "leave" } else { "toggle" } }),
        Msg::Export => json!({ "export": true }),
        // 電腦版換新版前要知道；手機的 App 自己不重開
        Msg::Typing(_) => json!({}),
    })
}

/// 下載原檔（同桌面書架的「下載原檔」，什麼格式都收）：存到 `path`。Kotlin 給 App 自己的暫存檔，
/// 存好再抄進使用者在系統「存到哪」選的位置。回 `{}` 或 `{"error"}`
pub fn save_book(id: i64, path: &str) -> Value {
    match api() {
        Ok(api) => match api.save_book(id, std::path::Path::new(path)) {
            Ok(()) => json!({}),
            Err(e) => fail(e),
        },
        Err(e) => api_err(e),
    }
}

/// 開著這本的劃線、筆記 → `{"name":"書名-筆記.md","md"}`（格式同電腦版、網頁版）；沒有可匯出的、沒開書回 error。
/// title 是 App 手上的書名，now 是手機的當地時間（印在最後）
pub fn notes_export(title: &str, now: &str) -> Value {
    let Some((notes, missing)) = open()
        .as_ref()
        .map(|b| (b.notes.clone(), b.missing.clone()))
    else {
        return json!({ "error": "沒有開著的書" });
    };
    if let Some(e) = missing {
        return json!({ "error": e });
    }
    if notes.is_empty() {
        return json!({ "error": "這本還沒有劃線或筆記可以匯出" });
    }
    json!({ "name": reader::notes_file(title), "md": reader::notes_md(title, &notes, now) })
}

/// 錯誤前面加上是什麼沒成功（Kotlin 照 error 原樣顯示）
fn with_why(what: &str, e: ApiError) -> Value {
    let mut v = api_err(e);
    v["error"] = format!("{what}：{}", v["error"].as_str().unwrap_or_default()).into();
    v
}

/// 改刪劃線：頁面先改了畫面；存好回畫上後端那筆的 JS，沒存到回把原本那筆畫回去的 JS，加上 error
fn edit_note(id: u64, notes: Vec<Annotation>, note: i64, change: NoteChange) -> Value {
    let got = api().and_then(|api| reader::edit_note(&api, id as i64, &notes, note, &change));
    let mut g = open();
    let b = g.as_mut().filter(|b| b.id == id);
    match got {
        // 等的期間換了書：頁面已經是別本，不回 eval（不把舊書那筆畫到新書上）
        Ok(one) => match b {
            Some(b) => {
                reader::apply_note(&mut b.notes, note, one);
                json!({ "eval": reader::note_js(&b.notes, note) })
            }
            None => json!({}),
        },
        Err(e) => {
            let mut v = with_why("劃線沒改到", e);
            if let Some(b) = b {
                v["eval"] = reader::note_js(&b.notes, note).into();
            }
            v
        }
    }
}

/// 書籤鈕：存好回整份清單的 JS（頁面的鈕等它才放開）；沒存到也回原本那份，加上 error
fn set_bookmark(id: u64, marks: Vec<Bookmark>, at: At, label: Option<String>) -> Value {
    let got =
        api().and_then(|api| reader::set_bookmark(&api, id as i64, &marks, &at, label.as_deref()));
    let mut g = open();
    let b = g.as_mut().filter(|b| b.id == id);
    match got {
        Ok(m) => {
            let js = reader::bookmarks_js(&m);
            if let Some(b) = b {
                b.marks = m;
            }
            json!({ "eval": js })
        }
        Err(e) => {
            let mut v = with_why("書籤沒存到", e);
            v["eval"] = reader::bookmarks_js(b.map_or(&marks, |b| &b.marks)).into();
            v
        }
    }
}

/// 開著那本的頁邊標記：PDF 拿那一頁（page），EPUB 拿全本（None）；拿過的不再拿、沒有標記回 None。
/// 拿不到就算了，下次翻到再試（同桌面 fetch_links）
fn links_js(page: Option<u32>) -> Option<String> {
    let key = page.unwrap_or(0);
    let id = {
        let mut g = open();
        let b = g.as_mut()?;
        if !b.linked.insert(key) {
            return None;
        }
        b.id
    };
    match api().and_then(|api| api.book_links(id as i64, page)) {
        Ok(l) if !l.links.is_empty() => Some(reader::links_js(&l)),
        Ok(_) => None,
        // 頁邊標記只是附加的，拿不到不打擾閱讀
        Err(_) => {
            if let Some(b) = open().as_mut().filter(|b| b.id == id) {
                b.linked.remove(&key);
            }
            None
        }
    }
}

/// 我的劃線一次拿幾筆（同桌面）
const MINE_PAGE: u32 = 50;

/// 我的劃線（跨書，新的在前）：`{"items":[{"book","title","kind","location","text","note","rgb","page"}],"more":bool}`。
/// page 是「第 9 頁」，EPUB 沒有頁碼是 null；kind 是 null 的（認不得位置）列出來但點不開
pub fn mine(offset: u32) -> Value {
    match api().and_then(|a| a.all_annotations(None, MINE_PAGE, offset)) {
        Ok(list) => {
            let items: Vec<Value> = list
                .iter()
                .map(|a| {
                    json!({
                        "book": a.document_id,
                        "title": a.document_title.as_deref().unwrap_or("（沒有書名）"),
                        "kind": reader::note_at(a).map(|(k, _)| k.ext()),
                        "location": a.location,
                        "text": a.selected_text,
                        "note": a.note.as_deref().filter(|n| !n.is_empty()),
                        "rgb": format!("#{:06x}", reader::color_rgb(&a.color)),
                        "page": reader::note_page(a),
                    })
                })
                .collect();
            json!({ "more": items.len() == MINE_PAGE as usize, "items": items })
        }
        Err(e) => api_err(e),
    }
}

/// 我的劃線的搜尋和顏色篩選（不連網，UI 執行緒可以叫）：`items` 是 [`mine`] 拿過的那些。
/// `{"items":[留下的],"colors":[{"rgb","label"}]}`；colors 是全部裡用到的顏色，只有一種是空的
pub fn mine_pick(items: &str, query: &str, rgb: Option<&str>) -> Value {
    let all: Vec<Value> = serde_json::from_str(items).unwrap_or_default();
    let s = |a: &Value, k: &str| a[k].as_str().unwrap_or_default().to_owned();
    let used: Vec<u32> = (all.iter())
        .filter_map(|a| u32::from_str_radix(s(a, "rgb").trim_start_matches('#'), 16).ok())
        .collect();
    let colors: Vec<Value> = (reader::note_colors(&used).into_iter())
        .map(|(c, label)| json!({ "rgb": format!("#{c:06x}"), "label": label }))
        .collect();
    let keep: Vec<Value> = (all.into_iter())
        .filter(|a| rgb.is_none_or(|c| a["rgb"] == c))
        .filter(|a| {
            let f = ["text", "note", "title"].map(|k| s(a, k));
            reader::note_hit(&f.each_ref().map(String::as_str), query)
        })
        .collect();
    json!({ "items": keep, "colors": colors })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// 外觀（#544），規則和色票在 nook_core::look，跟桌面同一份；存在 `path`（只在這台）。`night` 是系統現在的深淺色，
/// `set` 是要改的那一項：`mode:dark`、`theme:rose-pine`、`text:large`、`reopen:true`、`last:2`、`voice:false`、`figure:off`，
/// 不認得的不動。`{"reopen","last","voice","figure","mode","text","scale","dark","key","c":{色票},"board":{黑板的色},"js","themes":[{"key","name","t"}],"error"}`
pub fn look(path: &str, set: Option<&str>, night: bool) -> Value {
    let p = std::path::Path::new(path);
    let mut l = Look::load(p);
    let mut err = None;
    if let Some((k, v)) = set.and_then(|s| s.split_once(':')) {
        match k {
            "theme" => l.pick(v),
            "mode" => l.mode = serde_json::from_value(json!(v)).unwrap_or(l.mode),
            "text" => l.text = serde_json::from_value(json!(v)).unwrap_or(l.text),
            "figure" => l.figure = serde_json::from_value(json!(v)).unwrap_or(l.figure),
            "reopen" => l.reopen = v.parse().unwrap_or(l.reopen),
            "voice" => l.voice = v.parse().unwrap_or(l.voice),
            "last" => l.last = v.into(),
            _ => {}
        }
        err = l.save(p).err().map(|e| format!("設定存不起來：{e}"));
    }
    let x = l.theme(night);
    json!({
        "reopen": l.reopen, "last": l.last, "voice": l.voice, "figure": l.figure,
        "mode": l.mode, "text": l.text, "scale": l.text.scale(), "dark": x.t.dark, "key": x.key,
        "keys": [&l.dark, &l.light], "c": x.t, "board": x.t.board(), "js": look::reader_js(&x.t), "fig": nook_core::wiki::fig_css(&x.t), "themes": look::themes(), "error": err,
    })
}

/// 設定頁「下載的書」：`{"n","size","error"}`；`clear` 先清掉（開著的那本留著）
pub fn saved_books(clear: bool) -> Value {
    let Some(c) = CACHE.get() else {
        return json!({ "n": 0, "size": 0 });
    };
    let keep = open().as_ref().map(|b| b.id);
    let err = clear.then(|| c.clear_but(keep).err()).flatten();
    let (n, size) = c.usage();
    json!({ "n": n, "size": size, "error": err.map(|e| format!("清不掉：{e}")) })
}

/// 設定頁的新版（#538）：`me` 是裝的 versionCode（git commit 數，跟版號第三段同一個數）。
/// `{"version","size","sha256","filename","path","changes","newer"}`；網站還沒放過檔是 `{"none":true}`
pub fn app_latest(me: i64) -> Value {
    match api().and_then(|a| a.app_latest(APP_ANDROID)) {
        Ok(v) => app_json(&v, me),
        Err(ApiError::Http(404)) => json!({ "none": true }),
        Err(e) => api_err(e),
    }
}

/// 「這版改了什麼」（#758，CHANGES.md 編進 .so，同電腦版）：`me` 是裝的 versionCode。
/// `history` 是設定頁「改動紀錄」（這版以前全部）；不然是開 App 時要列的：`seen` 上次打開的版本（沒記過傳負的），
/// `used_before` 登入過。`{"versions":[{"name","date","items"}]}`，空的就不跳；開 App 時呼叫端列完（或沒東西）把 seen 記成 me
pub fn whats_new(seen: i64, used_before: bool, me: i64, history: bool) -> Value {
    use nook_core::changes;
    let all = changes::parse_for(changes::ALL, true);
    let now = u32::try_from(me).unwrap_or(0);
    let list = if history {
        changes::history(&all, now)
    } else {
        changes::whats_new(&all, u32::try_from(seen).ok(), used_before, now)
    };
    json!({ "versions": list.iter().map(|v| json!({ "name": v.name(), "date": v.date, "items": v.items })).collect::<Vec<_>>() })
}

fn app_json(v: &AppRelease, me: i64) -> Value {
    json!({
        "version": v.version, "size": v.size, "sha256": v.sha256,
        "filename": format!("Nook-{}.apk", v.version), "path": v.download_path(APP_ANDROID),
        "changes": v.changes.as_deref().unwrap_or("").trim(), "newer": v.build() as i64 > me,
    })
}

/// 送出還沒送的位置（先記在這台，沒送成的下次翻頁、開這本、拿書架再送）；沒事回 None。
/// `{"note"}`：後端有更前一次的位置，這次翻的不存，跟使用者說一聲
pub fn flush() -> Option<Value> {
    let cache = CACHE.get()?;
    let (id, due) = {
        let mut g = open();
        let b = g.as_mut()?;
        if let Some((at, pct)) = b.unsent.take() {
            let p = reader::progress_of(&at, pct);
            cache.places().put(b.id, &p, b.keep == Keep::Unsure);
        }
        (b.id, cache.places().due(b.id)?)
    };
    match api().and_then(|api| place::send(&api, cache, &due)) {
        Ok(None) => None,
        Ok(Some(there)) => {
            if let Some(b) = open().as_mut().filter(|b| b.id == id) {
                (b.keep, b.unsent, b.told) = (Keep::No, None, Some(false));
            }
            Some(json!({ "note": there }))
        }
        Err(e) => Some(api_err(e)),
    }
}

/// 回書架：先送位置，再忘掉這本
pub fn close_book() -> Option<Value> {
    let r = flush();
    *open() = None;
    r
}

/// 使用者按登出：先送位置、關書，再叫後端撤金鑰、清書（跟桌面同一段 nook_core::sign_out），拿掉金鑰。
/// 錯誤或 None；Keystore 裡的金鑰由 Kotlin 刪
pub fn sign_out() -> Option<String> {
    let _until_revoked = natasha::logout_line();
    let _ = close_book(); // 位置送不出去也照樣登出
    media::forget(); // 播放位置 Kotlin 停播放器時已經送了
    natasha::forget();
    study::forget();
    wiki::forget();
    words::forget();
    upload::forget(); // 傳到一半的書馬上停
    avatar::close(); // 人物的 GPU 和模型也放掉；模型檔由 avatarForget 刪（§5.4）
    forget_shelf();
    let api = API.write().unwrap_or_else(|e| e.into_inner()).take();
    natasha::stop_models();
    natasha::drop_figures();
    lesson::forget();
    journey::forget();
    llm::forget_train(); // 送去訓練那筆不再看；連網到一半的回來丟掉，不會把 last.json 寫回
    chip_map::forget();
    lab::forget();
    mychip::forget();
    llm_map::forget();
    llm_code::forget();
    let errs: Vec<String> = [
        trend::forget(),
        nook_core::sign_out(api.as_deref(), CACHE.get(), chip::dir()).err(),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!errs.is_empty()).then(|| errs.join("；"))
}

/// `/book/<rest>` 怎麼回：`{"status","csp","mime","file","start","count","range"}`。
/// 只回快取對照表裡有的那本（設計 1215-0040 §1），檔由 Kotlin 從 file 的 start 串流 count 個 byte
pub fn book(rest: &str, range: Option<&str>) -> Value {
    let csp = reader::BOOK_CSP;
    match reader::book_reply(CACHE.get(), rest, range) {
        BookReply::NotFound => json!({ "status": 404, "csp": csp }),
        BookReply::Unsatisfiable { len } => {
            json!({ "status": 416, "csp": csp, "range": format!("bytes */{len}") })
        }
        BookReply::Whole { path, kind, len } => json!({
            "status": 200, "csp": csp, "mime": kind.mime(), "file": path,
            "start": 0, "count": len,
        }),
        BookReply::Slice {
            path,
            kind,
            start,
            end,
            len,
        } => json!({
            "status": 206, "csp": csp, "mime": kind.mime(), "file": path,
            "start": start, "count": end - start + 1, "range": format!("bytes {start}-{end}/{len}"),
        }),
    }
}

/// appassets 網域 `/` 底下的檔：`{"file","mime","csp"}`；表外的回 None（404）。只比對整個名字，`..` 對不到
pub fn asset(path: &str) -> Option<Value> {
    let (_, file, mime) = ASSETS.iter().find(|(name, ..)| *name == path)?;
    Some(json!({ "file": file, "mime": mime, "csp": reader::CSP }))
}

// ---- JNI（org.quarktech.nook.NativeNook）----

type R<T> = jni::errors::Result<T>;

/// 錯誤和 panic 都變成 Java 的 RuntimeException（不讓 panic 穿過 JNI 邊界）；照 qt-jni
fn guard<'l, T>(env: &mut JNIEnv<'l>, default: T, f: impl FnOnce(&mut JNIEnv<'l>) -> R<T>) -> T {
    let msg = match catch_unwind(AssertUnwindSafe(|| f(&mut *env))) {
        Ok(Ok(v)) => return v,
        Ok(Err(jni::errors::Error::JavaException)) => return default,
        Ok(Err(e)) => e.to_string(),
        Err(p) => why(p),
    };
    let _ = env.throw_new("java/lang/RuntimeException", format!("nook-jni: {msg}"));
    default
}

/// panic 帶的那句話
fn why(p: Box<dyn std::any::Any + Send>) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into())
}

/// 出字串的函式 panic 時回 `{"error"}`，畫面照一般的錯誤顯示：Kotlin 在背景執行緒叫，丟例外整個 App 會關掉
fn caught(f: impl FnOnce() -> R<Option<String>>) -> R<Option<String>> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|p| Ok(text(fail(why(p)))))
}

fn string(env: &mut JNIEnv, s: &JString) -> R<String> {
    Ok(env.get_string(s)?.into())
}

fn opt_string(env: &mut JNIEnv, s: &JString) -> R<Option<String>> {
    if s.is_null() {
        Ok(None)
    } else {
        string(env, s).map(Some)
    }
}

fn out(env: &mut JNIEnv, s: Option<String>) -> R<jstring> {
    match s {
        Some(s) => Ok(env.new_string(s)?.into_raw()),
        None => Ok(std::ptr::null_mut()),
    }
}

/// 字串或 null 出的 JNI 函式共用這段
fn call<'l>(mut env: JNIEnv<'l>, f: impl FnOnce(&mut JNIEnv<'l>) -> R<Option<String>>) -> jstring {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let r = caught(|| f(env))?;
        out(env, r)
    })
}

fn text(v: Value) -> Option<String> {
    Some(v.to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_init<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    dir: JString<'l>,
) -> jstring {
    call(env, |env| Ok(init(&string(env, &dir)?).err()))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_look<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    path: JString<'l>,
    set: JString<'l>,
    night: jboolean,
) -> jstring {
    call(env, |env| {
        let (path, set) = (string(env, &path)?, opt_string(env, &set)?);
        Ok(text(look(&path, set.as_deref(), night != 0)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_setToken<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    site: JString<'l>,
    token: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (site, token) = (string(env, &site)?, opt_string(env, &token)?);
        Ok(set_token(&site, token).err())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_loginStart<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    site: JString<'l>,
    client: JString<'l>,
    device: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (s, c, d) = (
            string(env, &site)?,
            string(env, &client)?,
            string(env, &device)?,
        );
        Ok(text(login_start(&s, &c, &d)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_loginExchange<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    site: JString<'l>,
    code: JString<'l>,
    verifier: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (s, c, v) = (
            string(env, &site)?,
            string(env, &code)?,
            string(env, &verifier)?,
        );
        Ok(text(login_exchange(&s, &c, &v)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_books<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    catch_up: jboolean,
) -> jstring {
    call(env, |_| Ok(text(books(catch_up != 0))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_last<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    page: JString<'l>,
    arg: JString<'l>,
    width: jfloat,
) -> jstring {
    call(env, |env| {
        let (p, a) = (string(env, &page)?, opt_string(env, &arg)?);
        Ok(text(last(&p, a.as_deref(), width)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_shelfDomains<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(shelf_domains())))
}

/// domain、sub 小於等於 0 是不篩；level、nature 是 null 或空字串是不篩
fn book_filter(
    env: &mut JNIEnv,
    domain: i64,
    sub: i64,
    level: &JString,
    nature: &JString,
) -> R<Filter> {
    let some = |s: Option<String>| s.filter(|s| !s.is_empty());
    Ok(Filter {
        domain: (domain > 0).then_some(domain),
        sub: (sub > 0).then_some(sub),
        level: some(opt_string(env, level)?),
        nature: some(opt_string(env, nature)?),
        read: None,
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_shelfPick<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    query: JString<'l>,
    domain: jlong,
    sub: jlong,
    level: JString<'l>,
    nature: JString<'l>,
    read: JString<'l>,
    sort: JString<'l>,
) -> jstring {
    call(env, |env| {
        let mut f = book_filter(env, domain, sub, &level, &nature)?;
        let (q, s) = (string(env, &query)?, string(env, &sort)?);
        let read = string(env, &read)?;
        f.read = shelf::READS.iter().find(|r| r.0 == read).map(|r| r.1);
        Ok(text(shelf_pick(&q, &f, &s)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_fetchBook<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    kind: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(fetch_book(id, &string(env, &kind)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_fetchProgress<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
) -> jstring {
    call(env, |_| Ok(fetch_progress(id)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_openBook<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    kind: JString<'l>,
    from: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (k, f) = (string(env, &kind)?, opt_string(env, &from)?);
        Ok(text(open_book(id, &k, f.as_deref())))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mine<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    offset: jlong,
) -> jstring {
    call(env, |_| Ok(text(mine(u32::try_from(offset).unwrap_or(0)))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_minePick<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    items: JString<'l>,
    query: JString<'l>,
    rgb: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (items, q, rgb) = (
            string(env, &items)?,
            string(env, &query)?,
            string(env, &rgb)?,
        );
        let rgb = Some(rgb.as_str()).filter(|s| !s.is_empty());
        Ok(text(mine_pick(&items, &q, rgb)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_appLatest<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    me: jlong,
) -> jstring {
    call(env, |_| Ok(text(app_latest(me))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_whatsNew<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    seen: jlong,
    used_before: jboolean,
    me: jlong,
    history: jboolean,
) -> jstring {
    call(env, |_| {
        Ok(text(whats_new(seen, used_before != 0, me, history != 0)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_savedBooks<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    clear: jboolean,
) -> jstring {
    call(env, |_| Ok(text(saved_books(clear != 0))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_message<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    body: JString<'l>,
) -> jstring {
    call(env, |env| Ok(message(&string(env, &body)?).and_then(text)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_saveBook<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    path: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(save_book(id, &string(env, &path)?))))
}

/// 書架的「整理到 Wiki」（#769，同桌面）：`{"status"}`（pending、unassigned）或 `{"error","login"}`
fn book_ingest(id: i64) -> Value {
    match api().and_then(|a| a.ingest_book(id)) {
        Ok(st) => {
            catalog::queued(id, &st);
            json!({ "status": st })
        }
        Err(e) => json!({
            "error": nook_core::media::act_error(&e),
            "login": matches!(e, ApiError::Unauthorized),
        }),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_bookIngest<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
) -> jstring {
    call(env, |_| Ok(text(book_ingest(id))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_notesExport<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    title: JString<'l>,
    now: JString<'l>,
) -> jstring {
    call(env, |env| {
        Ok(text(notes_export(
            &string(env, &title)?,
            &string(env, &now)?,
        )))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_flush<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(flush().and_then(text)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_closeBook<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(close_book().and_then(text)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_bookFrom<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    from: JString<'l>,
) -> jstring {
    call(env, |env| Ok(book_from(&string(env, &from)?)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_signOut<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(sign_out()))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_book<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    rest: JString<'l>,
    range: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (rest, range) = (string(env, &rest)?, opt_string(env, &range)?);
        Ok(text(book(&rest, range.as_deref())))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_asset<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    path: JString<'l>,
) -> jstring {
    call(env, |env| Ok(asset(&string(env, &path)?).and_then(text)))
}

/// 封面圖的 byte（BitmapFactory 解）；沒有、不是點陣圖回 null
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_cover<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| match cover(id) {
        Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
        None => Ok(std::ptr::null_mut()),
    })
}

/// 動全域狀態（API、開著的書、正在播的那集）的測試輪流跑：set_token(None) 會把正在播的那集一起忘掉（審查 e011089）
#[cfg(test)]
pub(crate) static TEST_STATE: Mutex<()> = Mutex::new(());
#[cfg(test)]
pub(crate) fn test_global() -> MutexGuard<'static, ()> {
    TEST_STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 等到假後端收到那一次（固定睡多久，機器忙的時候會還沒送到）
#[cfg(test)]
fn wait_for(ok: impl Fn() -> bool) {
    let from = std::time::Instant::now();
    while !ok() {
        assert!(from.elapsed().as_secs() < 20, "等不到");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// 書的快取只開得了一次：測試共用一個資料夾。多一層 books：熱門的 trend.json 放在它旁邊
#[cfg(test)]
pub(crate) fn test_cache() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("nook-jni-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("books")).unwrap();
    init(dir.join("books").to_str().unwrap()).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[test]
    fn 這版改了什麼_剛裝不跳_用過列這版_紀錄列全部() {
        let all = nook_core::changes::parse_for(nook_core::changes::ALL, true);
        let top = i64::from(all[0].build);
        let n = |v: Value| v["versions"].as_array().unwrap().len();
        assert_eq!(n(whats_new(-1, false, top, false)), 0);
        assert_eq!(n(whats_new(top, true, top, false)), 0);
        let v = whats_new(-1, true, top, false);
        assert_eq!(v["versions"][0]["name"], format!("0.1.{top}"));
        assert!(!v["versions"][0]["items"][0].as_str().unwrap().is_empty());
        assert_eq!(n(whats_new(-1, true, top, true)), all.len());
    }

    #[test]
    fn look_sets_one_thing_and_keeps_it() {
        let p = std::env::temp_dir().join(format!("nook-jni-look-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let f = p.to_str().unwrap();
        assert_eq!(look(f, None, true)["key"], "nook-dark");
        look(f, Some("theme:rose-pine"), true);
        look(f, Some("text:large"), true);
        // 強制深色：系統是淺色也用深色那格的主題
        let v = look(f, Some("mode:dark"), false);
        assert_eq!(
            (&v["key"], &v["dark"], &v["text"], &v["error"]),
            (
                &json!("rose-pine"),
                &json!(true),
                &json!("large"),
                &Value::Null
            )
        );
        assert_eq!(v["keys"], json!(["rose-pine", "nook-light"]));
        look(f, Some("figure:off"), false);
        look(f, Some("last:3"), false);
        look(f, Some("reopen:true"), false);
        let v = look(f, Some("voice:false"), false);
        assert_eq!(
            [&v["figure"], &v["last"], &v["reopen"], &v["voice"]],
            [&json!("off"), &json!("3"), &json!(true), &json!(false)]
        );
        // 不認得的不動
        for bad in [
            "mode:pink",
            "theme:nope",
            "text:",
            "zoom:9",
            "x",
            "figure:big",
            "voice:maybe",
        ] {
            assert_eq!(look(f, Some(bad), false), v, "{bad}");
        }
        std::fs::remove_file(&p).unwrap();
        assert!(look("/nope/look.json", Some("mode:dark"), false)["error"].is_string());
    }

    #[test]
    fn assets_only_from_table_and_all_exist() {
        let web = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web");
        for (name, file, _) in ASSETS {
            assert!(web.join(file).is_file(), "{file}");
            assert_eq!(asset(name).unwrap()["file"], *file);
        }
        assert_eq!(asset("reader.html").unwrap()["csp"], reader::CSP);
        for bad in [
            "",
            "/reader.html",
            "reader.html?x",
            "../Cargo.toml",
            "vendor/pdf.min.mjs",
            "test-csp.html",
            "book/1",
            "READER.HTML",
        ] {
            assert!(asset(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn panic_becomes_error_json() {
        let got = caught(|| panic!("壞了 {}", 1)).unwrap().unwrap();
        assert_eq!(got, r#"{"error":"壞了 1"}"#);
        assert_eq!(caught(|| Ok(Some("x".into()))).unwrap().unwrap(), "x");
    }

    #[test]
    fn login_url_uses_given_client() {
        let v = login_start("https://x.org", "nook-android", "Fold8");
        let url = v["url"].as_str().unwrap();
        assert!(url.starts_with("https://x.org/api/v1/trend/link/authorize?client=nook-android&"));
        assert!(url.contains(&format!("state={}", v["state"].as_str().unwrap())));
        assert_eq!(v["verifier"].as_str().unwrap().len(), 43);
    }

    #[test]
    fn 書架_搜尋篩選排序_登出清掉() {
        let _g = test_global();
        // 量過的回音只在 common 裡，看不到內容：釘住換金鑰那段有叫
        let src = include_str!("lib.rs");
        let gone = src.split("if !same {").nth(1).unwrap();
        assert!(gone[..gone.find("\n    }").unwrap()].contains("nook_core::chat::forget();"));
        let b = |id: i64, name: &str, dom: i64, up: &str, pct: Option<f64>| {
            serde_json::from_value::<Book>(json!({
                "id": id, "filename": format!("{name}.epub"), "file_type": "epub", "upload_date": up,
                "domains": [{ "id": dom, "name": "d", "parent_id": (dom > 10).then_some(1) }],
                "progress": pct.map(|p| json!({ "percentage": p, "updated_at": format!("2026-12-0{id}") })),
            }))
            .unwrap()
        };
        *lock(&SHELF) = vec![
            b(1, "Alpha", 1, "2026-01-01", Some(40.)),
            b(2, "beta", 11, "2026-03-01", None),
            b(3, "Gamma", 2, "2026-02-01", Some(100.)),
        ];
        let ids = |v: &Value, k: &str| {
            v[k].as_array()
                .unwrap()
                .iter()
                .map(|x| x["id"].as_i64().unwrap())
                .collect::<Vec<_>>()
        };
        let all = shelf_pick("", &Filter::default(), "recent");
        assert_eq!(ids(&all, "books"), [3, 1, 2]);
        assert_eq!(ids(&all, "resume"), [1]); // 讀完的不算繼續閱讀
        assert_eq!(all["books"][0]["done"], true);
        assert_eq!(all["books"][0]["save"], "Gamma.epub");
        assert_eq!(all["total"], 3);
        assert_eq!(
            ids(&shelf_pick("", &Filter::default(), "title"), "books"),
            [1, 2, 3]
        );
        assert_eq!(
            ids(&shelf_pick("", &Filter::default(), "up"), "books"),
            [2, 3, 1]
        );
        // 讀到哪：每一樣幾本，篩得出來
        let n: Vec<_> = all["reads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["count"].as_i64().unwrap())
            .collect();
        assert_eq!(n, [1, 1, 1]);
        for (read, want) in [
            (shelf::Read::Reading, 1),
            (shelf::Read::Done, 3),
            (shelf::Read::Unread, 2),
        ] {
            let f = Filter {
                read: Some(read),
                ..Default::default()
            };
            assert_eq!(ids(&shelf_pick("", &f, "recent"), "books"), [want]);
        }
        // 大領域 1 含子領域 11；有篩選時不放繼續閱讀
        let f = Filter {
            domain: Some(1),
            ..Default::default()
        };
        let v = shelf_pick("", &f, "title");
        assert_eq!(ids(&v, "books"), [1, 2]);
        assert!(ids(&v, "resume").is_empty());
        assert_eq!(
            ids(&shelf_pick("BETA", &Filter::default(), "recent"), "books"),
            [2]
        );
        set_token("http://127.0.0.1:9", None).unwrap();
        assert_eq!(shelf_pick("", &Filter::default(), "recent")["total"], 0);
        // 登出了下載原檔不動手，回錯誤（存檔本身 nook-core save_book 有測）
        assert!(save_book(1, "/不存在/x.epub")["error"].is_string());
        *lock(&SHELF) = vec![b(1, "Alpha", 1, "2026-01-01", None)];
        let r = SHELF_ROUND.load(Ordering::SeqCst);
        set_token("http://127.0.0.1:9", Some("k".into())).unwrap(); // 換金鑰也清、輪數加 1
        assert_eq!(shelf_pick("", &Filter::default(), "recent")["total"], 0);
        assert_eq!(SHELF_ROUND.load(Ordering::SeqCst), r + 1);
        set_token("http://127.0.0.1:9", None).unwrap();
    }

    /// 假後端：每個請求各自回，`f(第幾個, 第一行)` 給「等幾毫秒、內容」
    fn serve_slow(f: fn(usize, &str) -> (u64, &'static str)) -> String {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for (i, s) in l.incoming().enumerate() {
                let mut s = s.unwrap();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let (ms, body) = f(i, req.lines().next().unwrap_or(""));
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                });
            }
        });
        site
    }

    /// 站長 12/24：一支卡住不能讓整頁等，按「再試一次」拿到的也不能被晚回來的那次蓋掉
    #[test]
    fn 卡住的那次晚回來_不蓋掉後來的() {
        let _g = test_global();
        let site = serve_slow(|i, line| match (i, line.contains("/wiki/")) {
            (0, false) => (
                1500,
                r#"[{"id":1,"filename":"舊的.pdf","file_type":"pdf"}]"#,
            ),
            (_, false) => (0, r#"[{"id":2,"filename":"新的.pdf","file_type":"pdf"}]"#),
            _ if line.contains("/history") => (4000, r#"{"books":[]}"#),
            _ if line.contains("slow") => (1500, r#"{"slug":"slow","title":"慢","markdown":"慢"}"#),
            _ => (0, r#"{"slug":"fast","title":"快","markdown":"快"}"#),
        });
        set_token(&site, Some("k".into())).unwrap();
        let old = std::thread::spawn(|| books(false));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(books(false)["books"][0]["id"], 2);
        assert_eq!(old.join().unwrap()["books"][0]["id"], 2, "回的也是新的");
        assert_eq!(
            shelf_pick("", &Filter::default(), "recent")["books"][0]["id"],
            2
        );

        // Wiki：閱讀紀錄卡住，頁照樣出來；慢的那頁晚回來，不蓋掉後來開的
        wiki::forget();
        let old = std::thread::spawn(|| wiki::page("slow", None));
        std::thread::sleep(std::time::Duration::from_millis(300));
        let from = std::time::Instant::now();
        assert_eq!(wiki::page("fast", None)["slug"], "fast");
        assert!(from.elapsed() < std::time::Duration::from_secs(1));
        assert!(old.join().unwrap()["error"].is_string());
        assert_eq!(wiki::title_of("fast").as_deref(), Some("快"));
        set_token("http://127.0.0.1:9", None).unwrap();
    }

    /// 影音四支同時拿；熱門卡住的那次晚回來，不蓋掉再試一次拿到的
    #[test]
    fn 慢的時候_影音同時拿_熱門舊的不蓋新的() {
        static LISTS: AtomicU64 = AtomicU64::new(0);
        let _g = test_global();
        let _dir = test_cache();
        let site = serve_slow(|_, line| match line {
            l if l.contains("trend/snapshots/list") => match LISTS.fetch_add(1, Ordering::SeqCst) {
                0 => (
                    1200,
                    r#"{"cats":["AI"],"rows":[{"topic":"舊的","cat":"AI"}]}"#,
                ),
                _ => (0, r#"{"cats":["AI"],"rows":[{"topic":"新的","cat":"AI"}]}"#),
            },
            l if l.contains("/trend/") || l.contains("/sync/") => (0, "{}"),
            l if l.contains("video_assets?") => (500, "[]"),
            _ => (500, "{}"),
        });
        set_token(&site, Some("k".into())).unwrap();
        let from = std::time::Instant::now();
        assert!(media::list()["items"].is_array());
        assert!(from.elapsed() < std::time::Duration::from_millis(1100));

        let load = || trend::trend_do(&json!({"op": "load"}));
        let first = |v: &Value| v["groups"][0]["rows"][0]["topic"].clone();
        let old = std::thread::spawn(load);
        wait_for(|| LISTS.load(Ordering::SeqCst) == 1);
        assert_eq!(first(&load()), "新的");
        assert_eq!(first(&old.join().unwrap()), "新的", "晚回來的丟掉");
        set_token("http://127.0.0.1:9", None).unwrap();
    }

    /// 開頁先放上次的內容：重開 App（書架清空）也拿得到，已經有新的就不蓋；登出後沒有
    #[test]
    fn 上次的內容先出來_有新的不蓋_登出就沒有() {
        static BAD_PAGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let _g = test_global();
        test_cache();
        let site = serve_slow(|_, line| {
            let body = if line.contains("/knowledge/documents") {
                r#"[{"id":1,"filename":"甲.pdf","file_type":"pdf"}]"#
            } else if line.contains("level=") && BAD_PAGE.load(Ordering::SeqCst) {
                "壞掉"
            } else if line.contains("/eda/examples") {
                r#"{"examples":[{"id":"inv","title":"反相器","level":"入門"}],"levels":["入門"],"total":1,"counts":{"level":{"入門":1},"source":{}}}"#
            } else if line.contains("/wiki/tree") {
                r#"{"pages":[{"slug":"fin","title":"財經"}]}"#
            } else {
                "[]"
            };
            (0, body)
        });
        set_token(&site, Some("k".into())).unwrap();
        let none = |v: Value| assert!(v["error"].is_string() && v["login"] != true, "{v}");
        none(last("books", None, 0.));
        assert_eq!(books(false)["books"][0]["id"], 1);
        lock(&SHELF).clear();
        assert_eq!(last("books", None, 0.)["books"][0]["id"], 1);
        lock(&SHELF)[0].id = 9;
        assert_eq!(last("books", None, 0.)["books"][0]["id"], 9, "手上的不蓋");
        for p in ["media", "classroom", "vocab", "wiki", "chip", "別的"] {
            none(last(p, None, 0.));
        }
        // 晶片的範例清單：搜尋的不存、已經有的不蓋
        chip::find("反", "", false);
        chip::forget();
        none(last("chip", None, 0.));
        let item = |v: &Value| v["sections"][0]["items"][0]["title"].clone();
        assert_eq!(item(&chip::examples()), "反相器");
        none(last("chip", None, 0.));
        chip::forget();
        assert_eq!(item(&last("chip", None, 0.)), "反相器");
        BAD_PAGE.store(true, Ordering::SeqCst);
        let v = chip::examples();
        assert!(v["note"].is_string());
        assert_eq!(item(&v), "反相器", "第一頁沒拿成，上次的還在");
        // Wiki 的分類樹：重開也先有上次的，之後那次照樣去問
        assert!(wiki::load_tree(false)["error"].is_null());
        wiki::forget();
        assert!(wiki::tree_rows("").is_null());
        assert!(last("wiki", None, 0.)["error"].is_null());
        assert_eq!(wiki::tree_rows("")[0]["title"], "財經");
        assert!(!wiki::is_fresh());
        assert!(wiki::load_tree(false)["error"].is_null());
        assert!(last("wiki", None, 0.)["error"].is_null());
        assert!(wiki::is_fresh(), "上次的不蓋新的");
        assert!(last("domains", None, 0.)["domains"].is_null());
        set_token(&site, None).unwrap();
        assert_eq!(last("books", None, 0.)["login"], true);
        set_token(&site, Some("k".into())).unwrap();
        none(last("books", None, 0.));
        none(last("wiki", None, 0.));
        none(last("chip", None, 0.));
        set_token(&site, None).unwrap();
    }

    /// 放著上次的清單、更新還在路上或沒拿成時按標題：更新照樣換上，沒更新成功前一直說是舊的
    #[test]
    fn 範例清單更新到一半按標題_更新還在() {
        static MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
        static SLOW: AtomicU64 = AtomicU64::new(0);
        const NEW: &str = r#"{"examples":[{"id":"n","title":"新","level":"入門"}],"levels":["入門"],"total":1,"counts":{"level":{"入門":1},"source":{}}}"#;
        let _g = test_global();
        test_cache();
        let site = serve_slow(|_, _| match MODE.load(Ordering::SeqCst) {
            0 => (
                0,
                r#"{"examples":[{"id":"o","title":"舊","level":"入門"}],"levels":["入門"],"total":1,"counts":{"level":{"入門":1},"source":{}}}"#,
            ),
            1 => {
                SLOW.fetch_add(1, Ordering::SeqCst);
                (500, NEW)
            }
            _ => (0, "壞掉"),
        });
        set_token(&site, Some("k".into())).unwrap();
        let sec = |v: &Value| {
            let s = &v["sections"][0];
            let title = s["items"][0]["title"].as_str().unwrap_or("").to_owned();
            (title, s["open"] == true, v["old"] == true)
        };
        let is = |v: &Value, title: &str, open, old| {
            assert_eq!(sec(v), (title.to_owned(), open, old), "{v}");
        };
        is(&chip::examples(), "舊", true, false);
        let again = || {
            chip::forget();
            is(&last("chip", None, 0.), "舊", true, true);
        };

        // 更新在路上時收起來，再打開
        again();
        MODE.store(1, Ordering::SeqCst);
        let t = std::thread::spawn(chip::examples);
        wait_for(|| SLOW.load(Ordering::SeqCst) > 0);
        let shut = chip::level("入門");
        is(&shut, "舊", false, true);
        let new = t.join().unwrap();
        assert!(new["rev"].as_u64() > shut["rev"].as_u64());
        is(&new, "舊", false, false);
        let open = chip::level("入門");
        assert_eq!(open["load"], true);
        is(&open, "舊", true, true);
        is(&chip::page("入門"), "新", true, false);

        // 沒拿成：按標題照動，還是說舊的；再試一次才換
        MODE.store(0, Ordering::SeqCst);
        chip::examples();
        again();
        MODE.store(2, Ordering::SeqCst);
        assert!(chip::examples()["error"].is_string());
        is(&chip::level("入門"), "舊", false, true);
        let v = chip::level("入門");
        is(&v, "舊", true, true);
        assert_eq!(v["load"], false);
        MODE.store(1, Ordering::SeqCst);
        is(&chip::examples(), "新", true, false);
        chip::forget();
        assert!(chip::level("入門")["error"].is_string());
        set_token(&site, None).unwrap();
    }

    /// 書的快取、bridge、/book/、存進度和劃線串起來走一次（假後端）
    #[test]
    fn open_read_highlight_close() {
        let _g = test_global();
        let dir = test_cache();
        init("/不會再開").unwrap();

        // 沒登入：要重新登入
        set_token("http://127.0.0.1:9", None).unwrap();
        assert_eq!(books(true)["login"], true);
        assert_eq!(open_book(3, "pdf", None)["login"], true);
        assert!(set_token("http://x.org", Some("k".into())).is_err());
        assert_eq!(open_book(3, "docx", None)["error"], "只開得了 PDF、EPUB");
        assert_eq!(fetch_book(3, "docx")["error"], "只開得了 PDF、EPUB");
        assert_eq!(fetch_book(3, "pdf")["login"], true);

        // 假後端：下載、進度、劃線清單、書籤、頁邊標記（第 5 頁有、第 6 頁先壞再空）、新增劃線、存進度，照順序各回一次
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let replies: Vec<(&str, &str)> = vec![
            (
                "Content-Disposition: attachment; filename=\"a.pdf\"\r\n",
                "%PDF-1.7 0123456789",
            ),
            (
                "Content-Type: application/json\r\n",
                r#"{"location":"4","page":4,"percentage":null,"settings":null}"#,
            ),
            (
                "Content-Type: application/json\r\n",
                r#"[{"id":1,"type":"highlight","location":"{\"page\":2,\"text\":\"舊\"}","selected_text":"舊","color":"red","note":null,"created_at":"","updated_at":""}]"#,
            ),
            (
                "Content-Type: application/json\r\n",
                r#"[{"id":5,"location":"{\"page\":4}","label":"第 4 頁","created_at":""}]"#,
            ),
            (
                "Content-Type: application/json\r\n",
                r#"{"links":[{"q":"一句","refs":[{"page":"w/slug5","title":"五","claim":"c"}],"page":5}]}"#,
            ),
            ("Content-Type: application/json\r\n", "壞掉"),
            ("Content-Type: application/json\r\n", r#"{"links":[]}"#),
            (
                "Content-Type: application/json\r\n",
                r#"[{"id":7,"type":"highlight","location":"{\"page\":9}","selected_text":"那句","color":"green","note":"","document_id":3,"document_title":"書","created_at":"","updated_at":""}]"#,
            ),
            (
                "Content-Type: application/json\r\n",
                r#"{"id":2,"type":"highlight","location":"{\"page\":4,\"text\":\"新\"}","selected_text":"新","color":"blue","note":null,"created_at":"","updated_at":""}"#,
            ),
            (
                "Content-Type: application/json\r\n",
                r#"{"id":6,"location":"{\"page\":5}","label":"第 5 頁","created_at":""}"#,
            ),
            (
                "Content-Type: application/json\r\n",
                r#"{"message":"Bookmark deleted"}"#,
            ),
            ("Content-Type: application/json\r\n", r#"{"message":"ok"}"#),
            // EPUB：下載、進度（壞的：不知道上次讀到哪）、劃線，ready 時拿全本的頁邊標記
            (
                "Content-Disposition: attachment; filename=\"b.epub\"\r\n",
                "PK\u{3}\u{4}0123",
            ),
            ("Content-Type: application/json\r\n", "壞掉"),
            ("Content-Type: application/json\r\n", "[]"),
            ("Content-Type: application/json\r\n", "[]"),
            (
                "Content-Type: application/json\r\n",
                r#"{"links":[{"q":"原句","refs":[{"page":"w/e","title":"E","claim":"c"}],"page":null}]}"#,
            ),
            // 頁邊標記沒拿到，翻頁再試
            ("Content-Type: application/json\r\n", "壞掉"),
            (
                "Content-Type: application/json\r\n",
                r#"{"links":[{"q":"再試","refs":[{"page":"w/again","title":"E","claim":"c"}],"page":null}]}"#,
            ),
            // 送位置前先問別台讀到哪
            (
                "Content-Type: application/json\r\n",
                r#"{"location":"epubcfi(/6/8)","page":null,"percentage":0.5,"settings":null}"#,
            ),
        ];
        let srv = std::thread::spawn(move || {
            // 開書的三支同時問，誰先到不一定：照路徑回，記在它那一格
            let mut left: Vec<(usize, &str, &str)> = (replies.iter().enumerate())
                .map(|(i, (h, b))| (i, *h, *b))
                .collect();
            let want = |i: usize| match i {
                1 | 13 => "/progress ",
                2 | 14 => "/annotations ",
                3 | 15 => "/bookmarks ",
                _ => "",
            };
            let mut seen = vec![String::new(); left.len()];
            while !left.is_empty() {
                let (s, _) = l.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut first = String::new();
                r.read_line(&mut first).unwrap();
                let mut len = 0usize;
                let mut chunked = false;
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    let low = line.to_ascii_lowercase();
                    if let Some(v) = low.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    chunked |= low.starts_with("transfer-encoding: chunked");
                    if line == "\r\n" {
                        break;
                    }
                }
                if chunked {
                    let mut size = String::new();
                    r.read_line(&mut size).unwrap();
                    len = usize::from_str_radix(size.trim(), 16).unwrap();
                }
                let mut b = vec![0; len];
                r.read_exact(&mut b).unwrap();
                let at = left.iter().position(|(i, ..)| first.contains(want(*i)));
                let (i, h, body) = left.remove(at.unwrap());
                seen[i] = format!("{}{}", first.trim_end(), String::from_utf8(b).unwrap());
                let mut s = s;
                write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n{h}\r\n",
                    body.len()
                )
                .unwrap();
                s.write_all(body.as_bytes()).unwrap();
            }
            seen
        });
        set_token(&base, Some("qtk_test".into())).unwrap();
        // 先抓好書檔（不開書），再抓一次是現成的
        assert_eq!(fetch_book(3, "pdf"), json!({}));
        assert!(message(r#"{"kind":"ready"}"#).is_none());
        assert_eq!(fetch_book(3, "pdf"), json!({}));
        let o = open_book(3, "pdf", None);
        assert_eq!(
            o["url"],
            format!("{ORIGIN}/reader.html?book=3&kind=pdf&page=4"),
            "{o}"
        );

        // 頁面讀得到快取裡的這本，Range 照給
        let b = book("3", Some("bytes=0-3"));
        assert_eq!(
            (b["status"].as_u64(), b["count"].as_u64()),
            (Some(206), Some(4))
        );
        assert_eq!(b["range"], "bytes 0-3/19");
        assert_eq!(b["mime"], "application/pdf");
        assert_eq!(b["csp"], reader::BOOK_CSP);
        assert_eq!(book("3", None)["status"], 200);
        for bad in ["../index.json", "4", "abc"] {
            assert_eq!(book(bad, None)["status"], 404, "{bad}");
        }

        // bridge：ready 畫舊的劃線和書籤、不認得的丟掉、位置先記著
        let e = message(r#"{"kind":"ready"}"#).unwrap();
        let js = e["eval"].as_str().unwrap();
        assert!(
            js.contains(r#""text":"舊""#)
                && js.contains(r#"bookmarks([{"label":"第 4 頁","page":4}])"#),
            "{e}"
        );
        assert!(message(r#"{"kind":"open","path":"/etc"}"#).is_none());
        // PDF 翻到新的一頁順便拿頁邊標記；拿過的不再拿，拿不到下次翻到再試
        let x = message(r#"{"kind":"explain","text":"均線"}"#).unwrap();
        assert_eq!(x["explain"], reader::EXPLAIN_ASK);
        assert_eq!(open().as_ref().unwrap().selection.as_deref(), Some("均線"));
        // 從出處開的，畫面重建後從哪裡開：還沒報過位置照原本的；翻過、記下了就照平常；只是來看一段是現在這頁
        assert_eq!(book_from("4").as_deref(), Some("4"));
        let p5 = message(r#"{"kind":"progress","page":5}"#).unwrap();
        assert_eq!(book_from("4"), None);
        // 記下過的，之後又來一則不記的（頁面自己跳的），還是照平常接回去
        open().as_mut().unwrap().keep = Keep::No;
        message(r#"{"kind":"progress","page":5}"#).unwrap();
        assert_eq!(book_from("4"), None);
        open().as_mut().unwrap().keep = Keep::Yes;
        open().as_mut().unwrap().told = Some(false);
        assert_eq!(book_from("4").as_deref(), Some("5"));
        assert_eq!(p5["later"], true);
        assert!(p5["eval"].as_str().unwrap().contains("w/slug5"), "{p5}");
        assert!(message(r#"{"kind":"progress","page":5}"#).unwrap()["eval"].is_null());
        for _ in 0..2 {
            let p6 = message(r#"{"kind":"progress","page":6}"#).unwrap();
            assert_eq!(
                (p6["later"].as_bool(), p6["eval"].is_null()),
                (Some(true), true)
            );
        }
        // 我的劃線：點得開的帶 kind 和 location，空的筆記當沒有
        let m = mine(0);
        let items = m["items"].to_string();
        let n = m["items"].as_array().unwrap().len();
        let count =
            |q: &str, c: Option<&str>| (mine_pick(&items, q, c)["items"].as_array().unwrap()).len();
        assert_eq!(count("", None), n);
        assert_eq!(count("這幾個字不在裡面", None), 0);
        assert_eq!(count("", Some("#000000")), 0);
        assert!(count("", Some("#4ade80")) >= 1);
        let it = &m["items"][0];
        assert_eq!(
            (
                &it["book"],
                &it["kind"],
                &it["rgb"],
                &it["note"],
                &m["more"]
            ),
            (
                &json!(3),
                &json!("pdf"),
                &json!("#4ade80"),
                &Value::Null,
                &json!(false)
            ),
            "{m}"
        );
        assert_eq!(it["page"], "第 9 頁");
        assert_eq!(
            reader::location_at(it["location"].as_str().unwrap()),
            Some((BookKind::Pdf, At::Page(9)))
        );
        // 劃線存回後端，下次 ready 一起畫
        let h = message(r#"{"kind":"highlight","color":"blue","text":"新","page":4}"#).unwrap();
        assert_eq!(h["saved"], true, "{h}");
        assert!(
            h["eval"].as_str().unwrap().contains(r#""quote":"新""#),
            "{h}"
        );
        // 書籤：加第 5 頁、拿掉第 4 頁，每次回整份清單；已經有的不再送
        let b = message(r#"{"kind":"bookmark","label":"第 5 頁","page":5}"#).unwrap();
        assert!(
            b["eval"]
                .as_str()
                .unwrap()
                .ends_with(r#"[{"label":"第 4 頁","page":4},{"label":"第 5 頁","page":5}])"#),
            "{b}"
        );
        let b = message(r#"{"kind":"unbookmark","page":4}"#).unwrap();
        assert!(
            b["eval"]
                .as_str()
                .unwrap()
                .ends_with(r#"([{"label":"第 5 頁","page":5}])"#),
            "{b}"
        );
        assert!(
            message(r#"{"kind":"bookmark","label":"第 5 頁","page":5}"#).unwrap()["error"]
                .is_null()
        );
        assert!(message(r#"{"kind":"ready"}"#).unwrap()["eval"]
            .as_str()
            .unwrap()
            .contains(r#""text":"新""#));
        // 全螢幕、匯出：頁面只說要做，Kotlin 做；匯出的內容是 App 手上的劃線，檔名的路徑字元換掉
        assert_eq!(
            message(r#"{"kind":"fullscreen"}"#).unwrap(),
            json!({"full": "toggle"})
        );
        assert_eq!(
            message(r#"{"kind":"fullscreen","on":false}"#).unwrap(),
            json!({"full": "leave"})
        );
        assert_eq!(
            message(r#"{"kind":"export"}"#).unwrap(),
            json!({"export": true})
        );
        let x = notes_export("a/b", "2026-12-20 14:30");
        assert_eq!(x["name"], "a b-筆記.md", "{x}");
        let md = x["md"].as_str().unwrap();
        assert!(
            md.starts_with("# a/b — 閱讀筆記")
                && md.contains("> 舊")
                && md.contains("> 新")
                && md.ends_with("匯出時間：2026-12-20 14:30\n"),
            "{md}"
        );
        // 回書架：只送最後的位置，之後的訊息丟掉
        assert!(close_book().is_none());
        assert!(flush().is_none());
        assert!(message(r#"{"kind":"ready"}"#).is_none());
        assert!(notes_export("t", "")["error"].is_string());

        // EPUB 的 ready：劃線和頁邊標記兩段 JS 要用 ; 隔開（審查 e35e43c）
        assert!(open_book(4, "epub", None)["url"].is_string());
        let e = message(r#"{"kind":"ready"}"#).unwrap();
        // 這本沒有劃線：不開存檔畫面，告訴他（審查 c7aee57）
        assert!(notes_export("e", "")["error"]
            .as_str()
            .unwrap()
            .contains("還沒有劃線"));
        let js = e["eval"].as_str().unwrap();
        assert!(
            js.starts_with(
                "window.nook && window.nook.paint([]);window.nook && window.nook.bookmarks([]);window.nook && window.nook.links("
            ) && js.contains("w/e"),
            "{js}"
        );
        // 頁邊標記那次沒拿到：翻頁再試，拿到就不再問
        open().as_mut().unwrap().linked.clear();
        let turn = || message(r#"{"kind":"progress","cfi":"epubcfi(/6/2)"}"#).unwrap();
        assert!(turn()["eval"].is_null());
        assert!(turn()["eval"].as_str().unwrap().contains("w/again"));
        assert!(turn()["eval"].is_null());
        // 送的時候才知道別台讀到更後面：說一聲，這次翻的不存；重建後是現在這頁，不是別台那頁
        message(r#"{"kind":"progress","cfi":"epubcfi(/6/2)"}"#).unwrap();
        assert_eq!(book_from("x"), None);
        assert!(flush().unwrap()["note"].is_string());
        assert_eq!(book_from("x").as_deref(), Some("epubcfi(/6/2)"));
        assert!(close_book().is_none());

        let seen = srv.join().unwrap();
        assert!(seen[0].starts_with("GET /knowledge/document/3/download "));
        assert!(seen[3].starts_with("GET /knowledge/documents/3/bookmarks "));
        assert!(seen[4].starts_with("GET /knowledge/wiki/book-links/3?page=5 "));
        assert!(seen[6].starts_with("GET /knowledge/wiki/book-links/3?page=6 "));
        assert!(seen[7].starts_with("GET /knowledge/documents/annotations?limit=50&offset=0 "));
        assert!(seen[8].starts_with("POST /knowledge/documents/3/annotations "));
        let sent: Value = serde_json::from_str(&seen[8][seen[8].find('{').unwrap()..]).unwrap();
        assert_eq!(sent["color"], "blue");
        assert!(seen[9].starts_with("POST /knowledge/documents/3/bookmarks "));
        let sent: Value = serde_json::from_str(&seen[9][seen[9].find('{').unwrap()..]).unwrap();
        assert_eq!(
            (sent["location"].as_str(), sent["label"].as_str()),
            (Some(r#"{"page":5}"#), Some("第 5 頁"))
        );
        assert!(sent["client_id"].is_string());
        assert!(seen[10].starts_with("DELETE /knowledge/documents/3/bookmarks/5 "));
        assert!(seen[11].starts_with("POST /knowledge/documents/3/progress "));
        assert!(seen[12].starts_with("GET /knowledge/document/4/download "));
        assert!(seen[15].starts_with("GET /knowledge/documents/4/bookmarks "));
        assert!(
            seen[16].starts_with("GET /knowledge/wiki/book-links/4 "),
            "{}",
            seen[16]
        );
        let sent: Value = serde_json::from_str(&seen[11][seen[11].find('{').unwrap()..]).unwrap();
        assert_eq!(
            (sent["page"].as_u64(), sent["location"].as_str()),
            (Some(6), Some("6"))
        );
        // 過期（不是按登出）也清掉下載的書
        let c = CACHE.get().unwrap();
        c.commit(c.begin(9, BookKind::Pdf).unwrap()).unwrap();
        assert!(c.get(9).is_some());
        set_token("http://127.0.0.1:9", None).unwrap();
        assert!(c.get(9).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
