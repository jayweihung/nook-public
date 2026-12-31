//! 談好的草稿那張卡（#1303）：放在對話最下面，他按「要做」才開任務。該寫什麼、能不能按在 nook_core::handoff。

use std::time::Instant;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::{div, prelude::*, rgb, AnyElement, Context};
use nook_core::api::ApiError;
use nook_core::handoff::{Card, Draft, Row, To, View, DO, NO};

use super::{seen_view, Natasha};
use crate::theme::{px, tx, Tokens};
use crate::{ui, Root};

impl Natasha {
    /// 現在這一串的那張
    pub(super) fn card(&self) -> Option<&Card> {
        self.cards.get(&self.lines.topic().map(str::to_owned))
    }

    fn card_mut(&mut self) -> &mut Card {
        let topic = self.lines.topic().map(str::to_owned);
        self.cards.entry(topic).or_default()
    }

    pub(super) fn card_turn(&self, topic: &Option<String>) -> u64 {
        self.cards.get(topic).map_or(0, Card::turn)
    }

    /// 拿對話時一起回來的草稿；回 true：做到哪變了
    pub(super) fn card_take(
        &mut self,
        topic: &Option<String>,
        d: Option<Draft>,
        turn: u64,
    ) -> bool {
        if d.is_none() && !self.cards.contains_key(topic) {
            return false;
        }
        (self.cards.entry(topic.clone()).or_default()).take(d, turn)
    }
}

