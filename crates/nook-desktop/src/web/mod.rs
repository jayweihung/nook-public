//! 原生 webview（Mac：WKWebView，Windows：WebView2，都經過 wry），放在 gpui 視窗裡某個元素的位置。
//! 頁面只從 `nook://app/` 載入，檔案（repo 根目錄的 `web/`）在編譯時編進執行檔，不讀磁碟；
//! 表裡沒有的路徑一律 404，所以 `..` 跳不出去。CSP 在回應 header 和 reader.html 的 meta 各一份。
//! 書檔走 `nook://app/book/<id>`：只回 nook-core 的 BookCache 對照表裡有的那本（設計 1215-0040 §1）。
//! 熱門報告走 `nook://app/report/<名字>`：只回 App 記憶體裡正在看的那一份（[`set_report`]），不寫磁碟，header 帶 REPORT_CSP。
//! 頁面和 App 之間的規則（CSP、bridge 訊息、`/book/` 的 Range）在 nook-core 的 reader，跟 Android 共用；這裡只放 wry 的部分。
//! 影音的聲音另開一頁 `nook://app/player.html`（[`Kind::Player`]，不顯示，CSP 是 nook-core 的 media::PLAYER_CSP）。
//! 上課頁老師的動畫另開一頁 `nook://app/anim.html`（[`Kind::Anim`]，跟播放器共用 player.js，CSP 是 nook-core 的 lesson::ANIM_CSP）。
//! 熱門影片在 App 裡播另開一頁 `nook://app/yt.html`（[`Kind::Video`]）：只放 nocookie 的嵌入播放器，網址 Rust 組（[`set_video`]），
//! CSP 是 nook-core 的 trend::YT_CSP；資料不存磁碟（incognito），關掉頁面、登出就沒了（#534 審查和資安審查）。
//! Linux 桌面版不支援：`Page` 開不出來，`open` 什麼都不做。

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};

use gpui_kit::{App, Bounds, Pixels, Window};
use nook_core::cache::{self, BookCache};
use nook_core::lesson::ANIM_CSP;
use nook_core::media::{self, PlayerMsg, PLAYER_CSP};
use nook_core::reader::{self, Msg, NoteChange, BOOK_CSP, CSP, REPORT_CSP};
use nook_core::trend::{self, YtMsg, YT_CSP};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(debug_assertions, target_os = "macos"))]
pub use macos::real_input;
#[cfg(windows)]
mod win;

/// 第一頁
pub const START: &str = "nook://app/reader.html";

/// 頁面送來的訊息（已照白名單檢查過）。只有一個主視窗，所以整個 App 一條
fn chan() -> &'static (async_channel::Sender<Msg>, async_channel::Receiver<Msg>) {
    static C: OnceLock<(async_channel::Sender<Msg>, async_channel::Receiver<Msg>)> =
        OnceLock::new();
    C.get_or_init(async_channel::unbounded)
}

/// 收頁面訊息的那一端
pub fn inbox() -> async_channel::Receiver<Msg> {
    chan().1.clone()
}

/// 播放器頁送來的訊息（已照白名單檢查過）
fn player_chan() -> &'static (
    async_channel::Sender<PlayerMsg>,
    async_channel::Receiver<PlayerMsg>,
) {
    static C: OnceLock<(
        async_channel::Sender<PlayerMsg>,
        async_channel::Receiver<PlayerMsg>,
    )> = OnceLock::new();
    C.get_or_init(async_channel::unbounded)
}

pub fn player_inbox() -> async_channel::Receiver<PlayerMsg> {
    player_chan().1.clone()
}

/// 動畫頁送來的（格式跟播放器頁一樣）
fn anim_chan() -> &'static (
    async_channel::Sender<PlayerMsg>,
    async_channel::Receiver<PlayerMsg>,
) {
    static C: OnceLock<(
        async_channel::Sender<PlayerMsg>,
        async_channel::Receiver<PlayerMsg>,
    )> = OnceLock::new();
    C.get_or_init(async_channel::unbounded)
}

pub fn anim_inbox() -> async_channel::Receiver<PlayerMsg> {
    anim_chan().1.clone()
}

/// 影片頁送來的（已照白名單檢查過）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoMsg {
    Page(YtMsg),
    /// 播放器裡想開新視窗（點標題、Logo）：已經擋掉，App 改用系統瀏覽器開自己那支的 watch 網址
    NewWindow,
}

fn video_chan() -> &'static (
    async_channel::Sender<VideoMsg>,
    async_channel::Receiver<VideoMsg>,
) {
    static C: OnceLock<(
        async_channel::Sender<VideoMsg>,
        async_channel::Receiver<VideoMsg>,
    )> = OnceLock::new();
    C.get_or_init(async_channel::unbounded)
}

pub fn video_inbox() -> async_channel::Receiver<VideoMsg> {
    video_chan().1.clone()
}

/// 網頁程序死了（多半是記憶體不夠被系統收掉）的是哪一頁；true 是整個網頁框都不能用了，要重建（只有 Windows）
type Gone = (Kind, bool);

fn gone_chan() -> &'static (async_channel::Sender<Gone>, async_channel::Receiver<Gone>) {
    static C: OnceLock<(async_channel::Sender<Gone>, async_channel::Receiver<Gone>)> =
        OnceLock::new();
    C.get_or_init(async_channel::unbounded)
}

pub fn gone_inbox() -> async_channel::Receiver<Gone> {
    gone_chan().1.clone()
}

/// 兩個平台共用：記一筆、告訴 App。網頁框還能用時，`load` 會開新的程序
#[cfg(any(target_os = "macos", windows))]
fn gone(kind: Kind, whole: bool) {
    eprintln!("nook: {kind:?} 頁的網頁程序死了（整個網頁框：{whole}）");
    let _ = gone_chan().0.try_send((kind, whole));
}

/// 開好了（true）或開不起來（false）的是哪一頁；Windows 要等一下才知道
type Opened = (Kind, bool);

/// 使用者按進網頁（書、報告、影片、動畫）：鍵盤跟著過去了，App 的輸入框不能還亮著
type Pressed = (async_channel::Sender<()>, async_channel::Receiver<()>);

#[cfg(not(test))]
fn pressed_chan() -> Pressed {
    static C: OnceLock<Pressed> = OnceLock::new();
    C.get_or_init(async_channel::unbounded).clone()
}

/// 測試一條執行緒一份：好幾個 App 同時在跑，共用的話訊號會被別的測試收走
#[cfg(test)]
fn pressed_chan() -> Pressed {
    thread_local!(static C: Pressed = async_channel::unbounded());
    C.with(Clone::clone)
}

pub fn pressed_inbox() -> async_channel::Receiver<()> {
    pressed_chan().1
}

/// 鍵盤在某個網頁裡就拿回來給 App。gpui 不認得 wry 加的子 view，換焦點時不會自己拿：
/// 字母會一路傳到輸入框，刪除、方向鍵、注音卻被網頁吃掉（#1496）
pub fn keys_back(window: &Window) {
    #[cfg(test)]
    KEYS_BACK.set(KEYS_BACK.get() + 1);
    #[cfg(target_os = "macos")]
    macos::keys_back(window);
    #[cfg(windows)]
    win::keys_back(window);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = window;
}

#[cfg(test)]
thread_local!(pub static KEYS_BACK: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });

/// 測試當作按進網頁
#[cfg(test)]
pub fn press() {
    let _ = pressed_chan().0.try_send(());
}

fn opened_chan() -> &'static (
    async_channel::Sender<Opened>,
    async_channel::Receiver<Opened>,
) {
    static C: OnceLock<(
        async_channel::Sender<Opened>,
        async_channel::Receiver<Opened>,
    )> = OnceLock::new();
    C.get_or_init(async_channel::unbounded)
}

