//! 圖書館分頁（桌面）：策展收進來的書，照網頁 /engine/books 的 Library 分頁：分類篩選、排序、搜尋、照分類分組的書卡。
//! 搜尋、篩選和排序在後端（換一次重拿一次），一次一頁、按「再載入」拿下一頁；接頁和分組在 nook_core::shelf；點了有書檔的書用書架同一個閱讀器開。
//! 書卡下面有「加入書架」（同網頁），加好了改成「已在書架」並重拿書架。
//! 不用先加進書架，也能整理到 Wiki、看徽章、開 Wiki 頁、下載：跟書架用同一組（shelf.rs 的 book_marks）。

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::{
    div, hsla, prelude::*, rgb, AnyElement, Context, Entity, FontWeight, SharedString,
    Subscription, Window,
};
use nook_core::api::{ApiError, Domains, LibraryBook};
use nook_core::cache::BookKind;
use nook_core::curation;
use nook_core::media::WIKI_POLL_MS;
use nook_core::natasha::VISIBLE_MAX;
use nook_core::shelf::{self, Filter, LibraryList};

use crate::shelf::{board, book_title, book_w, columns, cover_h, BOOK_R, GAP, INSET};
use crate::theme::{px, tx, Tokens};
use crate::{library, ui, Root, Section};

enum Books {
    Loading,
    Ready(LibraryList),
    Failed(String),
}

#[derive(Default)]
pub(crate) struct Catalog {
    /// 書庫現在看的是圖書館
    pub(crate) shown: bool,
    curation: Option<curation::Panel>,
    curation_visible: bool,
    curation_busy: bool,
    curation_seq: u64,
    /// None：還沒拿過（第一次切過來才拿）
    books: Option<Books>,
    filter: Filter,
    /// 排序選單（shelf::library_sorts）的第幾個
    sort: usize,
    /// 篩選列的領域和本數；拿不到就只留排序
    domains: Option<Domains>,
    query: Option<Entity<InputState>>,
    _query_sub: Option<Subscription>,
    /// 現在這份書單是用什麼字搜的（去過頭尾空白）
    asked: String,
    /// 打一個字加一：停下來還是同一個才搜
    typed: u64,
    /// 正在拿下一頁；沒拿到的原因寫在「再載入」旁邊
    more: bool,
    more_error: Option<SharedString>,
    /// 每拿一次書單加一；回來的不是最新那次就丟掉（篩選連點時舊的晚回來）
    seq: u64,
    /// 正在等圖書館的書整理進 Wiki（只留一個）
    polling: bool,
    /// 正在加入書架的書（還沒回來前再按不送第二次）
    adding: HashSet<i64>,
    /// 加入書架失敗的原因，寫在那本書卡下面
    add_errors: HashMap<i64, String>,
}

/// 開得了的話：id、格式、書名（沒書檔、格式不認得的開不了，同網頁沒書檔不給開）
fn openable(b: &LibraryBook) -> Option<(u64, BookKind, SharedString)> {
    let kind = b.file_type.as_deref().and_then(BookKind::from_ext)?;
    let id = u64::try_from(b.id).ok()?;
    b.has_file()
        .then(|| (id, kind, b.title().to_owned().into()))
}

