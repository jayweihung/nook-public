//! 上課黑板下面的「舉手問老師」（#643）：這張問過的每一題、送出一題、盯著老師邊想邊寫到答完。
//! 規則和 API 在 nook_core::hand（跟手機、網頁同一套），這裡只管計時、輸入框和畫。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::{
    div, prelude::*, rgb, AnyElement, Context, FontWeight, Image, ImageSource, MouseButton, Window,
};
use nook_core::api::ApiError;
use nook_core::hand::{self, Ask, Say};
use nook_core::lesson::lecture_lines;
use nook_core::spot::opens;

use crate::lesson::Seat;
use crate::natasha::{hear, talk_pill, SayBar};
use crate::theme::{px, tx, Tokens};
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

fn now_ms() -> u64 {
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
        s.hand_figs.clear();
        // 換了張從頭看
        (s.page, s.follow) = Default::default();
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
                s.draw_hand_figs();
                r.hand_tick(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 按「舉手」：打開輸入框（Enter 送出）
    fn hand_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        if s.hand_q.is_some() {
            return;
        }
        let q = cx.new(|cx| {
            InputState::new(window, cx).placeholder("看不懂哪裡？直接問老師（Enter 送出）")
        });
        let sub = cx.subscribe_in(&q, window, |r, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                r.hand_send_input(window, cx);
            }
        });
        q.update(cx, |q, cx| q.focus(window, cx));
        s.hand_q = Some(q);
        s._hand_sub = Some(sub);
        cx.notify();
    }

    fn hand_send_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(q) = self.classroom.seat.as_ref().and_then(|s| s.hand_q.clone()) else {
            return;
        };
        let raw = q.read(cx).value().to_string();
        if self.hand_send(raw, cx) {
            q.update(cx, |q, cx| q.set_value("", window, cx));
        }
    }

    /// 送出一題（輸入框、延伸問題、再送一次都走這裡）；回有沒有送
    pub(crate) fn hand_send(&mut self, raw: String, cx: &mut Context<Self>) -> bool {
        let (Some(api), Some(s)) = (self.api.clone(), self.classroom.seat.as_mut()) else {
            return false;
        };
        let Some(q) = s.hand.can_send(&raw) else {
            return false;
        };
        let Some(now) = s.now() else {
            return false;
        };
        let (key, tutor) = (s.hand.key.clone(), s.tutor.clone());
        s.hand.sending(&q, now_ms());
        // 馬上捲到剛問的那題
        s.follow = true;
        s.hand_retry = None;
        // 問新的：上一題的答案不念了
        s.answer.clear();
        if s.answering {
            self.seat_quiet();
        }
        self.typing_tick(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, t, k, qq) = (api.clone(), tutor.clone(), key.clone(), q.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.ask_tutor(&t, &k, &now, &qq) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let Some(s) = r.classroom.seat.as_mut().filter(|s| s.tutor == tutor) else {
                    return;
                };
                match got {
                    Ok((id, err)) => {
                        s.hand.sent(&key, id, q, err);
                        s.follow = s.hand.key == key;
                    }
                    Err(ApiError::Unauthorized) => return r.expired(),
                    Err(e) => {
                        s.hand.send_failed(&key, hand::send_failure(&e));
                        if s.hand.key == key {
                            s.hand_retry = Some(q);
                        }
                    }
                }
                r.hand_tick(cx);
                cx.notify();
            });
        })
        .detach();
        true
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
                s.draw_hand_figs();
                let say = s.hand.take_say();
                r.hand_say(say, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 舉手的答案寫好幾句就先念幾句：用老師的聲音，講解先停。不在這頁、正在錄音就先不念（控制列可以按念）；
    /// 後面寫好的接著念，除非他按了停、換去聽別的
    fn hand_say(&mut self, say: Say, cx: &mut Context<Self>) {
        let here = self.section == crate::Section::Classroom;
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
            s.answer_feels.clear();
            s.answer_at = 0;
            s.answer_on = here && s.hand_rec.is_none();
        }
        let from = s.answer.len();
        let (lines, feels): (Vec<_>, Vec<_>) = say.lines.into_iter().unzip();
        s.answer.extend(lines.iter().cloned());
        s.answer_feels.extend(feels);
        match (s.answer_on && here, s.answering) {
            (true, true) => {
                for (k, line) in lines.into_iter().enumerate() {
                    self.lecture_say(line, (from + k) as u64 + 1);
                }
            }
            // 頭一句，或前面寫好的念完了在等
            (true, false) => self.answer_seek(from, cx),
            _ => {}
        }
    }

    /// 答案從第 i 句念到最後（上一句、下一句、重聽、點一句）；老師的講解先停
    pub(crate) fn answer_seek(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_ref() else {
            return;
        };
        if i >= s.answer.len() || !crate::theme::look().voice || self.classroom.mute.is_some() {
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
        let on = (self.classroom.seat.as_ref()).is_some_and(|s| s.answering);
        match self.classroom.speaker.as_ref().filter(|_| on) {
            Some(sp) => {
                sp.pause(!sp.paused());
                cx.notify();
            }
            None => self.answer_seek(0, cx),
        }
    }

    /// 念答案的控制列（同 Natasha）；念不出來就寫原因（有字幕的張寫在字幕下面）
    fn answer_bar(&self, s: &Seat, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        if s.answer.is_empty() || !crate::theme::look().voice {
            return None;
        }
        if let Some(m) = &self.classroom.mute {
            let shown = (s.slide()).is_some_and(|x| !lecture_lines(x).is_empty());
            return (!shown).then(|| small(m.clone(), t.muted).into_any_element());
        }
        let bar = SayBar {
            id: "hand-say",
            script: &s.answer,
            slim: false,
            at: s.answer_at,
            speaking: s.answering,
            paused: (self.classroom.speaker.as_ref()).is_some_and(Speaker::paused),
            seek: Self::answer_seek,
            pause: Self::answer_pause,
            stop: |r, cx| {
                r.seat_quiet();
                cx.notify();
            },
        };
        Some(bar.view(t, cx).into_any_element())
    }

    /// 說話鍵舉手：老師先停下來，才不會錄進去
    fn hand_talk_down(&mut self, cx: &mut Context<Self>) {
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
        let busy = |s: &Seat| s.hand_rec.is_some() || s.hand.asking;
        if self.api.is_none() || self.classroom.seat.as_ref().is_none_or(busy) {
            return;
        }
        // 這句是問老師的，不要 Natasha 也聽到
        self.chat_end(None, cx);
        self.lecture_hold(cx);
        if let Some(s) = self.classroom.seat.as_mut() {
            s.hand.note = None;
            s.hand_retry = None;
            s.hand_rec = Some(Recorder::start());
        }
        cx.notify();
    }

    /// 放開說話鍵：同 [`Self::natasha_talk_go`]
    fn hand_talk_go(&mut self, cx: &mut Context<Self>) {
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
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { hear(&a, rec) })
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
                    Ok(_) if s.hand.key != key => {
                        s.hand.note = Some("翻到別張了，剛剛那句沒送".into())
                    }
                    Ok(q) => {
                        r.hand_send(q, cx);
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
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let h = &s.hand;
        let past = h.past_line();
        if h.asks.is_empty() && past.is_none() {
            return None;
        }
        let now = now_ms() as i64;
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
        for (i, a) in h.asks.iter().enumerate() {
            d = d.child(ask_card(i, a, s.hand_figs.get(&a.id), now, t, cx));
        }
        d = d.children(self.answer_bar(s, t, cx));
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
                                r.hand_send(send.clone(), cx);
                            }))
                    })),
            );
        }
        Some(d.into_any_element())
    }

    /// 舉手那一列：不跟著黑板捲，問過很多題也一直看得到
    pub(crate) fn hand_bar(&self, s: &Seat, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let h = &s.hand;
        let mut d = div()
            .flex_none()
            .px(px(24.))
            .pb(px(12.))
            .max_w(px(crate::lesson::LINE_W + 48.))
            .flex()
            .flex_col()
            .gap(px(8.));
        if let Some(n) = &h.note {
            let retry = s.hand_retry.clone();
            d = d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(small(n.clone(), t.warn))
                    .children(retry.map(|q| {
                        Button::new("hand-retry")
                            .xsmall()
                            .ghost()
                            .label("再送一次")
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.hand_send(q.clone(), cx);
                            }))
                    })),
            );
        }
        let talk = talk_pill("hand-talk", s.hand_rec.as_ref(), s.hand_hearing, t)
            .when(h.asking, |d| d.opacity(0.5))
            .tooltip(|w, cx| {
                Tooltip::new("按一下問老師，講完自動送出；也可以按住說、放開送出。老師會先停下來")
                    .build(w, cx)
            })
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
        d = match &s.hand_q {
            None => d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Button::new("hand-raise")
                            .small()
                            .icon(Lucide::Hand)
                            .label("舉手")
                            .tooltip("這張看不懂的地方直接問老師；網頁上問過的也會出現在這裡")
                            .on_click(cx.listener(|r, _, window, cx| r.hand_input(window, cx))),
                    )
                    .child(talk),
            ),
            Some(q) => d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().child(Input::new(q).small()))
                    .child(talk)
                    .child(
                        Button::new("hand-send")
                            .small()
                            .primary()
                            .label(if h.asking {
                                "老師在答…"
                            } else {
                                "送出"
                            })
                            .disabled(h.asking)
                            .on_click(
                                cx.listener(|r, _, window, cx| r.hand_send_input(window, cx)),
                            ),
                    ),
            ),
        };
        d.into_any_element()
    }
}

