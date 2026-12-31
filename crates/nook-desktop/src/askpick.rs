//! 選好一段字放開後，旁邊跳出的小鈕：請 Natasha 講解（也可以按 E）、複製。講完直接開口問就好。
//! Wiki 內文、她的回答、聽力教材的文法說明、單字庫用（按下時叫 [`Root::ask_pick_down`]）；閱讀器裡的書自己有一排。

use gpui_kit::base::{ElementExt as _, TextSelection};
use gpui_kit::component::{button::*, Sizable as _};
use gpui_kit::{
    anchored, canvas, deferred, div, point, prelude::*, rgb, ClipboardItem, Context, DispatchPhase,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, ScrollEvent, Window,
};

use crate::theme::{px, Tokens};
use crate::words::tap::Tap;
use crate::Root;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum From {
    /// 選的字另外放在 wiki.selection
    Wiki,
    /// 選的字寫進問的那句
    Talk,
}

#[derive(Clone, Copy)]
pub(crate) struct AskPick {
    /// 按下、放開滑鼠的地方（視窗座標）
    at: Point<Pixels>,
    from: From,
}

impl Root {
    pub(crate) fn ask_pick_down(&mut self, from: From, e: &MouseDownEvent) {
        self.ask_down = (e.button == MouseButton::Left).then_some(AskPick {
            at: e.position,
            from,
        });
    }

    /// 放開滑鼠：拖過一段、或點兩下選了字，就在旁邊放小鈕。只點一下的不算（按鈕、連結）
    pub(crate) fn ask_pick_up(
        &mut self,
        e: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tap = self.words.tap.take();
        let Some(down) = self.ask_down.take() else {
            return;
        };
        // 點在能點的英文字上（她的回答、單字庫）
        let tap = tap.filter(|t| t.at == down.at);
        let at = e.position;
        let dragged = (at - down.at).magnitude() > 3.;
        if !(dragged || e.click_count > 1) {
            if let Some(tap) = tap {
                self.tap_up(tap, None, window, cx);
            }
            return;
        }
        // 選的字畫過一次才算得出來（沒畫過拿到的是整句）。on_next_frame 是畫之前叫的，所以等兩次
        cx.on_next_frame(window, move |_, window, cx| {
            cx.on_next_frame(window, move |r, window, cx| {
                r.ask_picked(down, tap, at, window, cx);
            });
        });
    }

    /// 選好了一段字：一個字、一個片語出單字小卡，其他出「講解、複製」
    fn ask_picked(
        &mut self,
        down: AskPick,
        tap: Option<Tap>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = TextSelection::selected_text(window, cx);
        if text.trim().is_empty() {
            return;
        }
        // 「講解」在卡上
        if tap.is_some_and(|tap| self.tap_up(tap, Some(&text), window, cx)) {
            return;
        }
        // 字幕的一句裡
        let cue = down.from == From::Talk && self.section == crate::Section::Media;
        if cue && self.card_drag(down.at, at, window, cx) {
            return;
        }
        if self.natasha_api().is_some() {
            self.ask_pick = Some(AskPick { at, ..down });
            cx.notify();
        }
    }

    fn ask_pick_close(&mut self, cx: &mut Context<Self>) {
        if self.ask_pick.take().is_some() {
            cx.notify();
        }
    }

    /// 小鈕出來時按 E：講解。正在打字時 E 照打
    pub(crate) fn ask_pick_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let e = ev.keystroke.key == "e" && !ev.keystroke.modifiers.modified();
        if !e || self.ask_pick.is_none() || crate::ui::typing(window) {
            return false;
        }
        self.ask_pick_go(window, cx);
        true
    }

    fn ask_pick_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(AskPick { from, .. }) = self.ask_pick.take() else {
            return;
        };
        let text = TextSelection::selected_text(window, cx);
        cx.notify();
        if text.trim().is_empty() {
            return;
        }
        match from {
            From::Wiki => self.natasha_explain_wiki(text, cx),
            From::Talk => self.natasha_ask(nook_core::words::say::explain(&text), cx),
        }
    }

    pub(crate) fn ask_pick_view(
        &self,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let at = self.ask_pick?.at;
        let me = cx.entity().downgrade();
        let bar = div()
            .occlude()
            .flex()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(crate::ui::CARD_R))
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.card))
            .shadow_md()
            .on_mouse_down_out(cx.listener(|r, _, _, cx| r.ask_pick_close(cx)))
            .child(
                Button::new("ask-pick-explain")
                    .ghost()
                    .small()
                    .label("講解")
                    .child(crate::ui::key("E", t))
                    .on_click(cx.listener(|r, _, window, cx| r.ask_pick_go(window, cx))),
            )
            .child(
                Button::new("ask-pick-copy")
                    .ghost()
                    .small()
                    .label("複製")
                    .on_click(cx.listener(|r, _, window, cx| {
                        let text = TextSelection::selected_text(window, cx);
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        r.ask_pick_close(cx);
                    })),
            )
            // 捲動了字就不在這裡了
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                let _ = me.update(cx, |r, cx| r.ask_pick_close(cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
            // 按下去不清掉選的字（要在 occlude 裡面，不然按不到）
            .keep_text_selection("ask-pick");
        Some(deferred(
            anchored()
                .position(at + point(px(4.), px(12.)))
                .snap_to_window_with_margin(px(8.))
                .child(bar),
        ))
    }
}
