//! 影音的「單字庫」頁：今天要複習幾張、我的單字、一張卡的詳情（改意思、聽原句、跳回那集、刪掉），和原本的字表。

use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::{
    div, prelude::*, rgb, uniform_list, AnyElement, ClickEvent, Context, Div, FontWeight, Window,
};
use nook_core::words::say::{self, hits, MORE, TRY};
use nook_core::words::store::View;
use nook_core::words::{Item, Line, Said, Song, NOTE};

use super::{means, senses, small, toggle, Edit};
use crate::media::width_probe;
use crate::theme::{self, px, tx, Tokens};
use crate::{ui, Root};

/// 清單一列多高、詳情放右邊時多寬、這麼寬才放右邊
const ROW_H: f32 = 60.;
const SIDE_W: f32 = 380.;
const WIDE: f32 = 860.;
/// 詳情那張卡的邊
const PAD: f32 = 20.;
/// 捲動區左右多出的，滑過去的底色往外多一點
const BLEED: f32 = 8.;
impl Root {
    /// 切到單字庫：拿清單；上次停在複習就接著
    pub(crate) fn vocab_opened(&mut self, cx: &mut Context<Self>) {
        if self.words.dict {
            self.words_want_dict(cx);
        }
        let v = self.words_view();
        let open = v.session.as_ref().filter(|s| s.open);
        match open.map(|s| s.cards.is_empty()) {
            Some(true) => self.words_deal(cx),
            // 停在一半的也拿：別台刪掉、複習過的要拿掉
            _ => self.words_list(cx),
        }
    }

    /// 單字庫頁要的輸入框（study_prepare 叫）
    pub(crate) fn words_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.words.search.is_some() {
            return;
        }
        let q = cx.new(|cx| InputState::new(window, cx).placeholder("搜尋我的單字"));
        let sub = cx.subscribe(&q, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        self.words.search = Some((q, sub));
    }

