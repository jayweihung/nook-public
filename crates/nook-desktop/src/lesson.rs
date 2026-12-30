//! 上課（黑板）：教室頁點「上課」進來。一張一張、作答、字幕、分段列都由 nook_core::lesson 算，這裡只畫。
//! 版面照 #553 的「上課設計」：寬的時候黑板在左、講解在右；窄的時候講解收到黑板下面。
//! 進度和作答照「第幾張」存在後端（跟網頁同一份），寫入的端點還沒開給金鑰時照樣能上，只是不記。

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut, Range};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, IconName, Sizable};
use gpui_kit::{
    canvas, div, img, prelude::*, rgb, rgba, Anchor, Animation, AnimationExt, AnyElement, App,
    Bounds, Context, Entity, FontWeight, HighlightStyle, Image, ImageFormat, ImageSource,
    MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, ScrollHandle, SharedString,
    StyledText, Subscription, Window,
};
use nook_core::api::{ApiError, Client, Result as ApiResult};
use nook_core::cache::BookKind;
use nook_core::hand::Hand;
use nook_core::lesson::{
    self, end_words, lecture_lines, lecture_marks, line_ms, runs, seg_of, segments, skill_words,
    BookCard, Kind, LessonEnd, RunKind, SelfGrade, Slide, Study,
};
use nook_core::look::{Board, CHALKBOARD};
use nook_core::seat::{
    self, board_lines, write_failure, FINISH_RETRY_MS, FINISH_TRIES, PREP_POLL_MS, SAVE_MS,
};

use nook_core::voices::Pick;

use crate::bigfig::BigFig;
use crate::deep::{self, Deep};
use crate::figs::Figs;
use crate::ink::PendingInk;
use crate::media::BLEED;
use crate::natasha::{reveal, Chatting, With};
use crate::spin;
use crate::stage::corner;
use crate::theme::{px, tx, Tokens};
use crate::voice::{Recorder, Speaker};
use crate::{theme, ui, Root};

/// 要點一行一行寫出來：一行多久
pub(crate) const WRITE: f32 = 0.35;
/// 一行字最寬：再寬眼睛找不到下一行
pub(crate) const LINE_W: f32 = 820.;
/// 上課頁這麼寬就分兩欄（黑板、講解和舉手問過的）
const TWO_W: f32 = 960.;
/// 黑板和講解中間
const TWO_GAP: f32 = 24.;
/// 念稿時多久看一次念完沒
const LECTURE_POLL_MS: u64 = 200;
const NOT_ON_SHELF: &str = "這本不在書架上，請先到書庫把它加進書架";
/// 念完一句停一下再換下一句
const LECTURE_GAP_MS: u64 = 600;

/// 這一堂（規則在 nook_core::seat）＋桌面的計時和圖
#[derive(Default)]
pub(crate) struct Seat {
    core: seat::Seat,
    loading: bool,
    /// 拿不到課那一句
    note: Option<SharedString>,
    /// 開 App 接回來的，還沒拿到
    back: bool,
    /// 他剛按了「上課」進來的，課拿回來就開始聽
    came: bool,
    /// 換張就加一：字幕計時對得上才往下
    turn: u64,
    /// 狀態變了就加一：存進度只送最後一次
    dirty: u64,
    /// 上次存進度沒存到：上到哪、作答只在這裡，下次存到才清掉
    pub(crate) unsaved: bool,
    polling: bool,
    /// 第幾張的圖（後端算好的 svg）
    figs: HashMap<usize, Arc<Image>>,
    /// 正在拿的點陣圖（網址）
    painting: HashSet<String>,
    /// 舉手問老師（#643）：這張問過的、正在盯的（規則在 nook_core::hand）
    pub(crate) hand: Hand,
    /// 老師回答裡的圖
    pub(crate) hand_figs: Figs,
    /// 舉手的輸入框（換張也留著）
    pub(crate) hand_q: Option<Entity<InputState>>,
    pub(crate) _hand_sub: Option<Subscription>,
    pub(crate) hand_ticking: bool,
    /// 送不出去的那一題和它帶的手寫板：「再送一次」用
    pub(crate) hand_retry: Option<(String, Option<PendingInk>)>,
    /// 按住說話舉手：錄音中、放開後聽寫中
    pub(crate) hand_rec: Option<Recorder>,
    pub(crate) hand_hearing: bool,
    /// 第幾次聽寫：聽寫中再按一下就取消，晚到的結果不理
    pub(crate) hand_hears: u64,
    /// 舉手的答案念的每一句、念到第幾句、正在念（含暫停）；念到一半換人念就加 answer_no
    pub(crate) answer: Vec<String>,
    /// answer 每句的語氣（老師的臉）
    pub(crate) answer_feels: Vec<Option<String>>,
    pub(crate) answer_at: usize,
    pub(crate) answering: bool,
    /// 答案寫到哪念到哪：後面寫好的接著念；按停、換去聽別的就不接
    pub(crate) answer_on: bool,
    pub(crate) answer_no: u64,
    /// 交給念稿了、還沒有聲音：從什麼時候開始等的
    pub(crate) answer_prep: Option<Instant>,
    /// answer 每句是哪一題、在那題回答的原文哪一段：念到哪句就標哪句
    pub(crate) answer_spots: Vec<(i64, Range<usize>)>,
    /// 他錄音、聽寫時老師寫好的先排著不念：錄完（[`Root::hand_prepare`]）接著念
    pub(crate) talk_held: bool,
    /// 他說了「等一下」：老師停著安靜等，他說「繼續」或問別的才接
    pub(crate) wait: bool,
    /// 聊到一半按了結束：這題還在寫的照樣寫完，不念；下一題再念
    pub(crate) hush: bool,
    /// 講到一半先去回答他：答完接著講（自己按暫停的不算）
    pub(crate) resume: bool,
    /// 這次停下來是在問 Natasha：她答完念完也接著講（她念到一半被按停的不算）
    pub(crate) asked_her: bool,
    /// 安靜幾秒就接著講（[`Root::lecture_wait`] 盯著）
    pub(crate) go_on: seat::GoOn,
    /// 第幾次為了問話停下來：只有最後那次的在盯
    breaks: u64,
    /// 這張捲到哪
    pub(crate) page: ScrollHandle,
    /// 分兩欄時黑板自己捲到哪
    board: ScrollHandle,
    /// 剛舉手：老師邊寫邊跟到底，自己一捲就不跟
    pub(crate) follow: bool,
    /// 換了一句在講的：下次畫時捲到看得到那一段
    seek: Rc<Cell<bool>>,
    /// 自己捲走了：不跟著念到的那句捲，問下一題、按上下句再跟
    pub(crate) away: bool,
}

impl Deref for Seat {
    type Target = seat::Seat;
    fn deref(&self) -> &seat::Seat {
        &self.core
    }
}

impl DerefMut for Seat {
    fn deref_mut(&mut self) -> &mut seat::Seat {
        &mut self.core
    }
}

impl Seat {
    /// 老師的手寫板和同步鈕只會跟著實際顯示的投影片出現。
    pub(crate) fn board_slide(&self) -> Option<&Slide> {
        if self.note.is_some() || (self.loading && self.resp.is_none()) {
            return None;
        }
        self.slide()
    }

    /// 按著說話在錄、在聽寫
    fn talking(&self) -> bool {
        self.hand_rec.is_some() || self.hand_hearing
    }

    /// 現在沒出聲、等一下會自己念：答案還在寫，或那幾秒安靜完接著講（這時拔了耳機，不會突然從喇叭講起來）
    fn speaks_soon(&self) -> bool {
        self.hand.asking && !self.hush || self.go_on.waiting()
    }
}

/// 黑板多寬以上，畫好的點陣圖放在字的右邊
const PAINT_BESIDE: f32 = 520.;
/// 黑板這麼寬，圖就占一半多一點
const PAINT_WIDE: f32 = 800.;
/// 黑板、回答裡的圖最高多少
pub(crate) const FIG_H: f32 = 440.;

pub(crate) fn svg_image(svg: &str) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into()))
}

/// 後端照黑板的粉筆色畫、沒有底的圖（黑板上的、回答裡的）。
/// 流程圖是 App 自己畫的、有白底（nook_core::hand 的 drawn），畫好的點陣圖也有自己的底，都不算
pub(crate) fn chalky(f: &Image) -> bool {
    f.format == ImageFormat::Svg && !String::from_utf8_lossy(f.bytes()).contains("nook-mermaid-")
}

/// 圖的底：粉筆色的在淺色主題墊一塊深色
pub(crate) fn fig_back(f: &Image, t: &Tokens) -> gpui_kit::Div {
    div().when(!t.dark && chalky(f), |d| {
        d.bg(rgb(CHALKBOARD))
            .rounded(px(crate::ui::CARD_R))
            .p(px(16.))
    })
}

fn fig_view(f: &Arc<Image>, tall: f32, t: &Tokens) -> gpui_kit::Div {
    fig_back(f, t).child(fit(ImageSource::Image(f.clone()), tall))
}

