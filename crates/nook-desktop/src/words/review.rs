//! 複習：一次一張，先想再翻面，按忘了／有點難／記得。三種考法照後端給的（看字想意思、原句挖空、只聽原句）。
//! 排程後端算；停在哪一張、翻了沒記在 nook_core::words，關掉 App 再開回到同一張。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::{
    div, prelude::*, relative, rgb, AnyElement, Context, Div, FontWeight, KeyDownEvent, Window,
};
use nook_core::wiki_read::Grade;
use nook_core::words::say::{self, cloze, MORE};
use nook_core::words::store::View;
use nook_core::words::{Ask, Item, WordCard};

use super::{means, sentence, small};
use crate::study::Tab;
use crate::theme::{px, tx, Tokens};
use crate::{ui, Root};

/// 翻面後圖最多多寬
const PIC_W: f32 = 224.;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Act {
    Leave,
    Flip,
    Grade(Grade),
    Hear,
    Undo,
}

/// 複習的鍵：空白、Enter 翻面，翻了以後是「記得」；1 2 3 要翻了才算
fn act(key: &str, shown: bool) -> Option<Act> {
    Some(match (key, shown) {
        ("escape", _) => Act::Leave,
        ("space" | "enter", false) => Act::Flip,
        ("space" | "enter" | "3", true) => Act::Grade(Grade::Good),
        ("1", true) => Act::Grade(Grade::Again),
        ("2", true) => Act::Grade(Grade::Hard),
        ("r", _) => Act::Hear,
        ("u", _) => Act::Undo,
        _ => return None,
    })
}

impl Root {
    /// 開始、接著複習
    pub(super) fn review_open(&mut self, cx: &mut Context<Self>) {
        self.clip_stop();
        self.words.edit = None;
        self.words.peek = false;
        let v = self.words_view();
        let have = (v.session.as_ref())
            .is_some_and(|s| !s.cards.is_empty() && s.day == nook_core::words::today());
        self.words_do(|w, api| w.set_open(api, true), cx);
        if !have {
            self.words_deal(cx);
        }
    }

    /// 做完了再多幾張
    pub(super) fn review_more(&mut self, cx: &mut Context<Self>) {
        self.words_do(|w, api| w.set_open(api, true), cx);
        self.words_go(super::Go::Deal(Some(MORE)), cx);
    }

    fn review_leave(&mut self, cx: &mut Context<Self>) {
        self.clip_stop();
        self.words.edit = None;
        self.words_do(|w, api| w.set_open(api, false), cx);
        self.words_list(cx);
    }

    fn review_flip(&mut self, cx: &mut Context<Self>) {
        self.words_do(|w, api| w.flip(api), cx);
    }

    fn review_grade(&mut self, g: Grade, window: &mut Window, cx: &mut Context<Self>) {
        self.clip_stop();
        self.words.edit = None;
        self.words.peek = false;
        self.words_do(|w, api| w.grade(api, g), cx);
        // 下一張只考聽的：直接放
        let v = self.words_view();
        let next = v.session.as_ref().and_then(|s| s.card());
        if let Some(l) = next
            .filter(|c| c.ask() == Ask::Listen)
            .and_then(WordCard::line)
        {
            self.clip_play(l, window, cx);
        }
    }

    fn review_undo(&mut self, cx: &mut Context<Self>) {
        self.clip_stop();
        self.words.edit = None;
        self.words_do(|w, api| w.undo(api), cx);
    }

