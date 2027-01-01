//! 書架（桌面）：標題列的搜尋框、排序和分類、繼續閱讀、一排排放在層板上的書。
//! 篩、排、挑「繼續閱讀」在 nook_core::shelf（Android 共用），這裡只畫。

use std::cell::{Cell, OnceCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::{
    canvas, div, hsla, img, linear_color_stop, linear_gradient, list, prelude::*, relative, rgb,
    AnyElement, App, Context, Entity, FontWeight, ListAlignment, ListState, ObjectFit,
    SharedString, Subscription, Window,
};
use nook_core::api::{ApiError, Book, Domains, Progress, ProgressSummary};
use nook_core::look;
use nook_core::media::WIKI_POLL_MS;
use nook_core::natasha::VISIBLE_MAX;
use nook_core::shelf::{self, Filter, Sort};

use crate::theme::{px, tx, Tokens};
use crate::{ui, Root, Section, Shelf};

/// 書卡最窄多寬、書和書的間隔
const CARD_W: f32 = 140.;
pub(crate) const GAP: f32 = 28.;
/// 書離層板左右的空
pub(crate) const INSET: f32 = 16.;
/// 書角
pub(crate) const BOOK_R: f32 = 3.;

#[derive(Default)]
pub(crate) struct ShelfUi {
    query: Option<Entity<InputState>>,
    _query_sub: Option<Subscription>,
    filter: Filter,
    /// 篩選列的領域和本數；拿不到（舊後端、金鑰不收）就只留排序
    domains: Option<Domains>,
    sort: Sort,
    /// 寫在那本書下面的一句話（打不開、下載到哪、沒下載成），`true` 是出錯
    notes: HashMap<i64, (String, bool)>,
    /// 有書在整理進 wiki，正在定時重拿書單
    polling: bool,
    /// 按了「整理到 Wiki」、還在送的書
    ingesting: HashSet<i64>,
    /// 書架那塊量到的寬；畫完才知道，變了下一幀照新的寬重排（圖書館分頁也用這個）
    pub(crate) width: Rc<Cell<f32>>,
    /// 書架的捲動：第 0 項是篩選、繼續閱讀和標題，之後一項一排書；只畫看得到的排
    rows: OnceCell<ListState>,
}

/// 沒封面的書：布面的顏色和燙在上面的字色（跟層板一樣是東西本身的顏色，不跟主題）
const CLOTH: [(u32, u32); 10] = [
    (0x6e4640, 0xf0e2cf), // 酒紅
    (0x5a6650, 0xeee8d6), // 苔綠
    (0x4a5c6b, 0xe9e6db), // 藍灰
    (0x9c7a48, 0xfaf1dc), // 赭
    (0x3f444c, 0xe4ddcf), // 墨
    (0x946a59, 0xf8ebdd), // 陶土
    (0x7d8669, 0xf6f2e2), // 鼠尾草
    (0x655466, 0xeee3e6), // 紫灰
    (0xd9cdb5, 0x51463a), // 亞麻
    (0xb9b3a5, 0x40403c), // 石灰
];

/// 照 id 挑，同一本永遠同一塊布
fn cloth(id: i64) -> (u32, u32) {
    let h = id.unsigned_abs().wrapping_mul(2_654_435_761) >> 16;
    CLOTH[(h % CLOTH.len() as u64) as usize]
}

/// 書封上的字：有襯線的像印出來的書名；別的系統沒有這套就用介面的字
fn title_font(d: gpui_kit::Div) -> gpui_kit::Div {
    if cfg!(target_os = "macos") {
        d.font_family("Songti TC")
    } else {
        d
    }
}

/// 一排放幾本
pub(crate) fn columns(width: f32) -> usize {
    if width <= 0. {
        return 6;
    }
    (((width - 2. * INSET + GAP) / (CARD_W + GAP)) as usize).max(1)
}

/// 一排放 cols 本時一本多寬：剩下的空平均分給每本，書架左右就齊（最寬 180，很窄的視窗只放一本時不會變超大）
pub(crate) fn book_w(width: f32, cols: usize) -> f32 {
    if width <= 0. {
        return CARD_W;
    }
    let gaps = (cols - 1) as f32 * GAP;
    ((width - 2. * INSET - gaps) / cols as f32).clamp(CARD_W, 180.)
}

/// 封面 3:4
pub(crate) fn cover_h(w: f32) -> f32 {
    w * 4. / 3.
}

/// 頁首的搜尋框（書架、我的劃線）
pub(crate) fn search_box(q: &Entity<InputState>) -> AnyElement {
    div()
        .ml_auto()
        // 開著 Natasha 時縮一點，後面兩顆鈕才不會掉到下一行
        .flex_grow(1.)
        .flex_shrink_0()
        .flex_basis(px(136.))
        .min_w(px(136.)) // 沒寫的話整組會少算這一段，蓋到左邊的分頁
        .max_w(px(240.))
        .child(
            Input::new(q)
                .small()
                .cleanable(true)
                .prefix(Icon::new(IconName::Search).small()),
        )
        .into_any_element()
}

impl Root {
    /// 搜尋框第一次畫時建（要 window）
    pub(crate) fn shelf_query(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(q) = &self.shelf_ui.query {
            return q.clone();
        }
        let q = cx.new(|cx| InputState::new(window, cx).placeholder("找書名或作者"));
        let sub = cx.subscribe_in(&q, window, |_, _, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                cx.notify();
            }
        });
        self.shelf_ui.query = Some(q.clone());
        self.shelf_ui._query_sub = Some(sub);
        q
    }

    /// 拿篩選列的領域和本數（跟網頁書架同一支）；拿不到就不畫篩選
    pub(crate) fn load_domains(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.shelf_domains() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                match got {
                    Ok(d) => r.shelf_ui.domains = Some(d),
                    // 金鑰真的過期，同時拿的書單會 401 走 expired()；這支單獨 401／403
                    // 多半是後端還沒收 Nook 金鑰（#5903 上線前），只是不畫篩選
                    Err(e) => eprintln!("nook: 拿不到書架分類：{e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 登出、金鑰失效：搜尋框重建、篩選拿掉（下一個登入的人看不到搜過什麼）
    pub(crate) fn shelf_reset(&mut self) {
        self.shelf_ui = ShelfUi::default();
    }

    /// 字大小、縮放變了：每排書的高度重量
    pub(crate) fn shelf_remeasure(&self) {
        if let Some(rows) = self.shelf_ui.rows.get() {
            rows.remeasure();
        }
    }

    /// 有書在排隊或整理中：每 20 秒重拿一次書單換徽章（畫面不閃、拿不到就留著舊的）；看著別頁或在看書時先不拿
    pub(crate) fn poll_shelf_wiki(&mut self, cx: &mut Context<Self>) {
        let busy = |r: &Self| matches!(&r.shelf, Shelf::Ready(b) if shelf::wiki_busy(b));
        let Some(api) = self.api.clone().filter(|_| busy(self)) else {
            return;
        };
        if self.shelf_ui.polling {
            return;
        }
        self.shelf_ui.polling = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(WIKI_POLL_MS))
                .await;
            // None：不用再等；Some(false)：這次先不拿
            let next = this.update(cx, |r, _| {
                if !r.same_api(&api) {
                    return None;
                }
                r.shelf_ui.polling = busy(r);
                busy(r).then(|| r.section == Section::Library && r.reading.is_none())
            });
            let Ok(Some(show)) = next else { break };
            if !show {
                continue;
            }
            let _ = this.update(cx, |r, cx| r.refresh_shelf(cx));
        })
        .detach();
    }

    /// 重拿書單，換掉徽章（畫面不閃、拿不到就留著舊的）
    pub(crate) fn refresh_shelf(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.list_books() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                match got {
                    Ok(b) => {
                        r.old.remove("shelf");
                        r.shelf = Shelf::Ready(b)
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => eprintln!("nook: 書單沒更新：{e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 書卡的「整理到 Wiki」：排進去後先把這本的狀態改成後端回的（徽章馬上變），再照常輪詢
    fn ingest_book(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        if !self.shelf_ui.ingesting.insert(id) {
            return;
        }
        self.shelf_ui.notes.remove(&id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.ingest_book(id) })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.shelf_ui.ingesting.remove(&id);
                if !r.same_api(&api) {
                    return;
                }
                match got {
                    Ok(status) => {
                        if let Shelf::Ready(books) = &mut r.shelf {
                            if let Some(b) = books.iter_mut().find(|b| b.id == id) {
                                b.wiki_status = Some(status.clone());
                            }
                        }
                        r.poll_shelf_wiki(cx);
                        r.catalog_queued(id, &status, cx);
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => r.book_note(id, nook_core::media::act_error(&e), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 在那本書下面寫一句話
    pub(crate) fn book_note(&mut self, id: i64, note: String, bad: bool, cx: &mut Context<Self>) {
        self.shelf_ui.notes.insert(id, (note, bad));
        cx.notify();
    }

    /// 下載原檔：先問存在哪（預設「下載」資料夾），存好在 Finder／檔案總管指出來
    fn save_book(&mut self, b: &Book, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let id = b.id;
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        let dir = home.map(|h| PathBuf::from(h).join("Downloads"));
        let Some(doing) = crate::swap::picker() else {
            return;
        };
        let pick = cx.prompt_for_new_path(&dir.unwrap_or_default(), Some(&b.save_name()));
        cx.spawn(async move |this, cx| {
            let _doing = doing;
            let path = match pick.await {
                Ok(Ok(Some(p))) => p,
                Ok(Err(e)) => {
                    let e = format!("開不了存檔視窗：{e}");
                    let _ = this.update(cx, |r, cx| r.book_note(id, e, true, cx));
                    return;
                }
                _ => return, // 按了取消
            };
            let _ = this.update(cx, |r, cx| r.book_note(id, "下載中…".into(), false, cx));
            let (a, p) = (api.clone(), path.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.save_book(id, &p) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                match got {
                    Ok(()) => {
                        cx.reveal_path(&path);
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        r.book_note(id, format!("已存成 {name}"), false, cx);
                    }
                    Err(e) => r.book_note(id, e, true, cx),
                }
            });
        })
        .detach();
    }

    /// 存了位置：書架上那本的百分比、讀的時間跟著改，回書架不用重拿整份
    pub(crate) fn note_progress(&mut self, id: i64, p: &Progress) {
        let Shelf::Ready(books) = &mut self.shelf else {
            return;
        };
        let Some(b) = books.iter_mut().find(|b| b.id == id) else {
            return;
        };
        let old = b.progress.take().unwrap_or(ProgressSummary {
            percentage: None,
            updated_at: None,
        });
        b.progress = Some(ProgressSummary {
            percentage: p.percentage.or(old.percentage),
            updated_at: p.updated_at.clone().or(old.updated_at),
        });
    }

    /// 標題列右邊：搜尋框、重新整理
    pub(crate) fn shelf_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let find = Button::new("shelf-anna")
            .ghost()
            .small()
            .icon(Icon::new(Lucide::Download))
            .label("找書")
            .tooltip("找書並匯入書庫")
            .on_click(cx.listener(|r, _, window, cx| r.open_anna(window, cx)))
            .into_any_element();
        let upload = self.upload_button(cx);
        if matches!(&self.shelf, Shelf::Ready(books) if books.is_empty()) {
            return vec![find, upload];
        }
        let q = self.shelf_query(window, cx);
        vec![
            search_box(&q),
            find,
            upload,
            crate::wiki_queue::button(false, cx).into_any_element(),
            Button::new("shelf-refresh")
                .ghost()
                .small()
                .icon(IconName::RefreshCw)
                .tooltip("重新整理")
                .accessibility_label("重新整理")
                .on_click(cx.listener(|r, _, _, cx| r.load_shelf(cx)))
                .into_any_element(),
        ]
    }

    /// 給 Natasha 的 visible：書架（圖書館開著就是圖書館）篩選、排序後的書名；劃線、原始碼、網站那幾頁沒有書單
    pub(crate) fn library_titles(&self, cx: &App) -> Vec<String> {
        if self.api.is_none() {
            return Vec::new();
        }
        // 原始碼、網站：只送後端登記的，這台的資料夾不送（#1196）
        if self.wiki_src.tab.is_some() {
            return self.wiki_src_seen();
        }
        if let Some(m) = &self.mine {
            return self.mine_seen(m, cx);
        }
        if self.catalog.shown {
            return self.catalog_titles();
        }
        let Shelf::Ready(books) = &self.shelf else {
            return Vec::new();
        };
        let st = &self.shelf_ui;
        shelf::pick(books, &self.shelf_words(cx), &st.filter, st.sort)
            .into_iter()
            .take(VISIBLE_MAX)
            .map(|b| b.title().to_owned())
            .collect()
    }

    /// 搜尋框裡的字
    fn shelf_words(&self, cx: &App) -> SharedString {
        (self.shelf_ui.query.as_ref())
            .map(|q| q.read(cx).value())
            .unwrap_or_default()
    }

    pub(crate) fn shelf_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let books = match &self.shelf {
            Shelf::NoLogin(note) => return self.sign_in_view(note.clone(), t, cx),
            Shelf::Loading => {
                let body = div()
                    .children(
                        self.late("shelf", t, cx, Self::load_shelf)
                            .map(|d| d.px(px(INSET))),
                    )
                    .child(self.skeleton(t));
                return self.shelf_frame("shelf", body.into_any_element(), t);
            }
            Shelf::Failed(e) => {
                return ui::empty(Lucide::CloudOff, "拿不到書架", Some(e.clone().into()), t)
                    .child(retry("shelf-retry", "再試一次", cx))
                    .into_any_element()
            }
            Shelf::Ready(b) if b.is_empty() => {
                return ui::empty(
                    Lucide::BookOpenText,
                    "書架是空的",
                    Some("按上面的「找書」或「上傳」，也可以到「圖書館」挑一本加進來".into()),
                    t,
                )
                .child(retry("shelf-retry", "重新整理", cx))
                .into_any_element()
            }
            Shelf::Ready(b) => b,
        };
        let st = &self.shelf_ui;
        let query = self.shelf_words(cx);
        let picked = shelf::pick(books, &query, &st.filter, st.sort);
        let filtering = !query.trim().is_empty() || !st.filter.is_empty();
        let n = picked.len();
        if n == 0 {
            let none = ui::empty(Lucide::ListFilter, "沒有符合的書", None, t).child(
                Button::new("shelf-clear")
                    .secondary()
                    .small()
                    .label("清除篩選")
                    .on_click(cx.listener(|r, _, window, cx| {
                        r.shelf_ui.filter = Filter::default();
                        if let Some(q) = r.shelf_ui.query.clone() {
                            q.update(cx, |q, cx| q.set_value("", window, cx));
                        }
                        cx.notify();
                    })),
            );
            let body = div().child(self.shelf_top(0, filtering, t, cx)).child(none);
            return self.shelf_frame("shelf", body.into_any_element(), t);
        }
        let cols = columns(st.width.get());
        let w = book_w(st.width.get(), cols);
        let items = 1 + n.div_ceil(cols);
        // 多量 1200 點：清單只捲得到量過的地方，太少的話快速捲會一頓一頓
        let rows = st
            .rows
            .get_or_init(|| ListState::new(items, ListAlignment::Top, gpui_kit::px(1200.)));
        if rows.item_count() != items {
            let top = rows.logical_scroll_top();
            rows.reset(items);
            // 篩選、搜尋時從第一本看起；其他（視窗寬窄、書單更新）留在原本那排
            if !filtering {
                rows.scroll_to(top);
            }
        }
        let picked: Vec<Book> = picked.into_iter().cloned().collect();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(crate::media::width_probe(st.width.clone()))
            .child(
                list(
                    rows.clone(),
                    cx.processor(move |r, i: usize, window, cx| {
                        let t = crate::theme::tokens(window);
                        match i.checked_sub(1).and_then(|i| picked.chunks(cols).nth(i)) {
                            // 外面包一層，寬度才會是書架的寬；不然篩選鈕不換行、右邊切掉
                            None => div()
                                .child(r.shelf_top(n, filtering, t, cx))
                                .into_any_element(),
                            Some(row) => div()
                                .pb(px(32.))
                                .child(r.shelf_row(row, w, t, cx))
                                .into_any_element(),
                        }
                    }),
                )
                .flex_1(),
            )
            .into_any_element()
    }

    /// 書上面那幾塊：舊內容的說明、篩選、繼續閱讀、標題和排序。`n` 是篩完幾本
    fn shelf_top(
        &self,
        n: usize,
        filtering: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let books = match &self.shelf {
            Shelf::Ready(b) => &b[..],
            _ => &[],
        };
        let st = &self.shelf_ui;
        let resume = if filtering {
            Vec::new()
        } else {
            // 窄的時候放兩本，書名才不會擠成一小條
            let narrow = st.width.get() > 0. && st.width.get() < 680.;
            shelf::continue_reading(books, if narrow { 2 } else { 3 })
        };

        let root = cx.entity().downgrade();
        let sorts = ui::sort_menu(
            "shelf-sort",
            shelf::SORTS.iter().map(|(_, _, label)| *label).collect(),
            shelf::SORTS
                .iter()
                .position(|(_, s, _)| *s == st.sort)
                .unwrap_or(0),
            move |i, _, cx| {
                let _ = root.update(cx, |r, cx| {
                    r.shelf_ui.sort = shelf::SORTS[i].1;
                    cx.notify();
                });
            },
            t,
        );
        let title = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(ui::heading("書架"))
            .child(
                div()
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(format!("{} 本", n)),
            )
            .child(div().flex_1())
            // 讀到哪：幾百本裡找得到讀到一半的、讀完的；都沒讀過就不放
            .children(self.read_chips(books, t, cx))
            .child(sorts);

        let tools = st
            .domains
            .as_ref()
            .map(|d| self.filter_rows(d, &st.filter, |r| &mut r.shelf_ui.filter, |_, _| {}, t, cx));
        div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .pb(px(16.))
            .children(
                self.old_line("shelf", t, cx, Self::load_shelf)
                    .map(|d| d.px(px(INSET))),
            )
            .children(tools)
            .when(!resume.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .child(ui::heading("繼續閱讀"))
                        .child(
                            div()
                                .px(px(INSET))
                                .flex()
                                .gap(px(GAP))
                                .children(resume.iter().map(|b| self.resume_tile(b, t, cx))),
                        ),
                )
            })
            .child(title)
            .into_any_element()
    }

    /// 「讀到一半 3｜讀完 5｜沒讀過 364」：按一下只看那些，再按一下全部
    fn read_chips(
        &self,
        books: &[Book],
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let now = self.shelf_ui.filter.read;
        let all = shelf::read_counts(books);
        let got = all.into_iter().filter(|x| x.3 > 0 || now == Some(x.1));
        let chips: Vec<_> = got
            .map(|(_, read, label, n)| {
                let on = now == Some(read);
                ui::chip(("shelf-read", read as usize), format!("{label} {n}"), on, t).on_click(
                    cx.listener(move |r, _, _, cx| {
                        r.shelf_ui.filter.read = (!on).then_some(read);
                        cx.notify();
                    }),
                )
            })
            .collect();
        (!chips.is_empty()).then(|| div().flex().flex_none().gap(px(4.)).children(chips))
    }

    /// 篩選列（照網頁 DomainFilter）：分類、選了分類時的子分類、難度、類型。本數照後端算的，
    /// 0 本的不畫（正在選的留著，才取消得掉）；整排都沒有就整排不畫。
    /// 書架和圖書館共用：`target` 指到要改的那份篩選，改完叫 `after`（圖書館要重拿）
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn filter_rows(
        &self,
        d: &Domains,
        f: &Filter,
        target: fn(&mut Root) -> &mut Filter,
        after: fn(&mut Root, &mut Context<Root>),
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chip = |id: (&'static str, usize),
                    label: &str,
                    n: Option<i64>,
                    on: bool,
                    set: Box<dyn Fn(&mut Filter)>| {
            let label = match n {
                Some(n) if n > 0 => format!("{label} {n}"),
                _ => label.to_owned(),
            };
            ui::chip(id, label, on, t).on_click(cx.listener(move |r, _, _, cx| {
                set(target(r));
                after(r, cx);
                cx.notify();
            }))
        };
        let row = |name: &'static str| ui::filters(name, 40., t);
        let wrap = ui::wrap;

        let top: Vec<_> = d
            .domains
            .iter()
            .filter(|x| x.parent_id.is_none())
            .filter(|x| x.book_count > 0 || f.domain == Some(x.id))
            .collect();
        let has_top = !top.is_empty();
        let domains = wrap()
            .child(chip(
                ("dom", 0),
                "全部",
                Some(d.total_count),
                f.domain.is_none(),
                Box::new(|f| {
                    f.domain = None;
                    f.sub = None;
                }),
            ))
            .children(top.into_iter().map(|x| {
                let id = x.id;
                chip(
                    ("dom", id as usize),
                    &x.name,
                    Some(x.book_count),
                    f.domain == Some(id),
                    Box::new(move |f| {
                        f.domain = Some(id);
                        f.sub = None;
                    }),
                )
            }));
        let subs: Vec<_> = f
            .domain
            .map(|p| {
                d.domains
                    .iter()
                    .filter(|x| x.parent_id == Some(p))
                    .filter(|x| x.book_count > 0 || f.sub == Some(x.id))
                    .collect()
            })
            .unwrap_or_default();
        let keyed = |name: &'static str,
                     key: &'static str,
                     list: &[(&str, &str)],
                     counts: &std::collections::HashMap<String, i64>,
                     cur: Option<&String>,
                     set: fn(&mut Filter, Option<String>)| {
            let list: Vec<_> = list
                .iter()
                .enumerate()
                .map(|(i, (k, label))| {
                    let k = (*k).to_owned();
                    (i, counts.get(&k).copied().unwrap_or(0), k, *label)
                })
                .filter(|(_, n, k, _)| *n > 0 || cur == Some(k))
                .collect();
            (!list.is_empty()).then(|| {
                let name = ui::filters(name, 40., t).max_w_full();
                name.child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .child(chip(
                            (key, 0),
                            "全部",
                            None,
                            cur.is_none(),
                            Box::new(move |f| set(f, None)),
                        ))
                        .children(list.into_iter().map(|(i, n, k, label)| {
                            chip(
                                (key, i + 1),
                                label,
                                Some(n),
                                cur == Some(&k),
                                Box::new(move |f| set(f, Some(k.clone()))),
                            )
                        })),
                )
            })
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .when(has_top, |c| c.child(row("分類").child(domains)))
            .when(!subs.is_empty(), |c| {
                c.child(
                    row("").child(
                        wrap()
                            .child(chip(
                                ("sub", 0),
                                "全部",
                                None,
                                f.sub.is_none(),
                                Box::new(|f| f.sub = None),
                            ))
                            .children(subs.iter().map(|x| {
                                let id = x.id;
                                chip(
                                    ("sub", id as usize),
                                    &x.name,
                                    Some(x.book_count),
                                    f.sub == Some(id),
                                    Box::new(move |f| f.sub = Some(id)),
                                )
                            })),
                    ),
                )
            })
            // 這兩樣選項少，寬的時候放同一行，把位置讓給書
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(24.))
                    .gap_y(px(4.))
                    .children(keyed(
                        "難度",
                        "lvl",
                        &d.levels(),
                        &d.level_counts,
                        f.level.as_ref(),
                        |f, v| f.level = v,
                    ))
                    .children(keyed(
                        "類型",
                        "nat",
                        &d.natures(),
                        &d.nature_counts,
                        f.nature.as_ref(),
                        |f, v| f.nature = v,
                    )),
            )
            .into_any_element()
    }

    /// 捲動的外框；裡面放一個量寬度的 canvas（id 分開，書架和圖書館各記各的捲動位置）
    pub(crate) fn shelf_frame(
        &self,
        id: &'static str,
        inner: AnyElement,
        _t: &Tokens,
    ) -> AnyElement {
        let width = self.shelf_ui.width.clone();
        div()
            .id(id)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .pb(px(32.))
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |b, _, window, _| {
                                let w = crate::theme::unpx(b.size.width);
                                if (w - width.get()).abs() > 0.5 {
                                    width.set(w);
                                    window.on_next_frame(|w, _| w.refresh());
                                }
                            },
                        )
                        .w_full()
                        .h(px(0.)),
                    )
                    .child(inner),
            )
            .into_any_element()
    }

    /// 疊在封面上的：左上角 Wiki 徽章或「整理到 Wiki」、右下角下載。`file`：沒有書檔的不能整理、也沒得下載。
    /// 書架和圖書館都用；封面那塊要設 `.group("book")`，按鈕滑過去才出來
    pub(crate) fn book_marks(
        &self,
        b: &Book,
        file: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = b.id;
        let chip = self
            .wiki_chip(
                format!("book-wiki-{id}"),
                shelf::wiki_badge(b),
                shelf::wiki_page(b),
                b.wiki_status.as_deref() == Some("done"),
                shelf::wiki_routed(b),
                t,
                cx,
            )
            .map(|c| div().absolute().top(px(8.)).left(px(8.)).child(c));
        // 還沒排進 Wiki 的書：左上角（排過的那裡是 W 徽章）滑過去出「整理到 Wiki」，送出中一直看得到
        let ingest = (file && shelf::can_ingest(b)).then(|| {
            let busy = self.shelf_ui.ingesting.contains(&id);
            let btn = Button::new(("book-ingest", id as usize))
                .xsmall()
                .secondary()
                .bg(rgb(t.card))
                .icon(Lucide::NotebookPen)
                .label(if busy {
                    "排進去中…"
                } else {
                    "整理到 Wiki"
                })
                .loading(busy)
                .accessibility_label(format!("把 {} 整理到 Wiki", b.title()))
                .on_click(cx.listener(move |r, _, _, cx| {
                    cx.stop_propagation();
                    r.ingest_book(id, cx);
                }));
            div().absolute().top(px(8.)).left(px(8.)).child(if busy {
                btn.into_any_element()
            } else {
                ui::reveal(btn, "book").into_any_element()
            })
        });
        let save = file.then(|| {
            let book = b.clone();
            div()
                .absolute()
                .bottom(px(8.))
                .right(px(8.))
                .child(ui::reveal(
                    Button::new(("book-save", id as usize))
                        .small()
                        .secondary()
                        .bg(rgb(t.card))
                        .icon(Lucide::Download)
                        .tooltip("下載原檔")
                        .accessibility_label(format!("下載 {}", b.title()))
                        .on_click(cx.listener(move |r, _, _, cx| {
                            // 在封面上面，按了不要順便開書
                            cx.stop_propagation();
                            r.save_book(&book, cx)
                        })),
                    "book",
                ))
        });
        [chip, ingest, save]
            .into_iter()
            .flatten()
            .map(IntoElement::into_any_element)
            .collect()
    }

    /// 封面下面：排進 Wiki 的做到哪（前面還有幾件、已寫幾頁）、整理或下載的一句話
    pub(crate) fn book_lines(&self, b: &Book, t: &Tokens) -> Vec<AnyElement> {
        let line = |s: String, bad: bool| {
            div()
                .text_size(tx(12.))
                .text_color(rgb(if bad { t.warn } else { t.muted }))
                .child(s)
        };
        let note = self.shelf_ui.notes.get(&b.id);
        // 最多兩行：沒整理成的原因常常很長，會把整排撐開。滑上去看整句和派給哪一科
        let step = shelf::wiki_step(b).map(|s| {
            let tip = match shelf::wiki_routed(b) {
                Some(r) => format!("{s}\n{r}"),
                None => s.clone(),
            };
            line(s, false)
                .line_clamp(2)
                .id(("book-step", b.id as usize))
                .tooltip(move |w, cx| {
                    let tip = tip.clone();
                    Tooltip::element(move |_, _| div().max_w(px(360.)).child(tip.clone()))
                        .build(w, cx)
                })
                .into_any_element()
        });
        step.into_iter()
            .chain(note.map(|(s, bad)| line(s.clone(), *bad).into_any_element()))
            .collect()
    }

    /// 一排書：封面站在層板上，書名和進度在層板下面
    fn shelf_row(&self, row: &[Book], w: f32, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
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
                        let book = b.clone();
                        div()
                            .id(("book", b.id as usize))
                            .group("book")
                            .relative()
                            .cursor_pointer()
                            .rounded(px(BOOK_R))
                            .shadow_md()
                            .hover(|s| s.shadow_lg().mb(px(4.)))
                            .on_click(cx.listener(move |r, _, _, cx| r.open_book(&book, cx)))
                            .child(self.cover(
                                b.id,
                                b.title(),
                                b.author.as_deref(),
                                w,
                                cover_h(w),
                                t,
                            ))
                            .children(self.book_marks(b, true, t, cx))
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
                        let book = b.clone();
                        div()
                            .id(("book-meta", b.id as usize))
                            .w(px(w))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .cursor_pointer()
                            .on_click(cx.listener(move |r, _, _, cx| r.open_book(&book, cx)))
                            .child(book_title(b.title()))
                            .child(meta_line(b, t))
                            .children(progress_bar(b, t))
                            .children(self.book_lines(b, t))
                    })),
            )
            .into_any_element()
    }

    /// 「繼續閱讀」的一本：封面、書名、作者、讀到哪
    fn resume_tile(&self, b: &Book, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let book = b.clone();
        let pct = shelf::percent(b).unwrap_or(0.);
        let (w, h) = (96., cover_h(96.));
        div()
            .id(("resume", b.id as usize))
            .group("resume")
            .flex_1()
            .min_w_0()
            .max_w(px(360.))
            .flex()
            .gap(px(16.))
            .cursor_pointer()
            .on_click(cx.listener(move |r, _, _, cx| r.open_book(&book, cx)))
            .child(
                div()
                    .flex_none()
                    .rounded(px(BOOK_R))
                    .shadow_md()
                    .group_hover("resume", |s| s.shadow_lg())
                    .child(self.cover(b.id, b.title(), b.author.as_deref(), w, h, t)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(h))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(tx(15.))
                            .line_height(tx(21.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_clamp(2)
                            .text_ellipsis()
                            .pr(px(8.)) // 「…」會比算的寬一點，不留就被切掉
                            .child(b.title().to_owned()),
                    )
                    .children(b.author.clone().map(|a| {
                        div()
                            .mt(px(4.))
                            .truncate()
                            .text_size(tx(12.))
                            .text_color(rgb(t.muted))
                            .child(a)
                    }))
                    .child(div().flex_1())
                    .child(
                        div()
                            .mb(px(8.))
                            .text_size(tx(12.))
                            .text_color(rgb(t.muted))
                            .child(format!("讀到 {}%", pct.floor())),
                    )
                    .child(div().mb(px(4.)).child(bar(pct, t))),
            )
            .into_any_element()
    }

    /// 封面：有圖用圖；沒有就做一本布面書：照 id 挑一塊布，書名、短線、作者
    pub(crate) fn cover(
        &self,
        id: i64,
        title: &str,
        author: Option<&str>,
        w: f32,
        h: f32,
        t: &Tokens,
    ) -> AnyElement {
        let face = match self.covers.get(&id) {
            Some(pic) => img(pic.clone())
                .size_full()
                .rounded(px(BOOK_R))
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => {
                let (bg, ink) = cloth(id);
                let (bg, ink) = if t.dark {
                    (look::mix(bg, 0, 0.22), ink)
                } else {
                    (bg, ink)
                };
                let d = title_font(div())
                    .size_full()
                    .rounded(px(BOOK_R))
                    .bg(rgb(bg))
                    .text_color(rgb(ink))
                    .font_weight(FontWeight::SEMIBOLD);
                if w < 60. {
                    // 小到放不下書名，只放第一個字
                    d.flex()
                        .items_center()
                        .justify_center()
                        .text_size(tx(w * 0.42))
                        .child(title.trim().chars().take(1).collect::<String>())
                        .into_any_element()
                } else {
                    let big = w >= 120.;
                    // 書背佔掉左邊一點，字往右讓
                    d.pl(px(w * 0.14))
                        .pr(px(w * 0.1))
                        // 右上、左上角要放分數和 Wiki 小標，書名從它們下面開始
                        .pt(px(if big { 40. } else { w * 0.16 }))
                        .pb(px(w * 0.1))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(tx(if big { 16. } else { 12. }))
                                .line_height(tx(if big { 22. } else { 16. }))
                                .line_clamp(if big { 5 } else { 4 })
                                .text_ellipsis()
                                .child(title.to_owned()),
                        )
                        .child(
                            div()
                                .mt(px(if big { 12. } else { 8. }))
                                .flex_none()
                                .w(px(w * 0.16))
                                .h(px(1.))
                                .bg(ui::tint(ink, 0x99)),
                        )
                        .child(div().flex_1())
                        .children(author.filter(|_| big).map(|a| {
                            div()
                                .truncate()
                                .text_size(tx(11.))
                                .font_weight(FontWeight::NORMAL)
                                .opacity(0.85)
                                .child(a.to_owned())
                        }))
                        .into_any_element()
                }
            }
        };
        div()
            .relative()
            .w(px(w))
            .h(px(h))
            .rounded(px(BOOK_R))
            .overflow_hidden()
            .bg(rgb(t.hover))
            .child(face)
            // 書背：靠左一條暗、旁邊一條亮，像翻折的地方
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px((w * 0.045).max(3.)))
                    .rounded_l(px(BOOK_R))
                    .bg(hsla(0., 0., 0., 0.16)),
            )
            .child(
                div()
                    .absolute()
                    .left(px((w * 0.045).max(3.)))
                    .top_0()
                    .bottom_0()
                    .w(px(1.))
                    .bg(hsla(0., 0., 1., 0.14)),
            )
            .into_any_element()
    }

    /// 載入中：一排灰色的書
    pub(crate) fn skeleton(&self, t: &Tokens) -> AnyElement {
        let n = columns(self.shelf_ui.width.get());
        let w = book_w(self.shelf_ui.width.get(), n);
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
                    .children((0..n).map(|_| {
                        ui::bone()
                            .w(px(w))
                            .h(px(cover_h(w)))
                            .flex_none()
                            .rounded(px(BOOK_R))
                    })),
            )
            .child(board(t))
            .child(
                div()
                    .px(px(INSET))
                    .pt(px(14.))
                    .flex()
                    .gap(px(GAP))
                    .children((0..n).map(|_| {
                        div()
                            .w(px(w))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .children([0.8, 0.45].map(|k| ui::bone().h(px(12.)).w(relative(k))))
                    })),
            )
            .into_any_element()
    }
}