pub(crate) fn fit(src: ImageSource, tall: f32) -> gpui_kit::Img {
    img(src)
        .max_h(px(tall))
        .w_full()
        // 沒寫高的話 gpui 的框照 SVG 原本的高，圖照寬放大，底下會跑出框
        .h_full()
        .mx_auto()
        .object_fit(ObjectFit::Contain)
}

fn figures(slides: &[Slide]) -> HashMap<usize, Arc<Image>> {
    (slides.iter().enumerate())
        .filter_map(|(i, x)| {
            let svg = x.figure.as_ref()?.svg.as_ref()?;
            Some((i, svg_image(svg)))
        })
        .collect()
}

impl Root {
    /// 他按了「上課」：課拿回來就開始聽，不用先按一直聊。開 App 接回來的不算
    pub(crate) fn enter_seat(&mut self, tutor: String, cx: &mut Context<Self>) {
        self.open_seat(tutor, cx);
        if let Some(s) = self.classroom.seat.as_mut() {
            s.came = true;
        }
    }

    pub(crate) fn open_seat(&mut self, tutor: String, cx: &mut Context<Self>) {
        self.chat_end(With::Teacher, None, cx);
        self.classroom.seat = Some(Seat {
            core: seat::Seat {
                tutor,
                ..Default::default()
            },
            ..Default::default()
        });
        self.classroom.ask_natasha = false;
        // 上一堂沒送出去的那句不帶到這一堂
        self.classroom.unsaid = None;
        self.load_seat(cx);
    }

    /// 開 App 接回來的這堂：老師先停著，按「繼續講」才念
    pub(crate) fn seat_still(&mut self) {
        if let Some(s) = self.classroom.seat.as_mut() {
            (s.paused, s.back) = (true, true);
        }
    }

