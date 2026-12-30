//! Wiki 的閱讀：接回上次的位置、記閱讀時間、每日複習卡、閱讀紀錄（書架進度、書目、難度地圖、歷史）、
//! 下一頁提醒、先修檢查、回原書。判斷都在 nook_core::wiki_read，這裡只排時間、畫。

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Selectable, Sizable};
use gpui_kit::{
    div, prelude::*, relative, rgb, AnyElement, Context, FontWeight, SharedString, Task, Window,
};
use nook_core::api::{ApiError, Client};
use nook_core::cache::BookKind;
use nook_core::reader::{self, At};
use nook_core::wiki_read::{
    self as core, Card, Chapter, Deck, Grade, History, LevelNode, Mark, Position, Quote, ShelfRow,
    Source, Status, TocEntry,
};

use super::{leaf, Again, Shown};
use crate::theme::{px, tx, unpx, Tokens};
use crate::ui::{card, chip, empty, tab, tint, well};
use crate::{late, now_ms, Root, Section, Seek};

/// 蓋在內容區的一塊：複習，或閱讀紀錄的四個分頁
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Panel {
    Review,
    Shelf,
    Books,
    Map,
    History,
}

const TABS: [(Panel, &str); 4] = [
    (Panel::Shelf, "書架進度"),
    (Panel::Books, "書目"),
    (Panel::Map, "難度地圖"),
    (Panel::History, "閱讀歷史"),
];

/// 剛按「不再出」的那張，後端回了沒
enum Retired {
    Waiting,
    /// 沒送成：復原不用送
    Failed,
    /// 退出前的到期日（None 是原本是新卡）
    Done(Option<String>),
}

#[derive(Default)]
pub(super) struct Read {
    /// 每 5 秒看一次讀到哪、累計時間
    tick: Option<Task<()>>,
    /// 最近一次捲動、點擊、按鍵、換頁
    act: Option<Instant>,
    timer: core::Timer,
    /// 後端存著的位置
    saved: Option<Position>,
    /// 正要接回的位置（頁還沒拿到）
    pub(super) resume: Option<Position>,
    /// 正在開的那頁要停在哪一節（從晶片頁「講深一點」來的）
    pub(super) aim: Option<String>,
    /// 接回到第幾段，還沒自己動過：停在那裡，也不存位置
    hold: Option<usize>,
    /// 返回的那頁離開時停在哪（第幾塊、往下多少）：頁好了放進 spot
    pub(super) back: Option<(usize, gpui_kit::Pixels)>,
    /// 返回之後還沒自己動過：每次畫都停在這裡
    spot: Option<(usize, gpui_kit::Pixels)>,
    history: Option<History>,
    /// 拿不到紀錄的原因
    history_note: Option<SharedString>,
    /// 按了「先不提醒」的書：下一頁、先修
    quiet_next: Option<String>,
    quiet_pre: Option<String>,
    /// 難度地圖點的那本
    picked: Option<String>,
    deck: Option<Deck>,
    deck_note: Option<SharedString>,
    /// 複習卡是哪一天拿的
    deck_day: i64,
    flipped: bool,
    retired: Option<(Card, Retired)>,
    /// 「不再出」還沒回來就按了復原的卡
    undo: HashSet<String>,
    /// 開著的書摘頁的原書目錄（書的 id）
    toc: Option<(String, Vec<TocEntry>)>,
}

pub(crate) fn today() -> i64 {
    core::taipei_day(now_ms())
}

impl Root {
    /// 背景問後端，還是同一把金鑰才交給 done；401 走登入過期
    fn wiki_ask<T: Send + 'static>(
        &mut self,
        get: impl FnOnce(&Arc<Client>) -> Result<T, ApiError> + Send + 'static,
        done: impl FnOnce(&mut Root, Result<T, ApiError>, &mut Context<Root>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let res = cx.background_executor().spawn(async move { get(&a) }).await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                if matches!(res, Err(ApiError::Unauthorized)) {
                    r.expired();
                } else {
                    done(r, res, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---- 位置、時間 ----

    /// 第一次進 Wiki：接回上次讀到的頁和段落（別台讀的也接）；問不到就開首頁
    pub(crate) fn wiki_start(&mut self, cx: &mut Context<Self>) {
        let seq = self.wiki_begin(Again::Start, cx);
        self.wiki_load_index(cx);
        self.wiki_ask(
            |a| a.wiki_start(),
            move |r, res, cx| {
                // 等的時候已經點了別頁
                if r.wiki.seq != seq {
                    return;
                }
                // 登入過期 wiki_ask 已經處理，不會到這裡
                let Ok((pos, page)) = res else { return };
                let path = pos.as_ref().map(|p| p.path.clone()).unwrap_or_default();
                r.open_wiki_with(path, false, Some(page), cx);
                r.wiki.read.resume = pos;
            },
            cx,
        );
    }

    /// 正在開的那頁好了就捲到這段
    pub(super) fn wiki_resume(&mut self, pos: Position) {
        self.wiki.read.resume = Some(pos);
    }

    /// 要開別頁：不接了
    pub(super) fn wiki_leave_resume(&mut self) {
        self.wiki.read.resume = None;
        self.wiki.read.back = None;
        self.wiki.read.aim = None;
    }

    /// 上次那頁改名、刪掉、沒權限了：退回首頁，只退一次
    pub(super) fn wiki_resume_gone<T>(&mut self, seq: u64, res: &Result<T, ApiError>) -> bool {
        self.wiki.seq == seq
            && matches!(res, Err(e) if e.gone())
            && self.wiki.read.resume.take().is_some()
    }

    /// 從 from 照建議順序翻到 to：from 算讀過，不叫他回頭補剛翻過的那頁
    pub(super) fn wiki_follow(&mut self, from: String, to: &str, cx: &mut Context<Self>) {
        let h = self.wiki.read.history.as_mut();
        if h.is_some_and(|h| h.follow(&from, to)) {
            // 沒存到只是下次又提醒一次，不打擾
            self.wiki_ask(move |a| a.wiki_tick(&from, 1), |_, _, _| {}, cx);
        }
    }

    /// 頁拿到、放上去了：捲到上次那段
    pub(super) fn wiki_opened(&mut self, cx: &mut Context<Self>) {
        let w = &mut self.wiki;
        w.read.act = Some(Instant::now());
        w.read.hold = None;
        w.read.spot = w.read.back.take();
        if let (Some(pos), Some(p)) = (w.read.resume.take(), w.page.as_ref()) {
            let i = p
                .anchors
                .iter()
                .position(|a| a.is_some() && *a == pos.anchor);
            w.read.hold = Some(i.map_or(0, |i| i + 1));
            w.read.saved = Some(pos);
        }
        // 指定的那一節：跟接回上次一樣先停在那裡，但算新讀的，位置照存
        if let (Some(aim), Some(p)) = (w.read.aim.take(), w.page.as_ref()) {
            let hit = |a: &Option<String>| a.as_ref() == Some(&aim);
            w.read.hold = p.anchors.iter().position(hit).map(|i| i + 1);
        }
        self.wiki_load_toc(cx);
    }

    /// 接回之後還沒自己動過：每次畫都停在那段（先修、圖晚到會把版面撐開）
    pub(super) fn wiki_hold(&self, cx: &mut Context<Self>) {
        if let Some((i, down)) = self.wiki.read.spot {
            return self.wiki.tall.go_spot(i, down);
        }
        let Some(i) = self.wiki.read.hold.filter(|i| *i > 0) else {
            return;
        };
        let s = &self.wiki.scroll;
        // gpui 捲的時候用的是上一次的捲動區位置，上面剛多一條就會捲過頭：還沒對準（也不是捲到底）就再畫一次
        let y = s.offset().y;
        let there = s
            .bounds_for_item(i)
            .is_some_and(|b| unpx(b.top() + y - s.bounds().top()).abs() < 1.)
            || (y < px(0.) && unpx(y + s.max_offset().y).abs() < 1.);
        if !there {
            cx.spawn(async move |this, cx| this.update(cx, |_, cx| cx.notify()))
                .detach_and_log_err(cx);
        }
        self.wiki.tall.go(i);
    }

    /// 使用者在 Wiki 裡動了一下（捲動、點擊、按鍵）
    pub(super) fn wiki_touched(&mut self) {
        self.wiki.read.act = Some(Instant::now());
        self.wiki.read.hold = None;
        self.wiki.read.spot = None;
    }

    /// 要 window 才看得到視窗在不在前面，所以第一次畫 Wiki 時才開始
    pub(super) fn wiki_start_tick(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.wiki.read.tick.is_some() {
            return;
        }
        self.wiki.read.tick = Some(cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_secs(core::POLL_S.into()))
                .await;
            if this
                .update_in(cx, |r, window, cx| r.wiki_tick(window, cx))
                .is_err()
            {
                break;
            }
        }));
    }

