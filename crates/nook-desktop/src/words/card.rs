//! 字幕小卡：點正在播那句的字（或拖一段）就暫停、在字旁邊出意思，按一下存進單字庫，關掉接著播。
//! 別句照舊是跳過去播；右鍵任何一句的字直接存。聽寫、填空、廣告句不出。
//! Natasha 的回答、單字庫的例句點字也用同一張（tap.rs）。存過的字在這裡改意思、從單字庫拿掉。

use std::collections::HashSet;
use std::ops::Range;
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::{
    anchored, canvas, deferred, div, point, prelude::*, rgb, Anchor, AnyElement, ClickEvent,
    ClipboardItem, Context, DispatchPhase, Div, FontWeight, HighlightStyle, KeyDownEvent,
    MouseDownEvent, Pixels, Point, ScrollEvent, SharedString, UnderlineStyle, Window,
};
use nook_core::api::ApiError;
use nook_core::media::Cue;
use nook_core::words::store::Look as Looked;
use nook_core::words::text::{Known, Pick, Spot};
use nook_core::words::{say, sound as say_link, Draft, Item, Lookup, NewLine, Said};

use super::{senses, sentence, small, toggle, Own};
use crate::theme::{px, tx, Tokens};
use crate::{ui, Root, Section};

/// 小卡多寬；字和卡之間、卡和視窗邊
const W: f32 = 348.;
const GAP: f32 = 8.;
const EDGE: f32 = 12.;
/// 字下面放得下這麼高就放下面，不然看上面有沒有比較空
const ROOM: f32 = 400.;
const MAX_H: f32 = 520.;
/// 停在這個字這麼久才去查：按著方向鍵一路過去的不查
const REST: Duration = Duration::from_millis(120);
/// 比平常久就說一聲
const SLOW: Duration = Duration::from_secs(8);
/// 後端的字典還在準備（約一分鐘）：隔這麼久再問、最多問幾次
const SOON: Duration = Duration::from_secs(8);
const SOON_MAX: u32 = 20;
/// 小卡裡左右各露出幾個旁邊的字
const NEAR: usize = 3;

/// 從哪裡來的
#[derive(Clone)]
pub(crate) enum Src {
    /// 影音的第 `i` 句
    Cue {
        i: usize,
        vid: String,
        cue: Cue,
        zh: Option<String>,
    },
    /// Natasha 的回答、單字庫的例句裡點的（tap.rs）
    Said {
        /// 在哪一頁點的：換頁就收掉
        home: Section,
        /// 那句；點到夾在中文裡的字時就是那幾個字
        text: String,
        spot: Spot,
        said: Said,
    },
    /// 字表的一個字（沒有句子）
    Word,
}

enum Look {
    Wait,
    /// 查了一陣子還沒回來
    Slow,
    Ok,
    /// 字典還在準備，好了自己換上
    Soon,
    /// 沒查到：為什麼
    Miss(SharedString),
}

