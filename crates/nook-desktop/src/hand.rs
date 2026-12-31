//! 上課黑板下面的「舉手問老師」（#643）：這張問過的每一題、送出一題、盯著老師邊想邊寫到答完。
//! 規則和 API 在 nook_core::hand（跟手機、網頁同一套），這裡只管計時、輸入框和畫。

use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, IconName, Sizable};
use gpui_kit::{
    div, prelude::*, rgb, AnyElement, Context, Focusable, FontWeight, MouseButton, ScrollHandle,
    Window,
};
use nook_core::api::ApiError;
use nook_core::chat::{go_on_only, hold_only};
use nook_core::hand::{self, Ask, Say};
use nook_core::lesson::lecture_lines;
use nook_core::natasha::HearAt;
use nook_core::open_mic::{self, By};
use nook_core::spot::opens;

use crate::figs::Figs;
use crate::ink::PendingInk;
use crate::lesson::Seat;
use crate::natasha::{
    composer, composer_go, composer_row, hear, keep_up, prep_secs, reveal, said_view, seen_view,
    talk_pill, SayBar, With, MOVED, UNREAD,
};
use crate::picture::{self, Seen};
use crate::theme::{self, px, tx, Tokens};
use crate::voice::{Recorder, Speaker};
use crate::{ui, Root};

