//! 程式練習（#1210）：全圖下面一塊列出題目（過了、該再寫的有記號），點一題進題目頁：
//! 左邊題目、範例、會檢查什麼，右邊程式框、試跑／送出、每個檢查對不對、錯在第幾行。
//! 題目、送出、輪詢、結果整理在 `nook_core::llm::code`（手機同一份），這裡只接畫面。
//! 他打的字只存在這台（快取的 eda/code 底下，登出時刪），不寫進 log；開著這一題問 Natasha 的那一次會帶上。

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Editor, EditorState, InputEvent, LineDecoration, LineDecorationCollection,
    LineDecorationProvider, TabSize,
};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable};
use gpui_kit::{
    div, prelude::*, rgb, AnyElement, App, Context, Div, Entity, FontWeight, Hsla, Subscription,
    Window,
};
use nook_core::eda;
use nook_core::llm::code::{self as cd, Board, Code, Mark, Mode, Tone};

use crate::split::{CODE_EDIT, CODE_TASK};
use crate::theme::{px, tx, Tokens};
use crate::wiki::today;
use crate::{ui, Root};

/// 程式框跟著行數長（多留兩行），在這之間：框越矮，滑鼠停在框上捲不動整頁的地方越少
const EDIT_H: (f32, f32) = (160., 440.);
/// 程式框一行多高
const EDIT_LINE: f32 = 20.;
/// 比這窄題目和程式框上下排
const TWO_COL_W: f32 = 880.;
/// 等太久那句的鍵
const BOARD_KEY: &str = "llm-code";

#[derive(Default)]
pub(crate) struct Panel {
    board: Option<Board>,
    /// 哪一天問過（開著過夜，該再寫的題才會換）
    asked: Option<i64>,
    /// 題目讀不到的原因
    err: Option<String>,
    /// 開著的那題、寫到哪；回全圖再進同一題還在
    pub(super) now: Option<Code>,
    pub(crate) on: bool,
    /// 關掉前開著的那題：題目回來了就開
    pub(crate) want: Option<String>,
    box_: Option<Boxed>,
    scroll: gpui_kit::ScrollHandle,
}

impl Panel {
    /// 送出的還在跑（回全圖了也算）
    pub(crate) fn busy(&self) -> bool {
        self.now.as_ref().is_some_and(Code::busy)
    }
}

/// 程式框：哪一題的、標紅的那一行
struct Boxed {
    id: String,
    state: Entity<EditorState>,
    marks: LineDecorationCollection,
    shown: (Option<usize>, Hsla),
    _sub: Subscription,
}

/// 錯的那一行整行墊紅
struct Marks {
    row: Option<usize>,
    color: Hsla,
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, rows: std::ops::Range<usize>, _: &App) -> Vec<LineDecoration> {
        (self.row.iter())
            .filter(|r| rows.contains(r))
            .map(|&r| LineDecoration::new(r).with_background(self.color))
            .collect()
    }
}

fn muted(s: impl Into<gpui_kit::SharedString>, t: &Tokens) -> Div {
    div()
        .text_size(tx(13.))
        .text_color(rgb(t.muted))
        .child(s.into())
}

fn mono(s: impl Into<gpui_kit::SharedString>, cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(tx(12.))
        .line_height(tx(18.))
        .child(s.into())
}

impl Root {
    /// LLM 頁每次畫之前（map_tick 叫）：今天還沒問過題目就問
    pub(crate) fn code_tick(&mut self, cx: &mut Context<Self>) {
        if self.llm.code.asked != Some(today()) && self.api.is_some() {
            self.code_load(cx);
        }
    }