    /// 這張和下一張畫好的點陣圖（後端給網址）：還沒有就去拿；拿不到的，翻回來再拿一次
    fn seat_paint(&mut self, cx: &mut Context<Self>) {
        self.spin_load(cx);
        let (Some(api), Some(s)) = (self.api.clone(), self.classroom.seat.as_mut()) else {
            return;
        };
        for n in [s.at, s.at + 1] {
            let fig = s.core.slides.get(n).and_then(|x| x.figure.as_ref());
            let Some(url) = fig.and_then(|f| f.url.clone()) else {
                continue;
            };
            let depth = fig.and_then(|f| f.depth.clone());
            if s.figs.contains_key(&n) || !s.painting.insert(url.clone()) {
                continue;
            }
            let (api, tutor) = (api.clone(), s.tutor.clone());
            cx.spawn(async move |this, cx| {
                let (a, u) = (api.clone(), url.clone());
                let got = cx
                    .background_executor()
                    .spawn(async move { a.lesson_paint(&u).ok().and_then(crate::library::cover) })
                    .await;
                let pic = got.clone();
                let on = this.update(cx, |r, cx| {
                    let same = r.same_api(&api);
                    let seat = r.classroom.seat.as_mut();
                    let Some(s) = seat.filter(|s| same && s.tutor == tutor) else {
                        return false;
                    };
                    s.painting.remove(&url);
                    cx.notify(); // 沒拿到也要重畫：「載入中」換成拿不到那句
                    let Some(got) = got else { return false };
                    // 等的時候可能換了課：照網址放，不照第幾張
                    for (i, x) in s.core.slides.iter().enumerate() {
                        if x.figure.as_ref().and_then(|f| f.url.as_ref()) == Some(&url) {
                            s.figs.insert(i, got.clone());
                        }
                    }
                    !cx.reduce_motion()
                });
                // 平面圖先出來，深度圖到了才會動；拿不到就一直是平面的
                let (Some(depth), Some(pic), Ok(true)) = (depth, pic, on) else {
                    return;
                };
                let a = api.clone();
                let scene = cx
                    .background_executor()
                    .spawn(async move { deep::open(pic.bytes(), &a.lesson_paint(&depth).ok()?) })
                    .await;
                let _ = this.update(cx, |r, cx| {
                    if let Some(scene) = scene.filter(|_| r.same_api(&api)) {
                        r.classroom
                            .deep
                            .entry(url)
                            .or_insert_with(|| Deep::new(scene));
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn close_seat(&mut self, cx: &mut Context<Self>) {
        self.chat_end(With::Teacher, None, cx);
        if let Some(sp) = &self.classroom.speaker {
            sp.stop();
        }
        self.classroom.mute = None;
        self.classroom.seat = None;
        self.classroom.anim = None;
        self.classroom.ask_natasha = false;
        self.spin_close(cx);
        cx.notify();
    }

    fn load_seat(&mut self, cx: &mut Context<Self>) {
        let n = self.wait("seat", cx);
        let (Some(api), Some(seat)) = (self.api.clone(), self.classroom.seat.as_mut()) else {
            return;
        };
        seat.loading = true;
        seat.note = None;
        let tutor = seat.tutor.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), tutor.clone());
            let got = cx
                .background_executor()
                .spawn(async move { seat::fetch(&a, &t) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                if !r.newest("seat", n) {
                    return;
                }
                // 去下一堂：那是另一堂課，要聊再按一次。錄到一半、還在聽寫、沒送出的都不帶過去
                let now = got
                    .as_ref()
                    .ok()
                    .map(|(x, ..)| x.lesson.as_ref().map(|l| l.id));
                let was = r.classroom.seat.as_ref().and_then(|s| s.lesson_id());
                let next = was.is_some() && now.is_some_and(|id| id != was);
                if next {
                    r.chat_end(With::Teacher, None, cx);
                    r.classroom.unsaid = None;
                }
                let Some(s) = r.classroom.seat.as_mut().filter(|s| s.tutor == tutor) else {
                    return;
                };
                if next {
                    s.hand_rec = None;
                }
                s.loading = false;
                // 還在備課的不等：等好了他可能已經走開
                let came = std::mem::take(&mut s.came);
                s.back &= got.is_err();
                match got {
                    Ok((resp, saved, study)) => {
                        s.load(resp, saved, study);
                        s.figs = figures(&s.slides);
                        if s.slides.is_empty() {
                            r.poll_seat(cx);
                        } else {
                            let at = s.at;
                            r.seat_go(at, cx);
                            r.hand_open(cx);
                            if came {
                                r.hand_came(cx);
                            }
                        }
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    // 接回來的這堂已經沒了：回教室首頁
                    Err(e) if s.back && e.gone() => r.close_seat(cx),
                    Err(e) => s.note = Some(seat::load_failure(&e).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 還在備課（沒有課）：停在這頁時每 10 秒重拿
    fn poll_seat(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        if s.polling || !s.waiting() {
            return;
        }
        s.polling = true;
        let tutor = s.tutor.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(PREP_POLL_MS))
                .await;
            let _ = this.update(cx, |r, cx| {
                let here = r.section == crate::Section::Classroom;
                if let Some(s) = r.classroom.seat.as_mut().filter(|s| s.tutor == tutor) {
                    s.polling = false;
                    if here {
                        r.load_seat(cx);
                    }
                }
            });
        })
        .detach();
    }

    fn seat_go(&mut self, n: usize, cx: &mut Context<Self>) {
        let her = self.lecture_hers();
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        if !s.go(n) {
            return;
        }
        s.turn += 1;
        // 問到一半翻頁：這張從頭講起，不用再按繼續；Natasha 還在答的等她念完（lecture_wait）
        s.wait = false;
        if !her && std::mem::take(&mut s.resume) {
            s.paused = false;
        }
        self.classroom.anim = None;
        let finish = s.wants_finish();
        cx.notify();
        self.seat_paint(cx);
        self.hand_open(cx);
        self.lecture_tick(cx);
        self.save_seat(cx);
        if finish {
            self.finish_seat(0, cx);
        }
    }

    /// 字幕：開了念稿就用老師的聲音念這一句（#603），念完換下一句；沒念（關了、念不出來）講完一句等 line_ms。
    /// 講到最後一句停（不自動翻頁）
    fn lecture_tick(&mut self, cx: &mut Context<Self>) {
        // 換頁、跳句：上一句不念了（沒對白的頁也要停）
        self.seat_quiet();
        // 不在教室就不念、不往下走（課在別頁才載完也是），回來時 lecture_moved 再開始
        if self.section != crate::Section::Classroom {
            return;
        }
        let Some(s) = self.classroom.seat.as_ref().filter(|s| s.lecturing()) else {
            return;
        };
        let lines = s.slide().map(lecture_lines).unwrap_or_default();
        let Some(cur) = lines.get(s.line) else { return };
        let (turn, line, wait) = (s.turn, s.line, line_ms(cur));
        s.seek.set(!s.away);
        let voiced = self.lecture_say(cur.clone(), 0);
        cx.spawn(async move |this, cx| {
            let (mut waited, mut heard) = (0, false);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(LECTURE_POLL_MS))
                    .await;
                waited += LECTURE_POLL_MS;
                let go = this.update(cx, |r, cx| {
                    let s = r.classroom.seat.as_mut()?;
                    if s.turn != turn || s.line != line {
                        return None;
                    }
                    // 他在說話、聊天暫停著：停在這句
                    if r.teacher_held() {
                        waited -= LECTURE_POLL_MS;
                        return Some(false);
                    }
                    let s = r.classroom.seat.as_mut()?;
                    let sp = r.classroom.speaker.as_ref().filter(|_| voiced);
                    match sp.and_then(Speaker::take_error) {
                        Some(None) => {
                            r.expired();
                            return None;
                        }
                        // 這堂就不再念，改看字
                        Some(Some(e)) => {
                            r.classroom.mute = Some(e);
                            cx.notify();
                        }
                        None => {}
                    }
                    heard |= sp.is_some_and(|sp| sp.level() > 0.);
                    let speaking = sp.is_some_and(Speaker::speaking);
                    // 念出聲了：念完停一下就換；拿不到聲音（還沒有、GPU 忙）照字數等
                    let done = !speaking && waited >= if heard { LECTURE_GAP_MS } else { wait };
                    if !done {
                        return Some(false);
                    }
                    // 最後一句念完：控制列換成「從頭再講」
                    cx.notify();
                    if s.next_line() {
                        r.lecture_tick(cx);
                    }
                    Some(true)
                });
                if !matches!(go, Ok(Some(false))) {
                    return;
                }
            }
        })
        .detach();
    }

    /// 停掉正在念的（講解、舉手的答案）
    pub(crate) fn seat_quiet(&mut self) {
        if let Some(sp) = &self.classroom.speaker {
            sp.stop();
        }
        if let Some(s) = self.classroom.seat.as_mut() {
            (s.answering, s.answer_on) = (false, false);
        }
    }

    /// 用這位老師的聲音念一句（接在排著的後面）；設定關了念稿、這堂念不出來就不念。回有沒有排進去
    pub(crate) fn lecture_say(&mut self, text: String, tag: u64) -> bool {
        let (Some(api), Some(s)) = (self.api.clone(), self.classroom.seat.as_ref()) else {
            return false;
        };
        let tutor = api.tutor_voice(&s.tutor);
        // 一直聊時問的一定念（同 Natasha）；講課照念稿的開關
        let on = theme::look().voice || tag > 0 && self.classroom.chat.is_some();
        let held = self.teacher_held();
        let sp = (self.classroom.speaker).get_or_insert_with(|| crate::voice::speaker(api));
        if !on || self.classroom.mute.is_some() {
            return false;
        }
        sp.say_as(tutor, text, tag);
        if held {
            sp.pause(true);
            if let Some(s) = self.classroom.seat.as_mut() {
                s.talk_held |= s.talking();
            }
        }
        true
    }

    /// 老師先不出聲、不往下講：他在錄、在聽寫，一直聊時他開口了還沒講完、暫停著，或他說了「等一下」
    pub(crate) fn teacher_held(&self) -> bool {
        let c = &self.classroom;
        c.chat.as_ref().is_some_and(Chatting::holds)
            || c.seat.as_ref().is_some_and(|s| s.wait || s.talking())
    }

    /// 老師等一下會念、正在念（含暫停、講課兩句中間的空檔）：這時候拔耳機要停
    pub(crate) fn teacher_sounds(&self) -> bool {
        let c = &self.classroom;
        let voice = theme::look().voice || c.chat.is_some();
        let soon = c.seat.as_ref().is_some_and(Seat::speaks_soon);
        voice && c.mute.is_none() && soon
            || self.lecture_voiced()
            || c.speaker.as_ref().is_some_and(Speaker::speaking)
    }

    /// 上課有做到一半的：在講（沒按暫停）、一直聊著、在錄、在答、在念，沒送成的那句、沒存到的進度還在（swap.rs）。
    /// 停在那裡的不算：講到哪一張後端記著
    pub(crate) fn lesson_half(&self) -> bool {
        let c = &self.classroom;
        c.chat.is_some()
            || c.unsaid.is_some()
            || c.speaker.as_ref().is_some_and(Speaker::speaking)
            || c.seat.as_ref().is_some_and(|s| {
                s.talking()
                    || self.section == crate::Section::Classroom && s.lecturing()
                    || s.hand.asking
                    || s.answering
                    || s.wait
                    || s.finishing
                    || s.hand_retry.is_some()
                    || s.unsaved
            })
    }

    /// 正在念講課（兩句中間的空檔也算）：一直聊時不把這個空檔當成輪到他
    pub(crate) fn lecture_voiced(&self) -> bool {
        self.section == crate::Section::Classroom
            && theme::look().voice
            && self.classroom.mute.is_none()
            && !self.teacher_held()
            && self.classroom.seat.as_ref().is_some_and(|s| {
                let lines = s.slide().map_or(0, |x| lecture_lines(x).len());
                !s.paused && s.line + 1 < lines
            })
    }

    /// 老師講到一半先停下來（按住說話舉手、要念舉手的答案）；已經暫停的只停掉正在念的。要繼續按「繼續」
    pub(crate) fn lecture_hold(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        if !s.lecturing() {
            return self.seat_quiet();
        }
        (s.paused, s.resume, s.asked_her) = (true, true, false);
        s.go_on = seat::GoOn::default();
        s.turn += 1;
        cx.notify();
        self.lecture_tick(cx);
        self.lecture_wait(cx);
    }

    /// 為了問話停下來的課：盯到答完、念完、安靜幾秒就接著講（規則在 [`seat::GoOn`]，問老師、問 Natasha 同一份）。
    /// 只放老師的聲音，不碰麥克風
    fn lecture_wait(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        s.breaks += 1;
        let breaks = s.breaks;
        let from = Instant::now();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(LECTURE_POLL_MS))
                .await;
            let more = this.update(cx, |r, cx| {
                let now = r.lecture_break();
                let Some(s) = (r.classroom.seat.as_mut()).filter(|s| s.breaks == breaks) else {
                    return false;
                };
                if !s.resume || !s.paused {
                    s.go_on = seat::GoOn::default();
                    return false;
                }
                let was = s.go_on.waiting();
                let due = s.go_on.due(from.elapsed().as_millis() as u64, now);
                if was != s.go_on.waiting() {
                    cx.notify();
                }
                if due {
                    r.lecture_on(cx);
                }
                !due
            });
            if !more.unwrap_or(false) {
                return;
            }
        })
        .detach();
    }

    /// 課停著是在等 Natasha：問了她，她還沒答完念完
    fn lecture_hers(&self) -> bool {
        (self.classroom.seat.as_ref()).is_some_and(|s| s.resume && s.asked_her) && self.her_turn()
    }

    /// 課停著等問話，這一刻的樣子
    fn lecture_break(&self) -> seat::Break {
        let s = self.classroom.seat.as_ref();
        let speaks = |sp: Option<&Speaker>| sp.is_some_and(|sp| sp.speaking() && !sp.paused());
        seat::Break {
            held: s.is_some_and(|s| s.resume && s.paused),
            told: self.hand_told() || s.is_some_and(|s| s.asked_her) && self.natasha_told(),
            quiet: self.section == crate::Section::Classroom
                && !self.teacher_held()
                && !self.chat_hearing()
                && !self.media_loud()
                && !speaks(self.classroom.speaker.as_ref())
                && !speaks(self.wiki.speaker.as_ref())
                && !self.her_loud()
                && !self.lecture_hers(),
        }
    }

    /// 停在這句等他按，不自己接著講
    pub(crate) fn lecture_stay(&mut self) {
        if let Some(s) = self.classroom.seat.as_mut() {
            (s.resume, s.asked_her) = (false, false);
        }
    }

    /// 一直聊時問了、說了話：正在講的課先停，在念的回答不動
    pub(crate) fn lecture_yield(&mut self, cx: &mut Context<Self>) {
        if self.classroom.seat.as_ref().is_some_and(|s| s.lecturing()) {
            self.lecture_hold(cx);
        }
    }

    /// 接著講：從停的那句
    pub(crate) fn lecture_on(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.classroom.seat.as_mut().filter(|s| s.paused) {
            s.away = false;
            self.lecture_pause(cx);
        }
    }

    /// 換進、換出教室：離開就停在這句，回來從這句念（自己暫停的照樣停著）
    pub(crate) fn lecture_moved(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.classroom.seat.as_mut() {
            s.turn += 1;
            self.lecture_tick(cx);
        }
    }

    /// 換老師念多快（#1294，跟 Natasha 同一個）：正在念的從這句用新的重念，暫停著的還是暫停
    fn lecture_pace(&mut self, pick: Pick, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        if !api.pick_voice(pick) {
            return;
        }
        Self::keep_voice(api, cx);
        cx.notify();
        let sp = self.classroom.speaker.as_ref();
        let (on, paused) = sp.map_or((false, false), |sp| (sp.speaking(), sp.paused()));
        let Some(s) = self.classroom.seat.as_ref().filter(|_| on) else {
            return;
        };
        if !s.answering {
            return self.lecture_seek(s.line, cx);
        }
        self.answer_play(s.answer_at, cx);
        if let Some(sp) = self.classroom.speaker.as_ref().filter(|_| paused) {
            sp.pause(true);
        }
    }

    /// 選老師念多快的鈕；後端沒給清單就不出
    pub(crate) fn pace_menu(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let v = self.api.as_ref()?.voices()?;
        let me = cx.entity().downgrade();
        Some(
            Button::new("seat-pace")
                .small()
                .ghost()
                .label(v.pace()?)
                .dropdown_caret(true)
                .tooltip("老師和 Natasha 念多快")
                .text_color(rgb(t.muted))
                .dropdown_menu_with_anchor(Anchor::BottomRight, move |menu, _, _| {
                    v.speeds.iter().fold(menu, |menu, i| {
                        let (me, on) = (me.clone(), i.id == v.picked.speed);
                        let p = Pick {
                            speed: i.id.clone(),
                            ..v.picked.clone()
                        };
                        let item = PopupMenuItem::new(i.label.clone()).checked(on);
                        menu.item(item.on_click(move |_, _, cx| {
                            let _ = me.update(cx, |r, cx| r.lecture_pace(p.clone(), cx));
                        }))
                    })
                }),
        )
    }

    /// 這堂念不出來時字幕下面那一行小字
    fn voice_note(&self, color: u32) -> Option<gpui_kit::Div> {
        let m = self.classroom.mute.clone()?;
        Some(div().text_size(tx(12.)).text_color(rgb(color)).child(m))
    }

    /// 點字幕跳下一句
    fn lecture_next(&mut self, cx: &mut Context<Self>) {
        let Some(n) = self.classroom.seat.as_ref().map(|s| s.line + 1) else {
            return;
        };
        self.lecture_seek(n, cx);
    }

    /// 跳到第 n 句從頭念（重聽這句也走這裡）；暫停中只換字不念
    fn lecture_seek(&mut self, n: usize, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        if s.set_line(n) {
            s.turn += 1;
            cx.notify();
            self.lecture_tick(cx);
        }
    }

    /// 暫停／繼續老師講解：繼續時這句從頭念
    fn lecture_pause(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        s.toggle_pause();
        (s.wait, s.resume, s.asked_her) = (false, false, false);
        s.turn += 1;
        cx.notify();
        self.lecture_tick(cx);
    }

    /// 靜音（跟設定的「把回覆念出來」同一個開關）：關了照字數換句；開回來再試一次念得出來沒
    fn lecture_mute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_look(|l| l.voice = !l.voice, window, cx);
        self.classroom.mute = None;
        if let Some(s) = self.classroom.seat.as_mut() {
            s.turn += 1;
        }
        self.lecture_tick(cx);
    }

    /// 上課的鍵：空白鍵暫停、←→ 上下句、R 重聽這句、M 靜音（同影音；在念舉手的答案就管那個），選擇題按數字作答
    pub(crate) fn lesson_key(
        &mut self,
        ev: &gpui_kit::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self.classroom.seat.as_ref() else {
            return;
        };
        if self.section != crate::Section::Classroom || ev.keystroke.modifiers.modified() {
            return;
        }
        // 在打字：Esc 離開輸入框，空白、←→ 才回到管念稿
        if crate::ui::typing(window) {
            if ev.keystroke.key == "escape" {
                window.focus(&self.focus, cx);
            }
            return;
        }
        let Some(slide) = s.slide() else { return };
        let key = ev.keystroke.key.as_str();
        // 選擇題：1、2、3… 就是第幾個選項，選過就不再換
        if let (Some(q), Ok(n @ 1..)) = (&slide.quiz, key.parse::<usize>()) {
            if n <= q.choices.len() && !s.state.picked.contains_key(&s.at) {
                self.seat_pick(n - 1, cx);
                cx.stop_propagation();
            }
            return;
        }
        let (line, at) = (s.line, s.answer_at);
        match key {
            "space" if s.answering => self.answer_pause(cx),
            "left" if s.answering => self.answer_seek(at.saturating_sub(1), cx),
            "right" if s.answering => self.answer_seek(at + 1, cx),
            "r" if s.answering => self.answer_seek(at, cx),
            _ if lecture_lines(slide).is_empty() => return,
            "space" => self.lecture_pause(cx),
            "left" => self.lecture_seek(line.saturating_sub(1), cx),
            "right" => self.lecture_seek(line + 1, cx),
            "r" => self.lecture_seek(line, cx),
            "m" => self.lecture_mute(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// 講解控制列（像影音）：上一句、暫停、下一句、每句一格可點、重聽、靜音
    fn lecture_bar(
        &self,
        s: &Seat,
        slide: &Slide,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let n = lecture_lines(slide).len();
        if n == 0 {
            return None;
        }
        // 講完了：跟暫停一樣是播放的樣子，按了從頭再講
        let (line, paused, voice) = (s.line, s.paused || s.told, theme::look().voice);
        let (go, tip) = match (s.told, s.paused) {
            (true, _) => ("從頭再講", "從頭再講（空白鍵）"),
            (_, true) => ("繼續講", "繼續講（空白鍵）"),
            _ => ("暫停", "暫停（空白鍵）"),
        };
        let ticks = (0..n).map(|i| {
            div()
                .id(("seat-line", i))
                .flex_1()
                .h(px(16.))
                .flex()
                .items_center()
                .cursor_pointer()
                .on_click(cx.listener(move |r, _, _, cx| r.lecture_seek(i, cx)))
                .child(
                    div()
                        .w_full()
                        .h(px(4.))
                        .rounded(px(2.))
                        .bg(rgb(if i <= line { t.accent } else { t.line })),
                )
        });
        let icon = |id: &'static str, i: IconName, tip: &'static str| {
            Button::new(id).small().ghost().icon(i).tooltip(tip)
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .pb(px(8.))
                .child(
                    icon("seat-line-prev", IconName::ChevronLeft, "上一句（←）")
                        .disabled(line == 0)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.lecture_seek(line.saturating_sub(1), cx)
                        })),
                )
                .child(
                    Button::new("seat-line-play")
                        .small()
                        .primary()
                        .icon(if paused {
                            IconName::Play
                        } else {
                            IconName::Pause
                        })
                        .accessibility_label(go)
                        .tooltip(tip)
                        .on_click(cx.listener(|r, _, _, cx| r.lecture_pause(cx))),
                )
                .child(
                    icon("seat-line-next", IconName::ChevronRight, "下一句（→）")
                        .disabled(line + 1 >= n)
                        .on_click(cx.listener(move |r, _, _, cx| r.lecture_seek(line + 1, cx))),
                )
                .child(div().flex_1().flex().gap(px(4.)).children(ticks))
                .child(
                    div()
                        .text_size(tx(13.))
                        .text_color(rgb(t.muted))
                        .child(format!("{}/{n}", line + 1)),
                )
                .child(
                    Button::new("seat-line-again")
                        .small()
                        .ghost()
                        .icon(Lucide::Repeat1)
                        .tooltip("重聽這句（R）")
                        .on_click(cx.listener(move |r, _, _, cx| r.lecture_seek(line, cx))),
                )
                .children(self.pace_menu(t, cx))
                .child(
                    Button::new("seat-line-mute")
                        .small()
                        .ghost()
                        .icon(if voice {
                            Lucide::Volume2
                        } else {
                            Lucide::VolumeX
                        })
                        .accessibility_label(if voice { "靜音" } else { "念出來" })
                        .tooltip(if voice {
                            "靜音（M）"
                        } else {
                            "念出來（M）"
                        })
                        .on_click(cx.listener(|r, _, w, cx| r.lecture_mute(w, cx))),
                )
                .into_any_element(),
        )
    }

    /// 存看到第幾張和作答：1 秒內只送最後一次；關掉上課也會送出最後那份
    fn save_seat(&mut self, cx: &mut Context<Self>) {
        // 排程那刻就記住是哪個帳號：1 秒內登出換帳號，舊的進度不會寫進新帳號
        let (Some(api), Some(s)) = (self.api.clone(), self.classroom.seat.as_mut()) else {
            return;
        };
        let Some(p) = s.progress() else {
            return;
        };
        s.dirty += 1;
        let (dirty, tutor) = (s.dirty, s.tutor.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SAVE_MS))
                .await;
            let _ = this.update(cx, |r, cx| {
                let newer = r
                    .classroom
                    .seat
                    .as_ref()
                    .is_some_and(|s| s.tutor == tutor && s.dirty != dirty);
                if !newer {
                    r.seat_write(api, tutor, true, cx, move |a, t| {
                        a.save_lesson_progress(t, &p)
                    });
                }
            });
        })
        .detach();
    }

    /// 背景寫一筆；401 回登入，其他失敗寫在黑板上面一行，不擋著上課
    fn seat_write(
        &mut self,
        api: Arc<Client>,
        tutor: String,
        // 存進度（翻一張）：後端記到才算今天上過，先在畫面上接上
        counts_day: bool,
        cx: &mut Context<Self>,
        f: impl FnOnce(&Client, &str) -> ApiResult<()> + Send + 'static,
    ) {
        if !self.same_api(&api) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), tutor.clone());
            let got = cx
                .background_executor()
                .spawn(async move { f(&a, &t) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let seat = r.classroom.seat.as_mut().filter(|s| s.tutor == tutor);
                if let Some(s) = seat.filter(|_| counts_day) {
                    s.unsaved = got.is_err();
                }
                let note = match got {
                    Ok(()) if counts_day => {
                        if let Some(s) = r.classroom.seat.as_mut().filter(|s| s.tutor == tutor) {
                            s.did = Some(lesson::tpe_day(now_secs()));
                            cx.notify();
                        }
                        return;
                    }
                    Ok(()) => return,
                    Err(ApiError::Unauthorized) => return r.expired(),
                    Err(e) => write_failure(&e),
                };
                if let Some(s) = r.classroom.seat.as_mut().filter(|s| s.tutor == tutor) {
                    s.write_note = Some(note);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 翻到最後一張：記上完、判過關。pending（還在判過關）15 秒後重送
    fn finish_seat(&mut self, tries: u32, cx: &mut Context<Self>) {
        let (Some(api), Some(s)) = (self.api.clone(), self.classroom.seat.as_mut()) else {
            return;
        };
        let Some(id) = s.lesson_id() else { return };
        s.finishing = true;
        let tutor = s.tutor.clone();
        cx.spawn(async move |this, cx| {
            if tries > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(FINISH_RETRY_MS))
                    .await;
            }
            let (a, t) = (api.clone(), tutor.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.finish_lesson(&t, id) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let Some(s) = r
                    .classroom
                    .seat
                    .as_mut()
                    .filter(|s| s.lesson_id() == Some(id))
                else {
                    return;
                };
                s.finishing = false;
                match got {
                    Ok(e) => {
                        let again = e.pending && tries + 1 < FINISH_TRIES;
                        s.end = Some(e);
                        if again {
                            r.finish_seat(tries + 1, cx);
                        }
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => s.write_note = Some(write_failure(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn seat_pick(&mut self, pick: usize, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        if s.state.picked.contains_key(&s.at) {
            return; // 選過就不換
        }
        let answer = s.pick(pick);
        let ok = (s.slide().and_then(|x| x.quiz.as_ref())).map(|q| q.answer == pick);
        let tutor = s.tutor.clone();
        if let (Some(_), Some(ok)) = (&answer, ok) {
            self.teacher_react(ok);
        }
        // 選了就講：從講解第一句念，畫面捲到那裡（還在念的回答停掉，同手機）；Natasha 還在答就等她念完
        self.seat_quiet();
        if let Some(s) = self.classroom.seat.as_mut() {
            s.turn += 1;
            s.away = false;
        }
        if self.her_turn() {
            self.lecture_hold(cx);
            if let Some(s) = self.classroom.seat.as_mut() {
                s.asked_her = s.resume;
            }
        } else {
            self.lecture_tick(cx);
        }
        cx.notify();
        if let (Some(a), Some(api)) = (answer, self.api.clone()) {
            self.seat_write(api, tutor, false, cx, move |c, t| c.lesson_answer(t, &a));
        }
        self.save_seat(cx);
    }

    fn seat_reveal(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.classroom.seat.as_mut() {
            s.reveal = true;
            cx.notify();
        }
    }

    fn seat_grade(&mut self, g: SelfGrade, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.seat.as_mut() else {
            return;
        };
        let answer = s.grade(g);
        let tutor = s.tutor.clone();
        cx.notify();
        if let (Some(a), Some(api)) = (answer, self.api.clone()) {
            self.seat_write(api, tutor, false, cx, move |c, t| c.lesson_answer(t, &a));
        }
        self.save_seat(cx);
    }

    /// 延伸閱讀點了開書：書架上的照書架開，不在書架的照書卡的格式；課停在這張，回來接著上
    fn seat_book(&mut self, b: &BookCard, cx: &mut Context<Self>) {
        let Some(id) = b.doc_id else { return };
        let on_shelf = match &self.shelf {
            crate::Shelf::Ready(l) => l.iter().find(|x| u64::try_from(x.id) == Ok(id)).cloned(),
            _ => None,
        };
        let kind = b.file_type.as_deref().and_then(BookKind::from_ext);
        match (on_shelf, kind) {
            (Some(x), _) => {
                self.go_read(cx);
                self.open_book(&x, cx);
            }
            (None, Some(kind)) => {
                self.go_read(cx);
                self.open(id, kind, b.title.clone().into(), None, cx);
            }
            (None, None) => {
                if let Some(s) = self.classroom.seat.as_mut() {
                    s.write_note = Some(NOT_ON_SHELF.into());
                }
                cx.notify();
            }
        }
    }

    fn seat_sure(&mut self, sure: bool, cx: &mut Context<Self>) {
        if let Some(s) = self.classroom.seat.as_mut() {
            s.toggle_sure(sure);
            cx.notify();
        }
    }

    // ── 畫 ──

    pub(crate) fn seat_view(
        &self,
        width: f32,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(s) = self.classroom.seat.as_ref() else {
            return div().into_any_element();
        };
        let title = s
            .resp
            .as_ref()
            .and_then(|r| r.lesson.as_ref())
            .map_or(String::new(), |l| l.title.clone());
        let top = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                Button::new("seat-back")
                    .small()
                    .ghost()
                    .label("‹ 回教室")
                    .on_click(cx.listener(|r, _, _, cx| r.close_seat(cx))),
            )
            .child(
                div()
                    .text_size(tx(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(title),
            )
            .children(
                s.study
                    .as_ref()
                    .and_then(|x| streak_view(x, s.did.as_deref(), t)),
            );
        let body: AnyElement = if let Some(n) = &s.note {
            self.seat_message(n.clone(), true, t, cx)
        } else if s.loading && s.resp.is_none() {
            match self.late("seat", t, cx, Self::load_seat) {
                Some(d) => d.into_any_element(),
                None => self.seat_message("讀取中…".into(), false, t, cx),
            }
        } else if s.slides.is_empty() {
            self.seat_message(seat::empty_words(s).into(), false, t, cx)
        } else {
            self.seat_board(s, width, t, window, cx)
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(top)
            .children(
                s.write_note
                    .clone()
                    .map(|n| div().text_size(tx(12.)).text_color(rgb(t.warn)).child(n)),
            )
            .child(body)
            .into_any_element()
    }

    fn seat_message(
        &self,
        text: SharedString,
        retry: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(div().text_color(rgb(t.muted)).child(text))
            .when(retry, |d| {
                d.child(
                    Button::new("seat-retry")
                        .small()
                        .label("再試一次")
                        .on_click(cx.listener(|r, _, _, cx| r.load_seat(cx))),
                )
            })
            .into_any_element()
    }

    fn seat_board(
        &self,
        s: &Seat,
        width: f32,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(slide) = s.board_slide() else {
            return div().into_any_element();
        };
        // 老師站在右下角（同 Natasha），黑板是主角；老師不會上場就不留位置
        let teacher = (self.classroom.teacher.as_ref()).filter(|x| !x.failed());
        // 夠寬就分兩欄：講解、舉手問過的在黑板右邊；沒有東西放右邊時黑板用滿
        let talk = explain(s, slide, t, cx);
        let hand = self.hand_view(s, t, window, cx);
        let two = width >= TWO_W && (talk.is_some() || hand.is_some());
        let text = if two {
            self.seat_board_w(board_auto(width, slide))
        } else {
            width
        };
        let loud = self.chat_glow(With::Teacher);
        // 在念的時候跟著念到的那句（hand.rs 的 keep_up）
        if s.follow && !s.answering {
            s.page.scroll_to_bottom();
        }
        let col = || div().flex().flex_col().gap(px(16.));
        let left = col()
            .children(s.end_here().map(|e| end_line(e, t, cx)))
            .child(self.board(s, slide, text, if two { &s.board } else { &s.page }, t, cx));
        // 分兩欄時黑板自己一欄、自己捲：右邊的回答越寫越長，黑板還在原位看得到
        let (board, talk) = if two {
            let board = div()
                .id(("seat-board", s.at))
                .flex_none()
                .w(px(text + BLEED))
                .h_full()
                .overflow_y_scroll()
                .track_scroll(&s.board)
                .ml(px(-BLEED))
                .pl(px(BLEED))
                .pt(px(2.))
                .child(left.min_h_full().pb(px(24.)));
            (Some(board), col().children(talk).children(hand))
        } else {
            (None, left.children(talk).children(hand))
        };
        // 字這欄自己捲：老師和換頁的鈕一直在原位
        let page = div()
            .id(("seat-page", s.at))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&s.page)
            .on_scroll(cx.listener(|r, _, _, _| {
                if let Some(s) = r.classroom.seat.as_mut() {
                    (s.follow, s.away) = (false, true);
                }
            }))
            .min_w_0()
            .when(!two, |d| d.ml(px(-BLEED)).pl(px(BLEED)))
            .pt(px(2.))
            .pr(px(4.))
            // 講解自己有 24 的左右邊（上下排時對齊黑板裡的字），分兩欄時收掉一些，不跟黑板隔太開
            .child((talk.min_h_full().pb(px(24.))).when(two, |d| d.mx(px(-16.))));
        let page = div()
            .flex_1()
            .min_h_0()
            .flex()
            .when(!two, |d| d.gap(px(TWO_GAP)))
            .children(board)
            // 中間可以拖；雙擊回到照內容自動分
            .when(two, |d| {
                d.child(
                    (div().flex_none().h_full().px(px(TWO_GAP / 2.))).child(self.splitter_at(
                        &crate::split::SEAT_BOARD,
                        text,
                        t,
                        cx,
                    )),
                )
            })
            .child(page);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(16.))
            // 有深度圖的：滑鼠在這一頁移動，圖跟著偏一點
            .when(self.deep_now(slide).is_some(), |d| {
                d.on_mouse_move(cx.listener(|r, ev: &MouseMoveEvent, w, cx| {
                    r.deep_look(ev.position, w, cx);
                }))
            })
            // 拖著模型轉：滑鼠跑出那一格也照樣跟
            .when(self.spin_held(), |d| {
                d.on_mouse_move(cx.listener(|r, ev: &MouseMoveEvent, _, cx| {
                    r.spin_drag(ev.position, ev.dragging(), cx);
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|r, _, _, cx| r.spin_grab(None, cx)),
                )
            })
            .child(self.seg_bar(s, t, cx))
            .child(page)
            // 只有最下面這一段讓給老師：字幕、舉手那列就在她旁邊
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_end()
                    .gap(px(32.)) // 她指圖時手往左伸 30 點，不蓋住「一直聊」和音量
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .pb(px(14.))
                            .children(self.ink_pane(With::Teacher, t, cx))
                            .child(self.hand_bar(s, t, window, cx))
                            // 在念回答時換成念回答的那一排，不排兩列
                            .children(if s.answering {
                                self.answer_bar(s, t, cx)
                            } else {
                                self.lecture_bar(s, slide, t, cx)
                            }),
                    )
                    .children(teacher.map(|x| corner(x.frame(), "師", loud, x.reaching(), t))),
            )
            .into_any_element()
    }

    /// 黑板：位置、小標、標題、要點或選項或先想再看、圖、字幕
    fn board(
        &self,
        s: &Seat,
        slide: &Slide,
        width: f32,
        page: &ScrollHandle,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = t.board();
        let place = slide.place.as_ref().map(|p| {
            let k = if width >= 1000. {
                0
            } else if width >= 700. {
                1
            } else {
                2
            };
            p[k].clone()
        });
        let mut b = ui::card(t)
            .rounded(px(crate::ui::CARD_R))
            .bg(rgb(c.bg))
            .p(px(24.))
            .flex_grow(1.)
            .flex_shrink(0.)
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_color(rgb(c.ink))
            .children(place.map(|p| div().text_size(tx(12.)).text_color(rgb(c.faint)).child(p)))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .items_baseline()
                    .child(
                        div()
                            .text_size(tx(13.))
                            .text_color(rgb(c.tag))
                            .child(slide.tag.clone()),
                    )
                    .children(
                        slide
                            .seg
                            .clone()
                            .map(|g| div().text_size(tx(12.)).text_color(rgb(c.faint)).child(g)),
                    ),
            )
            .child(chalk(&slide.head, 24., c.ink).font_weight(FontWeight::SEMIBOLD));
        if slide.quiz.is_some() {
            b = b.child(self.choices(s, slide, &c, cx));
        } else if slide.ask.is_some() {
            b = b.child(self.think_first(s, slide, &c, cx));
        } else {
            // 沒寫到的先淡淡的（想先看就看得到），一行一行寫亮；系統關掉動畫就直接是寫好的
            let still = cx.reduce_motion();
            let at = s.at;
            let steps = steps_on_board(slide).then_some(&slide.blocks);
            // 示範：念到哪一步、哪一句標在黑板上（講解那欄沒有這些字）
            let said = steps.and_then(|_| said_now(s, slide));
            b = b.children(board_lines(slide).into_iter().enumerate().map(|(i, l)| {
                let step = steps.and_then(|b| b.get(i));
                let mark = match step {
                    Some(b) => (div().text_size(tx(13.)).text_color(rgb(c.tag)))
                        .w(tx(56.))
                        .pt(px(3.))
                        .child(b.label.clone()),
                    None => div().text_color(rgb(c.good)).child("•"),
                };
                let l = step.map_or(l, |b| b.text.clone());
                let on = said.as_ref().filter(|m| m.block == i);
                let at_step = on.map(|_| seek_here(s, page));
                let on = on.map(|m| (m.line, m.range.clone(), c.tag));
                // 延伸閱讀在書庫的：點了開書
                let book = slide.books.get(i).cloned().flatten();
                let line = div()
                    .id(("seat-item", i))
                    .relative()
                    .children(at_step)
                    .flex()
                    .gap(px(8.))
                    .max_w(px(LINE_W))
                    .child(mark.flex_none())
                    // 沒有 min_w_0 就照整句的寬，不換行，衝出黑板
                    // 可以開的書不撐滿，「打開」才會緊跟在書名後面
                    .child(
                        styled_text_at(&l, 17., c.ink, on)
                            .min_w_0()
                            .when(book.is_none(), |d| d.flex_1()),
                    )
                    .when_some(book, |d, b| {
                        let h = rgb(c.hover);
                        d.items_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(move |d| d.bg(h))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(tx(13.))
                                    .text_color(rgb(c.tag))
                                    .child("打開"),
                            )
                            .on_click(cx.listener(move |r, _, _, cx| r.seat_book(&b, cx)))
                    });
                if still {
                    return line.into_any_element();
                }
                let turn = (i + 1) as f32;
                line.with_animation(
                    SharedString::from(format!("seat-line-{at}-{i}")),
                    Animation::new(Duration::from_secs_f32(WRITE * turn)),
                    move |d, k| d.opacity(0.35 + 0.65 * (k * turn - (turn - 1.)).max(0.)),
                )
                .into_any_element()
            }));
        }
        let paint = (slide.figure.as_ref()).filter(|f| f.svg.is_none() && f.url.is_some());
        let deep = self.deep_now(slide).map(ImageSource::Render);
        let board_pic = |f: &Arc<Image>, tall: f32| match &deep {
            Some(d) => div().child(fit(d.clone(), tall)),
            None => fig_view(f, tall, t),
        };
        // 黑板拖窄了圖裡的字會小到看不清：點一下放大
        let board_pic = |f: &Arc<Image>, tall: f32| {
            let big = f.clone();
            (board_pic(f, tall).id("board-fig").cursor_pointer())
                .tooltip(|w, cx| Tooltip::new("點一下放大").build(w, cx))
                .on_click(move |_, _, cx| cx.set_global(BigFig(Some(big.clone()), None)))
        };
        if let Some(p) = paint.filter(|_| width >= PAINT_BESIDE) {
            // 夠寬：畫好的圖放在字的右邊，跟標題、要點同一眼看完；還沒到先留位子
            // 黑板寬了字也不會變長：圖多分一點，下面才不會空一大塊
            let w = width * if width >= PAINT_WIDE { 0.52 } else { 0.42 };
            let h = w * 0.75;
            let pic = match s.figs.get(&s.at) {
                Some(f) => board_pic(f, h).into_any_element(),
                None => {
                    let asking = p.url.as_ref().is_some_and(|u| s.painting.contains(u));
                    (div().h(px(h)).flex().items_center().justify_center())
                        .rounded(px(crate::ui::CARD_R))
                        .border_1()
                        .border_color(rgb(c.rule))
                        .text_size(tx(13.))
                        .text_color(rgb(c.faint))
                        .child(if asking {
                            "圖載入中…"
                        } else {
                            "圖拿不到，翻到別張再翻回來會再試一次"
                        })
                        .into_any_element()
                }
            };
            b = b.relative().pr(px(w + 44.)).min_h(px(h + 80.)).child(
                (div().absolute().top(px(24.)).right(px(24.)).w(px(w)))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(pic)
                    .children(
                        p.what
                            .clone()
                            .map(|w| div().text_size(tx(13.)).text_color(rgb(c.faint)).child(w)),
                    ),
            );
        } else if let Some(f) = s.figs.get(&s.at) {
            // 畫好的點陣圖下面寫圖說（svg 的字已經在圖裡）
            let told = (slide.figure.as_ref())
                .filter(|f| f.svg.is_none())
                .and_then(|f| f.what.clone());
            // 照片一樣的圖放大不會更清楚，矮視窗縮到跟標題、要點同一眼看完；svg 有小字，照舊
            let see = f32::from(s.page.bounds().size.height);
            let tall = match &told {
                Some(_) if see > 0. => (see * 0.5).clamp(180., 440.),
                _ => FIG_H,
            };
            b = b
                .child(board_pic(f, tall))
                .children(told.map(|w| div().text_size(tx(13.)).text_color(rgb(c.faint)).child(w)));
        } else if let Some(w) = slide.figure.as_ref().and_then(|f| f.what.clone()) {
            b = b.child(
                div()
                    .text_size(tx(13.))
                    .text_color(rgb(c.faint))
                    .child(format!("（圖：{w}）")),
            );
        }
        b = b.children((slide.prop.as_ref()).map(|p| self.spin_view(p, &c, cx)));
        b = b.children(slide.anim.clone().map(|a| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    Button::new("seat-anim")
                        .icon(Lucide::Play)
                        .label("播動畫")
                        .on_click(cx.listener({
                            let a = a.clone();
                            move |r, _, w, cx| r.open_anim(&a, w, cx)
                        })),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(tx(13.))
                        .text_color(rgb(c.faint))
                        .child(a.caption),
                )
        }));
        b.children(spoken(s, slide).map(|w| {
            div()
                .id("seat-lecture")
                .mt(px(8.))
                .pt(px(10.))
                .border_t_1()
                .border_color(rgb(c.rule))
                .text_size(tx(14.))
                .text_color(rgb(c.faint))
                .cursor_pointer()
                .on_click(cx.listener(|r, _, _, cx| r.lecture_next(cx)))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(format!("老師：{w}"))
                .children(self.voice_note(c.faint))
        }))
        .into_any_element()
    }

    /// 可以轉的立體模型，下面寫它是什麼、怎麼轉（模型上沒印「AI 做的」，這裡要寫）
    fn spin_view(&self, p: &lesson::Prop, c: &Board, cx: &mut Context<Self>) -> AnyElement {
        let spin = self.classroom.spin.as_ref();
        let small = |s: String| div().text_size(tx(13.)).text_color(rgb(c.faint)).child(s);
        if spin.is_some_and(|s| s.lost) {
            return small("（立體模型拿不到，翻到別張再翻回來會再試一次）".into())
                .into_any_element();
        }
        let shown = spin.and_then(|s| s.frame());
        let ready = shown.is_some();
        let how = if ready {
            "按住拖著轉"
        } else {
            "載入中…"
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .id("seat-spin")
                    .flex_none()
                    .size(px(spin::SIZE))
                    .rounded(px(crate::ui::CARD_R))
                    .bg(rgb(nook_draw::avatar::prop::PAPER))
                    .when(ready, |d| {
                        d.cursor_grab().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|r, ev: &MouseDownEvent, _, cx| {
                                r.spin_grab(Some(ev.position), cx);
                                cx.stop_propagation();
                            }),
                        )
                    })
                    .children(shown.map(|i| img(ImageSource::Render(i)).size_full())),
            )
            .child(small(format!("{}（{how}）", p.told())))
            .into_any_element()
    }

    /// 選擇題：先標有把握／用猜的（可以不標），點選項立刻揭曉
    fn choices(&self, s: &Seat, slide: &Slide, c: &Board, cx: &mut Context<Self>) -> AnyElement {
        let Some(q) = slide.quiz.as_ref() else {
            return div().into_any_element();
        };
        let picked = s.state.picked.get(&s.at).copied();
        let sure = |label: &'static str, v: bool| {
            let on = s.sure == Some(v);
            Button::new(if v { "seat-sure" } else { "seat-guess" })
                .small()
                .map(|b| if on { b.primary() } else { b.outline() })
                .label(label)
                .on_click(cx.listener(move |r, _, _, cx| r.seat_sure(v, cx)))
        };
        let rows = q.choices.iter().enumerate().map(|(i, text)| {
            let color = match picked {
                Some(_) if i == q.answer => c.good,
                Some(p) if p == i => c.wrong,
                Some(_) => c.faint,
                None => c.ink,
            };
            div()
                .id(("seat-choice", i))
                .flex()
                .gap(px(10.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(8.))
                .border_1()
                // 還沒選時框是淡線，選了對錯才上色
                .border_color(rgb(if color == c.good || color == c.wrong {
                    color
                } else {
                    c.rule
                }))
                .text_color(rgb(color))
                .when(picked.is_none(), |d| {
                    d.cursor_pointer()
                        .hover({
                            let h = rgb(c.hover);
                            move |d| d.bg(h)
                        })
                        .on_click(cx.listener(move |r, _, _, cx| r.seat_pick(i, cx)))
                })
                .child(div().flex_none().child(format!("{}.", i + 1)))
                .child(chalk(text, 16., color).flex_1().min_w_0())
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(picked.is_none(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(tx(13.))
                                .text_color(rgb(c.faint))
                                .child("先標有沒有把握（不標也行），再點答案或按數字鍵"),
                        )
                        .child(sure("有把握", true))
                        .child(sure("用猜的", false)),
                )
            })
            .children(rows)
            .into_any_element()
    }

    /// 回顧、照範例做、先預測：先想 → 翻開 → 三格自評
    fn think_first(
        &self,
        s: &Seat,
        slide: &Slide,
        c: &Board,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let graded = s.state.answered.get(&s.at).copied();
        let open = s.opened();
        let mut d = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(slide.ask.as_ref().map(|a| chalk(a, 17., c.ink)));
        if !open {
            return d
                .child(
                    div().flex().child(
                        Button::new("seat-reveal")
                            .label("想好了，翻開")
                            .on_click(cx.listener(|r, _, _, cx| r.seat_reveal(cx))),
                    ),
                )
                .into_any_element();
        }
        d = d.children(slide.body.as_ref().filter(|b| !b.is_empty()).map(|b| {
            div()
                .pl(px(12.))
                .border_l_2()
                .border_color(rgb(c.good))
                .child(chalk(b, 16., c.good))
        }));
        if let Some(labels) = slide.labels {
            let grades = [SelfGrade::Know, SelfGrade::Hard, SelfGrade::Again];
            d = d.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .children(
                        labels
                            .iter()
                            .zip(grades)
                            .enumerate()
                            .map(|(i, (label, g))| {
                                Button::new(("seat-grade", i))
                                    .small()
                                    .map(|b| match graded == Some(g) {
                                        true => b.primary(),
                                        false => b.outline(),
                                    })
                                    .label(*label)
                                    .on_click(cx.listener(move |r, _, _, cx| r.seat_grade(g, cx)))
                            }),
                    ),
            );
        }
        d.into_any_element()
    }

    /// 最下面：分段（點了跳到那段第一張）＋上一張／下一張
    fn seg_bar(&self, s: &Seat, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let labels: Vec<&str> = s.slides.iter().map(|x| seg_of(x.kind)).collect();
        let segs = segments(&labels).into_iter().enumerate().map(|(i, g)| {
            let on = (g.from..g.to).contains(&s.at);
            let from = g.from;
            ui::chip(SharedString::from(format!("seat-seg-{i}")), g.label, on, t)
                .on_click(cx.listener(move |r, _, _, cx| r.seat_go(from, cx)))
        });
        let (at, n) = (s.at, s.slides.len());
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(ui::wrap().flex_1().children(segs))
            .child(
                Button::new("seat-prev")
                    .small()
                    .label("‹")
                    .disabled(at == 0)
                    .on_click(cx.listener(move |r, _, _, cx| r.seat_go(at.saturating_sub(1), cx))),
            )
            .child(
                div()
                    .text_size(tx(13.))
                    .text_color(rgb(t.muted))
                    .child(format!("{}/{n}", at + 1)),
            )
            .child(
                Button::new("seat-next")
                    .small()
                    .primary()
                    .label("›")
                    .disabled(at + 1 >= n)
                    .on_click(cx.listener(move |r, _, _, cx| r.seat_go(at + 1, cx))),
            )
            .into_any_element()
    }
}