pub fn opened_inbox() -> async_channel::Receiver<Opened> {
    opened_chan().1.clone()
}

/// 放進 `slot`，告訴 App 成不成
#[cfg(any(target_os = "macos", windows))]
fn opened(slot: &Slot, kind: Kind, page: Result<Page, String>) {
    let ok = page.is_ok();
    match page {
        Ok(page) => *slot.borrow_mut() = Some(page),
        Err(e) => eprintln!("nook: 開不了 webview：{e}"),
    }
    let _ = opened_chan().0.try_send((kind, ok));
}

/// 網頁框建不起來時寫的
pub const NO_PAGE: &str = if cfg!(windows) {
    "打不開：這台可能沒有 Microsoft Edge WebView2，裝好再重開 Nook"
} else {
    "打不開，重開 Nook 再試"
};

/// 視窗裡的哪一頁：閱讀器（書、報告，顯示出來）、播放器（影音的聲音，一直藏著）、熱門影片、上課頁老師的動畫
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Reader,
    Player,
    Video,
    Anim,
}

/// 播放器頁
pub const PLAYER: &str = "nook://app/player.html";

/// `nook://app/` 底下有的檔：路徑、內容、Content-Type。第三方的版本、來源、sha256 見 web/VENDOR.md。
const FILES: &[(&str, &[u8], &str)] = &[
    (
        "reader.html",
        include_bytes!("../../../../web/reader.html"),
        "text/html; charset=utf-8",
    ),
    (
        "reader.js",
        include_bytes!("../../../../web/reader.js"),
        "text/javascript; charset=utf-8",
    ),
    (
        "player.html",
        include_bytes!("../../../../web/player.html"),
        "text/html; charset=utf-8",
    ),
    (
        "player.js",
        include_bytes!("../../../../web/player.js"),
        "text/javascript; charset=utf-8",
    ),
    (
        "anim.html",
        include_bytes!("../../../../web/anim.html"),
        "text/html; charset=utf-8",
    ),
    (
        "anim.css",
        include_bytes!("../../../../web/anim.css"),
        "text/css; charset=utf-8",
    ),
    (
        "yt.js",
        include_bytes!("../../../../web/yt.js"),
        "text/javascript; charset=utf-8",
    ),
    (
        "pdf.mjs",
        include_bytes!("../../../../web/vendor/pdf.min.mjs"),
        "text/javascript; charset=utf-8",
    ),
    (
        "pdf.worker.mjs",
        include_bytes!("../../../../web/vendor/pdf.worker.min.mjs"),
        "text/javascript; charset=utf-8",
    ),
    (
        "epub.js",
        include_bytes!("../../../../web/vendor/epub.min.js"),
        "text/javascript; charset=utf-8",
    ),
    (
        "jszip.js",
        include_bytes!("../../../../web/vendor/jszip.min.js"),
        "text/javascript; charset=utf-8",
    ),
];

/// 只有 debug build 有的驗證頁（第 0 步的 inline script、fetch 測試搬到這裡），release 不帶
#[cfg(debug_assertions)]
const DEBUG_FILES: &[(&str, &[u8], &str)] = &[
    (
        "test-csp.html",
        include_bytes!("../../../../web/test-csp.html"),
        "text/html; charset=utf-8",
    ),
    (
        "test-csp.js",
        include_bytes!("../../../../web/test-csp.js"),
        "text/javascript; charset=utf-8",
    ),
    (
        "test-frame.js",
        include_bytes!("../../../../web/test-frame.js"),
        "text/javascript; charset=utf-8",
    ),
];
#[cfg(not(debug_assertions))]
const DEBUG_FILES: &[(&str, &[u8], &str)] = &[];

/// 頁面網址開頭（只認這裡來的導覽和訊息）。Windows 的 wry 把 `nook://<主機>/` 換成 `https://nook.<主機>/` 才攔得到；
/// WebView2 攔到之前就會查網域、先連線，所以主機一定要是 localhost：`*.localhost` 不出這台。
/// 原本的 `nook://app/` 會變成別人的網域，每次開 App 都連過去（#921）
#[cfg(not(windows))]
const PAGE: &str = "nook://app/";
#[cfg(windows)]
const PAGE: &str = "https://nook.localhost/";

/// `nook://app/…` 換成這台網頁元件認的開頭（[`PAGE`]）；別的網址原樣留著，交給導覽檢查擋。
/// 第一個網址和之後的 `load_url` 都要先換：Windows 上沒換就被 [`nav_allowed`] 擋下，書和報告整片空白
#[cfg(any(target_os = "macos", windows, test))]
fn page_url(url: &str, page: &str) -> String {
    match url.strip_prefix("nook://app/") {
        Some(rest) => format!("{page}{rest}"),
        None => url.into(),
    }
}

/// 協定 handler 收到的網址 → 裡面共用的 `nook://app/…`。Windows 的 wry 把 [`PAGE`] 換回 `nook://localhost/…` 才給
/// （`host` 是這台該有的開頭）；別的主機一律 None（404）
#[cfg(any(target_os = "macos", windows, test))]
fn asked(uri: &str, host: &str) -> Option<String> {
    Some(format!("nook://app/{}", uri.strip_prefix(host)?))
}

#[cfg(target_os = "macos")]
const ASKED: &str = "nook://app/";
#[cfg(windows)]
const ASKED: &str = "nook://localhost/";

/// 網址的路徑部分（去掉 `?`、`#`）
fn path_of<'a>(uri: &'a str, prefix: &str) -> Option<&'a str> {
    uri.strip_prefix(prefix)?.split(['?', '#']).next()
}

/// `nook://app/<檔名>` 對到的檔；其他主機、其他協定、表裡沒有的路徑都是 None（404）。
/// 只比對整個檔名，不拼路徑，所以 `..`、`%2e%2e`、`/` 開頭、反斜線都對不到。
pub fn asset(uri: &str) -> Option<(&'static [u8], &'static str)> {
    let path = path_of(uri, "nook://app/")?;
    FILES
        .iter()
        .chain(DEBUG_FILES)
        .find(|(name, ..)| *name == path)
        .map(|&(_, body, mime)| (body, mime))
}

/// `nook://app/book/<id>` 的 `<id>` 那段（給 [`reader::book_reply`]）；不是這種網址就 None
#[cfg(any(target_os = "macos", windows))]
fn book_rest(uri: &str) -> Option<&str> {
    path_of(uri, "nook://app/book/")
}

/// 熱門報告的網址開頭（後面接報告名字）
pub const REPORT: &str = "nook://app/report/";

/// 正在看的報告：名字、HTML。只放記憶體
static REPORT_DOC: Mutex<Option<(String, String)>> = Mutex::new(None);

/// 換掉正在看的報告（None 是關掉）
pub fn set_report(doc: Option<(String, String)>) {
    if let Ok(mut d) = REPORT_DOC.lock() {
        *d = doc;
    }
}

/// 報告裡按了的連結，給 App 用系統瀏覽器開
fn link_chan() -> &'static (
    async_channel::Sender<String>,
    async_channel::Receiver<String>,
) {
    static C: OnceLock<(
        async_channel::Sender<String>,
        async_channel::Receiver<String>,
    )> = OnceLock::new();
    C.get_or_init(async_channel::unbounded)
}

pub fn link_inbox() -> async_channel::Receiver<String> {
    link_chan().1.clone()
}

/// 使用者按的連結要不要交給系統瀏覽器：現在這頁（from）就是開著的那份報告（open 是它的名字）、連到 https 才交。
/// 頁面自己跳的（meta refresh）呼叫的人先擋掉；報告的 CSP 是 sandbox，沒有腳本
fn report_link(open: Option<&str>, from: &str, url: &str, kind: Kind) -> bool {
    let name = path_of(from, PAGE).and_then(|p| p.strip_prefix("report/"));
    kind == Kind::Reader
        && open.is_some()
        && open == name
        && url.starts_with("https://")
        && path_of(url, PAGE).is_none()
}