impl Root {
    /// 按了等開、開了等結果：隔一陣子再拿一次對話，結果那一行也在裡面。她在回的時候不拿，回完本來就會拿
    pub(super) fn card_poll(&mut self, cx: &mut Context<Self>) {
        let n = &self.natasha;
        let Some(every) = n.card().and_then(Card::again).filter(|_| !n.busy()) else {
            return;
        };
        if n.card_asked.is_some_and(|at| at.elapsed() < every) {
            return;
        }
        let Some(api) = self.natasha_api() else {
            return;
        };
        let topic = n.lines.topic().map(str::to_owned);
        let turn = n.card_turn(&topic);
        self.natasha.card_asked = Some(Instant::now());
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), topic.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.chat_again(t.as_deref()) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 拿不到就等下一次：這不是他按的，不寫錯誤
                if let (Ok(c), true) = (got, r.same_api(&api)) {
                    if r.natasha.card_take(&topic, c.draft, turn) && !r.natasha.busy() {
                        r.natasha_lines(topic.as_deref(), c.chat);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 他按了「要做」或「先不要」。只有卡上那兩顆鈕叫這支
    fn card_press(&mut self, make: bool, seen: &str, cx: &mut Context<Self>) {
        let Some(api) = self.natasha_api() else {
            return;
        };
        let topic = self.natasha.lines.topic().map(str::to_owned);
        let Some(press) = self.natasha.card_mut().press(make, seen) else {
            return cx.notify();
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.press_draft(&press) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                if matches!(got, Err(ApiError::Unauthorized)) {
                    return r.expired();
                }
                let card = r.natasha.cards.entry(topic).or_default();
                card.pressed(got.map_err(|e| e.to_string()));
                r.natasha.card_asked = Some(Instant::now());
                cx.notify();
            });
        })
        .detach();
    }

    /// 測試的一步 `do:card:<哪顆>`：跟按那顆鈕同一支
    #[cfg(debug_assertions)]
    pub(super) fn card_do(&mut self, what: &str, cx: &mut Context<Self>) {
        let seen = self.natasha.card().and_then(Card::view).map(|v| v.seen);
        let seen = seen.unwrap_or_default();
        match what {
            "make" => self.card_press(true, &seen, cx),
            "no" => self.card_press(false, &seen, cx),
            "read" => self.natasha.card_mut().read(true),
            "back" => self.natasha.card_mut().read(false),
            "more" => self.natasha.card_mut().show_all(),
            "to" => self.natasha.card_mut().choose(),
            to if to.contains('/') => self.natasha.card_mut().give(to),
            id => self.natasha.card_mut().flip(id),
        }
        cx.notify();
    }

    pub(super) fn draft_view(&self, v: View, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let muted = |s: String| div().text_size(tx(12.)).text_color(rgb(t.muted)).child(s);
        let box_ = ui::card(t).w_full().max_w(px(560.)).px(px(14.)).py(px(12.));
        if let Some(line) = v.folded {
            return box_
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    Icon::new(IconName::Check)
                        .size(px(14.))
                        .text_color(rgb(t.accent)),
                )
                .child(div().min_w_0().text_size(tx(13.)).child(line))
                .into_any_element();
        }
        let (seen, same) = (v.seen.clone(), v.seen);
        let fields = v.fields.into_iter().map(|(k, text)| {
            (div().flex().items_start().gap(px(10.)))
                .child(muted(k.into()).w(px(56.)).flex_none().pt(px(1.)))
                .child(lines(&text).flex_1().min_w_0().text_size(tx(13.)))
        });
        let (pictures, rows): (Vec<_>, Vec<_>) =
            v.rows.into_iter().partition(|r| r.image.is_some());
        let some = !pictures.is_empty() || !rows.is_empty() || v.more.is_some();
        let rows = rows.into_iter().map(|r| self.card_row(r, t, cx));
        let rows: Vec<_> = rows.collect();
        let pictures: Vec<_> = (pictures.into_iter())
            .map(|r| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .opacity(if r.on { 1. } else { 0.6 })
                    .child(seen_view(
                        r.image.and_then(|id| self.natasha.pictures.get(&id)),
                        t,
                    ))
                    .child(muted(format!("{}：{}", r.title, r.note)))
                    .child(div().flex().child(self.card_flip(&r, cx)))
            })
            .collect();
        box_.flex()
            .flex_col()
            .gap(px(8.))
            .child(div().text_size(tx(15.)).child(v.title))
            .children(fields)
            .child(self.card_to(v.to, t, cx))
            .when(some, |d| d.child(muted("附上什麼".into()).pt(px(4.))))
            .children(rows)
            .when(!pictures.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(px(12.)).children(pictures))
            })
            .children(v.more.map(|more| {
                div().flex().child(
                    Button::new("card-more")
                        .xsmall()
                        .ghost()
                        .label(more)
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.natasha.card_mut().show_all();
                            cx.notify();
                        })),
                )
            }))
            .children(v.kept.map(|s| muted(s.into())))
            .children(v.why.map(|s| ui::alert(s, t)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .pt(px(4.))
                    .children(v.beside.map(muted))
                    .child(
                        Button::new("card-no").ghost().label(NO).on_click(
                            cx.listener(move |r, _, _, cx| r.card_press(false, &same, cx)),
                        ),
                    )
                    .child(
                        Button::new("card-do")
                            .primary()
                            .label(DO)
                            .disabled(!v.can)
                            .on_click(
                                cx.listener(move |r, _, _, cx| r.card_press(true, &seen, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// 派給誰、為什麼是它；要換才按「換人」，名單列在下面，按一格就換
    fn card_to(&self, to: To, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let muted = |s: String| div().text_size(tx(12.)).text_color(rgb(t.muted)).child(s);
        let hover = rgb(t.hover);
        let list = to.list.into_iter().map(|c| {
            let at = c.at.clone();
            (div().id(gpui_kit::SharedString::from(format!("card-to-{}", c.at))))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(div().text_size(tx(13.)).child(c.name))
                .when(!c.what.is_empty(), |d| d.child(muted(c.what)))
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.natasha.card_mut().give(&at);
                    cx.notify();
                }))
        });
        let list: Vec<_> = list.collect();
        (div().flex().items_start().gap(px(10.)))
            .child(muted("派給".into()).w(px(56.)).flex_none().pt(px(1.)))
            .child(
                (div().flex_1().min_w_0().flex().flex_col().gap(px(2.)))
                    .child(div().text_size(tx(13.)).child(to.name))
                    .children(to.why.map(muted))
                    .children(list),
            )
            .children(to.act.map(|s| {
                (Button::new("card-to").xsmall().ghost().label(s)).on_click(cx.listener(
                    |r, _, _, cx| {
                        r.natasha.card_mut().choose();
                        cx.notify();
                    },
                ))
            }))
            .into_any_element()
    }

    /// 附上的一列；她整理的那份按名字看全文
    fn card_row(&self, r: Row, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let doc = r.kind == "doc";
        let icon = match r.kind.as_str() {
            "doc" => Lucide::NotebookPen,
            "book" => Lucide::BookOpenText,
            "media" => Lucide::Play,
            "chip" => Lucide::Cpu,
            "lesson" => Lucide::GraduationCap,
            _ => Lucide::BookOpen,
        };
        let flip = self.card_flip(&r, cx);
        div()
            .min_h(px(52.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .id(gpui_kit::SharedString::from(format!("card-name-{}", r.id)))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .opacity(if r.on { 1. } else { 0.5 })
                    .child(
                        Icon::new(icon)
                            .size(px(16.))
                            .flex_none()
                            .text_color(rgb(t.muted)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .child(div().text_size(tx(13.)).child(r.title))
                            .child(
                                div()
                                    .text_size(tx(12.))
                                    .text_color(rgb(if doc { t.accent } else { t.muted }))
                                    .child(r.note),
                            ),
                    )
                    .when(doc, |d| {
                        d.cursor_pointer().on_click(cx.listener(|r, _, _, cx| {
                            r.natasha.card_mut().read(true);
                            cx.notify();
                        }))
                    }),
            )
            .child(flip)
            .into_any_element()
    }

    fn card_flip(&self, r: &Row, cx: &mut Context<Self>) -> Button {
        let id = r.id.clone();
        Button::new(gpui_kit::SharedString::from(format!("card-flip-{id}")))
            .xsmall()
            .ghost()
            .label(r.act)
            .on_click(cx.listener(move |r, _, _, cx| {
                r.natasha.card_mut().flip(&id);
                cx.notify();
            }))
    }

    /// 她整理的那份的原文，蓋掉對話那塊。不排版：排版後看不見的字，接的格一樣讀得到
    pub(super) fn card_reading(
        &self,
        (title, size, text): &(String, String, String),
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(8.))
                    .child(
                        Button::new("card-back")
                            .small()
                            .ghost()
                            .icon(IconName::ArrowLeft)
                            .label("回草稿")
                            .on_click(cx.listener(|r, _, _, cx| {
                                r.natasha.card_mut().read(false);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .child(div().text_size(tx(14.)).child(title.clone()))
                            .child(
                                div()
                                    .text_size(tx(12.))
                                    .text_color(rgb(t.muted))
                                    .child(size.clone()),
                            ),
                    ),
            )
            .child(
                div()
                    .id("card-text")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(16.))
                    .pb(px(16.))
                    .child(lines(text).max_w(px(820.)).text_size(tx(14.))),
            )
            .into_any_element()
    }
}

/// 一行一行照原文放，空行也留著
fn lines(s: &str) -> gpui_kit::Div {
    let line = |l: &str| div().min_h(px(20.)).child(l.to_owned());
    div().flex().flex_col().children(s.lines().map(line))
}