/// 一段黑板上的字，有上下標就一段一段排（縮小、上下移）
fn chalk(text: &str, size: f32, color: u32) -> gpui_kit::Div {
    styled_text(text, size, color)
}

pub(crate) fn styled_text(text: &str, size: f32, color: u32) -> gpui_kit::Div {
    styled_text_at(text, size, color, None)
}

/// 講到哪句的底色，跟影音逐字稿正在念的字同一個色系
pub(crate) const SAID_BG: u32 = 0x2e;

/// 同 [`styled_text`]，`mark` 是（第幾行、那行的位元組範圍、強調色）：老師正在講的那句標字色和淡底。
/// 那行有上下標就整行標（範圍跨不同大小的字塊，切不準）
fn styled_text_at(
    text: &str,
    size: f32,
    color: u32,
    mark: Option<(usize, std::ops::Range<usize>, u32)>,
) -> gpui_kit::Div {
    let mut out = div()
        .flex()
        .flex_col()
        .text_size(tx(size))
        .text_color(rgb(color));
    for (li, line) in text.split('\n').enumerate() {
        let rs = runs(line);
        let on = mark.as_ref().filter(|m| m.0 == li);
        if rs.iter().all(|r| r.kind == RunKind::Text) {
            out = out.child(match on {
                Some((_, r, accent)) if line.get(r.clone()).is_some() => {
                    div().child(StyledText::new(line.to_owned()).with_highlights(vec![(
                        r.clone(),
                        HighlightStyle {
                            color: Some(rgb(*accent).into()),
                            background_color: Some(rgba((*accent << 8) | SAID_BG).into()),
                            ..Default::default()
                        },
                    )]))
                }
                _ => div().child(line.to_owned()),
            });
            continue;
        }
        let row = match on {
            Some((_, _, accent)) => div()
                .rounded(px(3.))
                .bg(rgba((*accent << 8) | SAID_BG))
                .text_color(rgb(*accent)),
            None => div(),
        };
        out = out.child(
            row.flex()
                .flex_wrap()
                .items_baseline()
                .children(rs.into_iter().map(|r| {
                    let small = size * lesson::SCRIPT_SCALE;
                    match r.kind {
                        RunKind::Text => div().child(r.t),
                        RunKind::Sub => div()
                            .text_size(tx(small))
                            .relative()
                            .top(px(size * lesson::SUB_DROP))
                            .child(r.t),
                        RunKind::Sup => div()
                            .text_size(tx(small))
                            .relative()
                            .top(px(-size * lesson::SUP_RISE))
                            .child(r.t),
                    }
                })),
        );
    }
    out
}

