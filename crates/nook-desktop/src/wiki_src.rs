//! 「館藏」的「原始碼」「網站」分頁（#765、#769，字和規則在 nook_core::wiki_sources）：站長登記 GitHub repo、網站，
//! 後端每小時比對、有改就交給編纂整理成 Wiki 頁。每列是一個來源：還沒整理／整理中／整理完的標記（#825）、「看 Wiki」、
//! 整理出的頁（點了開那頁）、停用、移除； 還沒登記的建議按一下登記，或貼網址登記。看不到清單（不是站長的帳號、金鑰不收）就寫一句。

use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::{
    div, prelude::*, relative, rgb, AnyElement, Context, Entity, SharedString, Subscription, Window,
};
use nook_core::wiki_sources::{self as ws, Act, NewSource, WikiSource};
use nook_local::sources::Kind;

use crate::settings::{card, row};
use crate::theme::{px, tx, Tokens};
use crate::{late, ui, Root, Section};

/// 一列最多直接列幾頁，其他寫「還有 N 頁」
const PAGES_SHOWN: usize = 6;

#[derive(Default)]
pub(crate) struct WikiSrc {
    /// 開著的分頁：Some("repo"|"site"|"doc")；doc 只有這台電腦的資料夾（local_wiki.rs）；None 是在別的分頁
    pub(crate) tab: Option<&'static str>,
    /// None：還沒讀到；Some(None)：看不到（不是站長的帳號）
    list: Option<Option<ws::Listing>>,
    note: Option<SharedString>,
    /// 送出中：鈕先關著，不重送
    busy: bool,
    /// 按了「移除」，等再按一次
    removing: Option<i64>,
    /// 展開全部頁的那筆
    open: Option<i64>,
    /// 展開涵蓋表的那筆（#827）
    cover: Option<i64>,
    /// 已經排了下一次自動重讀（有來源在等或在整理時）
    armed: bool,
    input: Option<(Entity<InputState>, Subscription)>,
}

impl Root {
    /// 切到「原始碼」「網站」「文件」分頁；每次切過來重讀一次（狀態每小時會變）
    pub(crate) fn show_wiki_src(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        self.mine = None;
        self.catalog.shown = false;
        if self.wiki_src.tab != Some(kind) {
            self.wiki_src.note = None;
            self.wiki_src.removing = None;
        }
        self.wiki_src.tab = Some(kind);
        if kind != "doc" {
            self.wiki_src_load(cx);
        }
        cx.notify();
    }

    /// 讀清單
    pub(crate) fn wiki_src_load(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("wiki-src", cx);
        if self.wiki_src.list.is_none() {
            self.wiki_src.note = None;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.wiki_sources() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("wiki-src", n) {
                    return;
                }
                match got {
                    Ok(v) => r.wiki_src.list = Some(v),
                    Err(e) => r.wiki_src.note = Some(format!("讀不到來源：{e}").into()),
                }
                r.wiki_src_poll(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 開著的分頁有來源在等或在整理：隔一下重讀，標記自己會變（#825）；離開那頁就不再排
    fn wiki_src_poll(&mut self, cx: &mut Context<Self>) {
        let Some(secs) = self.wiki_src_secs().filter(|_| !self.wiki_src.armed) else {
            return;
        };
        self.wiki_src.armed = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(secs))
                .await;
            let _ = this.update(cx, |r, cx| {
                r.wiki_src.armed = false;
                if r.wiki_src_secs().is_some() {
                    r.wiki_src_load(cx);
                }
            });
        })
        .detach();
    }

    fn wiki_src_secs(&self) -> Option<u64> {
        let s = &self.wiki_src;
        let (Some(kind), Some(Some(l))) = (s.tab, &s.list) else {
            return None;
        };
        l.poll_secs(kind)
            .filter(|_| self.section == Section::Library)
    }

    /// 登出、換帳號：整組收掉
    pub(crate) fn wiki_src_reset(&mut self) {
        self.wiki_src = WikiSrc::default();
    }