pub(crate) struct Card {
    src: Src,
    /// 選了那句的哪幾個字
    pick: Option<Pick>,
    /// 沒有句子可以對的時候放在哪（點的地方）
    at: Point<Pixels>,
    /// 選的字
    text: String,
    /// 查到的幾種（單字、片語），第一個是建議存的
    looks: Vec<Lookup>,
    sel: usize,
    picked: HashSet<usize>,
    own: Own,
    look: Look,
    /// 第幾次查：慢回來的舊的不放
    n: u64,
    /// 是這張卡叫停的，關掉要接著播
    resume: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Act {
    Step(i32),
    Grow(i32),
    Save,
    Replay,
    Ask,
    Close,
    /// 照影音原本的播放／暫停；接著要不要播他自己決定了
    Play,
}

/// 小卡開著時的鍵。`typing`：正在寫意思，只有 Esc 算
fn act(key: &str, shift: bool, typing: bool) -> Option<Act> {
    Some(match (key, shift, typing) {
        ("escape", ..) => Act::Close,
        (_, _, true) => return None,
        ("left", false, _) => Act::Step(-1),
        ("right", false, _) => Act::Step(1),
        ("left", true, _) => Act::Grow(-1),
        ("right", true, _) => Act::Grow(1),
        ("s" | "enter", false, _) => Act::Save,
        ("r", false, _) => Act::Replay,
        ("e", false, _) => Act::Ask,
        ("space", false, _) => Act::Play,
        _ => return None,
    })
}

/// 按下、放開各在第幾個位元組 → 選了哪幾個字
fn dragged(text: &str, a: usize, b: usize) -> Option<Pick> {
    if a == b {
        return Pick::at(text, a);
    }
    Pick::span(text, a.min(b)..a.max(b))
}

/// 一句字幕的字要怎麼標：已經存的畫底線，小卡選著的加底色
pub(crate) fn marks(
    known: &Known,
    text: &str,
    picked: Option<Range<usize>>,
    accent: u32,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let line = HighlightStyle {
        underline: Some(UnderlineStyle {
            thickness: px(1.5),
            color: Some(rgb(accent).into()),
            wavy: false,
        }),
        ..HighlightStyle::default()
    };
    let saved = known.hits(text).into_iter().map(|(r, _)| (r, line));
    let on = picked.map(|r| {
        let bg = HighlightStyle {
            background_color: Some(ui::tint(accent, 0x59).into()),
            ..HighlightStyle::default()
        };
        (r, bg)
    });
    gpui_kit::combine_highlights(saved, on).collect()
}

impl Root {
    /// 點了第 `i` 句：正在播的那句、點在字上，出小卡。回 false 就照舊跳過去播
    pub(crate) fn card_click(
        &mut self,
        i: usize,
        ev: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let open = self.words.card.is_some();
        if self.media_cur() != Some(i) {
            self.card_close(cx);
            return false;
        }
        let Some(src) = self.cue_src(i) else {
            return false;
        };
        let at = ev.position();
        let Src::Cue { cue, .. } = &src else {
            return false;
        };
        match (self.byte_at(i, at)).and_then(|b| Pick::at(&cue.text, b)) {
            Some(p) => self.card_open(src, Some(p), at, window, cx),
            // 點空白：開著的先關，沒開的照舊從句首播
            None if open => self.card_close(cx),
            None => return false,
        }
        true
    }

    /// 拖選了一段（或點兩下）：同一句裡、不太長就出小卡。回 false 出原本那顆「講解」
    pub(crate) fn card_drag(
        &mut self,
        from: Point<Pixels>,
        to: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let row = |p: Point<Pixels>| {
            (self.words.lay.borrow().iter())
                .find(|(_, l)| l.bounds().contains(&p))
                .map(|(i, l)| (*i, l.index_for_position(p).unwrap_or_else(|ix| ix)))
        };
        let (Some((i, a)), Some((j, b))) = (row(from), row(to)) else {
            return false;
        };
        let Some(src) = self.cue_src(i).filter(|_| i == j) else {
            return false;
        };
        let Src::Cue { cue, .. } = &src else {
            return false;
        };
        let Some(p) = dragged(&cue.text, a, b) else {
            return false;
        };
        self.card_open(src, Some(p), to, window, cx);
        true
    }

    /// 右鍵一句裡的字：不開卡，直接存
    pub(crate) fn card_right(&mut self, i: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(src) = self.cue_src(i) else { return };
        let Src::Cue { cue, .. } = &src else { return };
        let Some(p) = self.byte_at(i, at).and_then(|b| Pick::at(&cue.text, b)) else {
            return;
        };
        let text = p.text(&cue.text);
        let d = Draft::unsure(&text, self.look_here(&text), "", src.line(Some(&p)));
        self.words.card = None;
        self.words_put(d, cx);
    }

    /// 字表、空白時的範例：點一個字
    pub(crate) fn card_word(
        &mut self,
        word: String,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.card_put(Src::Word, None, word, at, window, cx);
    }

    /// 字表的「＋」：不開卡，直接存
    pub(crate) fn words_add(&mut self, word: String, cx: &mut Context<Self>) {
        let d = Draft::unsure(&word, self.look_here(&word), "", None);
        self.words_put(d, cx);
    }