    pub(crate) fn code_load(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let w = self.wait(BOARD_KEY, cx);
        self.llm.code.asked = Some(today());
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.code_board() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest(BOARD_KEY, w) {
                    return;
                }
                let p = &mut r.llm.code;
                match got {
                    Ok(b) => (p.board, p.err) = (Some(cd::clean(b)), None),
                    Err(e) => p.err = Some(eda::error_text(&e)),
                }
                if let Some(id) = p.want.take_if(|_| p.board.is_some()) {
                    r.code_open(&id, cx);
                }
                // 測試用：NOOK_OPEN=llm:code:<題號> 直接開那題
                #[cfg(debug_assertions)]
                if let Some(id) = (std::env::var("NOOK_OPEN").ok())
                    .and_then(|o| o.strip_prefix("llm:code:").map(str::to_owned))
                    .filter(|_| r.llm.code.now.is_none())
                {
                    r.code_open(&id, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn code_open(&mut self, id: &str, cx: &mut Context<Self>) {
        let p = &mut self.llm.code;
        p.want = None;
        if p.now.as_ref().is_none_or(|c| c.id() != id) {
            let Some(problem) = p.board.as_ref().and_then(|b| b.problem(id)).cloned() else {
                return;
            };
            let kept = eda::dir().and_then(|d| cd::saved(&d, id));
            p.now = Some(Code::new(problem, kept));
            p.scroll.set_offset(gpui_kit::point(px(0.), px(0.)));
        }
        p.on = true;
        cx.notify();
    }

    fn code_close(&mut self, cx: &mut Context<Self>) {
        self.llm.code.on = false;
        cx.notify();
    }

    /// 開著的那題（給 Natasha、決定畫哪頁）
    pub(crate) fn coding(&self) -> Option<&Code> {
        let p = &self.llm.code;
        p.now.as_ref().filter(|_| p.on)
    }

    /// 每次畫之前：換題就換一個程式框；錯的那一行標紅
    pub(crate) fn code_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.coding() else { return };
        let (id, code, row) = (c.id().to_owned(), c.code().to_owned(), c.view().line);
        let row = row.map(|n| n - 1);
        let color = Hsla {
            a: 0.22,
            ..Hsla::from(rgb(crate::theme::tokens(window).warn))
        };
        if (self.llm.code.box_.as_ref()).is_none_or(|b| b.id != id) {
            let state = cx.new(|cx| {
                EditorState::new(window, cx)
                    .tab_size(TabSize {
                        tab_size: 4,
                        hard_tabs: false,
                    })
                    .default_value(code)
            });
            let marks = state.update(cx, |s, cx| {
                s.create_line_decorations_collection(Rc::new(Marks { row: None, color }), cx)
            });
            let _sub = cx.subscribe_in(&state, window, |r, s, ev: &InputEvent, _, cx| {
                if let InputEvent::Change = ev {
                    let code = s.read(cx).value();
                    r.code_typed(&code, cx);
                }
            });
            self.llm.code.box_ = Some(Boxed {
                id,
                state,
                marks,
                shown: (None, color),
                _sub,
            });
        }
        let Some(b) = self.llm.code.box_.as_mut() else {
            return;
        };
        if b.shown != (row, color) {
            b.shown = (row, color);
            b.marks.set_provider(Rc::new(Marks { row, color }), cx);
        }
    }

    /// 打了字：記下來、存在這台
    fn code_typed(&mut self, code: &str, cx: &mut Context<Self>) {
        let Some(c) = self.llm.code.now.as_mut() else {
            return;
        };
        if c.code() == code {
            return;
        }
        c.edit(code);
        if let Some(d) = eda::dir() {
            cd::save(&d, c.id(), &c.problem.stub, code);
        }
        cx.notify();
    }

    /// 「重來」：起頭的字放回框裡
    fn code_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.llm.code.now.as_mut() else {
            return;
        };
        c.reset();
        let (id, code) = (c.id().to_owned(), c.code().to_owned());
        if let Some(d) = eda::dir() {
            cd::save(&d, &id, &c.problem.stub, &code);
        }
        if let Some(b) = self.llm.code.box_.as_ref().filter(|b| b.id == id) {
            b.state.update(cx, |s, cx| s.set_value(code, window, cx));
        }
        cx.notify();
    }

    fn code_send(&mut self, mode: Mode, cx: &mut Context<Self>) {
        // 送出去之前框裡最新的字（打字的事件還沒輪到也算）
        let code = (self.llm.code.box_.as_ref()).map(|b| b.state.read(cx).value());
        if let Some(c) = code {
            self.code_typed(&c, cx);
        }
        if let Some(c) = self.llm.code.now.as_mut() {
            c.send(mode);
        }
        self.code_pump(cx);
    }

    fn code_stop(&mut self, cx: &mut Context<Self>) {
        let id = self.llm.code.now.as_mut().and_then(Code::stop);
        if let (Some(id), Some(api)) = (id, self.api.clone()) {
            (cx.background_executor())
                .spawn(async move { api.eda_cancel(&id) })
                .detach();
        }
        cx.notify();
    }

    /// 送出去、看跑到哪，一步一步到跑完；送出的跑完了再拿一次題目（過了的記號會變）
    fn code_pump(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(api) = self.api.clone() else {
            return;
        };
        let Some((want, ms)) = self.llm.code.now.as_mut().and_then(Code::ask) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let bg = cx.background_executor().clone();
            bg.timer(Duration::from_millis(ms)).await;
            let (a, w) = (api.clone(), want.clone());
            let got = bg.spawn(async move { a.code_step(&w) }).await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let done = (r.llm.code.now.as_mut()).and_then(|c| c.got(&want, got));
                if done == Some(Mode::Submit) {
                    r.code_load(cx);
                }
                r.code_pump(cx);
            });
        })
        .detach();
    }

    /// 全圖下面那塊：題目一排，過了打勾、該再寫的有箭頭
    pub(crate) fn code_rail(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = &self.llm.code;
        let Some(b) = &p.board else {
            let e = p.err.clone()?;
            return Some(
                (div().flex().flex_wrap().items_center().gap(px(8.)))
                    .child(muted(format!("程式練習讀不到：{e}"), t))
                    .child(crate::late::retry(BOARD_KEY, cx, |r, cx| r.code_load(cx)))
                    .into_any_element(),
            );
        };
        if b.problems.is_empty() {
            return None;
        }
        let open = p.now.as_ref().map(|c| c.id().to_owned());
        let chips = b.problems.iter().map(|q| {
            let id = q.id.clone();
            let label = format!("{} {}", q.id, q.title);
            let chip = ui::chip(
                gpui_kit::SharedString::from(format!("llm-code-{}", q.id)),
                label,
                open.as_deref() == Some(q.id.as_str()),
                t,
            );
            let chip = match b.mark(&q.id) {
                Mark::Passed => chip.icon(Icon::new(Lucide::Check).text_color(rgb(t.ok))),
                Mark::Again => chip
                    .icon(Icon::new(Lucide::RotateCcw).text_color(rgb(t.accent)))
                    .tooltip("過了，今天該再寫一次"),
                Mark::Tried | Mark::New => chip,
            };
            chip.on_click(cx.listener(move |r, _, _, cx| r.code_open(&id, cx)))
                .into_any_element()
        });
        Some(
            (div().flex().flex_col().gap(px(10.)).pt(px(4.)))
                .child(
                    (div().flex().flex_wrap().items_baseline().gap_x(px(10.)))
                        .child(ui::heading("程式練習"))
                        .child(muted(b.summary(), t).text_size(tx(12.))),
                )
                .child(muted(
                    "自己寫 Python 小零件，送到沙箱跑、判對錯；寫好的會接到後面的課",
                    t,
                ))
                .child(
                    (div().flex().flex_wrap().gap(px(4.)))
                        .pl(px(12.))
                        .border_l_2()
                        .border_color(rgb(t.line))
                        .children(chips.collect::<Vec<_>>()),
                )
                .into_any_element(),
        )
    }

    /// 題目：要做什麼、函式長怎樣、範例、會檢查什麼
    fn code_task(&self, c: &Code, t: &Tokens, cx: &App) -> Div {
        let q = &c.problem;
        let small = |s: &str| {
            (div().text_size(tx(12.)).font_weight(FontWeight::MEDIUM))
                .text_color(rgb(t.muted))
                .child(s.to_owned())
        };
        let examples = (!q.examples.is_empty()).then(|| {
            (div().flex().flex_col().gap(px(4.)))
                .child(small("範例"))
                .children(q.examples.iter().map(|e| {
                    (div().flex().flex_wrap().gap_x(px(8.)))
                        // 比欄寬長的要折行，不是切掉
                        .child(mono(e.call.clone(), cx).max_w_full())
                        .child(
                            mono(format!("→ {}", e.want), cx)
                                .max_w_full()
                                .text_color(rgb(t.muted)),
                        )
                }))
        });
        let tests = (!q.tests.is_empty()).then(|| {
            (div().flex().flex_col().gap(px(4.)))
                .child(small("送出時會檢查"))
                .children(q.tests.iter().map(|x| {
                    (div().text_size(tx(13.)).line_height(tx(20.))).child(format!("・{x}"))
                }))
        });
        (div().flex().flex_col().gap(px(14.)))
            .child(
                div()
                    .text_size(tx(14.))
                    .line_height(tx(22.))
                    .child(q.task.clone()),
            )
            .children((!q.signature.is_empty()).then(|| {
                (div().flex().flex_col().gap(px(4.)))
                    .child(small("要寫的函式"))
                    .child(mono(q.signature.clone(), cx))
            }))
            .children(examples)
            .children(tests)
            .children((!q.connects.is_empty()).then(|| muted(format!("接到哪：{}", q.connects), t)))
            .child(
                (div().text_size(tx(12.)).text_color(rgb(t.muted))).child(format!(
                    "{}。最多 {} 行、{} KB。寫到一半的存在這台電腦，問 Natasha 時會帶給她看。",
                    q.rules(),
                    nook_core::write::MAX_LINES,
                    nook_core::write::MAX_BYTES / 1024
                )),
            )
    }

    /// 程式框底下：試跑、送出、一句結論、每個檢查、他 print 的
    fn code_result(&self, c: &Code, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let v = c.view();
        let busy = v.busy.is_some();
        let keys = (div().flex().flex_wrap().items_center().gap(px(8.)))
            .child(
                Button::new("code-run")
                    .small()
                    .icon(Lucide::Play)
                    .label("試跑")
                    .loading(v.busy == Some(Mode::Run))
                    .disabled(busy)
                    .tooltip("只跑上面的範例，看得到預期值")
                    .on_click(cx.listener(|r, _, _, cx| r.code_send(Mode::Run, cx))),
            )
            .child(
                Button::new("code-submit")
                    .primary()
                    .small()
                    .icon(Lucide::ListChecks)
                    .label("送出")
                    .loading(v.busy == Some(Mode::Submit))
                    .disabled(busy)
                    .tooltip("跑全部的檢查，含沒給你看的邊界情況")
                    .on_click(cx.listener(|r, _, _, cx| r.code_send(Mode::Submit, cx))),
            )
            .children(busy.then(|| {
                Button::new("code-stop")
                    .ghost()
                    .small()
                    .label("不等了")
                    .on_click(cx.listener(|r, _, _, cx| r.code_stop(cx)))
            }))
            .child(
                Button::new("code-reset")
                    .ghost()
                    .small()
                    .label("重來")
                    .tooltip("把一開始給的那份放回框裡")
                    .disabled(!v.moved || busy)
                    .on_click(cx.listener(|r, _, w, cx| r.code_reset(w, cx))),
            );
        let color = match v.tone {
            Tone::Calm | Tone::Busy => t.muted,
            Tone::Good => t.ok,
            Tone::Bad => t.warn,
        };
        let checks = (!v.checks.is_empty()).then(|| {
            (div().flex().flex_col().gap(px(6.))).children(v.checks.iter().map(|k| {
                let icon = if k.ok {
                    Icon::new(Lucide::Check).text_color(rgb(t.ok))
                } else {
                    Icon::new(Lucide::X).text_color(rgb(t.warn))
                };
                let pair = match (&k.want, &k.got) {
                    (Some(w), Some(g)) if !k.ok => Some(format!("應該是 {w}，你的是 {g}")),
                    (Some(w), _) => Some(format!("→ {w}")),
                    _ => None,
                };
                (div().flex().gap(px(8.)).items_start())
                    .child(div().flex_none().pt(px(2.)).child(icon.small()))
                    .child(
                        (div().flex_1().min_w_0().flex().flex_col().gap(px(2.)))
                            .child(mono(k.show.clone(), cx))
                            .children(pair.map(|s| mono(s, cx).text_color(rgb(t.muted))))
                            .children((!k.ok && !k.explain.is_empty()).then(|| {
                                (div().text_size(tx(13.)).line_height(tx(20.)))
                                    .child(k.explain.clone())
                            })),
                    )
            }))
        });
        (div().flex().flex_col().gap(px(10.)))
            .child(keys)
            .child(
                (div().text_size(tx(14.)).line_height(tx(22.)))
                    .text_color(rgb(color))
                    .when(v.tone == Tone::Good, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(v.say.clone()),
            )
            .children(
                v.stale
                    .then(|| muted("這是改之前那份的結果；改好再送一次", t).text_size(tx(12.))),
            )
            .children(checks)
            .children((!v.stdout.is_empty()).then(|| {
                (div().flex().flex_col().gap(px(4.)))
                    .child(muted("你 print 的", t).text_size(tx(12.)))
                    .child(
                        (div().p(px(8.)).rounded(px(6.)))
                            .bg(rgb(t.panel))
                            .child(mono(v.stdout.clone(), cx)),
                    )
            }))
    }

    /// 題目頁：上面回全圖和題號；寬的題目在左、程式框在右，窄的上下排
    pub(crate) fn code_page(&self, c: &Code, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let top = (div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .pb(px(8.)))
        .child(
            Button::new("code-back")
                .ghost()
                .small()
                .icon(Lucide::ArrowLeft)
                .label("全圖")
                .on_click(cx.listener(|r, _, _, cx| r.code_close(cx))),
        )
        .child(
            ui::heading(format!("程式練習 {}：{}", c.problem.id, c.problem.title))
                .flex_1()
                .min_w_0()
                .truncate(),
        );
        let task = self.code_task(c, t, cx);
        let editor = (self.llm.code.box_.as_ref())
            .filter(|b| b.id == c.id())
            .map(|b| {
                let lines = c.code().lines().count() as f32 + 2.;
                let h = (lines * EDIT_LINE + 16.).clamp(EDIT_H.0, EDIT_H.1);
                let h = self.pane_auto(&CODE_EDIT, h);
                (div().flex().flex_col())
                    .child(Editor::new(&b.state).h(px(h)))
                    .child(self.splitter_at(&CODE_EDIT, h, t, cx))
            });
        let work = (div().flex().flex_col().gap(px(12.)))
            .children(editor)
            .child(self.code_result(c, t, cx));
        let body = if self.main_w < TWO_COL_W {
            (div().id("code-page").flex_1().min_h_0().overflow_y_scroll())
                .track_scroll(&self.llm.code.scroll)
                .child(
                    (div().flex().flex_col().gap(px(16.)).pb(px(24.)))
                        .child(task)
                        .child(work),
                )
                .into_any_element()
        } else {
            (div().flex_1().min_h_0().flex())
                .child(crate::ui::apart(
                    "pick-code-task",
                    (div()
                        .id("code-task")
                        .flex_none()
                        .w(px(self.pane_w(&CODE_TASK)))
                        .h_full())
                    .overflow_y_scroll()
                    .track_scroll(&self.llm.code.scroll)
                    .pb(px(24.))
                    .child(task),
                ))
                .child(
                    (div().flex_none().h_full().px(px(10.)))
                        .child(self.splitter(&CODE_TASK, t, cx)),
                )
                .child(
                    (div().id("code-work").flex_1().min_w_0().h_full())
                        .overflow_y_scroll()
                        .pb(px(24.))
                        .child(work),
                )
                .into_any_element()
        };
        (div().size_full().flex().flex_col())
            .child(top)
            .child(body)
            .into_any_element()
    }
}