    /// 上緣附近的標題錨點
    pub(super) fn wiki_anchor<'a>(&self, p: &'a Shown) -> Option<&'a str> {
        let s = &self.wiki.scroll;
        let top = s.bounds().top() - s.offset().y;
        core::pick_anchor(p.anchors.iter().enumerate().filter_map(|(i, a)| {
            let a = a.as_deref()?;
            // 同網頁：只看一到三級標題。+1：捲動區第 0 個是頁首
            let b = s
                .bounds_for_item(i + 1)
                .filter(|_| p.sections[i].level <= 3)?;
            Some((a, unpx(b.top() - top)))
        }))
    }

    /// 每 5 秒：視窗在前面、看得到頁、最近 3 分鐘動過才算在讀；位置變了才存
    fn wiki_tick(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(p) = self.wiki.page.as_ref() else {
            return;
        };
        let w = &self.wiki;
        let seen = self.section == Section::Wiki
            && !self.wiki_local()
            && w.hits.now.is_none()
            && w.panel.is_none();
        let active = seen
            && window.is_window_active()
            && w.read
                .act
                .is_some_and(|t| t.elapsed() < Duration::from_secs(core::IDLE_S));
        let path = p.slug.clone();
        let now = Position {
            path: path.clone(),
            anchor: self.wiki_anchor(p).map(str::to_owned),
        };
        let read = &mut self.wiki.read;
        let sent = match read.timer.step(&path, core::POLL_S, active) {
            None if !seen => read.timer.leave(),
            s => s,
        };
        // 存不到只是少記一段、下次接到前一段，不打擾
        if let Some((path, secs)) = sent {
            if let Some(h) = read.history.as_mut() {
                h.mark_read(&path);
            }
            self.wiki_ask(
                move |a| a.wiki_tick(&path, secs),
                |_, res, _| {
                    if let Err(e) = res {
                        eprintln!("nook: Wiki 閱讀時間沒存到：{e}");
                    }
                },
                cx,
            );
        }
        let read = &mut self.wiki.read;
        if seen && read.hold.is_none() && read.saved.as_ref() != Some(&now) {
            read.saved = Some(now.clone());
            self.wiki_ask(
                move |a| a.save_wiki_progress(&now),
                |_, res, _| {
                    if let Err(e) = res {
                        eprintln!("nook: Wiki 讀到哪沒存到：{e}");
                    }
                },
                cx,
            );
        }
    }

    // ---- 資料 ----

    /// 閱讀紀錄、複習卡：開 Wiki 時拿一次，打開那一塊時再拿新的
    pub(super) fn wiki_load_read(&mut self, cx: &mut Context<Self>) {
        if self.wiki.read.history.is_none() {
            self.wiki_load_history(cx);
        }
        if self.wiki.read.deck.is_none() {
            self.wiki_load_deck(cx);
        }
    }

    fn wiki_load_history(&mut self, cx: &mut Context<Self>) {
        let n = self.wait("wiki-read", cx);
        self.wiki.read.history_note = None;
        self.wiki_ask(
            |a| a.wiki_history(),
            move |r, res, cx| {
                if !r.newest("wiki-read", n) {
                    return;
                }
                let read = &mut r.wiki.read;
                match res {
                    Ok(h) => {
                        read.history = Some(h);
                        read.history_note = None;
                        r.wiki_load_toc(cx);
                    }
                    Err(e) => read.history_note = Some(format!("拿不到閱讀紀錄：{e}").into()),
                }
            },
            cx,
        );
    }

    fn wiki_load_deck(&mut self, cx: &mut Context<Self>) {
        let n = self.wait("wiki-deck", cx);
        self.wiki.read.deck_note = None;
        self.wiki_ask(
            |a| a.wiki_review(),
            move |r, res, _| {
                // 又去拿了、或等的時候評過分：這份是舊的，蓋上去評過的會再出來
                if !r.newest("wiki-deck", n) {
                    return;
                }
                let read = &mut r.wiki.read;
                match res {
                    Ok(d) => {
                        read.deck = Some(d);
                        read.deck_day = today();
                        read.flipped = false;
                    }
                    Err(e) => read.deck_note = Some(format!("拿不到複習卡：{e}").into()),
                }
            },
            cx,
        );
    }

    /// 開著的頁所屬的書的原書
    fn wiki_source(&self) -> Option<(&Source, &str)> {
        let p = self.wiki.page.as_ref()?;
        let b = self.wiki.read.history.as_ref()?.book_of(&p.slug)?;
        Some((b.source.as_ref()?, &b.title))
    }

    /// 這句的原書：寫明別本的就是那本（歷史沒有就查書架），不然是這頁所屬的書；影音沒有原句可翻
    fn wiki_quote_source(&self, q: &Quote) -> Option<(Source, String)> {
        let own = self.wiki_source().filter(|(s, _)| !s.is_video());
        let own = own.map(|(s, t)| (s.clone(), t.to_owned()));
        let Some(id) = &q.book else { return own };
        if own.as_ref().is_some_and(|(s, _)| s.id == *id) {
            return own;
        }
        let h = self.wiki.read.history.as_ref();
        if let Some((s, t)) = h.and_then(|h| h.source_of(id)) {
            return Some((s.clone(), t.to_owned()));
        }
        let crate::Shelf::Ready(l) = &self.shelf else {
            return None;
        };
        let b = l.iter().find(|b| b.id.to_string() == *id)?;
        let s = Source {
            kind: "book".into(),
            id: id.clone(),
            page: String::new(),
            name: None,
            file_type: b.file_type.clone(),
        };
        Some((s, b.title().to_owned()))
    }

    /// 書摘頁才比對章名（概念頁的小標題不是原書的章）：先拿原書目錄
    fn wiki_load_toc(&mut self, cx: &mut Context<Self>) {
        let Some((s, _)) = self.wiki_source() else {
            return;
        };
        let here = self.wiki.page.as_ref().is_some_and(|p| p.slug == s.page);
        let have = self
            .wiki
            .read
            .toc
            .as_ref()
            .is_some_and(|(id, _)| *id == s.id);
        if s.is_video() || !here || have {
            return;
        }
        let (id, get) = (s.id.clone(), s.id.clone());
        self.wiki_ask(
            move |a| a.wiki_book_toc(&get),
            // 拿不到目錄就開整本，不用說
            |r, res, _| r.wiki.read.toc = res.ok().map(|t| (id, t)),
            cx,
        );
    }

    /// 正在讀的這章在原書哪裡（PDF 頁碼、EPUB 的檔）
    fn wiki_chapter(&self, p: &Shown, s: &Source) -> Option<Chapter> {
        let (_, toc) = self.wiki.read.toc.as_ref().filter(|(id, _)| *id == s.id)?;
        if p.slug != s.page {
            return None;
        }
        let a = self.wiki_anchor(p)?;
        let i = p.anchors.iter().position(|x| x.as_deref() == Some(a))?;
        core::chapter_at(&p.sections[i].title, toc, s.file_type.as_deref())
    }

    // ---- 回原書 ----

    /// 「原書」：跳到畫面上第一個 ↗ 的那句，沒有就這一章，再沒有就開在上次讀到的地方
    fn wiki_open_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(p), Some((s, title))) = (self.wiki.page.as_ref(), self.wiki_source()) else {
            return;
        };
        let (s, title) = (s.clone(), title.to_owned());
        if s.is_video() {
            self.open_media_id(s.id, window, cx);
            return;
        }
        let h = &self.wiki.scroll;
        // 捲動區的第幾個、露出到那個的幾分之幾 → 第幾段；頁首算第一段的開頭
        let at = |i: usize, y: gpui_kit::Pixels| match (i.checked_sub(1), h.bounds_for_item(i)) {
            (Some(i), Some(b)) => (i, unpx(y - b.top()) / unpx(b.size.height).max(1.)),
            _ => (0, 0.),
        };
        let (top, bottom) = (h.bounds().top(), h.bounds().bottom());
        let top = at(h.top_item(), top - h.offset().y);
        let bottom = at(h.bottom_item(), bottom - h.offset().y);
        let quote = core::quote_in_view(&p.sections, top, bottom);
        // 那句是別本書的：開那本，不帶這本的章
        if let Some(q) = quote
            .as_ref()
            .filter(|q| q.book.as_ref().is_some_and(|b| *b != s.id))
        {
            self.wiki_open_quote(q.clone(), cx);
            return;
        }
        let quote = quote.map(|q| q.text);
        let (page, href) = match self.wiki_chapter(p, &s) {
            Some(Chapter::Page(n)) => (Some(At::Page(n)), None),
            Some(Chapter::Href(h)) => (None, Some(h)),
            None => (None, None),
        };
        self.wiki_open_book(&s, &title, page, Seek { quote, href }, cx);
    }

    /// 點了句子旁的 ↗
    pub(super) fn wiki_open_quote(&mut self, quote: Quote, cx: &mut Context<Self>) {
        match self.wiki_quote_source(&quote) {
            Some((s, title)) => {
                let seek = Seek {
                    quote: Some(quote.text),
                    href: None,
                };
                self.wiki_open_book(&s, &title, None, seek, cx);
            }
            None => {
                self.wiki.note = Some("找不到這句的原書，可能已經不在書庫裡".into());
                cx.notify();
            }
        }
    }

    fn wiki_open_book(
        &mut self,
        s: &Source,
        title: &str,
        at: Option<At>,
        seek: Seek,
        cx: &mut Context<Self>,
    ) {
        let kind = s
            .file_type
            .as_deref()
            .and_then(|f| BookKind::from_ext(&f.to_lowercase()));
        let (Some(kind), Ok(id)) = (kind, s.id.parse()) else {
            self.wiki.note = Some("這本書的格式 App 還打不開，請到網頁看".into());
            cx.notify();
            return;
        };
        let title = s.name.clone().unwrap_or_else(|| title.to_owned());
        self.go(Section::Library, cx);
        self.open_at(id, kind, title.into(), at, seek, cx);
    }

    // ---- 標題列的鈕、蓋上去的那一塊 ----

    pub(super) fn wiki_read_bar(&self, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let n = self.wiki.read.deck.as_ref().map_or(0, |d| d.cards.len());
        let panel = self.wiki.panel;
        [
            Button::new("wiki-review")
                .ghost()
                .small()
                .icon(Lucide::Layers)
                // 今天還有卡才寫張數
                .when(n > 0, |b| b.label(format!("複習 {n}")))
                .tooltip("每日複習卡：今天還有幾張")
                .accessibility_label("每日複習卡")
                .selected(panel == Some(Panel::Review))
                .on_click(cx.listener(|r, _, _, cx| r.wiki_toggle_panel(Panel::Review, cx)))
                .into_any_element(),
            Button::new("wiki-reading")
                .ghost()
                .small()
                .icon(Lucide::ChartNoAxesColumn)
                .tooltip("閱讀紀錄：書架進度、書目、難度地圖、歷史")
                .accessibility_label("閱讀紀錄")
                .selected(panel.is_some_and(|p| p != Panel::Review))
                .on_click(cx.listener(|r, _, _, cx| r.wiki_toggle_panel(Panel::Shelf, cx)))
                .into_any_element(),
        ]
    }

    /// 同一顆再按一次是收起來
    fn wiki_toggle_panel(&mut self, p: Panel, cx: &mut Context<Self>) {
        let w = &mut self.wiki;
        let review = p == Panel::Review;
        w.hits.now = None;
        // 上一步的提示別留到下一塊；頁還在載入的那句不動
        if w.page.is_some() {
            w.note = None;
        }
        if w.panel.is_some_and(|x| (x == Panel::Review) == review) {
            w.panel = None;
        } else {
            w.panel = Some(p);
            if !review {
                self.wiki_load_history(cx);
            } else if w.read.deck_day != today()
                || w.read.deck.as_ref().is_none_or(|d| d.cards.is_empty())
            {
                w.read.retired = None;
                w.read.flipped = false;
                self.wiki_load_deck(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn wiki_panel_view(
        &self,
        p: Panel,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = match p {
            Panel::Review => self.wiki_review_view(t, cx),
            _ => self.wiki_reading_view(p, t, cx),
        };
        div()
            .id(("wiki-panel", p as usize))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .px(px(8.))
            .pb(px(48.))
            // 複習卡一次看一張，拉滿整欄會太散；清單用滿
            .child(
                div()
                    .w_full()
                    .when(matches!(p, Panel::Review), |d| d.max_w(px(656.)))
                    .child(body),
            )
            .into_any_element()
    }

    // ---- 每日複習 ----

    fn wiki_grade(&mut self, g: Grade, cx: &mut Context<Self>) {
        let read = &mut self.wiki.read;
        let Some(c) = read.deck.as_mut().and_then(|d| d.grade(g)) else {
            return;
        };
        read.flipped = false;
        read.retired = (g == Grade::Retire).then(|| (c.clone(), Retired::Waiting));
        self.wiki.note = None;
        self.wait("wiki-deck", cx); // 還在路上的那份不算了
        cx.notify();
        let (key, get) = (c.key.clone(), c.key);
        self.wiki_ask(
            move |a| a.wiki_grade(&get, g),
            move |r, res, cx| {
                if let Err(e) = &res {
                    r.wiki.note = Some(format!("剛才那張沒存到，之後還會再出：{e}").into());
                }
                if g != Grade::Retire {
                    return;
                }
                // 還沒回來就按了復原：現在才知道退出前的到期日
                if r.wiki.read.undo.remove(&key) {
                    if let Ok(due) = res {
                        r.wiki_unretire(key, due, cx);
                    }
                } else if let Some((c, s)) = &mut r.wiki.read.retired {
                    if c.key == key {
                        *s = res.map_or(Retired::Failed, Retired::Done);
                    }
                }
            },
            cx,
        );
    }

    fn wiki_unretire(&mut self, key: String, due: Option<String>, cx: &mut Context<Self>) {
        self.wiki_ask(
            move |a| a.wiki_unretire(&key, due.as_deref()),
            |r, res, _| {
                if let Err(e) = res {
                    r.wiki.note = Some(format!("復原沒存到：{e}").into());
                }
            },
            cx,
        );
    }

    /// 復原「不再出」：放回最前面
    fn wiki_undo(&mut self, cx: &mut Context<Self>) {
        let read = &mut self.wiki.read;
        let (Some((c, s)), Some(d)) = (read.retired.take(), read.deck.as_mut()) else {
            return;
        };
        let key = c.key.clone();
        d.restore(c);
        read.flipped = false;
        match s {
            Retired::Waiting => {
                read.undo.insert(key);
            }
            Retired::Failed => {}
            Retired::Done(due) => self.wiki_unretire(key, due, cx),
        }
        cx.notify();
    }

    fn wiki_card_source(&mut self, c: &Card, cx: &mut Context<Self>) {
        let Some(s) = &c.source else { return };
        let at = c.at.clone().unwrap_or_default();
        let pos = at.page.filter(|p| *p > 0).map(At::Page).or_else(|| {
            at.location
                .filter(|l| l.starts_with("epubcfi("))
                .map(At::Cfi)
        });
        let seek = Seek {
            quote: at.find,
            href: None,
        };
        self.wiki_open_book(s, &c.book_title, pos, seek, cx);
    }

    /// 給 Natasha 看的（#1196）：蓋在 Wiki 上的複習、閱讀紀錄畫面上的字（底下那頁她看不到，不送）
    pub(super) fn wiki_panel_seen(&self, p: Panel) -> Vec<String> {
        let read = &self.wiki.read;
        if p == Panel::Review {
            let mut out = vec!["Wiki 每日複習".to_owned()];
            if let Some(c) = read.deck.as_ref().and_then(|d| d.cards.first()) {
                out.push(format!("《{}》{}", c.book_title, c.heading));
                // 翻面前只看得到題目那面
                if read.flipped || c.highlight() {
                    out.extend(c.claims.iter().cloned());
                }
            }
            return out;
        }
        let name = TABS.iter().find(|x| x.0 == p).map_or("閱讀紀錄", |x| x.1);
        let mut out = vec![format!("Wiki 閱讀紀錄：{name}")];
        let Some(h) = &read.history else { return out };
        match p {
            Panel::History => out.extend((h.entries.iter().take(40)).map(|e| {
                format!(
                    "{} {} {}",
                    e.day,
                    h.label(&e.path),
                    core::duration(e.seconds)
                )
            })),
            Panel::Books => {
                for b in &h.books {
                    out.push(format!("【{}】", b.title));
                    out.extend(b.pages.iter().map(|s| {
                        b.titles
                            .get(s)
                            .cloned()
                            .unwrap_or_else(|| leaf(s).to_owned())
                    }));
                }
            }
            Panel::Map => out.extend(
                h.level_map()
                    .iter()
                    .map(|n| format!("{}（{}）", n.title, n.level)),
            ),
            _ => out.extend(
                h.rows()
                    .iter()
                    .map(|r| format!("{} {}/{}", r.title, r.read, r.total)),
            ),
        }
        out
    }

    fn wiki_review_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let page = self.wiki_review_cards(t, cx);
        // 單字在影音的單字庫複習，這裡只說還有幾張
        let n = (self.wiki.read.deck.as_ref()).map_or(0, |d| d.words_left.unwrap_or(0));
        let more = (n > 0).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(tx(13.))
                .text_color(rgb(t.muted))
                .child(format!("單字還有 {n} 張"))
                .child(
                    Button::new("wiki-words")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ArrowRight)
                        .label("去單字庫複習")
                        .on_click(cx.listener(|r, _, _, cx| r.words_open(cx))),
                )
        });
        (div().flex().flex_col().gap(px(16.)))
            .child(page)
            .children(more)
            .into_any_element()
    }

    fn wiki_review_cards(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let read = &self.wiki.read;
        let muted = |s: String| div().text_color(rgb(t.muted)).child(s);
        let Some(deck) = &read.deck else {
            let line = match &read.deck_note {
                Some(n) => div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_color(rgb(t.muted))
                    .child(n.clone())
                    .child(late::retry("wiki-deck", cx, Self::wiki_load_deck)),
                None => (self.late("wiki-deck", t, cx, Self::wiki_load_deck))
                    .unwrap_or_else(|| div().text_color(rgb(t.muted)).child("載入中…")),
            };
            return line.into_any_element();
        };
        // 剛移出的那張：寫出是哪張，按錯了可以復原
        let undo = read.retired.as_ref().map(|(c, _)| {
            let what = if c.highlight() {
                c.claims.first().unwrap_or(&c.heading)
            } else {
                &c.heading
            };
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(tx(13.))
                .text_color(rgb(t.muted))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("已移出，之後不會再出：「{what}」")),
                )
                .child(
                    Button::new("wiki-undo")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Undo2)
                        .label("復原")
                        .on_click(cx.listener(|r, _, _, cx| r.wiki_undo(cx))),
                )
        });
        // 手上有舊的、新的沒拿到
        let old = read.deck_note.clone().map(|n| {
            let n = div().text_size(tx(13.)).child(n);
            n.text_color(rgb(t.muted))
        });
        let col = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(old)
            .children(undo);
        let Some(c) = deck.cards.first() else {
            let (title, hint) = if deck.pool == 0 {
                (
                    "還沒有複習卡",
                    "讀過的書才會出卡。先去讀一本，明天這裡就有了",
                )
            } else {
                (
                    "今天的複習完成了",
                    "明天會再排到期的卡和新卡（書的章最多 5 張、你劃的句子最多 3 條）",
                )
            };
            return col
                .child(empty(Lucide::Layers, title, Some(hint.into()), t))
                .into_any_element();
        };
        let badge = |s: &'static str, c: u32| {
            div()
                .flex_none()
                .px(px(6.))
                .rounded(px(4.))
                .bg(tint(c, 0x24))
                .text_color(rgb(c))
                .text_size(tx(12.))
                .child(s)
        };
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(tx(13.))
            .text_color(rgb(t.muted))
            .child(div().min_w_0().truncate().child(c.book_title.clone()))
            .when(c.highlight(), |d| d.child(badge("你劃的", t.muted)))
            .when(c.is_new, |d| d.child(badge("新", t.accent)))
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .child(format!("剩 {} 張", deck.cards.len())),
            );
        let open = read.flipped || c.highlight();
        let body = if c.highlight() {
            let color = reader::color_rgb(c.color.as_deref().unwrap_or("yellow"));
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(muted(
                    "你劃過的這句。還記得它在講什麼、當時為什麼劃嗎？".into(),
                ))
                .child(
                    div()
                        .pl(px(12.))
                        .border_l_2()
                        .border_color(rgb(color))
                        .text_size(tx(16.))
                        .line_height(px(27.))
                        .children(c.claims.first().cloned()),
                )
                .children(
                    c.note
                        .as_ref()
                        .filter(|n| !n.is_empty())
                        .map(|n| muted(format!("筆記：{n}"))),
                )
        } else {
            let sound = c.sound();
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .min_w_0()
                                .text_size(tx(18.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(c.heading.clone()),
                        )
                        .children(sound.map(|link| {
                            Button::new("wiki-card-say")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Play)
                                .tooltip("聽發音")
                                .accessibility_label("聽發音")
                                .on_click(
                                    cx.listener(move |r, _, _, cx| r.wiki_play(link.clone(), cx)),
                                )
                        })),
                )
                .child(muted(if c.word() {
                    "上課時沒答對的字。意思是什麼？先說出來再翻面".into()
                } else {
                    format!(
                        "這章講了哪幾個重點？先自己想（{} 條），再翻面",
                        c.claims.len()
                    )
                }))
                .when(open, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .pt(px(12.))
                            .border_t_1()
                            .border_color(rgb(t.line))
                            .children(c.claims.iter().enumerate().map(|(i, s)| {
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .line_height(px(25.))
                                    .child(
                                        div()
                                            .flex_none()
                                            .w(px(22.))
                                            .text_color(rgb(t.muted))
                                            .child(format!("{}.", i + 1)),
                                    )
                                    .child(div().flex_1().min_w_0().child(s.clone()))
                            })),
                    )
                })
        };
        let foot = if open {
            let link = if c.highlight() {
                c.source.as_ref().map(|_| ("回原書", IconName::BookOpen))
            } else if c.page.is_empty() {
                None
            } else if c.word() {
                Some(("看聽力頁", IconName::ArrowRight))
            } else {
                Some(("看書摘", IconName::ArrowRight))
            };
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .children(Grade::ALL.map(|g| {
                    Button::new(g.label())
                        .small()
                        .when(g == Grade::Good, |b| b.primary())
                        .label(g.label())
                        .on_click(cx.listener(move |r, _, _, cx| r.wiki_grade(g, cx)))
                }))
                .when(c.can_retire(), |d| {
                    d.child(
                        Button::new("wiki-retire")
                            .ghost()
                            .small()
                            .label(Grade::Retire.label())
                            .tooltip("記熟了、或對你沒用：之後不再出這張")
                            .on_click(cx.listener(|r, _, _, cx| r.wiki_grade(Grade::Retire, cx))),
                    )
                })
                .child(div().flex_1())
                .children(link.map(|(label, icon)| {
                    let c = c.clone();
                    Button::new("wiki-card-open")
                        .ghost()
                        .small()
                        .icon(icon)
                        .label(label)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            if c.highlight() {
                                r.wiki_card_source(&c, cx);
                            } else {
                                r.open_wiki(c.page.clone(), true, cx);
                            }
                        }))
                }))
        } else {
            div().flex().child(
                Button::new("wiki-flip")
                    .small()
                    .primary()
                    .label("翻面")
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.wiki.read.flipped = true;
                        cx.notify();
                    })),
            )
        };
        col.child(
            card(t)
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(head)
                .child(body)
                .child(foot),
        )
        .into_any_element()
    }

    // ---- 閱讀紀錄 ----

    fn wiki_reading_view(&self, p: Panel, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let read = &self.wiki.read;
        let Some(h) = &read.history else {
            let line = match &read.history_note {
                Some(n) => div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_color(rgb(t.muted))
                    .child(n.clone())
                    .child(late::retry("wiki-read", cx, Self::wiki_load_history)),
                None => (self.late("wiki-read", t, cx, Self::wiki_load_history))
                    .unwrap_or_else(|| div().text_color(rgb(t.muted)).child("載入中…")),
            };
            return line.into_any_element();
        };
        let week = h.week(today());
        let tabs = well(t).children(TABS.iter().map(|&(x, label)| {
            tab(("wiki-tab", x as usize), label, x == p, t).on_click(cx.listener(
                move |r, _, _, cx| {
                    r.wiki.panel = Some(x);
                    cx.notify();
                },
            ))
        }));
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .child(tabs)
            .child(div().flex_1())
            .child(
                div()
                    .text_size(tx(13.))
                    .text_color(rgb(t.muted))
                    .child(format!(
                        "連續 {} 天 · 近 7 天 {}",
                        h.streak(today()),
                        core::duration(week.iter().sum())
                    )),
            );
        let body = match p {
            Panel::Map => self.wiki_map(h, t, cx),
            Panel::History => wiki_days(h, &week, t, cx),
            Panel::Books => wiki_books(h, t, cx),
            _ => wiki_shelf(h, t, cx),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(head)
            .children(
                read.history_note
                    .clone()
                    .map(|n| div().text_size(tx(13.)).text_color(rgb(t.muted)).child(n)),
            )
            .child(body)
            .into_any_element()
    }

    /// 標想讀、讀完，再按一次取消；先改畫面，沒存到再拿回後端的
    fn wiki_mark(&mut self, book: String, mark: Option<Mark>, cx: &mut Context<Self>) {
        if let Some(h) = self.wiki.read.history.as_mut() {
            match mark {
                Some(m) => h.shelf.insert(book.clone(), m),
                None => h.shelf.remove(&book),
            };
        }
        self.wiki.note = None;
        cx.notify();
        self.wiki_ask(
            move |a| a.wiki_mark(&book, mark),
            |r, res, cx| {
                if let Err(e) = res {
                    r.wiki.note = Some(format!("沒存到：{e}").into());
                    r.wiki_load_history(cx);
                }
            },
            cx,
        );
    }

    /// 難度地圖：一個領域一排、四個程度一欄；點一本標出先讀（深一點的底）和之後（淡的底）
    fn wiki_map(&self, h: &History, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let nodes = h.level_map();
        if nodes.is_empty() {
            return div()
                .text_color(rgb(t.muted))
                .child("還沒有書標程度")
                .into_any_element();
        }
        let cur =
            (self.wiki.read.picked.as_ref()).and_then(|b| nodes.iter().find(|n| n.book == *b));
        let names = |v: &[String]| {
            let s: Vec<_> = v.iter().map(|b| h.label(b)).collect();
            if s.is_empty() {
                "沒有".into()
            } else {
                s.join("、")
            }
        };
        let picked = cur.map(|c| {
            let book = c.book.clone();
            card(t)
                .p(px(14.))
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
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(c.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(tx(13.))
                                .text_color(rgb(t.muted))
                                .child(format!("先讀：{}", names(&c.pre)))
                                .child(format!("之後：{}", names(&c.post))),
                        ),
                )
                .child(
                    Button::new("wiki-map-open")
                        .small()
                        .label("打開這本")
                        .on_click(
                            cx.listener(move |r, _, _, cx| r.open_wiki(book.clone(), true, cx)),
                        ),
                )
        });
        let mut domains: Vec<&str> = Vec::new();
        for n in &nodes {
            if !domains.contains(&n.domain()) {
                domains.push(n.domain());
            }
        }
        let cell = |i: usize, n: &LevelNode, cx: &mut Context<Self>| {
            let has =
                |v: fn(&LevelNode) -> &Vec<String>| cur.is_some_and(|c| v(c).contains(&n.book));
            let here = cur.is_some_and(|c| c.book == n.book);
            let bg = if here {
                tint(t.accent, 0x50)
            } else if has(|c| &c.pre) {
                tint(t.accent, 0x2c)
            } else if has(|c| &c.post) {
                tint(t.accent, 0x14)
            } else {
                rgb(t.hover)
            };
            let (book, full) = (n.book.clone(), SharedString::from(n.title.clone()));
            div()
                .id(("wiki-map", i))
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(10.))
                .h(px(30.))
                .rounded(px(8.))
                .bg(bg)
                .text_size(tx(13.))
                .cursor_pointer()
                .when(here, |d| d.font_weight(FontWeight::MEDIUM))
                .when(!here, |d| d.hover(|d| d.bg(rgb(t.sel))))
                .when(n.started, |d| {
                    d.child(
                        Icon::new(IconName::Check)
                            .size(px(12.))
                            .flex_none()
                            .text_color(rgb(t.accent)),
                    )
                })
                .child(div().min_w_0().truncate().child(n.title.clone()))
                .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
                .on_click(cx.listener(move |r, _, _, cx| {
                    let p = &mut r.wiki.read.picked;
                    *p = (p.as_ref() != Some(&book)).then(|| book.clone());
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .children(picked)
            .children(domains.into_iter().map(|d| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(crate::ui::heading(d.to_owned()))
                    .child(div().flex().gap(px(10.)).children(
                        core::map_levels(&nodes).into_iter().map(|lv| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(div().text_size(tx(12.)).text_color(rgb(t.muted)).child(lv))
                                .children(
                                    nodes
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, n)| n.domain() == d && n.level == lv)
                                        .map(|(i, n)| cell(i, n, cx))
                                        .collect::<Vec<_>>(),
                                )
                        }),
                    ))
            }))
            .into_any_element()
    }

    // ---- 頁上面的 ----

    /// 這頁屬於一本書：書名、下一頁提醒、原書。固定在內文上面，捲到哪都按得到「原書」
    pub(super) fn wiki_strip(
        &self,
        p: &Shown,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let h = self.wiki.read.history.as_ref()?;
        let b = h.book_of(&p.slug)?;
        let step = h
            .next_step(&p.slug)
            .filter(|_| self.wiki.read.quiet_next.as_ref() != Some(&b.book));
        let source = b.source.as_ref().map(|s| {
            let label = if s.is_video() {
                "原音檔"
            } else if self.wiki_chapter(p, s).is_some() {
                "原書 · 本章"
            } else {
                "原書"
            };
            Button::new("wiki-source")
                .ghost()
                .small()
                .icon(if s.is_video() {
                    IconName::Play
                } else {
                    IconName::BookOpen
                })
                .label(label)
                .tooltip(if s.is_video() {
                    "到影音播這一集"
                } else {
                    "打開原書，跳到正在讀的這句"
                })
                .on_click(cx.listener(|r, _, window, cx| r.wiki_open_source(window, cx)))
        });
        if step.is_none() && source.is_none() {
            return None;
        }
        let small = || div().truncate().text_size(tx(12.)).text_color(rgb(t.muted));
        let on = step.is_some();
        let text = div().flex_1().min_w_0().flex().flex_col().gap(px(2.));
        let text = match step {
            None => text.child(small().child(b.title.clone())),
            Some(s) => {
                let next = s.next.clone();
                let missed = s.missed(|p| h.label(p));
                text.child(small().child(s.head(&b.title)))
                    .child(
                        div()
                            .id("wiki-next")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(tx(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|d| d.text_color(rgb(t.accent)))
                            .child(div().min_w_0().truncate().child(s.go(&h.label(&s.next))))
                            .child(Icon::new(IconName::ArrowRight).size(px(14.)).flex_none())
                            .on_click(
                                cx.listener(move |r, _, _, cx| r.open_wiki(next.clone(), true, cx)),
                            ),
                    )
                    .children(missed.map(|m| small().child(m)))
            }
        };
        let book = b.book.clone();
        Some(
            div()
                .flex_none()
                .flex()
                .justify_center()
                .px(px(8.))
                .pb(px(12.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(crate::ui::CARD_R))
                        .when(on, |d| d.px(px(12.)).py(px(8.)).bg(rgb(t.hover)))
                        .child(text)
                        .children(source)
                        .when(on, |d| {
                            d.child(
                                Button::new("wiki-next-quiet")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Close)
                                    .tooltip("這本書先不提醒")
                                    .accessibility_label("這本書先不提醒")
                                    .on_click(cx.listener(move |r, _, _, cx| {
                                        r.wiki.read.quiet_next = Some(book.clone());
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    /// 書首頁的先修檢查：程度、每一項讀過沒
    pub(super) fn wiki_prereqs(
        &self,
        p: &Shown,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let h = self.wiki.read.history.as_ref()?;
        if self.wiki.read.quiet_pre.as_ref() == Some(&p.slug) {
            return None;
        }
        let (level, rows) = h.prereqs(&p.slug)?;
        let done = rows.iter().filter(|r| r.read).count();
        let slug = p.slug.clone();
        Some(
            div()
                .mt(px(16.))
                .px(px(16.))
                .py(px(12.))
                .rounded(px(crate::ui::CARD_R))
                .bg(rgb(t.hover))
                .flex()
                .flex_col()
                .gap(px(8.))
                .text_size(tx(14.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .text_size(tx(13.))
                                .text_color(rgb(t.muted))
                                .child(format!(
                                    "程度：{} · 讀之前要會（{done}/{}）",
                                    level.unwrap_or("未標"),
                                    rows.len()
                                )),
                        )
                        .child(
                            Button::new("wiki-pre-quiet")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip("這本書先不顯示先修")
                                .accessibility_label("這本書先不顯示先修")
                                .on_click(cx.listener(move |r, _, _, cx| {
                                    r.wiki.read.quiet_pre = Some(slug.clone());
                                    cx.notify();
                                })),
                        ),
                )
                .children(rows.into_iter().enumerate().map(|(i, r)| {
                    let mark = div().flex_none().size(px(14.)).mt(px(3.)).map(|d| {
                        if r.read {
                            d.child(
                                Icon::new(IconName::Check)
                                    .size(px(14.))
                                    .text_color(rgb(t.accent)),
                            )
                        } else {
                            d.rounded(px(3.)).border_1().border_color(rgb(t.muted))
                        }
                    });
                    let text = match r.page {
                        Some(page) => div()
                            .id(("wiki-pre", i))
                            .min_w_0()
                            .text_color(rgb(t.accent))
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .child(match r.from {
                                Some(f) => format!("{}（{f}）", r.label),
                                None => r.label,
                            })
                            .on_click(
                                cx.listener(move |r, _, _, cx| r.open_wiki(page.clone(), true, cx)),
                            )
                            .into_any_element(),
                        None => div()
                            .min_w_0()
                            .text_color(rgb(t.muted))
                            .child(format!("{}（wiki 裡還沒有）", r.label))
                            .into_any_element(),
                    };
                    div().flex().gap(px(8.)).child(mark).child(text)
                }))
                .into_any_element(),
        )
    }
}

fn label(s: impl Into<SharedString>, t: &Tokens) -> gpui_kit::Div {
    div()
        .pb(px(4.))
        .text_size(tx(12.))
        .text_color(rgb(t.muted))
        .child(s.into())
}

/// 書架進度：在讀、想讀、讀完、還沒開始
fn wiki_shelf(h: &History, t: &Tokens, cx: &mut Context<Root>) -> AnyElement {
    let rows = h.rows();
    if rows.is_empty() {
        return label("Wiki 裡還沒有書", t).into_any_element();
    }
    let row = |i: usize, r: &ShelfRow, cx: &mut Context<Root>| {
        let mark =
            |id: &'static str, name: &'static str, m: Mark, on: bool, cx: &mut Context<Root>| {
                let book = r.book.clone();
                chip((id, i), name, on, t).on_click(
                    cx.listener(move |r, _, _, cx| {
                        r.wiki_mark(book.clone(), (!on).then_some(m), cx)
                    }),
                )
            };
        let (book, full) = (r.book.clone(), SharedString::from(r.title.clone()));
        let pct = r.read as f64 / r.total.max(1) as f64 * 100.;
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(36.))
            .child(
                div()
                    .id(("wiki-shelf", i))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .hover(|d| d.text_color(rgb(t.accent)))
                    .child(r.title.clone())
                    .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
                    .on_click(cx.listener(move |r, _, _, cx| r.open_wiki(book.clone(), true, cx))),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(60.))
                    .child(crate::shelf::bar(pct, t)),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(40.))
                    .text_right()
                    .text_size(tx(13.))
                    .text_color(rgb(t.muted))
                    .child(format!("{}/{}", r.read, r.total)),
            )
            // 沒有「想讀」「接著讀」也留著位置，上下排才對得齊
            .child(div().flex_none().w(px(56.)).children(
                matches!(r.status, Status::Want | Status::New).then(|| {
                    mark(
                        "wiki-want",
                        "想讀",
                        Mark::Want,
                        r.status == Status::Want,
                        cx,
                    )
                }),
            ))
            .child(mark(
                "wiki-done",
                "讀完",
                Mark::Done,
                r.status == Status::Done,
                cx,
            ))
            .child(
                div()
                    .flex_none()
                    .w(px(64.))
                    .children(r.next.clone().map(|next| {
                        Button::new(("wiki-go", i))
                            .ghost()
                            .xsmall()
                            .label(r.go())
                            .text_color(rgb(t.accent))
                            .tooltip(h.label(&next))
                            .on_click(
                                cx.listener(move |r, _, _, cx| r.open_wiki(next.clone(), true, cx)),
                            )
                    })),
            )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(24.))
        .children(Status::ALL.into_iter().filter_map(|s| {
            let group: Vec<_> = rows
                .iter()
                .enumerate()
                .filter(|(_, r)| r.status == s)
                .map(|(i, r)| row(i, r, cx))
                .collect();
            (!group.is_empty()).then(|| {
                div()
                    .child(label(format!("{} {}", s.label(), group.len()), t))
                    .children(group)
            })
        }))
        .into_any_element()
}

/// 書目：書名下面照建議的閱讀順序列各頁
fn wiki_books(h: &History, t: &Tokens, cx: &mut Context<Root>) -> AnyElement {
    div()
        .children(h.books.iter().enumerate().map(|(i, b)| {
            div()
                .pb(px(24.))
                .child(crate::ui::heading(b.title.clone()).pb(px(4.)))
                .children(b.pages.iter().enumerate().map(|(j, s)| {
                    let slug = s.clone();
                    let name = b
                        .titles
                        .get(s)
                        .cloned()
                        .unwrap_or_else(|| leaf(s).to_owned());
                    div()
                        .id(("wiki-book-page", i * 10_000 + j))
                        .mx(px(-8.))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(crate::ui::R))
                        .text_color(rgb(t.muted))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(t.hover)).text_color(rgb(t.fg)))
                        .child(name)
                        .on_click(
                            cx.listener(move |r, _, _, cx| r.open_wiki(slug.clone(), true, cx)),
                        )
                }))
        }))
        .into_any_element()
}

/// 閱讀歷史：近 7 天每天多久、最近讀過的 40 筆
fn wiki_days(h: &History, week: &[u32; 7], t: &Tokens, cx: &mut Context<Root>) -> AnyElement {
    let max = week.iter().copied().max().unwrap_or(0).max(1) as f32;
    let first = today() - 6;
    let bars = div()
        .flex()
        .gap(px(8.))
        .children(week.iter().enumerate().map(|(i, &s)| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .text_size(tx(11.))
                .text_color(rgb(t.muted))
                .child(div().h(px(16.)).when(s > 0, |d| d.child(core::duration(s))))
                .child(div().w_full().h(px(48.)).flex().items_end().child(
                    div().w_full().rounded(px(3.)).map(|d| {
                        if s > 0 {
                            d.h(relative((s as f32 / max).max(0.08)))
                                .bg(tint(t.accent, 0xb0))
                        } else {
                            d.h(px(2.)).bg(rgb(t.line))
                        }
                    }),
                ))
                // 最後一根是今天：寫明，不用自己對星期
                .child(if i + 1 == week.len() {
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.fg))
                        .child("今天")
                } else {
                    div().child(core::weekday(first + i as i64))
                })
        }));
    let rows = h.entries.iter().take(40).enumerate().map(|(i, e)| {
        let path = e.path.clone();
        div()
            .id(("wiki-day", i))
            .flex()
            .items_center()
            .gap(px(12.))
            .mx(px(-8.))
            .px(px(8.))
            .h(px(34.))
            .rounded(px(crate::ui::R))
            .cursor_pointer()
            .hover(|d| d.bg(rgb(t.hover)))
            .child(
                div()
                    .flex_none()
                    .w(px(44.))
                    .text_size(tx(13.))
                    .text_color(rgb(t.muted))
                    .child(e.day.get(5..).unwrap_or(&e.day).replace('-', "/")),
            )
            .child(div().flex_1().min_w_0().truncate().child(h.label(&e.path)))
            .child(
                div()
                    .flex_none()
                    .text_size(tx(13.))
                    .text_color(rgb(t.muted))
                    .child(core::duration(e.seconds)),
            )
            .on_click(cx.listener(move |r, _, _, cx| {
                r.open_wiki(nook_core::wiki::norm_slug(&path).to_owned(), true, cx)
            }))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(24.))
        .child(bars)
        .child(if h.entries.is_empty() {
            label("還沒有紀錄。讀超過 30 秒的頁才會記進來", t)
        } else {
            div().children(rows)
        })
        .into_any_element()
}
