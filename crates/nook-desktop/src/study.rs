//! 影音頁上方的分頁：影音資料、聽力測驗、單字庫、統計（stats.rs）（前三個照網頁 /engine/media 的 StudioTabs、QuizTab、VocabTab）。
//! 資料和出題規則在 nook_core::quiz，跟 Android 共用。測驗音檔照 Wiki 朗讀：背景拿檔、解碼，用念稿的喇叭播。
//! 切到那個分頁才拿；背景回來先核 same_api，登出、過期由 media_reset 清掉。
//! 網頁的測驗、單字庫都只讀，沒寫回後端；這裡一樣只在本機作答、對答案。
//! shortcut: 單字庫沒有標熟、測驗沒有記分；後端加了（例如 POST /knowledge/listening_quiz/result）再接

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::{
    div, prelude::*, relative, rgb, uniform_list, AnyElement, Context, Entity, FontWeight,
    SharedString, Subscription, UniformListScrollHandle, Window,
};
use nook_core::api::{ApiError, Client};
use nook_core::quiz::{self, Quiz, VocabWord, LEVELS, MAX_QUESTIONS};

use crate::media::{width_probe, WRONG};
use crate::theme::{self, px, tx, Tokens};
use crate::{late, now_ms, ui, Root};

/// 單字庫一行多高、最窄多寬、左右隔多少
const WORD_H: f32 = 40.;
const WORD_MIN_W: f32 = 300.;
const WORD_GAP: f32 = 24.;
/// 捲動區左右各多出這麼寬：字對齊上面的搜尋框，滑過去的底色往外多一點
const BLEED: f32 = 8.;

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Tab {
    #[default]
    Video,
    Quiz,
    Vocab,
    Stats,
}

#[derive(Default)]
pub(crate) struct Study {
    pub(crate) tab: Tab,
    /// 「統計」分頁（stats.rs）
    pub(crate) stats: crate::stats::Stats,
    /// 單字庫；None 是還沒拿到
    words: Option<Vec<VocabWord>>,
    /// 篩過留下的（words 的位置）；搜尋字、來源、清單變了重算
    shown: Vec<usize>,
    /// 單字庫裡有的來源（拿到時算一次）
    sources: Vec<String>,
    words_loading: bool,
    words_note: Option<SharedString>,
    search: Option<(Entity<InputState>, Subscription)>,
    /// 選的來源（None 是全部）
    source: Option<String>,
    scroll: UniformListScrollHandle,
    width: Rc<Cell<f32>>,
    /// 測驗；None 是題目還沒拿到
    quiz: Option<Quiz>,
    quiz_loading: bool,
    /// 拿不到題目、開始不了、音檔播不了
    quiz_note: Option<SharedString>,
    /// 測驗音檔：第一次播才開
    pub(crate) speaker: Option<crate::voice::Speaker>,
    /// 每播一次、換一題加一，慢回來的舊音檔不播
    play_seq: u64,
}

/// CEFR 等級的色（同網頁 cefr-a1…c1 由淺到深；圖表那幾色）
fn level_color(level: &str, t: &Tokens) -> u32 {
    match level.to_ascii_lowercase().as_str() {
        "a1" => t.series3,
        "a2" => t.series2,
        "b1" => t.series4,
        "b2" => t.series5,
        "c1" => t.series1,
        _ => t.accent,
    }
}

impl Study {
    /// 聽力測驗考到一半、考完的結果還在（沒存到哪裡），或在播題目（swap.rs）
    pub(crate) fn half(&self) -> bool {
        self.quiz
            .as_ref()
            .is_some_and(|q| q.running || q.done.is_some())
            || (self.speaker.as_ref()).is_some_and(crate::voice::Speaker::speaking)
    }

    /// 拿到的字表；還沒拿到是空的
    pub(crate) fn dict(&self) -> &[VocabWord] {
        self.words.as_deref().unwrap_or_default()
    }
}

impl Root {
    /// 登出、過期（media_reset 叫）：停音檔、全部清掉，搜尋框也重建
    pub(crate) fn study_reset(&mut self) {
        let s = &mut self.media.study;
        if let Some(sp) = &s.speaker {
            sp.stop();
        }
        let seq = s.play_seq + 1;
        *s = Study::default();
        s.play_seq = seq;
    }

