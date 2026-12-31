//! LLM 全圖和課頁（#1195）：LLM 頁打開先是全圖，我的模型到哪、下一課、今天再考，下面五個主題各一條軌；
//! 點一課進課頁，四步由上往下（問題、自己做、真的工具、留下的），下面是題目、名詞、延伸閱讀。
//! 全圖、課、狀態、每課撥過的設計台都在 `nook_core::llm::map`（手機同一份）；題目和判題沿用學習路（chip/journey.rs）。
//! 後端還沒有全圖就照舊畫設計台和六站學習路；設計台從全圖、課頁都進得去，六站在設計台那頁。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::{
    canvas, div, prelude::*, rgb, AnyElement, App, Bounds, Context, Div, FontWeight, Pixels,
    SharedString, Window,
};
use nook_core::eda::Leaf;
use nook_core::lab::Course;
use nook_core::llm::code::Code;
use nook_core::llm::map::{home, Bpe, Fetch, Lesson, Make, Map, Tour, CHIP, MYTH, MYTH_OPEN, NOTE};

use crate::chip::journey::Jr;
use crate::theme::{px, tx, Tokens};
use crate::wiki::today;
use crate::{course, ui, Root};

/// 比這窄旋鈕排一欄
const ONE_COL_W: f32 = 700.;
/// 等太久那句的鍵
const MAP_KEY: &str = "llm-map";
const LESSON_KEY: &str = "llm-lesson";

#[derive(Default)]
pub(crate) struct Panel {
    pub(crate) tour: Tour,
    /// 從全圖（課頁）切到設計台那頁（六站學習路也在那）
    pub(crate) desk: bool,
    /// 哪一天問過（開著過夜，隔天再考的題才會出來）
    asked: Option<i64>,
    /// 答過題、開過課：回全圖時再拿一次
    stale: bool,
    /// 這課是從晶片全圖點進來的：返回回那裡
    from_chip: bool,
    /// BPE 走到第幾步（換課從頭）
    bpe: usize,
    /// 打開了這課的「常見的誤會」（換課又收起來）
    myth: bool,
    /// 開著的數學課的互動（#1210）
    pub(super) toy: Option<super::math::Toy>,
    /// 開著的課的「從原理推」
    derive: crate::chip::Prose,
    /// 全圖、課頁各捲各的：回全圖還在原來的地方
    scroll: gpui_kit::ScrollHandle,
    lesson_scroll: gpui_kit::ScrollHandle,
    /// 從「今天再考」點進來的那題：課畫出來時捲到它，捲過就清掉
    due: Rc<RefCell<Option<String>>>,
}

/// 一段：說明字
pub(super) fn para(s: &str) -> Div {
    div()
        .text_size(tx(14.))
        .line_height(tx(22.))
        .child(crate::said::said(s))
}

fn muted(s: impl Into<SharedString>, t: &Tokens) -> Div {
    div()
        .text_size(tx(13.))
        .text_color(rgb(t.muted))
        .child(s.into())
}

impl Root {
    /// LLM 頁每次畫之前（llm_prepare 叫）：今天還沒問過全圖就問
    pub(crate) fn map_tick(&mut self, cx: &mut Context<Self>) {
        if self.llm.map.asked != Some(today()) && self.api.is_some() {
            self.map_load(cx);
        }
        self.code_tick(cx);
    }