/// 使用者在頁面上按了連結（導覽本身由 [`nav_check`] 擋）：是報告的就交給 App
#[cfg(any(target_os = "macos", windows))]
fn clicked(from: &str, url: &str, kind: Kind) {
    let open = REPORT_DOC.lock().ok();
    let open = open.as_ref().and_then(|d| Some(d.as_ref()?.0.as_str()));
    if report_link(open, from, url, kind) {
        let _ = link_chan().0.try_send(url.to_owned());
    }
}

/// 報告名字只收 `[A-Za-z0-9_.-]`、不以 `.` 開頭（同 nook-core 的 trend_report），所以 `/`、`..`、`%2e` 都對不到
fn report_name(n: &str) -> bool {
    !n.is_empty()
        && !n.starts_with('.')
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// `nook://app/report/<名字>` 對到的 HTML：名字要合法、而且是正在看的那份
fn report_html(uri: &str) -> Option<String> {
    let name = path_of(uri, REPORT).filter(|n| report_name(n))?;
    let doc = REPORT_DOC.lock().ok()?;
    doc.as_ref()
        .filter(|(n, _)| n == name)
        .map(|(_, h)| h.clone())
}

/// 上課頁老師的動畫
pub const ANIM: &str = "nook://app/anim.html";
/// 影片頁的樣板（`{{src}}`、`{{id}}` 換成核過的），不在 [`FILES`]：要先 [`set_video`] 才有頁面
const YT_HTML: &str = include_str!("../../../../web/yt.html");

/// 影片頁網址（Windows、測試；Mac 改掛 [`VIDEO_PAGE`]）
pub const VIDEO: &str = "nook://app/yt.html";

/// 影片頁在導覽、訊息裡看到的網址；頁面的來源（嵌入網址的 origin）；CSP；頁面裡放的腳本。
/// Mac：loadHTMLString 掛在 https 的 base URL（YouTube 要 Referer 認得出 App，`nook://` 送不出來，錯誤 153），
/// 只准這個網址本身，它底下其他網址都不准（不是真的網站）。Windows 的頁面本來就是 https://nook.localhost/yt.html
#[cfg(target_os = "macos")]
const VIDEO_PAGE: (&str, &str, &str, &str) = (
    "https://org.quarktech.nook/",
    trend::YT_APP_ORIGIN,
    trend::YT_CSP_APP,
    // yt.js 由 configure 注入（https 頁面拿不到 nook://app/ 的檔）
    "",
);
#[cfg(windows)]
const VIDEO_PAGE: (&str, &str, &str, &str) = (
    "https://nook.localhost/yt.html",
    "https://nook.localhost",
    YT_CSP,
    YT_SCRIPT,
);
#[cfg(not(any(target_os = "macos", windows)))]
const VIDEO_PAGE: (&str, &str, &str, &str) = (VIDEO, "nook://app", YT_CSP, YT_SCRIPT);

/// Windows、測試的影片頁照一般的 `<script src>` 放 yt.js（同來源）
#[cfg(not(target_os = "macos"))]
const YT_SCRIPT: &str = "<script src=\"yt.js\"></script>";

/// 正在播的影片：id、從第幾秒開始、一打開就播嗎。只放記憶體
static VIDEO_AT: Mutex<Option<(String, i64, bool)>> = Mutex::new(None);

/// 換掉正在播的影片（None 是關掉）
pub fn set_video(v: Option<(String, i64, bool)>) {
    if let Ok(mut x) = VIDEO_AT.lock() {
        *x = v;
    }
}

/// 影片頁：嵌入網址在 nook-core 組（id 核過、start 是整數），放進樣板；沒有影片、id 不合格就 None
pub(crate) fn video_html() -> Option<String> {
    let v = VIDEO_AT.lock().ok()?;
    let (id, start, play) = v.as_ref()?;
    let (_, origin, csp, scripts) = VIDEO_PAGE;
    let src = trend::embed_url(id, *start, *play, origin)?.replace('&', "&amp;");
    Some(
        YT_HTML
            .replace("{{src}}", &src)
            .replace("{{id}}", id)
            .replace("{{csp}}", csp)
            .replace("{{scripts}}", scripts),
    )
}

/// 書的快取；開不了（例如 Windows 沒有 LOCALAPPDATA）就是 None，`/book/` 全部 404
pub(crate) fn books() -> Option<&'static BookCache> {
    static BOOKS: OnceLock<Option<BookCache>> = OnceLock::new();
    BOOKS
        .get_or_init(|| match cache::default_dir().and_then(BookCache::open) {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("nook: 開不了書的快取：{e}");
                None
            }
        })
        .as_ref()
}

/// 閱讀器的主框架只准 `nook://app/`（Windows 是 `https://nook.localhost/`）底下的頁面（reader.html、report/<名字>，debug 多 test-csp.html），
/// 子框架只准 EPUB 書頁的 srcdoc（`about:srcdoc`）；播放器只准 player.html、沒有子框架（審查和資安審查 a4510b4）；
/// 影片頁只准 yt.html、子框架只准 nocookie 的 `/embed/<id>`（[`trend::embed_allowed`]，#534）。其他全擋：外部網址、`/book/`（書檔不能當頁面開，審查意見 ①）、
/// JS 檔、書裡的相對連結（書頁的連結會直接導覽書頁 iframe）。
/// 分主框架、子框架：Mac 用自己的 WKNavigationDelegate 看 targetFrame（macos.rs）；
/// Windows 的 wry 掛在 WebView2 的 NavigationStarting，那只有主框架會觸發（子框架是 FrameNavigationStarting，
/// 沒接），所以 wry 的 handler 一律當主框架，子框架交給 CSP 的 frame-src 和 sandbox。
/// 報告裡的連結在這裡一樣擋（外部網頁不進 App），使用者按的另外交給系統瀏覽器（[`clicked`]）
fn nav_allowed(url: &str, main: bool, kind: Kind) -> bool {
    match (kind, main) {
        (Kind::Reader, true) => path_of(url, PAGE).is_some_and(|p| {
            p == "reader.html"
                || (cfg!(debug_assertions) && p == "test-csp.html")
                || p.strip_prefix("report/").is_some_and(report_name)
        }),
        (Kind::Reader, false) => url == SRCDOC,
        (Kind::Player, true) => path_of(url, PAGE) == Some("player.html"),
        (Kind::Player, false) => false,
        (Kind::Anim, true) => path_of(url, PAGE) == Some("anim.html"),
        (Kind::Anim, false) => false,
        (Kind::Video, true) => is_video_page(url),
        // YouTube 頁面裡的空白框架（about:blank、about:srcdoc）只在影片頁放行；其他 about:、data:、javascript: 照擋
        (Kind::Video, false) => trend::embed_allowed(url) || url == "about:blank" || url == SRCDOC,
    }
}

/// 頁面想開新視窗：一律擋。影片頁的交給 App 用系統瀏覽器開它自己那支（不用頁面給的網址）
#[cfg(any(target_os = "macos", windows))]
fn new_window(url: &str, kind: Kind) {
    eprintln!(
        "nook: 擋下開新視窗 {}",
        url.chars().take(200).collect::<String>()
    );
    if kind == Kind::Video {
        let _ = video_chan().0.try_send(VideoMsg::NewWindow);
    }
}

/// [`nav_allowed`]，擋下的記一行
#[cfg(any(target_os = "macos", windows))]
fn nav_check(url: &str, main: bool, kind: Kind) -> bool {
    let ok = nav_allowed(url, main, kind);
    if !ok {
        eprintln!(
            "nook: 擋下{}導覽 {}",
            if main { "" } else { "子框架" },
            url.chars().take(200).collect::<String>()
        );
    }
    ok
}

