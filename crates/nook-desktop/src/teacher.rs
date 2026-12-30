//! 上課時老師站在右下角講，不擋字（同 Natasha，[`crate::stage::corner`]）：寫板書時看著黑板，念到哪句字幕嘴就照那句動。
//! 窄視窗站小一點的。記憶體只養一個人物：老師上場 Natasha 就退下，上課中打開 Natasha 欄則反過來。

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{Context, RenderImage, Task, Window};
use nook_core::lesson::{lecture_lines, lecture_marks, line_ms};
use nook_core::look::Figure;
use nook_core::seat::board_lines;
use nook_draw::avatar::{motion::silent_level, AvatarState, Mood, Side};

use crate::natasha::{last_two, With};
use crate::stage::{Stage, Status};
use crate::voice::Speaker;
use crate::{lesson, theme, Root, Section};

pub(crate) struct Teacher {
    tutor: String,
    stage: Stage,
    /// 現在這張、這張的第幾句，各從什麼時候開始
    page: (usize, Instant),
    line: (usize, Instant),
    frames: u64,
    shown: Option<Arc<RenderImage>>,
    _tick: Task<()>,
}

impl Teacher {
    pub(crate) fn frame(&self) -> Option<Arc<RenderImage>> {
        self.shown.clone()
    }

    pub(crate) fn reaching(&self) -> bool {
        self.stage.reaching()
    }

    /// 模型拿不到或畫不出來：這堂課老師不會上場
    pub(crate) fn failed(&self) -> bool {
        matches!(self.stage.status(), Status::Failed(_))
    }
}

impl Root {
    /// 黑板在畫面上：Natasha 欄先收著，老師有沒有上場都一樣（窄視窗她會蓋住板書）
    pub(crate) fn in_lesson(&self) -> bool {
        self.section == Section::Classroom && self.classroom.seat.is_some()
    }

    /// 這堂課老師上不上場：有課、設定要畫人物、模型沒壞
    fn teacher_wanted(&self) -> bool {
        let Some(s) = self.classroom.seat.as_ref() else {
            return false;
        };
        let failed =
            (self.classroom.teacher.as_ref()).is_some_and(|x| x.tutor == s.tutor && x.failed());
        self.section == Section::Classroom
            && self.api.is_some()
            && theme::look().figure != Figure::Off
            && !s.slides.is_empty()
            && !failed
    }

    /// 他答了題：老師替他高興或可惜一下，沒在講話也演
    pub(crate) fn teacher_react(&self, ok: bool) {
        if let Some(x) = &self.classroom.teacher {
            x.stage.answered(ok);
        }
    }

    /// 老師剛念的兩句（一直聊：聽到的是老師自己就不要）
    pub(crate) fn teacher_words(&self) -> String {
        let Some(s) = self.classroom.seat.as_ref() else {
            return String::new();
        };
        if s.answering {
            return last_two(&s.answer, s.answer_at);
        }
        last_two(&s.slide().map(lecture_lines).unwrap_or_default(), s.line)
    }