/// 老師正在講的那一句
fn spoken(s: &Seat, slide: &Slide) -> Option<String> {
    lecture_lines(slide).get(s.line).cloned()
}

/// 老師正在講的那句標在哪；在念老師或 Natasha 的回答時不標（那邊標著，一次只標一處），接著講再回來
fn said_now(s: &Seat, slide: &Slide) -> Option<lesson::LectureMark> {
    let hers = s.asked_her && s.resume;
    (!s.answering && !hers).then(|| lecture_marks(slide).into_iter().nth(s.line))?
}

/// 放在正在講的那一段裡：換了一句就把 `page` 捲到看得到它
fn seek_here(s: &Seat, page: &ScrollHandle) -> impl IntoElement {
    let (seek, page) = (s.seek.clone(), page.clone());
    let look = move |at: Bounds<Pixels>, window: &mut Window, _: &mut App| {
        if seek.take() {
            window.on_next_frame(move |window, _| reveal(at, &page, window));
        }
    };
    canvas(look, |_, _, _, _| {}).absolute().inset_0()
}

/// 示範沒有要點：步驟全文直接寫在黑板上（同 board_lines），下面就不再講一遍
fn steps_on_board(slide: &Slide) -> bool {
    slide.kind == Kind::Demo && slide.bullets.is_empty()
}

