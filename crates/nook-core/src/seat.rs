//! 坐在教室裡的這一堂：看到第幾張、作答、翻開沒、字幕講到哪。
//! 規則在這裡（桌面、手機同一份）；計時、連網、畫在各平台。

use crate::api::{ApiError, Client, Result};
use crate::lesson::{
    self, drill_answer, lecture_lines, quiz_answer, recap_answer, Answer, Kind, LessonEnd,
    LessonResp, Progress, SelfGrade, Slide, State, Study,
};

/// 翻完一張多久才存進度（連翻只存最後一張）
pub const SAVE_MS: u64 = 1000;
/// 還在備課時多久重拿一次
pub const PREP_POLL_MS: u64 = 10_000;
/// finish 回 pending（還在判過關）時多久重送、最多幾次（同網頁）
pub const FINISH_RETRY_MS: u64 = 15_000;
pub const FINISH_TRIES: u32 = 120;
/// 課為了一句問話停下來，答完、念完後安靜多久就自己接著講（問老師、問 Natasha 都是這個數）
pub const GO_ON_MS: u64 = 4000;

/// 課為了一句問話停下來以後，這一刻的樣子（各平台填，算在 [`GoOn::due`]）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Break {
    /// 課本來在講、是為了問話才停的。他自己按停的、拔耳機停的不算：那堂課等他按才講
    pub held: bool,
    /// 問的那一題答完也念完了。沒念出來的、他按停的不算
    pub told: bool,
    /// 沒有人在說話、沒在聽他說、沒有還在想的，而且他還在教室這頁
    pub quiet: bool,
}

/// 問完接著講：安靜滿 [`GO_ON_MS`] 才接，中間有一刻不是就重算。只決定課要不要接著講，不碰麥克風
#[derive(Debug, Default)]
pub struct GoOn {
    since: Option<u64>,
}

impl GoOn {
    /// 現在要不要接著講；`now_ms` 是哪個只會往前的鐘都行。回 true 只有一次
    pub fn due(&mut self, now_ms: u64, b: Break) -> bool {
        self.since = (b.held && b.told && b.quiet).then(|| self.since.unwrap_or(now_ms));
        let due = (self.since).is_some_and(|t| now_ms.saturating_sub(t) >= GO_ON_MS);
        if due {
            self.since = None;
        }
        due
    }

    /// 正在數那幾秒（畫面寫「沒有要問就接著講課」）
    pub fn waiting(&self) -> bool {
        self.since.is_some()
    }
}

#[derive(Default)]
pub struct Seat {
    pub tutor: String,
    /// 連續天數（後端給）；did＝這次翻過或答過那天（台北），先在畫面上接上今天
    pub study: Option<Study>,
    pub did: Option<String>,
    /// 寫入被擋（金鑰還沒開寫入）或沒記到那一句：照樣能上
    pub write_note: Option<String>,
    pub resp: Option<LessonResp>,
    pub slides: Vec<Slide>,
    /// 舊格式的課（App 還不會畫）
    pub old: bool,
    pub at: usize,
    pub state: State,
    pub reveal: bool,
    pub sure: Option<bool>,
    /// 字幕講到第幾句
    pub line: usize,
    /// 這張講完了（最後一句念完）：控制列給「從頭再講」，問完話也不用再接著講
    pub told: bool,
    /// 老師講解暫停：不念、不自動換句（換張也照樣停著，跟影音一樣）
    pub paused: bool,
    pub end: Option<LessonEnd>,
    pub finishing: bool,
}

/// 舉手、問 Natasha 那一刻他看到的
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Now {
    /// 板書全文（[`crate::hand::slide_text`]）
    pub text: String,
    pub source: Option<String>,
    /// 老師正講到第幾句（0 起算）；沒有講稿的張（目標、練習…）是 None
    pub sentence: Option<u32>,
}