    /// 每次畫之前：老師該上場就上場、該退下就退下
    pub(crate) fn teacher_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = self.teacher_wanted() && !self.classroom.ask_natasha;
        let tutor = self.classroom.seat.as_ref().map(|s| s.tutor.clone());
        let old = self.classroom.teacher.as_ref();
        if !on || old.map(|x| &x.tutor) != tutor.as_ref() {
            // 模型拿不到的留著：不要每次畫都再下載一次
            let keep = old.is_some_and(|x| Some(&x.tutor) == tutor.as_ref() && x.failed());
            if !keep {
                if let Some(img) = self.classroom.teacher.take().and_then(|x| x.shown) {
                    let _ = window.drop_image(img);
                }
            }
        }
        if !on {
            return;
        }
        if let (None, Some(api), Some(tutor)) = (&self.classroom.teacher, &self.api, tutor) {
            let now = Instant::now();
            let stage = Stage::start(api.clone(), Some(&tutor));
            self.natasha_rest();
            self.classroom.teacher = Some(Teacher {
                tutor,
                stage,
                page: (usize::MAX, now),
                line: (0, now),
                frames: 0,
                shown: None,
                _tick: cx.spawn(async move |this, cx| loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(33))
                        .await;
                    if this.update(cx, |r, cx| r.teacher_tick(cx)).is_err() {
                        break;
                    }
                }),
            });
        }
        let Some(x) = self.classroom.teacher.as_mut() else {
            return;
        };
        if let Some(f) = x.stage.frame() {
            if let Some(old) = x.shown.take().filter(|s| !Arc::ptr_eq(s, &f)) {
                let _ = window.drop_image(old);
            }
            x.shown = Some(f);
        }
    }

    fn teacher_tick(&mut self, cx: &mut Context<Self>) {
        let still = cx.reduce_motion();
        // 他在講、剛打斷：看著他，嘴不動（同 Natasha）
        let heard = Some(self.chat_state(With::Teacher))
            .filter(|s| matches!(s, AvatarState::Listening | AvatarState::Interrupted));
        let c = &mut self.classroom;
        let (Some(s), Some(x)) = (c.seat.as_ref(), c.teacher.as_mut()) else {
            return;
        };
        let Some(slide) = s.slide() else { return };
        let now = Instant::now();
        // 停著（暫停、「等一下」）：沒在念就不估嘴型
        let held = c.speaker.as_ref().is_some_and(Speaker::paused) || s.wait;
        // 模型還在載：等老師出現再起算，第一張才看得到指黑板
        if x.page.0 != s.at || x.shown.is_none() {
            x.page = (s.at, now);
            x.line = (s.line, now);
        } else if x.line.0 != s.line {
            x.line = (s.line, now);
        }
        let plain = slide.quiz.is_none() && slide.ask.is_none();
        let writing = plain
            && !still
            && x.page.1.elapsed().as_secs_f32() < lesson::WRITE * board_lines(slide).len() as f32;
        // 在念舉手的回答：嘴和臉照回答那句，不照講到一半的講解
        let said = if s.answering {
            let feel = s.answer_feels.get(s.answer_at).cloned().flatten();
            s.answer.get(s.answer_at).cloned().map(|w| (w, feel))
        } else {
            lecture_marks(slide)
                .into_iter()
                .nth(s.line)
                .map(|m| (m.text, m.mood))
        };
        let (words, feel) = said.unzip();
        // 舉手問了、還沒開始念：在想
        let asked = s.hand.asking && !s.answering;
        let mood = feel.flatten().as_deref().and_then(Mood::parse);
        let t = x.line.1.elapsed();
        // 念出聲時嘴照音量動、念完才閉嘴；沒聲音照字數估（#603）
        let voice = c
            .speaker
            .as_ref()
            .filter(|sp| sp.speaking() && !sp.paused())
            .map(Speaker::level);
        // 最後一句不會再換：講完就停
        let words = words.filter(|w| {
            voice.is_some() || (!asked && !held && t < Duration::from_millis(line_ms(w)))
        });
        // 講到這張的圖：轉頭看它、抬手指（念回答時不看，圖是講解那張的）
        let drawn = slide.figure.is_some() && !s.answering && !still;
        x.stage.set(|i| {
            let words = words.filter(|_| heard.is_none());
            let at_figure = drawn && words.as_deref().is_some_and(nook_core::lesson::at_figure);
            i.state = match words {
                _ if heard.is_some() => heard.unwrap_or(AvatarState::Listening),
                Some(_) => AvatarState::Speaking,
                None if asked => AvatarState::Thinking,
                None => AvatarState::Idle,
            };
            i.mood = mood.filter(|_| words.is_some());
            i.words = words.unwrap_or_default();
            i.level = voice.unwrap_or_else(|| silent_level(&i.words, t.as_secs_f64()));
            i.look_at = (writing || at_figure).then_some(Side::Left);
            i.pointing = at_figure;
        });
        let n = x.stage.count.load(Ordering::SeqCst);
        if n != x.frames || (x.shown.is_none() && x.failed()) {
            x.frames = n;
            cx.notify();
        }
    }
}