/// epub.js 用 srcdoc 放書頁（sandbox 沒有 allow-scripts）；它的內容是 epub.js 從書裡讀出來的，沒有網址可以連
const SRCDOC: &str = "about:srcdoc";

#[cfg(any(target_os = "macos", windows))]
pub struct Page {
    web: wry::WebView,
    /// 套過的縮放（照 App 的縮放，變了才叫 webview）
    zoom: std::cell::Cell<f32>,
    /// 套過的深淺色
    #[cfg(windows)]
    dark: std::cell::Cell<Option<bool>>,
    /// 導覽 delegate（WKWebView 只留 weak），跟著頁面留著
    #[cfg(target_os = "macos")]
    _nav: objc2::rc::Retained<macos::NavDelegate>,
    /// 書頁裡的 E 鍵；頁面收掉就拿掉
    #[cfg(target_os = "macos")]
    _keys: Option<macos::Keys>,
    /// 按進這一頁；頁面收掉就拿掉
    #[cfg(target_os = "macos")]
    _press: Option<macos::Press>,
    /// WebView2 的資料夾；建立時讀，跟著頁面留著
    #[cfg(windows)]
    _context: wry::WebContext,
}

/// Linux 桌面版不支援：沒有值，`place` 永遠不會被叫到
#[cfg(not(any(target_os = "macos", windows)))]
pub enum Page {}

/// 視窗裡那一頁；Windows 要等一個 task 才建好，先是 None
pub type Slot = Rc<RefCell<Option<Page>>>;