/// 最久多久看一次該不該問進度（換了張、換了題要跟上；真正多久問一次由 Hand::due 管）
const TICK_MS: u64 = 250;
/// 每次聽寫一個號碼，離開再進同一堂也不重來：上一次晚到的結果不會被當成這次的
fn next_hear() -> u64 {
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

/// 念答案時多久看一次念到哪句
const SAY_MS: u64 = 200;

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl Root {
    /// 翻到這張：換了張就把這張問過的題讀回來（最新一題還沒答完就接著盯）
    pub(crate) fn hand_open(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(s)) = (self.api.clone(), self.classroom.seat.as_mut()) else {
            return;
        };
        let Some(key) = s.slide().map(|x| hand::slide_key(s.lesson_id(), x)) else {
            return;
        };
        if !s.hand.open(key.clone()) {
            return;
        }
        s.hand_retry = None;
        s.answer.clear();
        s.hand_figs = Figs::default();
        // 換了張從頭看
        (s.page, s.follow, s.away) = Default::default();
        let tutor = s.tutor.clone();
        cx.spawn(async move |this, cx| {
            let (a, t, k) = (api.clone(), tutor.clone(), key.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.slide_asks(&t, &k) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let Some(s) = r.classroom.seat.as_mut().filter(|s| s.tutor == tutor) else {
                    return;
                };
                match got {
                    Ok(list) => s.hand.loaded(&key, list),
                    Err(ApiError::Unauthorized) => return r.expired(),
                    Err(_) => s.hand.load_failed(&key),
                }
                r.figs_ready(With::Teacher, cx);
                r.hand_tick(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 每次畫之前：輸入框準備好、沒送成的那句放回去；錄完了，先排著的接著念
    pub(crate) fn hand_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.in_lesson() {
            self.pictures_ready(With::Teacher, self.api.clone(), cx);
        }
        let Some(s) = self.classroom.seat.as_mut().filter(|s| s.slide().is_some()) else {
            return;
        };
        let q = match s.hand_q.clone() {
            Some(q) => q,
            None => {
                let q = cx.new(|cx| {
                    InputState::new(window, cx).placeholder("這張哪裡看不懂，直接問老師…")
                });
                s._hand_sub = Some(cx.subscribe_in(&q, window, |r, _, ev, window, cx| {
                    match ev {
                        InputEvent::PressEnter { .. } => r.hand_send_input(window, cx),
                        // 空的那顆是一直聊，有字是送出
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    }
                }));
                s.hand_q = Some(q.clone());
                q
            }
        };
        if let Some(said) = self.classroom.unsaid.take() {
            q.update(cx, |q, cx| {
                let all = format!("{}{said}", q.value());
                q.set_value(all, window, cx)
            });
        }
        if s.talk_held && s.hand_rec.is_none() && !s.hand_hearing {
            s.talk_held = false;
            let held = self.teacher_held();
            if let Some(sp) = self.classroom.speaker.as_ref().filter(|_| !held) {
                sp.pause(false);
            }
        }
    }

    /// 點延伸問題：問出去，也開始一直聊（同 Natasha 那些按鈕，見 `natasha_talk`）
    pub(crate) fn hand_ask(&mut self, q: String, cx: &mut Context<Self>) {
        self.hand_say_it(q, false, By::Button, cx);
    }

    /// 他自己走進教室、點了老師的輸入框：開始聽（同 Natasha 那欄）
    pub(crate) fn hand_came(&mut self, cx: &mut Context<Self>) {
        if (self.classroom.seat.as_ref()).is_some_and(|s| s.hand_rec.is_none()) {
            self.chat_auto(With::Teacher, By::Open, cx);
        }
    }

    pub(crate) fn hand_send_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(q) = self.classroom.seat.as_ref().and_then(|s| s.hand_q.clone()) else {
            return;
        };
        let mut raw = q.read(cx).value().to_string();
        if raw.trim().is_empty() && self.ink_fresh(With::Teacher, cx) {
            raw = crate::ink::LOOK.into();
        }
        if self.hand_tell(raw, false, By::Type, cx) {
            q.update(cx, |q, cx| q.set_value("", window, cx));
        }
    }

    /// 自己打的、說的一句，回有沒有收下。「等一下」「繼續」只管停和接著講，不當成問題送。
    /// `spoken`：用講的、等著聽，老師先回一句短的
    pub(crate) fn hand_tell(
        &mut self,
        raw: String,
        spoken: bool,
        by: By,
        cx: &mut Context<Self>,
    ) -> bool {
        if hold_only(&raw) {
            self.teacher_wait(cx);
            return true;
        }
        if go_on_only(&raw) && self.teacher_go_on(cx) {
            return true;
        }
        self.hand_say_it(raw, spoken, by, cx)
    }

    /// 他問的這句，手寫板開著就一起送
    fn hand_say_it(&mut self, raw: String, spoken: bool, by: By, cx: &mut Context<Self>) -> bool {
        let ink = self.ink_now(With::Teacher, cx);
        let told = self.hand_send(raw, spoken, Some(by), ink.clone(), cx);
        if told {
            self.ink_asked(With::Teacher, ink.as_ref(), cx);
        }
        told
    }

    /// 他說了「等一下」：課停在這句，念到一半的回答停在那裡，還在寫的照樣寫完但先不念
    pub(crate) fn teacher_wait(&mut self, cx: &mut Context<Self>) {
        self.lecture_yield(cx);
        if let Some(s) = self.classroom.seat.as_mut() {
            s.wait = true;
        }
        if let Some(sp) = &self.classroom.speaker {
            sp.pause(true);
        }
        cx.notify();
    }

    /// 他說了「繼續」：停著的回答接著念，不然課接著講；沒有停著的回 false（那就是一句問話）
    fn teacher_go_on(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.classroom.seat.as_mut() else {
            return false;
        };
        let waited = std::mem::take(&mut s.wait);
        if !waited && (s.hand.asking || s.answering) {
            return false;
        }
        let (asking, answering) = (s.hand.asking, s.answering);
        let paused = s.paused && s.slide().is_some_and(|x| !lecture_lines(x).is_empty());
        if let Some(sp) = &self.classroom.speaker {
            sp.pause(false);
        }
        if !asking && !answering && paused {
            self.lecture_on(cx);
        }
        cx.notify();
        waited || paused
    }

    /// 打斷老師：回答不念了、記下他聽到哪，寫到一半的叫後端停。`over`：他又問了一句，
    /// 還沒寫出字的跟那句一起答；只是換他說的先不動
    fn hand_hush(&mut self, over: bool) {
        let voice = self.answer_voice();
        if let Some(s) = self.classroom.seat.as_mut() {
            let said = s.answer_spots.get(s.answer_at).filter(|_| s.answering);
            match said.map(|(id, at)| (*id, at.end)) {
                Some((id, end)) => s.hand.hear_to(id, end),
                // 沒在念的時候寫到一半：關了念稿照看到的算，開著就是還沒聽到
                None => s.hand.seen_to(if voice { 0 } else { usize::MAX }),
            }
            if s.answering || s.hand.writing() {
                self.seat_quiet();
            }
        }
        let (Some(api), Some(s)) = (self.api.clone(), self.classroom.seat.as_mut()) else {
            return;
        };
        let cut = if over {
            s.hand.take_over()
        } else {
            s.hand.cut()
        };
        if let Some(id) = cut {
            let tutor = s.tutor.clone();
            std::thread::spawn(move || {
                if let Err(e) = api.ask_interrupt(&tutor, id) {
                    eprintln!("nook: 打斷老師沒送到：{e}");
                }
            });
        }
    }

    /// 換他說：回答和在講的課都停下來
    pub(crate) fn hand_stop(&mut self, cx: &mut Context<Self>) {
        let lecturing = self.classroom.seat.as_ref().is_some_and(|s| !s.answering);
        if lecturing {
            self.lecture_yield(cx);
        }
        self.hand_hush(false);
    }

    /// 要開始一直聊了：按著說的那句不要了，老師的喇叭先準備好（插話要知道老師放了什麼）
    pub(crate) fn hand_chat(&mut self) {
        let (Some(api), Some(s)) = (self.api.clone(), self.classroom.seat.as_mut()) else {
            return;
        };
        (s.hand_rec, s.hand_hearing, s.hand.note) = (None, false, None);
        s.hand_hears = next_hear();
        // 按住說話問的也會走到這裡：為了那句停下來的課（resume）照樣等答完接著講
        (s.wait, s.hush) = (false, false);
        (self.classroom.speaker).get_or_insert_with(|| crate::voice::speaker(api));
    }

    /// 不聊了：念到一半的回答停掉、後面的也不念（字照樣寫完），老師還沒開口的照樣念；`stop`：在講的課也停在這句
    pub(crate) fn hand_chat_end(&mut self, stop: bool, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        s.wait = false;
        if s.answering {
            self.hand_unread();
            self.seat_quiet();
        }
        // 不是為了問話才停的：不自己接著講
        if stop && self.classroom.seat.as_ref().is_some_and(|s| s.lecturing()) {
            self.lecture_hold(cx);
            self.lecture_stay();
        }
    }

    /// 還在寫的那題照樣寫完，不念了；下一題再念
    pub(crate) fn hand_unread(&mut self) {
        if let Some(s) = self.classroom.seat.as_mut() {
            s.hush |= s.hand.asking;
            s.answer_on = false;
        }
    }

    /// 老師的答案整段念完了（按停的、沒念的、念不出來的不算）
    pub(crate) fn hand_told(&self) -> bool {
        let done = |s: &Seat| s.answer_on && !s.answering && !s.hand.asking;
        let voiced = self.classroom.mute.is_none() && self.answer_voice();
        voiced && self.classroom.seat.as_ref().is_some_and(done)
    }

    /// 要問的一題（輸入框、說的、延伸問題、再送一次都走這裡）；回有沒有收下。
    /// 老師念到、寫到一半就停下來答這句；還沒開口就跟上一句一起答
    pub(crate) fn hand_send(
        &mut self,
        raw: String,
        spoken: bool,
        by: Option<By>,
        ink: Option<PendingInk>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(s) = self.classroom.seat.as_ref().filter(|_| self.api.is_some()) else {
            return false;
        };
        let Some(q) = s.hand.can_send(&raw) else {
            return false;
        };
        // 問出去就一起開始一直聊
        if let Some(by) = by {
            self.chat_auto(With::Teacher, by, cx);
        }
        // 一直聊時課先停；沒在聊的等答案寫好、要念了才停
        if self.classroom.chat.is_some() {
            self.lecture_yield(cx);
        }
        self.hand_hush(true);
        // 重送按鈕的回呼也可能比撤權晚到。
        let ink = ink.filter(|i| self.ink_current(With::Teacher, i));
        let temp = self.natasha.picture_temp();
        let Some(s) = self.classroom.seat.as_mut() else {
            return false;
        };
        // 上一題的答案不念了
        s.answer.clear();
        s.answer_on = false;
        // 沒開始聽的原因（剛在 chat_auto 寫的）要留著給他看
        let why = (s.hand.note.take()).filter(|n| n == open_mic::BUSY);
        s.hand.line_up(&q, spoken, now_ms());
        if let Some(ink) = &ink {
            s.hand.attach(ink.frozen.clone(), temp);
        }
        s.hand.note = why;
        (s.wait, s.hush, s.away) = (false, false, false);
        // 馬上捲到剛問的那題
        s.follow = true;
        s.hand_retry = None;
        if let Some(ink) = ink {
            self.ink_shown(temp, ink.frozen, cx);
        }
        self.hand_go(cx);
        cx.notify();
        true
    }

    /// 輪到的那一題送出去；前一句還在送就等
    fn hand_go(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(s)) = (self.api.clone(), self.classroom.seat.as_mut()) else {
            return;
        };
        let Some(now) = s.now() else {
            return;
        };
        let Some((q, how)) = s.hand.send_next() else {
            return;
        };
        let (key, tutor) = (s.hand.key.clone(), s.tutor.clone());
        let (temp, frozen) = s.hand.sending_ink().unzip();
        let ink = frozen.and_then(|i| self.ink_pending(With::Teacher, i));
        self.typing_tick(cx);
        cx.spawn(async move |this, cx| {
            let (a, t, k, qq) = (api.clone(), tutor.clone(), key.clone(), q.clone());
            // 圖傳上去就記著，問題沒送成也是：再送一次不用重傳
            let (went, got) = cx
                .background_executor()
                .spawn({
                    let ink = ink.clone();
                    async move {
                        let uploaded = match ink.as_ref().map(|i| i.upload(&a)).transpose() {
                            Ok(b) => b.flatten(),
                            Err(e) => return (None, Err(e)),
                        };
                        let board = || {
                            uploaded
                                .as_ref()
                                .filter(|_| ink.as_ref().is_some_and(PendingInk::live))
                                .map(|(id, b)| (*id, b.board.clone()))
                        };
                        let got = a.ask_tutor(&t, &k, &now, &qq, how, board);
                        (uploaded.map(|(id, b)| (id, b.revision)), got)
                    }
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                // 送失敗就移除原題。即使已換課，舊縮圖回來也不能再填進快取。
                if got.is_err() {
                    if let Some(id) = temp {
                        r.natasha.pictures.remove(&id);
                    }
                }
                let Some(s) = r.classroom.seat.as_mut().filter(|s| s.tutor == tutor) else {
                    return;
                };
                let ink = ink.filter(PendingInk::live);
                let went = went.filter(|_| ink.is_some());
                let (ok, asked) = (got.is_ok(), ink.clone());
                match got {
                    Ok((id, err)) => {
                        s.hand.sent(&key, id, q, err);
                        s.follow = s.hand.key == key;
                        if let Some((picture, rev)) = went {
                            if let Some(temp) = s.hand.pictured(id, picture) {
                                picture::settle(&mut r.natasha.pictures, temp, picture);
                            }
                            r.ink_went(With::Teacher, rev, picture, cx);
                        }
                    }
                    Err(ApiError::Unauthorized) => return r.expired(),
                    Err(e) => {
                        let lost = ink.is_some() && nook_core::picture::board_lost(&e);
                        let ink = ink.map(|mut i| {
                            match went {
                                _ if lost => i.frozen.lost(),
                                Some((picture, _)) => i.frozen.sent(picture),
                                None => {}
                            }
                            i
                        });
                        s.hand.send_failed(&key, hand::send_failure(&e));
                        if s.hand.key == key {
                            // 排著的兩題都沒送成：兩句都留著
                            s.hand_retry = Some(match s.hand_retry.take() {
                                Some((old, was)) => (format!("{old}\n{q}"), ink.or(was)),
                                None => (q, ink),
                            });
                        }
                        if lost {
                            r.ink_lost(With::Teacher, cx);
                        } else if let Some((picture, rev)) = went {
                            r.ink_went(With::Teacher, rev, picture, cx);
                        }
                    }
                }
                if let Some(i) = asked {
                    r.ink_told(With::Teacher, &i, ok, cx);
                }
                r.hand_go(cx);
                r.hand_tick(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 盯著一題時每 TICK_MS 看一次，到時間就問進度；不盯了、離開這堂就停
    fn hand_tick(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        if s.hand_ticking || !s.hand.watching() {
            return;
        }
        s.hand_ticking = true;
        let tutor = s.tutor.clone();
        self.typing_tick(cx);
        let mut wait = 0;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(wait))
                .await;
            let go = this.update(cx, |r, cx| {
                let s = r.classroom.seat.as_mut().filter(|s| s.tutor == tutor)?;
                // 問太多次不盯了：due 自己停，畫面要更新
                let id = s.hand.due(now_ms());
                match r.api.clone().filter(|_| s.hand.watching()) {
                    Some(api) => Some((api, s.hand.key.clone(), id)),
                    None => {
                        s.hand_ticking = false;
                        cx.notify();
                        None
                    }
                }
            });
            let Ok(Some((api, key, id))) = go else {
                // 離開這堂（seat 換了）：新的那堂自己會開。答完的字晚一拍才排好，多跟一下再放手
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |r, _| {
                    let s = r.classroom.seat.as_mut();
                    if let Some(s) = s.filter(|s| s.tutor == tutor && !s.hand.watching()) {
                        s.follow = false;
                    }
                });
                return;
            };
            let Some((id, rev)) = id else {
                wait = TICK_MS;
                continue;
            };
            let (a, t) = (api.clone(), tutor.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.ask_poll(&t, id, rev.as_deref()) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let Some(s) = r.classroom.seat.as_mut().filter(|s| s.tutor == tutor) else {
                    return;
                };
                match got {
                    Ok(st) => s.hand.status(&key, id, st, now_ms()),
                    Err(_) => s.hand.status_failed(&key, id, now_ms()),
                }
                wait = s.hand.wait_ms(now_ms()).unwrap_or(0).min(TICK_MS);
                let say = s.hand.take_say();
                if let Some(b) = s.hand.take_board() {
                    r.ink_wrote(&b, cx);
                }
                r.figs_ready(With::Teacher, cx);
                r.hand_say(say, cx);
                r.hand_go(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 舉手的答案寫好幾句就先念幾句：用老師的聲音，講解先停。不在這頁就先不念（控制列可以按念）；
    /// 他在說話時排著，說完才念（[`Self::teacher_held`]）。後面寫好的接著念，除非他按了停、換去聽別的
    fn hand_say(&mut self, say: Say, cx: &mut Context<Self>) {
        self.ears_check(cx);
        let here = self.section == crate::Section::Classroom;
        let voice = self.answer_voice() && self.classroom.mute.is_none();
        let Some(s) = self
            .classroom
            .seat
            .as_mut()
            .filter(|_| !say.lines.is_empty())
        else {
            return;
        };
        if say.first {
            s.answer.clear();
            s.answer_at = 0;
        }
        let from = s.answer.len();
        if from == 0 {
            s.answer_feels.clear();
            s.answer_spots.clear();
            s.answer_on = here && !s.hush;
            // 一句都沒念：說為什麼，不讓他猜是不是壞了
            if voice && s.hush && s.hand.note.is_none() {
                s.hand.note = Some(UNREAD.into());
            }
        }
        let mut lines = Vec::new();
        for l in say.lines {
            s.answer.push(l.text.clone());
            s.answer_feels.push(l.feel);
            s.answer_spots.push((say.ask, l.at));
            lines.push(l.text);
        }
        match (s.answer_on && here, s.answering) {
            (true, true) => {
                for (k, line) in lines.into_iter().enumerate() {
                    self.lecture_say(line, (from + k) as u64 + 1);
                }
            }
            // 頭一句，或前面寫好的念完了在等
            (true, false) => self.answer_play(from, cx),
            _ => {}
        }
    }

    /// 念稿開著，或正在一直聊
    fn answer_voice(&self) -> bool {
        theme::look().voice || self.classroom.chat.is_some()
    }

    /// 自己按的：上一句、下一句、重聽、點一句。要聽了，「等一下」就不等了
    pub(crate) fn answer_seek(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(s) = self.classroom.seat.as_mut() {
            (s.wait, s.away) = (false, false);
        }
        self.answer_play(i, cx);
    }

    /// 答案從第 i 句念到最後；老師的講解先停
    pub(crate) fn answer_play(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_ref() else {
            return;
        };
        if i >= s.answer.len() || !self.answer_voice() || self.classroom.mute.is_some() {
            return;
        }
        let rest = s.answer[i..].to_vec();
        self.lecture_hold(cx);
        for (k, line) in rest.into_iter().enumerate() {
            self.lecture_say(line, (i + k) as u64 + 1);
        }
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        (s.answer_at, s.answering, s.answer_on) = (i, true, true);
        s.answer_no += 1;
        let no = s.answer_no;
        cx.notify();
        // 控制列跟著正在念的那句走，念完、停掉就收
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(SAY_MS))
                .await;
            let more = this.update(cx, |r, cx| {
                let (Some(s), Some(sp)) = (r.classroom.seat.as_mut(), r.classroom.speaker.as_ref())
                else {
                    return false;
                };
                if !s.answering || s.answer_no != no {
                    return false;
                }
                match sp.take_error() {
                    Some(None) => {
                        r.expired();
                        return false;
                    }
                    Some(e) => r.classroom.mute = e,
                    None => {}
                }
                let at = sp
                    .now()
                    .map_or(s.answer_at, |t| (t as usize).saturating_sub(1));
                let on = sp.speaking();
                let was = prep_secs(s.answer_prep);
                s.answer_prep = (on && !sp.paused() && sp.now().is_none())
                    .then(|| s.answer_prep.unwrap_or_else(Instant::now));
                if prep_secs(s.answer_prep) != was {
                    cx.notify();
                }
                if (at, on) != (s.answer_at, true) {
                    (s.answer_at, s.answering) = (at, on);
                    cx.notify();
                }
                on
            });
            if !matches!(more, Ok(true)) {
                return;
            }
        })
        .detach();
    }

    /// 答案暫停／繼續；念完了按就從頭再念
    pub(crate) fn answer_pause(&mut self, cx: &mut Context<Self>) {
        let s = self.classroom.seat.as_mut();
        // 「等一下」之後按繼續＝不等了
        let on = s.is_some_and(|s| {
            s.wait = false;
            s.answering
        });
        match self.classroom.speaker.as_ref().filter(|_| on) {
            Some(sp) => {
                sp.pause(!sp.paused());
                cx.notify();
            }
            None => self.answer_seek(0, cx),
        }
    }

    /// 念答案的控制列（同 Natasha）；念不出來就寫原因（有字幕的張寫在字幕下面）
    pub(crate) fn answer_bar(
        &self,
        s: &Seat,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if s.answer.is_empty() || !self.answer_voice() {
            return None;
        }
        if let Some(m) = &self.classroom.mute {
            let shown = (s.slide()).is_some_and(|x| !lecture_lines(x).is_empty());
            return (!shown).then(|| small(m.clone(), t.muted).into_any_element());
        }
        let bar = SayBar {
            id: "hand-say",
            script: &s.answer,
            // 回答裡已經標著正在念的那句
            slim: true,
            at: s.answer_at,
            speaking: s.answering,
            paused: (self.classroom.speaker.as_ref()).is_some_and(Speaker::paused),
            prep: prep_secs(s.answer_prep),
            seek: Self::answer_seek,
            pause: Self::answer_pause,
            stop: |r, cx| {
                r.seat_quiet();
                cx.notify();
            },
        };
        let bar = div().flex_1().min_w_0().child(bar.view(t, cx));
        let pace = div().flex_none().children(self.pace_menu(t, cx));
        Some(
            (div().flex().items_center().gap(px(4.)))
                .child(bar)
                .child(pace)
                .into_any_element(),
        )
    }

    /// 說話鍵舉手：老師先停下來，才不會錄進去
    pub(crate) fn hand_talk_down(&mut self, cx: &mut Context<Self>) {
        // 一直聊的時候本來就在聽：就是「換我說」
        if self.chat_talk_key(With::Teacher, cx) {
            return;
        }
        if let Some(s) = (self.classroom.seat.as_mut()).filter(|s| s.hand_hearing) {
            s.hand_hearing = false;
            s.hand_hears = next_hear();
            return cx.notify();
        }
        // 再按一下：不等安靜，現在就送
        let free = |s: &Seat| s.hand_rec.as_ref().is_some_and(Recorder::free);
        if self.classroom.seat.as_ref().is_some_and(free) {
            return self.hand_talk_up(cx);
        }
        let busy = |s: &Seat| s.hand_rec.is_some();
        if self.api.is_none() || self.classroom.seat.as_ref().is_none_or(busy) {
            return;
        }
        // 這句是問老師的，不要 Natasha 也聽到
        self.talk_to(With::Teacher, cx);
        self.hand_stop(cx);
        if let Some(s) = self.classroom.seat.as_mut() {
            s.hand.note = None;
            s.hand_retry = None;
            s.hand_rec = Some(Recorder::start());
        }
        cx.notify();
    }

    /// 放開說話鍵：同 [`Self::natasha_talk_go`]
    pub(crate) fn hand_talk_go(&mut self, cx: &mut Context<Self>) {
        let rec = (self.classroom.seat.as_ref()).and_then(|s| s.hand_rec.as_ref());
        match rec {
            Some(rec) if rec.free() => {}
            Some(rec) if rec.let_go() => {
                cx.notify();
                self.talk_wait(
                    |r| r.classroom.seat.as_mut().map(|s| &mut s.hand_rec),
                    Self::hand_talk_up,
                    cx,
                );
            }
            _ => self.hand_talk_up(cx),
        }
    }

    /// 停錄：聽寫完直接送給老師；聽的時候翻了張就不送
    fn hand_talk_up(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(s)) = (self.api.clone(), self.classroom.seat.as_mut()) else {
            return;
        };
        let Some(rec) = s.hand_rec.take() else {
            return;
        };
        s.hand_hearing = true;
        s.hand_hears = next_hear();
        let (tutor, key, hears) = (s.tutor.clone(), s.hand.key.clone(), s.hand_hears);
        let at = HearAt::teacher(s.seen(None));
        let ink = self.ink_now(With::Teacher, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { hear(&a, rec, &at) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let mine = |s: &&mut Seat| s.tutor == tutor && s.hand_hears == hears;
                let Some(s) = r.classroom.seat.as_mut().filter(mine) else {
                    return;
                };
                s.hand_hearing = false;
                match got {
                    Ok(_) if s.hand.key != key => s.hand.note = Some(MOVED.into()),
                    Ok(q) => {
                        r.ink_with(With::Teacher, ink, cx, |r, cx| {
                            let voice = theme::look().voice;
                            if !r.hand_tell(q.clone(), voice, By::Button, cx) {
                                r.classroom.unsaid = Some(q);
                            }
                        });
                    }
                    Err(Some(e)) => s.hand.note = Some(e),
                    Err(None) => return r.expired(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 黑板下面那一區：問過的、正在答的。還沒問過就沒有
    pub(crate) fn hand_view(
        &self,
        s: &Seat,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let h = &s.hand;
        let past = h.past_line();
        if h.asks.is_empty() && past.is_none() {
            return None;
        }
        let mut d = div()
            .id("hand")
            .px(px(24.))
            .max_w(px(crate::lesson::LINE_W + 48.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(ui::heading("舉手問老師"))
                    .children(past.map(|w| {
                        let color = if h.load_failed { t.warn } else { t.muted };
                        small(w, color)
                    })),
            );
        // 卡片裡面多寬：兩邊共 76
        let w =
            crate::theme::unpx(s.page.bounds().size.width).min(crate::lesson::LINE_W + 48.) - 76.;
        let said = s.answer_spots.get(s.answer_at).filter(|_| s.answering);
        for (i, a) in h.asks.iter().enumerate() {
            let said = said.filter(|(id, _)| *id == a.id).map(|(_, at)| at.clone());
            let follow = (!s.away).then(|| s.page.clone());
            let last = i + 1 == h.asks.len();
            // 正在念最新那題：keep_up 顧著那句，晚到的圖不另外往回捲
            let pin = (said.is_none() || !last || s.away).then_some((&s.page, 0.5));
            let fig = (a.figure.as_ref()).and_then(|f| {
                s.hand_figs
                    .view(a.id, f, w, pin, self.fig_spin.as_ref(), t, cx)
            });
            d = d.child(ask_card(
                i,
                last,
                a,
                &self.natasha.pictures,
                fig,
                said,
                follow,
                t,
                window,
                cx,
            ));
        }
        // 念完了要再聽：只留一顆，播放那一排（和語速）只有下面老師旁邊那一條
        if self.classroom.mute.is_some() && !s.answering {
            d = d.children(self.answer_bar(s, t, cx));
        } else if !s.answering && !s.answer.is_empty() && self.answer_voice() {
            d = d.child(
                div().flex().child(
                    Button::new("hand-again")
                        .small()
                        .outline()
                        .icon(IconName::Play)
                        .label("再聽一次")
                        .tooltip("把這個回答從頭再念一次")
                        .on_click(cx.listener(|r, _, _, cx| r.answer_seek(0, cx))),
                ),
            );
        }
        // 最新答完的那題有延伸問題：點了直接問
        let follow = h.asks.last().map(|a| a.follow()).unwrap_or_default();
        if !follow.is_empty() {
            d = d.child(
                ui::wrap()
                    .gap(px(8.))
                    .children(follow.into_iter().enumerate().map(|(i, q)| {
                        let send = q.clone();
                        ui::chip(("hand-follow", i), q, false, t)
                            .disabled(h.asking)
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.hand_ask(send.clone(), cx);
                            }))
                    })),
            );
        }
        Some(d.into_any_element())
    }

    /// 舉手那一列：不跟著黑板捲，問過很多題也一直看得到
    pub(crate) fn hand_bar(
        &self,
        s: &Seat,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let h = &s.hand;
        let mut d = div().flex_none().flex().flex_col().gap(px(8.));
        if let Some(n) = &h.note {
            let retry = s.hand_retry.clone();
            d = d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(small(n.clone(), t.warn))
                    .children(retry.map(|(q, ink)| {
                        Button::new("hand-retry")
                            .xsmall()
                            .ghost()
                            .label("再送一次")
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.hand_send(q.clone(), false, None, ink.clone(), cx);
                            }))
                    })),
            );
        }
        // 點了就問：老師在答時收起來
        if !h.asking && !h.queued() && !h.asks.last().is_some_and(|a| a.running()) {
            let quick = nook_core::hand::starters(s).iter().enumerate();
            d = d.child(ui::wrap().gap(px(8.)).children(quick.map(|(i, &q)| {
                ui::chip(("hand-quick", i), q, false, t)
                    .on_click(cx.listener(move |r, _, _, cx| r.hand_ask(q.into(), cx)))
            })));
        }
        let talk = talk_pill("hand-talk", s.hand_rec.as_ref(), s.hand_hearing, t)
            .tooltip(|w, cx| {
                Tooltip::new("按一下問老師，講完自動送出；也可以按住說、放開送出。老師會先停下來")
                    .build(w, cx)
            })
            .on_mouse_down(gpui_kit::MouseButton::Left, crate::ui::own_drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|r, _, _, cx| r.hand_talk_down(cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|r, _, _, cx| r.hand_talk_go(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|r, _, _, cx| r.hand_talk_go(cx)),
            );
        let (typed, focused) = s.hand_q.as_ref().map_or((false, false), |q| {
            let q = q.read(cx);
            let focused = q.focus_handle(cx).is_focused(window);
            (!q.value().trim().is_empty(), focused)
        });
        let typed = typed || self.ink_fresh(With::Teacher, cx);
        // 跟 Natasha 同一條：打字、說話、一直聊；聊著的時候上面多一排「在聽」
        let bar = self.chat_bar(With::Teacher, t, cx);
        let chatting = bar.is_some();
        let row = composer_row()
            .when(!cfg!(nook_public), |d| {
                d.child(self.ink_button(With::Teacher, t, cx))
            })
            .when(cfg!(nook_public), |d| d.pl(px(12.)))
            .children((s.hand_q.as_ref()).map(|q| {
                (div().flex_1().min_w_0())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|r, _, _, cx| r.hand_came(cx)),
                    )
                    .child(Input::new(q).appearance(false))
            }))
            .when(!chatting, |d| d.child(talk))
            .when(!chatting || typed, |d| {
                d.child(
                    composer_go("hand-send", typed, With::Teacher)
                        .disabled(s.hand_hearing)
                        .on_click(cx.listener(move |r, _, window, cx| {
                            if typed {
                                r.hand_send_input(window, cx)
                            } else {
                                r.chat_press(With::Teacher, cx)
                            }
                        })),
                )
            });
        d.child(composer(focused, bar, row, t)).into_any_element()
    }
}

fn small(s: impl Into<gpui_kit::SharedString>, c: u32) -> gpui_kit::Div {
    div().text_size(tx(12.)).text_color(rgb(c)).child(s.into())
}

/// 一題：問的、老師答的（還在跑就寫進度，字淡一點）。回答是 markdown，跟 Natasha 的一樣畫；
/// 連結只認 App 裡的（Wiki 頁、書、影音、晶片）和出處裡有的網址，同網頁。
/// `last`：最新那題；`said`：正在念的那句在原文哪裡；`page`：念到看不到的地方就捲這塊（自己捲走了是 None）
#[allow(clippy::too_many_arguments)]
fn ask_card(
    i: usize,
    last: bool,
    a: &Ask,
    shown: &HashMap<i64, Seen>,
    fig: Option<gpui_kit::Div>,
    said: Option<Range<usize>>,
    page: Option<ScrollHandle>,
    t: &Tokens,
    window: &mut Window,
    cx: &mut Context<Root>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let me = cx.entity().downgrade();
    let running = a.growing();
    let words = a.words(now_ms() as i64);
    let sources = a.sources.clone();
    let failed = a.error.is_some() || (a.live.is_none() && a.answer.is_none());
    ui::card(t)
        .id(("hand-ask", i))
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(tx(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!("你問：{}", a.question)),
        )
        .children(a.pictures.iter().map(|p| seen_view(shown.get(&p.id), t)))
        .children(
            a.quote
                .as_ref()
                .map(|q| small(format!("指著：{q}"), t.muted)),
        )
        .children(a.forward_line().map(|f| small(f, t.accent)))
        .child(if a.waiting() {
            ui::waiting(("hand-wait", i), words, t)
        } else {
            let id = ("hand-answer", i);
            let follow = page.is_some();
            let laid = said_view(id, &words, running, said, t.accent, follow, window, cx);
            let md = laid.md.clone();
            let from = laid.from.filter(|_| running || last);
            if let (Some(from), Some(page)) = (from, &page) {
                keep_up(Some((md.clone(), from)), page.clone(), window);
            }
            div()
                .text_size(tx(14.))
                .text_color(rgb(if failed { t.muted } else { t.fg }))
                .child(
                    TextView::new(&md)
                        .on_reveal(move |line, window, _| {
                            if let Some(page) = &page {
                                reveal(line, page, window);
                            }
                        })
                        .selectable(true)
                        .stream_fade(running)
                        .image_source(
                            laid.pictures(tx(14.).into(), if failed { t.muted } else { t.fg }),
                        )
                        // 寫到一半的連結不開，等答完、出處核過
                        .link(move |l, _| (!running && opens(&l.url, &sources)).then(|| l.clone()))
                        .on_link_click(move |url, _, window, cx| {
                            let url = url.to_string();
                            let _ = me.update(cx, |r, cx| r.natasha_link(&url, window, cx));
                        }),
                )
        })
        .children(fig)
        .children(a.figure_line().map(|w| small(w, t.muted)))
}
