//! ⌘K（Windows Ctrl+K）快速跳到：打幾個字找書、Wiki 頁、影音、各頁和指令，旁邊寫快捷鍵
//!
//! 參考 Readwise Reader 的 ⌘K 指令盤、Obsidian 快速切換：沒打字列最近開過的、繼續讀、各頁和指令；
//! 打字就比對全部（nook_core::find，Android 共用）；↑↓（或 Tab）選、Enter 開、Esc 關；最後一列接 Wiki 全文搜。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::Icon;
use gpui_kit::{
    div, prelude::*, rgb, AnyElement, App, Context, Entity, FontWeight, KeyDownEvent, ScrollHandle,
    SharedString, Subscription, Window,
};
use nook_core::api::Book;
use nook_core::media::Asset;

use crate::theme::{px, tx, Tokens};
use crate::{Root, Section, Shelf, MOD};

/// 打字時最多列幾項（再多不如多打一個字）
const LIMIT: usize = 30;
/// 最近開過記幾項
const RECENT: usize = 6;

#[derive(Clone)]
pub(crate) enum Go {
    Page(Section),
    /// 放大／縮回 Natasha（側欄沒有她這頁了，#1196）
    Natasha,
    /// 右欄打開／收起
    NatashaSide,
    /// 1 放大、-1 縮小、0 回原本大小
    Zoom(i32),
    Book(Book),
    Wiki(String),
    Episode(Asset),
    WikiSearch(String),
    /// 這台電腦的 Wiki：頁、全文搜
    Local(String),
    LocalSearch(String),
}

#[derive(Clone)]
pub(crate) struct Pick {
    go: Go,
    title: SharedString,
    /// 右邊灰字：快捷鍵、作者、來源
    note: SharedString,
    icon: Lucide,
    /// 比對用的字（標題以外：作者、來源、slug）
    extra: String,
}

impl Pick {
    fn new(
        go: Go,
        title: impl Into<SharedString>,
        note: impl Into<SharedString>,
        icon: Lucide,
    ) -> Self {
        Pick {
            go,
            title: title.into(),
            note: note.into(),
            icon,
            extra: String::new(),
        }
    }

    pub(crate) fn book(b: &Book) -> Self {
        let author = b.author.clone().unwrap_or_default();
        Pick {
            extra: author.clone(),
            ..Pick::new(
                Go::Book(b.clone()),
                b.title().to_owned(),
                author,
                Lucide::LibraryBig,
            )
        }
    }

    pub(crate) fn wiki(slug: &str, title: &str) -> Self {
        let title = if title.is_empty() {
            slug.rsplit('/').next().unwrap_or(slug).to_owned()
        } else {
            title.to_owned()
        };
        Pick {
            extra: slug.to_owned(),
            ..Pick::new(
                Go::Wiki(slug.to_owned()),
                title,
                "Wiki",
                Lucide::BookOpenText,
            )
        }
    }

    pub(crate) fn episode(a: &Asset) -> Self {
        let from = a.source_name.clone().unwrap_or_else(|| a.source.clone());
        Pick {
            extra: from.clone(),
            ..Pick::new(
                Go::Episode(a.clone()),
                a.title.clone(),
                from,
                Lucide::Headphones,
            )
        }
    }

    /// 同一本書、同一頁、同一集算同一項（最近開過不重複）
    fn same(&self, o: &Pick) -> bool {
        match (&self.go, &o.go) {
            (Go::Book(a), Go::Book(b)) => a.id == b.id,
            (Go::Wiki(a), Go::Wiki(b)) => a == b,
            (Go::Episode(a), Go::Episode(b)) => a.video_id == b.video_id,
            _ => false,
        }
    }
}

pub(crate) struct Palette {
    q: Entity<InputState>,
    _sub: Subscription,
    sel: usize,
    scroll: ScrollHandle,
}

/// 各頁和指令：快捷鍵跟 main 的 KeyBinding 一致
fn pages_and_commands() -> Vec<Pick> {
    let page =
        |s: Section, key: &str| Pick::new(Go::Page(s), s.title(), format!("{MOD}{key}"), s.icon());
    vec![
        page(Section::Library, "1"),
        page(Section::Media, "2"),
        page(Section::Wiki, "3"),
        page(Section::Hot, "4"),
        page(Section::Classroom, "5"),
        page(Section::Chip, "6"),
        page(Section::Llm, "7"),
        page(Section::Settings, ","),
        Pick::new(
            Go::Natasha,
            "放大／縮回 Natasha",
            format!("{MOD}⇧\\"),
            Lucide::MessageCircle,
        ),
        Pick::new(
            Go::NatashaSide,
            "打開／收起 Natasha",
            format!("{MOD}\\"),
            Lucide::MessageCircle,
        ),
        Pick::new(Go::Zoom(1), "放大字", format!("{MOD}="), Lucide::Plus),
        Pick::new(Go::Zoom(-1), "縮小字", format!("{MOD}-"), Lucide::Minus),
        Pick::new(
            Go::Zoom(0),
            "字回原本大小",
            format!("{MOD}0"),
            Lucide::Square,
        ),
    ]
}