    /// 正在播的那句第一個字（W 鍵）
    fn card_first(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(src) = self.media_cur().and_then(|i| self.cue_src(i)) else {
            return false;
        };
        let Src::Cue { cue, .. } = &src else {
            return false;
        };
        let Some(p) = Pick::first(&cue.text) else {
            return false;
        };
        let mid = window.viewport_size();
        let at = point(mid.width / 2., mid.height / 2.);
        self.card_open(src, Some(p), at, window, cx);
        true
    }

    fn cue_src(&self, i: usize) -> Option<Src> {
        let (vid, cue, zh) = self.media_cue(i)?;
        Some(Src::Cue { i, vid, cue, zh })
    }

    /// 這個位置是第 `i` 句的第幾個位元組；不在字上是 None
    fn byte_at(&self, i: usize, at: Point<Pixels>) -> Option<usize> {
        self.words.lay.borrow().get(&i)?.index_for_position(at).ok()
    }

    fn look_here(&self, text: &str) -> Lookup {
        let v = self.words_view();
        Lookup::here(text, &v.items, self.media.study.dict())
    }

    pub(super) fn card_open(
        &mut self,
        src: Src,
        pick: Option<Pick>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(line), Some(p)) = (src.text(), &pick) else {
            return;
        };
        let text = p.text(line);
        // 點兩下、拖回原本那個字：同一張就不重來
        let same = |c: &Card| {
            c.pick == pick
                && matches!((&c.src, &src), (Src::Cue { i, vid, .. }, Src::Cue { i: j, vid: w, .. }) if i == j && vid == w)
        };
        if !self.words.card.as_ref().is_some_and(same) {
            self.card_put(src, pick, text, at, window, cx);
        }
    }