/// 沒拖過時黑板多寬：有圖、模型、要作答的給黑板六成；只有幾行要點的少一點，講解那欄字多。
/// 講解一行最寬 LINE_W，再寬的留給黑板
fn board_auto(width: f32, slide: &Slide) -> f32 {
    let room = width - TWO_GAP;
    let full = slide.figure.is_some()
        || slide.prop.is_some()
        || slide.quiz.is_some()
        || slide.ask.is_some()
        || steps_on_board(slide);
    let w = room * if full { 0.6 } else { 0.42 };
    w.max(room - (LINE_W + 48.)).floor()
}

/// 黑板下面的講解：每一格全文、出處；選擇題揭曉後放 why 和選錯那格的提示。什麼都沒有（目標、小結）就不畫
fn explain(s: &Seat, slide: &Slide, t: &Tokens, cx: &mut Context<Root>) -> Option<AnyElement> {
    // 出處就是一頁 Wiki，點了開（同網頁）
    let source = slide.source.as_ref().map(|src| {
        let slug = src.clone();
        div().flex().child(
            div()
                .id("seat-source")
                .text_size(tx(12.))
                .text_color(rgb(t.accent))
                .cursor_pointer()
                .hover(|d| d.underline())
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.open_wiki(slug.clone(), true, cx);
                    r.go(crate::Section::Wiki, cx);
                }))
                .child(format!("出處：{src}")),
        )
    });
    if slide.quiz.is_none() && (slide.blocks.is_empty() || steps_on_board(slide)) {
        return source.map(|x| x.px(px(24.)).into_any_element());
    }
    let mut d = div()
        .px(px(24.))
        .max_w(px(LINE_W + 48.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(ui::heading("講解"));
    if let Some(q) = &slide.quiz {
        match s.state.picked.get(&s.at) {
            None => {
                d = d.child(
                    div()
                        .text_size(tx(13.))
                        .text_color(rgb(t.muted))
                        .child("選了答案才會講"),
                )
            }
            Some(&p) => {
                let ok = p == q.answer;
                d = d.child(
                    div()
                        .text_color(rgb(if ok { t.ok } else { t.warn }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if ok { "答對了" } else { "這題沒選對" }),
                );
            }
        }
    }
    // 老師正在講的那句在第幾格、哪一行（#762）；選擇題選了才有這幾格
    let said = said_now(s, slide);
    for (bi, b) in slide.blocks.iter().enumerate() {
        let on = said.as_ref().filter(|m| m.block == bi);
        d = d.child(
            div()
                .relative()
                .children(on.map(|_| seek_here(s, &s.page)))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(tx(12.))
                        .text_color(rgb(t.accent))
                        .child(b.label.clone()),
                )
                .child(styled_text_at(
                    &b.text,
                    14.,
                    t.fg,
                    on.map(|m| (m.line, m.range.clone(), t.accent)),
                )),
        );
    }
    Some(d.children(source).into_any_element())
}

/// 翻到最後一張的那一行
fn end_line(e: &LessonEnd, t: &Tokens, cx: &mut Context<Root>) -> AnyElement {
    let (head, next, ready) = end_words(e);
    let skills = skill_words(e);
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_color(rgb(t.accent)).child(head))
                .when(!skills.is_empty(), |d| {
                    let words: Vec<String> = skills.into_iter().map(|(w, _)| w).collect();
                    d.child(
                        div()
                            .text_size(tx(13.))
                            .text_color(rgb(t.muted))
                            .child(format!("這一堂每一塊對幾題：{}", words.join(" · "))),
                    )
                })
                .children(next.map(|n| div().text_size(tx(13.)).text_color(rgb(t.muted)).child(n))),
        )
        .when(ready, |d| {
            d.child(
                Button::new("seat-next-lesson")
                    .small()
                    .primary()
                    .label("去下一堂")
                    .on_click(cx.listener(|r, _, _, cx| r.load_seat(cx))),
            )
        })
        .into_any_element()
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// 頂列右邊：「連續 N 天」（今天還沒上多一句）＋近 28 天一天一格
fn streak_view(s: &Study, did: Option<&str>, t: &Tokens) -> Option<AnyElement> {
    let s = lesson::with_today(s, did);
    let (head, tail) = lesson::streak_parts(&s)?;
    let last = s.days.len().saturating_sub(1);
    let cells = s.days.iter().enumerate().map(|(i, on)| {
        let d = div().size(px(7.)).rounded(px(2.));
        // 今天還沒上：空心的一格，看得出就差這格
        if i == last && !on {
            d.border_1().border_color(rgb(t.accent))
        } else {
            d.bg(rgb(if *on { t.accent } else { t.line }))
        }
    });
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .text_size(tx(13.))
                    .text_color(rgb(t.accent))
                    .child(head),
            )
            .children(tail.map(|x| div().text_size(tx(12.)).text_color(rgb(t.muted)).child(x)))
            .child(div().flex().gap(px(2.)).children(cells))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{offline, root, what};

    #[test]
    fn board_sync_has_no_slide_while_loading_or_after_failed_switch() {
        let mut s = Seat::default();
        s.slides.push(Slide::default());
        assert!(s.board_slide().is_some());
        s.loading = true;
        assert!(s.board_slide().is_none());
        s.loading = false;
        s.note = Some("換課失敗".into());
        assert!(s.board_slide().is_none());
        s.note = None;
        s.slides.clear();
        assert!(s.board_slide().is_none());
    }

    /// 進度沒存到：不自己重開；下次存到就不擋。別的寫入（記一題）存到了不算
    #[gpui_kit::test]
    fn unsaved_progress_keeps_it_open(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        offline(&r, cx);
        r.update(cx, |r, _| r.classroom.seat = Some(Seat::default()));
        let write = |day: bool, ok: bool, cx: &mut gpui_kit::VisualTestContext| {
            r.update(cx, |r, cx| {
                let api = r.api.clone().unwrap();
                r.seat_write(api, String::new(), day, cx, move |_, _| {
                    ok.then_some(()).ok_or(ApiError::Network("斷了".into()))
                })
            });
            cx.run_until_parked();
        };
        write(true, false, cx);
        assert_eq!(what(&r, cx), Some("老師在講、在答或在聽"));
        write(false, true, cx);
        assert_eq!(what(&r, cx), Some("老師在講、在答或在聽"));
        write(true, true, cx);
        assert_eq!(what(&r, cx), None);
    }

    /// 答完念完、等幾秒接著講課：那幾秒拔了耳機要當成在念，停下來
    #[test]
    fn 等著接著講課時也算會出聲() {
        let mut s = Seat::default();
        assert!(!s.speaks_soon());
        let b = seat::Break {
            held: true,
            told: true,
            quiet: true,
        };
        assert!(!s.go_on.due(0, b));
        assert!(s.speaks_soon());
    }
}