    pub(crate) fn map_load(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let w = self.wait(MAP_KEY, cx);
        let p = &mut self.llm.map;
        (p.asked, p.stale) = (Some(today()), false);
        let n = p.tour.ask_map();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.llm_map() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest(MAP_KEY, w) {
                    return;
                }
                #[cfg(debug_assertions)]
                let first = r.llm.map.tour.map.is_none();
                r.llm.map.tour.got_map(n, got);
                // 測試用：NOOK_OPEN=llm:lesson:<課 key> 直接開那課、llm:desk（llm:journey…）開設計台那頁
                #[cfg(debug_assertions)]
                if first {
                    let open = std::env::var("NOOK_OPEN").unwrap_or_default();
                    if let Some(k) = open.strip_prefix("llm:lesson:") {
                        r.map_open(k.to_owned(), cx);
                    } else if open.starts_with("llm:desk") || open.starts_with("llm:journey") {
                        r.llm.map.desk = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 開一課：拿內容；後端記下看到這課（下次從這接）
    pub(crate) fn map_open(&mut self, key: String, cx: &mut Context<Self>) {
        self.map_enter(key, None, true, cx);
    }

    /// 關掉 App 再開，接回剛剛開著的課：不是又看到這課，「下一課」不動
    pub(crate) fn map_back(&mut self, key: String, cx: &mut Context<Self>) {
        self.map_enter(key, None, false, cx);
    }

    /// `lab`：從「今天再考」來的，課畫出來就捲到那題；`seen`：記成看到這課
    fn map_enter(&mut self, key: String, lab: Option<String>, seen: bool, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let p = &mut self.llm.map;
        p.from_chip = home(&key) == CHIP;
        if p.tour.open.as_deref() != Some(key.as_str()) {
            (p.bpe, p.myth) = (0, false);
            p.due.take();
            self.llm.jr.more.clear();
            (p.lesson_scroll).set_offset(gpui_kit::point(px(0.), px(0.)));
        }
        self.llm.code.want = None;
        // 換課：設計台上一課撥到哪記下來
        p.tour.hold(&self.llm.desk);
        (p.desk, p.stale) = (false, true);
        let n = p.tour.ask_lesson(&key);
        p.tour.review |= !seen;
        if lab.is_some() {
            p.due.replace(lab);
        }
        let mark = !p.tour.review;
        let w = self.wait(LESSON_KEY, cx);
        cx.notify();
        let (k, at) = (key.clone(), key.clone());
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.llm_lesson(&k) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest(LESSON_KEY, w) {
                    return;
                }
                let p = &mut r.llm.map;
                if !p.tour.got_lesson(n, &key, got) {
                    return;
                }
                r.llm.jr.more = (p.tour.lesson.as_ref()).map_or(vec![], |l| l.labs.clone());
                let old = p.toy.take();
                p.toy = (p.tour.lesson.as_ref()).and_then(|l| super::math::open(old, l));
                let md = (p.tour.lesson.as_ref()).and_then(|l| l.derivation());
                if let Some((_, md)) = md {
                    r.prose_lay(|r| &mut r.llm.map.derive, md, cx);
                }
                let p = &mut r.llm.map;
                if p.tour.place(&mut r.llm.desk) {
                    r.llm.copied = false;
                    r.llm_store();
                }
                cx.notify();
            });
        })
        .detach();
        if !mark {
            return;
        }
        // 沒記成不吵：下次照後端記到的
        self.jr_send(
            Jr::Llm,
            move |a| a.lesson_seen(&at),
            move |r, n, got, _| match got {
                Ok(Some(p)) => r.llm.jr.study.moved(n, p),
                Ok(None) => r.cm_changed(),
                Err(_) => {}
            },
            cx,
        );
    }

    /// 開著哪課、哪題：關掉再開照這份回來
    pub(crate) fn map_at(&self) -> (Option<String>, Option<String>) {
        let p = &self.llm.map;
        let code = self.coding().map(|c| c.id().to_owned());
        (
            p.tour.open.clone().filter(|_| !p.desk),
            code.or_else(|| self.llm.code.want.clone()),
        )
    }

    #[cfg(test)]
    pub(crate) fn map_mark_chip(&mut self) {
        self.llm.map.from_chip = true;
    }

    /// 開著的課是從晶片全圖點進來的
    pub(crate) fn map_chip(&self) -> bool {
        let p = &self.llm.map;
        p.from_chip && p.tour.open.is_some() && !p.desk
    }

    /// 收起開著的課：這課撥過的設計台留著；答過題就再拿一次全圖
    pub(crate) fn map_leave(&mut self, cx: &mut Context<Self>) {
        let p = &mut self.llm.map;
        p.tour.close(&self.llm.desk);
        p.from_chip = false;
        self.llm.jr.more.clear();
        if p.stale {
            self.map_load(cx);
        }
        cx.notify();
    }

    /// 回全圖：從哪張點進來就回哪張
    pub(crate) fn map_close(&mut self, cx: &mut Context<Self>) {
        let back = self.llm.map.from_chip;
        self.map_leave(cx);
        if back {
            self.go(crate::Section::Chip, cx);
        }
    }

    /// 從晶片全圖點進來的一課：返回回那裡。`lab` 是「今天再考」的那題
    pub(crate) fn map_from_chip(
        &mut self,
        key: String,
        lab: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.llm.jr.study.redo(lab.as_slice());
        let seen = lab.is_none();
        self.map_enter(key, lab, seen, cx);
        self.llm.map.from_chip = true;
    }

    /// 答了一題：回全圖時再拿一次（做完幾課、再考的題會變）
    pub(crate) fn map_answered(&mut self) {
        self.llm.map.stale = true;
        // 數學課也在晶片全圖上
        self.cm_changed();
    }

    /// 學習路的站要擺設計台：開著的課撥到哪先記下來
    pub(crate) fn map_hold(&mut self) {
        self.llm.map.tour.hold(&self.llm.desk);
    }

    /// 給 Natasha 看的：開著的課（開著程式練習的一題就講那題）
    pub(crate) fn map_seen(&self) -> Option<Vec<String>> {
        let p = &self.llm.map;
        if let Some(c) = self.map_mine() {
            return Some(c.tell());
        }
        if p.desk || self.llm.jr.open {
            return None;
        }
        let mut say = p.tour.seen()?;
        if p.tour.open.is_some() {
            say.extend(p.toy.iter().flat_map(|t| t.seen()));
        }
        Some(say)
    }

    /// 開著設計台、學習路：重開回不去（swap.rs）
    pub(crate) fn llm_half(&self) -> bool {
        self.llm.map.desk || self.llm.jr.open
    }

    /// 切到別頁也還在、重開就沒了的：課的設計台撥過、釘著一份在比、在下載練好的、送出的程式在跑、答案沒送成
    /// （swap.rs）。送去訓練的在後端跑，重開會接著看
    pub(crate) fn llm_kept(&self) -> bool {
        let l = &self.llm;
        l.desk.pinned()
            || l.map.tour.touched(&l.desk)
            || l.train.fetching
            || l.code.busy()
            || l.jr.unsent()
    }

    /// 開著的那一課；設計台、學習路蓋著，或在寫程式就沒有
    pub(crate) fn map_open_key(&self) -> Option<String> {
        let p = &self.llm.map;
        (p.tour.open.clone()).filter(|_| !p.desk && !self.llm.jr.open && self.map_mine().is_none())
    }

    /// 畫面上看得到設計台的數字（全圖、別種課看不到，問 Natasha 時就不帶）
    pub(crate) fn desk_seen(&self) -> bool {
        let p = &self.llm.map;
        self.llm.jr.open || p.desk || (self.map_mine().is_none() && p.tour.on_desk())
    }

    /// 開著的那一題程式練習；學習路、設計台蓋著就不是在寫
    pub(crate) fn map_mine(&self) -> Option<&Code> {
        self.coding()
            .filter(|_| !self.llm.map.desk && !self.llm.jr.open)
    }

    /// 全圖或課頁；後端沒有全圖、切到設計台那頁是 None（照舊畫設計台）
    pub(crate) fn map_page(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = &self.llm.map;
        if p.desk {
            return None;
        }
        if let Some(c) = self.coding() {
            return Some(self.code_page(c, t, cx));
        }
        if p.tour.open.is_some() {
            return Some(self.map_lesson(t, cx));
        }
        match (&p.tour.map, &p.tour.map_at) {
            (Some(m), _) => Some(self.map_whole(m, t, cx)),
            (None, Fetch::Wait) => Some(self.map_waiting(t, cx)),
            _ => None,
        }
    }

    /// 設計台那頁最上面：回全圖（回課頁）；全圖讀不到寫原因、再試
    pub(crate) fn map_bar(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = &self.llm.map;
        if let (None, Fetch::Fail(e)) = (&p.tour.map, &p.tour.map_at) {
            return Some(
                (div().flex().flex_wrap().items_center().gap(px(12.)))
                    .child(muted(format!("LLM 全圖讀不到：{e}"), t))
                    .child(crate::late::retry(MAP_KEY, cx, |r, cx| r.map_load(cx)))
                    .into_any_element(),
            );
        }
        p.tour.map.as_ref()?;
        let label = match p.tour.lesson.as_ref().filter(|_| p.tour.open.is_some()) {
            Some(l) => format!("回{}", l.name()),
            None => "回全圖".into(),
        };
        Some(
            div()
                .flex()
                .child(
                    Button::new("llm-map-back")
                        .ghost()
                        .small()
                        .icon(Lucide::ArrowLeft)
                        .label(label)
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.llm.map.desk = false;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    /// 第一次拿全圖還沒回來：先說在讀，等太久給再試；設計台照樣可以先用
    fn map_waiting(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let again = |r: &mut Root, cx: &mut Context<Root>| r.map_load(cx);
        (div().flex().flex_col().gap(px(12.)).pt(px(8.)))
            .child(ui::heading("LLM 全圖"))
            .child(
                self.late(MAP_KEY, t, cx, again)
                    .unwrap_or_else(|| muted("載入中…", t)),
            )
            .child(
                div()
                    .flex()
                    .child(self.map_desk_button("llm-wait-desk", cx)),
            )
            .into_any_element()
    }

    fn map_desk_button(&self, id: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .icon(Lucide::SlidersHorizontal)
            .label("打開設計台")
            .on_click(cx.listener(|r, _, _, cx| {
                r.llm.map.desk = true;
                cx.notify();
            }))
    }

    /// 全圖：最上面我的模型、下一課、再考；下面一個主題一條軌
    fn map_whole(&self, m: &Map, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.llm.map;
        let now = m.now();
        let go = now.clone().map(|k| {
            Button::new("llm-map-go")
                .primary()
                .small()
                .label("接著上")
                .on_click(cx.listener(move |r, _, _, cx| r.map_open(k.clone(), cx)))
        });
        let again = course::again(m, self.all_due, "llm", t, cx, |r, lab, lesson, cx| {
            r.llm.jr.study.redo(std::slice::from_ref(&lab));
            r.map_enter(lesson, Some(lab), false, cx);
        });
        let stale = match &p.tour.map_at {
            Fetch::Fail(e) => Some(
                (div().flex().flex_wrap().items_center().gap(px(8.)))
                    .child(muted(format!("沒更新成：{e}"), t))
                    .child(crate::late::retry(MAP_KEY, cx, |r, cx| r.map_load(cx))),
            ),
            _ => None,
        };
        let head = ui::card(t)
            .flex_none()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(muted(format!("{} · {}", m.title, m.progress()), t).text_size(tx(12.)))
            .child(
                div()
                    .text_size(tx(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(m.head()),
            )
            .child(
                (div().flex().flex_wrap().items_center().gap(px(12.)))
                    .child(para(
                        &m.next_line().unwrap_or_else(|| "全部的課都上完了".into()),
                    ))
                    .children(go),
            )
            .children(again)
            .children(stale)
            .child(
                (div().flex().flex_wrap().gap(px(4.)).pt(px(2.)))
                    .child(self.map_desk_button("llm-map-desk", cx)),
            );
        let rails = course::rails(m, "llm", None, None, Self::map_open, t, cx);
        let credits =
            (!m.credits.is_empty()).then(|| self.map_credits(&m.credits, "llm-map-credit", t, cx));
        (div().id("llm-map"))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&p.scroll)
            .child(
                (div().flex().flex_col().gap(px(24.)).pb(px(32.)))
                    .pt(px(1.))
                    .px(px(1.))
                    .child(head)
                    .children((!m.one.is_empty()).then(|| muted(m.one.clone(), t)))
                    .children(rails)
                    .children(self.code_rail(t, cx))
                    .children(credits),
            )
            .into_any_element()
    }

    /// 出處和授權：能點的開瀏覽器
    fn map_credits(
        &self,
        all: &[nook_core::llm::map::Credit],
        id: &'static str,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        (div().flex().flex_col().gap(px(4.)))
            .child(ui::heading("出處和授權"))
            .children(all.iter().enumerate().map(|(i, c)| {
                let line = [c.title.as_str(), c.license.as_str()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                let d = div().id((id, i)).text_size(tx(13.)).child(line);
                match c.url.clone() {
                    Some(u) => d
                        .text_color(rgb(t.accent))
                        .cursor_pointer()
                        .hover(|d| d.underline())
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&u)))
                        .into_any_element(),
                    None => d.text_color(rgb(t.muted)).into_any_element(),
                }
            }))
            .into_any_element()
    }

    /// 課頁：四步由上往下，下面題目、名詞、延伸閱讀，最後上一課、下一課
    fn map_lesson(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.llm.map;
        let tour = &p.tour;
        let l = tour.lesson.as_ref();
        let title = match l {
            Some(l) => l.name(),
            None => (tour.open.as_ref())
                .and_then(|k| tour.atlas(self.cm_map())?.find(k))
                .map_or_else(String::new, |b| b.title),
        };
        let top = (div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .pb(px(16.)))
        .child(
            Button::new("llm-lesson-back")
                .ghost()
                .small()
                .icon(Lucide::ArrowLeft)
                .label("全圖")
                .on_click(cx.listener(|r, _, _, cx| r.map_close(cx))),
        )
        .child(ui::heading(title).flex_1().min_w_0().truncate());
        let again = |r: &mut Root, cx: &mut Context<Root>| {
            if let Some(k) = r.llm.map.tour.open.clone() {
                r.map_open(k, cx);
            }
        };
        let state = match (&tour.lesson_at, l) {
            (Fetch::Wait, None) => Some(
                self.late(LESSON_KEY, t, cx, again)
                    .unwrap_or_else(|| muted("載入中…", t)),
            ),
            (Fetch::Gone, _) => Some(muted("這課還在準備，先上別課", t)),
            (Fetch::Fail(e), _) => Some(
                (div().flex().flex_wrap().items_center().gap(px(12.)))
                    .child(muted(
                        if l.is_some() {
                            format!("沒更新成：{e}")
                        } else {
                            format!("這課讀不到：{e}")
                        },
                        t,
                    ))
                    .child(crate::late::retry(LESSON_KEY, cx, again)),
            ),
            _ => None,
        };
        let body = (div().flex().flex_col().gap(px(24.)))
            .children(state)
            .children(l.map(|l| self.map_lesson_body(l, t, cx)));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(top)
            .child(
                (div().id("llm-lesson"))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&p.lesson_scroll)
                    .pb(px(32.))
                    .child(body),
            )
            .into_any_element()
    }

    fn map_lesson_body(&self, l: &Lesson, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let tour = &self.llm.map.tour;
        let map = tour.atlas(self.cm_map());
        let name = |k: &String| map.map_or_else(|| k.clone(), |m| m.name(k));
        let needs = (!l.needs.is_empty()).then(|| {
            muted(
                format!(
                    "先學過：{}",
                    l.needs.iter().map(name).collect::<Vec<_>>().join("、")
                ),
                t,
            )
        });
        let mut n = 0;
        let mut step = |head: &str, body: Div| {
            n += 1;
            (div().flex().flex_col().gap(px(8.)))
                .child(
                    (div().flex().items_center().gap(px(8.)))
                        .child(
                            (div().flex_none().size(px(22.)).rounded_full())
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(rgb(t.sel))
                                .text_size(tx(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(n.to_string()),
                        )
                        .child(ui::heading(head.to_owned())),
                )
                .child(body)
        };
        let due: Vec<&str> =
            map.map_or(vec![], |m| m.due().iter().map(|a| a.lab.as_str()).collect());
        let labs = (!l.labs.is_empty()).then(|| {
            (div().flex().flex_col().gap(px(12.)))
                .child(ui::heading("題目"))
                .children(l.labs.iter().map(|x| {
                    let again = due.contains(&x.id.as_str());
                    let p = &self.llm.map;
                    let go = (p.due.borrow().as_ref() == Some(&x.id))
                        .then(|| (p.due.clone(), p.lesson_scroll.clone()));
                    (div().relative())
                        .children(go.map(|(due, page)| {
                            let look =
                                move |at: Bounds<Pixels>, window: &mut Window, _: &mut App| {
                                    if due.take().is_some() {
                                        window.on_next_frame(move |window, _| {
                                            let mut to = page.offset();
                                            to.y -= at.top() - page.bounds().top() - px(16.);
                                            page.set_offset(to);
                                            window.refresh();
                                        });
                                    }
                                };
                            canvas(look, |_, _, _, _| {}).absolute().inset_0()
                        }))
                        .child(self.jr_lab(Jr::Llm, x, again, t, cx))
                }))
        });
        let terms = (!l.terms.is_empty()).then(|| {
            (div().flex().flex_col().gap(px(6.)))
                .child(ui::heading("名詞"))
                .children(l.terms.iter().map(|x| {
                    (div().flex().flex_wrap().gap_x(px(8.)).text_size(tx(14.)))
                        .child(div().font_weight(FontWeight::MEDIUM).child(x.term.clone()))
                        .child(
                            (div().min_w_0().text_color(rgb(t.muted)))
                                .child(crate::said::said(&x.one)),
                        )
                }))
        });
        let real = l.real.as_ref().map(|x| self.map_real(x, t, cx));
        let build = self.map_build(l, t, cx);
        let derive = l.derivation().map(|(title, _)| {
            let body = self.llm.map.derive.view("llm-lesson-derive", t, cx);
            (div()
                .flex()
                .flex_col()
                .max_w(px(crate::chip::WIDE))
                .text_size(tx(14.)))
            .children(
                (!title.is_empty()).then(|| div().font_weight(FontWeight::MEDIUM).child(title)),
            )
            .when(body.is_none(), |d| d.child(muted("排版中…", t)))
            .children(body.into_iter().flatten())
        });
        let read = self.jr_read(&l.read, t, cx);
        let cited = l.cited();
        let credits =
            (!cited.is_empty()).then(|| self.map_credits(&cited, "llm-lesson-credit", t, cx));
        let notes = l.notes();
        let note = (!notes.is_empty()).then(|| {
            (div().flex().flex_col().gap(px(10.))).children(notes.iter().map(|p| para(p)))
        });
        let myth = (!l.myth.is_empty()).then(|| {
            let d = (div().flex().flex_col().items_start().gap(px(8.))).child(ui::heading(MYTH));
            match self.llm.map.myth {
                true => d.child(para(&l.myth)),
                false => d.child(
                    Button::new("llm-lesson-myth")
                        .secondary()
                        .small()
                        .label(MYTH_OPEN)
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.llm.map.myth = true;
                            cx.notify();
                        })),
                ),
            }
        });
        let (prev, next) = tour.near(map);
        let chip = home(&l.key) == CHIP;
        let nav =
            |id: &'static str, n: Option<nook_core::llm::map::Near>, word: &str, primary: bool| {
                n.map(|n| {
                    let key = n.key.clone();
                    let b = Button::new(id)
                        .small()
                        .label(format!("{word}：{}", n.title))
                        .on_click(cx.listener(move |r, _, _, cx| match chip {
                            // 晶片全圖的下一課可能是範例、Wiki
                            true => r.cm_open(key.clone(), cx),
                            false => r.map_open(key.clone(), cx),
                        }));
                    if primary {
                        b.primary()
                    } else {
                        b.secondary()
                    }
                })
            };
        let (prev, next) = (
            nav("llm-prev", prev, "上一課", false),
            nav("llm-next", next, "下一課", true),
        );
        (div().flex().flex_col().gap(px(24.)))
            .when(needs.is_some() || !l.goal.is_empty(), |d| {
                d.child(
                    (div().flex().flex_col().gap(px(4.)))
                        .children((!l.goal.is_empty()).then(|| para(&format!("學完：{}", l.goal))))
                        .children(needs),
                )
            })
            .child(step(
                "問題",
                para(if l.problem.is_empty() {
                    "（這課的問題還沒寫）"
                } else {
                    &l.problem
                }),
            ))
            .child(step("自己做", build))
            .children(note.map(|n| step(NOTE, n)))
            .children(derive.map(|d| step(Leaf::Derive.name(), d)))
            .children(real.map(|r| step(l.real_name(), r)))
            .children((!l.keep.is_empty()).then(|| step("留下的", para(&l.keep))))
            .children(labs)
            .children(myth)
            .children(terms)
            .children(read)
            .children(credits)
            .child(
                (div().flex().flex_wrap().gap(px(8.)).pt(px(4.)))
                    .children(prev)
                    .children(next)
                    .child(
                        Button::new("llm-lesson-ask")
                            .ghost()
                            .small()
                            .icon(Lucide::MessageCircle)
                            .label("請 Natasha 講這課")
                            .on_click(cx.listener(|r, _, _, cx| {
                                if let Some(a) = r.llm.map.tour.ask() {
                                    r.natasha_ask_chip(a, cx);
                                }
                            })),
                    ),
            )
    }

    /// 自己做：設計台照這課擺好（撥過的留著）、BPE 一步一步合、注意力接設計台推論那組；別的只有說明
    fn map_build(&self, l: &Lesson, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let b = &l.build;
        let say = (!b.say.is_empty()).then(|| para(&b.say));
        let col = div().flex().flex_col().gap(px(12.)).children(say);
        match b.kind {
            Make::Desk => {
                let v = self.llm.desk.view();
                let params = b.design().clone();
                col.child(muted(self.llm.map.tour.desk_says(), t))
                    .children(self.llm_look(b.look(), t, cx))
                    .child(
                        (div().flex().flex_col().gap(px(8.)))
                            .child(ui::heading("旋鈕"))
                            .child(self.llm_knobs(&v, self.main_w < ONE_COL_W, t, cx)),
                    )
                    .child(
                        (div().flex().flex_wrap().gap(px(8.)))
                            .child(
                                Button::new("llm-lesson-reset")
                                    .ghost()
                                    .small()
                                    .icon(Lucide::RotateCcw)
                                    .label("回到這課的起點")
                                    .on_click(cx.listener(move |r, _, _, cx| {
                                        let p = params.clone();
                                        r.llm_do(|d| _ = d.open(&p), cx);
                                    })),
                            )
                            .child(self.map_desk_button("llm-lesson-desk", cx)),
                    )
            }
            Make::Bpe => match b.bpe() {
                Some(x) => col.child(self.map_bpe(&x, t, cx)),
                None => col,
            },
            Make::Math(_) => {
                let table = self.toy_table();
                col.child(self.toy_view(b, t, cx)).children(
                    // 自己一個 id：同一頁還有規格表
                    table.map(|x| (div().id("toy-table")).child(self.map_real(&x, t, cx))),
                )
            }
            Make::Bench => {
                let done = self.lab_done(&l.key);
                let tasks = (b.tasks().into_iter().enumerate())
                    .map(|(i, s)| (s.to_owned(), done.get(i) == Some(&true)));
                let c = Course {
                    key: l.key.clone(),
                    title: l.title.clone(),
                    params: b.params.clone(),
                };
                col.child(self.toy_view(b, t, cx))
                    .child(crate::chip::tasks_view(tasks, t))
                    .child(
                        div().flex().child(
                            Button::new("llm-lesson-bench")
                                .small()
                                .label("打開實驗桌")
                                .on_click(
                                    cx.listener(move |r, _, _, cx| r.lab_lesson(c.clone(), cx)),
                                ),
                        ),
                    )
            }
            Make::Chip => {
                let (key, from) = (l.key.clone(), b.chip().map(str::to_owned));
                col.children(from.map(|from| {
                    div().flex().child(
                        Button::new("llm-lesson-chip")
                            .small()
                            .label("在我的晶片打開")
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.mychip_lesson(key.clone(), &from, cx)
                            })),
                    )
                }))
            }
            Make::Attn => col
                .child(muted(
                    "先看設計台現在這個模型：每多看一個字，KV 快取就多存一份",
                    t,
                ))
                .children(self.llm_look(b.look(), t, cx))
                .child(
                    div()
                        .flex()
                        .child(self.map_desk_button("llm-attn-desk", cx)),
                ),
            Make::None => col.when(b.say.is_empty(), |d| {
                d.child(muted("這課不用動手，看完直接做題", t))
            }),
        }
    }

    /// BPE：一步一步合，每個詞切成幾塊畫出來
    fn map_bpe(&self, x: &Bpe, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let last = x.steps.len().saturating_sub(1);
        let at = self.llm.map.bpe.min(last);
        let s = &x.steps[at];
        let piece = |w: &String, new: bool| {
            (div().px(px(6.)).py(px(2.)).rounded(px(4.)))
                .text_size(tx(14.))
                .font_family("monospace")
                .bg(if new {
                    ui::tint(t.accent, 0x40)
                } else {
                    rgb(t.hover)
                })
                .child(w.clone())
        };
        let merged = format!("{}{}", s.pair.0, s.pair.1);
        let go = |id: &'static str, label: &'static str, to: usize, off: bool| {
            Button::new(id)
                .small()
                .secondary()
                .label(label)
                .disabled(off)
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.llm.map.bpe = to;
                    cx.notify();
                }))
        };
        ui::card(t)
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(muted(format!("「{}」", x.text), t))
            .child(
                (div().flex().flex_wrap().gap_x(px(14.)).gap_y(px(6.))).children(
                    s.words.iter().map(|w| {
                        (div().flex().gap(px(2.)))
                            .children(w.iter().map(|p| piece(p, at > 0 && *p == merged)))
                    }),
                ),
            )
            .child(para(&x.line(at)))
            .child(
                (div().flex().flex_wrap().gap(px(8.)))
                    .child(go("llm-bpe-back", "上一步", at.saturating_sub(1), at == 0))
                    .child(go("llm-bpe-next", "合下一步", at + 1, at >= last))
                    .child(go("llm-bpe-start", "從頭", 0, at == 0)),
            )
    }

    /// 真的工具：一張表，下面寫出處
    fn map_real(&self, x: &nook_core::llm::map::Real, t: &Tokens, cx: &mut Context<Self>) -> Div {
        // 每列每格一個 id：兩格一樣的字不共用同一份選取
        let row =
            |i: usize, cells: Vec<String>, head: bool| {
                (div().id(("llm-real", i)).flex().gap(px(12.)).py(px(6.)))
                    .border_b_1()
                    .border_color(rgb(t.line))
                    .text_size(tx(13.))
                    .when(head, |d| d.text_color(rgb(t.muted)))
                    .children(cells.into_iter().enumerate().map(|(i, c)| {
                        (div().id(i).flex_1().min_w_0()).child(crate::said::said(&c))
                    }))
            };
        let link = x.link().map(|u| {
            let shown = u.clone();
            (div().id("llm-real-src"))
                .text_size(tx(13.))
                .text_color(rgb(t.accent))
                .cursor_pointer()
                .hover(|d| d.underline())
                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&u)))
                .child(format!("出處：{shown}"))
        });
        (div().flex().flex_col().gap(px(8.)))
            .children((!x.title.is_empty()).then(|| para(&x.title)))
            .children((!x.cols.is_empty()).then(|| row(0, x.cols.clone(), true)))
            .children((x.rows.iter().enumerate()).map(|(i, r)| row(i + 1, r.clone(), false)))
            .children((!x.note.is_empty()).then(|| {
                (div().text_size(tx(13.)).text_color(rgb(t.muted)))
                    .child(crate::said::said(&x.note))
            }))
            .children(link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{root, what};
    use nook_core::llm::code as cd;

    /// 在哪一頁都算：在下載模型、送出的程式在跑、釘著一份、課的設計台撥過
    #[gpui_kit::test]
    fn own_llm_work_keeps_it_open(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        let llm = |cx: &mut gpui_kit::VisualTestContext, f: &dyn Fn(&mut crate::llm::Llm)| {
            r.update(cx, |r, _| f(&mut r.llm))
        };
        let kept = Some("LLM 頁有還沒存的");
        assert_eq!(what(&r, cx), None);
        llm(cx, &|l| l.train.fetching = true);
        assert_eq!(what(&r, cx), kept, "在下載");
        llm(cx, &|l| l.train.fetching = false);
        assert_eq!(what(&r, cx), None);
        llm(cx, &|l| {
            let mut c = Code::new(cd::Problem::default(), Some("x = 1\n".into()));
            assert!(c.send(cd::Mode::Run));
            l.code.now = Some(c);
        });
        assert_eq!(what(&r, cx), kept, "程式在跑");
        llm(cx, &|l| {
            l.code.now.as_mut().unwrap().stop();
        });
        assert_eq!(what(&r, cx), None);
        llm(cx, &|l| l.desk.pin());
        assert_eq!(what(&r, cx), kept, "釘著一份");
        llm(cx, &|l| l.desk.unpin());
        assert_eq!(what(&r, cx), None);
        llm(cx, &|l| {
            let n = l.map.tour.ask_lesson("spec");
            let params: serde_json::Value =
                serde_json::from_str(&nook_core::llm::PRESETS[0].config.export()).unwrap();
            let x = serde_json::from_value(serde_json::json!({"key": "spec",
                "build": {"kind": "desk", "params": params}}));
            assert!(l.map.tour.got_lesson(n, "spec", Ok(Some(x.unwrap()))));
            assert!(l.map.tour.place(&mut l.desk));
        });
        assert_eq!(what(&r, cx), None, "剛擺好");
        llm(cx, &|l| {
            let at = l.desk.view().knobs[0].at;
            l.desk.set(0, usize::from(at == 0));
        });
        assert_eq!(what(&r, cx), kept, "撥過");
    }
}