    fn card_put(
        &mut self,
        src: Src,
        pick: Option<Pick>,
        text: String,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_pick = None;
        self.words.stop_at = None;
        let resume = self.media_loud() || self.words.card.as_ref().is_some_and(|c| c.resume);
        self.media_pause();
        self.words_want_dict(cx);
        let had = self.words_view().has(&self.look_here(&text).word).is_some();
        let hint = if had { say::REWRITE } else { say::WRITE };
        let q = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let sub = cx.subscribe_in(&q, window, |r, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::PressEnter { .. } => r.card_save(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        self.words.card = Some(Card {
            src,
            pick,
            at,
            text,
            looks: Vec::new(),
            sel: 0,
            picked: HashSet::new(),
            own: (q, sub),
            look: Look::Wait,
            n: 0,
            resume,
        });
        // 鍵盤接回這裡：剛才可能在別的輸入框
        window.focus(&self.focus, cx);
        self.card_look(cx);
    }

    /// 換了字：先放這台知道的，背景去查
    fn card_look(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(text) = self.words.card.as_ref().map(|c| c.text.clone()) else {
            return;
        };
        let here = self.look_here(&text);
        self.words.seq += 1;
        let n = self.words.seq;
        let (Some(api), Some(c)) = (self.api.clone(), self.words.card.as_mut()) else {
            return;
        };
        c.looks = vec![here];
        c.look = Look::Wait;
        c.n = n;
        let src = c.src.clone();
        self.card_choose(0);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW).await;
            let _ = this.update(cx, |r, cx| {
                if let Some(c) = r.words.card.as_mut().filter(|c| c.n == n) {
                    if matches!(c.look, Look::Wait) {
                        c.look = Look::Slow;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let mut rest = REST;
            for _ in 0..SOON_MAX {
                cx.background_executor().timer(rest).await;
                let on = this.update(cx, |r, _| r.words.card.as_ref().is_some_and(|c| c.n == n));
                if !on.unwrap_or(false) {
                    return;
                }
                let (a, text, src) = (api.clone(), text.clone(), src.clone());
                let got = (cx.background_executor())
                    .spawn(async move { look(&a, &text, &src) })
                    .await;
                let again = this.update(cx, |r, cx| r.same_api(&api) && r.card_got(n, got, cx));
                if !again.unwrap_or(false) {
                    return;
                }
                rest = SOON;
            }
            let _ = this.update(cx, |r, cx| {
                if let Some(c) = r.words.card.as_mut().filter(|c| c.n == n) {
                    c.look = Look::Miss(say::NOT_SOON.into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 查回來了；字典還在準備、要再問的回 true
    fn card_got(&mut self, n: u64, got: Result<Looked, ApiError>, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.words.card.as_mut().filter(|c| c.n == n) else {
            return false;
        };
        cx.notify();
        match got {
            // 這台存的字表有意思就先留著，不拿空的蓋掉
            Ok(v) if v.soon => {
                let bare = c.looks.iter().all(|l| l.senses.is_empty());
                if bare && matches!(c.look, Look::Wait | Look::Slow) {
                    c.looks = v.words;
                    self.card_choose(0);
                }
                if let Some(c) = self.words.card.as_mut() {
                    c.look = Look::Soon;
                }
                return true;
            }
            Ok(v) => {
                // 等字典時點過別種（單字、片語）的，不換掉
                let k = match c.look {
                    Look::Soon if c.sel < v.words.len() => c.sel,
                    _ => 0,
                };
                c.looks = v.words;
                c.look = Look::Ok;
                self.card_choose(k);
            }
            Err(ApiError::Unauthorized) => self.expired(),
            Err(e) => {
                c.look = Look::Miss(say::miss(&e).into());
            }
        }
        false
    }

    /// 換成查到的第 `k` 種（單字 ⇄ 片語）；句子裡標的範圍跟著換，存過的字先勾好現在用的意思
    fn card_choose(&mut self, k: usize) {
        let v = self.words_view();
        let Some(c) = self.words.card.as_mut() else {
            return;
        };
        let Some(l) = c.looks.get(k) else { return };
        if let (Some(line), Some(r)) = (c.src.text(), l.range) {
            if let Some(p) = Pick::at_chars(line, r) {
                c.pick = Some(p);
            }
        }
        c.sel = k;
        c.picked = (v.has(&l.word)).map_or_else(HashSet::new, |i| i.using(&l.senses));
    }

    fn card_move(&mut self, f: impl FnOnce(&Pick, &str) -> Pick, cx: &mut Context<Self>) {
        let Some(c) = self.words.card.as_mut() else {
            return;
        };
        let (Some(line), Some(p)) = (c.src.text(), &c.pick) else {
            return;
        };
        let new = f(p, line);
        if new != *p {
            c.text = new.text(line);
            c.pick = Some(new);
            self.card_look(cx);
        }
    }

    /// 關掉；是它叫停的就接著播
    pub(crate) fn card_close(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.words.card.take() else {
            return;
        };
        self.words.stop_at = None;
        cx.notify();
        if c.resume && !self.media_loud() {
            self.media_play();
        }
    }

    /// 換頁、換練習方式、換一集：收掉，不接著播
    pub(crate) fn card_drop(&mut self) {
        self.words.card = None;
        self.words.stop_at = None;
    }

    /// 小卡指的那句還在不在畫面上（換了練習方式、換集、開了教材就收掉）
    pub(crate) fn card_check(&mut self) {
        let gone = match self.words.card.as_ref().map(|c| &c.src) {
            Some(Src::Cue { i, vid, .. }) => {
                self.section != Section::Media || self.media_cue(*i).is_none_or(|(v, ..)| v != *vid)
            }
            Some(Src::Said { home, .. }) => self.section != *home,
            Some(Src::Word) => self.section != Section::Media || self.player_on(),
            None => false,
        };
        if gone {
            self.card_drop();
        }
    }

    fn card_save(&mut self, cx: &mut Context<Self>) {
        let v = self.words_view();
        let Some(c) = self.words.card.as_ref() else {
            return;
        };
        let zh = c.own.0.read(cx).value().to_string();
        let Some(look) = c.looks.get(c.sel).cloned() else {
            return;
        };
        let text = if c.sel == 0 { &c.text } else { &look.word }.clone();
        let (line, sure) = (c.src.line(c.pick.as_ref()), matches!(c.look, Look::Ok));
        let mine = v.has(&look.word);
        let Some(d) = Draft::card(look, mine, &c.picked, &zh, line, sure, &text) else {
            return;
        };
        self.card_close(cx);
        self.words_put(d, cx);
    }

    /// 重聽這句，念完停
    fn card_replay(&mut self) {
        let Some(Src::Cue { cue, .. }) = self.words.card.as_ref().map(|c| &c.src) else {
            return;
        };
        let (from, to) = (cue.start_ms, cue.end_ms());
        self.play_from(from);
        self.words.stop_at = Some(to);
    }

    /// 請 Natasha 講這個字在這句裡的意思；影音停著等她
    fn card_ask(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.words.card.take() else {
            return;
        };
        self.words.stop_at = None;
        self.media_pause();
        let ask = say::ask(&c.text, c.src.line_text());
        self.natasha_ask(ask, cx);
    }

    pub(super) fn card_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (key, shift) = (ev.keystroke.key.as_str(), ev.keystroke.modifiers.shift);
        let typing = ui::typing(window);
        if self.words.card.is_none() {
            return key == "w" && !shift && !typing && self.card_first(window, cx);
        }
        let Some(a) = act(key, shift, typing) else {
            return false;
        };
        match a {
            Act::Step(by) => self.card_move(|p, _| p.step(by), cx),
            Act::Grow(by) => self.card_move(|p, text| p.grow(text, by), cx),
            Act::Save => self.card_save(cx),
            Act::Replay => self.card_replay(),
            Act::Ask => self.card_ask(cx),
            Act::Close => self.card_close(cx),
            Act::Play => {
                self.words.stop_at = None;
                if let Some(c) = self.words.card.as_mut() {
                    c.resume = false;
                }
                return false;
            }
        }
        cx.notify();
        true
    }

    /// 在小卡指的那句裡按下：不關，等放開換成那個字
    fn card_same_line(&self, at: Point<Pixels>) -> bool {
        let Some(Src::Cue { i, .. }) = self.words.card.as_ref().map(|c| &c.src) else {
            return false;
        };
        (self.words.lay.borrow().get(i)).is_some_and(|l| l.bounds().contains(&at))
    }

    /// 小卡指的那幾個字：左上角和一行多高
    fn card_anchor(&self, c: &Card) -> (Point<Pixels>, Pixels) {
        let lay = self.words.lay.borrow();
        let hit = match (&c.src, &c.pick) {
            (Src::Cue { i, .. }, Some(p)) => (lay.get(i))
                .and_then(|l| Some((l.position_for_index(p.range().start)?, l.line_height()))),
            _ => None,
        };
        hit.unwrap_or((c.at, px(16.)))
    }

    pub(super) fn card_view(
        &self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let c = self.words.card.as_ref()?;
        let (at, lh) = self.card_anchor(c);
        let vh = window.viewport_size().height;
        let below = vh - at.y - lh - px(GAP + EDGE);
        let above = at.y - px(GAP + EDGE);
        let down = below >= px(ROOM) || below >= above;
        let room = if down { below } else { above };
        let (anchor, y) = match down {
            true => (Anchor::TopLeft, at.y + lh + px(GAP)),
            false => (Anchor::BottomLeft, at.y - px(GAP)),
        };
        let w = px(W).min(window.viewport_size().width - px(EDGE * 2.));
        let me = cx.entity().downgrade();
        let spot = self.words.card_box.clone();
        let own = spot.clone();
        let body = div()
            .occlude()
            .relative()
            .w(w)
            .max_h(room.min(px(MAX_H)))
            .flex()
            .flex_col()
            .rounded(px(ui::CARD_R))
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.card))
            .text_color(rgb(t.fg))
            .text_size(tx(14.))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|r, e: &MouseDownEvent, _, cx| {
                if !r.card_same_line(e.position) {
                    r.card_close(cx);
                }
            }))
            .child(
                canvas(
                    move |b, _, _| spot.set(b),
                    move |_, _, window, _| {
                        // 捲到別處，字就不在這裡了；在卡裡捲不算
                        window.on_mouse_event(move |e: &ScrollEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture && !own.get().contains(&e.position) {
                                let _ = me.update(cx, |r, cx| r.card_close(cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(self.card_body(c, t, cx))
            .keep_text_selection("word-card");
        let el = deferred(
            anchored()
                .anchor(anchor)
                .position(point(at.x, y))
                .snap_to_window_with_margin(px(EDGE))
                .child(body),
        );
        Some(el.into_any_element())
    }

    fn card_body(&self, c: &Card, t: &Tokens, cx: &mut Context<Self>) -> Vec<Div> {
        let v = self.words_view();
        let Some(l) = c.looks.get(c.sel) else {
            return Vec::new();
        };
        let item = v.has(&l.word);
        let sound = say_link(&l.word);
        let say_err = (self.wiki.say_err.as_ref())
            .filter(|(x, _)| sound.as_ref() == Some(x))
            .map(|(_, e)| small(e.clone(), t));
        let about = l.about();
        let copy = l.word.clone();
        let head = div()
            .flex()
            .items_start()
            .gap(px(4.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(tx(20.))
                            .line_height(tx(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(l.word.clone()),
                    )
                    .when(!about.is_empty(), |d| d.child(small(about, t))),
            )
            .children(sound.map(|link| {
                Button::new("card-say")
                    .ghost()
                    .small()
                    .icon(Lucide::Volume2)
                    .tooltip("聽發音")
                    .accessibility_label("聽發音")
                    .on_click(cx.listener(move |r, _, _, cx| r.words_say(link.clone(), cx)))
            }))
            .child(
                Button::new("card-copy")
                    .ghost()
                    .small()
                    .icon(IconName::Copy)
                    .tooltip("複製這個字")
                    .accessibility_label("複製這個字")
                    .on_click(cx.listener(move |r, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        r.words_toast("複製了", None, cx);
                    })),
            )
            .child(
                Button::new("card-close")
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .tooltip("關掉（Esc）")
                    .accessibility_label("關掉")
                    .on_click(cx.listener(|r, _, _, cx| r.card_close(cx))),
            );
        // 查到好幾種（單字、片語）
        let kinds = (c.looks.len() > 1).then(|| {
            (div().flex().flex_wrap().gap(px(4.))).children(c.looks.iter().enumerate().map(
                |(k, l)| {
                    ui::chip(
                        ("card-kind", k),
                        l.word.replace(' ', "\u{a0}"),
                        k == c.sel,
                        t,
                    )
                    .on_click(cx.listener(move |r, _, _, cx| {
                        r.card_choose(k);
                        cx.notify();
                    }))
                },
            ))
        });
        let miss = match &c.look {
            Look::Miss(why) => Some(small(why.clone(), t)),
            Look::Wait if l.senses.is_empty() => Some(ui::bones(2).py(px(6.))),
            Look::Slow if l.senses.is_empty() => Some(small(say::SLOW, t)),
            Look::Soon if l.senses.is_empty() => Some(small(say::SOON, t)),
            Look::Ok if l.senses.is_empty() => Some(small(say::NO_SENSE, t)),
            _ => None,
        };
        let list = senses("card-sense", &l.senses, &c.picked, t, cx, |r, i, _| {
            if let Some(c) = r.words.card.as_mut() {
                toggle(&mut c.picked, i);
            }
        });
        let middle = div().flex_1().min_h_0().px(px(8.)).child(
            div()
                .id("card-scroll")
                .size_full()
                .overflow_y_scroll()
                .px(px(8.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(self.card_near(c, t, cx))
                .children(kinds)
                .children(miss)
                .children(item.and_then(|i| i.now(&l.senses)).map(|s| small(s, t)))
                .child(list.mx(px(-8.)))
                .child(Input::new(&c.own.0).small().cleanable(true))
                .children(item.map(|i| self.card_more(c, i, t, cx))),
        );
        let has = c.saved(&v);
        let own = c.own.0.read(cx).value();
        let mean = item.map_or(!c.picked.is_empty() || !own.trim().is_empty(), |i| {
            i.changed(&l.senses, &c.picked, &own)
        });
        let had = item.map(|i| {
            let id = i.id;
            (div().flex().items_center().gap(px(8.)))
                .child(small(i.had(), t).flex_1().min_w_0())
                .child(
                    Button::new("card-take")
                        .ghost()
                        .xsmall()
                        .label(say::TAKE)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.card_close(cx);
                            r.words_take(id, cx);
                        })),
                )
        });
        let label = say::save_label(item.is_some(), has, mean);
        let cue = matches!(c.src, Src::Cue { .. });
        let foot = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .children(label.map(|label| {
                Button::new("card-save")
                    .primary()
                    .small()
                    .label(label)
                    .tooltip("S 或 Enter")
                    .on_click(cx.listener(|r, _, _, cx| r.card_save(cx)))
            }))
            .when(cue, |d| {
                d.child(
                    Button::new("card-replay")
                        .ghost()
                        .small()
                        .label("重聽這句")
                        .child(ui::key("R", t))
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.card_replay();
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("card-ask")
                    .ghost()
                    .small()
                    .label("講解")
                    .child(ui::key("E", t))
                    .on_click(cx.listener(|r, _, _, cx| r.card_ask(cx))),
            );
        vec![
            (div().flex_none().px(px(16.)).pt(px(12.)).pb(px(8.)))
                .child(head)
                .children(say_err),
            middle,
            (div().flex_none().flex().flex_col().gap(px(8.)))
                .px(px(16.))
                .pt(px(10.))
                .pb(px(12.))
                .children(had)
                .child(foot),
        ]
    }

    /// 存過的字：圖和別的句子（正在看的那句不再列）
    fn card_more(&self, c: &Card, i: &Item, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let at = c.src.line(c.pick.as_ref());
        let lines = i.others(at.as_ref()).into_iter().map(|l| {
            (div().flex().flex_col().gap(px(2.)))
                .child(
                    (div().text_size(tx(14.)).line_height(tx(21.))).child(sentence(
                        &l.text,
                        l.at(),
                        t,
                    )),
                )
                .children(l.zh.clone().map(|z| small(z, t)))
                .children(l.source().map(|s| small(s, t)))
        });
        (div().flex().flex_col().gap(px(8.)))
            .children(self.words_pic(i, W - 32., true, t, cx))
            .children(lines)
            .when(i.writing(), |d| d.child(small(say::WRITING, t)))
    }

    /// 選的字和旁邊幾個：點旁邊的連成片語
    fn card_near(&self, c: &Card, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        let (line, p) = (c.src.text()?, c.pick.as_ref()?);
        let all: Vec<(Range<usize>, bool)> = p.words().collect();
        let (a, b) = (
            all.iter().position(|w| w.1)?,
            all.iter().rposition(|w| w.1)?,
        );
        let (from, to) = (a.saturating_sub(NEAR), (b + NEAR + 1).min(all.len()));
        let dots = |on: bool| on.then(|| small("…", t).py(px(3.)));
        let near = (all.into_iter().enumerate().take(to).skip(from)).map(|(k, (r, on))| {
            div()
                .id(("card-near", k))
                .px(px(5.))
                .py(px(3.))
                .rounded(px(ui::R_IN))
                .text_size(tx(13.))
                .line_height(tx(18.))
                .cursor_pointer()
                .when(on, |d| d.bg(ui::tint(t.accent, 0x40)))
                .when(!on, |d| {
                    d.text_color(rgb(t.muted)).hover(|d| d.bg(rgb(t.hover)))
                })
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.card_move(|p, text| p.tap(text, k), cx);
                }))
                .child(line[r].to_owned())
        });
        let n = p.words().count();
        Some(
            (div().flex().flex_wrap().items_center().mx(px(-5.)))
                .children(dots(from > 0))
                .children(near)
                .children(dots(to < n)),
        )
    }

    /// 小卡選著第 `i` 句的哪一段
    pub(crate) fn card_range(&self, i: usize) -> Option<Range<usize>> {
        let c = self.words.card.as_ref()?;
        match &c.src {
            Src::Cue { i: j, .. } if *j == i => c.pick.as_ref().map(Pick::range),
            _ => None,
        }
    }
}

impl Src {
    fn line(&self, pick: Option<&Pick>) -> Option<NewLine> {
        match (self, pick?) {
            (Src::Cue { vid, cue, zh, .. }, p) => Some(NewLine::cue(vid, cue, zh.as_deref(), p)),
            (Src::Said { spot, said, .. }, p) => NewLine::said(said, spot, p),
            (Src::Word, _) => None,
        }
    }

    /// 選字用的那段；字表來的沒有
    fn text(&self) -> Option<&str> {
        match self {
            Src::Cue { cue, .. } => Some(&cue.text),
            Src::Said { text, .. } => Some(text),
            Src::Word => None,
        }
    }

    /// 完整的一句（查字、問 Natasha 時一起給）
    fn line_text(&self) -> Option<&str> {
        self.text()
            .filter(|_| !matches!(self, Src::Said { spot, .. } if !spot.whole))
    }
}

impl Card {
    /// 小卡現在是哪個字
    pub(super) fn word(&self) -> Option<&str> {
        self.looks.get(self.sel).map(|l| &*l.word)
    }

    /// 這個字連這一句都存過了
    fn saved(&self, v: &super::View) -> bool {
        let at = self.src.line(self.pick.as_ref());
        (self.looks.get(self.sel).and_then(|l| v.has(&l.word)))
            .is_some_and(|i| i.has_line(at.as_ref()))
    }
}

/// 背景執行緒：查一個字，連那句、在哪一集幾秒一起給
fn look(api: &nook_core::api::Client, text: &str, src: &Src) -> Result<Looked, ApiError> {
    let Some(w) = super::book() else {
        return Err(ApiError::Network("這台存不了東西".into()));
    };
    let at = match src {
        Src::Cue { vid, cue, .. } => Some((vid.as_str(), cue.start_ms)),
        Src::Said { said, .. } => said.video_id.as_deref().zip(said.at.map(|a| a.0)),
        Src::Word => None,
    };
    w.look(api, text, src.line_text(), at.map(|(v, ms)| (v, ms.max(0))))
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "Look back at the state-of-the-art demo.";

    #[test]
    fn 拖一段算碰到的整個字_點兩下算那個字_拖到空白不算() {
        let text = |a, b| dragged(S, a, b).map(|p| p.text(S));
        assert_eq!(text(2, 7).as_deref(), Some("Look back"));
        // 從右往左拖一樣
        assert_eq!(text(7, 2).as_deref(), Some("Look back"));
        assert_eq!(text(6, 6).as_deref(), Some("back"));
        assert_eq!(text(4, 4), None);
        // 整段太長：不出小卡，照舊出「講解」
        let long = "word ".repeat(40);
        assert_eq!(dragged(&long, 0, long.len()), None);
    }

    #[test]
    fn 小卡的鍵_寫意思時只有_esc() {
        assert_eq!(act("left", false, false), Some(Act::Step(-1)));
        assert_eq!(act("right", true, false), Some(Act::Grow(1)));
        assert_eq!(act("s", false, false), Some(Act::Save));
        assert_eq!(act("space", false, false), Some(Act::Play));
        for k in ["left", "s", "e", "r", "space", "enter"] {
            assert_eq!(act(k, false, true), None);
        }
        assert_eq!(act("escape", false, true), Some(Act::Close));
        // 別的鍵照影音原本的
        assert_eq!(act("t", false, false), None);
    }

    #[test]
    fn 存過的畫底線_選著的加底色_疊在一起兩個都有() {
        let forms: Vec<String> = Vec::new();
        let known = Known::new([(7, "look back", forms.as_slice())].into_iter());
        let m = marks(&known, S, Some(5..9), 0x336699);
        let at = |i: usize| m.iter().find(|x| x.0.contains(&i)).map(|x| x.1);
        assert!(at(0).is_some_and(|h| h.underline.is_some() && h.background_color.is_none()));
        assert!(at(6).is_some_and(|h| h.underline.is_some() && h.background_color.is_some()));
        assert!(at(12).is_none());
        // 不重疊、照順序：gpui 要求的
        assert!(m.windows(2).all(|w| w[0].0.end <= w[1].0.start));
    }
}