/// 進教室要拿的：這一堂、上次看到哪、連續天數（拿不到就不畫，不擋上課；備課中輪詢時不拿）
pub fn fetch(api: &Client, tutor: &str) -> Result<(LessonResp, Option<Progress>, Option<Study>)> {
    let (resp, saved) = std::thread::scope(|s| {
        let saved = s.spawn(|| api.lesson_progress(tutor));
        (api.tutor_lesson(tutor), saved.join().unwrap())
    });
    let (resp, saved) = (resp?, saved?);
    let study = (resp.lesson.is_some())
        .then(|| api.tutor_study().ok().flatten())
        .flatten();
    Ok((resp, saved, study))
}

impl Seat {
    pub fn lesson_id(&self) -> Option<i64> {
        self.resp.as_ref()?.lesson.as_ref().map(|l| l.id)
    }

    /// 這一堂的課名；`id` 不是現在這堂、沒有課名是 None
    pub fn title_of(&self, id: &str) -> Option<String> {
        let l = self.resp.as_ref()?.lesson.as_ref()?;
        (l.id.to_string() == id && !l.title.is_empty()).then(|| l.title.clone())
    }

    pub fn slide(&self) -> Option<&Slide> {
        self.slides.get(self.at)
    }

    /// 回顧、練習的答案他看得到了（翻開、或自評過）
    pub fn opened(&self) -> bool {
        self.reveal || self.state.answered.contains_key(&self.at)
    }

    /// 他現在看到的；還沒有板書是 None
    pub fn now(&self) -> Option<Now> {
        let slide = self.slide()?;
        let said = self.line < lecture_lines(slide).len();
        Some(Now {
            text: crate::hand::slide_text(self),
            source: slide.source.clone(),
            sentence: said.then(|| u32::try_from(self.line).ok()).flatten(),
        })
    }

    /// 給 Natasha（後端 SeenLesson）：哪位老師、這一張的 key 和板書（同舉手）、正在講第幾句；還沒有板書是 None
    pub fn seen(&self, selection: Option<String>) -> Option<crate::natasha::LessonAt> {
        let (slide, now) = (self.slide()?, self.now()?);
        Some(crate::natasha::LessonAt {
            tutor: self.tutor.clone(),
            slide_key: crate::hand::slide_key(self.lesson_id(), slide),
            sentence: now.sentence,
            selection,
            text: Some(now.text),
        })
    }

    /// 照現在的作答重排（後面同技能的題位會換難度；作答過的那張不會變）
    fn restack(&mut self) {
        let lesson = self.resp.as_ref().and_then(|r| r.lesson.as_ref());
        let got = lesson.map(|l| lesson::slides(l, &self.state));
        self.old = matches!(got, Some(None));
        self.slides = got.flatten().unwrap_or_default();
    }

    /// 拿到課：進度是這一堂的就接著上，不是就從頭。有課的話接著要 [`Seat::go`] 到 at
    pub fn load(&mut self, resp: LessonResp, saved: Option<Progress>, study: Option<Study>) {
        let id = resp.lesson.as_ref().map(|l| l.id);
        let saved = saved.filter(|p| Some(p.lesson_id) == id);
        self.study = study;
        self.resp = Some(resp);
        self.end = None;
        let slide = saved.as_ref().map_or(0, |p| p.slide);
        self.state = saved.and_then(|p| p.state).unwrap_or_default();
        self.restack();
        self.at = slide.min(self.slides.len().saturating_sub(1));
        self.rewind();
    }

    /// 還沒有課（在備、排著、沒排），或拿到的是舊格式、新的在備：停在這頁時要隔一陣子重拿
    pub fn waiting(&self) -> bool {
        (self.resp.as_ref()).is_some_and(|r| r.lesson.is_none() || self.old && r.preparing)
    }

    /// 翻到第 n 張；沒有這張不動、回 false
    pub fn go(&mut self, n: usize) -> bool {
        if n >= self.slides.len() {
            return false;
        }
        self.at = n;
        self.reveal = false;
        self.sure = None;
        self.rewind();
        true
    }