impl Root {
    /// 只在進圖書館、按重新整理或輪詢時讀。重畫書卡不會另外查。
    pub(crate) fn curation_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.catalog.curation_visible != visible {
            self.catalog.curation_visible = visible;
            if visible {
                self.update_curation(false, cx);
            }
        }
    }

    fn update_curation(&mut self, start: bool, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let c = &mut self.catalog;
        if !c.curation_visible
            || c.curation_busy
            || (start && !c.curation.as_ref().is_some_and(|p| p.enabled))
        {
            return;
        }
        c.curation_busy = true;
        c.curation_seq += 1;
        let seq = c.curation_seq;
        if start {
            c.curation = Some(curation::Panel::sending());
            cx.notify();
        }
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let panel = cx
                .background_executor()
                .spawn(async move { a.curation(start) })
                .await;
            let wait = panel.as_ref().map_or(0, |p| p.poll_ms);
            let _ = this.update(cx, |r, cx| {
                if r.same_api(&api) && r.catalog.curation_seq == seq {
                    r.catalog.curation_busy = false;
                    r.catalog.curation = panel;
                    cx.notify();
                }
            });
            if wait > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(wait))
                    .await;
                let _ = this.update(cx, |r, cx| {
                    if r.same_api(&api) && r.catalog.curation_seq == seq {
                        r.update_curation(false, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// 切到圖書館；第一次才拿
    pub(crate) fn show_catalog(&mut self, cx: &mut Context<Self>) {
        self.mine = None;
        self.wiki_src.tab = None;
        self.catalog.shown = true;
        if self.catalog.books.is_none() {
            self.load_catalog(cx);
            self.load_catalog_domains(cx);
        }
        cx.notify();
    }

    /// 照現在的搜尋、篩選和排序從第一頁拿書單
    pub(crate) fn load_catalog(&mut self, cx: &mut Context<Self>) {
        let c = &mut self.catalog;
        c.asked = c
            .query
            .as_ref()
            .map(|q| q.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        c.books = Some(Books::Loading);
        self.wait("catalog", cx);
        self.fetch_catalog(1, cx);
    }

    /// 搜尋框改了：停一下沒再打、字真的不一樣才搜
    fn catalog_typed(&mut self, cx: &mut Context<Self>) {
        self.catalog.typed += 1;
        let n = self.catalog.typed;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(shelf::LIBRARY_TYPE_MS))
                .await;
            let _ = this.update(cx, |r, cx| {
                let c = &r.catalog;
                let q = c.query.as_ref().map(|q| q.read(cx).value());
                if c.typed == n && q.is_some_and(|q| q.trim() != c.asked) {
                    r.load_catalog(cx);
                }
            });
        })
        .detach();
    }

    /// 拿第 `page` 頁接上去，再拿還沒有的封面
    fn fetch_catalog(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let c = &mut self.catalog;
        c.seq += 1;
        let seq = c.seq;
        c.more = page > 1;
        c.more_error = None;
        let sorts = shelf::library_sorts(c.domains.as_ref());
        // 清單換過、少了一個：沒有這一格就用預設（第一個）
        let sort = sorts
            .get(c.sort)
            .or(sorts.first())
            .map_or("", |s| s.0)
            .to_owned();
        let (f, q) = (c.filter.clone(), c.asked.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.library_books(&f, &sort, &q, page) })
                .await;
            let ids = this
                .update(cx, |r, cx| {
                    // 拿的途中登出、換金鑰或又換了篩選：丟掉
                    if !r.same_api(&api) || r.catalog.seq != seq {
                        return Vec::new();
                    }
                    let c = &mut r.catalog;
                    c.more = false;
                    let mut ids = Vec::new();
                    match got {
                        Ok(p) => {
                            if !matches!(c.books, Some(Books::Ready(_))) {
                                c.books = Some(Books::Ready(LibraryList::default()));
                            }
                            let Some(Books::Ready(l)) = &mut c.books else {
                                return ids;
                            };
                            l.add(p);
                            // 有封面路徑才拿（同網頁）；拿過的不再拿。前幾頁還沒拿完的這次一起
                            ids = l
                                .books
                                .iter()
                                .filter(|b| {
                                    b.thumbnail_path.as_deref().is_some_and(|t| !t.is_empty())
                                })
                                .filter(|b| !r.covers.contains_key(&b.id))
                                .map(|b| b.id)
                                .collect();
                        }
                        Err(ApiError::Unauthorized) => r.expired(),
                        Err(e) if page > 1 => c.more_error = Some(format!("載入失敗：{e}").into()),
                        Err(e) => c.books = Some(Books::Failed(e.to_string())),
                    }
                    r.poll_catalog_wiki(cx);
                    cx.notify();
                    ids
                })
                .unwrap_or_default();
            // 一次一張；一天內拿過的在磁碟上，不連網
            for id in ids {
                let a = api.clone();
                let pic = cx
                    .background_executor()
                    .spawn(async move { a.thumbnail(id).ok().and_then(library::cover) })
                    .await;
                let Some(pic) = pic else { continue };
                let go_on = this
                    .update(cx, |r, cx| {
                        if !r.same_api(&api) {
                            return false;
                        }
                        r.covers.insert(id, pic);
                        cx.notify();
                        // 換了篩選：剩下的交給新的那次拿
                        r.catalog.seq == seq
                    })
                    .unwrap_or(false);
                if !go_on {
                    return;
                }
            }
        })
        .detach();
    }

    /// 剛排進 Wiki 的那本（書架或圖書館按的）：圖書館也有這本就換徽章、開始等
    pub(crate) fn catalog_queued(&mut self, id: i64, status: &str, cx: &mut Context<Self>) {
        if let Some(Books::Ready(l)) = &mut self.catalog.books {
            l.queued(id, status);
        }
        self.poll_catalog_wiki(cx);
    }

    /// 圖書館有書在排隊、整理中：隔一陣子只重拿有那些書的那幾頁，徽章才會動（同書架）；沒在看圖書館就先不拿
    fn poll_catalog_wiki(&mut self, cx: &mut Context<Self>) {
        let busy = |r: &Self| match &r.catalog.books {
            Some(Books::Ready(l)) => l.busy_pages(),
            _ => Vec::new(),
        };
        let Some(api) = self.api.clone() else { return };
        if self.catalog.polling || busy(self).is_empty() {
            return;
        }
        self.catalog.polling = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(WIKI_POLL_MS))
                .await;
            // None：不用再等；空的：這次先不拿
            let next = this.update(cx, |r, _| {
                if !r.same_api(&api) {
                    return None;
                }
                let pages = busy(r);
                r.catalog.polling = !pages.is_empty();
                let c = &r.catalog;
                let show = c.shown && r.section == Section::Library && r.reading.is_none();
                c.polling.then(|| {
                    let sort = shelf::library_sorts(c.domains.as_ref())
                        .get(c.sort)
                        .map_or(String::new(), |s| s.0.to_owned());
                    let pages = if show { pages } else { Vec::new() };
                    (c.seq, c.filter.clone(), sort, c.asked.clone(), pages)
                })
            });
            let Ok(Some((seq, f, sort, q, pages))) = next else {
                break;
            };
            for page in pages {
                let (a, f, sort, q) = (api.clone(), f.clone(), sort.clone(), q.clone());
                let got = cx
                    .background_executor()
                    .spawn(async move { a.library_books(&f, &sort, &q, page) })
                    .await;
                let _ = this.update(cx, |r, cx| {
                    // 途中換了帳號、篩選或又拿了一頁：這次不算，下一輪照新的拿
                    if !r.same_api(&api) || r.catalog.seq != seq {
                        return;
                    }
                    if let (Ok(p), Some(Books::Ready(l))) = (got, &mut r.catalog.books) {
                        l.refresh(p);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// 加入書架：背景送，回來先核金鑰；成功把那本標成在書架上、重拿書架，失敗把原因寫在書卡下面
    fn add_to_shelf(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        if !self.catalog.adding.insert(id) {
            return;
        }
        self.catalog.add_errors.remove(&id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.add_to_shelf(id) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                r.catalog.adding.remove(&id);
                match got {
                    Ok(()) => {
                        if let Some(Books::Ready(l)) = &mut r.catalog.books {
                            for b in l.books.iter_mut().filter(|b| b.id == id) {
                                b.in_shelf = Some(true);
                            }
                        }
                        r.load_shelf(cx);
                    }
                    // 寫入這支 401 多半是舊金鑰還沒有 library:write（或後端還沒上線），不登出；真的過期由讀取那幾支走 expired()
                    Err(ApiError::Unauthorized | ApiError::Http(403)) => {
                        r.catalog.add_errors.insert(id, shelf::NO_WRITE.to_owned());
                    }
                    Err(e) => {
                        r.catalog
                            .add_errors
                            .insert(id, format!("加入書架失敗：{e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 篩選列的領域和本數（只算圖書館的，跟網頁同一支）；拿不到就不畫篩選
    fn load_catalog_domains(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.library_domains() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                match got {
                    Ok(d) => r.catalog.domains = Some(d),
                    // 金鑰過期由書單那支走 expired()；這支失敗只是不畫篩選
                    Err(e) => eprintln!("nook: 拿不到圖書館分類：{e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 標題列右邊：搜尋框、重新整理
    pub(crate) fn catalog_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let q = match &self.catalog.query {
            Some(q) => q.clone(),
            None => {
                let q = cx.new(|cx| InputState::new(window, cx).placeholder("找書名、簡介或分類"));
                let sub = cx.subscribe_in(&q, window, |r, _, ev: &InputEvent, _, cx| {
                    if let InputEvent::Change = ev {
                        r.catalog_typed(cx);
                    }
                });
                self.catalog.query = Some(q.clone());
                self.catalog._query_sub = Some(sub);
                q
            }
        };
        vec![
            div()
                // 跟書架的搜尋框一樣：開著 Natasha 時縮一點
                .flex_grow(1.)
                .flex_shrink_0()
                .flex_basis(px(136.))
                .min_w(px(136.)) // 沒寫的話整組會少算這一段，蓋到左邊的分頁
                .max_w(px(240.))
                .child(
                    Input::new(&q)
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).small()),
                )
                .into_any_element(),
            Button::new("catalog-refresh")
                .ghost()
                .small()
                .icon(IconName::RefreshCw)
                .tooltip("重新整理")
                .accessibility_label("重新整理")
                .on_click(cx.listener(|r, _, _, cx| {
                    r.load_catalog(cx);
                    r.load_catalog_domains(cx);
                    r.update_curation(false, cx);
                }))
                .into_any_element(),
        ]
    }

    /// 圖書館畫面上的書名，照分組的順序（給 Natasha 的 visible）
    pub(crate) fn catalog_titles(&self) -> Vec<String> {
        let c = &self.catalog;
        let Some(Books::Ready(list)) = &c.books else {
            return Vec::new();
        };
        let domains = c.domains.as_ref().map_or(&[][..], |d| &d.domains[..]);
        shelf::library_groups(&list.books, domains, &c.filter)
            .into_iter()
            .flat_map(|(_, books)| books)
            .take(VISIBLE_MAX)
            .map(|b| b.title().to_owned())
            .collect()
    }

    pub(crate) fn catalog_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.catalog;
        let root = cx.entity().downgrade();
        let sorts = ui::sort_menu(
            "lib-sort",
            shelf::library_sorts(c.domains.as_ref())
                .iter()
                .map(|(_, label)| label.to_string())
                .collect(),
            c.sort,
            move |i, _, cx| {
                let _ = root.update(cx, |r, cx| {
                    if r.catalog.sort != i {
                        r.catalog.sort = i;
                        r.load_catalog(cx);
                    }
                });
            },
            t,
        );
        let tools = c.domains.as_ref().map(|d| {
            self.filter_rows(
                d,
                &c.filter,
                |r| &mut r.catalog.filter,
                |r, cx| r.load_catalog(cx),
                t,
                cx,
            )
        });
        let title = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(8.))
            .child(ui::heading("圖書館"))
            .children(c.curation.as_ref().filter(|p| p.show_button).map(|p| {
                Button::new("curate-now")
                    .small()
                    .label("立即找書")
                    .disabled(!p.enabled || c.curation_busy)
                    .on_click(cx.listener(|r, _, _, cx| r.update_curation(true, cx)))
            }))
            .child(div().flex_1())
            .child(sorts);

        let body = match &c.books {
            None | Some(Books::Loading) => div()
                .children(self.late("catalog", t, cx, Self::load_catalog))
                .child(self.skeleton(t))
                .into_any_element(),
            Some(Books::Failed(e)) => {
                ui::empty(Lucide::CloudOff, "拿不到圖書館", Some(e.clone().into()), t)
                    .child(
                        Button::new("catalog-retry")
                            .secondary()
                            .small()
                            .label("再試一次")
                            .on_click(cx.listener(|r, _, _, cx| r.load_catalog(cx))),
                    )
                    .into_any_element()
            }
            Some(Books::Ready(list)) => {
                let narrowed = !c.filter.is_empty() || !c.asked.is_empty();
                if list.books.is_empty() && narrowed {
                    ui::empty(Lucide::ListFilter, "沒有符合的書", None, t)
                        .child(
                            Button::new("catalog-clear")
                                .secondary()
                                .small()
                                .label("清除篩選")
                                .on_click(cx.listener(|r, _, window, cx| {
                                    if let Some(q) = r.catalog.query.clone() {
                                        q.update(cx, |q, cx| q.set_value("", window, cx));
                                    }
                                    r.catalog.filter = Filter::default();
                                    r.load_catalog(cx);
                                })),
                        )
                        .into_any_element()
                } else if list.books.is_empty() {
                    ui::empty(
                        Lucide::LibraryBig,
                        "圖書館還沒有書",
                        Some("策展跑完會把挑到的書放在這裡".into()),
                        t,
                    )
                    .into_any_element()
                } else {
                    let w = self.shelf_ui.width.get();
                    let cols = columns(w);
                    let w = book_w(w, cols);
                    let domains = c.domains.as_ref().map_or(&[][..], |d| &d.domains[..]);
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(32.))
                        .children(
                            shelf::library_groups(&list.books, domains, &c.filter)
                                .into_iter()
                                .map(|(label, books)| {
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(16.))
                                        .children((!label.is_empty()).then(|| {
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .child(
                                                    div()
                                                        .text_size(tx(14.))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .child(label),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(tx(12.))
                                                        .text_color(rgb(t.muted))
                                                        .child(format!("{} 本", books.len())),
                                                )
                                        }))
                                        .children(
                                            books
                                                .chunks(cols)
                                                .map(|row| self.catalog_row(row, w, t, cx)),
                                        )
                                }),
                        )
                        .children((list.left() > 0).then(|| {
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(12.))
                                .child(
                                    Button::new("catalog-more")
                                        .secondary()
                                        .small()
                                        .loading(c.more)
                                        .label(format!("再載入（還有 {} 本）", list.left()))
                                        .on_click(cx.listener(|r, _, _, cx| {
                                            if let (false, Some(Books::Ready(l))) =
                                                (r.catalog.more, &r.catalog.books)
                                            {
                                                let next = l.next();
                                                r.fetch_catalog(next, cx);
                                            }
                                        })),
                                )
                                .children(c.more_error.clone().map(|e| {
                                    div().text_size(tx(12.)).text_color(rgb(t.muted)).child(e)
                                }))
                        }))
                        .into_any_element()
                }
            }
        };

        self.shelf_frame(
            "catalog",
            div()
                .flex()
                .flex_col()
                .gap(px(24.))
                .children(tools)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .child(title)
                        .children(c.curation.as_ref().map(|p| {
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .when(!p.words.is_empty(), |d| {
                                    d.child(div().text_size(tx(14.)).child(p.words.clone()))
                                })
                                .when(p.show_button, |d| {
                                    d.child(
                                        div()
                                            .text_size(tx(12.))
                                            .text_color(rgb(t.muted))
                                            .child(curation::NOTE),
                                    )
                                })
                        }))
                        .child(body),
                )
                .into_any_element(),
            t,
        )
    }

    /// 一排書（同書架）：封面站在層板上（右上角是策展分數），書名和分類在層板下面
    fn catalog_row(
        &self,
        row: &[&LibraryBook],
        w: f32,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let click =
            |d: gpui_kit::Stateful<gpui_kit::Div>, b: &LibraryBook, cx: &mut Context<Self>| {
                match openable(b) {
                    Some((id, kind, title)) => d.cursor_pointer().on_click(
                        cx.listener(move |r, _, _, cx| r.open(id, kind, title.clone(), None, cx)),
                    ),
                    None => d,
                }
            };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(cover_h(w) + 8.))
                    .px(px(INSET))
                    .flex()
                    .items_end()
                    .gap(px(GAP))
                    .children(row.iter().map(|b| {
                        let card = div()
                            .id(("lib-book", b.id as usize))
                            .group("book")
                            .relative()
                            .rounded(px(BOOK_R))
                            .shadow_md()
                            .when(openable(b).is_some(), |d| {
                                d.hover(|s| s.shadow_lg().mb(px(4.)))
                            })
                            .child(self.cover(b.id, b.title(), None, w, cover_h(w), t))
                            .children(b.relevance_score.map(|s| {
                                div()
                                    .absolute()
                                    .top(px(8.))
                                    .right(px(8.))
                                    .px(px(6.))
                                    .rounded(px(4.))
                                    .bg(hsla(0., 0., 0., 0.6))
                                    .text_color(gpui_kit::white())
                                    .text_size(tx(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("{} 分", s.round()))
                            }))
                            .children(self.book_marks(&b.as_book(), b.has_file(), t, cx));
                        click(card, b, cx)
                    })),
            )
            .child(board(t))
            .child(
                div()
                    .px(px(INSET))
                    .pt(px(10.))
                    .flex()
                    .gap(px(GAP))
                    .children(row.iter().map(|b| {
                        let meta = div()
                            .id(("lib-meta", b.id as usize))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(book_title(b.title()))
                            .child(
                                div()
                                    .h(tx(18.))
                                    .text_size(tx(12.))
                                    .text_color(rgb(t.muted))
                                    .truncate()
                                    .child(shelf::library_sub(b, self.catalog.domains.as_ref())),
                            );
                        // 按鈕放在可點開書的那塊外面，按了才不會順便開書
                        div()
                            .w(px(w))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(click(meta, b, cx))
                            .child(self.shelf_state(b, t, cx))
                            .children(self.book_lines(&b.as_book(), t))
                            .children(self.catalog.add_errors.get(&b.id).map(|e| {
                                div()
                                    .text_size(tx(12.))
                                    .text_color(rgb(t.warn))
                                    .child(e.clone())
                            }))
                    })),
            )
            .into_any_element()
    }

    /// 書卡下面：在書架上寫「已在書架」，不在就是「加入書架」（送出中按不了）
    fn shelf_state(&self, b: &LibraryBook, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        if b.in_shelf == Some(true) {
            return div()
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(24.))
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(
                    Icon::new(IconName::Check)
                        .size(px(13.))
                        .text_color(rgb(t.accent)),
                )
                .child("已在書架")
                .into_any_element();
        }
        let id = b.id;
        let busy = self.catalog.adding.contains(&id);
        div()
            .child(
                Button::new(("lib-add", id as usize))
                    .secondary()
                    .small()
                    .icon(IconName::Plus)
                    .label(if busy { "加入中…" } else { "加入書架" })
                    .loading(busy)
                    .on_click(cx.listener(move |r, _, _, cx| r.add_to_shelf(id, cx))),
            )
            .into_any_element()
    }
}
