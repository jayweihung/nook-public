//! Nook 桌面版（Mac、Windows）。
//! 左側欄（書庫、影音、Wiki、熱門、Natasha）、中間內容、右邊 Natasha 欄。第 1 步：書庫和閱讀器；熱門清單和報告。
//! 測試時可以用 `NOOK_WINDOW=寬x高` 開固定大小的視窗，而且不搶焦點（截圖用）。

mod anim;
mod anna;
mod askpick;
mod bigfig;
mod catalog;
mod chart;
mod chip;
mod classroom;
mod course;
mod deep;
mod figs;
mod hand;
mod icons;
#[cfg(test)]
mod ime_blur;
mod ink;
mod last;
mod late;
mod lesson;
mod library;
mod links;
mod llm;
mod local_natasha;
mod local_say;
mod local_src;
mod local_wiki;
mod login;
mod media;
mod natasha;
mod palette;
#[cfg(test)]
mod pick;
mod picture;
mod podcast;
mod said;
mod settings;
mod shapes;
mod shelf;
mod spin;
mod split;
mod stage;
mod stats;
mod study;
mod swap;
mod teacher;
mod theme;
mod trend;
mod ui;
mod update;
mod upload;
mod voice;
mod web;
mod whatsnew;
mod wiki;
mod wiki_queue;
mod wiki_src;
mod words;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, IconName, Sizable, TitleBar};
use gpui_kit::{
    actions, canvas, div, prelude::*, rgb, size, App, Bounds, Context, Entity, ExternalPaths,
    FocusHandle, FontWeight, Image, KeyBinding, Menu, MenuItem, Pixels, SharedString, Size,
    Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowKind, WindowOptions,
};
use nook_core::api::{Annotation, ApiError, Book, Client, Got, Token};
use nook_core::cache::BookKind;
use nook_core::look::Look;
use nook_core::place::{self, Keep};
use nook_core::reader::{self, At, Msg, NoteChange};

use crate::natasha::Pane;

use theme::{px, tx, Tokens};
use trend::Hot;

actions!(
    nook,
    [
        Quit,
        ShowLibrary,
        ShowMedia,
        ShowWiki,
        ShowHot,
        ShowClassroom,
        ShowChip,
        ShowLlm,
        ShowSettings,
        ToggleNatasha,
        ZoomNatasha,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        OpenPalette
    ]
);

// KeyBinding 只收 &'static str，在編譯時就串好：Mac 用 ⌘、Windows 用 Ctrl
macro_rules! k {
    ($k:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $k)
        } else {
            concat!("ctrl-", $k)
        }
    };
}

const MOD: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl+"
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Section {
    Library,
    Media,
    Wiki,
    Hot,
    Classroom,
    Chip,
    Llm,
    Natasha,
    Settings,
}

impl Section {
    /// 側欄由上到下是前 7 個；設定另外放在側欄最下面。Natasha 不在側欄，是放大她時的那頁（[`Root::natasha_zoom`]）
    const ALL: [Section; 8] = [
        Section::Library,
        Section::Media,
        Section::Wiki,
        Section::Hot,
        Section::Classroom,
        Section::Chip,
        Section::Llm,
        Section::Natasha,
    ];

    fn title(self) -> &'static str {
        match self {
            Section::Library => "館藏",
            Section::Media => "影音",
            Section::Wiki => "Wiki",
            Section::Hot => "熱門",
            Section::Classroom => "教室",
            Section::Chip => "晶片",
            Section::Llm => "LLM",
            Section::Natasha => "Natasha",
            Section::Settings => "設定",
        }
    }

    fn icon(self) -> Lucide {
        match self {
            Section::Library => Lucide::LibraryBig,
            Section::Media => Lucide::Headphones,
            Section::Wiki => Lucide::BookOpenText,
            Section::Hot => Lucide::Flame,
            Section::Classroom => Lucide::GraduationCap,
            Section::Chip => Lucide::Cpu,
            Section::Llm => Lucide::BrainCircuit,
            Section::Natasha => Lucide::MessageCircle,
            Section::Settings => Lucide::Settings,
        }
    }
}

/// 依視窗寬度的三種版面
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Layout {
    /// ≥1200：三欄
    Wide,
    /// 800–1200：側欄只剩圖示，右欄浮在右邊
    Mid,
    /// <800：側欄收成抽屜
    Narrow,
}

/// 視窗至少這麼寬，Natasha 右欄才並排；再窄就浮在內容上面（可收起）
const DOCK_MIN_W: f32 = 1000.;

fn layout(w: f32) -> Layout {
    if w >= 1200. {
        Layout::Wide
    } else if w >= 800. {
        Layout::Mid
    } else {
        Layout::Narrow
    }
}

/// 書架的狀態
enum Shelf {
    /// 還沒登入；Some 是要顯示的一行（登入中、失敗原因、過期）
    NoLogin(Option<SharedString>),
    Loading,
    Ready(Vec<Book>),
    Failed(String),
}

/// 開書時要閱讀器找的地方：原句、EPUB 的章（書裡的檔）
#[derive(Clone, Default)]
pub(crate) struct Seek {
    pub quote: Option<String>,
    pub href: Option<String>,
}

/// 正在讀的那本
struct Reading {
    id: u64,
    kind: BookKind,
    /// 頁邊標記拿過的頁（PDF 一頁一頁拿；EPUB 一次拿全本，記 0）
    linked: HashSet<u32>,
    title: SharedString,
    /// 下載中、打開失敗這類的一行字；None 就是開好了
    status: Option<SharedString>,
    stalled: bool,
    /// status 是閱讀器當掉：給「再試一次」
    gone: bool,
    /// 沒下載到（書還在）：給「再試一次」，照原本要開的地方再開
    failed: Option<(Option<At>, Seek)>,
    /// 書開著時要提醒的一行（劃線沒存到）；跟 status 分開，status 有值時整個頁面會藏起來
    notice: Option<SharedString>,
    notes: Vec<nook_core::api::Annotation>,
    marks: Vec<nook_core::api::Bookmark>,
    /// 按了全螢幕（F）：側欄、Natasha 欄收起來，留邊變小。實際是不是全螢幕看視窗（綠燈也會切）
    full: bool,
    /// 還沒送出的位置（停 1.5 秒才送，翻很快時只送最後一頁）
    unsent: Option<(At, Option<u8>)>,
    /// 頁面回報的位置怎麼存
    keep: Keep,
    /// 開書時劃線或書籤沒拿到的那句；匯出會少，先不給匯出
    missing: Option<SharedString>,
    /// 讀到哪（給 Natasha 的 context）
    at: Option<At>,
    /// 每換一次位置加一，計時到了還是同一號才送
    seq: u64,
    /// 筆記框（在網頁裡）有打了還沒存的字
    noting: bool,
    /// 有劃線沒存到：只畫在頁面上，關掉就不見
    unsaved: bool,
}

impl Reading {
    /// 這台沒有的書還在下載
    fn fetching(&self) -> bool {
        self.status.as_deref().is_some_and(loading)
    }
}

/// 打開中、下載到哪的那一行；不是打不開的原因
fn loading(status: &str) -> bool {
    status == OPENING || status.starts_with("下載中")
}

/// 跨書「我的劃線」：新的在前，一次拿一頁
struct Mine {
    items: Vec<Annotation>,
    /// 載入中、失敗這類的一行字
    status: Option<SharedString>,
    /// 上一頁拿滿了，可能還有
    more: bool,
    /// 清單多寬（量到才知道一行放幾個字）
    width: std::rc::Rc<std::cell::Cell<f32>>,
    /// 搜尋框（第一次畫頁首才建）和選的顏色
    query: Option<(Entity<InputState>, Subscription)>,
    color: Option<u32>,
}

impl Mine {
    /// 有打字或選了顏色
    fn finding(&self, cx: &App) -> bool {
        self.color.is_some() || !self.words(cx).trim().is_empty()
    }

    fn words(&self, cx: &App) -> SharedString {
        (self.query.as_ref()).map_or_else(Default::default, |(q, _)| q.read(cx).value())
    }

    /// 照搜尋和顏色留下來的。在找的時候同一本的收在一起（篩過之後時間順序多半一則一本，標題會比字多）
    fn picked(&self, cx: &App) -> Vec<&Annotation> {
        let q = self.words(cx);
        let mut out: Vec<&Annotation> = (self.items.iter())
            .filter(|a| self.color.is_none_or(|c| c == reader::color_rgb(&a.color)))
            .filter(|a| {
                let note = a.note.as_deref().unwrap_or_default();
                reader::note_hit(&[&a.selected_text, note, mine_title(a)], &q)
            })
            .collect();
        if self.finding(cx) {
            let mut nth = HashMap::new();
            for a in &out {
                let n = nth.len();
                nth.entry((a.document_id, mine_title(a))).or_insert(n);
            }
            out.sort_by_key(|a| nth[&(a.document_id, mine_title(a))]);
        }
        out
    }
}

/// 剛點開一本書；很快就會換掉，只寫在標題旁邊
const OPENING: &str = "打開中…";
const MINE_PAGE: u32 = 50;
const MINE_LOADING: &str = "載入中…";
const MINE_EMPTY: &str = "還沒有劃線";

/// 劃線在哪本書
fn mine_title(a: &Annotation) -> &str {
    a.document_title.as_deref().unwrap_or("（沒有書名）")
}