    /// 畫之前要 window 才能做的：建單字庫的搜尋框（media_prepare 叫）
    pub(crate) fn study_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.media.study.tab == Tab::Vocab {
            self.words_prepare(window, cx);
        }
        if self.media.study.tab != Tab::Vocab || self.media.study.search.is_some() {
            return;
        }
        let q =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜尋單字 / 詞性 / CEFR / 來源"));
        let sub = cx.subscribe_in(&q, window, |r, _, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                r.vocab_refilter(cx);
                cx.notify();
            }
        });
        self.media.study.search = Some((q, sub));
    }

    /// 開 App 接回上次的分頁
    pub(crate) fn study_go(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if tab != Tab::Video {
            self.set_tab(tab, cx);
        }
    }

    /// 回影音清單（單字庫空的時候）
    pub(crate) fn study_back(&mut self, cx: &mut Context<Self>) {
        self.set_tab(Tab::Video, cx);
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.card_drop();
        self.clip_stop();
        let s = &mut self.media.study;
        s.tab = tab;
        if tab != Tab::Quiz {
            self.quiz_hush();
        }
        let s = &self.media.study;
        match tab {
            Tab::Quiz if s.quiz.is_none() && !s.quiz_loading => self.load_quiz(cx),
            Tab::Vocab => self.vocab_opened(cx),
            Tab::Stats => self.load_stats(cx),
            _ => {}
        }
        cx.notify();
    }

    /// 字表還沒拿就拿（斷網查字、看字表用）
    pub(crate) fn words_want_dict(&mut self, cx: &mut Context<Self>) {
        let s = &self.media.study;
        if s.words.is_none() && !s.words_loading {
            self.load_words(cx);
        }
    }

    /// 拿單字庫（第一次切到、按重新整理）
    fn load_words(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("words", cx);
        let s = &mut self.media.study;
        s.words_loading = true;
        s.words_note = None;
        let first = s.words.is_none();
        cx.notify();
        cx.spawn(async move |this, cx| {
            if first {
                late::show_last(
                    &this,
                    cx,
                    &api,
                    "words",
                    n,
                    Client::vocab_words,
                    |r, w, cx| {
                        r.media.study.sources = quiz::vocab_sources(&w);
                        r.media.study.words = Some(w);
                        r.vocab_refilter(cx);
                    },
                )
                .await;
            }
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.vocab_words() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("words", n) {
                    return; // 拿的途中登出或換了金鑰：不放回上一個帳號的
                }
                r.media.study.words_loading = false;
                match got {
                    Ok(w) => {
                        r.old.remove("words");
                        r.media.study.sources = quiz::vocab_sources(&w);
                        r.media.study.words = Some(w);
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) if r.old_kept("words", &e) => {}
                    Err(e) => r.media.study.words_note = Some(e.to_string().into()),
                }
                r.vocab_refilter(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn vocab_refilter(&mut self, cx: &mut Context<Self>) {
        let s = &self.media.study;
        let q = s
            .search
            .as_ref()
            .map(|(q, _)| q.read(cx).value().to_string())
            .unwrap_or_default();
        let shown = quiz::vocab_filter(
            s.words.as_deref().unwrap_or_default(),
            &q,
            s.source.as_deref(),
        );
        self.media.study.shown = shown;
    }

    /// 拿測驗題目（第一次切到；拿不到時按再試一次）
    fn load_quiz(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("quiz", cx);
        let s = &mut self.media.study;
        s.quiz_loading = true;
        s.quiz_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.listening_quiz() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("quiz", n) {
                    return;
                }
                r.media.study.quiz_loading = false;
                match got {
                    Ok(items) => r.media.study.quiz = Some(Quiz::new(items)),
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => r.media.study.quiz_note = Some(e.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 開始、再測一次
    fn quiz_start(&mut self, cx: &mut Context<Self>) {
        self.quiz_hush();
        let s = &mut self.media.study;
        let Some(q) = s.quiz.as_mut() else { return };
        s.quiz_note = q.start(now_ms() as u64).err().map(SharedString::from);
        cx.notify();
    }

    fn quiz_answer(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(q) = self.media.study.quiz.as_mut() else {
            return;
        };
        q.answer(i);
        if !q.running {
            self.quiz_hush(); // 最後一題答完直接看結果（同網頁）
        }
        cx.notify();
    }

    fn quiz_next(&mut self, cx: &mut Context<Self>) {
        self.quiz_hush();
        if let Some(q) = self.media.study.quiz.as_mut() {
            q.next();
        }
        cx.notify();
    }

    /// 播這題的音檔：背景拿檔、解碼，回來還是同一把金鑰、還是這一題才播
    fn quiz_play(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let s = &mut self.media.study;
        let Some(url) = s
            .quiz
            .as_ref()
            .and_then(|q| q.current())
            .and_then(|q| q.audio_url.clone())
        else {
            return;
        };
        s.speaker
            .get_or_insert_with(|| crate::voice::speaker(api.clone()))
            .stop();
        s.play_seq += 1;
        s.quiz_note = None;
        let seq = s.play_seq;
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.quiz_audio(&url) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || r.media.study.play_seq != seq {
                    return;
                }
                match got {
                    Ok((rate, pcm)) => {
                        if let Some(sp) = &r.media.study.speaker {
                            sp.play(rate, pcm);
                        }
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => r.media.study.quiz_note = Some(format!("播不了：{e}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 換題、換分頁：停音檔，還沒回來的也不播
    fn quiz_hush(&mut self) {
        let s = &mut self.media.study;
        s.play_seq += 1;
        if let Some(sp) = &s.speaker {
            sp.stop();
        }
    }

    /// 給 Natasha 看的（#1196）：測驗、單字庫、統計畫面上的字。測驗還沒作答不送句子（畫面上也還沒有）
    pub(crate) fn study_seen(&self) -> Vec<String> {
        let s = &self.media.study;
        match s.tab {
            Tab::Video => Vec::new(),
            Tab::Quiz => {
                let mut out = vec!["聽力測驗".to_owned()];
                let Some(q) = &s.quiz else { return out };
                if let Some(done) = q.done {
                    out.push(format!("測完了：聽力在 {}", LEVELS[done].to_uppercase()));
                    out.push(format!("答對 {} / {} 題", q.correct, q.answered));
                    return out;
                }
                let Some(cur) = q.current().filter(|_| q.running) else {
                    out.push(format!("還沒開始：{MAX_QUESTIONS} 題，從 A1 到 C1"));
                    return out;
                };
                let answered = q.answered_current();
                out.push(format!(
                    "第 {} 題，程度 {}",
                    (q.answered + usize::from(!answered)).min(MAX_QUESTIONS),
                    LEVELS[q.level].to_uppercase()
                ));
                if !cur.question.is_empty() {
                    out.push(cur.question.clone());
                }
                out.extend(
                    (cur.options.iter().enumerate())
                        .map(|(i, o)| format!("{}. {o}", char::from(b'A' + (i as u8 % 26)))),
                );
                if answered {
                    out.push(cur.sentence.clone());
                    if let Some(a) = q.last {
                        out.push(if a.correct { "答對了" } else { "答錯了" }.to_owned());
                    }
                }
                out
            }
            Tab::Vocab if !self.words.dict => self.words_seen(),
            Tab::Vocab => {
                let mut out = vec!["單字庫".to_owned()];
                if let Some(words) = &s.words {
                    out.extend(s.shown.iter().filter_map(|&i| words.get(i)).map(|w| {
                        [w.word.as_str(), &w.part_of_speech, &w.cefr_level]
                            .into_iter()
                            .filter(|x| !x.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                    }));
                }
                out
            }
            Tab::Stats => self.stats_seen(),
        }
    }

    /// 標題列的重新整理只重拿影音清單；聽力測驗、單字庫不畫（單字庫自己有一顆），統計切過去就重拿
    pub(crate) fn on_episodes(&self) -> bool {
        self.media.study.tab == Tab::Video
    }

    /// 標題列的分頁
    pub(crate) fn study_tabs(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let on = self.media.study.tab;
        ui::well(t).children(
            [
                (Tab::Video, "影音資料"),
                (Tab::Quiz, "聽力測驗"),
                (Tab::Vocab, "單字庫"),
                (Tab::Stats, "統計"),
            ]
            .map(|(tab, label)| {
                // 今天還有幾張單字要複習
                let name = match self.words_view().left() {
                    n if tab == Tab::Vocab && n > 0 => format!("{label} {n}"),
                    _ => label.to_owned(),
                };
                ui::tab(label, name, tab == on, t)
                    .on_click(cx.listener(move |r, _, _, cx| r.set_tab(tab, cx)))
            }),
        )
    }

    /// 影音頁沒開一集時，選到的那一頁
    pub(crate) fn study_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        match self.media.study.tab {
            Tab::Video => self.episodes_view(cx),
            Tab::Quiz => self.quiz_view(t, cx),
            Tab::Vocab => self.words_page(t, cx),
            Tab::Stats => self.stats_view(t, cx),
        }
    }

    pub(crate) fn vocab_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.media.study;
        let chip = |id: SharedString, label: String, on: bool| ui::chip(id, label, on, t);
        // 只有一個來源就沒得挑，不畫
        let mut sources = vec![
            chip("voc-all".into(), "全部來源".into(), s.source.is_none()).on_click(cx.listener(
                |r, _, _, cx| {
                    r.media.study.source = None;
                    r.vocab_refilter(cx);
                    cx.notify();
                },
            )),
        ];
        for src in s.sources.clone() {
            let on = s.source.as_deref() == Some(src.as_str());
            sources.push(
                chip(
                    format!("voc-{src}").into(),
                    // 不斷行空白：「牛津 5000」的 5000 是名字，不要被 chip 當成本數畫淡
                    quiz::source_name(&src).replace(' ', "\u{a0}"),
                    on,
                )
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.media.study.source = Some(src.clone());
                    r.vocab_refilter(cx);
                    cx.notify();
                })),
            );
        }
        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .children(s.search.as_ref().map(|(q, _)| {
                div().w(px(240.)).mr(px(8.)).child(
                    Input::new(q)
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).small()),
                )
            }))
            .when(s.sources.len() > 1, |d| {
                d.child(div().flex().flex_wrap().gap(px(4.)).children(sources))
            })
            .child(div().flex_1())
            .when(s.words.is_some(), |d| {
                d.child(
                    div()
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(format!("{} 字", s.shown.len())),
                )
            })
            .child(
                Button::new("voc-reload")
                    .small()
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .tooltip("重新拿單字庫")
                    .accessibility_label("重新拿單字庫")
                    .loading(s.words_loading)
                    .on_click(cx.listener(|r, _, _, cx| r.load_words(cx))),
            );
        let body = if let Some(n) = s.words_note.clone() {
            ui::empty(Lucide::CloudOff, "拿不到單字庫", Some(n), t)
                .child(
                    Button::new("voc-retry")
                        .secondary()
                        .small()
                        .label("再試一次")
                        .on_click(cx.listener(|r, _, _, cx| r.load_words(cx))),
                )
                .into_any_element()
        } else if s.words.is_none() || (s.words_loading && !self.old.contains_key("words")) {
            let cols = word_cols(s.width.get());
            let cards = div()
                .grid()
                .grid_cols(cols as u16)
                .gap_x(px(WORD_GAP))
                .children((0..cols * 8).map(|i| {
                    div().h(px(WORD_H)).flex().items_center().child(
                        ui::bone()
                            .h(px(12.))
                            .w(relative([0.45, 0.6, 0.35, 0.5, 0.4][i % 5])),
                    )
                }));
            div()
                .children(self.late("words", t, cx, Self::load_words))
                .child(cards)
                .into_any_element()
        } else if s.shown.is_empty() {
            let none = s.words.as_ref().is_some_and(Vec::is_empty);
            ui::empty(
                Lucide::BookOpenText,
                if none {
                    "字表還沒有字"
                } else {
                    "沒有符合的單字"
                },
                (!none).then(|| "換個字，或改看全部來源".into()),
                t,
            )
            .into_any_element()
        } else {
            let cols = word_cols(s.width.get());
            uniform_list(
                "vocab-grid",
                s.shown.len().div_ceil(cols),
                cx.processor(move |r, range: Range<usize>, window, cx| {
                    let t = theme::tokens(window);
                    let cols = word_cols(r.media.study.width.get());
                    let mine = r.words_view();
                    let card = r.words.card.is_some();
                    range
                        .map(|row| {
                            let s = &r.media.study;
                            let words = s.words.as_deref().unwrap_or_default();
                            let cards: Vec<AnyElement> = s
                                .shown
                                .iter()
                                .skip(row * cols)
                                .take(cols)
                                .filter_map(|&i| Some((i, words.get(i)?)))
                                .map(|(i, w)| {
                                    word_cell(i, w, mine.has(&w.word).is_some(), card, t, cx)
                                })
                                .collect();
                            div()
                                .h(px(WORD_H))
                                .w_full()
                                .grid()
                                .grid_cols(cols as u16)
                                .gap_x(px(WORD_GAP - BLEED * 2.))
                                .children(cards)
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&s.scroll)
            .flex_1()
            .mx(px(-BLEED))
            .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(div().child(toolbar).child(width_probe(s.width.clone())))
            .children(self.old_line("words", t, cx, Self::load_words))
            .child(body)
            .into_any_element()
    }

    fn quiz_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.media.study;
        let note = s.quiz_note.clone().map(|n| ui::alert(n, t));
        let Some(q) = s.quiz.as_ref() else {
            // 還沒拿到題目：載入中，或拿不到時「再試一次」
            return if s.quiz_loading {
                ui::empty(Lucide::Headphones, "正在拿題目…", None, t).children(self.late(
                    "quiz",
                    t,
                    cx,
                    Self::load_quiz,
                ))
            } else {
                ui::empty(Lucide::CloudOff, "拿不到聽力題目", s.quiz_note.clone(), t).child(
                    Button::new("quiz-retry")
                        .secondary()
                        .small()
                        .label("再試一次")
                        .on_click(cx.listener(|r, _, _, cx| r.load_quiz(cx))),
                )
            }
            .into_any_element();
        };
        if let Some(done) = q.done.filter(|_| !q.running) {
            // 結果：每級一根柱子，測完的那級最高、到過的次高（同網頁 VU Meter）
            let bars = LEVELS.iter().enumerate().map(|(i, lv)| {
                let (h, color) = if i == done {
                    (96., rgb(t.accent))
                } else if q.peak.is_some_and(|p| i <= p) {
                    (64., ui::tint(t.accent, 0x59))
                } else {
                    (32., rgb(t.hover))
                };
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(40.)).h(px(h)).rounded(px(6.)).bg(color))
                    .child(
                        div()
                            .text_size(tx(12.))
                            .text_color(rgb(if i == done { t.fg } else { t.muted }))
                            .child(lv.to_uppercase()),
                    )
            });
            let mut line = vec![format!("答對 {} 題，共 {} 題", q.correct, q.answered)];
            line.extend(
                q.peak
                    .map(|p| format!("最高到過 {}", LEVELS[p].to_uppercase())),
            );
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .py(px(32.))
                .child(
                    div()
                        .h(px(128.))
                        .mb(px(16.))
                        .flex()
                        .items_end()
                        .gap(px(12.))
                        .children(bars),
                )
                .child(
                    div()
                        .text_size(tx(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("你的聽力在 {}", LEVELS[done].to_uppercase())),
                )
                .child(
                    div()
                        .text_size(tx(13.))
                        .text_color(rgb(t.muted))
                        .child(line.join(" · ")),
                )
                .children(note)
                .child(
                    div().pt(px(12.)).child(
                        Button::new("quiz-again")
                            .primary()
                            .label("再測一次")
                            .on_click(cx.listener(|r, _, _, cx| r.quiz_start(cx))),
                    ),
                )
                .into_any_element();
        }
        let Some(cur) = q.current().filter(|_| q.running) else {
            // 待命：說明＋開始
            return ui::empty(
                Lucide::Headphones,
                "CEFR 聽力測驗",
                Some(
                    format!("{MAX_QUESTIONS} 題，從 A1 到 C1。答對變難、答錯變簡單，最後告訴你聽力在哪一級。")
                        .into(),
                ),
                t,
            )
            .children(note)
            .child(
                div().pt(px(8.)).child(
                    Button::new("quiz-start")
                        .primary()
                        .label("開始測驗")
                        .disabled(q.items().is_empty())
                        .on_click(cx.listener(|r, _, _, cx| r.quiz_start(cx))),
                ),
            )
            .into_any_element();
        };
        // 作答中：第幾題、程度、進度線，下面一張題目卡
        let answered = q.answered_current();
        let status = div()
            .flex()
            .items_center()
            .justify_between()
            .text_size(tx(13.))
            .text_color(rgb(t.muted))
            .child(format!(
                "第 {} 題，共 {MAX_QUESTIONS} 題",
                (q.answered + usize::from(!answered)).min(MAX_QUESTIONS)
            ))
            .child({
                let mut s = format!("程度 {}", LEVELS[q.level].to_uppercase());
                if q.streak_correct > 0 {
                    s += &format!(" · 連對 {}", q.streak_correct);
                }
                s
            });
        let progress = div()
            .h(px(3.))
            .w_full()
            .rounded_full()
            .bg(rgb(t.line))
            .child(
                div()
                    .h_full()
                    .rounded_full()
                    .w(relative(
                        (q.answered as f32 / MAX_QUESTIONS as f32).clamp(0., 1.),
                    ))
                    .bg(rgb(t.accent)),
            );
        let last = q.last.filter(|_| answered);
        let options = cur
            .options
            .iter()
            .enumerate()
            .map(|(i, opt)| {
                let right = answered && cur.correct_option == i as i64;
                let wrong = last.is_some_and(|a| a.selected == i && !a.correct);
                let mark = if right {
                    Some((IconName::Check, t.ok))
                } else {
                    wrong.then_some((IconName::Close, WRONG))
                };
                div()
                    .id(SharedString::from(format!("quiz-opt-{i}")))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .text_size(tx(14.))
                    .bg(match mark {
                        Some((_, c)) => ui::tint(c, 0x26),
                        None => rgb(t.panel),
                    })
                    .when(answered && mark.is_none(), |d| d.text_color(rgb(t.muted)))
                    .when(!answered, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(rgb(t.hover)))
                            .on_click(cx.listener(move |r, _, _, cx| r.quiz_answer(i, cx)))
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(px(16.))
                            .text_color(rgb(t.muted))
                            .child(char::from(b'A' + (i as u8 % 26)).to_string()),
                    )
                    .child(div().flex_1().min_w_0().child(opt.clone()))
                    .children(
                        mark.map(|(icon, c)| Icon::new(icon).size(px(16.)).text_color(rgb(c))),
                    )
            })
            .collect::<Vec<_>>();
        let question = if cur.question.is_empty() {
            "聽完音檔，選出正確的答案"
        } else {
            cur.question.as_str()
        };
        let card = ui::card(t)
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .when(cur.audio_url.is_some(), |d| {
                        // 還沒作答時最主要的是聽音檔；答完換「下一題」
                        d.child(
                            Button::new("quiz-play")
                                .small()
                                .when(answered, |b| b.secondary())
                                .when(!answered, |b| b.primary())
                                .icon(IconName::Play)
                                .label("播放音檔")
                                .on_click(cx.listener(|r, _, _, cx| r.quiz_play(cx))),
                        )
                    })
                    .child(if answered {
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(tx(14.))
                            .line_height(tx(22.))
                            .child(cur.sentence.clone())
                    } else {
                        div()
                            .text_size(tx(13.))
                            .text_color(rgb(t.muted))
                            .child("作答後會顯示句子")
                    }),
            )
            .children(note)
            .child(
                div()
                    .text_size(tx(17.))
                    .line_height(tx(25.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(question.to_owned()),
            )
            .child(div().flex().flex_col().gap(px(8.)).children(options))
            .when(answered, |d| {
                d.child(
                    div().flex().justify_end().child(
                        Button::new("quiz-next")
                            .primary()
                            .small()
                            .label("下一題")
                            .on_click(cx.listener(|r, _, _, cx| r.quiz_next(cx))),
                    ),
                )
            });
        div()
            .id("quiz")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .max_w(px(600.))
                    .mx_auto()
                    .pt(px(16.))
                    .pb(px(24.))
                    .px(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(status)
                    .child(progress)
                    .child(div().pt(px(8.)).child(card)),
            )
            .into_any_element()
    }
}

/// 字表的一個字：一行寫字、中文、詞性、等級；點了出小卡，滑到才出「加進單字庫」。`mine` 是加過了
fn word_cell(
    i: usize,
    w: &VocabWord,
    mine: bool,
    card: bool,
    t: &Tokens,
    cx: &mut Context<Root>,
) -> AnyElement {
    let (word, add) = (w.word.clone(), w.word.clone());
    let zh = w.zh.clone().unwrap_or_default();
    let tip: SharedString = [w.word.as_str(), quiz::source_name(&w.source)]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
        .into();
    div()
        .id(SharedString::from(format!("voc-{i}")))
        .group("word")
        .min_w_0()
        .h(px(WORD_H))
        .px(px(8.))
        .rounded(px(ui::R_IN))
        .border_b_1()
        .border_color(rgb(t.line))
        .hover(|s| s.bg(rgb(t.hover)))
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .on_click(cx.listener(move |r, e: &gpui_kit::ClickEvent, window, cx| {
            r.card_word(word.clone(), e.position(), window, cx)
        }))
        // 小卡開著就不出提示，會蓋住卡上的字
        .when(!card, |d| {
            d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        })
        .child(
            div()
                .max_w(relative(0.5))
                .flex_none()
                .truncate()
                .text_size(tx(15.))
                .font_weight(FontWeight::MEDIUM)
                .child(w.word.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(tx(13.))
                .text_color(rgb(t.muted))
                .child(zh),
        )
        .child(if mine {
            // 加過的一直看得到勾
            Icon::new(IconName::Check)
                .size(px(14.))
                .text_color(rgb(t.accent))
                .into_any_element()
        } else {
            let b = Button::new(SharedString::from(format!("voc-add-{i}")))
                .xsmall()
                .ghost()
                .icon(IconName::Plus)
                .tooltip("加進單字庫")
                .accessibility_label(format!("把 {} 加進單字庫", w.word))
                .on_click(cx.listener(move |r, _, _, cx| {
                    cx.stop_propagation();
                    r.words_add(add.clone(), cx);
                }));
            ui::reveal(b, "word").into_any_element()
        })
        .child(
            div()
                .flex_none()
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(quiz::pos_name(&w.part_of_speech).to_owned()),
        )
        // 等級字用一般字色才讀得清楚，顏色只放在前面那一點；寬度固定，上下才對齊
        .child(
            div()
                .flex_none()
                .w(tx(30.))
                .flex()
                .items_center()
                .justify_end()
                .gap(px(5.))
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .bg(rgb(level_color(&w.cefr_level, t))),
                )
                .child(w.cefr_level.to_uppercase()),
        )
        .into_any_element()
}

/// 一排放幾個字
fn word_cols(width: f32) -> usize {
    (((width + WORD_GAP) / (WORD_MIN_W + WORD_GAP)) as usize).clamp(1, 6)
}

#[cfg(debug_assertions)]
impl Root {
    /// 測試用：NOOK_OPEN=quiz、quiz:run、vocab、stats 開 App 就切到那個分頁（quiz:run 拿到題目就開始）
    pub(crate) fn debug_open_study(&mut self, want: &str, cx: &mut Context<Self>) {
        self.go(crate::Section::Media, cx);
        match want {
            "vocab" => return self.set_tab(Tab::Vocab, cx),
            "vocab:dict" => {
                self.words.dict = true;
                return self.set_tab(Tab::Vocab, cx);
            }
            "stats" => return self.set_tab(Tab::Stats, cx),
            _ => {}
        }
        self.set_tab(Tab::Quiz, cx);
        if want == "quiz:run" {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let _ = this.update(cx, |r, cx| r.quiz_start(cx));
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{root, what};

    /// 考完的結果只在畫面上：不自己重開
    #[gpui_kit::test]
    fn a_finished_quiz_keeps_it_open(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        let done = |d: Option<usize>, cx: &mut gpui_kit::VisualTestContext| {
            r.update(cx, |r, _| {
                let mut q = Quiz::new(vec![]);
                q.done = d;
                r.media.study.quiz = Some(q);
            })
        };
        done(None, cx);
        assert_eq!(what(&r, cx), None, "題目拿到了，還沒考");
        done(Some(2), cx);
        assert_eq!(what(&r, cx), Some("在做聽力測驗"));
    }
}
