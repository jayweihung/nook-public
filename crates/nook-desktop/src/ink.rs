//! 手寫板（#1300）：寫好直接問，圖跟著那句送給 Natasha 或老師，她圈的、寫的回到板上。
//! 筆劃、帶不帶、出圖在 `common_pad`，畫在 `common_pad_gpui`；這裡只管哪一塊、開著沒有、什麼時候凍結。
//! 板子只在記憶體，登出、換帳號（[`Root::drop_account`]）整個丟掉。

use std::collections::HashMap;

use std::sync::{Arc, Weak};

use common_pad::carry::{Frozen, Packed, Wrote};
use common_pad_gpui::{Asked, Board, Look, Resize};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_kit::component::IconName;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::{div, prelude::*, rgb, AnyElement, App, Context, Entity, Subscription, Window};

use crate::natasha::With;
use crate::picture::{self, Seen};
use crate::split::INK;
use crate::theme::{self, px, tx, Tokens};
use crate::Root;
use nook_core::ink_sync::{Revoked, Sharing, BEAT};

/// 沒打字就送板子，替他說的那句
pub(crate) const LOOK: &str = "看一下我寫的";

/// 放大的板子旁邊至少還要留多寬寫得下
const BIG_MIN: f32 = 420.;

/// 開過的板子：Natasha 一塊、每位老師一塊，換人不會把板子帶過去
#[derive(Default)]
pub(crate) struct Inks {
    boards: HashMap<String, Side>,
    full: bool,
    /// 放大：板子鋪在左邊，對話留在右邊
    big: bool,
    /// 放大時左邊有多寬（main.rs 每次畫的時候算）
    pub(crate) room: f32,
    sync: Option<(String, Sharing, gpui_kit::Task<()>)>,
    /// 用講的：講完那一刻的板子，等聽寫回來才送
    held: Option<(With, Option<PendingInk>)>,
}

/// 只有原板持有強參照。重開同一位老師的板子，先前的聽寫、重試和背景工作也不能再附舊圖。
#[derive(Clone, Debug)]
pub(crate) struct PendingInk {
    pub(crate) frozen: Frozen,
    owner: Weak<()>,
}

#[cfg(test)]
impl PartialEq for PendingInk {
    fn eq(&self, other: &Self) -> bool {
        self.owner.ptr_eq(&other.owner) && self.frozen == other.frozen
    }
}

impl PendingInk {
    fn belongs_to(&self, side: &Side) -> bool {
        self.owner.ptr_eq(&Arc::downgrade(&side.owner))
    }

    pub(crate) fn live(&self) -> bool {
        self.owner.strong_count() != 0
    }

    /// 出圖和上傳都可能花時間，兩步之間撤權就只送文字和一般附圖。
    pub(crate) fn upload(
        &self,
        api: &nook_core::api::Client,
    ) -> nook_core::api::Result<Option<(i64, Packed)>> {
        if !self.live() {
            return Ok(None);
        }
        let Some(b) = self.frozen.pack().filter(|_| self.live()) else {
            return Ok(None);
        };
        let id = api.send_board(&b)?;
        Ok(self.live().then_some((id, b)))
    }
}

