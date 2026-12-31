//! 單字庫（#1276）：影音字幕點字存起來（card.rs）、自己的單字清單（page.rs）、照排程複習（review.rs）、單字的圖（pic.rs）、聽原句那幾秒（clip.rs）。
//! 存了什麼、還沒送的、複習到哪都在 nook_core::words（跟 Android 共用，斷網也能用）；這裡只管畫面和什麼時候送。

pub(crate) mod card;
mod clip;
mod page;
mod pic;
mod review;
pub(crate) mod tap;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::{
    deferred, div, prelude::*, rgb, AnyElement, Bounds, Context, Div, Entity, FontWeight,
    HighlightStyle, KeyDownEvent, Pixels, SharedString, StyledText, Subscription, TextLayout,
    UniformListScrollHandle, Window,
};
use nook_core::words::store::{Synced, View, Words};
use nook_core::words::{say, Draft, Sense};

use crate::theme::{px, tx, Tokens};
use crate::{ui, web, Root, Section};

/// 還有沒送成的，隔多久再送一次
const AGAIN: Duration = Duration::from_secs(20);
/// 下面那行「已加進單字庫」留多久
const TOAST: Duration = Duration::from_secs(6);
/// 有「復原」的多留一下：來得及發現按錯
const TOAST_UNDO: Duration = Duration::from_secs(10);

/// 寫意思的輸入框
type Own = (Entity<InputState>, Subscription);

#[derive(Default)]
pub(crate) struct Ui {
    pub(crate) card: Option<card::Card>,
    /// 按下時點在哪個字上，放開才用
    pub(crate) tap: Option<tap::Tap>,
    /// 這次畫面上每一句字幕的字畫在哪（畫之前清掉，所以在裡面的一定畫過了）
    pub(crate) lay: Rc<RefCell<HashMap<usize, TextLayout>>>,
    /// 小卡畫在哪：在裡面捲不關掉
    card_box: Rc<Cell<Bounds<Pixels>>>,
    /// 小卡的「重聽這句」念到這裡停（毫秒）
    pub(crate) stop_at: Option<i64>,
    seq: u64,
    toast: Option<Toast>,
    clip: Option<clip::Clip>,
    /// 哪一句（那句的字）聽不到、為什麼
    clip_err: Option<(String, SharedString)>,
    /// 正在送；送的途中又有新的，送完再送一次
    pushing: bool,
    /// 清單跟著變了，送完要再拿一次，今天的張數才對
    relist: bool,
    push_again: bool,
    /// 單字的圖，照網址記
    pics: HashMap<String, pic::Pic>,
    /// 例句、圖還在做：正在悄悄再拿一次清單
    peeking: bool,
    /// 正在拿清單、拿今天的牌
    listing: bool,
    /// 登入後拿過一次清單了（字幕的底線、分頁上的張數要用）
    asked: bool,
    dealing: bool,
    /// 上一次沒連上的原因
    err: Option<SharedString>,
    /// 單字庫頁看的是字表，不是我的單字
    pub(crate) dict: bool,
    search: Option<Own>,
    scroll: UniformListScrollHandle,
    width: Rc<Cell<f32>>,
    /// 打開來看的那張
    sel: Option<i64>,
    edit: Option<Edit>,
    /// 只聽原句的題目按了「看句子」
    peek: bool,
    /// 「再來 10 張」沒有牌了
    no_more: bool,
}

/// 正在改意思的那張
struct Edit {
    id: i64,
    picked: HashSet<usize>,
    own: Own,
}

struct Toast {
    seq: u64,
    text: SharedString,
    /// 復原用的 client_id
    undo: Option<String>,
}

/// 送什麼
#[derive(Clone, Copy, PartialEq)]
enum Go {
    /// 送完再拿清單
    List,
    /// 送完再拿今天的牌；Some 是做完了再多拿幾張
    Deal(Option<u32>),
}

pub(crate) fn book() -> Option<&'static Words> {
    Some(web::books()?.words())
}

impl Root {
    /// 選了字的小卡、單字庫的「改」開著（swap.rs）
    pub(crate) fn words_half(&self) -> bool {
        self.words.card.is_some() || self.words.edit.is_some()
    }

    /// 現在的清單、複習；沒登入是空的
    pub(crate) fn words_view(&self) -> Arc<View> {
        (self.api.as_ref().and(book())).map_or_else(Arc::default, Words::view)
    }

