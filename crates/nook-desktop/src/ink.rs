//! 手寫板（#1300）：寫好直接問，圖跟著那句送給 Natasha 或老師，她圈的、寫的回到板上。
//! 筆劃、帶不帶、出圖在 `common_pad`，畫在 `common_pad_gpui`；這裡只管哪一塊、開著沒有、什麼時候凍結。
//! 板子只在記憶體，登出、換帳號（[`Root::drop_account`]）整個丟掉。

use std::collections::HashMap;

use common_pad::carry::{Frozen, Wrote};
use common_pad_gpui::{Asked, Board, Look};
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_kit::component::Sizable;
use gpui_kit::{div, prelude::*, AnyElement, App, Context, Entity, Subscription, Window};

use crate::natasha::With;
use crate::picture::{self, Seen};
use crate::split::INK;
use crate::theme::{self, px, Tokens};
use crate::Root;

/// 開過的板子：Natasha 一塊、每位老師一塊，換人不會把板子帶過去
#[derive(Default)]
pub(crate) struct Inks {
    boards: HashMap<String, Side>,
    /// 用講的：講完那一刻的板子，等聽寫回來才送
    held: Option<(With, Option<Frozen>)>,
}

struct Side {
    open: bool,
    board: Entity<Board>,
    _sub: Subscription,
}

fn look(window: &Window) -> Look {
    let t = theme::tokens(window);
    Look {
        bg: t.card,
        fg: t.fg,
        muted: t.muted,
        accent: t.accent,
    }
}

impl Root {
    /// 哪一塊：Natasha 是空的，老師是那位老師
    fn ink_key(&self, w: With) -> Option<String> {
        match w {
            With::Natasha => Some(String::new()),
            With::Teacher => self.classroom.seat.as_ref().map(|s| s.tutor.clone()),
        }
    }

    fn ink_side(&self, w: With) -> Option<&Side> {
        self.ink.boards.get(&self.ink_key(w)?).filter(|s| s.open)
    }

    pub(crate) fn ink_toggle(&mut self, w: With, cx: &mut Context<Self>) {
        let Some(key) = self.ink_key(w) else { return };
        let side = self.ink.boards.entry(key.clone()).or_insert_with(|| {
            let who = match w {
                With::Natasha => "Natasha",
                With::Teacher => "老師",
            };
            let board =
                cx.new(|_| Board::new(nook_core::picture::board("d"), who, look, theme::zoom));
            let sub = cx.subscribe(&board, move |r, _, Asked::Close, cx| {
                if let Some(s) = r.ink.boards.get_mut(&key) {
                    s.open = false;
                }
                cx.notify();
            });
            Side {
                open: false,
                board,
                _sub: sub,
            }
        });
        side.open = !side.open;
        cx.notify();
    }

    /// 這一刻的板子；用講的是講完那一刻的。沒開、沒寫字、他關掉了是 None
    pub(crate) fn ink_now(&self, w: With, cx: &App) -> Option<Frozen> {
        if let Some((_, f)) = self.ink.held.as_ref().filter(|(x, _)| *x == w) {
            // 講完到聽寫回來之間他按了「這句不帶」
            let off = |s: &Side| s.board.read(cx).carry.off();
            let off = (self.ink_key(w)).is_some_and(|k| self.ink.boards.get(&k).is_some_and(off));
            return f.clone().filter(|_| !off);
        }
        // 收著的看不到要送什麼，就不送
        if w == With::Natasha && !self.natasha_there() {
            return None;
        }
        let b = self.ink_side(w)?.board.read(cx);
        b.carry.freeze(&b.pad, crate::hand::now_ms())
    }

    /// 聽寫回來要送的這段，用講完那一刻的板子
    pub(crate) fn ink_with(
        &mut self,
        w: With,
        f: Option<Frozen>,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        self.ink.held = Some((w, f));
        go(self, cx);
        self.ink.held = None;
    }

    /// 這句送出去了：「這句不帶」只管這一句
    pub(crate) fn ink_asked(&mut self, w: With, cx: &mut Context<Self>) {
        if let Some(s) = self.ink_side(w) {
            s.board.clone().update(cx, |b, cx| {
                b.carry.asked();
                cx.notify();
            });
        }
    }