    pub(crate) fn words_page(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let v = self.words_view();
        if v.session.as_ref().is_some_and(|s| s.open) {
            return self.review_view(&v, t, cx);
        }
        let on = self.words.dict;
        let mine = match v.items.len() {
            0 => "我的單字".to_owned(),
            n => format!("我的單字 {n}"),
        };
        let bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .child(
                ui::well(t).children([(false, mine), (true, "字表".to_owned())].map(
                    |(d, label)| {
                        ui::tab(("words-seg", usize::from(d)), label, d == on, t).on_click(
                            cx.listener(move |r, _, _, cx| {
                                r.card_drop();
                                r.clip_stop();
                                r.words.dict = d;
                                if d {
                                    r.words_want_dict(cx);
                                }
                                cx.notify();
                            }),
                        )
                    },
                )),
            )
            .when(!on && !v.items.is_empty(), |d| {
                d.children(self.words.search.as_ref().map(|(q, _)| {
                    div().w(px(220.)).child(
                        Input::new(q)
                            .small()
                            .cleanable(true)
                            .prefix(Icon::new(IconName::Search).small()),
                    )
                }))
                .child(div().flex_1())
                // 正在送、在等字典；沒連上的上面那條會說
                .children(
                    (self.words_held().filter(|_| self.words.err.is_none())).map(|h| small(h, t)),
                )
                .child(self.words_reload(cx))
            });
        let body = match on {
            true => self.vocab_view(t, cx),
            false => self.words_mine(&v, t, cx),
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(width_probe(self.words.width.clone()))
            .children(self.words_today(&v, t, cx))
            .children(self.words_note(&v, t, cx))
            .child(bar)
            .child(body)
            .into_any_element()
    }

    fn words_reload(&self, cx: &mut Context<Self>) -> Button {
        Button::new("words-reload")
            .small()
            .ghost()
            .icon(IconName::RefreshCw)
            .tooltip("重新拿我的單字")
            .accessibility_label("重新拿我的單字")
            .loading(self.words.listing)
            .on_click(cx.listener(|r, _, _, cx| r.words_list(cx)))
    }

    /// 還沒送出去的、沒更新成的
    fn words_note(&self, v: &View, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        let Some(say) = say::note(v, self.words.err.as_deref()) else {
            return (v.known && self.words.listing)
                .then(|| self.late("mine", t, cx, Self::words_list))
                .flatten();
        };
        Some(ui::alert(say, t).child(crate::late::retry("mine", cx, Self::words_list)))
    }

    /// 最上面那張：今天幾張、開始複習
    fn words_today(&self, v: &View, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        if v.items.is_empty() && v.left() == 0 {
            return None;
        }
        let (title, hint, go) = say::headline(v);
        let b = match go {
            None => Button::new("words-more")
                .secondary()
                .label(format!("再來 {MORE} 張"))
                .loading(self.words.dealing)
                .on_click(cx.listener(|r, _, _, cx| r.review_more(cx))),
            Some(go) => Button::new("words-start")
                .primary()
                .label(go)
                .on_click(cx.listener(|r, _, _, cx| r.review_open(cx))),
        };
        Some(
            ui::card(t)
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(16.))
                .px(px(20.))
                .py(px(16.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(180.))
                        .child(
                            div()
                                .text_size(tx(18.))
                                .line_height(tx(26.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(small(hint, t).text_size(tx(13.)))
                        .when(self.words.no_more, |d| {
                            d.child(small("沒有可以提前複習的了", t))
                        }),
                )
                .child(b),
        )
    }

    fn words_mine(&self, v: &View, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        if v.items.is_empty() {
            return match (v.known, &self.words.err) {
                (true, _) => self.words_try(t, cx),
                (_, Some(e)) => ui::empty(Lucide::CloudOff, "拿不到我的單字", Some(e.clone()), t)
                    .child(crate::late::retry("mine", cx, Self::words_list)),
                _ => div()
                    .children(self.late("mine", t, cx, Self::words_list))
                    .child(ui::bones(8)),
            }
            .into_any_element();
        }
        let q = self.words_query(cx);
        let n = v.items.iter().filter(|i| hits(i, &q)).count();
        let sel = self.words.sel.and_then(|id| v.item(id));
        let wide = self.words.width.get() >= WIDE;
        if let Some(i) = sel.filter(|_| !wide) {
            return self.words_item(i, false, t, cx);
        }
        let list = if n == 0 {
            ui::empty(Lucide::BookOpenText, "沒有符合的單字", None, t).into_any_element()
        } else {
            uniform_list(
                "my-words",
                n,
                cx.processor(move |r, range: Range<usize>, window, cx| {
                    let t = theme::tokens(window);
                    let (v, q) = (r.words_view(), r.words_query(cx));
                    let sel = r.words.sel.and_then(|id| v.item(id)).map(|i| i.id);
                    (v.items.iter().filter(|i| hits(i, &q)))
                        .skip(range.start)
                        .take(range.len())
                        .map(|i| item_row(i, sel == Some(i.id), t, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.words.scroll)
            .size_full()
            .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .gap(px(24.))
            .child(div().flex_1().min_w_0().h_full().mx(px(-BLEED)).child(list))
            .children(sel.map(|i| {
                (div().w(px(SIDE_W)).flex_none().h_full().flex().flex_col())
                    .child(self.words_item(i, true, t, cx))
            }))
            .into_any_element()
    }

    fn words_query(&self, cx: &Context<Self>) -> String {
        let q = self.words.search.as_ref();
        q.map_or_else(String::new, |(q, _)| {
            q.read(cx).value().trim().to_lowercase()
        })
    }

    /// 還沒有字：一句可以點的例句，和真的要去哪裡存
    fn words_try(&self, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let words = TRY.split(' ').enumerate().map(|(i, w)| {
            let word = w.trim_end_matches('.').to_owned();
            div()
                .id(("words-try", i))
                .px(px(4.))
                .rounded(px(ui::R_IN))
                .cursor_pointer()
                .hover(|d| d.bg(ui::tint(t.accent, 0x2e)))
                .on_click(cx.listener(move |r, e: &ClickEvent, window, cx| {
                    r.card_word(word.clone(), e.position(), window, cx)
                }))
                .child(w.to_owned())
        });
        ui::empty(
            Lucide::BookOpenText,
            "還沒有存過單字",
            Some("聽影音時，點正在播那句的字就能加進來。先點一個試試：".into()),
            t,
        )
        .child(
            div()
                .mt(px(8.))
                .flex()
                .flex_wrap()
                .justify_center()
                .text_size(tx(19.))
                .line_height(tx(32.))
                .children(words),
        )
        .child(
            div().pt(px(16.)).child(
                Button::new("words-go-media")
                    .secondary()
                    .small()
                    .label("去挑一集來聽")
                    .on_click(cx.listener(|r, _, _, cx| r.study_back(cx))),
            ),
        )
    }

    pub(super) fn words_pick(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        self.clip_stop();
        self.words.sel = id;
        self.words.edit = None;
        cx.notify();
    }

    /// 開始改意思
    fn words_edit(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let v = self.words_view();
        let Some(i) = v.item(id) else { return };
        let mine = i.own().to_owned();
        let q = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("自己寫意思")
                .default_value(mine)
        });
        let sub = cx.subscribe(&q, |r, _, ev: &InputEvent, cx| match ev {
            InputEvent::PressEnter { .. } => r.words_edited(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        self.words.edit = Some(Edit {
            id,
            picked: HashSet::new(),
            own: (q, sub),
        });
        cx.notify();
    }

    /// 存改好的意思：自己寫的優先；什麼都沒挑就不動
    fn words_edited(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.words.edit.take() else {
            return;
        };
        let own = e.own.0.read(cx).value().to_string();
        self.words_do(|w, api| w.remean(api, e.id, &e.picked, &own), cx);
    }

    /// 挑意思、自己寫（詳情、複習翻面後共用）；沒在改這張是 None
    pub(super) fn words_edit_view(
        &self,
        i: &Item,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let e = self.words.edit.as_ref()?;
        let v = self.words_view();
        if v.item(e.id).map(|x| x.id) != Some(i.id) {
            return None;
        }
        let list = senses("edit-sense", &i.senses, &e.picked, t, cx, |r, k, _| {
            if let Some(e) = r.words.edit.as_mut() {
                toggle(&mut e.picked, k);
            }
        });
        let ok = !e.picked.is_empty() || e.own.0.read(cx).value().trim() != i.own();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(list.mx(px(-8.)))
                .child(Input::new(&e.own.0).small().cleanable(true))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            Button::new("edit-ok")
                                .small()
                                .when(ok, |b| b.primary())
                                .label("就用這個")
                                .on_click(cx.listener(|r, _, _, cx| r.words_edited(cx))),
                        )
                        .child(
                            Button::new("edit-no")
                                .ghost()
                                .small()
                                .label("取消")
                                .on_click(cx.listener(|r, _, _, cx| {
                                    r.words.edit = None;
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    /// 「改意思」：還沒有意思的寫「還沒有意思，點一下自己寫」
    pub(super) fn words_edit_button(&self, i: &Item, cx: &mut Context<Self>) -> Button {
        let id = i.id;
        Button::new("word-edit")
            .ghost()
            .xsmall()
            .label(if i.zh.is_empty() {
                "寫意思"
            } else {
                "改意思"
            })
            .on_click(cx.listener(move |r, _, window, cx| r.words_edit(id, window, cx)))
    }

    /// 一張卡的全部
    fn words_item(&self, i: &Item, side: bool, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let id = i.id;
        let sound = i.sound();
        let say_err = (self.wiki.say_err.as_ref())
            .filter(|(x, _)| sound.as_ref() == Some(x))
            .map(|(_, e)| small(e.clone(), t));
        let head = div()
            .flex()
            .items_start()
            .gap(px(8.))
            .when(!side, |d| {
                d.child(
                    Button::new("word-back")
                        .ghost()
                        .small()
                        .icon(IconName::ArrowLeft)
                        .tooltip("回清單")
                        .accessibility_label("回清單")
                        .on_click(cx.listener(|r, _, _, cx| r.words_pick(None, cx))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(tx(22.))
                            .line_height(tx(30.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.words_text("word-head", i.word.clone(), None, None, t, cx)),
                    )
                    .when(!i.about().is_empty(), |d| d.child(small(i.about(), t))),
            )
            .children(sound.map(|link| {
                Button::new("word-say")
                    .ghost()
                    .small()
                    .icon(Lucide::Volume2)
                    .tooltip("聽發音")
                    .accessibility_label("聽發音")
                    .on_click(cx.listener(move |r, _, _, cx| r.words_say(link.clone(), cx)))
            }))
            .when(side, |d| {
                d.child(
                    Button::new("word-close")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .tooltip("收起來")
                        .accessibility_label("收起來")
                        .on_click(cx.listener(|r, _, _, cx| r.words_pick(None, cx))),
                )
            });
        let mean = self.words_edit_view(i, t, cx).unwrap_or_else(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    means(&i.means(), "還沒有意思", t)
                        .text_size(tx(16.))
                        .line_height(tx(24.)),
                )
                .child(self.words_edit_button(i, cx))
        });
        let lines: Vec<Div> = (i.lines.iter().enumerate())
            .map(|(k, l)| self.words_line(("word-line", k), l, true, t, cx))
            .collect();
        // 編號接著上面的：鈕的 id 不能一樣
        let more: Vec<Div> = (i.more().iter().enumerate())
            .map(|(k, l)| self.words_line(("word-line", i.lines.len() + k), l, true, t, cx))
            .collect();
        let pic = self.words_pic(i, SIDE_W - PAD * 2., false, t, cx);
        let off = i.retired();
        let foot = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .pt(px(12.))
            .border_t_1()
            .border_color(rgb(t.line))
            .child(small(i.next_line(), t))
            .child(div().flex_1())
            // 還沒送到後端的沒有鍵，不能退出
            .when(id > 0, |d| {
                d.child(
                    Button::new("word-retire")
                        .ghost()
                        .small()
                        .label(if off { "放回來複習" } else { "不再出" })
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.words_do(|w, api| w.retire(api, id, !off), cx)
                        })),
                )
            })
            .child(
                Button::new("word-delete")
                    .ghost()
                    .small()
                    .label("刪掉")
                    .on_click(cx.listener(move |r, _, _, cx| r.words_take(id, cx))),
            );
        let card = ui::card(t)
            .id("word-item")
            .min_h_0()
            .overflow_y_scroll()
            .p(px(PAD))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(head)
            .children(say_err)
            .child(mean)
            .children(pic)
            .children(i.song.as_ref().map(|s| self.words_song(s, t, cx)))
            .children(lines)
            .when(!more.is_empty(), |d| {
                d.child(small("例句", t)).children(more)
            })
            .when(i.writing(), |d| d.child(small(say::WRITING, t)))
            .child(foot);
        // 歌在播：捲到哪都看得到誰做的（授權條件）、按得到停
        let bar = (i.song.as_ref().filter(|s| self.clip_is(&s.line()))).map(|s| {
            (ui::card(t).flex_none().px(px(PAD)).py(px(8.)))
                .child(self.song_row("song-bar", s, t, cx))
        });
        div()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(bar.is_some(), |d| d.pb(px(16.)))
            .child(card)
            .children(bar)
            .into_any_element()
    }

    /// 單字歌：聽歌、誰做的、歌詞
    fn words_song(&self, s: &Song, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let sung = s.lines.iter().filter(|l| !l.en.is_empty()).enumerate();
        let lines: Vec<Div> = sung
            .map(|(k, l)| {
                // 歌詞是一行一行唱的，不當例句存，只存那個字
                let said = Said {
                    kind: NOTE.into(),
                    ..Said::default()
                };
                let en = self.words_text(("song-en", k), l.en.clone(), None, Some(said), t, cx);
                let zh = l.zh.clone().map(|z| {
                    let z = self.words_text(("song-zh", k), z, None, None, t, cx);
                    z.text_size(tx(13.))
                        .line_height(tx(18.))
                        .text_color(rgb(t.muted))
                });
                (div().child(en.text_size(tx(15.)).line_height(tx(23.)))).children(zh)
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(self.song_row("song", s, t, cx))
            .child(small(s.about(), t))
            .children(lines)
    }

    /// 聽歌和「ACE Music」（點了開它的網站）放同一排
    fn song_row(&self, id: &'static str, s: &Song, t: &Tokens, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .children(self.clip_button(id, &s.line(), t, cx))
            .children(
                s.credit
                    .clone()
                    .map(|c| ui::site((id, 1usize), c.text, c.url)),
            )
    }

    /// 一句：字標出來、中譯、從哪來、聽原句、（`go`）跳回那集
    pub(super) fn words_line(
        &self,
        id: (&'static str, usize),
        l: &Line,
        go: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Div {
        let to = (l.video_id.clone()).filter(|_| go).map(|v| (v, l.start_ms));
        let zh = l.zh.clone().map(|z| {
            let key = gpui_kit::SharedString::from(format!("{}-zh-{}", id.0, id.1));
            (self
                .words_text(key, z, None, None, t, cx)
                .text_size(tx(13.5)))
            .line_height(tx(18.))
            .text_color(rgb(t.muted))
        });
        // 下面那排是空的就不留
        let from = l.clip().is_some() || to.is_some() || l.source().is_some();
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                self.words_text(id, l.text.clone(), l.at(), Some(l.said()), t, cx)
                    .text_size(tx(16.))
                    .line_height(tx(25.)),
            )
            .children(zh)
            .children(from.then(|| {
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .children(self.clip_button(id, l, t, cx))
                    .children(to.map(|(v, ms)| {
                        Button::new(("word-goto", id.1))
                            .ghost()
                            .small()
                            .icon(IconName::ArrowRight)
                            .label("跳回那集")
                            .on_click(cx.listener(move |r, _, window, cx| {
                                r.open_media_at(v.clone(), ms, window, cx)
                            }))
                    }))
                    .children(l.source().map(|p| small(p, t)))
            }))
    }
}

fn item_row(i: &Item, on: bool, t: &Tokens, cx: &mut Context<Root>) -> AnyElement {
    let id = i.id;
    let from = i.lines.first().map(|l| l.text.clone());
    let n = i.lines.len();
    div()
        .id(gpui_kit::SharedString::from(format!("mine-{id}")))
        .group("my-word")
        .w_full()
        .h(px(ROW_H))
        .px(px(BLEED))
        .rounded(px(ui::R))
        .cursor_pointer()
        .when(on, |d| d.bg(rgb(t.sel)))
        .when(!on, |d| d.hover(|d| d.bg(rgb(t.hover))))
        .when(i.retired(), |d| d.opacity(0.55))
        .on_click(cx.listener(move |r, _, _, cx| r.words_pick(Some(id), cx)))
        .flex()
        .items_center()
        .gap(px(16.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_none()
                                .text_size(tx(16.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(i.word.clone()),
                        )
                        .child(
                            means(&i.means(), "還沒有意思，點一下自己寫", t)
                                .flex_nowrap()
                                .min_w_0()
                                .overflow_hidden()
                                .text_size(tx(14.)),
                        ),
                )
                .children(from.map(|s| small(s, t).truncate())),
        )
        .when(n > 1, |d| d.child(small(format!("{n} 句"), t).flex_none()))
        .child(small(i.when(), t).flex_none())
        .child(ui::reveal(
            Button::new(gpui_kit::SharedString::from(format!("mine-take-{id}")))
                .ghost()
                .xsmall()
                .icon(Lucide::Trash)
                .tooltip(say::TAKE)
                .accessibility_label(format!("{}：{}", say::TAKE, i.word))
                .on_click(cx.listener(move |r, _, _, cx| {
                    cx.stop_propagation();
                    r.words_take(id, cx);
                })),
            "my-word",
        ))
        .into_any_element()
}