    /// 畫之前：開著這兩個分頁才建貼網址那格（要 window）；提示跟著分頁換
    pub(crate) fn wiki_src_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self
            .wiki_src
            .tab
            .filter(|k| self.section == Section::Library && *k != "doc")
        else {
            return;
        };
        if let Some((q, _)) = &self.wiki_src.input {
            q.update(cx, |st, cx| {
                st.set_placeholder(ws::input_hint(kind), window, cx)
            });
            return;
        }
        let q = cx.new(|cx| InputState::new(window, cx).placeholder(ws::input_hint(kind)));
        let sub = cx.subscribe_in(&q, window, |r, _, ev: &InputEvent, w, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                r.wiki_src_submit(w, cx);
            }
        });
        self.wiki_src.input = Some((q, sub));
    }

    /// 貼的網址：看得懂、是這個分頁那種，就清掉那格、送出；不然寫原因
    fn wiki_src_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(q), Some(kind)) = (
            self.wiki_src.input.as_ref().map(|(q, _)| q.clone()),
            self.wiki_src.tab,
        ) else {
            return;
        };
        match ws::parse_for(q.read(cx).value().as_ref(), kind) {
            Ok(s) => {
                q.update(cx, |st, cx| st.set_value("", window, cx));
                self.wiki_src_add(s, cx);
            }
            Err(why) => {
                self.wiki_src.note = Some(why.into());
                cx.notify();
            }
        }
    }

    fn wiki_src_add(&mut self, s: NewSource, cx: &mut Context<Self>) {
        self.wiki_src_send(Act::Add(s), cx);
    }

    /// 送一個寫入（登記、停用、移除），回來寫結果、重讀清單
    fn wiki_src_send(&mut self, act: Act, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        self.wiki_src.busy = true;
        self.wiki_src.removing = None;
        self.wiki_src.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let note = cx
                .background_executor()
                .spawn(async move { a.wiki_source_do(&act) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                r.wiki_src.busy = false;
                r.wiki_src.note = Some(note.into());
                r.wiki_src_load(cx);
            });
        })
        .detach();
    }

    /// 「還沒整理」「整理中 3/8」「整理完 · 2 頁」那個標記
    pub(crate) fn wiki_src_badge(b: &ws::Badge, t: &Tokens) -> gpui_kit::Div {
        let c = Self::look_color(b.look, t);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(1.))
            .rounded(px(6.))
            .bg(ui::tint(c, 0x1c))
            .text_size(tx(12.))
            .text_color(rgb(c))
            .child(b.text.clone())
            .children(b.frac.map(|f| {
                div()
                    .w(px(56.))
                    .h(px(4.))
                    .rounded(px(2.))
                    .bg(ui::tint(c, 0x33))
                    .child(div().h_full().w(relative(f)).rounded(px(2.)).bg(rgb(c)))
            }))
    }

    /// 標記的顏色
    fn look_color(look: ws::Look, t: &Tokens) -> u32 {
        match look {
            ws::Look::Off | ws::Look::Waiting => t.muted,
            ws::Look::Trouble => t.warn,
            ws::Look::Running => t.accent,
            ws::Look::Done => t.ok,
        }
    }

    /// 涵蓋表（#827）：一列一個單元，寫好的點了開那頁，略過的寫原因
    fn wiki_src_cover(
        i: usize,
        s: &WikiSource,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let rows = s.units().iter().enumerate().map(|(k, u)| {
            let (mark, look) = u.mark();
            let slug = u.open().map(str::to_owned);
            div()
                .id(format!("wsrc-unit-{i}-{k}"))
                .flex()
                .items_start()
                .gap(px(10.))
                .text_size(tx(12.))
                .child(
                    div()
                        .w(px(48.))
                        .flex_none()
                        .text_color(rgb(Self::look_color(look, t)))
                        .child(mark),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_color(rgb(if slug.is_some() { t.accent } else { t.fg }))
                                .child(u.title.clone()),
                        )
                        .children(u.note().map(|w| div().text_color(rgb(t.muted)).child(w))),
                )
                .when_some(slug, |d, slug| {
                    d.cursor_pointer().on_click(cx.listener(move |r, _, _, cx| {
                        r.open_wiki(slug.clone(), true, cx);
                        r.go(Section::Wiki, cx);
                    }))
                })
        });
        div().flex().flex_col().gap(px(4.)).children(rows)
    }

    /// 一個來源：大字和整理到哪的標記、狀態、錯誤原因、整理出的頁（點了開），右邊看 Wiki、停用和移除
    fn wiki_src_row(
        &self,
        i: usize,
        s: &WikiSource,
        title: String,
        routed: Option<String>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let (id, on, busy) = (s.id, s.enabled, self.wiki_src.busy);
        let confirming = self.wiki_src.removing == Some(id);
        let small = |d: gpui_kit::Div| d.text_size(tx(12.));
        let buttons = div().flex().flex_none().gap(px(8.));
        let buttons = if confirming {
            buttons
                .child(
                    Button::new(("wsrc-keep", i))
                        .ghost()
                        .small()
                        .label(ws::KEEP_LABEL)
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.wiki_src.removing = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new(("wsrc-del-yes", i))
                        .danger()
                        .small()
                        .label(ws::CONFIRM_DELETE)
                        .disabled(busy)
                        .on_click(
                            cx.listener(move |r, _, _, cx| r.wiki_src_send(Act::Delete(id), cx)),
                        ),
                )
        } else {
            buttons
                .children(s.front().map(|slug| {
                    let slug = slug.to_owned();
                    Button::new(("wsrc-wiki", i))
                        .primary()
                        .small()
                        .label(ws::OPEN_LABEL)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.open_wiki(slug.clone(), true, cx);
                            r.go(Section::Wiki, cx);
                        }))
                }))
                .child(
                    Button::new(("wsrc-on", i))
                        .ghost()
                        .small()
                        .label(s.toggle_label())
                        .disabled(busy)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.wiki_src_send(Act::Enable(id, !on), cx)
                        })),
                )
                .child(
                    Button::new(("wsrc-del", i))
                        .danger()
                        .small()
                        .label(ws::DELETE_LABEL)
                        .tooltip(ws::DELETE_HELP)
                        .disabled(busy)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.wiki_src.removing = Some(id);
                            cx.notify();
                        })),
                )
        };
        // 整理出的頁：點了開那頁；多的收起來
        let all = self.wiki_src.open == Some(id);
        let shown = if all {
            s.pages.len()
        } else {
            s.pages.len().min(PAGES_SHOWN)
        };
        let pages: Vec<_> = s.pages[..shown]
            .iter()
            .enumerate()
            .map(|(k, p)| {
                let slug = p.slug.clone();
                div()
                    .id(format!("wsrc-page-{i}-{k}"))
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(6.))
                    .bg(rgb(t.hover))
                    .text_size(tx(12.))
                    .text_color(rgb(t.accent))
                    .cursor_pointer()
                    .child(p.label().to_owned())
                    .on_click(cx.listener(move |r, _, _, cx| {
                        r.open_wiki(slug.clone(), true, cx);
                        r.go(Section::Wiki, cx);
                    }))
            })
            .collect();
        let more = (s.pages.len() > PAGES_SHOWN).then(|| {
            let label = if all {
                "收起來".to_owned()
            } else {
                format!("還有 {} 頁", s.pages.len() - PAGES_SHOWN)
            };
            Button::new(("wsrc-more", i))
                .ghost()
                .xsmall()
                .label(label)
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.wiki_src.open = if all { None } else { Some(id) };
                    cx.notify();
                }))
        });
        let opened = self.wiki_src.cover == Some(id);
        let cover = s.cover_label().map(|label| {
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(6.))
                .child(
                    Button::new(("wsrc-cover", i))
                        .ghost()
                        .xsmall()
                        .label(label)
                        .icon(if opened {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        })
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.wiki_src.cover = if opened { None } else { Some(id) };
                            cx.notify();
                        })),
                )
                .when(opened, |d| d.child(Self::wiki_src_cover(i, s, t, cx)))
        });
        row(t, i == 0)
            .items_start()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().min_w_0().truncate().child(title))
                            .child(Self::wiki_src_badge(&s.badge(), t)),
                    )
                    .child(small(div()).text_color(rgb(t.muted)).child(s.line()))
                    .children(routed.map(|r| small(div()).text_color(rgb(t.muted)).child(r)))
                    .children(
                        s.problem()
                            .map(|p| small(div()).text_color(rgb(t.warn)).child(p.to_owned())),
                    )
                    .when(!pages.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .children(pages)
                                .children(more),
                        )
                    })
                    .children(cover),
            )
            .child(buttons)
    }

    /// 給 Natasha 看的（#1196）：分頁名和後端登記的來源網址。這台電腦的資料夾（原始碼分頁也混著列）不送
    pub(crate) fn wiki_src_seen(&self) -> Vec<String> {
        let s = &self.wiki_src;
        let Some(kind) = s.tab else { return Vec::new() };
        let name = match kind {
            "repo" => "原始碼",
            "site" => "網站",
            _ => "文件",
        };
        let mut out = vec![name.to_owned()];
        if let Some(Some(l)) = &s.list {
            out.extend(
                (l.sources.iter())
                    .filter(|w| w.kind == kind)
                    .map(|w| format!("{}（{}）", w.url, w.status)),
            );
        }
        out
    }

    /// 「原始碼」「網站」分頁
    pub(crate) fn wiki_src_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.wiki_src;
        let kind = s.tab.unwrap_or("repo");
        let local = match kind {
            "repo" => self.local_sources(Kind::Code, self.api.is_some(), t, cx),
            "doc" => self.local_sources(Kind::Doc, false, t, cx),
            _ => None,
        };
        let frame = |inner: gpui_kit::Div| {
            div()
                .id("wsrc")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(inner.flex().flex_col().gap(px(12.)).pb(px(32.)))
                .into_any_element()
        };
        // 文件只有這台電腦的（上傳到家裡的在書架）；沒登入也看得到這台的
        if kind == "doc" || (kind == "repo" && self.api.is_none()) {
            return frame(div().children(local));
        }
        let list = match &s.list {
            None => {
                let line = match &s.note {
                    Some(n) => div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .text_color(rgb(t.muted))
                        .child(n.clone())
                        .child(late::retry("wiki-src", cx, Self::wiki_src_load)),
                    None => (self.late("wiki-src", t, cx, Self::wiki_src_load))
                        .unwrap_or_else(|| div().text_color(rgb(t.muted)).child("讀取中…")),
                };
                return frame(div().child(line).children(local));
            }
            Some(None) if local.is_some() => {
                return frame(
                    div()
                        .child(div().text_color(rgb(t.muted)).child(ws::HIDDEN))
                        .children(local),
                )
            }
            Some(None) => {
                return ui::empty(Lucide::CloudOff, ws::HIDDEN, None, t).into_any_element()
            }
            Some(Some(l)) => l,
        };
        let mine: Vec<&WikiSource> = list.sources.iter().filter(|x| x.kind == kind).collect();
        let suggest: Vec<NewSource> = list
            .suggested
            .iter()
            .filter(|x| x.kind == kind)
            .cloned()
            .collect();
        let n = mine.len();
        let rows: Vec<_> = mine
            .iter()
            .enumerate()
            .map(|(i, x)| self.wiki_src_row(i, x, list.title(x), list.routed(x), t, cx))
            .collect();
        let suggest_rows: Vec<_> = suggest
            .into_iter()
            .enumerate()
            .map(|(i, x)| {
                let label = x.label();
                row(t, n + i == 0)
                    .child(
                        div()
                            .text_size(tx(12.))
                            .text_color(rgb(t.muted))
                            .child(ws::ADD_HELP),
                    )
                    .child(
                        Button::new(("wsrc-suggest", i))
                            .primary()
                            .small()
                            .label(label)
                            .disabled(s.busy)
                            .on_click(
                                cx.listener(move |r, _, _, cx| r.wiki_src_add(x.clone(), cx)),
                            ),
                    )
            })
            .collect();
        let has_rows = !rows.is_empty() || !suggest_rows.is_empty();
        let paste = s.input.as_ref().map(|(q, _)| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .mx(px(16.))
                .py(px(12.))
                .when(has_rows, |d| d.border_t_1().border_color(rgb(t.line)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(Input::new(q).small()))
                        .child(
                            Button::new("wsrc-add")
                                .small()
                                .label(ws::ADD_LABEL)
                                .disabled(s.busy)
                                .on_click(cx.listener(|r, _, w, cx| r.wiki_src_submit(w, cx))),
                        ),
                )
        });
        frame(
            div()
                .child(
                    div()
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(ws::HELP),
                )
                .when(n == 0, |d| {
                    d.child(div().text_color(rgb(t.muted)).child(ws::empty_line(kind)))
                })
                .child(
                    card(t)
                        .children(rows)
                        .children(suggest_rows)
                        .children(paste),
                )
                .children(
                    s.note
                        .clone()
                        .map(|n| div().text_color(rgb(t.muted)).child(n)),
                )
                .children(local),
        )
    }
}
