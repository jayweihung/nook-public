//! 熱門頁：熱門清單、報告（資料都是後端算好的，跟 Herdr 熱門面板、手機同一份；判斷都在 nook-core::trend）

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::{
    div, img, point, prelude::*, relative, rgb, rgba, Anchor, AnyElement, Context, Entity,
    FontWeight, Image, ObjectFit, ScrollHandle, SharedString, Subscription, SystemNotification,
    Window,
};
use nook_core::api::{
    ApiError, Client, SyncItem, TrendList, TrendReport, TrendRow, TrendStatus, TrendTopics,
    TrendVideo, TrendVideos,
};
use nook_core::hot::{self, Saved};
use nook_core::natasha::{MediaAt, TRANSCRIPT_MAX};
use nook_core::{trend, yt};

use crate::split::{measure, VIDEO_NOTES};
use crate::theme::{px, tx, unpx, Tokens};
use crate::{late, library, login, media, now_ms, tz_min, ui, web, Root, Section, OPENING};

/// 熱門頁的三個分頁
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Tab {
    #[default]
    Hot,
    Videos,
    Reports,
}

impl Tab {
    const KEYS: [&str; 3] = ["hot", "videos", "reports"];

    fn key(self) -> &'static str {
        Tab::KEYS[self as usize]
    }

    fn from_key(k: &str) -> Self {
        match k {
            "videos" => Tab::Videos,
            "reports" => Tab::Reports,
            _ => Tab::Hot,
        }
    }
}

/// 熱門頁（資料都是後端算好的 list.json，跟 Herdr 面板、手機同一份）；第一次切過來才拿
#[derive(Default)]
pub(crate) struct Hot {
    list: TrendList,
    status: Option<TrendStatus>,
    /// 新的在前
    reports: Vec<TrendReport>,
    /// 載入中、拿不到這類的一行
    note: Option<SharedString>,
    pick: Pick,
    /// 來源站（空的是全部），跟 pick 一起篩
    site: String,
    sort: trend::Sort,
    /// 熱門／影片／報告
    tab: Tab,
    /// 正在看的報告（webview 顯示）
    pub(crate) report: Option<OpenReport>,
    /// 正在 App 裡播的影片（自己一個 webview）
    pub(crate) video: Option<OpenVideo>,
    // shortcut: 看過的記在這台（trend.json），要跨裝置再接後端的 seen
    prefs: trend::Prefs,
    /// 展開「更多」的卡片（標題）
    open: HashSet<String>,
    /// snapshots/feeds：各站首頁讀到沒、被擋沒
    feeds: Option<trend::Feeds>,
    /// snapshots/trends 的 source_status（last30days 各來源）
    l30: Option<Vec<(String, String)>>,
    /// snapshots/topics：我的主題各站搜了沒、錯誤
    topics: Option<TrendTopics>,
    /// 點了來源那一格，下面寫出原因（第幾格）
    why: Option<usize>,
    /// 分類按了「更多」：全部排出來
    cats_all: bool,
    /// 畫淡的：這次打開熱門頁之前就看過的（打開時才記全部看過，同面板）
    dim: Vec<String>,
    /// 上次拿完的時間；正在拿
    loaded_at: Option<i64>,
    loading: bool,
    /// snapshots/videos：我的影片主題在 YouTube 搜到的
    videos: Option<TrendVideos>,
    /// /sync/items：收藏、主題、不想看的詞、播到哪（電腦、手機同步的）
    favs: Vec<SyncItem>,
    /// 正在重新拿的途中送成的
    late: Vec<SyncItem>,
    /// 影片縮圖：None 是正在拿；拿不到的拿掉，下次重新整理、換分頁再試
    thumbs: HashMap<String, Option<Arc<Image>>>,
    /// 影片牆量到的寬（決定一排放幾張）
    width: Rc<Cell<f32>>,
    /// 影片分頁的「看」、選的主題（空的是全部）
    vsort: trend::VSort,
    vpick: String,
    /// 影片分頁看收藏：`*` 是全部收藏，其他是那一組（主題）
    vstar: Option<String>,
    /// 同步的東西這次真的拿到了：主題照同步的；拿不到（後端還沒上線）照快照
    synced: bool,
    /// 正在送待送的（一次一批，送完再看有沒有新的）
    pushing: bool,
    /// 送完要叫排程搜的（加了主題）：topics、videos 或 all
    want_run: Option<&'static str>,
    /// 沒存上的提示（按 ✕ 收起來）；每送完一批重寫，存上了就清掉，別的事不要寫在這格
    sync_note: Option<SharedString>,
    /// 其他沒做成的事：影片打不開、沒叫成更新、沒送出深入查（按 ✕、再開一支影片或再試一次才收）
    fail_note: Option<SharedString>,
    /// 上次叫排程更新的時間：之後十分鐘每分鐘重拿，狀態行跟得上
    kicked: Option<i64>,
    /// 加主題、不想看的詞的輸入框（第一次畫時建，要 window）
    input: Option<(Entity<InputState>, Subscription)>,
    /// 上次拿到的每一份原樣（存在磁碟，離線時先看）
    saved: Saved,
    /// 上次有沒拿到的：一分鐘後就再試
    failed: bool,
    /// 每個分頁捲到哪（照 Tab 的順序）
    scrolls: [ScrollHandle; 3],
    /// 按了 ✕ 還沒確認要不要拿掉的主題：（hot_topic 或 video_topic，主題）
    dropping: Option<(&'static str, String)>,
    /// 上次關 App 時開著的報告：第一次進熱門頁時重開
    reopen: Option<String>,
    /// 在這台按的最後一題深入查
    asked: Option<trend::Asked>,
}

/// 拿哪幾份、拿不到時怎麼說；favs 拿不到只是少了收藏、不想看的詞、播到哪，不寫錯
const SNAPS: [(&str, &str); 8] = [
    ("list", "熱門"),
    ("topics", "我的主題搜的狀態"),
    ("videos", "影片"),
    ("status", "更新狀態"),
    ("reports", "報告"),
    ("feeds", "各站首頁的狀態"),
    ("trends", "各平台趨勢的狀態"),
    ("favs", ""),
];

/// 背景一次拿齊的熱門資料：幾支同時打（list、feeds 各幾百 KB，一支一支等太久）。
/// 拿到的換進上次那份，再讀成畫面要的型別（也在背景做）
struct Got {
    saved: Saved,
    snap: Snap,
    /// 沒拿到的：第幾個 [`SNAPS`]、為什麼
    bad: Vec<(usize, ApiError)>,
}

impl Got {
    fn fetch(api: &Client, mut saved: Saved) -> Self {
        let mut bad = Vec::new();
        std::thread::scope(|s| {
            let jobs = SNAPS.map(|(name, _)| s.spawn(move || hot::fetch(api, name)));
            for (i, job) in jobs.into_iter().enumerate() {
                // 執行緒當掉也只當成這一支沒拿到
                let got = job
                    .join()
                    .unwrap_or_else(|_| Err(ApiError::Network("讀取的執行緒當掉了".into())));
                match got {
                    Ok(v) => saved.set(SNAPS[i].0, v, now_ms()),
                    Err(e) => bad.push((i, e)),
                }
            }
        });
        Got {
            snap: Snap::of(&saved),
            saved,
            bad,
        }
    }

    /// 任一支回 401：金鑰被收回或過期（favs 不算：拿不到只是少了不想看的詞、播到哪）
    fn unauthorized(&self) -> bool {
        self.bad
            .iter()
            .any(|(i, e)| SNAPS[*i].0 != "favs" && matches!(e, ApiError::Unauthorized))
    }

    /// 沒拿到的寫成一行；全部都連不上就說先看上次那份
    fn note(&self, now: i64) -> Option<String> {
        if self.bad.len() == SNAPS.len() && self.saved.at > 0 {
            let at = trend::stamp(self.saved.at, now, tz_min());
            // 網站有回、只是不給（維護中、沒權限）：寫它的原因，不說成連不上
            return Some(match &self.bad[0].1 {
                ApiError::Network(_) => format!("連不上網站，先看 {at} 存的；連上會自己更新"),
                e => format!("拿不到最新的：{e}；先看 {at} 存的"),
            });
        }
        // 同一個原因的寫在一起，斷線時才不會一句話重複七次
        let mut v: Vec<(String, Vec<&str>)> = Vec::new();
        for (i, e) in self.bad.iter().filter(|(i, _)| !SNAPS[*i].1.is_empty()) {
            let (e, name) = (e.to_string(), SNAPS[*i].1);
            match v.iter_mut().find(|x| x.0 == e) {
                Some(x) => x.1.push(name),
                None => v.push((e, vec![name])),
            }
        }
        let v: Vec<String> = v
            .into_iter()
            // 連熱門本身都拿不到（SNAPS 第一個）：只說這句，不把其他幾份也列出來（同手機版）
            .map(|(e, names)| match names[0] {
                "熱門" => format!("拿不到熱門：{e}"),
                _ => format!("拿不到{}：{e}", names.join("、")),
            })
            .collect();
        (!v.is_empty()).then(|| v.join("；"))
    }
}

/// 存的那份讀成畫面要的；None 是還沒拿過
struct Snap {
    list: Option<TrendList>,
    status: Option<TrendStatus>,
    /// 新的在前
    reports: Option<Vec<TrendReport>>,
    feeds: Option<trend::Feeds>,
    l30: Option<Vec<(String, String)>>,
    topics: Option<TrendTopics>,
    videos: Option<TrendVideos>,
    favs: Option<Vec<SyncItem>>,
}

impl Snap {
    fn of(s: &Saved) -> Self {
        let raw = |name| Some(s.raw(name)).filter(|v| !v.is_null());
        let mut reports: Option<Vec<TrendReport>> = s.get("reports");
        if let Some(v) = &mut reports {
            v.sort_by_key(|x| std::cmp::Reverse(x.at.as_ref().and_then(trend::value_ms)));
        }
        Snap {
            list: s.get("list"),
            status: s.get("status"),
            reports,
            feeds: raw("feeds").map(trend::Feeds::from_value),
            l30: raw("trends").map(trend::source_status),
            topics: s.get("topics"),
            videos: s.get("videos"),
            favs: s.get("favs"),
        }
    }
}

/// 鈕上的數字；那一份還沒拿到過就只寫名字，不寫成 0
fn counted(got: bool, name: &str, n: usize) -> String {
    if got {
        format!("{name} {n}")
    } else {
        name.into()
    }
}

impl Hot {
    /// 哪一份（[`SNAPS`]）的數字
    fn label(&self, name: &str, snap: &str, n: usize) -> String {
        counted(!self.saved.raw(snap).is_null(), name, n)
    }

    /// 帶上次的篩選、排列、看過的，和上次拿到的那份清單（拿到新的之前、離線時先看）
    fn load() -> Self {
        let prefs = login::trend_prefs()
            .map(|p| trend::Prefs::load(&p))
            .unwrap_or_default();
        let saved = login::trend_saved()
            .map(|p| Saved::load(&p))
            .unwrap_or_default();
        // 舊版把來源站記在 pick
        let site = match prefs.pick.strip_prefix("site:") {
            Some(f) => f.to_owned(),
            None => prefs.site.clone(),
        };
        let scrolls = prefs.scroll.map(|y| {
            let h = ScrollHandle::new();
            h.set_offset(point(gpui_kit::px(0.), gpui_kit::px(y)));
            h
        });
        let mut h = Hot {
            pick: Pick::from_key(&prefs.pick),
            site,
            sort: trend::Sort::from_key(&prefs.sort),
            tab: Tab::from_key(&prefs.tab),
            vsort: trend::VSort::from_key(&prefs.vsort),
            vpick: prefs.vpick.clone(),
            vstar: Some(prefs.vstar.clone()).filter(|u| !u.is_empty()),
            dim: prefs.seen.clone(),
            reopen: Some(prefs.report.clone()).filter(|n| !n.is_empty()),
            scrolls,
            prefs,
            ..Default::default()
        };
        h.take(Snap::of(&saved));
        h.saved = saved;
        h
    }

    /// 上次關 App 時開著的報告。報告清單還沒拿到（這台第一次開）先留著，拿到再接；不在清單上了就算了
    fn take_reopen(&mut self) -> Option<TrendReport> {
        if self.reports.is_empty() {
            return None;
        }
        let name = self.reopen.take()?;
        self.reports.iter().find(|r| r.name == name).cloned()
    }

    /// 換上拿到的（None 的留著原本的）；選的分類、主題這次沒有了就回全部
    fn take(&mut self, s: Snap) {
        // 還沒送上去的蓋在上面
        if let Some(f) = s.favs {
            self.favs = f;
            self.synced = true;
            for it in &self.prefs.outbox {
                trend::merge(&mut self.favs, it.clone());
            }
        }
        if let Some(l) = s.list {
            self.list = l;
        }
        if s.videos.is_some() {
            self.videos = s.videos;
            if !self.video_queries().contains(&self.vpick) {
                self.vpick.clear();
            }
        }
        self.topics = s.topics.or(self.topics.take());
        self.status = s.status.or(self.status.take());
        self.feeds = s.feeds.or(self.feeds.take());
        self.l30 = s.l30.or(self.l30.take());
        if let Some(v) = s.reports {
            self.reports = v;
        }
        let gone = match &self.pick {
            Pick::Cat(c) => !self.list.cats.contains(c),
            Pick::Topic(q) => !self.my_topics().contains(q),
            _ => false,
        };
        if gone {
            self.pick = Pick::All;
        }
    }

    /// 我的熱門主題（同步的或快照的）
    fn my_topics(&self) -> Vec<String> {
        trend::my_topics(&self.list, self.topics.as_ref(), self.synced_items())
    }

    /// 這個分頁回最上面（換篩選、再按一次同一個分頁）
    fn top(&self) {
        self.scrolls[self.tab as usize].set_offset(point(gpui_kit::px(0.), gpui_kit::px(0.)));
    }

    /// 最近一題深入查跑到哪
    fn report_run(&self, now: i64) -> Option<(String, trend::ReportRun)> {
        trend::report_run(self.asked.as_ref(), self.status.as_ref(), now)
    }