struct Side {
    owner: Arc<()>,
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
        if self.ink.sync.as_ref().is_some_and(|(k, _, _)| *k == key) && self.stop_ink_sync() {
            cx.notify();
            return;
        }
        let side = self.ink.boards.entry(key.clone()).or_insert_with(|| {
            let who = match w {
                With::Natasha => "Natasha",
                With::Teacher => "老師",
            };
            let board = cx.new(|_| {
                let mut b = Board::new(nook_core::picture::board("d"), who, look, theme::zoom);
                b.plain = true;
                b
            });
            cx.subscribe(&board, |r, _, Resize, cx| {
                r.ink.big = !r.ink.big;
                cx.notify();
            })
            .detach();
            let sub = cx.subscribe(&board, move |r, _, Asked::Close, cx| {
                if let Some(s) = r.ink.boards.get_mut(&key) {
                    s.open = false;
                    if r.ink.sync.as_ref().is_some_and(|(k, _, _)| *k == key) {
                        r.stop_ink_sync();
                    }
                }
                cx.notify();
            });
            Side {
                owner: Arc::default(),
                open: false,
                board,
                _sub: sub,
            }
        });
        side.open = !side.open;
        cx.notify();
    }

    /// 這一刻的板子；用講的是講完那一刻的。沒開、沒寫字、他關掉了是 None
    pub(crate) fn ink_now(&self, w: With, cx: &App) -> Option<PendingInk> {
        if let Some((_, f)) = self.ink.held.as_ref().filter(|(x, _)| *x == w) {
            // 聽寫晚回，原板已撤權或他按了「這句不帶」都不附圖，也不拿新板代替。
            let side = self.ink.boards.get(&self.ink_key(w)?)?;
            return f
                .as_ref()
                .filter(|i| i.belongs_to(side) && !side.board.read(cx).carry.off())
                .cloned();
        }
        // 收著的看不到要送什麼，就不送
        if w == With::Natasha && !self.natasha_there() {
            return None;
        }
        let b = self.ink_side(w)?.board.read(cx);
        self.ink_pending(w, b.carry.freeze(&b.pad, crate::hand::now_ms())?)
    }

    /// 正在聽寫的那句會帶著講完那一刻的板子：這時再送一次就重複了
    fn ink_hearing(&self, w: With) -> bool {
        match w {
            With::Natasha => self.natasha_hearing(),
            With::Teacher => (self.classroom.seat.as_ref()).is_some_and(|s| s.hand_hearing),
        }
    }

    /// 板子上有他寫了還沒送的、也沒說不帶：不用打字也送得出去
    pub(crate) fn ink_fresh(&self, w: With, cx: &App) -> bool {
        self.ink_visible(w)
            && !self.ink_hearing(w)
            && self.ink_side(w).is_some_and(|s| {
                let b = s.board.read(cx);
                !b.carry.off() && b.carry.fresh(&b.pad)
            })
    }

    /// 板子下面「送給誰」：這一刻的板子，連同他打到一半的字，接在同一串對話裡。
    /// 沒寫、不帶、送過沒改、看不到都不送
    fn ink_send(&mut self, w: With, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ink_fresh(w, cx) {
            return;
        }
        match w {
            With::Natasha => self.natasha_send(window, cx),
            With::Teacher => self.hand_send_input(window, cx),
        }
        cx.notify();
    }

    /// 放大的是跟誰的那塊；左邊不夠寬、那塊看不到就是沒放大
    pub(crate) fn ink_big(&self) -> Option<With> {
        let w = match self.in_lesson() && !self.classroom.ask_natasha {
            true => With::Teacher,
            false => With::Natasha,
        };
        (self.ink.big && self.ink_roomy() && self.ink_visible(w)).then_some(w)
    }

    fn ink_roomy(&self) -> bool {
        self.ink.room >= BIG_MIN
    }

    /// Esc：先縮回來。回 true＝縮了
    pub(crate) fn ink_shrink(&mut self, cx: &mut Context<Self>) -> bool {
        let was = self.ink_big().is_some();
        if was {
            self.ink.big = false;
            cx.notify();
        }
        was
    }

    pub(crate) fn ink_pending(&self, w: With, frozen: Frozen) -> Option<PendingInk> {
        let side = self.ink.boards.get(&self.ink_key(w)?)?;
        Some(PendingInk {
            frozen,
            owner: Arc::downgrade(&side.owner),
        })
    }

    pub(crate) fn ink_current(&self, w: With, ink: &PendingInk) -> bool {
        self.ink_key(w)
            .and_then(|k| self.ink.boards.get(&k))
            .is_some_and(|s| ink.belongs_to(s))
    }

    /// 聽寫回來要送的這段，用講完那一刻的板子
    pub(crate) fn ink_with(
        &mut self,
        w: With,
        f: Option<PendingInk>,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        self.ink.held = Some((w, f));
        go(self, cx);
        self.ink.held = None;
    }

    /// 這句送出去了：「這句不帶」只管這一句；`ink` 是跟著去的那份
    pub(crate) fn ink_asked(&mut self, w: With, ink: Option<&PendingInk>, cx: &mut Context<Self>) {
        if let Some(s) = self.ink_side(w) {
            s.board.clone().update(cx, |b, cx| {
                b.carry.asked();
                if let Some(i) = ink {
                    b.carry.told(&i.frozen);
                }
                cx.notify();
            });
        }
    }

    /// 帶著板子的那句送到了（`ok`）；沒送成就放開，讓他再按。等的時候換了老師，也是原來那塊
    pub(crate) fn ink_told(&self, ink: &PendingInk, ok: bool, cx: &mut Context<Self>) {
        let side = self.ink.boards.values().find(|s| ink.belongs_to(s));
        if let Some(s) = side {
            s.board.update(cx, |b, _| match ok {
                true => b.carry.told(&ink.frozen),
                false => b.carry.untold(&ink.frozen),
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

    /// 跟畫面同一輪就停，不能等下一拍（他可能在兩拍之間已經切回來）。
    pub(crate) fn ink_prepare(&mut self, full: bool) {
        self.ink.full = full;
        if let Some((key, _, _)) = &self.ink.sync {
            let w = if key.is_empty() {
                With::Natasha
            } else {
                With::Teacher
            };
            if !self.ink_visible(w) || self.ink_key(w).as_ref() != Some(key) {
                self.stop_ink_sync();
            }
        }
    }

    fn ink_visible(&self, w: With) -> bool {
        !self.natasha_local()
            && self.api.is_some()
            && self.ink_side(w).is_some()
            && match w {
                With::Natasha => !self.ink.full && self.natasha_there(),
                With::Teacher => {
                    self.in_lesson()
                        && self
                            .classroom
                            .seat
                            .as_ref()
                            .and_then(crate::lesson::Seat::board_slide)
                            .is_some()
                }
            }
    }

    // 回傳是否已撤權，讓換板或重開不能接在同一次點擊後面。
    fn stop_ink_sync(&mut self) -> bool {
        let Some((key, share, _)) = self.ink.sync.take() else {
            return false;
        };
        if let Err(scope) = share.stop() {
            self.revoke_ink(&key, scope);
            return true;
        }
        false
    }

    fn revoke_ink(&mut self, k: &str, scope: Revoked) {
        let all = matches!(scope, Revoked::Account);
        if all || k.is_empty() {
            self.natasha.forget_pending_ink();
        }
        if let Some(s) = self.classroom.seat.as_mut().filter(|s| all || s.tutor == k) {
            for temp in s.hand.forget_pending_ink() {
                self.natasha.pictures.remove(&temp);
            }
            if let Some((_, ink)) = &mut s.hand_retry {
                *ink = None;
            }
        }
        match scope {
            Revoked::Account => self.ink = Inks::default(),
            Revoked::Board => {
                self.ink.boards.remove(k);
            }
        }
    }

    fn ink_sync(&mut self, w: With, cx: &mut Context<Self>) {
        let Some(key) = self.ink_key(w) else { return };
        let active = self.ink.sync.as_ref().is_some_and(|(k, _, _)| *k == key);
        cx.notify();
        if self.stop_ink_sync() || active || !self.ink_visible(w) {
            return;
        }
        let Some(api) = self.api.clone() else { return };
        let Some(share) = Sharing::new(api, &key) else {
            return;
        };
        let tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(BEAT).await;
            if this.update(cx, |r, cx| r.ink_tick(w, cx)).ok() != Some(true) {
                break;
            }
        });
        self.ink.sync = Some((key, share, tick));
    }

    pub(crate) fn ink_logout(&mut self) -> Option<nook_core::ink_sync::Line> {
        let (_, share, _) = self.ink.sync.take()?;
        share.into_logout()
    }

    fn ink_tick(&mut self, w: With, cx: &mut Context<Self>) -> bool {
        let visible = self.ink_visible(w);
        let key = self.ink_key(w);
        let Some((k, share, _)) = &mut self.ink.sync else {
            return false;
        };
        if !visible || Some(&*k) != key.as_ref() {
            self.stop_ink_sync();
            cx.notify();
            return false;
        }
        let before = share.label();
        let ok = self.ink.boards[&*k].board.update(cx, |b, cx| {
            let changed = share.tick(&mut b.pad)?;
            if changed {
                cx.notify();
            }
            Ok(())
        });
        if let Err(scope) = ok {
            let key = k.clone();
            self.ink.sync = None;
            self.revoke_ink(&key, scope);
            cx.notify();
            return false;
        }
        if share.label() != before {
            cx.notify();
        }
        true
    }

    /// 開著的板子（上面那條線可以拖高）；沒開是空的
    pub(crate) fn ink_pane(&self, w: With, t: &Tokens, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(board) = self.ink_side(w).map(|s| s.board.clone()) else {
            return Vec::new();
        };
        let big = self.ink_big() == Some(w);
        let roomy = self.ink_roomy();
        board.update(cx, |b, _| b.big = roomy.then_some(big));
        if big {
            // 在左邊（[`Root::ink_big_view`]）
            return Vec::new();
        }
        // 四成多：上面的對話還看得到幾句；上課時上面還有投影片，少一點。她寫的放不下就長高（框線上下各 1）；他拖過就照他拖的
        let part = match w {
            With::Natasha => 0.42,
            With::Teacher => 0.36,
        };
        let auto = INK.def.max(self.view_h * part);
        let h = self.pane_auto(&INK, auto.max(board.read(cx).tall() + 2.));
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
            self.ink_row(w, t, cx),
        ]
    }

    /// 板子下面那一排：怎麼交給她、這句帶不帶、同步、送出
    fn ink_row(&self, w: With, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let Some(side) = self.ink_side(w).filter(|_| self.ink_visible(w)) else {
            return div().into_any_element();
        };
        let (natasha, who) = match w {
            With::Natasha => (true, "Natasha"),
            With::Teacher => (false, "老師"),
        };
        let b = side.board.read(cx);
        let (blank, off) = (b.pad.is_empty(), b.carry.off());
        let fresh = b.carry.fresh(&b.pad);
        let busy = self.ink_hearing(w);
        let words = match (blank, off, fresh) {
            (true, ..) => "公式、圖用寫的，寫好按右邊",
            (_, true, _) => "下一句不帶板子",
            (.., true) => "打字、用講的也會帶著",
            _ => "送過了，再問還會帶著",
        };
        let sync = (self.ink.sync.as_ref())
            .filter(|(k, _, _)| Some(k) == self.ink_key(w).as_ref())
            .map(|(_, s, _)| s.label());
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(12.))
            .py(px(8.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(words),
            )
            .when(!blank, |d| {
                d.child(
                    Button::new(if natasha {
                        "natasha-ink-off"
                    } else {
                        "hand-ink-off"
                    })
                    .ghost()
                    .xsmall()
                    .label(if off { "改成要帶" } else { "不帶" })
                    .tooltip("只管下一句：板子先留著，不跟著送")
                    .on_click(cx.listener(move |r, _, _, cx| {
                        if let Some(s) = r.ink_side(w) {
                            s.board.clone().update(cx, |b, _| {
                                let off = b.carry.off();
                                b.carry.set_off(!off);
                            });
                        }
                        cx.notify();
                    })),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new(if natasha {
                    "natasha-sync"
                } else {
                    "teacher-sync"
                })
                .ghost()
                .small()
                .map(|b| match sync {
                    Some(s) => b.label(s),
                    None => b.icon(Lucide::MonitorSmartphone),
                })
                .tooltip("跟手機、別台電腦同步這塊板，收起就停止")
                .on_click(cx.listener(move |r, _, _, cx| r.ink_sync(w, cx))),
            )
            .child(
                Button::new(if natasha {
                    "natasha-ink-send"
                } else {
                    "hand-ink-send"
                })
                .primary()
                .small()
                .icon(IconName::ArrowUp)
                .label(match w {
                    With::Natasha => format!("送給 {who}"),
                    With::Teacher => format!("送給{who}"),
                })
                .tooltip("板子和打到一半的字一起送，接在現在的對話裡")
                .disabled(!fresh || off || busy)
                .on_click(cx.listener(move |r, _, window, cx| r.ink_send(w, window, cx))),
            )
            .into_any_element()
    }

    /// 放大的板子：填滿給它的那格，下面同一排
    pub(crate) fn ink_big_view(
        &self,
        w: With,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Div> {
        if self.ink_big() != Some(w) {
            return None;
        }
        let board = self.ink_side(w)?.board.clone();
        board.update(cx, |b, _| b.big = Some(true));
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .border_1()
                        .border_color(crate::ui::tint(t.fg, 0x14))
                        .rounded(px(crate::ui::CARD_R))
                        .keep_text_selection("ink-board")
                        .child(board),
                )
                .child(self.ink_row(w, t, cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{root, what};

    #[gpui_kit::test]
    fn board_sync_requires_a_visible_board_and_stops_on_logout(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        crate::swap::tests::offline(&r, cx);
        r.update(cx, |r, cx| {
            let w = With::Natasha;
            r.section = crate::Section::Media;
            r.natasha_open = true;
            r.ink_toggle(w, cx);
            assert!(r.ink.sync.is_none());
            r.ink_sync(w, cx);
            assert!(r.ink.sync.is_some());
            r.ink_toggle(w, cx);
            assert!(r.ink.sync.is_none());
            r.ink_sync(w, cx);
            assert!(r.ink.sync.is_none());
            r.ink_toggle(w, cx);
            r.ink_sync(w, cx);
            r.natasha_open = false;
            assert!(!r.ink_tick(w, cx));
            assert!(r.ink.sync.is_none());
            r.natasha_open = true;
            r.ink_sync(w, cx);
            assert!(r.ink.sync.is_some());
            r.drop_account();
            assert!(r.ink.sync.is_none() && r.ink.boards.is_empty());
        });
    }

    #[gpui_kit::test]
    fn board_sync_stays_off_after_fullscreen_or_empty_lesson(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        crate::swap::tests::offline(&r, cx);
        r.update(cx, |r, cx| {
            let w = With::Natasha;
            r.natasha_open = true;
            r.ink_toggle(w, cx);
            r.ink.boards[""].board.update(cx, |b, _| {
                b.pad.down(10., 10., 0, 400., common_pad::Tool::Pen);
                b.pad.up();
            });
            for section in [crate::Section::Media, crate::Section::Library] {
                r.section = section;
                r.ink_sync(w, cx);
                r.ink_prepare(false);
                assert!(r.ink.sync.is_some());
                r.ink_prepare(true);
                assert!(r.ink.sync.is_none());
                r.ink_sync(w, cx);
                r.ink_prepare(false);
                assert!(r.ink.sync.is_none());
                assert!(r.ink_kept(cx));
            }
            let w = With::Teacher;
            r.section = crate::Section::Classroom;
            let mut s = crate::lesson::Seat::default();
            s.tutor = "math".into();
            s.slides.push(Default::default());
            r.classroom.seat = Some(s);
            r.ink_toggle(w, cx);
            r.ink_sync(w, cx);
            assert!(r.ink.sync.is_some());
            r.classroom.seat.as_mut().unwrap().slides.clear();
            r.ink_prepare(false);
            assert!(r.ink.sync.is_none());
            r.classroom
                .seat
                .as_mut()
                .unwrap()
                .slides
                .push(Default::default());
            r.ink_prepare(false);
            assert!(r.ink.sync.is_none());
            assert!(r.ink_side(w).is_some());
        });
    }

    #[gpui_kit::test]
    fn board_sync_failed_teacher_discards_thumbnail(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        crate::swap::tests::offline(&r, cx);
        let w = With::Teacher;
        r.update(cx, |r, cx| {
            let mut s = crate::lesson::Seat::default();
            s.tutor = "math".into();
            s.slides.push(Default::default());
            s.hand.open("1:a".into());
            r.classroom.seat = Some(s);
            r.ink_toggle(w, cx);
        });
        write(&r, w, 10., cx);
        let temp = r.update(cx, |r, cx| {
            let ink = r.ink_now(w, cx).unwrap();
            assert!(r.hand_send("原題".into(), false, None, Some(ink), cx));
            r.classroom
                .seat
                .as_ref()
                .unwrap()
                .hand
                .sending_ink()
                .unwrap()
                .0
        });
        cx.run_until_parked();
        r.read_with(cx, |r, _| {
            let seat = r.classroom.seat.as_ref().unwrap();
            assert_eq!(seat.hand_retry.as_ref().unwrap().0, "原題");
            assert!(!r.natasha.pictures.contains_key(&temp));
        });
    }

    /// 圖收下（id 5）；第一次問先放掉收到的 `owner`（撤權）再回 503，第二次回 422。回兩次問的內容
    fn revoking_site(
        owner: std::sync::mpsc::Receiver<Arc<()>>,
    ) -> (String, std::thread::JoinHandle<Vec<serde_json::Value>>) {
        use std::io::{Read, Write};
        let l = nook_core::ink_sync::test_listener();
        let site = format!("http://{}", l.local_addr().unwrap());
        let task = std::thread::spawn(move || {
            let mut asks = Vec::new();
            while asks.len() < 2 {
                let (mut tcp, _) = l.accept().unwrap();
                tcp.set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let (mut got, mut buf) = (Vec::new(), [0; 8192]);
                let (head, body) = loop {
                    let n = tcp.read(&mut buf).unwrap();
                    assert!(n > 0, "話沒講完就斷了");
                    got.extend_from_slice(&buf[..n]);
                    let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8(got[..at].to_vec())
                        .unwrap()
                        .to_ascii_lowercase();
                    let len: usize = (head.lines())
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .map_or(0, |n| n.trim().parse().unwrap());
                    if got.len() >= at + 4 + len {
                        break (head, got[at + 4..].to_vec());
                    }
                };
                let (code, reply) = if head.starts_with("post /api/chat/attachments") {
                    (200, r#"{"id":5}"#)
                } else {
                    asks.push(serde_json::from_slice(&body).unwrap());
                    let code = if asks.len() == 1 {
                        drop(owner.recv().unwrap());
                        503
                    } else {
                        422
                    };
                    (code, r#"{"detail":"測試"}"#)
                };
                write!(
                    tcp,
                    "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
            asks
        });
        (site, task)
    }

    /// 後端第一次回 503、等著重試時撤權：第二次只剩文字，不帶板子和它的圖
    #[gpui_kit::test]
    fn board_sync_revoked_between_tries_sends_text_only(cx: &mut gpui_kit::TestAppContext) {
        use nook_core::api::{Client, Token};
        let (r, cx) = root(cx);
        for w in [With::Natasha, With::Teacher] {
            crate::swap::tests::offline(&r, cx);
            r.update(cx, |r, cx| {
                let mut s = crate::lesson::Seat::default();
                s.tutor = "math".into();
                s.slides.push(Default::default());
                s.hand.open("1:a".into());
                r.classroom.seat = Some(s);
                r.ink_toggle(w, cx);
            });
            write(&r, w, 10., cx);
            let asks = r.update(cx, |r, cx| {
                let ink = r.ink_now(w, cx).unwrap();
                let (give, owner) = std::sync::mpsc::channel();
                let (url, task) = revoking_site(owner);
                r.api = Some(Arc::new(
                    Client::new(&url, Some(Token("fixture".into()))).unwrap(),
                ));
                match w {
                    With::Natasha => r.ask_with_ink("這步怎麼來".into(), ink, cx),
                    With::Teacher => {
                        assert!(r.hand_send("這步怎麼來".into(), false, None, Some(ink), cx))
                    }
                }
                // 板子換一個持有人，原本那個交給假後端放掉
                let key = r.ink_key(w).unwrap();
                let side = r.ink.boards.get_mut(&key).unwrap();
                give.send(std::mem::replace(&mut side.owner, Arc::new(())))
                    .unwrap();
                task
            });
            cx.run_until_parked();
            let asks = asks.join().unwrap();
            let board = |a: &serde_json::Value| match w {
                With::Natasha => a["context"].get("board").is_some_and(|b| !b.is_null()),
                With::Teacher => a.get("board").is_some_and(|b| !b.is_null()),
            };
            let pics = |a: &serde_json::Value| {
                a.get("attachment_ids")
                    .and_then(|p| p.as_array())
                    .map_or(0, Vec::len)
            };
            assert!(board(&asks[0]) && pics(&asks[0]) == 1, "第一次要帶板子");
            assert!(!board(&asks[1]) && pics(&asks[1]) == 0, "撤權後還帶著板子");
            assert_eq!(asks[0]["key"], asks[1]["key"]);
            r.update(cx, |r, _| r.drop_account());
        }
    }

    #[gpui_kit::test]
    fn board_sync_stopping_before_tick_keeps_scope(cx: &mut gpui_kit::TestAppContext) {
        use nook_core::api::{Client, Token};
        let (r, cx) = root(cx);
        for code in [4401, 4410, 1012] {
            let (site, server) = nook_core::ink_sync::closing_board(code, false);
            r.update(cx, |r, cx| {
                r.api = Some(Arc::new(
                    Client::new(&site, Some(Token("fixture".into()))).unwrap(),
                ));
                r.section = crate::Section::Media;
                r.natasha_open = true;
                r.ink_toggle(With::Natasha, cx);
            });
            write(&r, With::Natasha, 10., cx);
            let (old, (temp, photo)) = r.update(cx, |r, cx| {
                let w = With::Natasha;
                let held = r.ink_now(w, cx).unwrap();
                r.queue_board_questions(held.clone(), cx);
                let ids = (r.retry_failed_ink(cx), r.replace_failed_ink(cx));
                r.ink_sync(w, cx);
                server.join().unwrap();
                r.ink.sync.as_ref().unwrap().1.wait_for_board_close();
                r.ink_sync(w, cx);
                assert_eq!(held.live(), code == 1012);
                assert_eq!(r.ink.boards.contains_key(""), code == 1012);
                ids
            });
            // 等已排程的縮圖回來，仍在同一帳號時也不能把舊板圖放回去。
            cx.run_until_parked();
            r.update(cx, |r, _| {
                let pictures = &r.natasha.pictures;
                assert!(!pictures.contains_key(&old));
                assert!(!pictures.contains_key(&temp));
                assert!(matches!(pictures.get(&photo), Some(Seen::Here(_))));
                assert!(matches!(pictures.get(&99), Some(Seen::Here(_))));
                r.drop_account();
            });
        }
    }

    #[gpui_kit::test]
    fn board_sync_disconnect_and_revocation_scope(cx: &mut gpui_kit::TestAppContext) {
        use nook_core::api::{Client, Token};
        use std::time::{Duration, Instant};
        let (r, cx) = root(cx);
        for (code, w) in [
            (4410, With::Natasha),
            (4410, With::Teacher),
            (4401, With::Natasha),
            (1012, With::Natasha),
        ] {
            let (site, server) = nook_core::ink_sync::closing_board(code, w == With::Teacher);
            r.update(cx, |r, cx| {
                r.api = Some(std::sync::Arc::new(
                    Client::new(&site, Some(Token("fixture".into()))).unwrap(),
                ));
                r.section = crate::Section::Media;
                r.natasha_open = true;
                let mut s = crate::lesson::Seat::default();
                s.tutor = "math".into();
                s.slides.push(Default::default());
                s.hand.open("1:a".into());
                r.classroom.seat = Some(s);
                for who in [With::Natasha, With::Teacher] {
                    r.ink_toggle(who, cx);
                    r.ink_side(who).unwrap().board.update(cx, |b, _| {
                        b.pad.down(10., 10., 0, 400., common_pad::Tool::Pen);
                        b.pad.drag(60., 40., 16, 400.);
                        b.pad.up();
                    });
                }
                let natasha = r.ink_now(With::Natasha, cx).unwrap();
                let teacher = r.ink_now(With::Teacher, cx).unwrap();
                r.queue_board_questions(natasha.clone(), cx);
                let old = r.retry_failed_ink(cx);
                assert!(!r.natasha.pictures.contains_key(&old));
                let s = r.classroom.seat.as_mut().unwrap();
                s.hand.asking = true;
                assert!(r.hand_send("排隊".into(), false, None, Some(teacher.clone()), cx));
                r.classroom.seat.as_mut().unwrap().hand_retry =
                    Some(("重試".into(), Some(teacher.clone())));
                if w == With::Teacher {
                    r.section = crate::Section::Classroom;
                }
                r.ink_sync(w, cx);
                assert!(r.ink.sync.is_some());
                let start = Instant::now();
                while r.ink_tick(w, cx) {
                    if r.ink.sync.as_ref().unwrap().1.label().contains("重連") {
                        break;
                    }
                    assert!(start.elapsed() < Duration::from_secs(5));
                    std::thread::sleep(Duration::from_millis(5));
                }
                server.join().unwrap();
                assert_eq!(r.ink.sync.is_some(), code == 1012);
                for (who, spoken) in [(With::Natasha, natasha), (With::Teacher, teacher)] {
                    let key = r.ink_key(who).unwrap();
                    let kept = code == 1012 || (code == 4410 && w != who);
                    assert_eq!(r.ink.boards.contains_key(&key), kept);
                    if kept {
                        assert!(!r.ink.boards[&key].board.read(cx).pad.is_empty());
                    } else {
                        r.ink_toggle(who, cx);
                        r.ink_side(who).unwrap().board.update(cx, |b, _| {
                            b.pad.down(20., 20., 0, 400., common_pad::Tool::Pen);
                            b.pad.drag(70., 40., 16, 400.);
                            b.pad.up();
                        });
                    }
                    assert_eq!(spoken.live(), kept);
                    if !kept {
                        assert!(spoken.upload(r.api.as_ref().unwrap()).unwrap().is_none());
                    }
                    r.ink_with(who, Some(spoken), cx, |r, cx| {
                        assert_eq!(r.ink_now(who, cx).is_some(), kept, "聽寫晚回 {code} {key}");
                    });
                }
                r.check_board_questions(code == 1012 || (code == 4410 && w != With::Natasha), cx);
                let keep_teacher = code == 1012 || (code == 4410 && w != With::Teacher);
                let s = r.classroom.seat.as_mut().unwrap();
                let (q, ink) = s.hand_retry.as_ref().unwrap();
                assert_eq!(q, "重試");
                assert_eq!(ink.is_some(), keep_teacher);
                s.hand.asking = false;
                assert_eq!(s.hand.send_next().unwrap().0, "排隊");
                assert_eq!(s.hand.sending_ink().is_some(), keep_teacher);
                assert_eq!(s.hand.asks[0].pictures.len(), usize::from(keep_teacher));
                r.drop_account();
                assert!(r.ink.boards.is_empty() && r.ink.sync.is_none());
            });
        }
    }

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
    fn sends(r: &Entity<Root>, cx: &mut gpui_kit::VisualTestContext) -> Option<PendingInk> {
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

    /// 送板子跟打字一樣：按過「結束」、念稿關著時不開麥克風（當成按鈕就會開）
    fn types_only() {
        use nook_core::open_mic::{start, By, Now, Start};
        let by = crate::natasha::chat::BY.take().expect("問過要不要聽");
        assert!(by == By::Type);
        let on = Now {
            never: false,
            ended: false,
            voice: true,
            busy: false,
            playing: false,
            other: false,
        };
        assert_eq!(start(by, Now { ended: true, ..on }), Start::No);
        assert_eq!(start(by, Now { voice: false, ..on }), Start::No);
    }

    /// 「送給誰」和空著按 Enter：有新寫的才送、不用打字，麥克風不會因此打開
    #[gpui_kit::test]
    fn the_button_sends_the_board_once(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        crate::swap::tests::offline(&r, cx);
        r.update(cx, |r, cx| {
            r.section = crate::Section::Wiki;
            r.natasha_open = true;
            r.ink_toggle(With::Natasha, cx);
        });
        cx.run_until_parked();
        let press = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                r.update(cx, |r, cx| {
                    r.natasha_input(window, cx);
                    r.ink_send(With::Natasha, window, cx);
                    r.natasha_send(window, cx);
                    r.natasha_out()
                })
            })
        };
        let off = |off, cx: &mut gpui_kit::VisualTestContext| {
            r.update(cx, |r, cx| {
                let b = r.ink.boards[""].board.clone();
                b.update(cx, |b, _| b.carry.set_off(off));
            })
        };
        assert_eq!(press(cx), [], "還沒寫字");
        r.update(cx, |r, cx| {
            let b = r.ink.boards[""].board.clone();
            b.update(cx, |b, _| {
                b.pad.down(5., 5., 0, 400., common_pad::Tool::Pen)
            });
        });
        assert_eq!(press(cx), [], "第一筆還沒寫完");
        write(&r, With::Natasha, 10., cx);
        off(true, cx);
        assert_eq!(press(cx), [], "說了不帶");
        off(false, cx);
        r.update(cx, |r, _| r.natasha_open = false);
        assert_eq!(press(cx), [], "那一欄收起來了");
        r.update(cx, |r, _| r.natasha_open = true);
        let one = vec![(LOOK.to_string(), true)];
        assert_eq!(press(cx), one, "鈕和 Enter 接著按也只送一次");
        types_only();
        assert_eq!(press(cx), one, "還在傳");
        assert!(r.read_with(cx, |r, cx| !r.ink_fresh(With::Natasha, cx)));
        cx.run_until_parked();
        let fresh = r.read_with(cx, |r, cx| r.ink_fresh(With::Natasha, cx));
        assert!(fresh, "沒送成（沒連線）：放開，讓他再按");
        r.update(cx, |r, _| r.natasha_hears(true));
        press(cx);
        r.update(cx, |r, _| r.natasha_hears(false));
        let fresh = r.read_with(cx, |r, cx| r.ink_fresh(With::Natasha, cx));
        assert!(fresh, "聽寫中按了不送：那句已經帶著這塊");
        r.update(cx, |r, _| r.drop_account());
        assert_eq!(press(cx), [], "登出了");
    }

    /// 上課也一樣：只按那顆就送給老師，連按不會多送
    #[gpui_kit::test]
    fn the_button_asks_the_teacher_once(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        crate::swap::tests::offline(&r, cx);
        let w = With::Teacher;
        r.update(cx, |r, cx| {
            let mut s = crate::lesson::Seat::default();
            s.tutor = "math".into();
            s.slides.push(Default::default());
            s.hand.open("1:a".into());
            r.classroom.seat = Some(s);
            r.section = crate::Section::Classroom;
            r.ink_toggle(w, cx);
        });
        cx.run_until_parked();
        let press = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                r.update(cx, |r, cx| {
                    r.hand_prepare(window, cx);
                    r.ink_send(w, window, cx);
                    r.hand_send_input(window, cx);
                    let s = r.classroom.seat.as_ref().unwrap();
                    (s.hand.asks.iter())
                        .map(|a| (a.question.clone(), a.pictures.len()))
                        .collect::<Vec<_>>()
                })
            })
        };
        assert_eq!(press(cx), [], "還沒寫字");
        write(&r, w, 10., cx);
        let one = vec![(LOOK.to_string(), 1)];
        assert_eq!(press(cx), one);
        types_only();
        assert_eq!(press(cx), one, "還在傳");
        cx.run_until_parked();
        assert!(r.read_with(cx, |r, cx| r.ink_fresh(w, cx)), "沒送成：放開");
        let hears = |on, cx: &mut gpui_kit::VisualTestContext| {
            r.update(cx, |r, _| {
                r.classroom.seat.as_mut().unwrap().hand_hearing = on
            })
        };
        hears(true, cx);
        press(cx);
        hears(false, cx);
        let fresh = r.read_with(cx, |r, cx| r.ink_fresh(w, cx));
        assert!(fresh, "聽寫中按了不送：那句已經帶著這塊");
        // 還在傳就換到別位老師，又沒送成：回來那塊照樣放開
        press(cx);
        assert!(r.read_with(cx, |r, cx| !r.ink_fresh(w, cx)), "還在傳");
        let math = r.update(cx, |r, _| {
            let mut other = crate::lesson::Seat::default();
            other.tutor = "ai".into();
            r.classroom.seat.replace(other)
        });
        cx.run_until_parked();
        r.update(cx, |r, _| r.classroom.seat = math);
        assert!(
            r.read_with(cx, |r, cx| r.ink_fresh(w, cx)),
            "換了老師也放開"
        );
    }

    /// 放大的那塊跟著原本的規則收：欄收起、登出、換到別人那裡都不留在左邊
    #[gpui_kit::test]
    fn the_big_board_goes_away_with_its_column(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        crate::swap::tests::offline(&r, cx);
        r.update(cx, |r, cx| {
            r.section = crate::Section::Wiki;
            r.natasha_open = true;
            r.ink_toggle(With::Natasha, cx);
            r.ink.room = 800.;
            assert_eq!(r.ink_big(), None);
            r.ink.big = true;
            assert_eq!(r.ink_big(), Some(With::Natasha));
            assert!(r.ink.sync.is_none(), "放大不會自己開同步");
            r.ink.room = 200.;
            assert_eq!(r.ink_big(), None, "左邊太窄");
            r.ink.room = 800.;
            r.natasha_open = false;
            assert_eq!(r.ink_big(), None, "欄收起來");
            r.natasha_open = true;
            assert!(r.ink_shrink(cx) && !r.ink_shrink(cx), "Esc 只縮一次");
            r.ink.big = true;
            r.drop_account();
            assert_eq!(r.ink_big(), None, "登出");
        });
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
