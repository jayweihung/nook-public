//! 選好一段字放開後，旁邊跳出的小鈕：請 Natasha 講解（也可以按 E）。講完直接開口問就好。
//! Wiki 內文、她的回答、聽力教材的文法說明用（按下時叫 [`Root::ask_pick_down`]）；閱讀器裡的書自己有一排。

use gpui_kit::base::{ElementExt as _, TextSelection};
use gpui_kit::component::{button::*, Sizable as _};
use gpui_kit::{
    anchored, canvas, deferred, div, point, prelude::*, rgb, Context, DispatchPhase, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, ScrollEvent, Window,
};

use crate::theme::{px, Tokens};
use crate::Root;

/// 帶進一句話裡的字最多幾個：她的回答本來就在對話串裡，不用整段再送一次
const QUOTE_MAX: usize = 300;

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

/// 引用的那段：併成一行、太長的截掉
fn quote(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(QUOTE_MAX) {
        Some((i, _)) => format!("「{}…」", &line[..i]),
        None => format!("「{line}」"),
    }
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
        let Some(down) = self.ask_down.take() else {
            return;
        };
        let at = e.position;
        let dragged = (at - down.at).magnitude() > 3.;
        if !(dragged || e.click_count > 1) {
            return;
        }
        // 點兩下選的字，畫過一次才算得出來
        cx.on_next_frame(window, move |r, window, cx| {
            if TextSelection::selected_text(window, cx).trim().is_empty() {
                return;
            }
            // 字幕的一句裡：出單字小卡，「講解」在卡上
            let cue = down.from == From::Talk && r.section == crate::Section::Media;
            if cue && r.card_drag(down.at, at, window, cx) {
                return;
            }
            if r.natasha_api().is_some() {
                r.ask_pick = Some(AskPick { at, ..down });
                cx.notify();
            }
        });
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
            From::Talk => self.natasha_ask(format!("講解這段：{}", quote(&text)), cx),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_one_line_and_cuts_long_text() {
        assert_eq!(quote(" 折現率\n 變高 "), "「折現率 變高」");
        let long = quote(&"字".repeat(QUOTE_MAX + 5));
        assert_eq!(long, format!("「{}…」", "字".repeat(QUOTE_MAX)));
    }
}