    /// 這張從第一句講起
    fn rewind(&mut self) {
        (self.line, self.told) = (0, false);
    }

    /// 老師現在在講課（有得講、沒停、還沒講完）
    pub fn lecturing(&self) -> bool {
        !self.paused && !self.told && self.slide().is_some_and(|s| !lecture_lines(s).is_empty())
    }

    /// 控制列那顆播放／暫停：講完了的從頭再講
    pub fn toggle_pause(&mut self) {
        if self.told {
            self.rewind();
            self.paused = false;
        } else {
            self.paused = !self.paused;
        }
    }

    /// 上完這堂的那一段：只在最後一張寫，翻回前面不跟著
    pub fn end_here(&self) -> Option<&LessonEnd> {
        self.end
            .as_ref()
            .filter(|_| self.at + 1 == self.slides.len())
    }

    /// 在最後一張、還沒記上完：要送 finish
    pub fn wants_finish(&self) -> bool {
        self.at + 1 == self.slides.len() && self.end.is_none() && !self.finishing
    }

    /// 選擇題選第幾個（選過的不能改）；有條目 id 的才有要送的作答
    pub fn pick(&mut self, pick: usize) -> Option<Answer> {
        let (id, slide) = (self.lesson_id()?, self.slide()?);
        let q = slide.quiz.as_ref()?;
        if pick >= q.choices.len() || self.state.picked.contains_key(&self.at) {
            return None;
        }
        let (answer, qi) = (quiz_answer(slide, pick, self.sure, id), q.qi);
        self.state.asked.insert(self.at, qi);
        self.state.picked.insert(self.at, pick);
        self.restack();
        self.rewind(); // 選了才有得講：從講解第一句
        answer
    }

    /// 回顧、練習的自評
    pub fn grade(&mut self, g: SelfGrade) -> Option<Answer> {
        let (id, slide) = (self.lesson_id()?, self.slide()?);
        slide.labels?;
        let answer = recap_answer(slide, g, id).or_else(|| drill_answer(slide, g, id));
        self.state.answered.insert(self.at, g);
        answer
    }

    /// 有把握／用猜的：再按一次拿掉
    pub fn toggle_sure(&mut self, sure: bool) {
        self.sure = (self.sure != Some(sure)).then_some(sure);
    }

    /// 這句念完了，字幕換下一句；最後一句念完是這張講完、回 false
    pub fn next_line(&mut self) -> bool {
        let len = self.slide().map_or(0, |s| lecture_lines(s).len());
        let more = self.line + 1 < len;
        self.line += usize::from(more);
        self.told = len > 0 && !more;
        more
    }

    /// 字幕跳到第 n 句（超過就到最後一句）；沒對白回 false
    pub fn set_line(&mut self, n: usize) -> bool {
        let len = self.slide().map_or(0, |s| lecture_lines(s).len());
        if len == 0 {
            return false;
        }
        (self.line, self.told) = (n.min(len - 1), false);
        true
    }

    /// 要存的進度
    pub fn progress(&self) -> Option<Progress> {
        Some(Progress {
            lesson_id: self.lesson_id()?,
            slide: self.at,
            state: Some(self.state.clone()),
        })
    }
}

/// 黑板上一條一條的：要點；示範沒有要點就寫每一步
pub fn board_lines(s: &Slide) -> Vec<String> {
    if s.bullets.is_empty() && s.kind == Kind::Demo {
        (s.blocks.iter())
            .map(|x| format!("{}：{}", x.label, x.text))
            .collect()
    } else {
        s.bullets.clone()
    }
}

/// 拿不到課那一句（401 由呼叫的地方回登入）
pub fn load_failure(e: &ApiError) -> String {
    match e {
        ApiError::Http(403) | ApiError::Refused(403, _) => {
            "這把金鑰沒有教室的權限（教室只給站長的帳號看）".into()
        }
        e => format!("拿不到這堂課：{e}"),
    }
}

