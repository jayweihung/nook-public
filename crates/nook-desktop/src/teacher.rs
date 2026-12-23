//! 上課時老師站在黑板右邊講，不擋字（人物同網頁 ClassFigure）：寫板書時指著黑板，念到哪句字幕嘴就照那句動。
//! 畫面夠寬才站。記憶體只養一個人物：老師上場 Natasha 就退下，上課中打開 Natasha 欄則反過來。

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{Context, RenderImage, Task, Window};
use nook_core::lesson::{lecture_marks, line_ms};
use nook_core::look::Figure;
use nook_core::seat::board_lines;
use nook_draw::avatar::{motion::silent_level, AvatarState, Mood, Side};

use crate::stage::{Stage, Status};
use crate::voice::Speaker;
use crate::{lesson, theme, Root, Section};

/// 內容這麼寬老師才站得下（網頁 FIGURE_MIN_W）
const MIN_W: f32 = 1000.;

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

    /// 這堂課老師站不站得下：夠寬、有課、設定要畫人物、模型沒壞
    fn teacher_fits(&self, room: f32) -> bool {
        let Some(s) = self.classroom.seat.as_ref() else {
            return false;
        };
        let failed =
            (self.classroom.teacher.as_ref()).is_some_and(|x| x.tutor == s.tutor && x.failed());
        self.section == Section::Classroom
            && self.api.is_some()
            && room >= MIN_W
            && theme::look().figure != Figure::Off
            && !s.slides.is_empty()
            && !failed
    }

    /// 每次畫之前：老師該上場就上場、該退下就退下。room＝Natasha 欄收起來時內容多寬
    pub(crate) fn teacher_prepare(
        &mut self,
        room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.classroom.view_h = theme::unpx(window.viewport_size().height) - crate::TITLE_H;
        let on = self.teacher_fits(room) && !self.classroom.ask_natasha;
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
        let c = &mut self.classroom;
        let (Some(s), Some(x)) = (c.seat.as_ref(), c.teacher.as_mut()) else {
            return;
        };
        let Some(slide) = s.slide() else { return };
        let now = Instant::now();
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
        let mood = feel.flatten().as_deref().and_then(Mood::parse);
        let t = x.line.1.elapsed();
        // 念出聲時嘴照音量動、念完才閉嘴；沒聲音照字數估（#603）
        let voice = c
            .speaker
            .as_ref()
            .filter(|sp| sp.speaking())
            .map(Speaker::level);
        // 最後一句不會再換：講完就停
        let words = words.filter(|w| voice.is_some() || t < Duration::from_millis(line_ms(w)));
        x.stage.set(|i| {
            i.state = match words {
                Some(_) => AvatarState::Speaking,
                None => AvatarState::Idle,
            };
            i.mood = mood.filter(|_| words.is_some());
            i.words = words.unwrap_or_default();
            i.level = voice.unwrap_or_else(|| silent_level(&i.words, t.as_secs_f64()));
            i.look_at = Some(Side::Left);
            i.pointing = writing;
        });
        let n = x.stage.count.load(Ordering::SeqCst);
        if n != x.frames || (x.shown.is_none() && x.failed()) {
            x.frames = n;
            cx.notify();
        }
    }
}