    /// 家裡的 Mac 正在抓，或剛叫它抓、它還沒開始（等 90 秒）
    fn busy(&self, now: i64) -> bool {
        let Some(s) = &self.status else {
            return self.kicked.is_some_and(|k| now - k < 90_000);
        };
        let done = [
            &s.finished,
            &s.part.as_ref().and_then(|p| p.finished.clone()),
        ]
        .into_iter()
        .filter_map(|v| v.as_ref().and_then(trend::value_ms))
        .max();
        trend::is_running(s, now)
            || self
                .kicked
                .is_some_and(|k| now - k < 90_000 && done.is_none_or(|d| d < k))
    }

    /// 打開熱門頁：之前看過的畫淡，現在清單上的全部記成看過（側欄的數字歸零）
    pub(crate) fn opened(&mut self) {
        self.dim = self.prefs.seen.clone();
        self.prefs.mark_all(&self.list.rows);
        self.save();
    }

    /// 要跳系統通知的（標籤、字）：報告寫好了、Reddit 被擋、我的主題沒搜成。重拿前後各問一次，多出來的才跳
    fn alerts(&self) -> Vec<(String, String)> {
        let reports = trend::new_reports(&self.reports, self.prefs.reports.as_deref())
            .into_iter()
            .map(|r| {
                let text = format!("報告寫好了：{}", trend::report_title(r));
                (format!("report-{}", r.name), text)
            });
        let told = self.prefs.reddit_told.as_deref();
        let reddit = self
            .feeds
            .as_ref()
            .and_then(|f| trend::reddit_notice(f, told))
            .map(|s| ("reddit".into(), s));
        let topics = self.my_topics().into_iter().flat_map(|q| {
            // 只看這個主題自己的錯；整站擋掉的上面說過了
            let n = self.list.topics.get(&q).map_or(0, Vec::len);
            let errs = self.topics.as_ref().map(|t| &t.errors);
            let own = errs.is_some_and(|e| e.keys().any(|k| k.ends_with(&format!(" {q}"))));
            let failed = trend::topic_notes(&q, Some(n), self.topics.as_ref(), false)
                .into_iter()
                .filter(move |x| own && x.1);
            let q = q.clone();
            failed.map(move |(s, _)| (format!("topic-{q}"), format!("「{q}」沒搜成：{s}")))
        });
        // 在這台按的深入查沒查成
        let ask = self
            .report_run(now_ms())
            .into_iter()
            .filter_map(|(q, run)| {
                let mine = self.asked.as_ref().is_some_and(|a| a.topic == q);
                let failed = mine && matches!(run, trend::ReportRun::Failed(_));
                failed.then(|| ("report-ask".into(), run.text(&q)))
            });
        reports.chain(reddit).chain(topics).chain(ask).collect()
    }

    /// 同步的東西拿到了才給（主題照它）；沒拿到是 None，主題照快照
    fn synced_items(&self) -> Option<&[SyncItem]> {
        self.synced.then_some(self.favs.as_slice())
    }

    /// 影片主題（同步的或快照的）
    fn video_queries(&self) -> Vec<String> {
        let none = TrendVideos::default();
        trend::video_topics(self.videos.as_ref().unwrap_or(&none), self.synced_items())
    }

    /// 離線時先看的那份存起來
    fn keep(&self) {
        if let Some(Err(e)) = login::trend_saved().map(|p| self.saved.save(&p)) {
            eprintln!("nook: 熱門的離線清單存不進去：{e}");
        }
    }

    // 存不進去只是下次不記得，不擋畫面（待送的也在裡面：存不進去就只在記憶體，關掉前送到就沒事）
    pub(crate) fn save(&mut self) {
        self.prefs.pick = self.pick.key();
        self.prefs.site = self.site.clone();
        self.prefs.tab = self.tab.key().into();
        self.prefs.vstar = self.vstar.clone().unwrap_or_default();
        self.prefs.scroll = self.scrolls.each_ref().map(|s| f32::from(s.offset().y));
        self.prefs.sort = self.sort.key().into();
        self.prefs.vsort = self.vsort.key().into();
        self.prefs.vpick = self.vpick.clone();
        if let Some(p) = login::trend_prefs() {
            let _ = self.prefs.save(&p);
        }
    }
}

/// 熱門清單篩哪些：全部、升溫、新進榜、一個分類、我的一個主題（來源站另外選，見 [`Hot::site`]）
#[derive(Clone, Default, PartialEq)]
enum Pick {
    #[default]
    All,
    Rising,
    New,
    Cat(String),
    Topic(String),
    /// 收藏：`*` 是全部，其他是那一組（主題、分類）
    Starred(String),
}

impl Pick {
    fn key(&self) -> String {
        match self {
            Pick::All => "all".into(),
            Pick::Rising => "rising".into(),
            Pick::New => "new".into(),
            Pick::Cat(c) => format!("cat:{c}"),
            Pick::Topic(q) => format!("topic:{q}"),
            Pick::Starred(u) => format!("star:{u}"),
        }
    }

    fn from_key(k: &str) -> Self {
        match k.split_once(':') {
            Some(("cat", c)) => Pick::Cat(c.into()),
            Some(("topic", q)) => Pick::Topic(q.into()),
            Some(("star", u)) => Pick::Starred(u.into()),
            _ if k == "rising" => Pick::Rising,
            _ if k == "new" => Pick::New,
            _ => Pick::All,
        }
    }
}

/// App 裡播的一支影片（#534）：頁面是 `nook://app/yt.html`，關掉時整個丟掉（incognito，YouTube 的 storage 跟著沒了）
pub(crate) struct OpenVideo {
    /// App 自己開的那支（id 核過）；頁面回報的 id 要等於它才收
    item: TrendVideo,
    /// 頁面載好了（yt-ready），可以給它東西
    ready: bool,
    /// 預覽小圖和字幕；None 是還在問 YouTube
    extra: Option<yt::Extra>,
    pub(crate) title: SharedString,
    pub(crate) page: web::Slot,
    save: trend::YtSave,
    /// 頁面上次回報時在播（一停就報）
    plays: bool,
    /// YouTube 說這部不准嵌入（錯誤 101、150）
    pub(crate) blocked: bool,
    /// 頁面上次要開新視窗、交給瀏覽器的時間（ms）：3 秒內只開一次（資安審查 72eb73a ①）
    outside_at: Option<i64>,
    /// 從收藏點開的：那時收藏清單的順序，播完接下一支；不是從收藏來的是空的
    queue: Vec<TrendVideo>,
    /// 這輪遇到不准嵌入的，連續播跳過
    bad: Vec<String>,
}

impl Hot {
    /// 影片在播（swap.rs）
    pub(crate) fn video_plays(&self) -> bool {
        self.video.as_ref().is_some_and(|v| v.plays)
    }
}

impl OpenVideo {
    /// 清單裡往後（1）、往前（-1）的下一支
    fn next(&self, by: isize) -> Option<&TrendVideo> {
        let ids: Vec<String> = self.queue.iter().map(|x| x.id.clone()).collect();
        let cur = ids.iter().position(|i| *i == self.item.id)?;
        trend::next_in(&ids, cur, by, &self.bad).map(|i| &self.queue[i])
    }

    /// 給頁面東西（yt.js 的 nookSet）；頁面還沒載好就不給，載好時會一次給齊
    fn give(&self, data: &serde_json::Value) {
        if let Some(page) = self.page.borrow().as_ref().filter(|_| self.ready) {
            page.eval(&format!("window.nookSet({data})"));
        }
    }

    fn give_extra(&self) {
        if let Some(x) = &self.extra {
            self.give(&serde_json::json!(x));
        }
    }
}

pub(crate) struct OpenReport {
    name: String,
    pub(crate) title: SharedString,
    /// 打開中、拿不到；None 就是開好了
    pub(crate) status: Option<SharedString>,
}
/// 篩選各排左邊名字的寬（最長的「我的主題」）
const NAME_W: f32 = 64.;
/// 分類鈕平均多寬（含間隔）：算一行放幾個
const CAT_W: f32 = 76.;

/// 來源要不要標：太久沒讀黃、抓不到紅；好的、沒設定的不標
fn level_color(l: trend::Level, t: &Tokens) -> Option<u32> {
    match l {
        trend::Level::Stale => Some(t.warn),
        trend::Level::Bad => Some(t.series5),
        trend::Level::Ok | trend::Level::Off => None,
    }
}
/// 報告分頁底下放幾則可以查的
const IDEAS: usize = 6;
/// 清單一列最寬：再寬摘要一行太長，不好讀
const LIST_W: f32 = 860.;
/// 清單區這麼寬就排兩欄（一欄放不滿，右邊會空一大塊）
const LIST_TWO_W: f32 = 1100.;

/// 熱門頁上面的一行提示：按了收起來（done 記下「提示過了」並存檔）
fn notice(
    id: &'static str,
    icon: impl Into<Icon>,
    color: u32,
    text: String,
    cx: &mut Context<Root>,
    done: impl Fn(&mut Hot) + 'static,
) -> gpui_kit::AnyElement {
    ui::note(icon, color, text)
        .child(
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip("知道了")
                .accessibility_label("收起這條提示")
                .on_click(cx.listener(move |r, _, _, cx| {
                    if let Some(h) = r.hot.as_mut() {
                        done(h);
                        h.save();
                    }
                    cx.notify();
                })),
        )
        .into_any_element()
}

/// 排序：一顆鈕寫現在排什麼，按了展開選
fn sort_menu<K: Copy + PartialEq + 'static>(
    id: &'static str,
    all: Vec<(K, &'static str)>,
    now: K,
    t: &Tokens,
    cx: &mut Context<Root>,
    set: impl Fn(&mut Root, K, &mut Context<Root>) + Clone + 'static,
) -> impl IntoElement {
    let me = cx.entity().downgrade();
    let label = all.iter().find(|x| x.0 == now).map_or("", |x| x.1);
    Button::new(id)
        .ghost()
        .small()
        .h(px(28.))
        .label(label)
        .text_color(rgb(t.muted))
        .dropdown_caret(true)
        .tooltip("排序")
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            all.iter().fold(menu, |menu, &(k, label)| {
                let (me, set) = (me.clone(), set.clone());
                menu.item(
                    PopupMenuItem::new(label)
                        .checked(k == now)
                        .on_click(move |_, _, cx| {
                            me.update(cx, |r, cx| set(r, k, cx)).ok();
                        }),
                )
            })
        })
}

/// 收藏鈕：收藏了是實心、主色
fn star(id: impl Into<gpui_kit::ElementId>, on: bool, t: &Tokens) -> Button {
    let tip = if on {
        "取消收藏"
    } else {
        "收藏：一直留著"
    };
    Button::new(id)
        .ghost()
        .xsmall()
        .icon(if on {
            IconName::StarFill
        } else {
            IconName::Star
        })
        .text_color(rgb(if on { t.accent } else { t.muted }))
        .tooltip(tip)
        .accessibility_label(tip)
}

/// 影片長度「1:02:33」「12:34」換成秒；看不懂就沒有
fn length_secs(s: &str) -> Option<f64> {
    let n = s.split(':').try_fold(0u32, |n, x| {
        n.checked_mul(60)?.checked_add(x.trim().parse().ok()?)
    })?;
    (n > 0).then_some(f64::from(n))
}

const DEEP_TIP: &str = "請情報查核員上網查這個題目最近 30 天的討論，寫成一份報告（通常三四分鐘）";

/// 錯誤、原因旁邊的複製鈕
fn copy(id: impl Into<gpui_kit::ElementId>, text: impl Into<SharedString>) -> Clipboard {
    Clipboard::new(id)
        .value(text)
        .tooltip("複製")
        .accessibility_label("複製")
}