    /// 「還有 2 筆沒送」；都送了是 None
    pub(crate) fn words_held(&self) -> Option<String> {
        say::held(&self.words_view())
    }

    /// 登出、過期、換帳號：畫面上的全部收掉（本機的檔由 nook_core 一起清）
    pub(crate) fn words_reset(&mut self) {
        self.clip_stop();
        let seq = self.words.seq + 1;
        self.words = Ui {
            seq,
            ..Ui::default()
        };
    }

    /// 開 App：先拿一次清單；還有沒送成的，每 20 秒再送。正在看的那張例句、圖還在做，也隔一陣子再拿清單，離開就停
    pub(crate) fn words_start(&mut self, cx: &mut Context<Self>) {
        let mut beat = 0u32;
        cx.spawn(async move |this, cx| loop {
            beat = beat.wrapping_add(1);
            let on = this.update(cx, |r, cx| {
                if r.api.is_some() && !r.words.asked {
                    r.words_list(cx);
                } else if r.words_due(beat) {
                    r.words_again(cx);
                } else if r.words_view().waiting > 0 {
                    r.words_push(cx);
                }
            });
            if on.is_err() {
                return;
            }
            cx.background_executor().timer(AGAIN).await;
        })
        .detach();
    }

    /// 改了什麼就叫：背景照順序送
    fn words_push(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(w)) = (self.api.clone(), book()) else {
            return;
        };
        if self.words.pushing {
            self.words.push_again = true;
            return;
        }
        self.words.pushing = true;
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { w.push(&a) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                r.words.pushing = false;
                let more = std::mem::take(&mut r.words.push_again) && !got.halt;
                r.words.relist |= got.moved;
                let list = !got.halt && !more && std::mem::take(&mut r.words.relist);
                r.words_sent(got, cx);
                if more {
                    r.words_push(cx);
                } else if list {
                    r.words_list(cx);
                }
            });
        })
        .detach();
    }

    /// 悄悄再拿一次清單（先把沒送的送完）：畫面不寫在拿、不轉圈
    fn words_again(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(w)) = (self.api.clone(), book()) else {
            return;
        };
        if self.words.peeking || self.words.listing || self.words.dealing {
            return;
        }
        self.words.peeking = true;
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { w.sync(&a) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if r.same_api(&api) {
                    r.words.peeking = false;
                    r.words_sent(got, cx);
                }
            });
        })
        .detach();
    }

    /// 開頁、做完複習：拿清單；上次沒拿到的圖也再拿
    pub(crate) fn words_list(&mut self, cx: &mut Context<Self>) {
        (self.words.pics).retain(|_, p| !matches!(p, pic::Pic::Miss));
        self.words_go(Go::List, cx);
    }

    fn words_deal(&mut self, cx: &mut Context<Self>) {
        self.words_go(Go::Deal(None), cx);
    }

    fn words_go(&mut self, go: Go, cx: &mut Context<Self>) {
        let (Some(api), Some(w)) = (self.api.clone(), book()) else {
            return;
        };
        let key = match go {
            Go::List => "mine",
            Go::Deal(_) => "word-deck",
        };
        let n = self.wait(key, cx);
        match go {
            Go::List => (self.words.listing, self.words.asked) = (true, true),
            Go::Deal(_) => self.words.dealing = true,
        }
        self.words.err = None;
        self.words.no_more = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move {
                    match go {
                        Go::List => w.sync(&a),
                        Go::Deal(more) => w.deal(&a, more),
                    }
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest(key, n) {
                    return;
                }
                r.give_up(key);
                match go {
                    Go::List => r.words.listing = false,
                    Go::Deal(more) => {
                        r.words.dealing = false;
                        let v = r.words_view();
                        let none = (v.session.as_ref()).is_none_or(|s| s.cards.is_empty());
                        r.words.no_more = more.is_some() && !got.halt && none;
                    }
                }
                r.words_sent(got, cx);
            });
        })
        .detach();
    }

    fn words_sent(&mut self, got: Synced, cx: &mut Context<Self>) {
        self.words.err = got.err.map(SharedString::from);
        if got.login {
            self.expired();
        } else if let Some(why) = got.dropped.first() {
            self.words_toast(why.clone(), None, cx);
        }
        cx.notify();
    }

    /// 存一個字：先放進這台，背景再送
    pub(crate) fn words_put(&mut self, mut d: Draft, cx: &mut Context<Self>) {
        let (Some(api), Some(w)) = (self.api.clone(), book()) else {
            return;
        };
        if let Some(l) = &d.body.line {
            if let Some(v) = &l.video_id {
                (d.title, d.audio_url) = self.media_line_from(v);
            }
        }
        let word = d.body.word.clone();
        let mean = d.body.zh.is_some() || !d.body.sense_ids.is_empty();
        let Some(got) = w.save(&api, d) else {
            return;
        };
        let (say, undo) = say::stored(&word, got, mean);
        self.words_toast(say, undo, cx);
        self.words_push(cx);
    }

    /// 改這台的、再送
    fn words_do(
        &mut self,
        f: impl FnOnce(&Words, &nook_core::api::Client),
        cx: &mut Context<Self>,
    ) {
        if let (Some(api), Some(w)) = (self.api.clone(), book()) {
            f(w, &api);
            self.words_push(cx);
        }
        cx.notify();
    }

    fn words_toast(
        &mut self,
        text: impl Into<SharedString>,
        undo: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.words.seq += 1;
        let seq = self.words.seq;
        self.words.toast = Some(Toast {
            seq,
            text: text.into(),
            undo,
        });
        cx.notify();
        let stay = if self.words.toast.as_ref().is_some_and(|t| t.undo.is_some()) {
            TOAST_UNDO
        } else {
            TOAST
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(stay).await;
            let _ = this.update(cx, |r, cx| {
                if r.words.toast.as_ref().is_some_and(|t| t.seq == seq) {
                    r.words.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 整張從單字庫拿掉；下面那行可以復原
    pub(super) fn words_take(&mut self, id: i64, cx: &mut Context<Self>) {
        let (Some(api), Some(w)) = (self.api.clone(), book()) else {
            return;
        };
        if self.words.sel == Some(id) {
            self.words_pick(None, cx);
        }
        if let Some((i, undo)) = w.take(&api, id) {
            self.words_toast(say::taken(&i), Some(undo), cx);
            self.words_push(cx);
        }
    }

    /// 剛存的收回、剛拿掉的放回來
    fn words_undo_save(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.words.toast.as_mut().and_then(|t| t.undo.take()) else {
            return;
        };
        let mut back = false;
        self.words_do(|w, api| back = w.unsave(api, &id), cx);
        self.words_toast(say::undone(back), None, cx);
    }

    /// 單獨念一個字；跟 Wiki、聽力教材同一個喇叭
    fn words_say(&mut self, link: String, cx: &mut Context<Self>) {
        self.media_pause();
        self.wiki_play(link, cx);
    }

    /// 切到單字庫（Wiki 每日複習的「單字還有 N 張」）
    pub(crate) fn words_open(&mut self, cx: &mut Context<Self>) {
        self.stop_player(cx);
        self.go(Section::Media, cx);
        self.words.dict = false;
        self.study_go(crate::study::Tab::Vocab, cx);
    }

    /// 小卡、複習的鍵；用掉了回 true。正在打字時字照打
    pub(crate) fn words_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &ev.keystroke.modifiers;
        if !self.whats_new.is_empty()
            || (self.section != Section::Media && self.words.card.is_none())
            || m.control
            || m.alt
            || m.platform
            || m.function
        {
            return false;
        }
        self.card_key(ev, window, cx)
            || (self.section == Section::Media && self.review_key(ev, window, cx))
    }

    /// 浮在最上面的：小卡、下面那行「已加進單字庫」
    pub(crate) fn words_float(
        &self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // 沒送成的別說得像存好了
        let held = (self.words.err.as_ref()).and(self.words_held());
        let toast = self.words.toast.as_ref().map(|x| {
            let row = div()
                .occlude()
                .flex()
                .items_center()
                .gap(px(12.))
                .max_w(px(480.))
                .px(px(16.))
                .py(px(10.))
                .rounded(px(ui::CARD_R))
                .border_1()
                .border_color(rgb(t.line))
                .bg(rgb(t.card))
                .shadow_lg()
                .child(
                    div()
                        .min_w_0()
                        .child(x.text.clone())
                        .children(held.map(|h| small(format!("{h}，記在這台，會自己再送"), t))),
                )
                .children(x.undo.as_ref().map(|_| {
                    Button::new("words-undo")
                        .secondary()
                        .xsmall()
                        .label("復原")
                        .on_click(cx.listener(|r, _, _, cx| r.words_undo_save(cx)))
                }));
            deferred(
                div()
                    .absolute()
                    .bottom(px(24.))
                    .left_0()
                    .w_full()
                    .px(px(16.))
                    .flex()
                    .justify_center()
                    .child(row),
            )
            .into_any_element()
        });
        (self.card_view(t, window, cx).into_iter())
            .chain(toast)
            .collect()
    }

    /// 給 Natasha 看的：我的單字，或複習中的那張（還沒翻面的不說意思）
    pub(crate) fn words_seen(&self) -> Vec<String> {
        self.words_view().seen()
    }
}

/// 專業領域的小標：「電腦」
fn tag(s: &str, t: &Tokens) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .rounded(px(4.))
        .bg(ui::tint(t.accent, 0x1f))
        .text_size(tx(11.))
        .line_height(tx(18.))
        .text_color(rgb(t.accent))
        .child(s.to_owned())
}

/// 我的單字的意思，專業領域的前面帶小標；還沒有的寫 `none`
fn means(v: &[(Option<&str>, &str)], none: &'static str, t: &Tokens) -> Div {
    let d = div().flex().flex_wrap().items_center().gap(px(6.));
    if v.is_empty() {
        return d.text_color(rgb(t.muted)).child(none);
    }
    let last = v.len() - 1;
    d.children(v.iter().enumerate().flat_map(|(k, (f, zh))| {
        let end = if k < last { "；" } else { "" };
        let zh = div().min_w_0().child(format!("{zh}{end}"));
        [f.map(|f| tag(f, t)), Some(zh)].into_iter().flatten()
    }))
}

/// 一個字的意思，點了選、再點不選。`on` 收點了第幾個
fn senses(
    id: &'static str,
    list: &[Sense],
    picked: &HashSet<usize>,
    t: &Tokens,
    cx: &mut Context<Root>,
    on: impl Fn(&mut Root, usize, &mut Context<Root>) + Clone + 'static,
) -> Div {
    let rows = list.iter().enumerate().map(|(i, s)| {
        let (sel, on) = (picked.contains(&i), on.clone());
        div()
            .id((id, i))
            .flex()
            .items_start()
            .gap(px(8.))
            .px(px(8.))
            .py(px(6.))
            .rounded(px(ui::R_IN))
            .cursor_pointer()
            .when(sel, |d| d.bg(ui::tint(t.accent, 0x1f)))
            .when(!sel, |d| d.hover(|d| d.bg(rgb(t.hover))))
            .on_click(cx.listener(move |r, _, _, cx| {
                on(r, i, cx);
                cx.notify();
            }))
            .child(
                div()
                    .mt(px(3.))
                    .size(px(16.))
                    .flex_none()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(if sel { t.accent } else { t.muted }))
                    .when(sel, |d| {
                        d.bg(rgb(t.accent)).child(
                            Icon::new(IconName::Check)
                                .size(px(14.))
                                .text_color(rgb(t.bg)),
                        )
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        (div().flex().items_start().gap(px(6.)))
                            .children(s.tag().map(|f| tag(f, t).mt(px(2.))))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(tx(15.))
                                    .line_height(tx(22.))
                                    .child(s.say()),
                            ),
                    )
                    .child(small(s.label(), t)),
            )
    });
    div().flex().flex_col().gap(px(2.)).children(rows)
}

/// 點了第 `i` 個意思
fn toggle(set: &mut HashSet<usize>, i: usize) {
    if !set.remove(&i) {
        set.insert(i);
    }
}

fn small(s: impl Into<SharedString>, t: &Tokens) -> Div {
    div()
        .text_size(tx(12.))
        .line_height(tx(18.))
        .text_color(rgb(t.muted))
        .child(s.into())
}

/// 一句話，要考的那個字粗體、主色
fn sentence(text: &str, at: Option<Range<usize>>, t: &Tokens) -> StyledText {
    StyledText::new(text.to_owned()).with_highlights(at.map(|r| {
        let s = HighlightStyle {
            color: Some(rgb(t.accent).into()),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..HighlightStyle::default()
        };
        (r, s)
    }))
}