impl Root {
    pub(crate) fn palette_toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            return self.palette_close(window, cx);
        }
        let q =
            cx.new(|cx| InputState::new(window, cx).placeholder("找書、Wiki 頁、影音、頁面或指令"));
        let sub = cx.subscribe_in(&q, window, |r, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => r.palette_pick(None, window, cx),
            InputEvent::Change => {
                if let Some(p) = r.palette.as_mut() {
                    p.sel = 0;
                    p.scroll.scroll_to_item(0);
                }
                cx.notify();
            }
            _ => {}
        });
        q.update(cx, |s, cx| s.focus(window, cx));
        self.palette = Some(Palette {
            q,
            _sub: sub,
            sel: 0,
            scroll: ScrollHandle::new(),
        });
        // Wiki 頁索引、影音清單還沒拿的先拿（拿到就重畫，列表跟著多）；在看這台電腦的 Wiki 就不連後端
        if !self.on_local() {
            self.wiki_load_index(cx);
            self.media_want(cx);
        }
        cx.notify();
    }

    pub(crate) fn palette_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// 開過一本書、一頁 Wiki、一集影音：記到最近開過（這次開 App 的）
    pub(crate) fn palette_seen(&mut self, p: Pick) {
        self.recent.retain(|o| !o.same(&p));
        self.recent.insert(0, p);
        self.recent.truncate(RECENT);
    }

    /// 現在要列的：沒打字是最近開過、繼續讀、各頁和指令；打字就比對全部，最後一列 Wiki 全文搜
    fn palette_rows(&self, query: &str, cx: &App) -> Vec<Pick> {
        let books: &[Book] = match &self.shelf {
            Shelf::Ready(b) => b,
            _ => &[],
        };
        if query.trim().is_empty() {
            let mut rows: Vec<Pick> = self.recent.clone();
            for b in nook_core::shelf::continue_reading(books, 3) {
                let p = Pick::book(b);
                if !rows.iter().any(|o| o.same(&p)) {
                    rows.push(Pick {
                        note: "繼續讀".into(),
                        ..p
                    });
                }
            }
            rows.extend(pages_and_commands());
            return rows;
        }
        let q = query.trim().to_owned();
        if self.on_local() {
            // 只找這台電腦的：打的字可能是公司的東西，不能變成送去後端的搜尋
            let mut all = pages_and_commands();
            all.extend(self.local_titles(cx).into_iter().map(|(s, t)| Pick {
                extra: s.clone(),
                ..Pick::new(Go::Local(s), t, "這台電腦", Lucide::BookOpenText)
            }));
            let mut rows =
                nook_core::find::rank(query, all, |p| format!("{} {}", p.title, p.extra), LIMIT);
            rows.push(Pick::new(
                Go::LocalSearch(q.clone()),
                format!("在這台電腦的 Wiki 搜「{q}」"),
                "Enter",
                Lucide::Search,
            ));
            return rows;
        }
        let mut all = pages_and_commands();
        all.extend(books.iter().map(Pick::book));
        all.extend(self.wiki_titles().map(|(s, t)| Pick::wiki(s, t)));
        all.extend(self.media_assets().iter().map(Pick::episode));
        let mut rows =
            nook_core::find::rank(query, all, |p| format!("{} {}", p.title, p.extra), LIMIT);
        rows.push(Pick::new(
            Go::WikiSearch(q.clone()),
            format!("在 Wiki 全文搜「{q}」"),
            "Enter",
            Lucide::Search,
        ));
        rows
    }

    /// 開選的那項（None 是目前反白的）
    fn palette_pick(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.palette else { return };
        let q = p.q.read(cx).value().to_string();
        let rows = self.palette_rows(&q, cx);
        let Some(pick) = rows.into_iter().nth(ix.unwrap_or(p.sel)) else {
            return;
        };
        self.palette_close(window, cx);
        match pick.go {
            Go::Page(s) => self.go(s, cx),
            Go::Natasha => self.natasha_zoom(cx),
            Go::NatashaSide => self.natasha_toggle(cx),
            Go::Zoom(n) => self.set_look(
                |l| {
                    if n == 0 {
                        l.zoom = 100;
                    } else {
                        l.zoom_by(n);
                    }
                },
                window,
                cx,
            ),
            Go::Book(b) => {
                self.go_read(cx);
                self.open_book(&b, cx);
            }
            Go::Wiki(slug) => {
                self.local_switch(false, cx);
                self.go(Section::Wiki, cx);
                self.open_wiki(slug, true, cx);
            }
            Go::Episode(a) => {
                self.go(Section::Media, cx);
                self.open_episode(a, window, cx);
            }
            Go::WikiSearch(q) => {
                self.local_switch(false, cx);
                self.go(Section::Wiki, cx);
                self.wiki_search_for(q, window, cx);
            }
            Go::Local(slug) => {
                let v = self.local_view(cx);
                v.update(cx, |v, cx| v.show(slug, true, cx));
            }
            Go::LocalSearch(q) => {
                let v = self.local_view(cx);
                v.update(cx, |v, cx| v.search(q, cx));
            }
        }
    }

    /// ↑↓ 選、Esc 關（輸入框之前先攔）；Enter 由輸入框的 PressEnter 接；Tab 見 palette_tab_key
    fn palette_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.palette.is_none() {
            return false;
        }
        let key = ev.keystroke.key.as_str();
        if key == "escape" {
            self.palette_close(window, cx);
            return true;
        }
        let step: isize = match key {
            "down" => 1,
            "up" => -1,
            _ => return false,
        };
        self.palette_step(step, cx)
    }

    /// Tab／Shift＋Tab 當 ↓↑：Tab 會先被按鍵綁定拿去換焦點（焦點跑出輸入框後 Esc 就關不掉），
    /// 所以由 Root 的 intercept_keystrokes 先送來
    pub(crate) fn palette_tab_key(
        &mut self,
        k: &gpui_kit::Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = k.modifiers;
        if self.palette.is_none() || k.key != "tab" || m.control || m.platform || m.alt {
            return false;
        }
        self.palette_step(if m.shift { -1 } else { 1 }, cx)
    }

    fn palette_step(&mut self, step: isize, cx: &mut Context<Self>) -> bool {
        let Some(p) = &self.palette else { return false };
        let q = p.q.read(cx).value().to_string();
        let n = self.palette_rows(&q, cx).len();
        let Some(p) = self.palette.as_mut() else {
            return false;
        };
        if n > 0 {
            p.sel = (p.sel as isize + step).rem_euclid(n as isize) as usize;
            p.scroll.scroll_to_item(p.sel);
        }
        cx.notify();
        true
    }

    pub(crate) fn palette_view(
        &mut self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.palette.as_ref()?;
        let q = p.q.clone();
        let text = q.read(cx).value().to_string();
        let rows = self.palette_rows(&text, cx);
        let sel = p.sel.min(rows.len().saturating_sub(1));
        let scroll = p.scroll.clone();
        let loading =
            !text.trim().is_empty() && !self.on_local() && self.wiki_titles().next().is_none();

        let list = rows.into_iter().enumerate().map(|(i, r)| {
            let on = i == sel;
            div()
                .id(("palette-row", i))
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(34.))
                .px(px(10.))
                .rounded(px(8.))
                .cursor_pointer()
                .text_color(rgb(if on { t.fg } else { t.muted }))
                .map(|d| {
                    if on {
                        d.bg(rgb(t.sel))
                    } else {
                        d.hover(|d| d.bg(rgb(t.hover)).text_color(rgb(t.fg)))
                    }
                })
                .on_click(cx.listener(move |r, _, window, cx| r.palette_pick(Some(i), window, cx)))
                .child(
                    Icon::new(r.icon)
                        .size(px(16.))
                        .flex_none()
                        .when(on, |i| i.text_color(rgb(t.accent))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(t.fg))
                        .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                        .child(r.title),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(px(180.))
                        .truncate()
                        .text_size(tx(12.))
                        .child(r.note),
                )
        });

        let panel = div()
            .id("palette-panel")
            .absolute()
            .top(px(48.))
            .left_0()
            .right_0()
            .mx_auto()
            .w(px(600.))
            .max_w(window.viewport_size().width - px(32.))
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .bg(rgb(t.card))
            .rounded(px(crate::ui::CARD_R))
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|r, ev: &KeyDownEvent, window, cx| {
                if r.palette_key(ev, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(Input::new(&q).cleanable(true))
            .child(
                div()
                    .id("palette-list")
                    .max_h(window.viewport_size().height * 0.6)
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .flex()
                    .flex_col()
                    .children(list),
            )
            .child(
                div()
                    .px(px(10.))
                    .text_size(tx(11.))
                    .text_color(rgb(t.muted))
                    .child(if loading {
                        "Wiki 頁還在載入…".to_owned()
                    } else {
                        format!("↑↓ 或 Tab 選 · Enter 開 · Esc 關 · {MOD}K 隨時叫出")
                    }),
            );

        Some(
            div()
                .id("palette-scrim")
                .absolute()
                .inset_0()
                .bg(gpui_kit::black().opacity(0.3))
                .on_click(cx.listener(|r, _, window, cx| r.palette_close(window, cx)))
                .child(panel)
                .into_any_element(),
        )
    }
}