/// 主題下面的一行：正在搜、還沒有結果；錯誤是紅的、可以複製
fn note_row(id: (&'static str, usize), text: String, err: bool, t: &Tokens) -> impl IntoElement {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(2.))
        .py(px(4.))
        .text_size(tx(13.))
        .text_color(rgb(if err { t.series5 } else { t.muted }))
        .child(div().min_w_0().child(text.clone()))
        .when(err, |d| d.child(copy(id, text)))
}

/// 主題旁邊的 ✕：按了先問一次，「拿掉」才真的拿掉
fn drop_word(
    h: &Hot,
    kind: &'static str,
    q: &str,
    t: &Tokens,
    cx: &mut Context<Root>,
) -> Vec<AnyElement> {
    let id = |what: &str| SharedString::from(format!("{what}-{kind}-{q}"));
    let word = q.to_owned();
    if h.dropping.as_ref().is_none_or(|d| d.0 != kind || d.1 != q) {
        return vec![Button::new(id("x"))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .tooltip(format!("拿掉主題「{q}」（收藏的會留著）"))
            .on_click(cx.listener(move |r, _, _, cx| {
                if let Some(h) = r.hot.as_mut() {
                    h.dropping = Some((kind, word.clone()));
                }
                cx.notify();
            }))
            .into_any_element()];
    }
    vec![
        Button::new(id("drop"))
            .ghost()
            .xsmall()
            .label("拿掉")
            .text_color(rgb(t.series5))
            .on_click(cx.listener(move |r, _, _, cx| {
                if let Some(h) = r.hot.as_mut() {
                    h.dropping = None;
                }
                r.sync_word(kind, &word, false, cx);
            }))
            .into_any_element(),
        Button::new(id("keep"))
            .ghost()
            .xsmall()
            .label("留著")
            .on_click(cx.listener(|r, _, _, cx| {
                if let Some(h) = r.hot.as_mut() {
                    h.dropping = None;
                }
                cx.notify();
            }))
            .into_any_element(),
    ]
}

/// 點卡片開的網址：evidence_urls 第一個 https 的
fn hot_link(r: &TrendRow) -> Option<&str> {
    trend::links(r).next()
}

/// 來源站的小色點：顏色名照後端給的站清單（series1–6），不認得的站淡色
fn feed_color(feed: Option<&str>, lists: &trend::Lists, t: &Tokens) -> u32 {
    match lists.color(feed) {
        Some("series1") => t.series1,
        Some("series2") => t.series2,
        Some("series3") => t.series3,
        Some("series4") => t.series4,
        Some("series5") => t.series5,
        Some("series6") => t.series6,
        _ => t.muted,
    }
}

impl Root {
    /// 拿熱門清單、狀態、報告清單、來源（第一次切到熱門、按重新整理）
    pub(crate) fn load_hot(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("hot", cx);
        let h = self.hot.get_or_insert_with(Hot::load);
        h.loading = true;
        // 背景定時重拿不寫「載入中」，畫面不跳
        if h.loaded_at.is_none() {
            h.note = Some(match h.saved.at {
                0 => "載入中…".into(),
                at => format!(
                    "正在拿最新的，先看 {} 存的",
                    trend::stamp(at, now_ms(), tz_min())
                )
                .into(),
            });
        }
        let saved = h.saved.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let mut got = cx
                .background_executor()
                .spawn(async move { Got::fetch(&a, saved) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 登出或換了金鑰才回來的丟掉（登出時 hot 已清成 None，新的帳號會自己再拿）；按過「再試一次」的也是
                if !r.same_api(&api) || !r.newest("hot", n) {
                    return;
                }
                if got.unauthorized() {
                    r.expired();
                    cx.notify();
                    return;
                }
                let here = r.section == Section::Hot;
                let Some(h) = r.hot.as_mut() else { return };
                h.loading = false;
                h.loaded_at = Some(now_ms());
                h.failed = !got.bad.is_empty();
                h.note = got.note(now_ms()).map(Into::into);
                let before = h.alerts();
                // 拿的途中按的收藏已經送成、不在待送裡了：拿回來的可能是按之前的
                let late = std::mem::take(&mut h.late);
                got.saved.sent(&late);
                for it in late {
                    if let Some(f) = &mut got.snap.favs {
                        trend::merge(f, it);
                    }
                }
                h.take(got.snap);
                // 在這裡才存檔：登出時已經刪掉的不會又寫回去（上面 same_api 擋掉了）
                if got.bad.len() < SNAPS.len() {
                    h.saved = got.saved;
                    h.keep();
                }
                // 第一次拿到報告：全部當看過，之後新寫好的才提示
                if h.prefs.reports.is_none() && !h.saved.raw("reports").is_null() {
                    h.prefs.saw_reports(&h.reports);
                }
                // 正在看熱門頁的不用跳系統通知，頁面上就有
                if crate::theme::look().notify && !(here && cx.active_window().is_some()) {
                    for (tag, text) in h.alerts() {
                        if !before.iter().any(|b| b.1 == text) {
                            cx.show_system_notification(SystemNotification {
                                tag: tag.into(),
                                title: "Nook 熱門".into(),
                                body: text.into(),
                                actions: Vec::new(),
                            });
                        }
                    }
                }
                // 正在看熱門頁：新拿到的也算看過
                if here {
                    h.prefs.mark_all(&h.list.rows);
                }
                h.save();
                if here {
                    r.report_back(cx);
                }
                r.want_video_thumbs(cx);
                r.sync_flush(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 改一筆同步的東西：畫面先變、記進待送（存檔），再背景送
    fn sync_change(&mut self, it: SyncItem, cx: &mut Context<Self>) {
        let Some(h) = self.hot.as_mut() else { return };
        trend::merge(&mut h.favs, it.clone());
        trend::merge(&mut h.prefs.outbox, it);
        h.save();
        self.sync_flush(cx);
        cx.notify();
    }

    /// 背景送待送的（一次一批）。送到的拿掉；後端不收的拿掉並提示；沒送成的留著，下次重新整理再送，也提示
    fn sync_flush(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(h) = self.hot.as_mut() else { return };
        if h.pushing || h.prefs.outbox.is_empty() {
            return;
        }
        h.pushing = true;
        let items = h.prefs.outbox.clone();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.sync_push(&items) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                if matches!(got.failed, Some(ApiError::Unauthorized)) {
                    r.expired();
                    cx.notify();
                    return;
                }
                let Some(h) = r.hot.as_mut() else { return };
                h.pushing = false;
                // 送的途中又改了同一筆（at 不同）的不拿掉，下一批送
                h.prefs
                    .outbox
                    .retain(|x| !got.sent.contains(x) && !got.refused.iter().any(|(y, _)| y == x));
                h.save();
                if !got.sent.is_empty() {
                    h.saved.sent(&got.sent);
                    if h.loading {
                        h.late.extend(got.sent);
                    }
                    h.keep();
                }
                let left = h.prefs.outbox.len();
                h.sync_note = match (&got.failed, got.refused.first()) {
                    (Some(e), _) => {
                        Some(format!("還有 {left} 筆改動沒存上，下次重新整理再送：{e}").into())
                    }
                    (None, Some((_, e))) => Some(
                        format!(
                            "{} 筆改動伺服器不收，沒存上（重新整理會回到原本的樣子）：{e}",
                            got.refused.len()
                        )
                        .into(),
                    ),
                    (None, None) => None,
                };
                let run = (got.failed.is_none() && left == 0)
                    .then(|| h.want_run.take())
                    .flatten();
                if got.failed.is_none() && left > 0 {
                    r.sync_flush(cx);
                }
                if let Some(what) = run {
                    r.trend_run(what, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 叫家裡 Mac 的排程現在跑（「現在更新」、加了主題）；狀態行照舊看 snapshots/status
    fn trend_run(&mut self, what: &'static str, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        if let Some(h) = self.hot.as_mut() {
            h.kicked = Some(now_ms());
            // 再叫一次：收掉上次的「沒叫成更新」，別的事沒做成的留著
            h.fail_note.take_if(|n| n.starts_with(trend::RUN_FAIL));
        }
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.trend_run(what) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                if matches!(got, Err(ApiError::Unauthorized)) {
                    r.expired();
                    cx.notify();
                    return;
                }
                let Some(h) = r.hot.as_mut() else { return };
                match got {
                    Ok(()) => {
                        h.kicked = Some(now_ms());
                        h.note = Some("已請家裡的 Mac 更新：一兩分鐘內狀態行會寫「更新中」".into());
                    }
                    Err(e) => {
                        h.kicked = None;
                        h.fail_note = Some(format!("{}：{e}", trend::RUN_FAIL).into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 報告分頁底下：熱門裡還沒寫成報告的前幾則，按「深入查」就排進去（跟熱門卡片上那顆一樣）
    fn dive_ideas(&self, h: &Hot, t: &Tokens, cx: &mut Context<Self>) -> Option<gpui_kit::Div> {
        let all = hot::pick(&h.list, &[], "all", "", trend::Sort::Hot, now_ms());
        let mut rows: Vec<_> = (all.into_iter().flat_map(|s| s.1))
            .filter(|r| trend::report_of(&h.reports, &r.topic).is_none())
            .collect();
        trend::sort(&mut rows, trend::Sort::Hot);
        rows.truncate(IDEAS);
        if rows.is_empty() {
            return None;
        }
        let run = h.report_run(now_ms());
        let rows = rows.into_iter().enumerate().map(|(i, r)| {
            let busy = (run.as_ref())
                .is_some_and(|(q, x)| x.busy() && trend::ask_topic(&r.topic).as_ref() == Some(q));
            let topic = r.topic.clone();
            ui::row(("idea", i), t)
                .py(px(8.))
                .w_full()
                .max_w(px(LIST_W))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(tx(14.)).child(r.topic.clone()))
                        .child(
                            div()
                                .text_size(tx(12.))
                                .text_color(rgb(t.muted))
                                .child(hot::site_line(r)),
                        ),
                )
                .child(
                    Button::new(("idea-dive", i))
                        .flex_none()
                        .small()
                        .icon(Lucide::Telescope)
                        .loading(busy)
                        .label(if busy { "查詢中" } else { "深入查" })
                        .tooltip(DEEP_TIP)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.ask_report(&topic, cx);
                        })),
                )
        });
        let rows: Vec<_> = rows.collect();
        Some(
            (div().flex().flex_col().pt(px(20.)))
                .child(
                    ui::heading("現在熱門，還沒寫成報告的")
                        .px(px(12.))
                        .pb(px(4.)),
                )
                .children(rows),
        )
    }

    /// 深入查一題：後端排給情報查核員，查完寫成報告
    fn ask_report(&mut self, topic: &str, cx: &mut Context<Self>) -> bool {
        let Some(api) = self.api.clone() else {
            return false;
        };
        let (Some(h), Some(topic)) = (self.hot.as_mut(), trend::ask_topic(topic)) else {
            return false;
        };
        h.fail_note = None;
        let before = h.asked.replace(trend::Asked::new(
            topic.clone(),
            h.status.as_ref(),
            now_ms(),
        ));
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.trend_report_run(&topic) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                match got {
                    Ok(()) => {}
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => {
                        if let Some(h) = r.hot.as_mut() {
                            h.asked = before;
                            h.fail_note =
                                Some(format!("沒送出深入查：{}", trend::report_error(&e)).into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        true
    }

    /// 收藏或取消一張熱門卡
    fn star_card(&mut self, row: &TrendRow, cx: &mut Context<Self>) {
        let Some(h) = self.hot.as_ref() else { return };
        let it = trend::star_card(&h.favs, row, now_ms());
        self.sync_change(it, cx);
    }

    /// 收藏或取消一支影片
    fn star_video(&mut self, x: &TrendVideo, cx: &mut Context<Self>) {
        let Some(h) = self.hot.as_ref() else { return };
        let it = trend::star_video(&h.favs, x, now_ms());
        self.sync_change(it, cx);
    }

    /// 加或拿掉一個主題（hot_topic、video_topic）、不想看的詞（muted_topic）。
    /// 加了主題，送上去後叫排程馬上搜（同面板的 ＋）；拿掉正在看的主題就回全部。沒有要改的回 false
    fn sync_word(&mut self, kind: &str, q: &str, on: bool, cx: &mut Context<Self>) -> bool {
        let Some(h) = self.hot.as_mut() else {
            return false;
        };
        let Some(it) = trend::set_word(&h.favs, kind, q, on, now_ms()) else {
            return false;
        };
        let what = match kind {
            "hot_topic" => Some("topics"),
            "video_topic" => Some("videos"),
            _ => None,
        };
        if let Some(w) = what.filter(|_| on) {
            h.want_run = Some(match h.want_run {
                Some(x) if x != w => "all",
                _ => w,
            });
        }
        if !on {
            if h.pick == Pick::Topic(it.key.clone()) {
                h.pick = Pick::All;
            }
            if kind == "video_topic" && h.vpick == it.key {
                h.vpick.clear();
            }
        }
        self.sync_change(it, cx);
        true
    }

    /// 加主題、不想看的詞的輸入框：畫熱門頁前建好（要 window）。Enter 是加主題
    pub(crate) fn hot_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.hot.as_mut() else { return };
        if h.input.is_some() {
            return;
        }
        let q = cx.new(|cx| InputState::new(window, cx).placeholder("例如：台積電"));
        let sub = cx.subscribe_in(&q, window, |r, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                r.hot_add(false, window, cx);
            }
        });
        h.input = Some((q, sub));
    }

    /// 把輸入框的字加成主題（熱門分頁是熱門主題、影片分頁是影片主題）或不想看的詞，報告分頁是深入查這一題；
    /// 加了就清掉輸入框
    fn hot_add(&mut self, mute: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.hot.as_ref() else { return };
        let Some(q) = h.input.as_ref().map(|(q, _)| q.clone()) else {
            return;
        };
        let kind = match (mute, h.tab) {
            (true, _) => "muted_topic",
            (false, Tab::Videos) => "video_topic",
            _ => "hot_topic",
        };
        let text = q.read(cx).value().to_string();
        let sent = match h.tab {
            Tab::Reports => self.ask_report(&text, cx),
            _ => self.sync_word(kind, &text, true, cx),
        };
        if sent {
            q.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    /// 輸入框，按鈕就在框裡（熱門：加主題；影片：加主題、不想看；報告：深入查）
    fn add_box(&self, h: &Hot, t: &Tokens, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let (q, _) = h.input.as_ref()?;
        let add = Button::new("add-topic")
            .on_click(cx.listener(|r, _, window, cx| r.hot_add(false, window, cx)));
        Some(match h.tab {
            Tab::Reports => div()
                .w_full()
                .max_w(px(520.))
                .child(
                    Input::new(q)
                        .h(px(40.))
                        .pr(px(6.))
                        .prefix(
                            Icon::new(Lucide::Telescope)
                                .small()
                                .text_color(rgb(t.muted)),
                        )
                        .suffix(add.primary().small().label("深入查").tooltip(DEEP_TIP)),
                )
                .into_any_element(),
            tab => {
                let videos = tab == Tab::Videos;
                div()
                    .w(px(if videos { 264. } else { 200. }))
                    .child(
                        Input::new(q).small().h(px(28.)).pr(px(3.)).suffix(
                            div()
                                .flex()
                                .child(add.ghost().xsmall().label("加主題").tooltip(if videos {
                                    "加一個 YouTube 搜尋，馬上搜；影片會出現在它自己的分類"
                                } else {
                                    "加一個關鍵字，馬上去 HN、PTT、Reddit、Dcard 搜，之後約每小時一次"
                                }))
                                .when(videos, |d| {
                                    d.child(
                                        Button::new("add-mute")
                                            .ghost()
                                            .xsmall()
                                            .label("不想看")
                                            .tooltip("標題含這個詞的影片藏起來（詞裡跟主題一樣的字不算；收藏的不藏）")
                                            .on_click(cx.listener(|r, _, window, cx| {
                                                r.hot_add(true, window, cx)
                                            })),
                                    )
                                }),
                        ),
                    )
                    .into_any_element()
            }
        })
    }

    /// 影片分頁現在畫的影片（主題、這個主題全部的、選的那份清單排好的）；看收藏時是空的
    fn video_groups(h: &Hot) -> Vec<(String, usize, Vec<&TrendVideo>)> {
        let Some(v) = h.videos.as_ref().filter(|_| h.vstar.is_none()) else {
            return Vec::new();
        };
        let queries = h.video_queries();
        let shown = trend::shown_videos(
            v,
            &queries,
            &trend::muted(&h.favs),
            &trend::starred(&h.favs),
        );
        queries
            .into_iter()
            .filter(|q| h.vpick.is_empty() || *q == h.vpick)
            .map(|q| {
                let xs: Vec<&TrendVideo> = shown
                    .iter()
                    .copied()
                    .filter(|x| x.query.as_deref() == Some(q.as_str()))
                    .collect();
                let n = xs.len();
                (q, n, trend::video_order(&xs, h.vsort))
            })
            .collect()
    }

    /// 看收藏時畫的：選的那組或全部（`*`），最相關是收藏的順序，其他照「看」排
    fn star_video_groups(h: &Hot) -> Vec<(String, Vec<TrendVideo>)> {
        let Some(u) = &h.vstar else {
            return Vec::new();
        };
        trend::starred_videos(&h.favs, &h.video_queries())
            .into_iter()
            .filter(|g| u == "*" || g.0 == *u)
            .map(|(u, mut xs)| {
                trend::sort_starred(&mut xs, h.vsort);
                (u, xs)
            })
            .collect()
    }

    /// 在影片分頁：畫面上還沒拿的縮圖背景拿（https 直接跟 YouTube 拿，不帶金鑰）
    fn want_video_thumbs(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(h) = self.hot.as_mut() else { return };
        if h.tab != Tab::Videos {
            return;
        }
        let ids: Vec<String> = Self::video_groups(h)
            .into_iter()
            .flat_map(|(_, _, xs)| xs)
            .map(|x| x.id.clone())
            .chain(
                Self::star_video_groups(h)
                    .into_iter()
                    .flat_map(|(_, xs)| xs)
                    .map(|x| x.id),
            )
            .filter(|id| !h.thumbs.contains_key(id))
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            h.thumbs.insert(id.clone(), None);
        }
        // shortcut: 一次一張、不存磁碟；影片多了再同時拿幾張、存起來
        cx.spawn(async move |this, cx| {
            for id in ids {
                let a = api.clone();
                let key = id.clone();
                let pic = cx
                    .background_executor()
                    .spawn(async move { a.yt_thumb(&key).ok().and_then(library::cover) })
                    .await;
                let alive = this.update(cx, |r, cx| {
                    if !r.same_api(&api) {
                        return false;
                    }
                    if let Some(h) = r.hot.as_mut() {
                        match pic {
                            Some(p) => h.thumbs.insert(id, Some(p)),
                            None => h.thumbs.remove(&id),
                        };
                        cx.notify();
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// 每分鐘看一次：十分鐘沒拿就重拿（側欄的數字、報告寫好的提示跟著變）；排程正在跑時每分鐘拿
    pub(crate) fn hot_tick(&mut self, cx: &mut Context<Self>) {
        if self.api.is_none() {
            return;
        }
        // 捲到哪記下來（存檔裡的跟現在不一樣才寫）；卡片上的「幾分前」跟著走
        if let Some(h) = self.hot.as_mut().filter(|_| self.section == Section::Hot) {
            if h.scrolls.each_ref().map(|s| f32::from(s.offset().y)) != h.prefs.scroll {
                h.save();
            }
            cx.notify();
        }
        let now = now_ms();
        let due = match &self.hot {
            None => true,
            Some(h) if h.loading => false,
            Some(h) => {
                let running = h.status.as_ref().is_some_and(|s| trend::is_running(s, now));
                let kicked = h.kicked.is_some_and(|k| now - k < trend::EVERY);
                let asking = h.report_run(now).is_some_and(|r| r.1.busy());
                let wait = if running || kicked || asking || h.failed {
                    60_000
                } else {
                    trend::EVERY
                };
                !matches!(h.loaded_at, Some(t) if now - t < wait)
            }
        };
        if due {
            self.load_hot(cx);
        }
    }

    /// 側欄「熱門」上的數字（沒看過的）；有新報告或 Reddit 被擋時要醒目（第二個是 true）
    pub(crate) fn hot_badge(&self) -> Option<(usize, bool)> {
        let h = self.hot.as_ref()?;
        let n = trend::unseen(&h.list.rows, &h.prefs.seen);
        let alert = !trend::new_reports(&h.reports, h.prefs.reports.as_deref()).is_empty()
            || h.feeds
                .as_ref()
                .and_then(|f| trend::reddit_notice(f, h.prefs.reddit_told.as_deref()))
                .is_some();
        (n > 0 || alert).then_some((n, alert))
    }

    /// 側欄「熱門」旁邊的字：更新中、更新失敗（第二個是紅）
    pub(crate) fn hot_state(&self) -> Option<(&'static str, bool)> {
        let h = self.hot.as_ref()?;
        if h.busy(now_ms()) {
            return Some(("更新中", false));
        }
        let failed = h.status.as_ref()?.ok == Some(false);
        failed.then_some(("更新失敗", true))
    }

    /// 切到熱門頁：看過的畫淡、上次開著的報告重開
    pub(crate) fn hot_opened(&mut self, cx: &mut Context<Self>) {
        if self.hot.is_none() {
            self.load_hot(cx);
        }
        let Some(h) = self.hot.as_mut() else { return };
        h.opened();
        if let Some(v) = &h.video {
            v.give(&serde_json::json!({ "hold": false }));
        }
        self.report_back(cx);
        self.want_video_thumbs(cx);
    }

    /// 接回上次開著的報告，只接一次
    fn report_back(&mut self, cx: &mut Context<Self>) {
        let Some(rep) = self.hot.as_mut().and_then(Hot::take_reopen) else {
            return;
        };
        let title = trend::report_title(&rep).to_owned();
        self.open_report(rep.name, title.into(), cx);
    }

    /// 離開熱門頁：影片先暫停（頁面藏起來聲音還會在），回來接著播；捲到哪記下來
    pub(crate) fn hot_left(&mut self) {
        let Some(h) = self.hot.as_mut() else { return };
        if let Some(v) = &h.video {
            v.give(&serde_json::json!({ "hold": true }));
        }
        h.save();
    }

    /// 重新拿一次開著的報告
    pub(crate) fn reload_report(&mut self, cx: &mut Context<Self>) {
        let open = self.hot.as_ref().and_then(|h| h.report.as_ref());
        if let Some((name, title)) = open.map(|r| (r.name.clone(), r.title.clone())) {
            self.open_report(name, title, cx);
        }
    }

    /// 打開一份報告：HTML 從後端拿、放記憶體，webview 開 `nook://app/report/<名字>`
    fn open_report(&mut self, name: String, title: SharedString, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        // 頁面只有一個：看報告就把書關掉（位置先送）
        if self.reading.is_some() {
            self.close_book(cx);
        }
        let Some(h) = self.hot.as_mut() else { return };
        h.reopen = None;
        h.report = Some(OpenReport {
            name: name.clone(),
            title,
            status: Some(OPENING.into()),
        });
        h.prefs.report = name.clone();
        h.save();
        let nth = self.wait("report", cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, n) = (api.clone(), name.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.trend_report(&n) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 等的時候換了帳號：舊金鑰已撤銷會回 401，不能拿它把新帳號登出
                if !r.same_api(&api) || !r.newest("report", nth) {
                    return;
                }
                if matches!(got, Err(ApiError::Unauthorized)) {
                    r.expired();
                    cx.notify();
                    return;
                }
                let Some(rep) = r
                    .hot
                    .as_mut()
                    .and_then(|h| h.report.as_mut())
                    .filter(|x| x.name == name)
                else {
                    return;
                };
                match got {
                    Ok(html) => {
                        rep.status = None;
                        // 報告的 sandbox 不准開新視窗，target=_blank 的連結按了沒反應；改成本頁，才會問到導覽檢查
                        let html = html.replace("_blank", "_self");
                        web::set_report(Some((name.clone(), html)));
                        r.show_page(format!("{}{name}", web::REPORT));
                    }
                    Err(e) => rep.status = Some(format!("拿不到報告：{e}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 在 App 裡播一支影片：從上次看到的地方開始（同用瀏覽器開的 `&t=`）
    fn open_video(
        &mut self,
        x: &TrendVideo,
        progress: Option<f64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !trend::video_id_ok(&x.id) {
            return;
        }
        self.show_video(x, trend::start_at(progress), true, window, cx);
        let Some(h) = self.hot.as_ref() else { return };
        for it in trend::play_changes(&h.favs, x, now_ms()) {
            self.sync_change(it, cx);
        }
    }

    /// 開著的影片和看到第幾秒記進檔裡；沒開著就清掉
    pub(crate) fn video_keep(&mut self) {
        let Some(h) = self.hot.as_mut() else { return };
        let open = h.video.as_ref().map(|v| trend::OpenVideo {
            item: v.item.clone(),
            at_s: v.save.last(),
            ..Default::default()
        });
        if open != h.prefs.open {
            h.prefs.open = open;
            h.save();
        }
    }

    /// 開 App 接回上次的影片：停在那一秒，不多記一筆播放紀錄
    pub(crate) fn video_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.hot.as_ref().and_then(|h| h.prefs.open.clone());
        if let Some(o) = open.filter(|o| trend::video_id_ok(&o.item.id)) {
            self.show_video(&o.item, o.at_s, false, window, cx);
        }
    }

    /// 開這支的頁面，從第 start 秒；play 是一打開就播
    fn show_video(
        &mut self,
        x: &TrendVideo,
        start: i64,
        play: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_video(cx);
        self.close_report();
        let Some(h) = self.hot.as_mut() else { return };
        h.fail_note = None;
        h.reopen = None;
        let mut queue: Vec<TrendVideo> = Self::star_video_groups(h)
            .into_iter()
            .flat_map(|(_, xs)| xs)
            .collect();
        if !queue.iter().any(|q| q.id == x.id) {
            queue.clear();
        }
        web::set_video(Some((x.id.clone(), start, play)));
        let page = web::Slot::default();
        web::open(&page, web::Kind::Video, window, cx);
        h.video = Some(OpenVideo {
            item: x.clone(),
            ready: false,
            extra: None,
            title: x.title.clone().unwrap_or_else(|| x.id.clone()).into(),
            page,
            save: trend::YtSave::new(start, now_ms()),
            plays: false,
            blocked: false,
            outside_at: None,
            queue,
            bad: Vec::new(),
        });
        let id = x.id.clone();
        cx.spawn(async move |this, cx| {
            let a = id.clone();
            let got = cx
                .background_executor()
                .spawn(async move { yt::extra(&a) })
                .await;
            let _ = this.update(cx, |r, _| {
                let open = r.hot.as_mut().and_then(|h| h.video.as_mut());
                let Some(v) = open.filter(|v| v.item.id == id) else {
                    return;
                };
                // 拿不到就沒有字幕、背光用縮圖，影片照播
                v.extra = Some(got.unwrap_or_else(|e| {
                    eprintln!("nook: 拿不到影片的預覽小圖和字幕：{e}");
                    yt::Extra::default()
                }));
                v.give_extra();
            });
        })
        .detach();
        cx.notify();
    }

    /// 開著的 YouTube 影片的片名（「在聊：…」用）；開著的不是 id 是 None
    pub(crate) fn video_title_of(&self, id: &str) -> Option<String> {
        let v = self.hot.as_ref()?.video.as_ref()?;
        (v.item.id == id).then(|| v.title.to_string())
    }

    /// 正在看的影片給 Natasha：播到哪、那一段字幕；後端沒有這支的資料，片名、頻道另外帶
    pub(crate) fn video_at(&self) -> Option<(MediaAt, Vec<String>)> {
        let v = self.hot.as_ref()?.video.as_ref()?;
        let t = v.save.last();
        let cap = v.extra.as_ref().and_then(|x| yt::near(&x.cap, t));
        let about = [
            Some(format!("YouTube 影片，播到第 {} 分 {} 秒", t / 60, t % 60)),
            Some(format!("片名：{}", v.title)),
            v.item.channel.as_ref().map(|c| format!("頻道：{c}")),
            cap.is_none().then(|| "這一段沒有字幕".to_string()),
        ]
        .into_iter()
        .flatten()
        // 一段最多 100 字（Seeing::fit 也會截）
        .map(|s| s.chars().take(100).collect())
        .collect();
        let media = MediaAt {
            id: v.item.id.clone(),
            position_ms: Some(t * 1000),
            selection: cap,
            transcript: None,
        };
        Some((media, about))
    }

    /// 整理重點要帶的：影片 id、問句、整份字幕；字幕還沒拿到或沒有就不能整理
    pub(crate) fn video_transcript(&self) -> Option<(String, String, String)> {
        let v = self.hot.as_ref()?.video.as_ref()?;
        let cap = &v.extra.as_ref()?.cap;
        let (text, cut) = yt::transcript(cap, TRANSCRIPT_MAX);
        (!text.is_empty()).then(|| {
            let ask = trend::notes_ask(&v.title, cut);
            (v.item.id.clone(), ask, text)
        })
    }

    /// 影片頁標題列的「整理重點」：（字、說明、按得到嗎）
    pub(crate) fn video_notes_btn(&self) -> (&'static str, &'static str, bool) {
        let Some((h, v)) = self.hot.as_ref().and_then(|h| Some((h, h.video.as_ref()?))) else {
            return ("整理重點", "", false);
        };
        if self.natasha_noting(&v.item.id) {
            return ("整理中…", "Natasha 在讀字幕，寫好會出現在影片下面", false);
        }
        let label = match trend::note(&h.favs, &v.item.id) {
            Some(_) => "重寫重點",
            None => "整理重點",
        };
        match &v.extra {
            None => (label, "在拿字幕", false),
            Some(x) if x.cap.is_empty() => (label, "這支影片沒有字幕，不能整理", false),
            Some(_) => (label, "請 Natasha 讀整份字幕，寫成一句總結和幾條重點", true),
        }
    }

    /// 她寫好的重點存起來，順手展開
    pub(crate) fn video_note_save(&mut self, id: &str, text: String, cx: &mut Context<Self>) {
        self.sync_change(trend::set_note(id, &text, now_ms()), cx);
        if let Some(h) = self.hot.as_ref().filter(|h| !trend::notes_open(&h.favs)) {
            let it = trend::set_panel(&h.favs, "notesOpen", true, now_ms());
            self.sync_change(it, cx);
        }
    }

    /// 影片下面的「重點」：有人整理過（同步上來的）才有，按一下展開，最高 240，拖上面那條可以改
    pub(crate) fn video_notes(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let h = self.hot.as_ref()?;
        let text = trend::note(&h.favs, &h.video.as_ref()?.item.id)?.to_owned();
        let open = trend::notes_open(&h.favs);
        let first = text.lines().next().unwrap_or_default().to_owned();
        let head = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(6.))
            .child(
                Button::new("video-notes")
                    .ghost()
                    .small()
                    .label("重點")
                    .icon(if open {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    })
                    .on_click(cx.listener(move |r, _, _, cx| {
                        let Some(h) = r.hot.as_ref() else { return };
                        let it = trend::set_panel(&h.favs, "notesOpen", !open, now_ms());
                        r.sync_change(it, cx);
                    })),
            )
            .when(open, |d| {
                d.child(
                    Clipboard::new("copy-notes")
                        .value(text.clone())
                        .tooltip("複製重點")
                        .accessibility_label("複製重點"),
                )
            })
            .when(!open, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(tx(13.))
                        .text_color(rgb(t.muted))
                        .child(first),
                )
            });
        let body = open.then(|| {
            div()
                .id("video-notes-text")
                .relative()
                .max_h(px(self.pane_auto(&VIDEO_NOTES, VIDEO_NOTES.def)))
                .overflow_y_scroll()
                .px(px(16.))
                .pb(px(12.))
                .text_size(tx(13.))
                .line_height(relative(1.7))
                .child(text)
                .child(measure(&VIDEO_NOTES))
        });
        // 線放在影片（原生頁面，收不到滑鼠）和卡片中間那 14 的空
        let line = open.then(|| {
            (div().absolute().top(px(-7.)).left_0().right_0()).child(self.splitter_at(
                &VIDEO_NOTES,
                VIDEO_NOTES.def,
                t,
                cx,
            ))
        });
        let card = ui::card(t).child(head).children(body);
        Some(
            (div().relative().flex_none())
                .child(card)
                .children(line)
                .into_any_element(),
        )
    }

    /// 影片頁的背光、字卡現在開著沒（跟面板同一筆設定）
    pub(crate) fn video_glow(&self) -> bool {
        self.hot
            .as_ref()
            .is_none_or(|h| trend::panel_on(&h.favs, "glow"))
    }

    /// 按了「背光」：記起來（同步），頁面馬上換，影片不重載
    pub(crate) fn toggle_glow(&mut self, cx: &mut Context<Self>) {
        let on = !self.video_glow();
        let Some(h) = self.hot.as_ref() else { return };
        if let Some(v) = &h.video {
            v.give(&serde_json::json!({ "glow": on }));
        }
        let it = trend::set_panel(&h.favs, "glow", on, now_ms());
        self.sync_change(it, cx);
    }

    #[cfg(debug_assertions)]
    pub(crate) fn debug_open_video(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let x = TrendVideo {
            title: Some(format!("測試 {id}")),
            channel: Some("測試頻道".into()),
            views: Some("觀看次數：123次".into()),
            id,
            ..Default::default()
        };
        self.open_video(&x, None, window, cx);
    }

    /// 關掉影片：最後的位置寫回 progress，頁面丟掉
    pub(crate) fn close_video(&mut self, cx: &mut Context<Self>) {
        let Some(mut v) = self.hot.as_mut().and_then(|h| h.video.take()) else {
            return;
        };
        web::set_video(None);
        let now = now_ms();
        if let Some(t) = v.save.close(now) {
            self.sync_change(trend::progress_change(&v.item.id, t, now), cx);
        }
        cx.notify();
    }

    /// 影片頁的程序死了：位置照存、關掉，說一聲（同手機）
    pub(crate) fn video_gone(&mut self, cx: &mut Context<Self>) {
        self.video_lost("影片播放器當掉了，再點一次", cx);
    }

    pub(crate) fn video_lost(&mut self, why: &'static str, cx: &mut Context<Self>) {
        if self.hot.as_ref().is_none_or(|h| h.video.is_none()) {
            return;
        }
        self.close_video(cx);
        if let Some(h) = self.hot.as_mut() {
            h.fail_note = Some(why.into());
        }
    }

    /// 收藏連續播：換到清單的上一支、下一支，從頭播
    fn step_video(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.hot.as_ref().and_then(|h| h.video.as_ref()) else {
            return;
        };
        let Some(x) = v.next(by).cloned() else { return };
        // 照點開時的順序播下去：中途改了收藏、換了「看」都不影響這一輪
        let (queue, bad) = (v.queue.clone(), v.bad.clone());
        self.open_video(&x, None, window, cx);
        if let Some(v) = self.hot.as_mut().and_then(|h| h.video.as_mut()) {
            v.queue = queue;
            v.bad = bad;
        }
    }

    /// 影片標題右邊：上一支、第幾支、下一支（從收藏點開、有兩支以上才有）
    pub(crate) fn video_queue_bar(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.hot.as_ref()?.video.as_ref()?;
        let at = v.queue.iter().position(|x| x.id == v.item.id)?;
        if v.queue.len() < 2 {
            return None;
        }
        let step = |id, icon, tip, by: isize, cx: &mut Context<Self>| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .tooltip(tip)
                .accessibility_label(tip)
                .disabled(v.next(by).is_none())
                .on_click(cx.listener(move |r, _, w, cx| r.step_video(by, w, cx)))
        };
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .child(step(
                    "video-prev",
                    IconName::ChevronLeft,
                    "收藏的上一支",
                    -1,
                    cx,
                ))
                .child(
                    div()
                        .text_size(tx(13.))
                        .text_color(rgb(t.muted))
                        .child(format!("收藏 {}／{}", at + 1, v.queue.len())),
                )
                .child(step(
                    "video-next",
                    IconName::ChevronRight,
                    "收藏的下一支（播完會自己接著播）",
                    1,
                    cx,
                ))
                .into_any_element(),
        )
    }

    /// 正在播的影片用系統瀏覽器開（id 是 App 自己的，從最後回報的地方接著看）
    pub(crate) fn video_outside(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.hot.as_ref().and_then(|h| h.video.as_ref()) else {
            return;
        };
        if let Some(u) = trend::watch_url(&v.item.id, Some(v.save.last() as f64)) {
            cx.open_url(&u);
        }
    }

    /// 影片頁送來的：位置照節流寫回 progress（id 不是 App 開的那支就丟），不准嵌入就改顯示提示
    pub(crate) fn on_video(
        &mut self,
        m: web::VideoMsg,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use nook_core::trend::YtMsg;
        let Some(h) = self.hot.as_mut() else { return };
        let Some(v) = h.video.as_mut() else { return };
        match m {
            web::VideoMsg::NewWindow => {
                let now = now_ms();
                if v.outside_at.is_some_and(|t| now.saturating_sub(t) < 3_000) {
                    eprintln!("nook: 3 秒內又要開新視窗，不理");
                    return;
                }
                v.outside_at = Some(now);
                self.video_outside(cx)
            }
            web::VideoMsg::Page(YtMsg::Progress { id, t, paused }) => {
                if id != v.item.id {
                    eprintln!("nook: 丟掉不是正在播那支的影片進度");
                    return;
                }
                v.plays = !paused;
                let now = now_ms();
                if let Some(t) = v.save.feed(t, paused, now) {
                    eprintln!("nook: 影片進度寫回 {t} 秒");
                    let it = trend::progress_change(&v.item.id, t, now);
                    self.sync_change(it, cx);
                }
            }
            web::VideoMsg::Page(YtMsg::Ready) => {
                v.ready = true;
                v.give(&serde_json::json!({
                    "title": v.title,
                    "channel": v.item.channel.as_deref().unwrap_or(""),
                    "views": v.item.views.as_deref().unwrap_or(""),
                    "published": v.item.published.as_deref().unwrap_or(""),
                    "glow": trend::panel_on(&h.favs, "glow"),
                    "card": trend::panel_on(&h.favs, "card"),
                    "hold": self.section != Section::Hot,
                }));
                v.give_extra();
            }
            web::VideoMsg::Page(YtMsg::Ended(id)) => {
                if id == v.item.id {
                    self.step_video(1, window, cx);
                }
            }
            web::VideoMsg::Page(YtMsg::Card(on)) => {
                let it = trend::set_panel(&h.favs, "card", on, now_ms());
                self.sync_change(it, cx);
            }
            web::VideoMsg::Page(YtMsg::Error(code)) => {
                eprintln!("nook: YouTube 播放器錯誤 {code}");
                if trend::yt_not_embeddable(code) {
                    v.blocked = true;
                    v.bad.push(v.item.id.clone());
                    cx.notify();
                    // 收藏連續播：跳過不准嵌入的；都不能播就停在這支的提示
                    self.step_video(1, window, cx);
                }
            }
        }
    }

    /// 回報告清單（頁面換回閱讀器的空白頁、記憶體裡的報告清掉）
    pub(crate) fn close_report(&mut self) {
        let Some(h) = self.hot.as_mut() else { return };
        let Some(rep) = h.report.take() else { return };
        h.prefs.report.clear();
        web::set_report(None);
        if rep.status.is_none() {
            self.show_page(web::START.into());
        }
    }

    /// 熱門標題列右邊：熱門｜影片｜報告、更新時間或錯誤、重新整理
    pub(crate) fn hot_bar(
        &self,
        h: &Hot,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let list_at = h.list.at.as_deref().and_then(trend::iso_ms);
        let state = h
            .status
            .as_ref()
            .map(|s| trend::status_line(s, list_at, now_ms(), tz_min()));
        // 失敗的原因可以複製
        let failed = state.as_ref().filter(|s| s.red).map(|s| s.text.clone());
        let busy = h.busy(now_ms());
        let tab = |id: &'static str, label: String, on: Tab, cx: &mut Context<Self>| {
            ui::tab(id, label, on == h.tab, t).on_click(cx.listener(move |r, _, _, cx| {
                if let Some(h) = r.hot.as_mut() {
                    // 再按一次同一個分頁：回最上面
                    if h.tab == on {
                        h.top();
                    }
                    h.tab = on;
                    h.reopen = None;
                    if on == Tab::Reports {
                        h.prefs.saw_reports(&h.reports);
                    }
                    h.save();
                }
                r.want_video_thumbs(cx);
                cx.notify();
            }))
        };
        let n_videos = h.videos.as_ref().map_or(0, |v| {
            trend::shown_videos(
                v,
                &h.video_queries(),
                &trend::muted(&h.favs),
                &trend::starred(&h.favs),
            )
            .len()
        });
        vec![
            ui::well(t)
                .child(tab("tab-hot", "熱門".into(), Tab::Hot, cx))
                .child(tab(
                    "tab-videos",
                    h.label("影片", "videos", n_videos),
                    Tab::Videos,
                    cx,
                ))
                .child(tab(
                    "tab-reports",
                    h.label("報告", "reports", h.reports.len()),
                    Tab::Reports,
                    cx,
                ))
                .into_any_element(),
            div().flex_1().into_any_element(),
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(2.))
                .text_size(tx(12.))
                .children(state.map(|s| {
                    let full = s.text.clone();
                    div()
                        .id("hot-status")
                        .truncate()
                        .text_color(rgb(if s.red { t.series5 } else { t.muted }))
                        .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
                        .child(s.text)
                }))
                .children(failed.map(|s| copy("copy-status", s)))
                .into_any_element(),
            Button::new("hot-run")
                .ghost()
                .xsmall()
                .loading(busy)
                .text_color(rgb(t.muted))
                .label(if busy { "更新中" } else { "現在更新" })
                .tooltip("請家裡的 Mac 現在抓一輪（各站首頁、我的主題、影片）")
                .on_click(cx.listener(|r, _, _, cx| r.trend_run("all", cx)))
                .into_any_element(),
            Button::new("hot-refresh")
                .ghost()
                .small()
                .icon(IconName::RefreshCw)
                .tooltip("重新拿一次（不叫 Mac 抓）")
                .accessibility_label("重新拿一次")
                .on_click(cx.listener(|r, _, _, cx| r.load_hot(cx)))
                .into_any_element(),
        ]
    }

    /// 給 Natasha 看的（#1196）：熱門、影片、報告三個分頁上列的標題，照畫面的分組和順序
    pub(crate) fn hot_seen(&self) -> Vec<String> {
        let Some(h) = &self.hot else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let group = |title: &str, xs: Vec<String>, out: &mut Vec<String>| {
            if !title.is_empty() {
                out.push(format!("【{title}】"));
            }
            out.extend(xs);
        };
        match h.tab {
            Tab::Hot => {
                out.push("熱門".to_owned());
                let my = h.my_topics();
                let topics = |xs: &[&TrendRow]| xs.iter().map(|r| r.topic.clone()).collect();
                if let Pick::Starred(u) = &h.pick {
                    let all = [my.clone(), h.list.cats.clone()].concat();
                    for (g, xs) in trend::starred_cards(&h.favs, &all) {
                        if u == "*" || g == *u {
                            let xs: Vec<&TrendRow> = xs.iter().collect();
                            group(&trend::star_group_title(&g), topics(&xs), &mut out);
                        }
                    }
                } else {
                    let p = h.pick.key();
                    for (title, xs) in hot::pick(&h.list, &my, &p, &h.site, h.sort, now_ms()) {
                        group(&title, topics(&xs), &mut out);
                    }
                }
            }
            Tab::Videos => {
                out.push("影片".to_owned());
                let name = |x: &TrendVideo| x.title.clone().unwrap_or_else(|| x.id.clone());
                for (u, xs) in Self::star_video_groups(h) {
                    group(
                        &trend::star_group_title(&u),
                        xs.iter().map(name).collect(),
                        &mut out,
                    );
                }
                for (q, _, xs) in Self::video_groups(h) {
                    group(&q, xs.into_iter().map(name).collect(), &mut out);
                }
            }
            Tab::Reports => {
                out.push("報告".to_owned());
                out.extend(h.reports.iter().map(|r| {
                    if r.topic.is_empty() {
                        r.name.clone()
                    } else {
                        r.topic.clone()
                    }
                }));
            }
        }
        out
    }

    /// 給 Natasha 的 context：熱門在哪個分頁、開著哪份報告
    pub(crate) fn hot_at(&self) -> (&'static str, Option<String>) {
        match &self.hot {
            Some(h) if h.tab == Tab::Reports => {
                ("reports", h.report.as_ref().map(|r| r.name.clone()))
            }
            Some(h) if h.tab == Tab::Videos => ("videos", None),
            _ => ("hot", None),
        }
    }

    /// 要提示一次的事（報告寫好了、Reddit 被擋），按 ✕ 記成提示過
    fn hot_notices(&self, h: &Hot, t: &Tokens, cx: &mut Context<Self>) -> Option<gpui_kit::Div> {
        let mut v = Vec::new();
        if let Some(n) = &h.fail_note {
            v.push(notice(
                "notice-fail",
                IconName::TriangleAlert,
                t.warn,
                n.to_string(),
                cx,
                |h| h.fail_note = None,
            ));
        }
        if let Some(n) = &h.sync_note {
            v.push(notice(
                "notice-sync",
                IconName::TriangleAlert,
                t.warn,
                n.to_string(),
                cx,
                |h| h.sync_note = None,
            ));
        }
        let new = trend::new_reports(&h.reports, h.prefs.reports.as_deref());
        if !new.is_empty() {
            let names: Vec<&str> = new.iter().map(|r| trend::report_title(r)).collect();
            v.push(notice(
                "notice-reports",
                IconName::FileText,
                t.accent,
                format!("報告寫好了：{}（在「報告」分頁）", names.join("、")),
                cx,
                |h| h.prefs.saw_reports(&h.reports),
            ));
        }
        if let Some(text) = h
            .feeds
            .as_ref()
            .and_then(|f| trend::reddit_notice(f, h.prefs.reddit_told.as_deref()))
        {
            v.push(notice(
                "notice-reddit",
                IconName::TriangleAlert,
                t.warn,
                text,
                cx,
                |h| {
                    h.prefs.reddit_told = h
                        .feeds
                        .as_ref()
                        .and_then(|f| f.reddit_blocked())
                        .map(str::to_owned);
                },
            ));
        }
        (!v.is_empty()).then(|| ui::notes(t).children(v))
    }

    /// 抓不到、太久沒讀，上面又沒有鈕可以標的來源（`shown` 是有鈕的站）：滑過看原因，點了在下面寫出來
    fn hot_sources(
        &self,
        v: &[trend::Source],
        shown: &[String],
        h: &Hot,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let v: Vec<_> = (v.iter())
            // 首頁那幾站一則都沒有的也要說，不然那站就這樣不見了
            .filter(|s| {
                level_color(s.level, t).is_some()
                    || s.feed.is_some() && s.level == trend::Level::Off
            })
            .filter(|s| s.feed.as_ref().is_none_or(|f| !shown.contains(f)))
            .cloned()
            .collect();
        if v.is_empty() {
            return None;
        }
        let why = h.why.and_then(|i| v.get(i)).and_then(|s| s.why.clone());
        let cells = v.into_iter().enumerate().map(|(i, s)| {
            let c = level_color(s.level, t).unwrap_or(t.muted);
            div()
                .id(("source", i))
                .h(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(rgb(t.muted))
                .when_some(s.why, |d, w| {
                    d.cursor_pointer()
                        .hover(|d| d.text_color(rgb(t.fg)))
                        .tooltip(move |win, cx| Tooltip::new(w.clone()).build(win, cx))
                        .on_click(cx.listener(move |r, _, _, cx| {
                            if let Some(h) = r.hot.as_mut() {
                                h.why = (h.why != Some(i)).then_some(i);
                            }
                            cx.notify();
                        }))
                })
                .child(ui::dot(c).size(px(6.)))
                .child(s.text)
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .text_size(tx(12.))
                .child(
                    ui::filters("沒讀到的", NAME_W, t)
                        .child(ui::wrap().gap_x(px(16.)).pl(px(12.)).children(cells)),
                )
                .children(why.map(|w| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .pl(px(NAME_W + 12.))
                        .text_color(rgb(t.muted))
                        .child(div().min_w_0().child(w.clone()))
                        .child(copy("copy-source", w))
                }))
                .into_any_element(),
        )
    }

    pub(crate) fn hot_view(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        if self.api.is_none() {
            return self.shelf_view(t, cx);
        }
        let Some(h) = &self.hot else {
            return div().into_any_element();
        };
        let slow = h.loading && h.loaded_at.is_none() && self.waits.late("hot");
        let note = h.note.clone().map(|n| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(tx(13.))
                .text_color(rgb(t.muted))
                .child(div().min_w_0().child(n.clone()))
                .when(slow, |d| {
                    d.child("比平常久")
                        .child(late::retry("hot", cx, Self::load_hot))
                })
                .when(h.failed, |d| {
                    d.child(copy("copy-note", n))
                        .child(late::retry("hot", cx, Self::load_hot))
                })
        });
        let notices = self.hot_notices(h, t, cx);
        if h.tab == Tab::Videos {
            return self.videos_view(h, notices, note, t, cx);
        }
        if h.tab == Tab::Reports {
            let (now, tz) = (now_ms(), tz_min());
            let add = self.add_box(h, t, cx);
            // 一行放幾個字：扣掉左右留白、圖示
            let line = (h.width.get().min(LIST_W) - 24. - 29.) / unpx(tx(15.));
            let row =
                |i: usize, rep: &TrendReport| {
                    let title: SharedString = if rep.topic.is_empty() {
                        rep.name.clone()
                    } else {
                        rep.topic.clone()
                    }
                    .into();
                    let name = rep.name.clone();
                    let open = title.clone();
                    ui::row(("report", i), t)
                        .w_full()
                        .max_w(px(LIST_W))
                        .flex()
                        .gap(px(12.))
                        .cursor_pointer()
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.open_report(name.clone(), open.clone(), cx)
                        }))
                        .child(
                            Icon::new(IconName::FileText)
                                .size(px(17.))
                                .mt(px(3.))
                                .flex_none()
                                .text_color(rgb(t.muted)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .text_size(tx(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .line_clamp(2)
                                        .text_ellipsis()
                                        .child(ui::clipped(&title, line, 2)),
                                )
                                .children(rep.at.as_ref().and_then(trend::value_ms).map(|a| {
                                    div()
                                        .text_size(tx(12.))
                                        .text_color(rgb(t.muted))
                                        .child(trend::stamp(a, now, tz))
                                })),
                        )
                };
            let none = (h.reports.is_empty() && h.note.is_none()).then(|| {
                ui::empty(
                    Lucide::Telescope,
                    "還沒有報告",
                    Some("在上面打一個題目，或在熱門的一則按「深入查」，寫好會出現在這裡".into()),
                    t,
                )
            });
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(16.))
                .children(notices)
                .children(add)
                .children(note)
                .children(
                    h.report_run(now)
                        .map(|(q, run)| note_row(("report-run", 0), run.text(&q), !run.busy(), t)),
                )
                .child(
                    div()
                        .id("reports")
                        .flex_1()
                        .min_h_0()
                        .mx(px(-12.))
                        .overflow_y_scroll()
                        .track_scroll(&h.scrolls[Tab::Reports as usize])
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .pb(px(32.))
                        .child(media::width_probe(h.width.clone()))
                        .children(h.reports.iter().enumerate().map(|(i, x)| row(i, x)))
                        .children(none)
                        .children(self.dive_ideas(h, t, cx)),
                )
                .into_any_element();
        }
        let status = trend::sources(h.feeds.as_ref(), h.l30.as_deref(), now_ms());
        let (now, tz) = (now_ms(), tz_min());
        let since = h.list.since.as_deref();
        let my = h.my_topics();
        // 選 p 又選 site 時有幾張（chip 上的數字）
        let count = |p: &str, site: &str| -> usize {
            hot::pick(&h.list, &my, p, site, trend::Sort::Hot, now)
                .iter()
                .map(|s| s.1.len())
                .sum()
        };
        let pick = |id: SharedString, label: String, p: Pick, cx: &mut Context<Self>| {
            let on = match &p {
                // 看任一組收藏時，上排的「收藏」也亮著
                Pick::Starred(u) if u == "*" && id.as_ref() == "star" => {
                    matches!(h.pick, Pick::Starred(_))
                }
                _ => h.pick == p,
            };
            ui::chip(id, label, on, t).on_click(cx.listener(move |r, _, _, cx| {
                if let Some(h) = r.hot.as_mut() {
                    h.pick = p.clone();
                    h.top();
                    h.save();
                }
                cx.notify();
            }))
        };
        let n_up = count("rising", &h.site);
        let n_new = count("new", &h.site);
        let mut cats = vec![pick(
            "cat".into(),
            h.label("全部", "list", count("all", &h.site)),
            Pick::All,
            cx,
        )];
        // 收藏照收藏時在哪分組：先我的主題、再分類、再其他的（同面板）
        let stars = trend::starred_cards(&h.favs, &[my.clone(), h.list.cats.clone()].concat());
        let n_star: usize = stars.iter().map(|g| g.1.len()).sum();
        if n_star > 0 {
            cats.push(pick(
                "star".into(),
                format!("收藏 {n_star}"),
                Pick::Starred("*".into()),
                cx,
            ));
        }
        // 看收藏、分了不只一組：全部收藏、各組
        let mut subs = Vec::new();
        if matches!(h.pick, Pick::Starred(_)) && stars.len() > 1 {
            subs.push(pick(
                "star-sub".into(),
                "全部收藏".into(),
                Pick::Starred("*".into()),
                cx,
            ));
            for (u, xs) in &stars {
                subs.push(pick(
                    format!("star-sub-{u}").into(),
                    format!("{} {}", if u.is_empty() { "其他" } else { u }, xs.len()),
                    Pick::Starred(u.clone()),
                    cx,
                ));
            }
        }
        if n_up > 0 || h.pick == Pick::Rising {
            cats.push(pick(
                "rising".into(),
                format!("升溫 {n_up}"),
                Pick::Rising,
                cx,
            ));
        }
        if n_new > 0 || h.pick == Pick::New {
            cats.push(pick("new".into(), format!("新進榜 {n_new}"), Pick::New, cx));
        }
        let mut chosen = None;
        for c in &h.list.cats {
            let p = Pick::Cat(c.clone());
            let n = count(&p.key(), &h.site);
            if n > 0 || h.pick == p {
                if h.pick == p {
                    chosen = Some(cats.len());
                }
                cats.push(pick(format!("cat-{c}").into(), format!("{c} {n}"), p, cx));
            }
        }
        // 分類有二十個：先排一行，選到的一定看得到，其他按「更多」
        let fit = ((h.width.get() - NAME_W - 90. - CAT_W) / CAT_W).max(5.) as usize;
        let rest = cats.len().saturating_sub(fit);
        if rest > 1 {
            let mut hidden = rest;
            if !h.cats_all {
                let on = chosen.filter(|&i| i >= fit).map(|i| cats.swap_remove(i));
                hidden -= usize::from(on.is_some());
                cats.truncate(fit);
                cats.extend(on);
            }
            let label = if h.cats_all {
                "收起".to_owned()
            } else {
                format!("更多 {hidden}")
            };
            cats.push(
                ui::chip("cats-all", label, false, t)
                    .tooltip(if h.cats_all {
                        "只留前面幾個分類"
                    } else {
                        "看全部的分類"
                    })
                    .on_click(cx.listener(|r, _, _, cx| {
                        if let Some(h) = r.hot.as_mut() {
                            h.cats_all = !h.cats_all;
                        }
                        cx.notify();
                    })),
            );
        }
        // 來源站跟上面的分類一起篩；收藏不照站篩
        let mut shown = Vec::new();
        let sites = trend::lists(h.feeds.as_ref())
            .feeds
            .iter()
            .filter(|_| !matches!(h.pick, Pick::Starred(_)))
            .filter_map(|d| {
                let f = d.id.clone();
                let n = count(&h.pick.key(), &f);
                let on = h.site == f;
                (n > 0 || on).then(|| {
                    shown.push(f.clone());
                    let state = status.iter().find(|s| s.feed.as_ref() == Some(&f));
                    let tip = if on {
                        "再按一次看全部的站"
                    } else {
                        "只看這一站（跟上面選的分類一起算）"
                    };
                    let why = state.map(|s| match &s.why {
                        Some(w) => format!("{}：{w}\n", s.text),
                        None => format!("{}讀的\n", s.text),
                    });
                    ui::chip(
                        SharedString::from(format!("site-{f}")),
                        format!("{} {n}", d.name),
                        on,
                        t,
                    )
                    // 抓不到、太久沒讀才標點；好的滑過看幾分前讀的
                    .children(state.and_then(|s| level_color(s.level, t)).map(ui::dot))
                    .tooltip(why.unwrap_or_default() + tip)
                    .on_click(cx.listener(move |r, _, _, cx| {
                        if let Some(h) = r.hot.as_mut() {
                            h.site = if on { String::new() } else { f.clone() };
                            h.top();
                            h.save();
                        }
                        cx.notify();
                    }))
                })
            })
            .collect::<Vec<_>>();
        let sources = self.hot_sources(&status, &shown, h, t, cx);
        let sorts = sort_menu(
            "hot-sort",
            trend::Sort::ALL.map(|k| (k, k.label())).to_vec(),
            h.sort,
            t,
            cx,
            |r, k, cx| {
                if let Some(h) = r.hot.as_mut() {
                    h.sort = k;
                    h.top();
                    h.save();
                }
                cx.notify();
            },
        );
        // 我的主題：每個帶 ✕（拿掉，收藏的會留著）
        let mut topics = Vec::new();
        let busy = h.busy(now);
        for q in &my {
            let n = h.list.topics.get(q).map_or(0, Vec::len);
            let finding = n == 0 && busy && !trend::topic_searched(q, h.topics.as_ref());
            let group = SharedString::from(format!("topic-word-{q}"));
            topics.push(
                div()
                    .group(group.clone())
                    .flex()
                    .items_center()
                    .child(
                        pick(
                            format!("topic-{q}").into(),
                            if finding {
                                format!("{q} 搜尋中")
                            } else {
                                h.label(q, "list", n)
                            },
                            Pick::Topic(q.clone()),
                            cx,
                        )
                        .loading(finding),
                    )
                    .child(ui::actions(group).ml(px(-6.)).children(drop_word(
                        h,
                        "hot_topic",
                        q,
                        t,
                        cx,
                    )))
                    .into_any_element(),
            );
        }
        // 看收藏：一組一段，照收藏的順序（不跟著排列）
        let star_groups: Vec<(&str, Vec<&TrendRow>)> = match &h.pick {
            Pick::Starred(u) => stars
                .iter()
                .filter(|g| u == "*" || g.0 == *u)
                .map(|(g, xs)| (g.as_str(), xs.iter().collect()))
                .collect(),
            _ => Vec::new(),
        };
        let sections = match &h.pick {
            Pick::Starred(_) => Vec::new(),
            p => hot::pick(&h.list, &my, &p.key(), &h.site, h.sort, now),
        };
        // 選了我的一個主題：正在搜、還沒有結果、各站的錯誤
        let topic_notes = match &h.pick {
            Pick::Topic(q) => {
                let n = h.list.topics.get(q).map_or(0, Vec::len);
                trend::topic_notes(
                    q,
                    (!h.saved.raw("list").is_null()).then_some(n),
                    h.topics.as_ref(),
                    busy,
                )
            }
            _ => Vec::new(),
        };
        // 標記只是有顏色的小字，不再一顆一顆墊底
        let mark = |s: String, c: u32| div().flex_none().text_color(rgb(c)).child(s);
        let lists = trend::lists(h.feeds.as_ref());
        let dot = |feed: Option<&str>| ui::dot(feed_color(feed, lists, t));
        // 卡片裡的連結：點了只開它，不算點卡片
        let link =
            |id: (SharedString, usize), label: String, url: String, cx: &mut Context<Self>| {
                div()
                    .id(id)
                    .truncate()
                    .text_color(rgb(t.accent))
                    .cursor_pointer()
                    .hover(|d| d.underline())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.open_url(&url);
                    }))
                    .child(label)
            };
        // 時間是畫的當下算的（不每分鐘重畫，切頁、重新整理時更新）
        let run = h.report_run(now);
        let key = |i: usize| SharedString::from(format!("hot-{i}"));
        let two = h.width.get() >= LIST_TWO_W;
        let row_w = if two {
            (h.width.get() - 4.) / 2.
        } else {
            h.width.get().min(LIST_W)
        };
        let card = |i: usize, lead: bool, r: &TrendRow, cx: &mut Context<Self>| {
            let meta = [Some(hot::site_line(r)), trend::when_text(r, now, tz)]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            let why = hot::why_line(r).map(str::to_owned);
            let url = hot_link(r).map(str::to_owned);
            let topic = r.topic.clone();
            let links: Vec<&str> = trend::links(r).collect();
            let full = trend::full_text(r);
            let has_more = full.is_some() || r.top_comment.is_some() || !links.is_empty();
            let opened = h.open.contains(&r.topic);
            let report = trend::report_of(&h.reports, &r.topic).map(|x| x.name.clone());
            let diving = run
                .as_ref()
                .filter(|(q, _)| trend::ask_topic(&r.topic).as_ref() == Some(q));
            let dive = report.is_none().then(|| {
                let busy = diving.is_some_and(|(_, x)| x.busy());
                let topic = r.topic.clone();
                Button::new((key(i), 5))
                    .ghost()
                    .xsmall()
                    .icon(Lucide::Telescope)
                    .loading(busy)
                    .label(if busy { "查詢中" } else { "深入查" })
                    .tooltip(DEEP_TIP)
                    .on_click(cx.listener(move |r, _, _, cx| {
                        cx.stop_propagation();
                        r.ask_report(&topic, cx);
                    }))
            });
            let dive_note = diving
                .filter(|(_, x)| !x.busy())
                .map(|(q, x)| note_row(("dive-note", i), x.text(q), true, t));
            let key = key(i);
            let toggle = has_more.then(|| {
                let topic = r.topic.clone();
                Button::new((key.clone(), 1))
                    .ghost()
                    .xsmall()
                    .icon(if opened {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    })
                    .label(if opened { "收起" } else { "更多" })
                    .on_click(cx.listener(move |r, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(h) = r.hot.as_mut() {
                            if !h.open.remove(&topic) {
                                h.open.insert(topic.clone());
                            }
                        }
                        cx.notify();
                    }))
            });
            let more = opened.then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .pt(px(4.))
                    .text_size(tx(13.))
                    .children(full.map(|b| {
                        div()
                            .when(b == trend::PTT_WAIT, |d| d.text_color(rgb(t.muted)))
                            .child(b.to_owned())
                    }))
                    .children(r.top_comment.clone().map(|c| {
                        div()
                            .pl(px(10.))
                            .border_l_2()
                            .border_color(rgb(t.line))
                            .text_color(rgb(t.muted))
                            .child(c)
                    }))
                    .children(links.iter().enumerate().map(|(k, u)| {
                        link(
                            (key.clone(), 10 + k),
                            trend::short_link(u).to_string(),
                            u.to_string(),
                            cx,
                        )
                    }))
            });
            let seen = trend::is_seen(r, &h.dim);
            // 一行放得下幾個 13 的中文字（列左右各留 12）
            let line = (row_w - 24.) / unpx(tx(13.));
            let group = SharedString::from(format!("hot-row-{i}"));
            ui::row(("hot", i), t)
                .group(group.clone())
                .w_full()
                .max_w(px(if two { row_w } else { LIST_W }))
                .flex()
                .flex_col()
                .gap(px(6.))
                .when(seen, |d| d.opacity(0.68))
                .when_some(url, |d, u| {
                    d.cursor_pointer().on_click(cx.listener(move |r, _, _, cx| {
                        cx.open_url(&u);
                        if let Some(h) = r.hot.as_mut() {
                            h.prefs.mark_seen(&topic);
                            h.dim.push(topic.clone());
                            h.save();
                        }
                        cx.notify();
                    }))
                })
                // 第一行：哪一站、熱度、時間是小字，動作在右邊
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(24.))
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(dot(r.feed.as_deref()))
                        .child(div().min_w_0().truncate().child(meta))
                        .children(trend::rise_text(r).map(|s| mark(s, t.warn)))
                        .when(trend::is_new(r, since, now), |d| {
                            d.child(mark("新進榜".into(), t.ok))
                        })
                        .children(trend::momentum_text(r).map(|s| mark(s.into(), t.warn)))
                        .children(trend::sites_text(r).map(|s| mark(s, t.muted)))
                        .child(div().flex_1())
                        .children(report.map(|name| {
                            let title: SharedString = r.topic.clone().into();
                            Button::new((key.clone(), 2))
                                .ghost()
                                .xsmall()
                                .icon(IconName::FileText)
                                .label("看報告")
                                .text_color(rgb(t.accent))
                                .on_click(cx.listener(move |r, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(h) = r.hot.as_mut() {
                                        h.tab = Tab::Reports;
                                    }
                                    r.open_report(name.clone(), title.clone(), cx);
                                }))
                        }))
                        .child(
                            ui::actions(group)
                                .children(dive)
                                .child({
                                    let row = r.clone();
                                    Button::new((key.clone(), 4))
                                        .ghost()
                                        .xsmall()
                                        .icon(Lucide::MessageCircle)
                                        .label("三句話")
                                        .tooltip("問 Natasha：用三句話說明這件事")
                                        .on_click(cx.listener(move |r, _, _, cx| {
                                            cx.stop_propagation();
                                            r.natasha_three(&row, cx);
                                        }))
                                })
                                .children(toggle),
                        )
                        .child({
                            let row = r.clone();
                            let on = trend::is_starred_card(&h.favs, &r.topic);
                            star((key.clone(), 3), on, t).on_click(cx.listener(
                                move |r, _, _, cx| {
                                    cx.stop_propagation();
                                    r.star_card(&row, cx);
                                },
                            ))
                        }),
                )
                .child(
                    div()
                        .text_size(tx(if lead { 19. } else { 15. }))
                        .line_height(tx(if lead { 27. } else { 22. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(r.topic.clone()),
                )
                .children(why.map(|w| {
                    div()
                        .text_size(tx(13.))
                        .line_height(tx(21.))
                        .line_clamp(3)
                        .text_ellipsis()
                        .child(ui::clipped(&w, line, 3))
                }))
                .children(dive_note)
                .when(!opened, |d| {
                    d.children(trend::excerpt(r).map(|b| {
                        div()
                            .text_size(tx(13.))
                            .line_height(tx(21.))
                            .text_color(rgb(t.muted))
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(ui::clipped(&b, line, 2))
                    }))
                })
                .children(r.also.iter().enumerate().map(|(k, a)| {
                    let row = div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(dot(a.feed.as_deref()))
                        .child(div().truncate().child(format!(
                            "{} · {}",
                            hot::site_line(a),
                            a.topic
                        )));
                    match hot_link(a).map(str::to_owned) {
                        Some(u) => row
                            .id((key.clone(), 100 + k))
                            .cursor_pointer()
                            .hover(|d| d.text_color(rgb(t.fg)))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.open_url(&u);
                            }))
                            .into_any_element(),
                        None => row.into_any_element(),
                    }
                }))
                .children(more)
        };
        let groups = sections.into_iter().chain(
            star_groups
                .into_iter()
                .map(|(u, xs)| (trend::star_group_title(u), xs)),
        );
        let add = self.add_box(h, t, cx);
        let mut cards: Vec<gpui_kit::AnyElement> = Vec::new();
        let mut i = 0;
        for (title, xs) in groups {
            if !title.is_empty() {
                cards.push(
                    ui::heading(title)
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .pt(px(if cards.is_empty() { 4. } else { 28. }))
                        .child(
                            div()
                                .text_size(tx(12.))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(rgb(t.muted))
                                .child(xs.len().to_string()),
                        )
                        .into_any_element(),
                );
            }
            // 每組第一則當頭條，字大一點；兩欄時照順序左右左右放
            for (k, pair) in xs.chunks(if two { 2 } else { 1 }).enumerate() {
                let row = pair.iter().enumerate().map(|(n, r)| {
                    i += 1;
                    card(i - 1, k + n == 0, r, cx)
                });
                cards.push(
                    div()
                        .flex_none()
                        .flex()
                        .items_start()
                        .gap(px(4.))
                        .children(row)
                        .into_any_element(),
                );
            }
        }
        let empty = (cards.is_empty() && h.note.is_none() && topic_notes.is_empty()).then(|| {
            if h.list.rows.is_empty() && h.pick == Pick::All {
                hot::empty_why(h.saved.raw("trends"))
            } else if h.site.is_empty() || matches!(h.pick, Pick::Starred(_)) {
                // 收藏不照站篩，沒有站可以再按
                "這裡還沒有東西".to_owned()
            } else {
                let name = lists
                    .feeds
                    .iter()
                    .find(|f| f.id == h.site)
                    .map_or(h.site.as_str(), |f| f.name.as_str());
                format!("{name} 這裡還沒有東西；再按一次「{name}」看全部的站")
            }
        });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(notices)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        ui::filters("分類", NAME_W, t)
                            .child(ui::wrap().children(cats))
                            .child(sorts),
                    )
                    .when(!subs.is_empty(), |d| {
                        d.child(ui::filters("", NAME_W, t).child(ui::wrap().children(subs)))
                    })
                    .when(!sites.is_empty(), |d| {
                        d.child(ui::filters("來源", NAME_W, t).child(ui::wrap().children(sites)))
                    })
                    .child(
                        ui::filters("我的主題", NAME_W, t)
                            .child(ui::wrap().items_center().children(topics).children(add)),
                    )
                    .children(sources),
            )
            .children(note)
            .child(
                div()
                    .id("hot-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&h.scrolls[Tab::Hot as usize])
                    .mx(px(-12.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .pb(px(32.))
                    .child(media::width_probe(h.width.clone()))
                    .children(topic_notes.into_iter().enumerate().map(|(i, (n, err))| {
                        div()
                            .px(px(12.))
                            .child(note_row(("topic-note", i), n, err, t))
                    }))
                    .children(cards)
                    .children(empty.map(|s| ui::empty(Lucide::Flame, s, None, t))),
            )
            .into_any_element()
    }

    /// 影片分頁：主題 chip、看哪份清單、建議和不想看的詞（先只顯示）、每個主題的影片卡
    fn videos_view(
        &self,
        h: &Hot,
        notices: Option<gpui_kit::Div>,
        note: Option<gpui_kit::Div>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let (now, tz) = (now_ms(), tz_min());
        let empty = TrendVideos::default();
        let v = h.videos.as_ref().unwrap_or(&empty);
        let muted = trend::muted(&h.favs);
        let queries = h.video_queries();
        let shown = trend::shown_videos(v, &queries, &muted, &trend::starred(&h.favs));
        let stars = trend::starred_videos(&h.favs, &queries);
        let n_star: usize = stars.iter().map(|g| g.1.len()).sum();
        let progress = trend::progress(&h.favs);
        let running = h.busy(now);
        // 選一個主題（空的是全部）或看收藏（star 是 `*` 或那一組）
        let pick = |id: SharedString,
                    text: String,
                    q: String,
                    star: Option<String>,
                    on: bool,
                    cx: &mut Context<Self>| {
            ui::chip(id, text, on, t)
                .on_click(cx.listener(move |r, _, _, cx| {
                    if let Some(h) = r.hot.as_mut() {
                        h.vpick = q.clone();
                        h.vstar = star.clone();
                        h.top();
                        h.save();
                    }
                    r.want_video_thumbs(cx);
                    cx.notify();
                }))
                .into_any_element()
        };
        let mut picks = vec![pick(
            "vq".into(),
            h.label("全部", "videos", shown.len()),
            String::new(),
            None,
            h.vstar.is_none() && h.vpick.is_empty(),
            cx,
        )];
        if n_star > 0 || h.vstar.is_some() {
            picks.push(pick(
                "vq-star".into(),
                format!("收藏 {n_star}"),
                h.vpick.clone(),
                Some("*".into()),
                h.vstar.is_some(),
                cx,
            ));
        }
        for q in &queries {
            let n = shown
                .iter()
                .filter(|x| x.query.as_deref() == Some(q.as_str()))
                .count();
            let chip = pick(
                format!("vq-{q}").into(),
                h.label(q, "videos", n),
                q.clone(),
                None,
                h.vstar.is_none() && h.vpick == *q,
                cx,
            );
            let group = SharedString::from(format!("video-word-{q}"));
            picks.push(
                div()
                    .group(group.clone())
                    .flex()
                    .items_center()
                    .child(chip)
                    .child(ui::actions(group).ml(px(-6.)).children(drop_word(
                        h,
                        "video_topic",
                        q,
                        t,
                        cx,
                    )))
                    .into_any_element(),
            );
        }
        // 看收藏、分了不只一組：全部收藏、各組
        let mut subs = Vec::new();
        if h.vstar.is_some() && stars.len() > 1 {
            subs.push(pick(
                "vstar-sub".into(),
                "全部收藏".into(),
                h.vpick.clone(),
                Some("*".into()),
                h.vstar.as_deref() == Some("*"),
                cx,
            ));
            for (u, xs) in &stars {
                subs.push(pick(
                    format!("vstar-sub-{u}").into(),
                    format!("{} {}", if u.is_empty() { "其他" } else { u }, xs.len()),
                    h.vpick.clone(),
                    Some(u.clone()),
                    h.vstar.as_ref() == Some(u),
                    cx,
                ));
            }
        }
        let sorts = sort_menu(
            "video-sort",
            trend::VSort::ALL.map(|k| (k, k.label())).to_vec(),
            h.vsort,
            t,
            cx,
            |r, k, cx| {
                if let Some(h) = r.hot.as_mut() {
                    h.vsort = k;
                    h.top();
                    h.save();
                }
                r.want_video_thumbs(cx);
                cx.notify();
            },
        );
        // 建議詞：按了加成影片主題，滑過看為什麼建議
        let suggest = trend::suggestions(v, &queries, &muted)
            .into_iter()
            .map(|s| {
                let q = s.q.clone();
                let why = if s.why.is_empty() {
                    format!("加成影片主題「{q}」")
                } else {
                    s.why.clone()
                };
                ui::chip(
                    SharedString::from(format!("vsuggest-{q}")),
                    q.clone(),
                    false,
                    t,
                )
                .icon(IconName::Plus)
                .tooltip(why)
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.sync_word("video_topic", &q, true, cx);
                }))
            })
            .collect::<Vec<_>>();
        let mutes = muted
            .iter()
            .map(|m| {
                let x = m.clone();
                ui::chip(
                    SharedString::from(format!("vmute-{m}")),
                    m.clone(),
                    false,
                    t,
                )
                .icon(IconName::Close)
                .tooltip(format!("不再藏標題含「{m}」的影片"))
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.sync_word("muted_topic", &x, false, cx);
                }))
            })
            .collect::<Vec<_>>();
        let global = trend::video_error(v).map(|e| note_row(("video-error", 0), e, true, t));
        let cols = media::card_cols(h.width.get()) as u16;
        let wall = |cards: Vec<AnyElement>| {
            div()
                .grid()
                .grid_cols(cols)
                .gap_x(px(16.))
                .gap_y(px(20.))
                .children(cards)
        };
        let mut n = 0;
        // 看收藏：一組一段
        let star_groups = Self::star_video_groups(h)
            .into_iter()
            .map(|(u, xs)| {
                let cards = xs
                    .iter()
                    .map(|x| {
                        n += 1;
                        self.video_card(n, x, progress.get(&x.id).copied(), tz, h, t, cx)
                    })
                    .collect::<Vec<_>>();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .pb(px(32.))
                    .child(ui::heading(trend::star_group_title(&u)))
                    .child(wall(cards))
            })
            .collect::<Vec<_>>();
        let groups = Self::video_groups(h)
            .into_iter()
            .enumerate()
            .map(|(g, (q, all, xs))| {
                let notes = trend::video_notes(&q, all, xs.len(), h.videos.as_ref(), running);
                let cards = xs
                    .into_iter()
                    .map(|x| {
                        n += 1;
                        self.video_card(n, x, progress.get(&x.id).copied(), tz, h, t, cx)
                    })
                    .collect::<Vec<_>>();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .pb(px(32.))
                    .child(ui::heading(q))
                    .children(
                        notes
                            .into_iter()
                            .enumerate()
                            .map(|(k, (s, err))| note_row(("video-note", g * 100 + k), s, err, t)),
                    )
                    .when(!cards.is_empty(), |d| d.child(wall(cards)))
            })
            .collect::<Vec<_>>();
        let none =
            h.videos.is_some() && queries.is_empty() && h.vstar.is_none() && h.note.is_none();
        // 看收藏、一支都沒有（或那一組剛好拿光）：不留一片空白
        let no_star = h.vstar.is_some() && star_groups.is_empty() && h.note.is_none();
        let add = self.add_box(h, t, cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(notices)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        ui::filters("我的主題", NAME_W, t)
                            .child(ui::wrap().items_center().children(picks).children(add))
                            .child(sorts),
                    )
                    .when(!subs.is_empty(), |d| {
                        d.child(ui::filters("", NAME_W, t).child(ui::wrap().children(subs)))
                    })
                    .when(!suggest.is_empty(), |d| {
                        d.child(ui::filters("建議", NAME_W, t).child(ui::wrap().children(suggest)))
                    })
                    .when(!mutes.is_empty(), |d| {
                        d.child(ui::filters("不想看", NAME_W, t).child(ui::wrap().children(mutes)))
                    }),
            )
            .children(global)
            .children(note)
            .child(
                div()
                    .id("video-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&h.scrolls[Tab::Videos as usize])
                    .pb(px(32.))
                    .child(media::width_probe(h.width.clone()))
                    .children(star_groups)
                    .children(groups)
                    .when(none, |d| {
                        d.child(ui::empty(
                            Lucide::Play,
                            "還沒有主題",
                            Some("在上面打一個 YouTube 搜尋，按「加主題」".into()),
                            t,
                        ))
                    })
                    .when(no_star, |d| {
                        d.child(ui::empty(
                            Lucide::Star,
                            "這裡還沒有收藏",
                            Some("按影片右下的 ☆ 就會收進來".into()),
                            t,
                        ))
                    }),
            )
            .into_any_element()
    }

    /// 封面牆的一格：縮圖（長度標、看到哪的線）、標題、頻道・上傳・觀看、找到時間和上次看到；點了在 App 裡播
    #[allow(clippy::too_many_arguments)]
    fn video_card(
        &self,
        i: usize,
        x: &TrendVideo,
        progress: Option<f64>,
        tz: i32,
        h: &Hot,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let pic = h.thumbs.get(&x.id).cloned().flatten();
        // 標題一行放幾個字：扣掉卡片之間的 16 和右邊的星號
        let cols = media::card_cols(h.width.get()) as f32;
        let line = ((h.width.get() + 16.) / cols - 16. - 28.) / unpx(tx(13.5));
        // 看到哪的 ▶ 不畫：縮圖下緣那條線就是
        let found = trend::video_found(x, progress, tz).replace("▶ ", "");
        // 長度疊在縮圖上，下面不重複
        let length = x.length.clone().filter(|s| !s.is_empty());
        let meta = trend::video_meta(&TrendVideo {
            length: None,
            ..x.clone()
        });
        let seen = length.as_deref().and_then(length_secs).zip(progress);
        let group = SharedString::from(format!("video-cell-{i}"));
        let small = |s: String| {
            div()
                .truncate()
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(s)
        };
        div()
            .id(("video", i))
            .group(group.clone())
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(trend::video_id_ok(&x.id), |d| {
                let x = x.clone();
                d.cursor_pointer().on_click(
                    cx.listener(move |r, _, window, cx| r.open_video(&x, progress, window, cx)),
                )
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .aspect_ratio(16. / 9.)
                    .rounded(px(crate::ui::CARD_R))
                    .overflow_hidden()
                    .bg(rgb(t.hover))
                    .group_hover(group.clone(), |s| s.shadow(ui::card_hover(t)))
                    .map(|d| match pic {
                        Some(p) => d.child(
                            img(p)
                                .size_full()
                                .rounded(px(crate::ui::CARD_R))
                                .object_fit(ObjectFit::Cover),
                        ),
                        None => d.flex().items_center().justify_center().child(
                            Icon::new(IconName::Play)
                                .size(px(22.))
                                .text_color(rgb(t.muted)),
                        ),
                    })
                    .children(length.map(|s| {
                        div()
                            .absolute()
                            .right(px(6.))
                            .bottom(px(8.))
                            .px(px(5.))
                            .rounded(px(4.))
                            .bg(rgba(0x000000b8))
                            .text_size(tx(11.))
                            .text_color(rgb(0xffffff))
                            .child(s)
                    }))
                    .children(seen.map(|(all, at)| {
                        div()
                            .absolute()
                            .left(px(6.))
                            .right(px(6.))
                            .bottom(px(3.))
                            .h(px(3.))
                            .rounded_full()
                            .overflow_hidden()
                            .bg(rgba(0x00000066))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .w(relative((at / all).clamp(0., 1.) as f32))
                                    .bg(rgb(t.accent)),
                            )
                    })),
            )
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .mb(px(2.))
                                    .text_size(tx(13.5))
                                    .line_height(tx(19.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .line_clamp(2)
                                    .text_ellipsis()
                                    .child(ui::clipped(
                                        x.title.as_deref().unwrap_or(&x.id),
                                        line,
                                        2,
                                    )),
                            )
                            .when(!meta.is_empty(), |d| d.child(small(meta)))
                            .when(!found.is_empty(), |d| d.child(small(found))),
                    )
                    .child({
                        let on = trend::starred(&h.favs).contains(&x.id);
                        let video = x.clone();
                        star(("video-star", i), on, t)
                            .mt(px(-2.))
                            .on_click(cx.listener(move |r, _, _, cx| {
                                cx.stop_propagation();
                                r.star_video(&video, cx);
                            }))
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 全部拿不到時_網站有回的不說成連不上() {
        let got = |e: fn() -> ApiError| {
            let mut saved = Saved::default();
            saved.at = 1_798_700_000_000;
            Got {
                saved,
                snap: Snap::of(&Saved::default()),
                bad: (0..SNAPS.len()).map(|i| (i, e())).collect(),
            }
            .note(1_798_700_600_000)
            .unwrap()
        };
        assert!(got(|| ApiError::Network("中途斷線".into())).starts_with("連不上網站，先看 "));
        let s = got(|| ApiError::Http(502));
        assert!(
            s.starts_with("拿不到最新的：") && s.contains("502") && !s.contains("連不上"),
            "{s}"
        );
    }

    #[test]
    fn video_length_to_seconds() {
        assert_eq!(length_secs("12:34"), Some(754.));
        assert_eq!(length_secs("1:02:03"), Some(3723.));
        assert_eq!(length_secs("直播中"), None);
        assert_eq!(length_secs("0:00"), None);
    }

    #[test]
    fn no_zero_before_it_arrives() {
        assert_eq!(counted(false, "影片", 0), "影片");
        assert_eq!(counted(true, "影片", 0), "影片 0");
        assert_eq!(counted(true, "全部", 12), "全部 12");
    }

    #[test]
    fn hot_card_link() {
        let r = |urls: &[&str]| TrendRow {
            topic: "t".into(),
            evidence_urls: urls.iter().map(|u| u.to_string()).collect(),
            ..Default::default()
        };
        // 只開 https，跳過 http、javascript:
        let x = r(&["javascript:alert(1)", "http://a", "HTTPS://b", "https://c"]);
        assert_eq!(hot_link(&x), Some("HTTPS://b"));
        assert_eq!(hot_link(&r(&["http://a"])), None);
    }

    #[test]
    fn pick_moves_old_site_and_busy_follows_kick() {
        // 舊版存的 site:X 不再是 pick（load 時搬到 site）
        assert!(Pick::from_key("site:X") == Pick::All);
        assert!(Tab::from_key(Tab::Reports.key()) == Tab::Reports);
        let now = 1_800_000_000_000;
        let mut h = Hot::default();
        assert!(!h.busy(now));
        // 剛按：還沒開始也算在更新；90 秒沒動靜就不算；跑完的時間比按的晚就不算
        h.kicked = Some(now - 1_000);
        assert!(h.busy(now));
        assert!(!h.busy(now + 90_000));
        h.status = serde_json::from_value(serde_json::json!({ "finished": now, "ok": true })).ok();
        assert!(h.status.is_some() && !h.busy(now));
    }

    /// 這台還沒存過清單時，進熱門頁那一刻報告清單是空的：以前記著的報告就丟了
    #[test]
    fn last_report_waits_for_the_list() {
        let mut h = Hot {
            reopen: Some("a.html".into()),
            ..Default::default()
        };
        assert!(h.take_reopen().is_none());
        let rep = |n: &str| -> TrendReport {
            serde_json::from_value(serde_json::json!({ "name": n })).unwrap()
        };
        h.reports = vec![rep("b.html"), rep("a.html")];
        assert_eq!(h.take_reopen().unwrap().name, "a.html");
        assert!(h.take_reopen().is_none(), "只接一次");
        h.reopen = Some("沒了.html".into());
        assert!(h.take_reopen().is_none() && h.reopen.is_none());
    }
}