/// 木頭層板
pub(crate) fn board(t: &Tokens) -> impl IntoElement {
    let (top, bottom) = if t.dark {
        (0x6b4f35, 0x4a3523)
    } else {
        (0xdcc09b, 0xc19a6d)
    };
    div()
        .h(px(10.))
        .rounded(px(3.))
        .shadow_md()
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(top), 0.),
            linear_color_stop(rgb(bottom), 1.),
        ))
}

/// 層板下面的書名：固定佔兩行，同一排的分類、進度才會在同一個高度
pub(crate) fn book_title(title: &str) -> gpui_kit::Div {
    div()
        .h(tx(38.))
        .text_size(tx(13.5))
        .line_height(tx(19.))
        .font_weight(FontWeight::MEDIUM)
        .line_clamp(2)
        .text_ellipsis()
        .pr(px(6.)) // 「…」會比算的寬一點，不留就被切掉
        .child(title.to_owned())
}

/// 書名下面那行：分類（或作者），右邊讀到幾 %／讀完；沒讀過的不寫（幾百本裡大多是）
fn meta_line(b: &Book, t: &Tokens) -> impl IntoElement {
    let state = match shelf::percent(b) {
        _ if shelf::finished(b) => Some("讀完".to_owned()),
        Some(p) if p > 0. => Some(format!("{}%", p.floor())),
        _ => None,
    };
    let sub = b
        .domains
        .first()
        .map(|d| d.name.clone())
        .or_else(|| b.category.clone())
        .or_else(|| b.author.clone())
        .unwrap_or_default();
    div()
        .flex()
        .gap(px(8.))
        .text_size(tx(12.))
        .text_color(rgb(t.muted))
        .child(div().flex_1().min_w_0().truncate().child(sub))
        .children(state)
}