fn small(s: impl Into<gpui_kit::SharedString>, c: u32) -> gpui_kit::Div {
    div().text_size(tx(12.)).text_color(rgb(c)).child(s.into())
}

/// 一題：問的、老師答的（還在跑就寫進度，字淡一點）。回答是 markdown，跟 Natasha 的一樣畫；
/// 連結只認 App 裡的（Wiki 頁、書、影音、晶片）和出處裡有的網址，同網頁
fn ask_card(
    i: usize,
    a: &Ask,
    fig: Option<&Arc<Image>>,
    now: i64,
    t: &Tokens,
    cx: &mut Context<Root>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let me = cx.entity().downgrade();
    let running = a.running();
    let words = a.words(now);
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
        .children(
            a.quote
                .as_ref()
                .map(|q| small(format!("指著：{q}"), t.muted)),
        )
        .children(a.forward_line().map(|f| small(f, t.accent)))
        .child(if a.waiting() {
            ui::waiting(("hand-wait", i), words, t)
        } else {
            div()
                .text_size(tx(14.))
                .text_color(rgb(if failed { t.muted } else { t.fg }))
                .child(
                    TextView::markdown(("hand-answer", i), words)
                        .selectable(true)
                        .stream_fade(running)
                        .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
                        // 寫到一半的連結不開，等答完、出處核過
                        .link(move |l, _| (!running && opens(&l.url, &sources)).then(|| l.clone()))
                        .on_link_click(move |url, _, window, cx| {
                            let url = url.to_string();
                            let _ = me.update(cx, |r, cx| r.natasha_link(&url, window, cx));
                        }),
                )
        })
        .children(fig.map(|f| crate::lesson::fig_view(f, crate::lesson::FIG_H, t)))
        .children(a.figure_line().map(|w| small(w, t.muted)))
}