    pub(super) fn review_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let v = self.words_view();
        let Some(s) = v.session.as_ref().filter(|s| s.open) else {
            return false;
        };
        let here = self.media.study.tab == Tab::Vocab && !self.player_on();
        if !here || ui::typing(window) || ev.keystroke.modifiers.shift {
            return false;
        }
        let Some(a) = act(&ev.keystroke.key, s.shown) else {
            return false;
        };
        let card = s.card();
        match a {
            Act::Leave => self.review_leave(cx),
            Act::Flip if card.is_some() => self.review_flip(cx),
            Act::Grade(g) if card.is_some() => self.review_grade(g, window, cx),
            Act::Undo if s.can_undo() => self.review_undo(cx),
            Act::Hear => {
                let Some(c) = card else { return true };
                // 翻面後，沒有字幕句子的聽後端配的那句
                let l = match s.shown {
                    true => c.backs().into_iter().next(),
                    false => c.line().cloned(),
                };
                match l.filter(|l| l.clip().is_some()) {
                    // 挖空的還沒翻面：念出來就是答案
                    _ if !s.shown && c.ask() == Ask::Cloze => {}
                    Some(l) => self.clip_play(&l, window, cx),
                    None => {
                        if let Some(link) = c.sound() {
                            self.words_say(link, cx);
                        }
                    }
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn review_view(&self, v: &View, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &v.session else {
            return div().into_any_element();
        };
        let left = s.cards.len() as u32;
        let all = (s.done + left).max(1);
        let lost = say::no_deck(s, self.words.err.as_deref());
        let top = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                Button::new("review-leave")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeft)
                    .label("單字庫")
                    .tooltip("先離開，下次從這張接著（Esc）")
                    .on_click(cx.listener(|r, _, _, cx| r.review_leave(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .h(px(3.))
                    .rounded_full()
                    .bg(rgb(t.line))
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(rgb(t.accent))
                            .w(relative(s.done as f32 / all as f32)),
                    ),
            )
            // 還在拿、沒拿到：不寫「剩 0 張」
            .children(
                (left > 0 || !self.words.dealing && lost.is_none())
                    .then(|| small(format!("剩 {left} 張"), t).flex_none()),
            )
            .child(
                Button::new("review-undo")
                    .ghost()
                    .small()
                    .icon(IconName::Undo2)
                    .label("上一張")
                    .tooltip("收回剛才按的（U）")
                    .map(|b| {
                        use gpui_kit::component::Disableable as _;
                        b.disabled(!s.can_undo())
                    })
                    .on_click(cx.listener(|r, _, _, cx| r.review_undo(cx))),
            );
        let body = match s.card() {
            Some(c) => self.review_card(c, s.shown, t, cx),
            None => self.review_none(s.done, lost, t, cx),
        };
        let wait = (self.words.err.as_ref()).zip(self.words_held());
        div()
            .id("review")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .max_w(px(640.))
                    .mx_auto()
                    .px(px(4.))
                    .pb(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(top)
                    .child(body)
                    .children(wait.map(|(e, held)| {
                        small(
                            format!("{held}（{e}）。照樣可以複習，都記在這台，會自己再送"),
                            t,
                        )
                    })),
            )
            .into_any_element()
    }

    /// 手上沒牌：正在拿、拿不到、做完了
    fn review_none(
        &self,
        done: u32,
        lost: Option<String>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.words.dealing {
            return (ui::card(t).p(px(24.)).flex().flex_col().gap(px(16.)))
                .children(self.late("word-deck", t, cx, Self::words_deal))
                .child(ui::bones(3));
        }
        if let Some(e) = lost {
            return ui::empty(Lucide::CloudOff, "拿不到今天的單字", Some(e.into()), t)
                .child(crate::late::retry("word-deck", cx, Self::words_deal));
        }
        let hint = say::no_cards(done, self.words.no_more);
        ui::empty(Lucide::Layers, "今天的做完了", Some(hint.into()), t).child(
            (div().flex().gap(px(8.)).pt(px(8.)))
                .when(!self.words.no_more, |d| {
                    d.child(
                        Button::new("review-more")
                            .secondary()
                            .label(format!("再來 {MORE} 張"))
                            .on_click(cx.listener(|r, _, _, cx| r.review_more(cx))),
                    )
                })
                .child(
                    Button::new("review-back")
                        .primary()
                        .label("回單字庫")
                        .on_click(cx.listener(|r, _, _, cx| r.review_leave(cx))),
                ),
        )
    }

    fn review_card(&self, c: &WordCard, shown: bool, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let ask_line = small(c.prompt(), t).text_size(tx(13.));
        let line = c.line();
        let ask = c.ask();
        let front = match (ask, line) {
            (Ask::Cloze, Some(l)) => (div().flex().flex_col().gap(px(10.)))
                .child(ask_line)
                .child(big(cloze(l)))
                .children(l.zh.clone().map(|z| small(z, t).text_size(tx(14.)))),
            (Ask::Listen, Some(l)) => (div().flex().flex_col().gap(px(12.)))
                .child(ask_line)
                .child(
                    (div().flex().flex_wrap().items_center().gap(px(8.)))
                        .children(self.clip_button("review-listen", l, t, cx))
                        .when(!self.words.peek, |d| {
                            d.child(
                                Button::new("review-peek")
                                    .ghost()
                                    .small()
                                    .label("看句子")
                                    .on_click(cx.listener(|r, _, _, cx| {
                                        r.words.peek = true;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .when(self.words.peek, |d| d.child(big(l.text.clone()))),
            _ => (div().flex().flex_col().gap(px(10.)))
                .child(ask_line)
                .child(
                    div()
                        .text_size(tx(26.))
                        .line_height(tx(36.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(c.heading.clone()),
                )
                .children(line.map(|l| big("").child(sentence(&l.text, l.at(), t)))),
        };
        let head = c.head();
        let card = ui::card(t)
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(20.))
            .when(!head.is_empty(), |d| d.child(small(head, t)))
            .child(if shown {
                self.review_back(c, t, cx)
            } else {
                front
            });
        if !shown {
            return card.child(
                div().flex().child(
                    Button::new("review-flip")
                        .primary()
                        .label("翻面")
                        .child(on_accent("空白", t))
                        .on_click(cx.listener(|r, _, _, cx| r.review_flip(cx))),
                ),
            );
        }
        let keys = ["1", "2", "3"];
        let grades = Grade::ALL.into_iter().zip(keys).map(|(g, k)| {
            (div().flex().flex_col().items_center().gap(px(4.)))
                .child(
                    Button::new(g.label())
                        .when(g == Grade::Good, |b| b.primary())
                        .label(g.label())
                        .child(match g {
                            Grade::Good => on_accent(k, t),
                            _ => ui::key(k, t),
                        })
                        .on_click(cx.listener(move |r, _, w, cx| r.review_grade(g, w, cx))),
                )
                .child(small(c.next(g).unwrap_or_default(), t).h(tx(18.)))
        });
        card.child(
            (div().flex().flex_wrap().items_start().gap(px(12.)))
                .children(grades)
                .child(div().flex_1())
                .when(c.can_retire(), |d| {
                    d.child(
                        Button::new("review-retire")
                            .ghost()
                            .label(Grade::Retire.label())
                            .tooltip("記熟了、或對你沒用：之後不再出這張")
                            .on_click(
                                cx.listener(|r, _, w, cx| r.review_grade(Grade::Retire, w, cx)),
                            ),
                    )
                }),
        )
    }

    /// 翻面後：字、意思、原句；還沒挑過意思的請他挑，一直忘的提醒一聲
    fn review_back(&self, c: &WordCard, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let sound = c.sound();
        let say_err = (self.wiki.say_err.as_ref())
            .filter(|(x, _)| sound.as_ref() == Some(x))
            .map(|(_, e)| small(e.clone(), t));
        let word = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .text_size(tx(26.))
                    .line_height(tx(36.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(c.heading.clone()),
            )
            .children(sound.map(|link| {
                Button::new("review-say")
                    .ghost()
                    .small()
                    .icon(Lucide::Volume2)
                    .tooltip("聽發音")
                    .accessibility_label("聽發音")
                    .on_click(cx.listener(move |r, _, _, cx| r.words_say(link.clone(), cx)))
            }))
            .children(c.word.as_ref().map(|i| small(i.about(), t)));
        let item = c.word.as_ref();
        let edit = item.and_then(|i| self.words_edit_view(i, t, cx));
        let mean = edit.unwrap_or_else(|| {
            let pick = c.unpicked();
            (div().flex().flex_col().gap(px(4.)))
                .child(
                    (div().flex().flex_wrap().items_center().gap(px(8.)))
                        .child(
                            means(&c.means(), "還沒有意思，自己寫一個", t)
                                .text_size(tx(18.))
                                .line_height(tx(27.)),
                        )
                        .children(item.map(|i| self.words_edit_button(i, cx))),
                )
                .children(pick.map(|p| small(p, t)))
        });
        let lines: Vec<Div> = (c.backs().iter().enumerate())
            .map(|(k, l)| self.words_line(("review-line", k), l, false, t, cx))
            .collect();
        // 夠寬放在字的右邊，評分的鈕才不會被擠下去；窄了自己換到下面
        let pic = item.and_then(|i| self.words_pic(i, PIC_W, false, t, cx));
        let top = (div()
            .flex_1()
            .min_w(px(240.))
            .flex()
            .flex_col()
            .gap(px(14.)))
        .child(word)
        .children(say_err)
        .child(mean);
        (div().flex().flex_col().gap(px(14.)))
            .child(
                (div().flex().flex_wrap().items_start().gap(px(16.)))
                    .child(top)
                    .children(pic.map(|p| p.flex_none().max_w_full())),
            )
            .children(lines)
            .when(item.is_some_and(Item::writing), |d| {
                d.child(small(say::WRITING, t))
            })
            .when(c.stuck(), |d| d.child(ui::alert(say::STUCK, t)))
    }
}

/// 主色鈕上的快捷鍵：字和框跟鈕上的字同色
fn on_accent(k: &'static str, t: &Tokens) -> Div {
    ui::key(k, t)
        .text_color(rgb(t.bg))
        .border_color(rgb(t.bg))
        .opacity(0.75)
}

fn big(s: impl Into<gpui_kit::SharedString>) -> Div {
    let s: gpui_kit::SharedString = s.into();
    let d = div().text_size(tx(19.)).line_height(tx(30.));
    if s.is_empty() {
        d
    } else {
        d.child(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 複習的鍵_沒翻面不能評分_翻面後空白是記得() {
        assert_eq!(act("space", false), Some(Act::Flip));
        assert_eq!(act("1", false), None);
        assert_eq!(act("3", false), None);
        assert_eq!(act("space", true), Some(Act::Grade(Grade::Good)));
        assert_eq!(act("1", true), Some(Act::Grade(Grade::Again)));
        assert_eq!(act("2", true), Some(Act::Grade(Grade::Hard)));
        assert_eq!(act("escape", true), Some(Act::Leave));
        assert_eq!(act("n", true), None);
    }
}