/// 本地時區（分鐘），給 nook-core 的 trend 排時間
fn tz_min() -> i32 {
    chrono::Local::now().offset().local_minus_utc() / 60
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

struct Root {
    section: Section,
    /// 各頁等多久了、第幾次拿
    waits: late::Waits,
    old: late::Old,
    /// 從別的區（教室、Natasha、搜尋）開的書：關書回那一區（同手機版）
    book_from: Option<Section>,
    /// 書庫切到「我的劃線」；None 是書架
    mine: Option<Mine>,
    wiki: wiki::Wiki,
    natasha: natasha::Natasha,
    /// 手寫板（ink.rs）
    ink: ink::Inks,
    /// 等回答、邊寫邊出字的計時在跑（[`Root::typing_tick`]）
    typing: bool,
    /// 要念、正在念的時候接著哪副耳機
    ears: Option<voice::Ears>,
    api: Option<Arc<Client>>,
    shelf: Shelf,
    shelf_ui: shelf::ShelfUi,
    /// 書庫的「圖書館」分頁
    catalog: catalog::Catalog,
    /// 影音頁齒輪開的播客來源設定；None 是沒開
    podcasts: Option<podcast::Podcasts>,
    anna: Option<anna::Anna>,
    /// 上傳到一半的書（關掉小窗也還在傳）
    upload: Option<upload::UpBox>,
    /// 回答裡拖著轉的那個零件
    fig_spin: Option<spin::Spin>,
    /// 書庫、影音標題列的「整理名單」；None 是沒開
    wiki_queue: Option<wiki_queue::WikiQueue>,
    /// ⌘K 快速跳到；開著才有
    palette: Option<palette::Palette>,
    /// 「這版改了什麼」浮層要列的版本（#758）；空的就沒開
    whats_new: Vec<nook_core::changes::Version>,
    change_history: whatsnew::History,
    /// 這次開 App 開過的書、Wiki 頁、影音（⌘K 沒打字時列在最上面）
    recent: Vec<palette::Pick>,
    hot: Option<Hot>,
    covers: HashMap<i64, Arc<Image>>,
    reading: Option<Reading>,
    /// 瀏覽器登入中（不重開第二個）
    signing_in: bool,
    /// 在等他按同意的那頁網址：瀏覽器那頁關掉了，再按一次登入就重開同一頁
    sign_page: Option<String>,
    _inbox: Task<()>,
    natasha_open: bool,
    /// 這次開著 App 按過「結束」：打字、打開她那欄不再自己開始聽，要他按了才聽（Natasha 和老師同一個；登出就清掉）
    chat_ended: bool,
    /// 放大 Natasha（section 是 Natasha）之前在看哪一頁：她看的、側欄亮的、縮回去的都是這頁
    natasha_from: Section,
    drawer_open: bool,
    /// 中間內容區多寬（扣掉側欄、右欄、左右留白；每次畫時算）
    main_w: f32,
    /// 全圖的「今天再考」展開看全部（LLM、晶片同一個）
    all_due: bool,
    /// 視窗多寬（每次畫時記；分隔線照它夾欄寬）
    view_w: f32,
    /// 視窗多高（上下排的分隔線照它夾）
    view_h: f32,
    /// 選好一段字，旁邊那顆小鈕
    ask_pick: Option<askpick::AskPick>,
    /// 在能問的字上按下滑鼠的地方
    ask_down: Option<askpick::AskPick>,
    /// 單字庫：小卡、清單、複習
    words: words::Ui,
    /// 正在拖的分隔線
    split: Option<split::Drag>,
    /// 關掉再開要回到的地方（last.rs）、檔裡現在那份
    last: last::Last,
    last_saved: last::Last,
    /// 開 App 接回來的那本
    last_book: Option<u64>,
    /// 正在離開 App
    quitting: bool,
    focus: FocusHandle,
    _appearance: Subscription,
    /// 回到前景時再讀一次待核准的連結
    _active: Subscription,
    /// 晶片頁的 Tab 換分頁：在按鍵綁定之前攔（一般的 key_down 輪不到 Tab）
    _tab: Subscription,
    /// 直接關 App：還沒存的位置先寫在這台
    _quit: Subscription,
    /// 視窗搬了、改大小；視窗關掉：記下來
    _bounds: Subscription,
    _closed: Subscription,
    /// 點圖放大（bigfig.rs）開關時重畫
    _big_fig: Subscription,
    links: links::Links,
    wiki_src: wiki_src::WikiSrc,
    local: local_wiki::Local,
    /// 書庫那塊的閱讀器頁面（原生 webview，蓋在 gpui 畫的東西上面）
    web: web::Slot,
    /// 閱讀器頁還沒建好時要開的網址；建好就開
    page_wait: Option<String>,
    /// 閱讀器頁建不起來
    page_dead: Option<&'static str>,
    /// 最近整個網頁框死掉的時間（30 秒內的）
    page_deaths: Vec<Instant>,
    media: media::Media,
    settings: settings::Settings,
    classroom: classroom::Classroom,
    chip: chip::Chip,
    llm: llm::Llm,
    _player_inbox: Task<()>,
    _video_inbox: Task<()>,
    _anim_inbox: Task<()>,
    _link_inbox: Task<()>,
    _gone_inbox: Task<()>,
    _opened_inbox: Task<()>,
    _pressed_inbox: Task<()>,
    /// 上一次畫的時候焦點在哪（[`Root::keys_follow`]）
    keys_at: Option<gpui_kit::FocusHandle>,
    /// 熱門每分鐘看一次要不要重拿（側欄的數字、報告寫好的提示）
    _hot_tick: Task<()>,
}

impl Root {
    /// 外觀換過了：開著的閱讀器換色、量過高度的逐字稿重量、整個重畫
    fn looked(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.web.borrow().as_ref() {
            page.eval(&theme::reader_js());
        }
        self.media_remeasure();
        self.shelf_remeasure();
        cx.notify();
    }

    /// 改外觀設定（設定頁、⌘＋／⌘－／⌘0）
    pub(crate) fn set_look(
        &mut self,
        edit: impl FnOnce(&mut Look),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        theme::change(edit, window, cx);
        self.natasha_settings();
        self.looked(cx);
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // 元件（標題列、按鈕、提示）也跟著外觀設定；選「跟系統」時系統換深淺色再套一次
        theme::apply(window, cx);
        let _appearance = cx.observe_window_appearance(window, |r: &mut Self, window, cx| {
            theme::apply(window, cx);
            r.looked(cx);
        });
        let me = cx.weak_entity();
        let _tab = cx.intercept_keystrokes(move |ev, window, cx| {
            let hit = me
                .update(cx, |r, cx| {
                    r.palette_tab_key(&ev.keystroke, cx)
                        || r.chip_tab_key(&ev.keystroke, window, cx)
                })
                .unwrap_or(false);
            if hit {
                cx.stop_propagation();
            }
        });
        let _active = cx.observe_window_activation(window, |r: &mut Self, window, cx| {
            if window.is_window_active() {
                r.links_check(cx);
            }
        });
        // 只寫這台的檔，不等網路；下次開 App 再送（影音教材的位置平常每 5 秒就送，不在這裡補）
        let _quit = cx.on_app_quit(|r: &mut Self, cx| {
            r.keep_place();
            r.video_keep();
            r.last_save();
            r.quitting = true;
            r.close_video(cx);
            async {}
        });
        let _bounds = cx.observe_window_bounds(window, |r: &mut Self, window, cx| {
            r.last_window(window, cx);
        });
        // Mac 關視窗 App 還在，點 Dock 再開也要回到原處
        let _closed = cx.on_release(|r: &mut Self, _| {
            // 離開 App 時上面記過了，影片也關了，再記會變成沒開影片
            if !r.quitting {
                r.video_keep();
                r.last_save();
            }
        });
        let web = web::Slot::default();
        web::open(&web, web::Kind::Reader, window, cx);
        // 頁面送來的訊息（已照白名單檢查過）
        let inbox = web::inbox();
        let _inbox = cx.spawn_in(window, async move |this, cx| {
            while let Ok(m) = inbox.recv().await {
                if this
                    .update_in(cx, |r, window, cx| r.on_page(m, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        // 影音播放器頁的回報
        let player = web::player_inbox();
        let _player_inbox = cx.spawn(async move |this, cx| {
            while let Ok(m) = player.recv().await {
                if this.update(cx, |r, cx| r.on_player(m, cx)).is_err() {
                    break;
                }
            }
        });
        // 上課頁老師的動畫
        let anim = web::anim_inbox();
        let _anim_inbox = cx.spawn(async move |this, cx| {
            while let Ok(m) = anim.recv().await {
                if this.update(cx, |r, cx| r.on_anim(m, cx)).is_err() {
                    break;
                }
            }
        });
        // 熱門影片頁的回報
        let video = web::video_inbox();
        let _video_inbox = cx.spawn_in(window, async move |this, cx| {
            while let Ok(m) = video.recv().await {
                if this
                    .update_in(cx, |r, window, cx| r.on_video(m, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        // 報告裡按了的連結：用系統瀏覽器開（報告關掉了就不開）
        let links = web::link_inbox();
        let _link_inbox = cx.spawn(async move |this, cx| {
            while let Ok(url) = links.recv().await {
                let opened = this.update(cx, |r: &mut Self, cx| {
                    if r.hot.as_ref().is_some_and(|h| h.report.is_some()) {
                        cx.open_url(&url);
                    }
                });
                if opened.is_err() {
                    break;
                }
            }
        });
        // 網頁程序死了：書、報告說一聲，播放器自己接回去
        let gone = web::gone_inbox();
        let _gone_inbox = cx.spawn_in(window, async move |this, cx| {
            while let Ok((kind, whole)) = gone.recv().await {
                let done = this.update_in(cx, |r, window, cx| {
                    if whole {
                        r.page_rebuild(kind, window, cx);
                    }
                    r.page_gone(kind, cx);
                });
                if done.is_err() {
                    break;
                }
            }
        });
        let opened = web::opened_inbox();
        let _opened_inbox = cx.spawn(async move |this, cx| {
            while let Ok((kind, ok)) = opened.recv().await {
                if this
                    .update(cx, |r, cx| r.page_opened(kind, ok, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        // 按進網頁：輸入框的焦點放掉，不然框還亮著、打的字卻進了網頁
        let pressed = web::pressed_inbox();
        let _pressed_inbox = cx.spawn_in(window, async move |this, cx| {
            while pressed.recv().await.is_ok() {
                if this
                    .update_in(cx, |r, window, cx| window.focus(&r.focus, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let _hot_tick = cx.spawn(async move |this, cx| loop {
            let on = this.update(cx, |r, cx| {
                r.hot_tick(cx);
                r.update_tick(cx);
            });
            if on.is_err() {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_secs(60))
                .await;
            // 平常關掉時才記；當掉、被強制結束的靠這個。剛開的第一分鐘不記（見 last_restore）
            let _ = this.update(cx, |r, _| {
                r.video_keep();
                r.last_save();
            });
        });
        let api = login::saved().and_then(library::client);
        let whats_new = whatsnew::on_start(api.is_some());
        let mut root = Root {
            api,
            whats_new,
            change_history: Default::default(),
            shelf: Shelf::NoLogin(None),
            shelf_ui: shelf::ShelfUi::default(),
            catalog: catalog::Catalog::default(),
            podcasts: None,
            anna: None,
            upload: None,
            fig_spin: None,
            wiki_queue: None,
            palette: None,
            recent: Vec::new(),
            hot: None,
            covers: HashMap::new(),
            reading: None,
            mine: None,
            wiki: wiki::Wiki::default(),
            waits: Default::default(),
            old: Default::default(),
            natasha: natasha::Natasha::default(),
            ink: ink::Inks::default(),
            typing: false,
            ears: None,
            signing_in: false,
            sign_page: None,
            _inbox,
            web,
            page_wait: None,
            page_dead: None,
            page_deaths: Vec::new(),
            media: media::Media::default(),
            settings: settings::Settings::default(),
            classroom: classroom::Classroom::default(),
            chip: chip::Chip::default(),
            llm: llm::Llm::stored(),
            _player_inbox,
            _video_inbox,
            _anim_inbox,
            _link_inbox,
            _gone_inbox,
            _opened_inbox,
            _pressed_inbox,
            keys_at: None,
            _hot_tick,
            section: Section::Library,
            book_from: None,
            natasha_open: true,
            chat_ended: cx.default_global::<Opening>().by_itself.ended,
            natasha_from: Section::Library,
            drawer_open: false,
            main_w: 0.,
            all_due: false,
            view_w: 0.,
            view_h: 0.,
            ask_pick: None,
            ask_down: None,
            words: Default::default(),
            split: None,
            last: Default::default(),
            last_saved: Default::default(),
            last_book: None,
            quitting: false,
            focus,
            _appearance,
            _active,
            _tab,
            _quit,
            _bounds,
            _closed,
            _big_fig: cx.observe_global::<bigfig::BigFig>(|_, cx| cx.notify()),
            links: links::Links::default(),
            wiki_src: wiki_src::WikiSrc::default(),
            local: Default::default(),
        };
        root.load_shelf(cx);
        root.links_check(cx);
        root.words_start(cx);
        root.last_restore(window, cx);
        #[cfg(debug_assertions)]
        root.debug_open_media(window, cx);
        #[cfg(debug_assertions)]
        root.debug_input(window, cx);
        #[cfg(debug_assertions)]
        root.trace_start(cx);
        root.ears_start(cx);
        root.snap(window, cx);
        // NOOK_OPEN 開 App 就切到那一頁：library、media、wiki、hot、classroom、chip、llm、natasha、settings 正式版也認（配 NOOK_SHOT），
        // 指到某一項的（chip:<範例 id>、chip:sim:<設計>[:wave]、lesson:…、wiki:…，下面那些）只有 debug 版
        match std::env::var("NOOK_OPEN").as_deref() {
            Ok("library") => root.go(Section::Library, cx),
            Ok("wiki") => root.go(Section::Wiki, cx),
            // 側欄沒有她了：開在館藏、她放大
            Ok("natasha") => {
                root.go(Section::Library, cx);
                root.natasha_zoom(cx);
            }
            Ok("settings") => root.go(Section::Settings, cx),
            #[cfg(debug_assertions)]
            Ok("whatsnew") => root.open_whats_new(window, cx),
            Ok("media") => root.go(Section::Media, cx),
            Ok("hot") => root.go(Section::Hot, cx),
            Ok(s) if s.starts_with("llm") => root.go(Section::Llm, cx),
            Ok(s) if s.starts_with("chip") => root.go(Section::Chip, cx),
            Ok(s) if s.starts_with("classroom") => root.go(Section::Classroom, cx),
            _ => {}
        }
        // 測試用：NOOK_OPEN=lesson:<老師> 開 App 就進那位老師的課（停在後端存的那張）
        #[cfg(debug_assertions)]
        if let Some(tutor) = std::env::var("NOOK_OPEN")
            .ok()
            .and_then(|s| s.strip_prefix("lesson:").map(str::to_owned))
        {
            root.go(Section::Classroom, cx);
            root.open_seat(tutor, cx);
        }
        // 測試用：NOOK_OPEN=wiki:<頁> 開 App 就切到 Wiki 開那頁（空的是首頁）
        #[cfg(debug_assertions)]
        if let Some(slug) = std::env::var("NOOK_OPEN")
            .ok()
            .and_then(|s| s.strip_prefix("wiki:").map(str::to_owned))
        {
            root.section = Section::Wiki;
            root.open_wiki(slug, false, cx);
        }
        // 測試用：NOOK_OPEN=video:<id> 開 App 就切到熱門、在 App 裡播那支
        #[cfg(debug_assertions)]
        if let Some(id) = std::env::var("NOOK_OPEN")
            .ok()
            .and_then(|s| s.strip_prefix("video:").map(str::to_owned))
        {
            root.go(Section::Hot, cx);
            root.debug_open_video(id, window, cx);
        }
        // 測試用：NOOK_OPEN=anna:<書名> 開 App 就打開書庫的找書、送出搜尋
        #[cfg(debug_assertions)]
        if let Some(q) = std::env::var("NOOK_OPEN")
            .ok()
            .and_then(|s| s.strip_prefix("anna:").map(str::to_owned))
        {
            root.go(Section::Library, cx);
            root.debug_anna(q, window, cx);
        }
        // 測試用：NOOK_OPEN=podcasts 開 App 就切到影音、打開播客來源設定
        #[cfg(debug_assertions)]
        if std::env::var("NOOK_OPEN").is_ok_and(|s| s == "podcasts") {
            root.go(Section::Media, cx);
            root.open_podcasts(cx);
        }
        // 測試用：NOOK_OPEN=quiz、quiz:run、vocab、stats 切到影音的那個分頁，catalog 切到圖書館
        #[cfg(debug_assertions)]
        match std::env::var("NOOK_OPEN").as_deref() {
            Ok(s @ ("quiz" | "quiz:run" | "vocab" | "vocab:dict" | "stats")) => {
                root.debug_open_study(s, cx)
            }
            Ok("catalog") => root.show_catalog(cx),
            _ => {}
        }
        root
    }

    /// 拿書架，再一本一本拿封面
    fn load_shelf(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        // 放著上次的內容再試一次：內容留著
        let first = !self.old.contains_key("shelf");
        if first {
            self.shelf = Shelf::Loading;
        }
        self.load_domains(cx);
        let n = self.wait("shelf", cx);
        let open = self.reading.as_ref().map(|b| b.id);
        cx.spawn(async move |this, cx| {
            if first {
                late::show_last(
                    &this,
                    cx,
                    &api,
                    "shelf",
                    n,
                    Client::list_books,
                    |r, b, _| r.shelf = Shelf::Ready(b),
                )
                .await;
            }
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    // 上次沒送成的讀到哪先補送，拿回來的書架才是新的
                    if let Some(c) = web::books() {
                        place::catch_up(&a, c, open);
                    }
                    a.list_books()
                })
                .await;
            let ids: Vec<i64> = got.iter().flatten().map(|b| b.id).collect();
            let ok = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("shelf", n) {
                    return false; // 拿的途中登出或換了金鑰：不放回上一個金鑰的書
                }
                match got {
                    Ok(b) => {
                        r.old.remove("shelf");
                        r.shelf = Shelf::Ready(b)
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) if r.old_kept("shelf", &e) => {}
                    Err(e) => r.shelf = Shelf::Failed(e.to_string()),
                }
                r.poll_shelf_wiki(cx);
                // 測試用：debug build 用 NOOK_OPEN=<書的 id> 載完書架就打開那本，NOOK_OPEN=mine 切到我的劃線
                #[cfg(debug_assertions)]
                if let Shelf::Ready(books) = &r.shelf {
                    let want = std::env::var("NOOK_OPEN").ok();
                    let pick = books
                        .iter()
                        .find(|b| want.as_deref() == Some(&b.id.to_string()))
                        .cloned();
                    if want.as_deref() == Some("mine") {
                        r.show_mine(true, cx);
                    }
                    if let Some(b) = pick {
                        r.open_book(&b, cx);
                    }
                }
                cx.notify();
                true
            });
            if !matches!(ok, Ok(true)) {
                return;
            }
            // 一次一張；一天內拿過的在磁碟上，不連網
            for id in ids {
                let a = api.clone();
                let pic = cx
                    .background_executor()
                    .spawn(async move { a.thumbnail(id).ok().and_then(library::cover) })
                    .await;
                let Some(pic) = pic else { continue };
                if !this
                    .update(cx, |r, cx| {
                        if !r.same_api(&api) {
                            return false;
                        }
                        r.covers.insert(id, pic);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    return;
                }
            }
        })
        .detach();
    }

    /// 在看哪一頁：放大 Natasha 時是放大前那頁（她看的、側欄亮的都是這頁）
    fn page(&self) -> Section {
        match self.section {
            Section::Natasha => self.natasha_from,
            s => s,
        }
    }

    /// 側欄亮的、標題寫的：晶片全圖點進來的課跟 LLM 的課同一種頁，但他人在「晶片」
    fn face(&self) -> Section {
        match self.page() {
            Section::Llm if self.map_chip() => Section::Chip,
            s => s,
        }
    }

    /// 他自己按的換頁（側欄、快捷鍵、選單、Cmd K）。開著一課晶片的：從別頁按「晶片」回那課，
    /// 已經在那課就回全圖；按「LLM」是 LLM 自己的全圖
    pub(crate) fn visit(&mut self, s: Section, cx: &mut Context<Self>) {
        if self.map_chip() {
            match s {
                Section::Chip if self.section != Section::Llm => return self.go(Section::Llm, cx),
                Section::Chip => return self.map_close(cx),
                Section::Llm => self.map_leave(cx),
                _ => {}
            }
        }
        self.go(s, cx);
    }

    /// 背景拿的東西回來時，還是不是送出時那把金鑰（中間登出、換金鑰就丟掉）
    pub(crate) fn same_api(&self, a: &Arc<Client>) -> bool {
        self.api.as_ref().is_some_and(|x| Arc::ptr_eq(x, a))
    }

    /// 金鑰被撤銷或過期：清掉，回登入（書庫、熱門都顯示登入）
    fn expired(&mut self) {
        let msg = match login::forget() {
            Ok(()) => "登入過期了，請重新登入".to_string(),
            Err(e) => format!("登入過期了，請重新登入（{e}）"),
        };
        self.api = None;
        web::set_video(None);
        self.drop_account();
        self.shelf = Shelf::NoLogin(Some(msg.into()));
    }

    /// 登入、重新連結的一行字：連著時寫在設定頁（書架照常用），還沒登入寫在登入畫面
    fn sign_in_note(&mut self, s: SharedString) {
        if self.api.is_some() {
            self.settings.link = Some(s);
        } else {
            self.shelf = Shelf::NoLogin(Some(s));
        }
    }

    /// 登入那顆鈕的字：在等他按同意時，再按是重開那一頁
    fn sign_label(&self, usual: &'static str) -> &'static str {
        if self.sign_page.is_some() {
            "再開一次登入頁"
        } else {
            usual
        }
    }

    fn sign_in_failed(&mut self, e: &str) {
        self.sign_in_note(if self.api.is_some() {
            format!("沒有重新連結：{e}。照用現在的連結").into()
        } else {
            format!("登入失敗：{e}").into()
        });
    }

    /// 開瀏覽器登入，背景等回呼、換金鑰；拿到就載書架。已經登入時是重新連結：拿到新金鑰才換，取消或失敗照用現在的
    fn sign_in(&mut self, cx: &mut Context<Self>) {
        if self.signing_in {
            if let Some(url) = &self.sign_page {
                login::open_page(url, cx);
            }
            return;
        }
        let (p, l, url) = match login::start() {
            Ok(x) => x,
            Err(e) => {
                self.sign_in_failed(&e);
                cx.notify();
                return;
            }
        };
        login::open_page(&url, cx);
        self.sign_page = Some(url);
        self.signing_in = true;
        self.sign_in_note("在瀏覽器按同意，完成後會回到這裡…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { login::finish(p, l) })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.signing_in = false;
                r.sign_page = None;
                match got {
                    Ok(key) => r.signed_in(key, cx),
                    Err(e) => r.sign_in_failed(&e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 拿到新金鑰（已存進系統保管）。還連著舊的就先收掉畫面、撤舊金鑰、清本機，都做完才換上新的：
    /// 可能換了帳號，舊帳號的書和紀錄不留；邊清邊下載會把新下載的也清掉
    fn signed_in(&mut self, key: Token, cx: &mut Context<Self>) {
        let Some((old, line)) = self.leave(cx) else {
            self.use_key(key, cx);
            return;
        };
        self.signing_in = true;
        self.shelf = Shelf::NoLogin(Some("換成新的連結…".into()));
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let _until_revoked = line;
                    login::retire(&old)
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.signing_in = false;
                r.use_key(key, cx);
                r.settings.link = Some(match got {
                    Ok(()) => "已重新連結".into(),
                    Err(e) => format!("已重新連結；{e}").into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// 換上這把金鑰，載書架和現在這一頁
    fn use_key(&mut self, key: Token, cx: &mut Context<Self>) {
        // 清完本機才建：清之前建的，拿到的內容不會存起來（nook_core::kept）
        let Some(api) = library::client(key) else {
            return self.sign_in_failed("後端網址不能用");
        };
        self.api = Some(api);
        self.load_shelf(cx);
        self.links_check(cx);
        self.go(self.section, cx);
    }

    fn open_book(&mut self, b: &Book, cx: &mut Context<Self>) {
        let (Some(kind), Ok(id)) = (
            b.file_type.as_deref().and_then(BookKind::from_ext),
            u64::try_from(b.id),
        ) else {
            let ext = b.file_type.as_deref().unwrap_or("別的格式").to_uppercase();
            let note =
                format!("App 只能開 PDF 和 EPUB，這本是 {ext}；按右邊下載原檔，用別的程式開");
            return self.book_note(b.id, note, true, cx);
        };
        self.palette_seen(palette::Pick::book(b));
        self.open(id, kind, b.title().to_owned().into(), None, cx);
    }

    /// 打開一本；`jump` 有給就開在那裡（點劃線跳過去），沒給開在上次讀到的地方
    fn open(
        &mut self,
        id: u64,
        kind: BookKind,
        title: SharedString,
        jump: Option<At>,
        cx: &mut Context<Self>,
    ) {
        self.open_at(id, kind, title, jump, Seek::default(), cx);
    }

    /// 同 open，多要閱讀器找的地方（Wiki 的「原書」、↗）：原句找到就跳過去標亮；EPUB 的章先於
    /// jump、上次讀到的地方，書裡沒有那章才照它們
    pub(crate) fn open_at(
        &mut self,
        id: u64,
        kind: BookKind,
        title: SharedString,
        jump: Option<At>,
        seek: Seek,
        cx: &mut Context<Self>,
    ) {
        let Some(api) = self.api.clone() else { return };
        self.flush_progress(cx);
        // 頁面只有一個：開書就關掉報告
        self.close_report();
        self.reading = Some(Reading {
            id,
            kind,
            linked: HashSet::new(),
            title,
            status: Some(OPENING.into()),
            stalled: false,
            gone: false,
            failed: Some((jump.clone(), seek.clone())),
            notice: None,
            notes: Vec::new(),
            marks: Vec::new(),
            full: false,
            unsent: None,
            keep: Keep::Yes,
            missing: None,
            at: None,
            seq: 0,
            noting: false,
            unsaved: false,
        });
        let n = self.wait("book", cx);
        cx.notify();
        let seen = Arc::new(Got::default());
        let look = Arc::downgrade(&seen);
        // 這台沒有的書要先下載：大本的要好一陣子，寫收到多少
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let Some((line, stalled)) = look.upgrade().map(|s| (s.line(), s.stalled())) else {
                return;
            };
            let _ = this.update(cx, |r, cx| {
                // 舊下載的進度也不能蓋過重試那次。
                if !r.newest("book", n) {
                    return;
                }
                let book = (r.reading.as_mut()).filter(|b| b.id == id && b.fetching());
                if let (Some(b), Some(l)) = (book, line) {
                    b.stalled = stalled;
                    b.status = Some(l.into());
                    cx.notify();
                }
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { library::fetch(&api, id, kind, &seen) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 下載途中登出了：書可能在登出清快取之後才寫進去，再清一次
                if r.api.is_none() {
                    if let Some(c) = web::books() {
                        cx.background_executor()
                            .spawn(async move {
                                if let Err(e) = c.clear() {
                                    eprintln!("nook: 登出後清不掉下載的書：{e}");
                                }
                            })
                            .detach();
                    }
                    return;
                }
                // 再試一次之後，晚回來的那次丟掉
                if !r.newest("book", n) {
                    return;
                }
                let Some(book) = r.reading.as_mut().filter(|b| b.id == id) else {
                    return;
                };
                match got {
                    Ok(o) => {
                        book.status = None;
                        // 關掉又開時，舊的那次可能先失敗：開好了就不留它的位置
                        book.failed = None;
                        book.at = jump.clone().or(o.at.clone());
                        let peek = jump.is_some() || seek.href.is_some() || seek.quote.is_some();
                        let (keep, lost) = if peek {
                            place::peek(o.at.as_ref(), o.keep)
                        } else {
                            (o.keep, o.lost)
                        };
                        book.keep = keep;
                        book.missing = o.missing.map(Into::into);
                        book.notice = match (lost, &book.missing) {
                            (Some(a), Some(b)) => Some(format!("{a}。{b}").into()),
                            (a, b) => a.map(Into::into).or(b.clone()),
                        };
                        book.notes = o.notes;
                        book.marks = o.marks;
                        let at = jump.as_ref().or(o.at.as_ref());
                        let mut url = reader::reader_url(web::START, id, kind, at);
                        url += &reader::title_arg(&book.title);
                        url += &seek
                            .quote
                            .as_deref()
                            .map(reader::quote_arg)
                            .unwrap_or_default();
                        url += &seek
                            .href
                            .as_deref()
                            .map(reader::href_arg)
                            .unwrap_or_default();
                        r.show_page(url);
                    }
                    // 開 App 接回來的這本已經不在了：回書架
                    Err((_, true)) if r.last_book == Some(id) => r.close_book(cx),
                    Err((e, lost)) => {
                        book.status = Some(e.into());
                        book.failed = (!lost).then_some((jump, seek));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 整個網頁框死了：閱讀器、播放器重建一個（影片、動畫每次點開都是新的，不用）。
    /// 30 秒內死三次就不再建，免得一直開一直死
    fn page_rebuild(&mut self, kind: web::Kind, window: &mut Window, cx: &mut Context<Self>) {
        let slot = match kind {
            web::Kind::Reader => self.web.clone(),
            web::Kind::Player => self.media.sound.clone(),
            web::Kind::Video | web::Kind::Anim => return,
        };
        // 鍵盤可能還在死掉的那一頁裡
        if let Some(page) = slot.borrow_mut().take() {
            page.blur();
        }
        self.page_deaths.retain(|t| t.elapsed().as_secs() < 30);
        self.page_deaths.push(Instant::now());
        if self.page_deaths.len() < 3 {
            web::open(&slot, kind, window, cx);
        } else if kind == web::Kind::Reader {
            self.page_dead = Some("閱讀器一直當掉，重開 Nook 再試");
        } else {
            self.page_opened(kind, false, cx);
        }
    }

    /// 網頁程序死了（多半是記憶體不夠）。書不自動重開：太大的書會一直死；按「再試一次」從最後讀到的地方開
    fn page_gone(&mut self, kind: web::Kind, cx: &mut Context<Self>) {
        const GONE: &str = "當掉了，可能是記憶體不夠";
        match kind {
            web::Kind::Player => return self.player_gone(cx),
            web::Kind::Video => self.video_gone(cx),
            web::Kind::Anim => self.anim_lost("動畫當掉了，關掉再按一次試試", cx),
            web::Kind::Reader => {
                if let Some(book) = self.reading.as_mut().filter(|b| b.status.is_none()) {
                    book.gone = true;
                    book.status = Some(format!("閱讀器{GONE}").into());
                    self.flush_progress(cx);
                } else if let Some(rep) = self.hot.as_mut().and_then(|h| h.report.as_mut()) {
                    rep.status = Some(format!("報告{GONE}，按「重新載入」").into());
                } else {
                    self.show_page(web::START.into());
                }
            }
        }
        cx.notify();
    }

    /// 閱讀器頁換到 `url`；Windows 剛開 App 時頁面還沒建好，先記著
    pub(crate) fn show_page(&mut self, url: String) {
        if let Some(why) = self.page_dead {
            return self.page_failed(why);
        }
        match self.web.borrow().as_ref() {
            Some(page) => page.load(&url),
            None => self.page_wait = Some(url),
        }
    }

    fn page_failed(&mut self, why: &'static str) {
        if let Some(book) = self.reading.as_mut().filter(|b| b.status.is_none()) {
            book.status = Some(why.into());
        } else if let Some(rep) = self.hot.as_mut().and_then(|h| h.report.as_mut()) {
            rep.status = Some(why.into());
        }
    }

    /// 網頁框建好了，或建不起來（例如 Windows 沒有 WebView2）
    fn page_opened(&mut self, kind: web::Kind, ok: bool, cx: &mut Context<Self>) {
        match (kind, ok) {
            (web::Kind::Reader, true) => {
                if let Some(url) = self.page_wait.take() {
                    self.show_page(url);
                }
            }
            (web::Kind::Reader, false) => {
                self.page_dead = Some(web::NO_PAGE);
                if self.page_wait.take().is_some() {
                    self.page_failed(web::NO_PAGE);
                }
            }
            (web::Kind::Player, false) => self.player_failed(),
            (web::Kind::Video, false) => self.video_lost(web::NO_PAGE, cx),
            (web::Kind::Anim, false) => self.anim_lost(web::NO_PAGE, cx),
            (_, true) => {}
        }
        cx.notify();
    }

    /// 閱讀器當掉後再開一次：檔案和劃線都還在，只重載頁面
    fn reopen_page(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.reading.as_mut() else {
            return;
        };
        if let Some((jump, seek)) = book.failed.take() {
            let (id, kind, title) = (book.id, book.kind, book.title.clone());
            return self.open_at(id, kind, title, jump, seek, cx);
        }
        if !book.gone {
            return;
        }
        book.gone = false;
        book.status = None;
        let url = reader::reader_url(web::START, book.id, book.kind, book.at.as_ref())
            + &reader::title_arg(&book.title);
        self.show_page(url);
        cx.notify();
    }

    /// 回書架（還沒送的位置先送）
    fn close_book(&mut self, cx: &mut Context<Self>) {
        self.flush_progress(cx);
        (self.reading, self.last_book) = (None, None);
        self.show_page(web::START.into());
        if let Some(s) = self.book_from.take() {
            self.go(s, cx);
        }
        cx.notify();
    }

    /// 從別的區開書：切到館藏，記住從哪來，關書回那裡
    fn go_read(&mut self, cx: &mut Context<Self>) {
        let was = self.section;
        self.go(Section::Library, cx);
        self.book_from = (was != Section::Library).then_some(was);
    }

    /// 這本書按了全螢幕，視窗也真的還在全螢幕
    fn read_full(&self, window: &Window) -> bool {
        self.section == Section::Library
            && self.reading.as_ref().is_some_and(|b| b.full)
            && window.is_fullscreen()
    }

    /// 匯出筆記：選要存哪，寫成 Markdown
    fn export_notes(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.reading.as_mut() else {
            return;
        };
        cx.notify();
        if book.missing.is_some() {
            book.notice = book.missing.clone();
            return;
        }
        if book.notes.is_empty() {
            book.notice = Some("這本還沒有劃線或筆記可以匯出".into());
            return;
        }
        book.notice = None;
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        let (id, md) = (book.id, reader::notes_md(&book.title, &book.notes, &now));
        let home = std::env::home_dir().unwrap_or_default();
        let Some(doing) = crate::swap::picker() else {
            return;
        };
        let ask = cx.prompt_for_new_path(
            &home.join("Downloads"),
            Some(&reader::notes_file(&book.title)),
        );
        cx.spawn(async move |this, cx| {
            let _doing = doing;
            let done = match ask.await {
                // 按了取消
                Ok(Ok(None)) | Err(_) => return,
                Ok(Ok(Some(path))) => cx
                    .background_executor()
                    .spawn(async move { std::fs::write(&path, md).map(|_| path) })
                    .await
                    .map_err(|e| e.to_string()),
                Ok(Err(e)) => Err(e.to_string()),
            };
            let _ = this.update(cx, |r, cx| {
                let Some(b) = r.reading.as_mut().filter(|b| b.id == id) else {
                    return;
                };
                b.notice = Some(match done {
                    Ok(p) => {
                        let name = p.file_name().unwrap_or_default().to_string_lossy();
                        format!("筆記存好了：{name}").into()
                    }
                    Err(e) => format!("筆記沒存到：{e}").into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn on_page(&mut self, m: Msg, window: &mut Window, cx: &mut Context<Self>) {
        let full = self.read_full(window);
        let Some(book) = self.reading.as_mut() else {
            return;
        };
        match m {
            Msg::Ready => {
                book.noting = false;
                // 書還在下載時收到的 ready 是前一頁（START）的，不是這本的
                if book.status.is_some() {
                    return;
                }
                if let Some(page) = self.web.borrow().as_ref() {
                    page.eval(&theme::reader_js());
                    page.eval(&reader::paint_js(&book.notes));
                    page.eval(&reader::bookmarks_js(&book.marks));
                }
                if book.kind == BookKind::Epub {
                    self.fetch_links(None, cx);
                }
            }
            Msg::Progress(at, pct, jump) => {
                // EPUB 是全本一次；開書那次沒拿到的，翻頁再試
                let page = match at {
                    At::Page(p) => Some(p),
                    At::Cfi(_) => None,
                };
                self.fetch_links(page, cx);
                let Some(book) = self.reading.as_mut() else {
                    return;
                };
                book.at = Some(at.clone());
                if book.keep.take(jump) {
                    book.unsent = Some((at, pct));
                }
                book.seq += 1;
                let (id, seq) = (book.id, book.seq);
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(1500))
                        .await;
                    let _ = this.update(cx, |r, cx| {
                        if r.reading
                            .as_ref()
                            .is_some_and(|b| b.id == id && b.seq == seq)
                        {
                            r.flush_progress(cx);
                        }
                    });
                })
                .detach();
            }
            Msg::Highlight {
                color,
                note,
                text,
                at,
                nth,
            } => {
                let Some(api) = self.api.clone() else { return };
                let (id, new) = (
                    book.id,
                    reader::annotation_of(color, &text, &note, &at, nth),
                );
                cx.spawn(async move |this, cx| {
                    let got = cx
                        .background_executor()
                        .spawn(async move { api.create_annotation(id as i64, &new) })
                        .await;
                    let _ = this.update(cx, |r, cx| {
                        let Some(b) = r.reading.as_mut().filter(|b| b.id == id) else {
                            return;
                        };
                        match got {
                            // 再畫一次：頁面拿到 id 和筆記，側欄才列得完整
                            Ok(a) => {
                                if let Some(p) = r.web.borrow().as_ref() {
                                    p.eval(&reader::paint_js(std::slice::from_ref(&a)));
                                }
                                b.notes.push(a);
                            }
                            // shortcut: 沒存到只提醒（頁面上已經標了，關掉就不見）；離線佇列做好再改成排進佇列重送
                            Err(e) => {
                                eprintln!("nook: 劃線沒存到：{e}");
                                b.unsaved = true;
                                b.notice = Some("剛才那筆劃線沒存到，關掉這本就會不見".into());
                                cx.notify();
                            }
                        }
                    });
                })
                .detach();
            }
            Msg::Bookmark { at, label } => self.set_bookmark(at, Some(label), cx),
            Msg::Unbookmark { at } => self.set_bookmark(at, None, cx),
            Msg::EditNote { id, change } => self.edit_note(id, change, cx),
            // 選的字：下一句話帶在 context.book.selection
            Msg::Selection { text, .. } => self.natasha_selection(text),
            // 全螢幕時 Natasha 欄收著：先離開才看得到她
            Msg::Explain { text } => {
                if full {
                    book.full = false;
                    if window.is_fullscreen() {
                        window.toggle_fullscreen();
                    }
                }
                self.natasha_explain_book(text, cx);
            }
            Msg::Wiki { slug } => {
                self.section = Section::Wiki;
                self.drawer_open = false;
                self.open_wiki(slug, true, cx);
            }
            Msg::Fullscreen { leave } => {
                if leave && !full {
                    return;
                }
                book.full = !full;
                if book.full != window.is_fullscreen() {
                    window.toggle_fullscreen();
                }
                cx.notify();
            }
            Msg::Export => self.export_notes(cx),
            Msg::Typing(on) => book.noting = on,
        }
    }

    /// 改刪劃線：頁面先改了畫面；背景存好畫上後端回的那筆，沒存到把原本那筆畫回去
    fn edit_note(&mut self, note: i64, change: NoteChange, cx: &mut Context<Self>) {
        let Some(book) = self.reading.as_ref() else {
            return;
        };
        let (id, notes) = (book.id, book.notes.clone());
        let Some(api) = self.api.clone() else {
            if let Some(p) = self.web.borrow().as_ref() {
                p.eval(&reader::note_js(&notes, note));
            }
            return;
        };
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { reader::edit_note(&api, id as i64, &notes, note, &change) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let Some(b) = r.reading.as_mut().filter(|b| b.id == id) else {
                    return;
                };
                match got {
                    Ok(one) => reader::apply_note(&mut b.notes, note, one),
                    Err(e) => {
                        eprintln!("nook: 劃線沒改到：{e}");
                        if matches!(e, ApiError::Unauthorized) {
                            let js = reader::note_js(&b.notes, note);
                            r.expired();
                            if let Some(p) = r.web.borrow().as_ref() {
                                p.eval(&js);
                            }
                            cx.notify();
                            return;
                        }
                        b.notice = Some(format!("劃線沒改到：{e}").into());
                        cx.notify();
                    }
                }
                if let Some(p) = r.web.borrow().as_ref() {
                    p.eval(&reader::note_js(&b.notes, note));
                }
            });
        })
        .detach();
    }

    /// 書籤鈕：背景存好再把整份清單交回頁面（頁面的鈕等清單回來才放開；沒存到也交回原本那份）
    fn set_bookmark(&mut self, at: At, label: Option<String>, cx: &mut Context<Self>) {
        let Some(book) = self.reading.as_ref() else {
            return;
        };
        let Some(api) = self.api.clone() else {
            // 登出或過期了：把原本那份送回去，頁面的 ☆ 才不會一直鎖著
            if let Some(p) = self.web.borrow().as_ref() {
                p.eval(&reader::bookmarks_js(&book.marks));
            }
            return;
        };
        let (id, marks) = (book.id, book.marks.clone());
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    reader::set_bookmark(&api, id as i64, &marks, &at, label.as_deref())
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                let Some(b) = r.reading.as_mut().filter(|b| b.id == id) else {
                    return;
                };
                match got {
                    Ok(m) => b.marks = m,
                    Err(ApiError::Unauthorized) => {
                        let marks = b.marks.clone();
                        r.expired();
                        if let Some(p) = r.web.borrow().as_ref() {
                            p.eval(&reader::bookmarks_js(&marks));
                        }
                        cx.notify();
                        return;
                    }
                    Err(e) => {
                        eprintln!("nook: 書籤沒存到：{e}");
                        b.notice = Some(format!("書籤沒存到：{e}").into());
                        cx.notify();
                    }
                }
                if let Some(p) = r.web.borrow().as_ref() {
                    p.eval(&reader::bookmarks_js(&b.marks));
                }
            });
        })
        .detach();
    }

    /// 頁邊標記：PDF 拿那一頁的（page），EPUB 拿全本（None）；拿過的不再拿。拿不到只記 log
    fn fetch_links(&mut self, page: Option<u32>, cx: &mut Context<Self>) {
        let (Some(api), Some(book)) = (self.api.clone(), self.reading.as_mut()) else {
            return;
        };
        if !book.linked.insert(page.unwrap_or(0)) {
            return;
        }
        let id = book.id;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { api.book_links(id as i64, page) })
                .await;
            let _ = this.update(cx, |r, _| match got {
                Ok(l) if !l.links.is_empty() => {
                    if r.reading.as_ref().is_some_and(|b| b.id == id) {
                        if let Some(p) = r.web.borrow().as_ref() {
                            p.eval(&reader::links_js(&l));
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    eprintln!("nook: 頁邊標記拿不到：{e}");
                    // 下次翻到再試
                    if let Some(b) = r.reading.as_mut().filter(|b| b.id == id) {
                        b.linked.remove(&page.unwrap_or(0));
                    }
                }
            });
        })
        .detach();
    }

    /// 翻到的位置先記在這台（回要送的那筆）：斷網、直接關 App 也不會丟
    fn keep_place(&mut self) -> Option<place::Due> {
        let (book, cache) = (self.reading.as_mut()?, web::books()?);
        let id = book.id;
        if let Some((at, pct)) = book.unsent.take() {
            let unsure = book.keep == Keep::Unsure;
            let p = reader::progress_of(&at, pct);
            cache.places().put(id, &p, unsure);
            if !unsure {
                self.note_progress(id as i64, &p);
            }
        }
        cache.places().due(id)
    }

    /// 送出還沒送的位置；沒送成的留在這台，下次翻頁、開這本、開 App 再送
    fn flush_progress(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(cache)) = (self.api.clone(), web::books()) else {
            return;
        };
        let (Some(id), Some(due)) = (self.reading.as_ref().map(|b| b.id), self.keep_place()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let sent = cx
                .background_executor()
                .spawn(async move { place::send(&api, cache, &due) })
                .await;
            let there = match sent {
                Ok(there) => there,
                Err(e) => return eprintln!("nook: 進度沒存到：{e}"),
            };
            let Some(there) = there else { return };
            let _ = this.update(cx, |r, cx| {
                if let Some(b) = r.reading.as_mut().filter(|b| b.id == id) {
                    b.keep = Keep::No;
                    b.unsent = None;
                    b.notice = Some(there.into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 登出、換金鑰共用：先送還沒存的位置，收掉這個帳號的畫面，交回原本的金鑰（沒登入是 None）
    fn leave(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(Arc<Client>, Option<nook_core::ink_sync::Line>)> {
        self.flush_progress(cx);
        // 影片的位置先排進待送（金鑰還在才送得出去），頁面跟著 hot 一起丟掉
        self.close_video(cx);
        self.stop_player(cx);
        let api = self.api.take()?;
        let line = self.ink_logout();
        self.drop_account();
        Some((api, line))
    }

    /// 收掉這個帳號的畫面和資料（登出、換金鑰、金鑰過期都走這裡，換帳號才不會看到上一個的）
    fn drop_account(&mut self) {
        self.old.clear();
        self.chat_ended = false;
        self.last_forget();
        self.words_reset();
        self.media_reset();
        if self.reading.take().is_some() {
            self.show_page(web::START.into());
        }
        self.close_report();
        self.hot = None;
        self.wiki_reset();
        self.shelf_reset();
        self.catalog = catalog::Catalog::default();
        self.podcasts = None;
        self.anna = None;
        self.upload = None;
        self.fig_spin = None;
        self.wiki_queue = None;
        self.palette = None;
        self.recent.clear();
        self.natasha_reset();
        self.ink = ink::Inks::default();
        self.mine = None;
        self.covers.clear();
        self.settings_reset();
        self.classroom_reset();
        // 背景還在算的波形回來時核對 Arc，對不上就丟
        self.chip = chip::Chip::default();
        self.llm = llm::Llm::default();
    }

    /// 焦點換到輸入框（點的、快捷鍵開的都算），鍵盤就從網頁拿回來。
    /// 回到最外層的不拿：剛按進書頁時方向鍵是要翻頁
    fn keys_follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = window.focused(cx);
        if now == self.keys_at {
            return;
        }
        if now.as_ref().is_some_and(|f| *f != self.focus) {
            web::keys_back(window);
        }
        self.keys_at = now;
    }

    /// 登出：畫面回登入，背景撤金鑰、清本機
    fn sign_out(&mut self, cx: &mut Context<Self>) {
        let Some((api, line)) = self.leave(cx) else {
            return;
        };
        self.shelf = Shelf::NoLogin(Some("登出中…".into()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let _until_revoked = line;
                    login::sign_out(&api)
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if r.api.is_none() {
                    r.shelf = Shelf::NoLogin(Some(match got {
                        Ok(()) => "已登出".into(),
                        Err(e) => format!("已登出本機；{e}").into(),
                    }));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 書架 ⇄ 我的劃線；切過去第一次才拿（圖書館分頁也收起來）
    fn show_mine(&mut self, on: bool, cx: &mut Context<Self>) {
        self.catalog.shown = false;
        self.wiki_src.tab = None;
        if !on {
            self.mine = None;
        } else if self.mine.is_none() {
            self.mine = Some(Mine {
                items: Vec::new(),
                status: None,
                more: false,
                width: Default::default(),
                query: None,
                color: None,
            });
            self.load_mine(cx);
        }
        cx.notify();
    }

    /// 在找東西時，還沒拿的也要找：一頁接一頁拿完
    fn mine_rest(&mut self, cx: &mut Context<Self>) {
        let rest = |m: &Mine| m.more && m.status.is_none() && m.finding(cx);
        if self.mine.as_ref().is_some_and(rest) {
            self.load_mine(cx);
        }
    }

    /// 我的劃線頁首的搜尋框；一筆都沒有時不放
    fn mine_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<gpui_kit::AnyElement>> {
        let m = self.mine.as_mut().filter(|m| !m.items.is_empty())?;
        if m.query.is_none() {
            let q = cx.new(|cx| InputState::new(window, cx).placeholder("找劃線、筆記、書名"));
            let sub = cx.subscribe_in(&q, window, |r, _, ev: &InputEvent, _, cx| {
                if let InputEvent::Change = ev {
                    r.mine_rest(cx);
                    cx.notify();
                }
            });
            m.query = Some((q, sub));
        }
        let (q, _) = m.query.as_ref()?;
        Some(vec![shelf::search_box(q)])
    }

    /// 接著拿下一頁
    fn load_mine(&mut self, cx: &mut Context<Self>) {
        let n = self.wait("mine", cx);
        let (Some(api), Some(m)) = (self.api.clone(), self.mine.as_mut()) else {
            return;
        };
        let offset = u32::try_from(m.items.len()).unwrap_or(u32::MAX);
        m.status = Some(MINE_LOADING.into());
        m.more = false;
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.all_annotations(None, MINE_PAGE, offset) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 換了帳號：上一個人的劃線不接到這個人的清單後面
                if !r.same_api(&api) || !r.newest("mine", n) {
                    return;
                }
                let Some(m) = r.mine.as_mut() else { return };
                match got {
                    Ok(a) => {
                        m.more = a.len() == MINE_PAGE as usize;
                        m.status = (m.items.is_empty() && a.is_empty()).then(|| MINE_EMPTY.into());
                        m.items.extend(a);
                        r.mine_rest(cx);
                    }
                    Err(e) => {
                        m.status = Some(format!("拿不到劃線：{e}").into());
                        m.more = !m.items.is_empty(); // 「再多一些」留著，可以再按
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 給 Natasha 看的「我的劃線」（#1196）：哪本書、劃的那段、筆記
    fn mine_seen(&self, m: &Mine, cx: &App) -> Vec<String> {
        let mut out = vec!["我的劃線".to_owned()];
        out.extend(m.picked(cx).into_iter().map(|a| {
            let page = reader::note_page(a).map_or(String::new(), |p| p + "：");
            let mut s = format!("《{}》{page}{}", mine_title(a), a.selected_text);
            if let Some(n) = a.note.as_deref().filter(|n| !n.trim().is_empty()) {
                s += &format!("（筆記：{n}）");
            }
            s
        }));
        out
    }

    /// 我的劃線：連著同一本書的放一組，書名在上面；每則左邊一條是劃線的顏色
    fn mine_view(&self, m: &Mine, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let status = m.status.clone();
        if m.items.is_empty() {
            return match status {
                Some(s) if s.as_ref() == MINE_LOADING => div()
                    .max_w(px(760.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .children(self.late("mine", t, cx, Self::load_mine))
                    .children(
                        [0.3, 0.9, 0.75, 0.85]
                            .map(|k| ui::bone().h(px(12.)).w(gpui_kit::relative(k))),
                    )
                    .into_any_element(),
                Some(s) if s.as_ref() != MINE_EMPTY => {
                    let why = s.strip_prefix("拿不到劃線：").unwrap_or(&s).to_owned();
                    ui::empty(Lucide::CloudOff, "拿不到劃線", Some(why.into()), t)
                        .child(
                            Button::new("mine-retry")
                                .secondary()
                                .small()
                                .label("再試一次")
                                .on_click(cx.listener(|r, _, _, cx| r.load_mine(cx))),
                        )
                        .into_any_element()
                }
                _ => ui::empty(
                    Lucide::Highlighter,
                    MINE_EMPTY,
                    Some("讀書時選一段字按「劃線」，就會收在這裡".into()),
                    t,
                )
                .into_any_element(),
            };
        }
        // 一行放幾個字：扣掉左右留白、色條、間隔、日期
        let line = (m.width.get() - 97.) / theme::unpx(tx(15.));
        let row = |i: usize, a: &Annotation, cx: &mut Context<Self>| {
            let title: SharedString = mine_title(a).to_owned().into();
            let go = a
                .document_id
                .and_then(|d| u64::try_from(d).ok())
                .zip(reader::note_at(a));
            // 後端給 UTC，照這台的時區寫日期
            let day = chrono::DateTime::parse_from_rfc3339(&a.created_at)
                .ok()
                .map(|d| d.with_timezone(&chrono::Local).format("%m/%d").to_string())
                .or_else(|| nook_core::media::date_short(&a.created_at));
            let at = [reader::note_page(a), day].into_iter().flatten();
            let meta = Some(at.collect::<Vec<_>>().join(" · ")).filter(|s| !s.is_empty());
            div()
                .id(("note", i))
                .flex()
                .gap(px(16.))
                .px(px(12.))
                .py(px(12.))
                .rounded(px(8.))
                .when_some(go, |d, (id, (kind, at))| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(rgb(t.hover)))
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.open(id, kind, title.clone(), Some(at.clone()), cx)
                        }))
                })
                .child(
                    div()
                        .w(px(3.))
                        .flex_none()
                        .rounded_full()
                        .bg(rgb(reader::color_rgb(&a.color))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(tx(15.))
                                .line_height(tx(25.))
                                .line_clamp(4)
                                .text_ellipsis()
                                .child(ui::clipped(&a.selected_text, line, 4)),
                        )
                        .children(a.note.clone().filter(|n| !n.is_empty()).map(|n| {
                            div()
                                .flex()
                                .gap(px(8.))
                                .text_size(tx(13.))
                                .line_height(tx(20.))
                                .text_color(rgb(t.muted))
                                .child(
                                    Icon::new(Lucide::NotebookPen)
                                        .flex_none()
                                        .mt(px(3.))
                                        .size(px(14.)),
                                )
                                .child(div().flex_1().min_w_0().child(n))
                        })),
                )
                .children(meta.map(|d| {
                    div()
                        .flex_none()
                        .text_size(tx(12.))
                        .line_height(tx(25.))
                        .text_color(rgb(t.muted))
                        .child(d)
                }))
        };
        // 新的在前的順序不動，只把連著的同一本收成一組
        let mut groups = Vec::new();
        let mut i = 0;
        let shown = m.picked(cx);
        for g in
            shown.chunk_by(|a, b| (a.document_id, mine_title(a)) == (b.document_id, mine_title(b)))
        {
            groups.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                ui::heading(mine_title(g[0]).to_owned())
                                    .min_w_0()
                                    .truncate(),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(tx(12.))
                                    .text_color(rgb(t.muted))
                                    .child(format!("{} 則", g.len())),
                            ),
                    )
                    .children(g.iter().enumerate().map(|(k, a)| row(i + k, a, cx))),
            );
            i += g.len();
        }
        let used: Vec<u32> = (m.items.iter())
            .map(|a| reader::color_rgb(&a.color))
            .collect();
        let colors = reader::note_colors(&used);
        let none = shown.is_empty() && !m.more && status.is_none();
        let colors = (!colors.is_empty()).then(|| {
            let pick = |id: &'static str, c: Option<u32>, label: &'static str| {
                ui::chip(id, label, m.color == c, t)
                    .children(c.map(|c| div().size(px(8.)).rounded_full().bg(rgb(c))))
                    .on_click(cx.listener(move |r, _, _, cx| {
                        if let Some(m) = r.mine.as_mut() {
                            m.color = c;
                        }
                        r.mine_rest(cx);
                        cx.notify();
                    }))
            };
            (ui::wrap().pb(px(12.)).flex_none())
                .child(pick("mine-all", None, "全部"))
                .children(colors.iter().map(|(c, label)| pick(label, Some(*c), label)))
        });
        let list = div()
            .id("mine")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .max_w(px(800.))
                    // 滑過的底色往左右多出去，字跟頁名對齊
                    .ml(px(-12.))
                    .pb(px(32.))
                    .flex()
                    .flex_col()
                    .gap(px(32.))
                    .child(media::width_probe(m.width.clone()).mb(px(-32.)))
                    .children(groups)
                    .children(status.map(|s| {
                        div()
                            .px(px(12.))
                            .text_size(tx(13.))
                            .text_color(rgb(t.muted))
                            .child(s)
                    }))
                    .when(m.more, |d| {
                        d.child(
                            div().px(px(12.)).child(
                                Button::new("mine-more")
                                    .secondary()
                                    .small()
                                    .label("再多一些")
                                    .on_click(cx.listener(|r, _, _, cx| r.load_mine(cx))),
                            ),
                        )
                    }),
            );
        let none = none.then(|| {
            ui::empty(Lucide::ListFilter, "沒有符合的劃線", None, t).child(
                Button::new("mine-clear")
                    .secondary()
                    .small()
                    .label("清除篩選")
                    .on_click(cx.listener(|r, _, window, cx| {
                        let Some(m) = r.mine.as_mut() else { return };
                        m.color = None;
                        if let Some((q, _)) = &m.query {
                            q.clone().update(cx, |q, cx| q.set_value("", window, cx));
                        }
                        cx.notify();
                    })),
            )
        });
        (div().flex_1().min_h_0().flex().flex_col())
            .children(colors)
            .map(|d| match none {
                Some(n) => d.child(n),
                None => d.child(list),
            })
            .into_any_element()
    }

    /// 還沒登入的那一整頁：一排書背、一句話、登入鈕、登入中或失敗的一行
    fn sign_in_view(
        &self,
        note: Option<SharedString>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        // 書背的寬、高、顏色：高高低低才像自己的書架
        let spines = [
            (18., 84., t.series1),
            (12., 72., t.series4),
            (24., 96., t.series2),
            (14., 78., t.muted),
            (20., 88., t.series3),
            (12., 66., t.series6),
            (16., 80., t.series5),
        ]
        .map(|(w, h, c)| {
            div()
                .w(px(w))
                .h(px(h))
                .pt(px(12.))
                .rounded_t(px(3.))
                .bg(ui::tint(c, 0xb0))
                .child(div().h(px(2.)).bg(ui::tint(t.card, 0x80)))
        });
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .pb(px(72.))
            .child(
                div()
                    .mb(px(20.))
                    .px(px(20.))
                    .flex()
                    .items_end()
                    .gap(px(3.))
                    .border_b_1()
                    .border_color(rgb(t.line))
                    .children(spines),
            )
            .child(
                div()
                    .text_size(tx(22.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("你的書房"),
            )
            .child(
                div()
                    .text_center()
                    .line_height(tx(22.))
                    .text_color(rgb(t.muted))
                    .child("書、影音、Wiki、熱門和課都在這裡")
                    .child("看到哪裡，下次就從哪裡接著看"),
            )
            .child(
                Button::new("sign-in")
                    .primary()
                    .mt(px(12.))
                    .label(self.sign_label("用 QuarkTech 帳號登入"))
                    .on_click(cx.listener(|r, _, _, cx| r.sign_in(cx))),
            )
            .children(note.map(|n| {
                div()
                    .max_w(px(420.))
                    .text_center()
                    .text_size(tx(13.))
                    .text_color(rgb(t.muted))
                    .child(n)
            }))
            .into_any_element()
    }

    fn go(&mut self, s: Section, cx: &mut Context<Self>) {
        if s != Section::Hot {
            self.hot_left();
        }
        if s == Section::Settings {
            self.last_save();
        }
        let was = std::mem::replace(&mut self.section, s);
        // 放大 Natasha（關書回她那頁也走這裡）：記著底下是哪頁
        if s == Section::Natasha && was != Section::Natasha {
            self.natasha_from = was;
        }
        self.book_from = None;
        // 離開教室：這句不念了，回來再從這句念（同手機版）
        if (was == Section::Classroom) != (s == Section::Classroom) {
            self.lecture_moved(cx);
        }
        self.drawer_open = false;
        self.ask_pick = None;
        self.card_drop();
        self.clip_stop();
        if s != Section::Settings && s != Section::Natasha {
            theme::remember(s.title());
        }
        if s == Section::Hot {
            self.hot_opened(cx);
        }
        if s == Section::Media && self.media_unloaded() {
            self.load_media(cx);
        }
        if s == Section::Wiki {
            self.local_default();
        }
        if s == Section::Wiki && !self.wiki_local() && self.wiki_unloaded() {
            self.wiki_start(cx);
        }
        if s == Section::Settings {
            self.settings_opened(cx);
        }
        if s == Section::Classroom {
            self.classroom_opened(cx);
        }
        cx.notify();
    }

    fn sidebar(&self, t: &Tokens, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |s: Section, cx: &mut Context<Self>| {
            // 放大 Natasha 時亮的是底下那頁
            let on = s == self.face();
            // 後面的記號：沒看過的幾則、有新版。要注意的（新報告、Reddit 擋了）才用警告色
            let mark = match s {
                Section::Hot => self.hot_badge().map(|(n, alert)| {
                    let quiet = if compact { t.accent } else { t.muted };
                    (n, if alert { t.warn } else { quiet })
                }),
                Section::Settings => self.has_update().then_some((0, t.accent)),
                _ => None,
            };
            div()
                .id(SharedString::from(s.title()))
                .relative()
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(34.))
                .px(px(10.))
                .rounded(px(8.))
                .cursor_pointer()
                .when(compact, |d| d.justify_center())
                .text_color(rgb(if on { t.fg } else { t.muted }))
                .map(|d| {
                    if on {
                        d.bg(rgb(t.sel)).font_weight(FontWeight::MEDIUM)
                    } else {
                        d.hover(|d| d.bg(rgb(t.hover)).text_color(rgb(t.fg)))
                    }
                })
                .on_click(cx.listener(move |r, _, _, cx| r.visit(s, cx)))
                .when(compact, |d| {
                    let tip: SharedString = match mark {
                        Some((n, _)) if n > 0 => format!("{}（{n} 則沒看過）", s.title()).into(),
                        _ => s.title().into(),
                    };
                    d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                })
                .child(
                    Icon::new(s.icon())
                        .size(px(17.))
                        .flex_none()
                        .when(on, |i| i.text_color(rgb(t.accent))),
                )
                .when(!compact, |d| d.child(s.title()))
                .when_some(
                    (s == Section::Hot && !compact)
                        .then(|| self.hot_state())
                        .flatten(),
                    |d, (label, red)| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(tx(11.))
                                .text_color(rgb(if red { t.series5 } else { t.muted }))
                                .child(label),
                        )
                    },
                )
                .children(mark.map(|(n, c)| {
                    // 數字和圓點的中心在同一直線；側欄收窄時只剩圖示角落的圓點
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .min_w(px(15.))
                        .map(|d| {
                            if compact {
                                d.absolute().top(px(5.)).right(px(5.))
                            } else {
                                d.ml_auto()
                            }
                        })
                        .map(|d| {
                            if n > 0 && !compact {
                                d.text_size(tx(12.)).text_color(rgb(c)).child(n.to_string())
                            } else {
                                d.child(div().size(px(7.)).rounded_full().bg(rgb(c)))
                            }
                        })
                }))
        };
        div()
            .w(px(if compact {
                56.
            } else {
                self.pane_w(&split::SIDEBAR)
            }))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p(px(8.))
            .bg(rgb(t.panel))
            .border_r_1()
            .border_color(rgb(t.line))
            // 她不是一頁，是每頁都在的右欄（#1196）：側欄沒有她
            .children(Section::ALL[..7].iter().map(|&s| row(s, cx)))
            .child(div().flex_1())
            .child(row(Section::Settings, cx))
    }

    fn natasha_panel(
        &mut self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let w = self.pane_w(&split::NATASHA);
        let body = self.natasha_body(w, t, window, cx);
        let line = self.splitter(&split::NATASHA, t, cx);
        let panel = div()
            .relative()
            .w(px(w))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(t.panel))
            .child(body)
            .child(
                div()
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .flex()
                    .gap(px(4.))
                    // 開著本機的東西時她整欄不連後端，放大也沒東西看
                    .when(!self.natasha_local(), |d| {
                        d.child(
                            Button::new("natasha-zoom")
                                .ghost()
                                .small()
                                .icon(IconName::Maximize)
                                .tooltip(format!("放大（{MOD}⇧\\）"))
                                .on_click(cx.listener(|r, _, _, cx| r.natasha_go(cx))),
                        )
                    })
                    .child(
                        Button::new("natasha-close")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip(format!("收起（{MOD}\\）"))
                            .on_click(cx.listener(|r, _, _, cx| r.natasha_toggle(cx))),
                    ),
            );
        let panel = panel.text_selection_scope(Pane::Hers.scope(cx));
        div().flex().flex_none().h_full().child(line).child(panel)
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keys_follow(window, cx);
        voice::frame();
        self.wiki_src_input(window, cx);
        let t = theme::tokens(window);
        let view_w = theme::unpx(window.viewport_size().width);
        let lay = layout(view_w);
        // 剛縮成窄視窗（或一開就是窄的）：Natasha 欄會蓋住一半內文，先收起來，要用再按開
        if lay == Layout::Narrow && (self.view_w == 0. || layout(self.view_w) != Layout::Narrow) {
            self.natasha_open = false;
        }
        self.view_w = view_w;
        self.view_h = theme::unpx(window.viewport_size().height);
        // 右欄並排（擠窄內容）還是浮在上面：寬的、或中寬但還有 1000 寬時並排，不蓋住 Wiki 的搜尋框和右欄
        let dock = lay == Layout::Wide || view_w >= DOCK_MIN_W;
        // 主選單收起來：跟中寬一樣只剩圖示
        let can_fold = lay == Layout::Wide;
        let lay = if can_fold && split::folded(split::SIDEBAR.key) {
            Layout::Mid
        } else {
            lay
        };

        // Mac：標題列跟工具列合成一條（左邊讓紅綠燈）；Windows：gpui-kit 預設的標題列（右邊最小化、放大、關閉）
        let bar = TitleBar::new()
            .bg(rgb(t.panel))
            .border_color(rgb(t.line))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(lay == Layout::Narrow, |d| {
                        d.child(
                            Button::new("drawer")
                                .ghost()
                                .small()
                                .icon(IconName::Menu)
                                .tooltip("側欄")
                                .on_click(cx.listener(|r, _, _, cx| {
                                    r.drawer_open = !r.drawer_open;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(can_fold, |d| {
                        d.child(split::fold_button(split::SIDEBAR.key, "主選單", cx))
                    })
                    .child(div().text_color(rgb(t.fg)).child("Nook")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pr(px(8.))
                    .children(
                        (self.settings.ready)
                            .then(|| settings::restart_button("restart", self.chat_ended)),
                    )
                    .child(
                        Button::new("natasha-toggle")
                            .ghost()
                            .small()
                            .icon(IconName::PanelRight)
                            .tooltip(format!("Natasha 欄（{MOD}\\）"))
                            .on_click(cx.listener(|r, _, _, cx| r.natasha_toggle(cx))),
                    ),
            );

        // 原生 webview 蓋在 gpui 上面：被浮動的右欄蓋住的那段切掉，抽屜打開時整個藏起來
        // shortcut: gpui 的提示、選單碰到頁面會被蓋住；之後有浮在上面的東西再照 herdr-app 的 covers 做
        let in_library = self.section == Section::Library;
        let in_hot = self.section == Section::Hot;
        let in_media = self.section == Section::Media;
        if in_media {
            self.media_prepare(window, cx);
        }
        if in_hot {
            self.hot_input(window, cx);
        }
        let full = self.media_full() || self.read_full(window);
        self.ink_prepare(full);
        let in_wiki = self.section == Section::Wiki;
        self.local_moved(window, cx);
        let wiki_bar = (in_wiki && self.api.is_some() && !self.wiki_local())
            .then(|| self.wiki_bar(t, window, cx));
        let in_catalog = in_library && self.catalog.shown && self.api.is_some();
        let catalog_bar = (in_catalog && self.mine.is_none() && self.reading.is_none())
            .then(|| self.catalog_bar(window, cx));
        self.curation_visible(catalog_bar.is_some(), cx);
        let shelf_bar = (in_library
            && !in_catalog
            && self.wiki_src.tab.is_none()
            && self.mine.is_none()
            && self.reading.is_none()
            && matches!(self.shelf, Shelf::Ready(_)))
        .then(|| self.shelf_bar(window, cx));
        let media_bar = (in_media && self.api.is_some() && self.on_episodes())
            .then(|| self.media_bar(window, cx));
        let mine_bar = (in_library && self.reading.is_none())
            .then(|| self.mine_bar(window, cx))
            .flatten();
        // 側欄點 Natasha：中間整塊是她，右欄不另外開
        let room = view_w
            - 64.
            - match lay {
                Layout::Wide => self.pane_w(&split::SIDEBAR),
                Layout::Mid => 56.,
                Layout::Narrow => 0.,
            };
        self.teacher_prepare(window, cx);
        self.hand_prepare(window, cx);
        self.deep_prepare(window);
        if self.section == Section::Chip {
            self.chip_prepare(window, cx);
        }
        if self.section == Section::Llm {
            self.llm_prepare(window, cx);
        }
        let open = if self.in_lesson() {
            self.classroom.ask_natasha
        } else {
            self.natasha_open
        };
        let side = open && self.section != Section::Natasha && !full;
        // 收起時右緣留一條窄邊放她的小頭像，點了打開；窄視窗不留（#1196）
        let strip = !open && self.section != Section::Natasha && !full && lay != Layout::Narrow;
        let natasha_w = self.pane_w(&split::NATASHA);
        self.main_w = room
            - if side && dock { natasha_w } else { 0. }
            - if strip { natasha::STRIP_W } else { 0. };
        self.local_prepare(cx);
        self.ink.room = match (
            self.in_lesson() && !self.classroom.ask_natasha,
            side && !dock,
        ) {
            // 上課：夠寬分兩欄才放大，板子換掉左邊那欄
            (true, _) if self.main_w < lesson::TWO_W => 0.,
            (_, true) => self.main_w - natasha_w,
            _ if self.section == Section::Natasha => self.main_w * 0.55,
            _ => self.main_w,
        };
        let ink_big = (self.ink_big_view(natasha::With::Natasha, t, cx)).map(|d| d.p(px(14.)));
        let inked = ink_big.is_some();
        let (ink_page, ink_over) = match self.section {
            Section::Natasha => (ink_big, None),
            _ => (None, ink_big),
        };
        let natasha_page = (self.section == Section::Natasha).then(|| {
            let whole = self.main_w + 64.;
            let w = if inked { whole * 0.45 } else { whole };
            let body = self.natasha_body(w, t, window, cx);
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .flex()
                .when(!inked, |d| d.flex_col())
                .children(ink_page.map(|b| b.w(px(whole - w)).flex_none()))
                .child(body)
                .child(
                    div().absolute().top(px(8.)).right(px(8.)).child(
                        Button::new("natasha-unzoom")
                            .ghost()
                            .small()
                            .icon(IconName::Minimize)
                            .tooltip(format!("縮回{}（Esc）", self.natasha_from.title()))
                            .on_click(cx.listener(|r, _, _, cx| r.natasha_unzoom(cx))),
                    ),
                )
        });
        let natasha_strip = strip.then(|| self.natasha_strip(t, cx));
        let natasha_panel = side.then(|| self.natasha_panel(t, window, cx));
        if natasha_page.is_none() && natasha_panel.is_none() {
            self.natasha_hidden();
        }
        // 離開本機 Wiki、收起 Natasha 欄：本機在念的也停
        if !(side && self.on_local()) {
            self.local_hush(cx);
        }
        let podcasts = self.podcasts_view(t, window, cx);
        let anna = self.anna_view(t, window, cx);
        let upload = self.upload_view(t, cx);
        let hover = t.hover;
        let wiki_queue = self.wiki_queue_view(t, window, cx);
        let palette = self.palette_view(t, window, cx);
        let whats_new = self.whats_new_view(t, window, cx);
        let big_fig = bigfig::view(cx);
        let report = self
            .hot
            .as_ref()
            .and_then(|h| h.report.as_ref())
            .filter(|_| in_hot);
        let video = self.hot.as_ref().and_then(|h| h.video.as_ref());
        // 抽屜或播客設定蓋在上面時，原生網頁（閱讀器、報告、影片）收起來，不然會蓋過 gpui 畫的
        let covered = (lay == Layout::Narrow && self.drawer_open)
            || podcasts.is_some()
            || anna.is_some()
            || upload.is_some()
            || ink_over.is_some()
            || wiki_queue.is_some()
            || palette.is_some()
            || whats_new.is_some()
            || big_fig.is_some();
        if self.section != Section::Classroom {
            self.classroom.anim = None;
        }
        let anim = self.anim_view(covered, cx);
        let show_video = in_hot && video.is_some_and(|v| !v.blocked) && !covered;
        let show_web = ((in_library && self.reading.as_ref().is_some_and(|b| b.status.is_none()))
            || report.is_some_and(|r| r.status.is_none()))
            && !covered
            && !show_video;
        let right_edge = (side && !dock).then(|| window.viewport_size().width - px(natasha_w));
        if !show_web {
            if let Some(page) = self.web.borrow().as_ref() {
                page.place(None);
            }
        }
        if let Some(v) = video.filter(|_| !show_video) {
            if let Some(page) = v.page.borrow().as_ref() {
                page.place(None);
            }
        }
        let video = video.filter(|_| in_hot);
        let slot = match video.filter(|_| show_video) {
            Some(v) => v.page.clone(),
            None => self.web.clone(),
        };
        let center = div()
            .capture_any_mouse_down(|e, window, cx| Pane::Main.press(e, window, cx))
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(if full { 8. } else { 14. }))
            .map(|d| {
                if self.section == Section::Natasha {
                    // 她站滿整頁，不留邊
                    d
                } else if full {
                    d.p(px(12.))
                } else if show_web {
                    // 書、報告鋪滿到邊（下面的 -20），只有標題那排留邊
                    d.px(px(20.)).pt(px(14.))
                } else {
                    // 清單捲到視窗底，下面不留一條空；影片、播放器不貼邊
                    let page = video.is_some() || in_media && self.media_playing();
                    d.px(px(32.))
                        .pt(px(24.))
                        .pb(px(if page { 24. } else { 0. }))
                }
            })
            .map(|d| match (&self.reading, in_library) {
                (Some(book), true) => d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            Button::new("back")
                                .ghost()
                                .small()
                                .icon(IconName::ArrowLeft)
                                .tooltip(if self.book_from.is_some() {
                                    "返回"
                                } else {
                                    "回館藏"
                                })
                                .on_click(cx.listener(|r, _, window, cx| {
                                    if r.read_full(window) {
                                        window.toggle_fullscreen();
                                    }
                                    r.close_book(cx)
                                })),
                        )
                        .child(
                            div()
                                .text_size(tx(18.))
                                .truncate()
                                // 旁邊有話要說時留一半給它（它自己折行），書名不會被擠到看不見
                                .when(
                                    book.status.as_deref() == Some(OPENING)
                                        || book.notice.is_some(),
                                    |d| d.flex_none().max_w(gpui_kit::relative(0.5)),
                                )
                                .child(book.title.clone()),
                        )
                        .children((book.status.clone()).filter(|s| s == OPENING).map(|s| {
                            match self.late("book", t, cx, Self::reopen_page) {
                                Some(d) => d.min_w_0(),
                                None => div().min_w_0().text_color(rgb(t.muted)).child(s),
                            }
                        }))
                        .children(
                            book.notice
                                .clone()
                                .map(|s| div().min_w_0().text_color(rgb(t.warn)).child(s)),
                        ),
                ),
                _ if self.section == Section::Natasha => d,
                // 開了一集：播放器自己畫標題列
                _ if in_media && self.media_playing() => d,
                _ if video.is_some() => {
                    let v = video.expect("剛看過");
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new("video-back")
                                    .ghost()
                                    .small()
                                    .icon(IconName::ArrowLeft)
                                    .tooltip("回影片清單")
                                    .on_click(cx.listener(|r, _, _, cx| r.close_video(cx))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(tx(18.))
                                    .truncate()
                                    .child(v.title.clone()),
                            )
                            .children(self.video_queue_bar(t, cx))
                            .child({
                                let (label, tip, on) = self.video_notes_btn();
                                Button::new("video-notes-ask")
                                    .ghost()
                                    .small()
                                    .label(label)
                                    .tooltip(tip)
                                    .disabled(!on)
                                    .on_click(cx.listener(|r, _, _, cx| r.natasha_notes(cx)))
                            })
                            .child(
                                Button::new("video-ask")
                                    .ghost()
                                    .small()
                                    .label("問這支影片")
                                    .tooltip(
                                        "問 Natasha，例如：這段在講什麼？會帶著現在播到的那段字幕",
                                    )
                                    .on_click(
                                        cx.listener(|r, _, w, cx| r.natasha_ask_video(w, cx)),
                                    ),
                            )
                            .child(
                                Button::new("video-glow")
                                    .ghost()
                                    .small()
                                    .label(if self.video_glow() {
                                        "背光：開"
                                    } else {
                                        "背光：關"
                                    })
                                    .tooltip("影片四周的光，顏色跟著畫面換")
                                    .on_click(cx.listener(|r, _, _, cx| r.toggle_glow(cx))),
                            )
                            .child(
                                Button::new("video-outside")
                                    .ghost()
                                    .small()
                                    .icon(IconName::ExternalLink)
                                    .label("用瀏覽器開")
                                    .on_click(cx.listener(|r, _, _, cx| r.video_outside(cx))),
                            ),
                    )
                    .when(v.blocked, |d| {
                        d.child(
                            div()
                                .text_color(rgb(t.warn))
                                .child("這部不能在 App 裡播，請用瀏覽器開"),
                        )
                    })
                }
                _ if report.is_some() => {
                    let rep = report.expect("剛看過");
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new("report-back")
                                    .ghost()
                                    .small()
                                    .icon(IconName::ArrowLeft)
                                    .tooltip("回報告清單")
                                    .on_click(cx.listener(|r, _, _, cx| {
                                        r.close_report();
                                        if let Some(h) = r.hot.as_mut() {
                                            h.save();
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(tx(18.))
                                    .truncate()
                                    .child(rep.title.clone()),
                            )
                            .child(
                                Button::new("report-reload")
                                    .ghost()
                                    .small()
                                    .icon(IconName::RefreshCw)
                                    .tooltip("重新載入")
                                    .accessibility_label("重新載入報告")
                                    .on_click(cx.listener(|r, _, _, cx| r.reload_report(cx))),
                            )
                            .children(rep.status.clone().map(|s| {
                                (s == OPENING)
                                    .then(|| self.late("report", t, cx, Self::reload_report))
                                    .flatten()
                                    .unwrap_or_else(|| div().text_color(rgb(t.muted)).child(s))
                            })),
                    )
                }
                // 上課時只留課名那一行
                _ if self.section == Section::Classroom && self.classroom.seat.is_some() => d,
                _ => d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(16.))
                        .child(
                            div()
                                .text_size(tx(22.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(self.face().title()),
                        )
                        .when_some(
                            self.hot.as_ref().filter(|_| in_hot && self.api.is_some()),
                            |d, h| d.w_full().gap(px(8.)).children(self.hot_bar(h, t, cx)),
                        )
                        .when(in_wiki, |d| d.child(self.local_tabs(t, cx)))
                        .when_some(wiki_bar, |d, bar| d.w_full().gap(px(8.)).children(bar))
                        .when(in_media && self.api.is_some(), |d| {
                            d.w_full()
                                .child(self.study_tabs(t, cx))
                                .when(!self.on_episodes(), |d| {
                                    d.child(div().flex_1()).child(Self::podcasts_button(cx))
                                })
                        })
                        .when(in_library, |d| {
                            let mine = self.mine.is_some();
                            let src = self.wiki_src.tab;
                            let signed = self.api.is_some();
                            d.child(
                                ui::well(t)
                                    .child(
                                        ui::tab(
                                            "tab-shelf",
                                            "書架",
                                            !mine && !in_catalog && src.is_none(),
                                            t,
                                        )
                                        .on_click(
                                            cx.listener(|r, _, _, cx| r.show_mine(false, cx)),
                                        ),
                                    )
                                    // Wiki 的另外幾種來源：GitHub repo、網站（#769），這台電腦的文件（#921）。
                                    // 沒登入只有看得到這台電腦的那兩種
                                    .children(
                                        [
                                            ("repo", nook_core::wiki_sources::tab_label("repo")),
                                            ("site", nook_core::wiki_sources::tab_label("site")),
                                            ("doc", "文件"),
                                        ]
                                        .into_iter()
                                        .filter(|(k, _)| signed || *k != "site")
                                        .map(
                                            |(k, label)| {
                                                ui::tab(
                                                    SharedString::from(k),
                                                    label,
                                                    src == Some(k),
                                                    t,
                                                )
                                                .on_click(cx.listener(move |r, _, _, cx| {
                                                    r.show_wiki_src(k, cx)
                                                }))
                                            },
                                        ),
                                    )
                                    .when(signed, |d| {
                                        d.child(
                                            ui::tab(
                                                "tab-catalog",
                                                "圖書館",
                                                !mine && in_catalog,
                                                t,
                                            )
                                            .on_click(
                                                cx.listener(|r, _, _, cx| r.show_catalog(cx)),
                                            ),
                                        )
                                        .child(
                                            ui::tab("tab-mine", "我的劃線", mine, t).on_click(
                                                cx.listener(|r, _, _, cx| r.show_mine(true, cx)),
                                            ),
                                        )
                                    }),
                            )
                        })
                        // 開著 Natasha、視窗窄時放不下：搜尋框那組換到下一行，不要把框壓扁
                        .when_some(
                            shelf_bar.or(catalog_bar).or(mine_bar).or(media_bar),
                            |d, bar| {
                                // 包成一組：不然只有最後一兩顆鈕自己掉下去
                                d.w_full().flex_wrap().child(
                                    (div().flex_grow(1.).flex().items_center().justify_end())
                                        .gap(px(8.))
                                        .children(bar),
                                )
                            },
                        ),
                ),
            })
            // 下載中、打不開：寫在頁面中間，不要只有標題旁一行小字、下面整頁空白
            .when_some(
                (self.reading.as_ref())
                    .filter(|_| in_library)
                    .and_then(|b| {
                        let s = b.status.clone().filter(|s| s != OPENING)?;
                        let again = (!s.starts_with("下載中") || b.stalled)
                            && (b.gone || b.failed.is_some());
                        Some((s, again))
                    }),
                |d, (s, again)| {
                    let wait = s.starts_with("下載中");
                    let (icon, title) = if wait {
                        (Lucide::Download, "正在下載這本書")
                    } else {
                        (Lucide::CloudOff, "這本書打不開")
                    };
                    d.child(ui::empty(icon, title, Some(s), t).when(again, |d| {
                        d.child(
                            Button::new("reader-again")
                                .small()
                                .label("再試一次")
                                .on_click(cx.listener(|r, _, _, cx| r.reopen_page(cx))),
                        )
                    }))
                },
            )
            .when(in_library && self.reading.is_none(), |d| match &self.mine {
                Some(m) => d.child(ui::enter("in-mine", self.mine_view(m, t, cx))),
                None if in_catalog => d.child(ui::enter("in-cat", self.catalog_view(t, cx))),
                None if self.wiki_src.tab.is_some() => {
                    d.child(ui::enter("in-src", self.wiki_src_view(t, cx)))
                }
                // 檔案拖進書架：選好，還要按「上傳」才會讀
                None => d
                    .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(rgb(hover)))
                    .on_drop(cx.listener(|r, p: &ExternalPaths, window, cx| {
                        r.upload_take(p.paths(), window, cx)
                    }))
                    .child(ui::enter("in-shelf", self.shelf_view(t, cx))),
            })
            .when(in_hot && report.is_none() && video.is_none(), |d| {
                d.child(ui::enter("in-hot", self.hot_view(t, cx)))
            })
            .when(in_media, |d| {
                d.child(ui::enter("in-media", self.media_view(t, cx)))
            })
            .when(in_wiki, |d| d.child(self.wiki_view(t, cx)))
            .when(self.section == Section::Classroom, |d| {
                d.child(ui::enter("in-class", self.classroom_view(t, window, cx)))
            })
            .when(self.section == Section::Chip, |d| {
                d.child(ui::enter("in-chip", self.chip_view(t, cx)))
            })
            .when(self.section == Section::Llm, |d| {
                d.child(ui::enter("in-llm", self.llm_view(t, cx)))
            })
            .when(self.section == Section::Settings, |d| {
                d.child(ui::enter("in-set", self.settings_view(t, cx)))
            })
            .when_some(natasha_page, |d, b| d.child(b))
            .when(show_web || show_video, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .when(show_web && !full, |d| d.mx(px(-20.)))
                        .child(
                            canvas(
                                |_, _, _| {},
                                move |mut b, _, _, _| {
                                    if let Some(r) = right_edge {
                                        b.size.width = b.size.width.min(r - b.origin.x);
                                    }
                                    if let Some(page) = slot.borrow().as_ref() {
                                        page.place(Some(b));
                                    }
                                },
                            )
                            .size_full(),
                        ),
                )
            })
            .when(show_video, |d| d.children(self.video_notes(t, cx)))
            // 放大的手寫板蓋住這一頁，右邊的對話照樣看得到
            .relative()
            .children(ink_over.map(|b| {
                b.absolute()
                    .inset_0()
                    .when(side && !dock, |d| d.right(px(natasha_w)))
                    .bg(rgb(t.bg))
                    .occlude()
            }));

        // 蓋在內容上面的東西（中、窄的右欄，窄的抽屜）
        // 擋住底下的：按在浮著的欄上，不能也算按在內文上
        let overlay = |d: gpui_kit::Div| d.absolute().top_0().bottom_0().shadow_lg().occlude();

        div()
            .track_focus(&self.focus)
            .map(|d| self.shapes_follow(d, cx))
            // 按住說話的鍵先攔（輸入框有焦點也算）
            .capture_key_down(cx.listener(|r, ev: &gpui_kit::KeyDownEvent, window, cx| {
                if bigfig::key(ev, cx)
                    || r.anim_key(ev, cx)
                    || r.whats_new_key(ev, window, cx)
                    || r.wiki_queue_key(ev, cx)
                    || r.upload_key(ev, cx)
                    || r.natasha_key_down(ev, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .capture_key_up(cx.listener(|r, ev: &gpui_kit::KeyUpEvent, _, cx| {
                if r.natasha_key_up(ev, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_any_mouse_up(cx.listener(Self::ask_pick_up))
            .on_key_down(cx.listener(|r, ev: &gpui_kit::KeyDownEvent, window, cx| {
                if r.natasha_zoom_key(ev, cx)
                    || r.ask_pick_key(ev, window, cx)
                    || r.words_key(ev, window, cx)
                {
                    return cx.stop_propagation();
                }
                r.media_key(ev, window, cx);
                r.lesson_key(ev, window, cx);
                r.chip_key(ev, window, cx);
                r.wiki_key(ev, window, cx);
            }))
            .on_action(cx.listener(|r, _: &ShowLibrary, w, cx| {
                r.above_log(w, cx, |r, _, cx| r.go(Section::Library, cx))
            }))
            .on_action(cx.listener(|r, _: &ShowMedia, w, cx| {
                r.above_log(w, cx, |r, _, cx| r.go(Section::Media, cx))
            }))
            .on_action(cx.listener(|r, _: &ShowWiki, w, cx| {
                r.above_log(w, cx, |r, _, cx| r.go(Section::Wiki, cx))
            }))
            .on_action(cx.listener(|r, _: &ShowHot, w, cx| {
                r.above_log(w, cx, |r, _, cx| r.go(Section::Hot, cx))
            }))
            .on_action(cx.listener(|r, _: &ShowClassroom, w, cx| {
                r.above_log(w, cx, |r, _, cx| r.go(Section::Classroom, cx))
            }))
            .on_action(cx.listener(|r, _: &ShowChip, w, cx| {
                r.above_log(w, cx, |r, _, cx| r.visit(Section::Chip, cx))
            }))
            .on_action(cx.listener(|r, _: &ShowLlm, w, cx| {
                r.above_log(w, cx, |r, _, cx| r.visit(Section::Llm, cx))
            }))
            .on_action(cx.listener(|r, _: &ShowSettings, w, cx| {
                r.above_log(w, cx, |r, _, cx| r.go(Section::Settings, cx))
            }))
            .on_action(cx.listener(|r, _: &ZoomIn, w, cx| r.set_look(|l| l.zoom_by(1), w, cx)))
            .on_action(cx.listener(|r, _: &ZoomOut, w, cx| r.set_look(|l| l.zoom_by(-1), w, cx)))
            .on_action(cx.listener(|r, _: &ZoomReset, w, cx| r.set_look(|l| l.zoom = 100, w, cx)))
            .on_action(cx.listener(|r, _: &ToggleNatasha, w, cx| {
                r.above_log(w, cx, |r, _, cx| r.natasha_toggle(cx))
            }))
            .on_action(cx.listener(|r, _: &ZoomNatasha, w, cx| {
                r.above_log(w, cx, |r, _, cx| r.natasha_go(cx))
            }))
            .on_action(cx.listener(|r, _: &OpenPalette, w, cx| {
                r.above_log(w, cx, |r, w, cx| r.palette_toggle(w, cx))
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(t.bg))
            .text_color(rgb(t.fg))
            .text_size(tx(14.))
            .child(bar)
            .children(self.links_banner(t, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(lay != Layout::Narrow && !full, |d| {
                        d.child(ui::apart(
                            "pick-sidebar",
                            self.sidebar(t, lay == Layout::Mid, cx),
                        ))
                    })
                    .when(lay == Layout::Wide && !full, |d| {
                        d.child(self.splitter(&split::SIDEBAR, t, cx))
                    })
                    // 反白只在按下去的那一欄裡：從內容拖出去不會連側欄的字一起選
                    .child(ui::apart(
                        "pick-main",
                        center.text_selection_scope(Pane::Main.scope(cx)),
                    ))
                    .children(natasha_strip)
                    .when_some(natasha_panel, |d, panel| {
                        if dock {
                            d.child(panel)
                        } else {
                            d.child(overlay(div()).right_0().child(panel))
                        }
                    })
                    .when(lay == Layout::Narrow && self.drawer_open, |d| {
                        d.child(crate::ui::scrim(
                            "drawer-scrim",
                            cx.listener(|r, _, _, cx| {
                                r.drawer_open = false;
                                cx.notify();
                            }),
                        ))
                        .child(overlay(div()).left_0().child(self.sidebar(t, false, cx)))
                    })
                    .children(self.split_watch(cx))
                    .children(self.ask_pick_view(t, cx))
                    .children(self.words_float(t, window, cx))
                    .children(anim)
                    .children(podcasts.map(|d| ui::apart("pick-podcasts", d)))
                    .children(anna.map(|d| ui::apart("pick-anna", d)))
                    .children(upload.map(|d| ui::apart("pick-upload", d)))
                    .children(wiki_queue.map(|d| ui::apart("pick-wiki-queue", d)))
                    .children(palette.map(|d| ui::apart("pick-palette", d)))
                    .children(whats_new.map(|d| ui::apart("pick-whats-new", d)))
                    .children(big_fig),
            )
    }
}

fn main() {
    // 截圖用：固定大小、不搶焦點
    let fixed = std::env::var("NOOK_WINDOW").ok().and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some(size(
            gpui_kit::px(w.parse().ok()?),
            gpui_kit::px(h.parse().ok()?),
        ))
    });
    // 剛裝好時這個資料夾還沒有：先建，不然第一次開記不住外觀、上次那頁、看過哪版
    if let Ok(d) = nook_core::cache::default_dir() {
        let _ = d.parent().map(std::fs::create_dir_all);
    }
    let app = gpui_kit::application().with_assets(icons::Assets);
    // Mac：視窗關了 App 還在，點 Dock 圖示要重開一個
    app.on_reopen(move |cx| {
        if cx.windows().is_empty() {
            if update::ready() {
                return swap::by_hand(None, false, cx);
            }
            open_main(fixed, cx);
            cx.activate(true);
        }
    });
    app.run(move |cx: &mut App| {
        if let Some(app) = update::better() {
            return swap::by_hand(Some(app), false, cx);
        }
        gpui_kit::init(cx);
        swap::start(cx);
        gpui_kit::component::set_locale("zh-TW");
        // 系統通知要知道是哪個 App；點了通知就把視窗叫出來、切到熱門
        cx.set_app_identity("org.quarktech.nook", "Nook");
        cx.on_system_notification_response(move |_, cx| {
            if cx.windows().is_empty() {
                cx.default_global::<Opening>().hot = true;
                open_main(fixed, cx);
            } else {
                show_hot(cx);
            }
            cx.activate(true);
        });
        cx.bind_keys([
            KeyBinding::new(k!("q"), Quit, None),
            KeyBinding::new(k!("1"), ShowLibrary, None),
            KeyBinding::new(k!("2"), ShowMedia, None),
            KeyBinding::new(k!("3"), ShowWiki, None),
            KeyBinding::new(k!("4"), ShowHot, None),
            KeyBinding::new(k!("5"), ShowClassroom, None),
            KeyBinding::new(k!("6"), ShowChip, None),
            KeyBinding::new(k!("7"), ShowLlm, None),
            KeyBinding::new(k!(","), ShowSettings, None),
            KeyBinding::new(k!("\\"), ToggleNatasha, None),
            // 同一個鍵：有的鍵盤配置送的是 shift-\，有的是 |
            KeyBinding::new(k!("shift-\\"), ZoomNatasha, None),
            KeyBinding::new(k!("|"), ZoomNatasha, None),
            KeyBinding::new(k!("="), ZoomIn, None),
            KeyBinding::new(k!("+"), ZoomIn, None),
            KeyBinding::new(k!("-"), ZoomOut, None),
            KeyBinding::new(k!("0"), ZoomReset, None),
            KeyBinding::new(k!("k"), OpenPalette, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        // Mac 的選單列（Windows 的 GPUI 收下不畫，靠快捷鍵）；Mac 會把第一個選單換成 App 名稱
        cx.set_menus([
            Menu::new("Nook").items([
                MenuItem::action("設定…", ShowSettings),
                MenuItem::separator(),
                MenuItem::action("結束 Nook", Quit),
            ]),
            Menu::new("顯示").items([
                MenuItem::action("館藏", ShowLibrary),
                MenuItem::action("影音", ShowMedia),
                MenuItem::action("Wiki", ShowWiki),
                MenuItem::action("熱門", ShowHot),
                MenuItem::action("教室", ShowClassroom),
                MenuItem::action("晶片", ShowChip),
                MenuItem::action("LLM", ShowLlm),
                MenuItem::separator(),
                MenuItem::action("放大", ZoomIn),
                MenuItem::action("縮小", ZoomOut),
                MenuItem::action("實際大小", ZoomReset),
            ]),
        ]);
        let back = swap::Back::from_args(std::env::args());
        cx.default_global::<Opening>().by_itself = back;
        open_main(fixed, cx);
        // Windows：關掉最後一個視窗就結束（Mac 照慣例留在 Dock，點了由 on_reopen 重開）
        if !cfg!(target_os = "macos") {
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
        }
        if fixed.is_none() && !back.behind {
            cx.activate(true);
        }
    });
}

/// 視窗下一輪才真的開好，這段時間 `cx.windows()` 還是空的
#[derive(Default)]
struct Opening {
    /// 正在開：又點一次 Dock 或通知不再開第二個
    on: bool,
    /// 點通知叫出來的：開好後切到熱門
    hot: bool,
    /// 自己重開成新版的
    by_itself: swap::Back,
}
impl gpui_kit::Global for Opening {}

fn show_hot(cx: &mut App) {
    if let Some(w) = cx.windows().first() {
        let _ = w.update(cx, |_, window, cx| {
            window.activate_window();
            window.dispatch_action(Box::new(ShowHot), cx);
        });
    }
}

fn open_main(fixed: Option<Size<Pixels>>, cx: &mut App) {
    if std::mem::replace(&mut cx.default_global::<Opening>().on, true) {
        return;
    }
    let bounds = Bounds::centered(
        None,
        fixed.unwrap_or(size(gpui_kit::px(1400.), gpui_kit::px(900.))),
        cx,
    );
    let behind = cx.default_global::<Opening>().by_itself.behind;
    let last = last::window(cx).filter(|_| fixed.is_none());
    let open = gpui_kit::open_window(
        WindowOptions {
            // 照上次關掉時的大小、位置；第一次開就最大化（bounds 是還原後的大小）
            window_bounds: Some(match (fixed, last) {
                (Some(_), _) => WindowBounds::Windowed(bounds),
                (None, Some((_, b))) => b,
                (None, None) => WindowBounds::Maximized(bounds),
            }),
            display_id: last.map(|(d, _)| d),
            titlebar: Some(TitlebarOptions {
                title: Some("Nook".into()),
                ..TitleBar::title_bar_options()
            }),
            window_min_size: Some(size(gpui_kit::px(480.), gpui_kit::px(360.))),
            // 截圖用的固定視窗浮在最上層、不拿焦點：Mac 的 gpui 視窗被擋住就不重畫，背景載入的東西截不到
            kind: if fixed.is_some() {
                WindowKind::PopUp
            } else {
                WindowKind::Normal
            },
            focus: fixed.is_none() && !behind,
            ..TitleBar::window_options()
        },
        cx,
        |window, cx| cx.new(|cx| Root::new(window, cx)),
    );
    // 視窗是非同步開的：不接住就取消，開不了照舊當掉說原因
    cx.spawn(async move |cx| {
        let _opened = open.await.expect("開不了視窗");
        #[cfg(target_os = "macos")]
        if fixed.is_some() {
            let _ = _opened.0.update(cx, |_, window, _| pass_through(window));
        }
        cx.update(|cx| {
            if std::mem::take(cx.default_global::<Opening>()).hot {
                show_hot(cx);
            }
        });
    })
    .detach();
}

/// 測試用：`NOOK_INPUT="w8 k:down k:right c:400,200"` 開 App 後照順序送按鍵、點擊（每步隔 1.2 秒），
/// 走跟真的鍵盤滑鼠同一條派送路（截圖用的固定視窗不拿焦點，外面送的點擊、按鍵進不來）。
/// 步驟：`w<秒>` 等、`k:<鍵>`（gpui 寫法，例如 `shift-down`）、`c:x,y` 點、`dc:x,y` 點兩下、`sc:x,y` Shift＋點、
/// `rc:x,y` 右鍵、`mv:x,y` 只移過去（截滑過才出的按鈕）、`d:x1,y1,x2,y2` 按住拖、`sd:…` Shift＋拖、`md:x,y`／`mm:x,y`／`mu:x,y` 分開按下、按著移、放開、`wh:x,y,dy` 在那裡轉滾輪（dy 負的往下）；座標是視窗裡的點。
/// `say:<字>` 跟 Natasha 說一句（不能有空白；附著的圖一起送）、`pic:<檔>` 附一張圖、`shot:<png 路徑>` 截這個視窗（見 [`shot`]）、`quit` 離開 App：
/// `NOOK_OPEN=chip NOOK_INPUT="w8 shot:/tmp/chip.png quit"` 開到那頁、截圖、離開（scripts/shots.sh 用）
#[cfg(debug_assertions)]
impl Root {
    fn debug_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::{
            Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
            PlatformInput, ScrollDelta, ScrollEvent,
        };
        let Ok(script) = std::env::var("NOOK_INPUT") else {
            return;
        };
        let at =
            |s: &str| -> Vec<f32> { s.split(',').filter_map(|v| v.trim().parse().ok()).collect() };
        let pt = |x: f32, y: f32| gpui_kit::point(gpui_kit::px(x), gpui_kit::px(y));
        cx.spawn_in(window, async move |this, cx| {
            for step in script.split_whitespace() {
                let wait = step
                    .strip_prefix('w')
                    .and_then(|n| n.parse::<f32>().ok())
                    .unwrap_or(1.2);
                cx.background_executor()
                    .timer(std::time::Duration::from_secs_f32(wait))
                    .await;
                let step = step.to_owned();
                // 只拿視窗、不先借 Root：派送的事件會再進 Root
                let rest = cx.update(|window, cx| {
                    // 按下之後的（移動、放開）下面一個一個送，跟真的滑鼠一樣
                    let mut rest = Vec::new();
                    let (kind, arg) = step.split_once(':').unwrap_or((step.as_str(), ""));
                    let p = at(arg);
                    let click = |window: &mut Window,
                                 cx: &mut gpui_kit::App,
                                 b: MouseButton,
                                 shift: bool,
                                 x: f32,
                                 y: f32,
                                 n: usize| {
                        let modifiers = Modifiers {
                            shift,
                            ..Default::default()
                        };
                        let position = pt(x, y);
                        window.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position,
                                pressed_button: None,
                                modifiers,
                            }),
                            cx,
                        );
                        window.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: b,
                                position,
                                modifiers,
                                click_count: n,
                                first_mouse: false,
                            }),
                            cx,
                        );
                        PlatformInput::MouseUp(MouseUpEvent {
                            button: b,
                            position,
                            modifiers,
                            click_count: n,
                        })
                    };
                    match (kind, p.as_slice()) {
                        ("k", _) => {
                            if let Ok(k) =
                                Keystroke::parse(Box::leak(arg.to_owned().into_boxed_str()))
                            {
                                window.dispatch_keystroke(k, cx);
                            }
                        }
                        // 印出反白到的字（⌘C 會貼出來的），不動剪貼簿
                        ("sel", _) => {
                            let t = gpui_kit::base::TextSelection::selected_text(window, cx);
                            // 焦點不在 App 裡時按 ⌘C 沒人接
                            let copy = gpui_kit::component::input::Copy;
                            let heard = window.is_action_available(&copy, cx);
                            eprintln!("nook: SEL {t:?} copy={heard}");
                        }
                        ("c", [x, y]) => {
                            rest.push(click(window, cx, MouseButton::Left, false, *x, *y, 1))
                        }
                        ("sc", [x, y]) => {
                            rest.push(click(window, cx, MouseButton::Left, true, *x, *y, 1))
                        }
                        ("dc", [x, y]) => {
                            let up = click(window, cx, MouseButton::Left, false, *x, *y, 1);
                            window.dispatch_event(up, cx);
                            rest.push(click(window, cx, MouseButton::Left, false, *x, *y, 2))
                        }
                        ("rc", [x, y]) => {
                            rest.push(click(window, cx, MouseButton::Right, false, *x, *y, 1))
                        }
                        // 按下、放開分兩步（中間隔一幀）：InteractiveText 這種要畫過一次才收放開
                        ("md", [x, y]) => {
                            for e in [
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position: pt(*x, *y),
                                    pressed_button: None,
                                    modifiers: Modifiers::default(),
                                }),
                                PlatformInput::MouseDown(MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: pt(*x, *y),
                                    modifiers: Modifiers::default(),
                                    click_count: 1,
                                    first_mouse: false,
                                }),
                            ] {
                                window.dispatch_event(e, cx);
                            }
                        }
                        // 按著左鍵移過去（md、mm、mu 分三步：分隔線這種按下後才開始聽移動的）
                        ("mm", [x, y]) => {
                            window.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position: pt(*x, *y),
                                    pressed_button: Some(MouseButton::Left),
                                    modifiers: Modifiers::default(),
                                }),
                                cx,
                            );
                        }
                        // 只把滑鼠移過去：截滑過才出的按鈕
                        ("mv", [x, y]) => {
                            window.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position: pt(*x, *y),
                                    pressed_button: None,
                                    modifiers: Modifiers::default(),
                                }),
                                cx,
                            );
                            window.refresh();
                        }
                        // 滾輪：dy 負的往下捲（單位點）
                        ("wh", [x, y, dy]) => {
                            window.dispatch_event(
                                PlatformInput::Scroll(ScrollEvent {
                                    position: pt(*x, *y),
                                    delta: ScrollDelta::Pixels(pt(0., *dy)),
                                    ..Default::default()
                                }),
                                cx,
                            );
                        }
                        ("mu", [x, y]) => {
                            window.dispatch_event(
                                PlatformInput::MouseUp(MouseUpEvent {
                                    button: MouseButton::Left,
                                    position: pt(*x, *y),
                                    modifiers: Modifiers::default(),
                                    click_count: 1,
                                }),
                                cx,
                            );
                        }
                        ("d" | "sd", [x1, y1, x2, y2]) => {
                            let m = Modifiers {
                                shift: kind == "sd",
                                ..Default::default()
                            };
                            let (a, b) = (pt(*x1, *y1), pt(*x2, *y2));
                            // 先移過去：按下時視窗才知道按在誰上面（不然還是上一步的位置）
                            window.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position: a,
                                    pressed_button: None,
                                    modifiers: m,
                                }),
                                cx,
                            );
                            window.dispatch_event(
                                PlatformInput::MouseDown(MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: a,
                                    modifiers: m,
                                    click_count: 1,
                                    first_mouse: false,
                                }),
                                cx,
                            );
                            for i in 1..=8 {
                                let t = i as f32 / 8.;
                                let position = pt(x1 + (x2 - x1) * t, y1 + (y2 - y1) * t);
                                rest.push(PlatformInput::MouseMove(MouseMoveEvent {
                                    position,
                                    pressed_button: Some(MouseButton::Left),
                                    modifiers: m,
                                }));
                            }
                            rest.push(PlatformInput::MouseUp(MouseUpEvent {
                                button: MouseButton::Left,
                                position: b,
                                modifiers: m,
                                click_count: 1,
                            }));
                        }
                        ("shot", _) => {
                            shot(window, arg);
                        }
                        // 跟 Natasha 說一句（輸入框收不到送進來的按鍵當字）
                        ("say", _) => {
                            let _ = this.update(cx, |r, cx| {
                                r.natasha_heard(arg.to_owned(), cx);
                            });
                        }
                        // 真的系統按鍵、點擊
                        #[cfg(target_os = "macos")]
                        ("nk" | "nc", _) => web::real_input(kind, arg),
                        ("do", _) => {
                            let _ = this.update(cx, |r, cx| r.trace_do(arg, cx));
                        }
                        // 當作把這些檔（`|` 隔開）拖進書架
                        ("up", _) => {
                            let files: Vec<_> = arg.split('|').map(Into::into).collect();
                            let _ = this.update(cx, |r, cx| r.upload_take(&files, window, cx));
                        }
                        ("pic", _) => {
                            let raw = vec![picture::Raw::File(arg.into())];
                            let _ = this.update(cx, |r, cx| r.natasha_attach(raw, cx));
                        }
                        ("quit", _) => cx.quit(),
                        _ => {}
                    }
                    eprintln!("nook: NOOK_INPUT {step}");
                    window.refresh();
                    rest
                });
                for e in rest.into_iter().flatten() {
                    let _ = cx.update(|window, cx| window.dispatch_event(e, cx));
                }
            }
        })
        .detach();
    }
}

impl Root {
    /// `NOOK_SHOT=<檔.png>`：開 App 後等 `NOOK_SHOT_WAIT` 秒（沒寫是 10，等資料載完）把畫面存成圖就離開，正式版也認；
    /// 配 `NOOK_OPEN` 挑頁。存不成結束碼 1（#822 試裝：沒人登入桌面的 Windows 也存得到）
    fn snap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(file) = std::env::var("NOOK_SHOT") else {
            return;
        };
        // 剛更新完跳的那個會擋住畫面；沒記成看過，下次正常開還是會跳
        self.whats_new.clear();
        let wait = std::env::var("NOOK_SHOT_WAIT").ok();
        let wait = wait.and_then(|s| s.parse().ok()).unwrap_or(10);
        cx.spawn_in(window, async move |_, cx| {
            let ex = cx.background_executor().clone();
            let timer = |ms| ex.timer(std::time::Duration::from_millis(ms));
            timer(u64::saturating_mul(wait, 1000)).await;
            let Ok(done) = cx.update(|window, _| shot(window, &file)) else {
                std::process::exit(1);
            };
            // 20 秒還沒畫出一幀：當作存不成
            for _ in 0..100 {
                match done.try_recv() {
                    Ok(true) => std::process::exit(0),
                    Ok(false) => std::process::exit(1),
                    Err(_) => timer(200).await,
                }
            }
            eprintln!("nook: shot {file} 失敗：20 秒沒有畫出一幀");
            std::process::exit(1);
        })
        .detach();
    }
}

/// 把這個視窗存成圖：存好（true）、存不成（false）從回的那端拿，同時印 `nook: shot <路徑> ok／失敗：原因` 給腳本看。
/// Mac 叫系統的 screencapture；Windows 拿自己畫好的下一幀（內嵌網頁那塊是另外的視窗，會空著）
fn shot(window: &mut Window, file: &str) -> async_channel::Receiver<bool> {
    let (tx, rx) = async_channel::bounded(1);
    let name = file.to_owned();
    save_shot(window, file, move |r| {
        match &r {
            Ok(()) => eprintln!("nook: shot {name} ok"),
            Err(e) => eprintln!("nook: shot {name} 失敗：{e}"),
        }
        let _ = tx.try_send(r.is_ok());
    });
    rx
}

/// gpui 這個視窗的 NSWindow；在主執行緒拿、當場用
#[cfg(target_os = "macos")]
fn ns_window(window: &Window) -> Option<*mut objc2::runtime::AnyObject> {
    use objc2::{msg_send, runtime::AnyObject};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(h) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    let view = h.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: ns_view 是 gpui 這個視窗活著的 NSView；NSView.window 是唯讀屬性
    let w: *mut AnyObject = unsafe { msg_send![view, window] };
    (!w.is_null()).then_some(w)
}

/// 測試的視窗浮在最上層：滑鼠穿過去；`NOOK_GHOST=1` 再淡到看不見。別人正在用這台，不能擋到
#[cfg(target_os = "macos")]
fn pass_through(window: &Window) {
    use objc2::msg_send;
    let Some(w) = ns_window(window) else {
        return;
    };
    // SAFETY: w 是這個視窗活著的 NSWindow（[`ns_window`]），兩個都是主執行緒設的屬性
    unsafe {
        let _: () = msg_send![w, setIgnoresMouseEvents: true];
        if std::env::var_os("NOOK_GHOST").is_some() {
            let _: () = msg_send![w, setAlphaValue: 0.01f64];
        }
    }
}

/// 拿自己視窗的編號叫系統的 screencapture（-o 不要陰影、-x 不出聲），等它存好才回
#[cfg(target_os = "macos")]
fn save_shot(window: &mut Window, file: &str, done: impl FnOnce(Result<(), String>)) {
    use objc2::msg_send;
    let Some(w) = ns_window(window) else {
        return done(Err("拿不到視窗".into()));
    };
    // SAFETY: w 是這個視窗活著的 NSWindow（[`ns_window`]）；windowNumber 是唯讀屬性
    let num: isize = unsafe { msg_send![w, windowNumber] };
    let start = std::time::SystemTime::now();
    done(
        match std::process::Command::new("/usr/sbin/screencapture")
            .args(["-x", "-o", &format!("-l{num}"), file])
            .status()
        {
            // 寫不進去它也回 0，看檔有沒有真的換新
            Ok(s) if s.success() => match std::fs::metadata(file).and_then(|m| m.modified()) {
                Ok(t) if t >= start => Ok(()),
                _ => Err("檔沒寫出來".into()),
            },
            Ok(s) => Err(format!("screencapture {s}")),
            Err(e) => Err(e.to_string()),
        },
    );
}

#[cfg(windows)]
fn save_shot(
    window: &mut Window,
    file: &str,
    done: impl FnOnce(Result<(), String>) + Send + 'static,
) {
    let file = file.to_owned();
    gpui_renderer_d3d11::capture_next_frame(move |img| {
        let saved = img.and_then(|i| Ok(i.save(&file)?));
        done(saved.map_err(|e| e.to_string()));
    });
    window.refresh();
}

#[cfg(not(any(target_os = "macos", windows)))]
fn save_shot(_: &mut Window, _: &str, done: impl FnOnce(Result<(), String>)) {
    done(Err("只有 Mac、Windows 版會截圖".into()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{offline, root, what};

    #[test]
    fn layout_by_width() {
        assert_eq!(layout(1400.), Layout::Wide);
        assert_eq!(layout(1200.), Layout::Wide);
        assert_eq!(layout(1199.), Layout::Mid);
        assert_eq!(layout(800.), Layout::Mid);
        assert_eq!(layout(799.), Layout::Narrow);
    }
    #[test]
    fn shortcuts_use_ctrl_off_mac() {
        let want = if cfg!(target_os = "macos") {
            "cmd-1"
        } else {
            "ctrl-1"
        };
        assert_eq!(k!("1"), want);
        // 側欄只列前 7 個；最後的 Natasha 是放大用的，沒有數字鍵
        assert_eq!(Section::ALL[7], Section::Natasha);
        assert!(!Section::ALL[..7].contains(&Section::Natasha));
    }

    /// 劃線沒存到只畫在頁面上：書還開著就不自己重開
    #[gpui_kit::test]
    fn a_lost_highlight_keeps_it_open(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        offline(&r, cx);
        r.update(cx, |r, cx| {
            r.open(1, BookKind::Pdf, "書".into(), None, cx);
        });
        cx.run_until_parked();
        assert_eq!(what(&r, cx), None, "沒下載到");
        let hl = r#"{"kind":"highlight","color":"yellow","text":"原句","page":3}"#;
        let hl = reader::parse_msg(hl).unwrap();
        r.update_in(cx, |r, w, cx| r.on_page(hl, w, cx));
        cx.run_until_parked();
        assert_eq!(what(&r, cx), Some("劃線沒存到"));
        r.update(cx, |r, _| r.reading = None);
        assert_eq!(what(&r, cx), None);
    }

    /// #1496：按進書頁，輸入框要放掉（不能還亮著）；點回輸入框，鍵盤要從書頁拿回來。
    /// 回最外層時不拿：剛按進書頁，方向鍵是要翻頁
    #[gpui_kit::test]
    fn the_keyboard_follows_the_press(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        let q = r.update_in(cx, |r, w, cx| r.shelf_query(w, cx));
        let took = |cx: &mut gpui_kit::VisualTestContext| {
            let was = web::KEYS_BACK.get();
            r.update_in(cx, |r, w, cx| r.keys_follow(w, cx));
            web::KEYS_BACK.get() - was
        };
        q.update_in(cx, |q, w, cx| q.focus(w, cx));
        assert_eq!(took(cx), 1, "點輸入框");
        assert_eq!(took(cx), 0, "沒換地方就不再拿");
        web::press();
        cx.run_until_parked();
        let root_has = r.update_in(cx, |r, w, _| r.focus.is_focused(w));
        assert!(root_has, "按進書頁，輸入框放掉");
        assert_eq!(took(cx), 0, "鍵盤留給書頁");
        q.update_in(cx, |q, w, cx| q.focus(w, cx));
        assert_eq!(took(cx), 1, "再點回輸入框");
    }
}