impl Page {
    /// 移到 `b`（視窗座標、左上角原點、邏輯 px），None 就藏起來
    #[cfg(any(target_os = "macos", windows))]
    pub fn place(&self, b: Option<Bounds<Pixels>>) {
        use wry::dpi::{LogicalPosition, LogicalSize};
        match b.filter(|b| f32::from(b.size.width) >= 1. && f32::from(b.size.height) >= 1.) {
            Some(b) => {
                let _ = self.web.set_bounds(wry::Rect {
                    position: LogicalPosition::new(f32::from(b.origin.x), f32::from(b.origin.y))
                        .into(),
                    size: LogicalSize::new(f32::from(b.size.width), f32::from(b.size.height))
                        .into(),
                });
                let z = crate::theme::zoom();
                if self.zoom.replace(z) != z {
                    let _ = self.web.zoom(f64::from(z));
                }
                // Windows 的網頁深淺色跟系統走，不跟 App 選的；Mac 由 set_window_appearance 一起換
                #[cfg(windows)]
                if let Some(dark) = crate::theme::dark() {
                    if self.dark.replace(Some(dark)) != Some(dark) {
                        use wry::WebViewExtWindows;
                        let _ = self.web.set_theme(if dark {
                            wry::Theme::Dark
                        } else {
                            wry::Theme::Light
                        });
                    }
                }
                let _ = self.web.set_visible(true);
            }
            None => {
                let _ = self.web.set_visible(false);
            }
        }
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    pub fn place(&self, _: Option<Bounds<Pixels>>) {
        match *self {}
    }

    /// 鍵盤還給 App（點過頁面再關掉頁面之前叫，不然快捷鍵沒人收）
    pub fn blur(&self) {
        #[cfg(any(target_os = "macos", windows))]
        if let Err(e) = self.web.focus_parent() {
            eprintln!("nook: 鍵盤還不回來：{e}");
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        match *self {}
    }

    /// 換頁面（閱讀器 [`reader::reader_url`]、報告 [`REPORT`]；導覽檢查照樣擋別的）
    pub fn load(&self, url: &str) {
        #[cfg(any(target_os = "macos", windows))]
        if let Err(e) = self.web.load_url(&page_url(url, PAGE)) {
            eprintln!("nook: 開不了 {url}：{e}");
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = url;
            match *self {}
        }
    }

    /// 在頁面跑一段 JS（只給 Rust 自己組的呼叫，資料一律先 serde_json 轉成 JSON）
    pub fn eval(&self, js: &str) {
        #[cfg(target_os = "macos")]
        macos::eval(&self.web, js);
        #[cfg(windows)]
        if let Err(e) = self.web.evaluate_script(js) {
            eprintln!("nook: 頁面跑不了 JS：{e}");
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = js;
            match *self {}
        }
    }
}

/// 在這個視窗開 `kind` 那頁，放進 `slot`
#[cfg(target_os = "macos")]
pub fn open(slot: &Slot, kind: Kind, window: &mut Window, _cx: &mut App) {
    // 測試的假視窗放不了網頁
    if !cfg!(test) {
        opened(slot, kind, macos::build(window, kind));
    }
}

#[cfg(windows)]
pub fn open(slot: &Slot, kind: Kind, window: &mut Window, cx: &mut App) {
    // 測試的假視窗放不了網頁
    if !cfg!(test) {
        win::open_later(slot.clone(), kind, window, cx);
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn open(_: &Slot, _: Kind, _: &mut Window, _: &mut App) {}

/// 兩個平台共用的設定：協定、bridge、只准待在 nook://app/、不開新視窗
#[cfg(any(target_os = "macos", windows))]
fn configure(b: wry::WebViewBuilder, kind: Kind) -> wry::WebViewBuilder {
    // wry 自己用「只注入主框架」的 user script 放 window.ipc（Mac：forMainFrameOnly，Windows：只有頂層文件），
    // 所以不用另外 with_initialization_script_for_main_only。子框架還是碰得到 webkit.messageHandlers.ipc，
    // 由 on_message 照網址丟掉。
    // 書檔在別的執行緒讀（Mac 的協定 handler 在主執行緒，整本讀會卡畫面）；其他檔是編進去的，直接回
    let b = b
        .with_asynchronous_custom_protocol("nook".into(), |_, req, out| {
            // 不是這台的開頭：空字串，下面每一種都對不到，回 404
            let uri = asked(&req.uri().to_string(), ASKED).unwrap_or_default();
            let range = req
                .headers()
                .get("range")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            if book_rest(&uri).is_some() {
                std::thread::spawn(move || out.respond(respond(&uri, range.as_deref(), books())));
            } else {
                out.respond(respond(&uri, None, books()));
            }
        })
        .with_ipc_handler(move |req| on_message(kind, &req.uri().to_string(), req.body()))
        // Windows 用這個（只有主框架會問）；Mac 建好後換成自己的 delegate（macos.rs），這個不會被叫到
        .with_navigation_handler(move |url| nav_check(&url, true, kind))
        .with_new_window_req_handler(move |url, _| {
            new_window(&url, kind);
            wry::NewWindowResponse::Deny
        })
        // 影片頁的 YouTube storage、老師的動畫不存磁碟、跟閱讀器分開：頁面關掉（關影片、登出）就沒了
        .with_incognito(matches!(kind, Kind::Video | Kind::Anim))
        .with_visible(false)
        .with_focused(false)
        .with_devtools(cfg!(debug_assertions))
        // 播放器 App 叫它播就播（沒有使用者在頁面上按）；影片是在清單按了才開的，打開就播；閱讀器照預設
        .with_autoplay(kind != Kind::Reader);
    match kind {
        Kind::Reader => b.with_url(page_url(&start_url(), PAGE)),
        Kind::Player => b.with_url(page_url(PLAYER, PAGE)),
        Kind::Anim => b.with_url(page_url(ANIM, PAGE)),
        // Mac 建好後由 macos.rs 用 loadHTMLString 掛到 https 的 base URL，這裡不載
        // yt.js 只注入主框架（YouTube 的子框架沒有），頁面的 CSP 管不到注入的腳本
        Kind::Video if cfg!(target_os = "macos") => b.with_initialization_script_for_main_only(
            String::from_utf8_lossy(include_bytes!("../../../../web/yt.js")),
            true,
        ),
        Kind::Video => b.with_url(page_url(VIDEO, PAGE)),
    }
}

/// 第一頁。debug build 可以用 `NOOK_BOOK=<id>` 直接開快取裡那本、`NOOK_PAGE=test-csp` 開驗證頁。
#[cfg(any(target_os = "macos", windows))]
fn start_url() -> String {
    #[cfg(debug_assertions)]
    {
        if std::env::var("NOOK_PAGE").as_deref() == Ok("test-csp") {
            return "nook://app/test-csp.html".into();
        }
        if let Some((id, kind)) = std::env::var("NOOK_BOOK")
            .ok()
            .and_then(|s| cache::parse_id(&s))
            .and_then(|id| Some((id, books()?.get(id)?.1)))
        {
            return format!("{START}?book={id}&kind={}", kind.ext());
        }
    }
    START.into()
}

#[cfg(any(target_os = "macos", windows))]
fn respond(
    uri: &str,
    range: Option<&str>,
    books: Option<&BookCache>,
) -> wry::http::Response<Cow<'static, [u8]>> {
    let mut extra: Vec<(&str, String)> = Vec::new();
    let (status, body, mime, csp): (u16, Cow<'static, [u8]>, &str, &str) = match book_rest(uri) {
        Some(rest) => match read_book(reader::book_reply(books, rest, range)) {
            Some((status, bytes, mime, content_range)) => {
                extra.push(("Accept-Ranges", "bytes".into()));
                if let Some(r) = content_range {
                    extra.push(("Content-Range", r));
                }
                (status, bytes.into(), mime, BOOK_CSP)
            }
            None => (
                404,
                b"404".as_slice().into(),
                "text/plain; charset=utf-8",
                BOOK_CSP,
            ),
        },
        None if path_of(uri, REPORT).is_some() => match report_html(uri) {
            Some(html) => (
                200,
                html.into_bytes().into(),
                "text/html; charset=utf-8",
                REPORT_CSP,
            ),
            None => (
                404,
                b"404".as_slice().into(),
                "text/plain; charset=utf-8",
                REPORT_CSP,
            ),
        },
        None if path_of(uri, "nook://app/") == Some("yt.html") => match video_html() {
            Some(html) => (
                200,
                html.into_bytes().into(),
                "text/html; charset=utf-8",
                YT_CSP,
            ),
            None => (
                404,
                b"404".as_slice().into(),
                "text/plain; charset=utf-8",
                YT_CSP,
            ),
        },
        None => match asset(uri) {
            Some((body, mime)) if path_of(uri, "nook://app/") == Some("player.html") => {
                (200, body.into(), mime, PLAYER_CSP)
            }
            Some((body, mime)) if path_of(uri, "nook://app/") == Some("anim.html") => {
                (200, body.into(), mime, ANIM_CSP)
            }
            Some((body, mime)) => (200, body.into(), mime, CSP),
            None => (
                404,
                b"404".as_slice().into(),
                "text/plain; charset=utf-8",
                CSP,
            ),
        },
    };
    eprintln!(
        "nook: {} → {status}",
        uri.chars().take(200).collect::<String>()
    );
    let mut r = wry::http::Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Content-Security-Policy", csp)
        .header("X-Content-Type-Options", "nosniff");
    for (k, v) in extra {
        r = r.header(k, v);
    }
    r.body(body).expect("固定的 header 一定合法")
}

/// 照 [`reader::book_reply`] 讀檔：狀態、內容、Content-Type、Content-Range；沒有這本或檔讀不了是 None（404）
#[cfg(any(target_os = "macos", windows))]
fn read_book(r: reader::BookReply) -> Option<(u16, Vec<u8>, &'static str, Option<String>)> {
    use std::io::{Read, Seek, SeekFrom};
    match r {
        reader::BookReply::NotFound => None,
        reader::BookReply::Whole { path, kind, .. } => {
            Some((200, std::fs::read(path).ok()?, kind.mime(), None))
        }
        reader::BookReply::Slice {
            path,
            kind,
            start,
            end,
            len,
        } => {
            let mut f = std::fs::File::open(path).ok()?;
            f.seek(SeekFrom::Start(start)).ok()?;
            let mut bytes = vec![0; (end - start + 1) as usize];
            f.read_exact(&mut bytes).ok()?;
            Some((
                206,
                bytes,
                kind.mime(),
                Some(format!("bytes {start}-{end}/{len}")),
            ))
        }
        reader::BookReply::Unsatisfiable { len } => Some((
            416,
            Vec::new(),
            "text/plain; charset=utf-8",
            Some(format!("bytes */{len}")),
        )),
    }
}

/// 只收 reader.html 送的。reader.html 的 CSP 有 frame-ancestors 'none'，不能被放進子框架，
/// 所以網址是它就一定是主框架；書頁（about:srcdoc、blob:）送的都丟掉。
fn from_reader(from: &str) -> bool {
    path_of(from, PAGE) == Some("reader.html")
}

/// 播放器頁（一樣是主框架才會是這個網址：它沒有子框架，CSP 也有 frame-ancestors 'none'）
fn from_player(from: &str) -> bool {
    path_of(from, PAGE) == Some("player.html")
}

/// 影片頁的網址：Mac 只准 base URL 本身（不帶 `?`、`#`、路徑），Windows 是 yt.html
fn is_video_page(url: &str) -> bool {
    if cfg!(target_os = "macos") {
        url == VIDEO_PAGE.0
    } else {
        path_of(url, PAGE) == Some("yt.html")
    }
}

/// 影片頁送的（它是主框架；YouTube 子框架送的網址是 nocookie，丟掉）
fn from_video(from: &str) -> bool {
    is_video_page(from)
}

#[cfg(any(target_os = "macos", windows))]
fn on_message(kind: Kind, from: &str, body: &str) {
    // 影片頁的訊息只在影片頁收（資安審查意見 ②），別的頁送 yt-* 也不認
    if kind == Kind::Video {
        match trend::parse_yt_msg(body).filter(|_| from_video(from)) {
            Some(m) => {
                eprintln!("nook: 影片頁 {m:?}");
                let _ = video_chan().0.try_send(VideoMsg::Page(m));
            }
            None => eprintln!(
                "nook: 丟掉影片頁不認得的訊息（{}，{} byte）",
                from.chars().take(80).collect::<String>(),
                body.len()
            ),
        }
        return;
    }
    // 動畫頁也一樣：只收那一頁的 anim.html 送的
    if kind == Kind::Anim {
        match media::parse_player_msg(body).filter(|_| path_of(from, PAGE) == Some("anim.html")) {
            Some(m) => {
                let _ = anim_chan().0.try_send(m);
            }
            None => eprintln!("nook: 丟掉動畫頁不認得的訊息（{} byte）", body.len()),
        }
        return;
    }
    if from_player(from) {
        match media::parse_player_msg(body) {
            Some(m) => {
                let _ = player_chan().0.try_send(m);
            }
            None => eprintln!("nook: 丟掉播放器不認得的訊息（{} byte）", body.len()),
        }
        return;
    }
    if !from_reader(from) {
        eprintln!(
            "nook: 丟掉不是 {PAGE}reader.html 來的訊息（{}）",
            from.chars().take(80).collect::<String>()
        );
        return;
    }
    let Some(msg) = reader::parse_msg(body) else {
        eprintln!("nook: 丟掉不認得的訊息（{} byte）", body.len());
        return;
    };
    match &msg {
        Msg::Ready => eprintln!("nook: 閱讀器頁面 ready"),
        // 原文不印，只印長度
        Msg::Progress(at, pct, _) => eprintln!("nook: 讀到 {at:?}（{pct:?}%）"),
        Msg::Selection { text, at } => {
            eprintln!("nook: 選了 {} 字（{at:?}）", text.chars().count())
        }
        Msg::Explain { text } => eprintln!("nook: 請 Natasha 講解 {} 字", text.chars().count()),
        Msg::Highlight {
            color, note, at, ..
        } => eprintln!(
            "nook: 劃線 {color:?}，筆記 {} 字（{at:?}）",
            note.chars().count()
        ),
        Msg::Wiki { slug } => eprintln!("nook: 要開 Wiki 頁 {} 字", slug.chars().count()),
        Msg::Bookmark { at, .. } => eprintln!("nook: 加書籤（{at:?}）"),
        Msg::Unbookmark { at } => eprintln!("nook: 拿掉書籤（{at:?}）"),
        Msg::EditNote { id, change } => match change {
            NoteChange::Delete => eprintln!("nook: 刪劃線 {id}"),
            NoteChange::Edit(e) => eprintln!(
                "nook: 改劃線 {id}：顏色 {:?}，筆記 {:?} 字",
                e.color,
                e.note.as_ref().map(|n| n.chars().count())
            ),
        },
        Msg::Fullscreen { leave } => eprintln!("nook: 全螢幕（只離開 {leave}）"),
        Msg::Export => eprintln!("nook: 匯出筆記"),
        Msg::Typing(on) => eprintln!("nook: 筆記打到一半 {on}"),
    }
    let _ = chan().0.try_send(msg);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 換頁用的網址要過得了自己的導覽檢查（Windows 的 PAGE 是 https://nook.localhost/，少換這步每本書都空白）
    #[test]
    fn loaded_pages_pass_the_nav_check() {
        let win = "https://nook.localhost/";
        assert_eq!(
            page_url("nook://app/reader.html?book=1", win),
            "https://nook.localhost/reader.html?book=1"
        );
        assert_eq!(page_url("nook://app.evil/x", win), "nook://app.evil/x");
        for url in [
            format!("{START}?book=3403&kind=pdf&quote=a%20b"),
            format!("{REPORT}2026-12-22"),
        ] {
            assert!(
                nav_allowed(&page_url(&url, PAGE), true, Kind::Reader),
                "{url}"
            );
        }
        for bad in [
            "https://example.com/reader.html",
            "https://nook.app/reader.html",
            "https://evil.localhost/reader.html",
            "https://nook.localhost.evil.com/reader.html",
            "http://nook.localhost/reader.html",
            "https://nook.localhost:8443/reader.html",
            "nook://app.evil/reader.html",
            "nook://app/book/3403",
            "file:///etc/passwd",
        ] {
            assert!(
                !nav_allowed(&page_url(bad, PAGE), true, Kind::Reader),
                "{bad}"
            );
        }
    }

    /// Windows 的協定 handler 收到 `nook://localhost/…`；別的主機（含舊的 app）不給檔
    #[test]
    fn asked_only_from_this_host() {
        let win = "nook://localhost/";
        assert_eq!(
            asked("nook://localhost/book/3403?x=1", win).as_deref(),
            Some("nook://app/book/3403?x=1")
        );
        for bad in [
            "nook://app/reader.html",
            "nook://localhost.evil/reader.html",
            "nook://localhost:1/reader.html",
            "https://nook.localhost/reader.html",
        ] {
            assert!(asked(bad, win).is_none(), "{bad}");
        }
    }

    /// Windows 的頁面來源不能是真的網域：WebView2 會先查、先連（#921）
    #[test]
    fn windows_page_never_leaves_this_machine() {
        let me = include_str!("mod.rs");
        let real = concat!("= \"https://nook", ".app");
        assert!(!me.contains(real));
        assert!(me.contains("const PAGE: &str = \"https://nook.localhost/\";"));
        for url in [START, PLAYER, VIDEO] {
            assert!(!page_url(url, "https://nook.localhost/").contains("nook://"));
        }
    }

    #[test]
    fn serves_only_files_under_app() {
        assert!(asset("nook://app/reader.html").is_some_and(|(_, m)| m.starts_with("text/html")));
        assert!(asset("nook://app/reader.js?v=1")
            .is_some_and(|(_, m)| m.starts_with("text/javascript")));
        for f in ["pdf.mjs", "pdf.worker.mjs", "epub.js", "jszip.js"] {
            assert!(
                asset(&format!("nook://app/{f}"))
                    .is_some_and(|(_, m)| m.starts_with("text/javascript")),
                "{f}"
            );
        }
        for bad in [
            "nook://app/",
            "nook://app/nope.png",
            "nook://app/../Cargo.toml",
            "nook://app/%2e%2e/Cargo.toml",
            "nook://app/..%2fCargo.toml",
            "nook://app//reader.html",
            "nook://app/./reader.html",
            "nook://app/..\\Cargo.toml",
            "nook://app/vendor/pdf.min.mjs",
            "nook://app/VENDOR.md",
            "nook://other/reader.html",
            "nook://app.evil/reader.html",
            "https://nook.localhost/reader.html",
            "",
            "file:///etc/passwd",
        ] {
            assert!(asset(bad).is_none(), "{bad} 應該 404");
        }
    }

    #[test]
    fn test_page_only_in_debug() {
        assert_eq!(
            asset("nook://app/test-csp.html").is_some(),
            cfg!(debug_assertions)
        );
    }

    #[test]
    fn csp_matches_reader_meta() {
        for page in [START, "nook://app/test-csp.html"] {
            let Some((body, _)) = asset(page) else {
                continue;
            };
            let html = std::str::from_utf8(body).unwrap();
            assert!(
                html.contains(&format!("content=\"{CSP}\"")),
                "{page} 的 meta 跟 CSP 不一樣"
            );
        }
        assert!(
            !CSP.contains("unsafe-eval") && !CSP.contains("wasm"),
            "CSP 不准放寬 eval／wasm"
        );
        // 書的 CSS 改成主頁注入 inline <style>，圖用 data:（reader.js 的 replacements:"base64"），用不到 blob:
        assert!(!CSP.contains("blob:"), "CSP 不加 blob:");
    }

    #[test]
    fn reader_has_no_inline_script() {
        let html = std::str::from_utf8(asset(START).unwrap().0).unwrap();
        // 每個 <script 都要有 src
        for tag in html.split("<script").skip(1) {
            assert!(
                tag.split('>').next().unwrap().contains("src="),
                "reader.html 有 inline script"
            );
        }
    }

    #[test]
    fn navigation_stays_in_app_and_off_books() {
        const R: Kind = Kind::Reader;
        const P: Kind = Kind::Player;
        // 播放器只准 player.html；閱讀器不准開 player.html，播放器也不准開閱讀器、報告、書頁 srcdoc
        let player = format!("{PAGE}player.html");
        assert!(nav_allowed(&player, true, P));
        assert!(!nav_allowed(&player, false, P));
        assert!(!nav_allowed(&player, true, R));
        for no in [
            format!("{PAGE}reader.html"),
            format!("{PAGE}report/a.html"),
            SRCDOC.into(),
        ] {
            assert!(
                !nav_allowed(&no, true, P) && !nav_allowed(&no, false, P),
                "{no}"
            );
        }
        for ok in [
            format!("{PAGE}reader.html"),
            format!("{PAGE}reader.html?book=1&kind=pdf"),
        ] {
            assert!(nav_allowed(&ok, true, R), "{ok}");
            assert!(!nav_allowed(&ok, false, R), "{ok} 不准進子框架");
        }
        assert_eq!(
            nav_allowed(&format!("{PAGE}test-csp.html"), true, R),
            cfg!(debug_assertions)
        );
        // 熱門報告：只認合法的名字
        for ok in [
            format!("{PAGE}report/2026-12-15-0300-a.html"),
            format!("{PAGE}report/a_b-c.html?x=1#y"),
        ] {
            assert!(nav_allowed(&ok, true, R), "{ok}");
            assert!(!nav_allowed(&ok, false, R), "{ok} 不准進子框架");
        }
        // 書頁 srcdoc 只准子框架
        assert!(nav_allowed("about:srcdoc", false, R));
        assert!(!nav_allowed("about:srcdoc", true, R));
        for bad in [
            format!("{PAGE}book/1"),
            format!("{PAGE}BOOK/1"),
            format!("{PAGE}book"),
            format!("{PAGE}reader.js"),
            format!("{PAGE}c2.xhtml"),
            format!("{PAGE}OEBPS/c2.xhtml"),
            "about:srcdoc#x".into(),
            "https://example.com/".into(),
            "javascript:alert(1)".into(),
            "nook://other/reader.html".into(),
            "blob:nook://app/123".into(),
            "about:blank".into(),
            "data:text/html,x".into(),
            format!("{PAGE}report/"),
            format!("{PAGE}report"),
            format!("{PAGE}report/../reader.js"),
            format!("{PAGE}report/..%2freader.js"),
            format!("{PAGE}report/%2e%2e"),
            format!("{PAGE}report/.hidden"),
            format!("{PAGE}report/a/b"),
            format!("{PAGE}report/a\\b"),
            format!("{PAGE}REPORT/a.html"),
            "nook://other/report/a.html".into(),
        ] {
            for kind in [R, P] {
                assert!(
                    !nav_allowed(&bad, true, kind) && !nav_allowed(&bad, false, kind),
                    "{bad} 應該擋"
                );
            }
        }
    }

    #[test]
    fn only_clicked_https_links_in_the_open_report_leave() {
        let here = format!("{PAGE}report/link.html");
        let to = "https://example.com/a";
        let open = Some("link.html");
        assert!(report_link(open, &here, to, Kind::Reader));
        for (from, url, kind) in [
            (here.as_str(), "http://example.com/", Kind::Reader),
            (&here, "javascript:alert(1)", Kind::Reader),
            (&here, "file:///etc/passwd", Kind::Reader),
            (&here, "https://nook.localhost/reader.html", Kind::Player),
            (&here, to, Kind::Video),
            (&format!("{PAGE}report/other.html"), to, Kind::Reader),
            (&format!("{PAGE}reader.html"), to, Kind::Reader),
            ("", to, Kind::Reader),
        ] {
            assert!(!report_link(open, from, url, kind), "{from} → {url}");
        }
        assert!(!report_link(None, &here, to, Kind::Reader));
        assert!(!report_link(None, "", to, Kind::Reader));
    }

    #[test]
    fn anim_page_navigation() {
        const A: Kind = Kind::Anim;
        let page = page_url(ANIM, PAGE);
        assert!(nav_allowed(&page, true, A) && !nav_allowed(&page, false, A));
        for bad in [
            format!("{PAGE}reader.html"),
            format!("{PAGE}player.html"),
            format!("{PAGE}book/1"),
            format!("{page}/x"),
            VIDEO_PAGE.0.into(),
            "https://example.com/a.mp4".into(),
            "about:blank".into(),
            SRCDOC.into(),
            "data:text/html,x".into(),
        ] {
            assert!(
                !nav_allowed(&bad, true, A) && !nav_allowed(&bad, false, A),
                "{bad} 應該擋"
            );
        }
        // 別的頁不能開動畫頁
        for kind in [Kind::Reader, Kind::Player, Kind::Video] {
            assert!(!nav_allowed(&page, true, kind) && !nav_allowed(&page, false, kind));
        }
    }

    #[test]
    fn video_page_navigation() {
        const V: Kind = Kind::Video;
        let yt = VIDEO_PAGE.0;
        let embed = "https://www.youtube-nocookie.com/embed/abc_DEF-123?enablejsapi=1&start=0";
        // 影片頁只准自己的網址（Mac 是 https 的 base URL，其他是 yt.html），子框架只准 nocookie 的 embed
        assert!(nav_allowed(yt, true, V));
        assert!(!nav_allowed(yt, false, V));
        assert!(nav_allowed(embed, false, V));
        assert!(!nav_allowed(embed, true, V));
        // YouTube 頁面裡的空白框架：只在影片頁、只當子框架放行
        for blank in ["about:blank", SRCDOC] {
            assert!(nav_allowed(blank, false, V), "{blank}");
            assert!(!nav_allowed(blank, true, V), "{blank}");
            assert!(
                !nav_allowed(blank, true, Kind::Player) && !nav_allowed(blank, false, Kind::Player)
            );
        }
        assert!(!nav_allowed("about:blank", false, Kind::Reader));
        // 閱讀器、播放器不能開影片頁，也不能放 YouTube 子框架
        for kind in [Kind::Reader, Kind::Player] {
            for page in [yt, VIDEO, "https://org.quarktech.nook/"] {
                assert!(!nav_allowed(page, true, kind) && !nav_allowed(page, false, kind));
            }
            assert!(!nav_allowed(embed, true, kind) && !nav_allowed(embed, false, kind));
        }
        // 影片頁不能開別頁；App 的 https 來源底下其他網址也不准（它不是真的網站）
        for bad in [
            format!("{PAGE}reader.html"),
            format!("{PAGE}player.html"),
            format!("{PAGE}report/a.html"),
            format!("{PAGE}book/1"),
            format!("{PAGE}yt.js"),
            format!("{PAGE}YT.html"),
            format!("{yt}x"),
            format!("{yt}/x"),
            "https://org.quarktech.nook/x".into(),
            "https://org.quarktech.nook/yt.html".into(),
            "https://org.quarktech.nook.evil.com/".into(),
            "http://org.quarktech.nook/".into(),
            "https://www.youtube.com/watch?v=abc_DEF-123".into(),
            "https://www.youtube.com/embed/abc_DEF-123".into(),
            "https://www.youtube-nocookie.com/".into(),
            "https://accounts.google.com/".into(),
            "about:blank#x".into(),
            "about:srcdoc#x".into(),
            "about:about".into(),
            "data:text/html,x".into(),
            "javascript:alert(1)".into(),
        ] {
            assert!(
                !nav_allowed(&bad, true, V) && !nav_allowed(&bad, false, V),
                "{bad} 應該擋"
            );
        }
        // Mac 只認 base URL 本身，不帶 ?、#
        #[cfg(target_os = "macos")]
        for bad in [
            "https://org.quarktech.nook/?x=1",
            "https://org.quarktech.nook/#x",
        ] {
            assert!(!nav_allowed(bad, true, V), "{bad}");
        }
        assert!(from_video(yt));
        for bad in [
            embed.to_string(),
            format!("{PAGE}reader.html"),
            format!("{yt}/x"),
            "https://org.quarktech.nook/x".into(),
            "https://example.com/yt.html".into(),
        ] {
            assert!(!from_video(&bad), "{bad}");
        }
    }

    /// 影片頁的 HTML 和 `nook://app/yt.html` 的回應（VIDEO_AT 是全域的，放同一個測試，不跟別的測試搶）
    #[test]
    fn video_page_html() {
        set_video(Some(("abc_DEF-123".into(), 65, true)));
        let html = video_html().unwrap();
        let (_, origin, csp, scripts) = VIDEO_PAGE;
        assert!(html.contains(&format!(
            "src=\"https://www.youtube-nocookie.com/embed/abc_DEF-123?enablejsapi=1&amp;autoplay=1&amp;rel=0&amp;start=65&amp;playsinline=1&amp;origin={origin}\""
        )));
        assert!(html.contains("data-id=\"abc_DEF-123\""));
        assert!(html.contains(&format!("content=\"{csp}\"")));
        assert!(html.contains("referrerpolicy=\"strict-origin-when-cross-origin\""));
        assert!(!html.contains("{{"));
        // 不給 popups、top-navigation；沒有 inline script；Mac 頁面一個腳本都不放（注入）
        assert!(!html.contains("allow-popups") && !html.contains("allow-top-navigation"));
        for tag in html.split("<script").skip(1) {
            assert!(tag.split('>').next().unwrap().contains("src="));
        }
        assert_eq!(html.contains("<script"), !scripts.is_empty());
        for c in [YT_CSP, trend::YT_CSP_APP] {
            assert!(
                c.contains("frame-src https://www.youtube-nocookie.com;"),
                "{c}"
            );
            assert!(!c.contains('*') && !c.contains("unsafe"), "{c}");
        }
        assert!(YT_CSP.contains("frame-ancestors 'none'"));
        assert!(trend::YT_CSP_APP.contains("script-src 'none'"));
        #[cfg(any(target_os = "macos", windows))]
        {
            let r = respond(VIDEO, None, None);
            assert_eq!(r.status(), 200);
            assert_eq!(r.headers()["Content-Security-Policy"], YT_CSP);
            assert_eq!(r.body().as_ref(), html.as_bytes());
        }
        // id 不合格、沒有影片：沒有頁面（404）
        set_video(Some(("../x".into(), 0, true)));
        assert_eq!(video_html(), None);
        set_video(None);
        assert_eq!(video_html(), None);
        #[cfg(any(target_os = "macos", windows))]
        {
            let r = respond(VIDEO, None, None);
            assert_eq!(r.status(), 404);
            assert_eq!(r.headers()["Content-Security-Policy"], YT_CSP);
        }
        assert!(asset(VIDEO).is_none(), "樣板不直接給");
        assert!(asset("nook://app/yt.js").is_some());
    }

    #[test]
    fn messages_only_from_reader_page() {
        assert!(from_reader(&format!("{PAGE}reader.html")));
        assert!(from_reader(&format!(
            "{PAGE}reader.html?book=3&kind=epub#x"
        )));
        for bad in [
            format!("{PAGE}test-csp.html"),
            format!("{PAGE}reader.html/x"),
            format!("{PAGE}book/1"),
            "about:srcdoc".into(),
            format!("blob:{PAGE}abc"),
            "https://example.com/reader.html".into(),
        ] {
            assert!(!from_reader(&bad), "{bad}");
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    mod protocol {
        use super::super::*;
        use std::io::Write;

        fn cache(name: &str) -> (std::path::PathBuf, BookCache) {
            let d =
                std::env::temp_dir().join(format!("nook-web-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            let c = BookCache::open(&d).unwrap();
            let mut p = c.begin(12, cache::BookKind::Epub).unwrap();
            p.write_all(b"PK\x03\x04 book").unwrap();
            c.commit(p).unwrap();
            (d, c)
        }

        #[test]
        fn responses_carry_csp() {
            let ok = respond(START, None, None);
            assert_eq!(ok.status(), 200);
            assert_eq!(ok.headers()["Content-Security-Policy"], CSP);
            assert_eq!(ok.headers()["X-Content-Type-Options"], "nosniff");
            let missing = respond("nook://app/../Cargo.toml", None, None);
            assert_eq!(missing.status(), 404);
            assert_eq!(missing.headers()["Content-Security-Policy"], CSP);
        }

        #[test]
        fn report_served_from_memory_with_csp() {
            set_report(Some(("a.html".into(), "<p>報告</p>".into())));
            let r = respond("nook://app/report/a.html", None, None);
            assert_eq!(r.status(), 200);
            assert_eq!(r.body().as_ref(), "<p>報告</p>".as_bytes());
            assert_eq!(r.headers()["Content-Type"], "text/html; charset=utf-8");
            assert_eq!(r.headers()["Content-Security-Policy"], REPORT_CSP);
            assert_eq!(r.headers()["X-Content-Type-Options"], "nosniff");
            assert!(
                REPORT_CSP.starts_with("sandbox;") && !REPORT_CSP.contains("allow-scripts"),
                "報告不准跑腳本"
            );
            for bad in [
                "nook://app/report/b.html",
                "nook://app/report/",
                "nook://app/report/../a.html",
                "nook://app/report/a.html/x",
                "nook://app/report/.a.html",
                "nook://other/report/a.html",
            ] {
                let r = respond(bad, None, None);
                assert_eq!(r.status(), 404, "{bad} 應該 404");
            }
            assert_eq!(
                respond("nook://app/report/b.html", None, None).headers()
                    ["Content-Security-Policy"],
                REPORT_CSP
            );
            set_report(None);
            assert_eq!(
                respond("nook://app/report/a.html", None, None).status(),
                404
            );
        }

        #[test]
        fn book_served_from_cache_only() {
            let (d, c) = cache("book");
            let r = respond("nook://app/book/12", None, Some(&c));
            assert_eq!(r.status(), 200);
            assert_eq!(r.body().as_ref(), b"PK\x03\x04 book");
            assert_eq!(r.headers()["Content-Type"], "application/epub+zip");
            assert_eq!(r.headers()["X-Content-Type-Options"], "nosniff");
            assert_eq!(r.headers()["Content-Security-Policy"], BOOK_CSP);
            assert_eq!(
                respond("nook://app/book/12?x=1", None, Some(&c)).status(),
                200
            );
            for bad in [
                "nook://app/book/abc",
                "nook://app/book/../Cargo.toml",
                "nook://app/book/..%2f..%2fCargo.toml",
                "nook://app/book/99999",
                "nook://app/book/012",
                "nook://app/book/0",
                "nook://app/book/1000000000000",
                "nook://app/book/12/x",
                "nook://app/book/12.epub",
                "nook://app/book/",
                "nook://app/book",
                "nook://app/BOOK/12",
                "nook://other/book/12",
            ] {
                let r = respond(bad, None, Some(&c));
                assert_eq!(r.status(), 404, "{bad} 應該 404");
            }
            // 快取開不了：全部 404
            assert_eq!(respond("nook://app/book/12", None, None).status(), 404);
            std::fs::remove_dir_all(&d).unwrap();
        }

        #[test]
        fn book_ranges() {
            let (d, c) = cache("range");
            let get = |h| respond("nook://app/book/12", Some(h), Some(&c));
            // 檔案是 9 bytes：PK\x03\x04 book
            let r = get("bytes=4-7");
            assert_eq!(r.status(), 206);
            assert_eq!(r.body().as_ref(), b" boo");
            assert_eq!(r.headers()["Content-Range"], "bytes 4-7/9");
            assert_eq!(r.headers()["Accept-Ranges"], "bytes");
            assert_eq!(r.headers()["Content-Security-Policy"], BOOK_CSP);
            assert_eq!(get("bytes=5-").body().as_ref(), b"book");
            assert_eq!(get("bytes=-2").body().as_ref(), b"ok");
            assert_eq!(get("bytes=-99").body().as_ref(), b"PK\x03\x04 book");
            assert_eq!(get("bytes=7-100").headers()["Content-Range"], "bytes 7-8/9");
            for unsat in ["bytes=9-", "bytes=100-200", "bytes=-0"] {
                let r = get(unsat);
                assert_eq!(r.status(), 416, "{unsat}");
                assert_eq!(r.headers()["Content-Range"], "bytes */9");
            }
            // 認不得的當沒有 Range：整本 200
            for odd in [
                "bytes=0-1,3-4",
                "items=0-1",
                "bytes=5-2",
                "bytes=+1-2",
                "bytes=a-",
                "bytes=-",
                "bytes=99999999999999999999-",
            ] {
                let r = get(odd);
                assert_eq!((r.status().as_u16(), r.body().len()), (200, 9), "{odd}");
            }
            // 頁面的 Range 不影響一般檔案
            assert_eq!(respond(START, None, Some(&c)).status(), 200);
            std::fs::remove_dir_all(&d).unwrap();
        }
    }
}