    /// 她寫的回到那塊板上；那塊已經不在了就不管
    pub(crate) fn ink_wrote(&mut self, wrote: &Wrote, cx: &mut Context<Self>) {
        for s in self.ink.boards.values() {
            s.board.update(cx, |b, cx| {
                if b.carry.wrote(&mut b.pad, wrote) {
                    b.show_hers();
                    cx.notify();
                }
            });
        }
    }

    /// 上傳好了：沒再改就不用重傳
    pub(crate) fn ink_went(&mut self, w: With, rev: u64, id: i64, cx: &mut Context<Self>) {
        let side = self.ink_key(w).and_then(|k| self.ink.boards.get(&k));
        if let Some(s) = side {
            let now = crate::hand::now_ms();
            s.board.update(cx, |b, _| b.carry.went(rev, id, now));
        }
    }

    /// 那張圖後端找不到了：下一句重傳
    pub(crate) fn ink_lost(&mut self, w: With, cx: &mut Context<Self>) {
        let side = self.ink_key(w).and_then(|k| self.ink.boards.get(&k));
        if let Some(s) = side {
            s.board.update(cx, |b, _| b.carry.lost());
        }
    }

    /// 問的那句旁邊馬上看得到送了什麼：`temp` 是上傳好之前那張圖的 id
    pub(crate) fn ink_shown(&mut self, temp: i64, ink: Frozen, cx: &mut Context<Self>) {
        self.natasha.pictures.insert(temp, Seen::Loading);
        let api = self.api.clone();
        cx.spawn(async move |this, cx| {
            let got = (cx.background_executor())
                .spawn(async move { picture::thumb(&ink.pack()?.png) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 登出、換人了，或已經上傳好換成正式的 id
                let same = api.is_some_and(|a| r.same_api(&a));
                if let Some(p) = r.natasha.pictures.get_mut(&temp).filter(|_| same) {
                    *p = got.map_or(Seen::Missed, Seen::Here);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 哪塊板上還有他寫的：板子只在記憶體，App 自己重開會不見，送過的也算
    pub(crate) fn ink_kept(&self, cx: &App) -> bool {
        (self.ink.boards.values()).any(|s| !s.board.read(cx).pad.is_empty())
    }

    /// 輸入列左邊那顆：開、收手寫板。收著但寫了東西的也亮著
    pub(crate) fn ink_button(&self, w: With, t: &Tokens, cx: &mut Context<Self>) -> Button {
        let key = self.ink_key(w);
        let side = key.and_then(|k| self.ink.boards.get(&k));
        let open = side.is_some_and(|s| s.open);
        let some = side.is_some_and(|s| !s.board.read(cx).pad.is_empty());
        let tip = match (open, some) {
            (true, _) => "收起手寫板（寫的留著）",
            (_, true) => "打開手寫板：上次寫的還在，打開才會跟著問",
            _ => "手寫板：公式、圖用寫的，寫好直接問",
        };
        let c = if open || some { t.accent } else { t.fg };
        Button::new(match w {
            With::Natasha => "natasha-ink",
            With::Teacher => "hand-ink",
        })
        .ghost()
        .small()
        .rounded(ButtonRounded::Size(px(16.)))
        .size(px(32.))
        .child(gpui_kit::img(common_pad_gpui::draw(common_pad_gpui::HAND, c)).size(px(16.)))
        .tooltip(tip)
        .on_click(cx.listener(move |r, _, _, cx| r.ink_toggle(w, cx)))
    }

    /// 開著的板子（上面那條線可以拖高）；沒開是空的
    pub(crate) fn ink_pane(&self, w: With, t: &Tokens, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(board) = self.ink_side(w).map(|s| s.board.clone()) else {
            return Vec::new();
        };
        // 她寫的放不下就長高（框線上下各 1）；他拖過就照他拖的
        let h = self.pane_auto(&INK, INK.def.max(board.read(cx).tall() + 2.));
        let pane = div()
            .flex_none()
            .h(px(h))
            .overflow_hidden()
            .border_1()
            .border_color(crate::ui::tint(t.fg, 0x14))
            .rounded(px(crate::ui::CARD_R))
            // 在板子上寫不清掉 Wiki 頁上選的字
            .keep_text_selection("ink-board")
            .child(board);
        vec![
            self.splitter_at(&INK, h, t, cx).into_any_element(),
            pane.into_any_element(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{root, what};

    /// 板子收著也算；清掉就不擋
    #[gpui_kit::test]
    fn writing_on_a_board_keeps_it_open(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        r.update(cx, |r, cx| r.ink_toggle(With::Natasha, cx));
        assert_eq!(what(&r, cx), None, "空的板子");
        let board = r.read_with(cx, |r, _| r.ink.boards[""].board.clone());
        board.update(cx, |b, _| {
            b.pad.down(10., 10., 0, 400., common_pad::Tool::Pen);
            b.pad.drag(50., 40., 16, 400.);
            b.pad.up();
        });
        r.update(cx, |r, cx| r.ink_toggle(With::Natasha, cx));
        assert_eq!(what(&r, cx), Some("手寫板上有字"));
        board.update(cx, |b, _| b.pad.clear());
        assert_eq!(what(&r, cx), None, "清掉了");
    }

    fn write(r: &Entity<Root>, w: With, x: f64, cx: &mut gpui_kit::VisualTestContext) {
        r.update(cx, |r, cx| {
            let b = r.ink_side(w).unwrap().board.clone();
            b.update(cx, |b, _| {
                b.pad.down(x, 10., 0, 400., common_pad::Tool::Pen);
                b.pad.drag(x + 40., 40., 16, 400.);
                b.pad.up();
            });
        });
    }

    /// 送出去會帶的板子，不帶是 None
    fn sends(r: &Entity<Root>, cx: &mut gpui_kit::VisualTestContext) -> Option<Frozen> {
        r.read_with(cx, |r, cx| r.ink_now(With::Natasha, cx))
    }

    /// 看不到要送什麼就不送：板子收著、她那欄收起來
    #[gpui_kit::test]
    fn a_board_out_of_sight_stays(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        r.update(cx, |r, cx| {
            r.section = crate::Section::Wiki;
            r.natasha_open = true;
            r.ink_toggle(With::Natasha, cx);
        });
        assert_eq!(sends(&r, cx), None, "還沒寫字");
        write(&r, With::Natasha, 10., cx);
        assert!(sends(&r, cx).is_some());
        r.update(cx, |r, _| r.natasha_open = false);
        assert_eq!(sends(&r, cx), None, "她那欄收起來了");
        r.update(cx, |r, cx| {
            r.natasha_open = true;
            r.ink_toggle(With::Natasha, cx);
        });
        assert_eq!(sends(&r, cx), None, "板子收著");
    }

    /// 用講的帶講完那一刻的板子；聽寫回來前按了「這句不帶」就不帶；送完了下一句是現在的板子
    #[gpui_kit::test]
    fn a_spoken_question_takes_the_board_as_it_was(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        r.update(cx, |r, cx| {
            r.section = crate::Section::Wiki;
            r.natasha_open = true;
            r.ink_toggle(With::Natasha, cx);
        });
        write(&r, With::Natasha, 10., cx);
        let then = sends(&r, cx);
        write(&r, With::Natasha, 80., cx);
        let now = sends(&r, cx);
        assert_ne!(now, then);
        let took = |off: bool, cx: &mut gpui_kit::VisualTestContext| {
            let (mut got, held) = (None, then.clone());
            r.update(cx, |r, cx| {
                r.ink.boards[""]
                    .board
                    .clone()
                    .update(cx, |b, _| b.carry.set_off(off));
                r.ink_with(With::Natasha, held, cx, |r, cx| {
                    got = r.ink_now(With::Natasha, cx);
                });
            });
            got
        };
        assert_eq!(took(true, cx), None, "講完才按不帶");
        assert_eq!(took(false, cx), then);
        assert_eq!(sends(&r, cx), now, "下一句打字的");
    }
}