/// 讀了沒讀完才畫進度條
fn progress_bar(b: &Book, t: &Tokens) -> Option<AnyElement> {
    let p = shelf::percent(b).filter(|p| *p > 0.)?;
    (!shelf::finished(b)).then(|| bar(p, t).into_any_element())
}

pub(crate) fn bar(pct: f64, t: &Tokens) -> impl IntoElement {
    div()
        .h(px(3.))
        .w_full()
        .rounded(px(2.))
        .bg(rgb(t.line))
        .child(
            div()
                .h_full()
                .rounded(px(2.))
                .w(relative(pct as f32 / 100.))
                .bg(rgb(t.accent)),
        )
}

fn retry(id: &'static str, label: &'static str, cx: &mut Context<Root>) -> impl IntoElement {
    Button::new(id)
        .secondary()
        .small()
        .label(label)
        .on_click(cx.listener(|r, _, _, cx| r.load_shelf(cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fit_width() {
        // 量到寬之前先當 6 本
        assert_eq!(columns(0.), 6);
        // 太窄也至少一本
        assert_eq!(columns(100.), 1);
        // 2*16 + 4*140 + 3*28 = 676 剛好 4 本，少一點就 3 本
        assert_eq!(columns(676.), 4);
        assert_eq!(columns(675.), 3);
    }

    #[test]
    fn books_fill_the_row() {
        // 676 剛好 4 本：間隔就是 GAP
        assert_eq!(book_w(676., 4), CARD_W);
        // 多出來的寬四本平分
        assert_eq!(book_w(736., 4), CARD_W + 15.);
        // 很寬也不超過 180
        assert_eq!(book_w(2000., 4), 180.);
        assert_eq!(book_w(0., 6), CARD_W);
        assert_eq!(book_w(100., 1), CARD_W);
    }

    #[test]
    fn cloth_is_stable_and_spread() {
        for id in [-5, 0, i64::MAX, i64::MIN] {
            assert_eq!(cloth(id), cloth(id));
        }
        // 連號的書不會整排同一塊布
        let used: std::collections::HashSet<_> = (1..=12).map(|i| cloth(i).0).collect();
        assert!(used.len() >= 6, "只用到 {} 種", used.len());
    }
}