/// 進度、作答沒記到那一句（401 由呼叫的地方回登入）
pub fn write_failure(e: &ApiError) -> String {
    match e {
        ApiError::Http(403) | ApiError::Refused(403, _) => {
            "這個連結還不能記上課（進度和作答先不會存），請到設定按重新連結".into()
        }
        e => format!("沒記到：{e}"),
    }
}

/// 沒有課可以畫時那一句：舊格式，或做到哪一步、幾 %、老師停著
pub fn empty_words(s: &Seat) -> String {
    let Some(r) = &s.resp else {
        return "讀取中…".into();
    };
    if let Some(w) = r.wait.as_deref().filter(|w| !w.is_empty()) {
        return format!("這堂課排著等老師備 —— 老師{w}");
    }
    if s.old && !r.preparing {
        return "這堂是舊格式的課，App 不會畫：在課程地圖選一節，或等老師備新的".into();
    }
    if !r.preparing {
        return "還沒有備好的課：在課程地圖選一節，或等老師每天早上備課".into();
    }
    let step = (r.step.as_deref())
        .filter(|s| !s.is_empty())
        .map(|s| format!("：{s}"));
    let pct = r.pct.map(|p| format!("（{p:.0}%）"));
    format!(
        "老師在備這堂課{}{}，約十幾分鐘；備好了這裡會自己換",
        step.unwrap_or_default(),
        pct.unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn resp(v: serde_json::Value) -> LessonResp {
        serde_json::from_value(v).expect("lesson")
    }

    /// 目標、回顧（收自評）、重點、選擇題、小結、延伸
    fn course() -> LessonResp {
        resp(
            json!({"lesson": {"id": 7, "title": "損益表", "content": {"v": 2,
            "goal": {"objective": "讀損益表"}, "recap": [{"ask": "三張表？", "answer": "損益", "from": "k0"}],
            "points": [{"id": 1, "no": 1, "seg": 1, "text": "營收", "cells": [{"label": "是什麼", "body": "第一句。第二句。"}]}],
            "quiz": [{"id": 9, "q": "哪個是營收", "choices": ["甲", "乙"], "answer": 1, "after": 1}]}}}),
        )
    }

    fn seat() -> Seat {
        let mut s = Seat::default();
        s.load(course(), None, None);
        s
    }

    #[test]
    fn 給_natasha_的上課畫面_key_同舉手_帶講到第幾句() {
        let mut s = seat();
        s.tutor = "fin".into();
        assert!(s.go(2) && s.next_line());
        let l = s.seen(None).expect("有板書");
        let key = crate::hand::slide_key(Some(7), s.slide().unwrap());
        assert_eq!(
            (l.tutor.as_str(), l.slide_key, l.sentence),
            ("fin", key, Some(1))
        );
        assert!(Seat::default().seen(None).is_none());
    }

    #[test]
    fn 沒有講稿的張不帶第幾句_板書照樣帶() {
        let mut s = seat();
        // 目標、回顧、選擇題、小結、延伸：老師沒在講
        for n in [0, 1, 3, 4, 5] {
            assert!(s.go(n));
            assert_eq!(s.now().unwrap().sentence, None, "第 {n} 張");
        }
        assert!(s.go(2));
        let now = s.now().unwrap();
        assert_eq!(now.sentence, Some(0));
        assert!(now.text.contains("老師正講到這句：第一句。"));
        assert_eq!(s.seen(None).unwrap().text, Some(now.text));
        // 選擇題：Natasha 也知道他選了哪個
        s.go(3);
        assert!(s.now().unwrap().text.contains("還沒作答"));
        s.pick(0);
        assert!(s.now().unwrap().text.contains("他選 (1)，正解 (2)"));
        // 回顧：自評過就算看過答案
        s.go(1);
        assert!(s
            .now()
            .unwrap()
            .text
            .contains("題目：三張表？\n（他還沒翻開"));
        s.grade(SelfGrade::Know);
        assert!(!s.now().unwrap().text.contains("還沒翻開"));
        assert!(Seat::default().now().is_none());
    }

    #[test]
    fn 一堂課走完_選過不能改_最後一張才送完成() {
        let mut s = seat();
        assert_eq!((s.slides.len(), s.at), (6, 0));
        assert!(!s.wants_finish());
        assert!(s.go(1));
        assert_eq!(s.grade(SelfGrade::Again).map(|a| a.score), Some(0));
        assert!(s.go(2));
        assert!(s.grade(SelfGrade::Know).is_none() && !s.state.answered.contains_key(&2)); // 重點不收自評
        assert!(s.next_line() && !s.next_line());
        assert!(s.set_line(0) && s.line == 0);
        assert!(s.set_line(9) && s.line == 1); // 超過到最後一句
        assert!(s.go(3));
        assert_eq!(s.line, 0);
        s.toggle_sure(true);
        assert!(s.pick(5).is_none() && s.state.picked.is_empty()); // 沒這個選項
        let a = s.pick(1).expect("送");
        assert_eq!((a.item_id, a.score, a.sure), (Some(9), 1, Some(true)));
        assert!(s.pick(0).is_none() && s.state.picked[&3] == 1);
        assert!(!s.go(6) && s.at == 3);
        assert!(s.go(5) && s.wants_finish());
        s.finishing = true;
        assert!(!s.wants_finish());
    }

    /// 同 [`course`]，選擇題有為什麼和選錯那格的提示
    fn told_course() -> Seat {
        let mut c = serde_json::json!({"lesson": {"id": 7, "content": {"v": 2, "goal": {"objective": "讀損益表"},
            "points": [{"id": 1, "no": 1, "seg": 1, "text": "營收", "cells": [{"label": "是什麼", "body": "第一句。第二句。"}]}],
            "quiz": [{"id": 9, "q": "哪個是營收", "choices": ["甲", "乙"], "answer": 1, "after": 1}]}}});
        let q = &mut c["lesson"]["content"]["quiz"][0];
        (q["why"], q["hints"]) = (json!("因為乙。乙先進帳。"), json!(["甲是成本。", null]));
        let mut s = Seat::default();
        s.load(resp(c), None, None);
        s
    }

    #[test]
    fn 選了答案才有講解可以念_從第一句念起() {
        // 選錯：先講選的那個哪裡不對，再講為什麼
        let mut s = told_course();
        assert!(s.go(2) && s.slide().unwrap().quiz.is_some());
        assert!(!s.lecturing() && lecture_lines(s.slide().unwrap()).is_empty());
        s.pick(0);
        let lines = lecture_lines(s.slide().unwrap());
        assert_eq!(lines, ["甲是成本。", "因為乙。", "乙先進帳。"]);
        assert!(s.lecturing() && s.line == 0);
        // 送給老師的板書：為什麼只寫一次
        let text = s.now().unwrap().text;
        assert_eq!(text.matches("因為乙。乙先進帳。").count(), 1, "{text}");
        // 選對：不講提示
        let mut s = told_course();
        s.go(2);
        s.pick(1);
        assert_eq!(
            lecture_lines(s.slide().unwrap()),
            ["因為乙。", "乙先進帳。"]
        );
        // 他自己停著的：選了也不出聲
        let mut s = told_course();
        s.paused = true;
        s.go(2);
        s.pick(1);
        assert!(!s.lecturing());
    }

    #[test]
    fn 最後一句念完就是講完了_按播放從頭再講() {
        let mut s = seat();
        s.go(2);
        assert!(s.lecturing() && s.next_line() && s.lecturing());
        assert!(!s.next_line() && s.told && !s.lecturing(), "念完了還寫暫停");
        s.toggle_pause();
        assert_eq!((s.line, s.told, s.paused), (0, false, false));
        // 講到一半按的是暫停，再按接著這句
        s.next_line();
        s.toggle_pause();
        assert!((s.paused, s.line) == (true, 1) && !s.lecturing());
        s.toggle_pause();
        assert!(s.lecturing() && s.line == 1);
        // 講完了點其中一句、翻頁：又在講了
        s.next_line();
        assert!(s.told && s.set_line(1) && s.lecturing());
        s.next_line();
        assert!(s.told && s.go(2) && s.lecturing());
        // 沒得講的張不算講完
        s.go(0);
        assert!(!s.next_line() && !s.told);
    }

    #[test]
    fn 上完那一段只寫在最後一張() {
        let mut s = seat();
        s.end =
            serde_json::from_value(json!({"advanced": true, "pending": false, "skills": []})).ok();
        assert!(s.end.is_some());
        for n in 0..s.slides.len() {
            s.go(n);
            assert_eq!(s.end_here().is_some(), n == 5, "第 {n} 張");
        }
    }

    #[test]
    fn 問完接著講_為了問話停的_念完了_安靜滿四秒() {
        let ok = Break {
            held: true,
            told: true,
            quiet: true,
        };
        let mut g = GoOn::default();
        assert!(!g.due(1000, ok) && g.waiting());
        assert!(!g.due(4999, ok));
        assert!(g.due(5000, ok) && !g.waiting(), "四秒到了還不接");
        // 少一樣都不接，等多久都一樣
        for no in [
            Break { held: false, ..ok },  // 他自己按停的
            Break { told: false, ..ok },  // 還沒答完、按停的
            Break { quiet: false, ..ok }, // 他在說話、她還在念
        ] {
            let mut g = GoOn::default();
            assert!(
                !g.due(0, no) && !g.due(60_000, no) && !g.waiting(),
                "{no:?}"
            );
        }
        // 數到一半他開口了：重數
        let mut g = GoOn::default();
        g.due(0, ok);
        g.due(3900, Break { quiet: false, ..ok });
        assert!(!g.due(4100, ok) && !g.due(8000, ok) && g.due(8100, ok));
    }

    #[test]
    fn 進度是這一堂的才接著上() {
        let mut s = seat();
        s.go(3);
        s.pick(0);
        let mut p = s.progress().expect("進度");
        let mut t = Seat::default();
        t.load(course(), Some(p.clone()), None);
        assert_eq!((t.at, t.state.picked.get(&3)), (3, Some(&0)));
        p.slide = 99;
        t.load(course(), Some(p.clone()), None);
        assert_eq!(t.at, 5);
        p.lesson_id = 8;
        t.load(course(), Some(p), None);
        assert_eq!((t.at, t.state.picked.len()), (0, 0));
    }

    #[test]
    fn 沒有課可以畫時那一句() {
        let words = |v| {
            let mut s = Seat::default();
            s.load(resp(v), None, None);
            (empty_words(&s), s.waiting())
        };
        let (w, poll) = words(json!({"lesson": null, "preparing": false}));
        assert!(w.starts_with("還沒有備好的課") && poll);
        assert_eq!(
            words(json!({"lesson": null, "preparing": true, "step": "示範", "pct": 40})).0,
            "老師在備這堂課：示範（40%），約十幾分鐘；備好了這裡會自己換"
        );
        let wait = json!({"lesson": null, "preparing": true, "wait": "暫停中"});
        assert!(words(wait).0.contains("老師暫停中"));
        let old = |p| json!({"lesson": {"id": 1, "content": {"points": []}}, "preparing": p, "step": "大綱"});
        let (w, poll) = words(old(false));
        assert!(w.starts_with("這堂是舊格式") && !poll);
        // 新的在備：說備到哪，備好自己換
        let (w, poll) = words(old(true));
        assert!(w.starts_with("老師在備這堂課：大綱") && poll);
    }
}
