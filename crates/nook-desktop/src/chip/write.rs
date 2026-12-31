//! 「自己寫」分頁（#1194）：有標準答案的範例，自己寫一份 Verilog，送去跟答案跑同一組測試比，
//! 哪一段不一樣、哪一行編不過都標出來。送出、輪詢、結果整理在 `nook_core::write`（手機同一份），這裡只接畫面。
//! 他打的字只存在這台（快取的 write/ 底下），不寫進 log；開著這一頁問 Natasha 的那一次會帶上。

use std::time::Duration;

use gpui_kit::component::input::{
    Editor, EditorState, InputEvent, LineDecoration, LineDecorationCollection,
    LineDecorationProvider,
};
use gpui_kit::{Entity, Hsla, Subscription};
use nook_core::eda;
use nook_core::write::{self as wr, Tone, Write};

use super::*;
use crate::split::{WRITE_EDIT, WRITE_TASK};

#[derive(Default)]
pub(super) struct Panel {
    /// 哪個範例、寫到哪；切去別的分頁再回來還在
    pub(super) now: Option<Write>,
    pub(super) on: bool,
    box_: Option<Boxed>,
    /// 在下載疊著看的波形
    fetching: bool,
    /// 波形沒下載成的原因
    note: Option<String>,
}

/// 編輯框：哪個範例的、標紅的那幾行
struct Boxed {
    ex: String,
    state: Entity<EditorState>,
    marks: LineDecorationCollection,
    /// 現在標紅的（從 0 起）和顏色：變了才換
    shown: (Vec<usize>, Hsla),
    _sub: Subscription,
}

/// 編不過的那幾行整行墊紅
pub(super) struct Marks {
    rows: Vec<usize>,
    color: Hsla,
}

impl Marks {
    pub(super) fn new(rows: Vec<usize>, color: Hsla) -> Marks {
        Marks { rows, color }
    }

    pub(super) fn none(color: Hsla) -> Marks {
        Marks::new(vec![], color)
    }
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, rows: std::ops::Range<usize>, _: &App) -> Vec<LineDecoration> {
        (self.rows.iter())
            .filter(|r| rows.contains(r))
            .map(|&r| LineDecoration::new(r).with_background(self.color))
            .collect()
    }
}

impl Root {
    /// 這個檔的範例可以自己寫：範例的 id
    pub(super) fn write_has(&self, path: &Path) -> Option<String> {
        let x = self.ex_of(path)?;
        x.writable().map(|_| x.id.clone())
    }

    /// 「自己寫」開著，開的檔也是那個範例的
    pub(super) fn writing(&self) -> Option<&Write> {
        let p = &self.chip.write;
        let w = p.now.as_ref().filter(|_| p.on)?;
        (self.ex_of(self.chip.cur.as_ref()?.path())?.id == w.ex).then_some(w)
    }

    pub(super) fn write_open(&mut self, id: &str, cx: &mut Context<Self>) {
        let p = &mut self.chip.write;
        if p.now.as_ref().is_none_or(|w| w.ex != id) {
            let spec = (self.chip.ex.get(id)).and_then(|x| x.writable().cloned());
            p.now = spec.map(|s| {
                let kept = eda::dir().and_then(|d| wr::saved(&d, id));
                Write::new(id, s, kept)
            });
            p.note = None;
        }
        p.on = p.now.is_some();
        cx.notify();
    }

    /// 每次畫之前：換範例就換一個編輯框；編不過的那幾行標紅
    pub(super) fn write_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self.writing() else {
            return;
        };
        let (ex, code) = (w.ex.clone(), w.code().to_owned());
        let v = w.view();
        // 改過的字不再標：行號可能對不上了
        let rows: Vec<usize> = if v.stale {
            vec![]
        } else {
            (v.errors.iter())
                .filter(|e| e.0 > 0)
                .map(|e| e.0 - 1)
                .collect()
        };
        let color = Hsla {
            a: 0.22,
            ..Hsla::from(rgb(crate::theme::tokens(window).warn))
        };
        if (self.chip.write.box_.as_ref()).is_none_or(|b| b.ex != ex) {
            let state = cx.new(|cx| EditorState::new(window, cx).default_value(code));
            let marks = state.update(cx, |s, cx| {
                s.create_line_decorations_collection(
                    Rc::new(Marks {
                        rows: vec![],
                        color,
                    }),
                    cx,
                )
            });
            let _sub = cx.subscribe_in(&state, window, |r, s, ev: &InputEvent, _, cx| {
                if let InputEvent::Change = ev {
                    let code = s.read(cx).value();
                    r.write_typed(&code, cx);
                }
            });
            self.chip.write.box_ = Some(Boxed {
                ex,
                state,
                marks,
                shown: (vec![], color),
                _sub,
            });
        }
        let Some(b) = self.chip.write.box_.as_mut() else {
            return;
        };
        if b.shown != (rows.clone(), color) {
            b.shown = (rows.clone(), color);
            b.marks.set_provider(Rc::new(Marks { rows, color }), cx);
        }
    }

    /// 打了字：記下來、存在這台
    fn write_typed(&mut self, code: &str, cx: &mut Context<Self>) {
        let Some(w) = self.chip.write.now.as_mut() else {
            return;
        };
        if w.code() == code {
            return;
        }
        w.edit(code);
        if let Some(d) = eda::dir() {
            wr::save(&d, &w.ex, code);
        }
        cx.notify();
    }

    /// 「重來」：起頭的字放回框裡
    fn write_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self.chip.write.now.as_mut() else {
            return;
        };
        w.reset();
        let (ex, code) = (w.ex.clone(), w.code().to_owned());
        if let Some(d) = eda::dir() {
            wr::save(&d, &ex, &code);
        }
        if let Some(b) = self.chip.write.box_.as_ref().filter(|b| b.ex == ex) {
            b.state.update(cx, |s, cx| s.set_value(code, window, cx));
        }
        cx.notify();
    }

    fn write_send(&mut self, cx: &mut Context<Self>) {
        // 送出去之前框裡最新的字（打字的事件還沒輪到也算）
        let code = (self.chip.write.box_.as_ref()).map(|b| b.state.read(cx).value());
        if let Some(c) = code {
            self.write_typed(&c, cx);
        }
        self.chip.write.note = None;
        if let Some(w) = self.chip.write.now.as_mut() {
            w.send();
        }
        self.write_pump(cx);
    }

    fn write_stop(&mut self, cx: &mut Context<Self>) {
        let id = self.chip.write.now.as_mut().and_then(Write::stop);
        if let (Some(id), Some(api)) = (id, self.api.clone()) {
            (cx.background_executor())
                .spawn(async move { api.eda_cancel(&id) })
                .detach();
        }
        cx.notify();
    }

    /// 送出去、看跑到哪，一步一步到跑完
    fn write_pump(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(api) = self.api.clone() else {
            return;
        };
        let Some((want, ms)) = self.chip.write.now.as_mut().and_then(Write::ask) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let bg = cx.background_executor().clone();
            bg.timer(Duration::from_millis(ms)).await;
            let (a, w) = (api.clone(), want.clone());
            let got = bg.spawn(async move { a.eda_write(&w) }).await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                if let Some(w) = &mut r.chip.write.now {
                    w.got(&want, got);
                }
                r.write_pump(cx);
            });
        })
        .detach();
    }

    /// 「看波形」：標準答案、你的、比對疊在一起的那個波形，下載好用同一條路打開
    fn write_wave(&mut self, cx: &mut Context<Self>) {
        let Some(w) = self.chip.write.now.as_ref() else {
            return;
        };
        let (Some(run), Some(api)) = (w.wave_run().cloned(), self.api.clone()) else {
            return;
        };
        let Some(dir) = eda::dir() else {
            self.chip.write.note = Some("找不到快取資料夾，存不了波形".into());
            return cx.notify();
        };
        let Some(name) = run.wave() else { return };
        let ex = w.ex.clone();
        self.chip.write.fetching = true;
        self.chip.write.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let got = (cx.background_executor())
                .spawn(async move { api.eda_artifact(&run, name, &dir) })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.chip.write.fetching = false;
                match got {
                    Ok(p) => {
                        if let Some(x) = r.ex_shown(&p, &ex) {
                            let (title, design) = (x.title.clone(), x.seen_name().into_owned());
                            let title = SharedString::from(format!("自己寫：{title}"));
                            r.chip.titles.insert(p.clone(), title);
                            r.sim_from(p.clone(), &design, "自己寫跟標準答案疊著看的波形".into());
                        }
                        r.chip.write.on = false;
                        r.chip_open(p, cx);
                    }
                    Err(e) => r.chip.write.note = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 題目：要做什麼、腳位、怎麼測
    fn write_task(&self, w: &Write, t: &Tokens) -> gpui_kit::Div {
        let s = w.spec();
        let cell = |x: String, head: bool| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(head, |d| d.text_color(rgb(t.muted)))
                .child(x)
        };
        let ports = (div().flex().flex_col().gap(px(2.)).text_size(tx(12.)))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(cell("名字".into(), true))
                    .child(cell("方向".into(), true))
                    .child(cell("寬度".into(), true)),
            )
            .children(s.port_rows().into_iter().map(|[n, d, b]| {
                (div().flex().gap(px(8.)))
                    .child(cell(n, false).font_family("monospace"))
                    .child(cell(d, false))
                    .child(cell(b, false))
            }));
        let small = |s: &str| {
            (div().text_size(tx(12.)).font_weight(FontWeight::MEDIUM))
                .text_color(rgb(t.muted))
                .child(s.to_owned())
        };
        (div().flex().flex_col().gap(px(12.)))
            .child(
                (div().text_size(tx(15.)).font_weight(FontWeight::SEMIBOLD)).child(
                    if s.title.is_empty() {
                        format!("寫一個 {}", s.module)
                    } else {
                        s.title.clone()
                    },
                ),
            )
            .children((!s.task.is_empty()).then(|| para(&s.task)))
            .child(
                (div().flex().flex_col().gap(px(4.)))
                    .child(small(&format!("模組名字要叫 {}，腳位照這張", s.module)))
                    .child(ports),
            )
            .children((!s.tests.is_empty()).then(|| {
                (div().flex().flex_col().gap(px(4.)))
                    .child(small("怎麼測"))
                    .children(s.tests.iter().map(|x| {
                        (div().text_size(tx(13.)).line_height(tx(20.))).child(format!("・{x}"))
                    }))
            }))
            .child(
                (div().text_size(tx(12.)).text_color(rgb(t.muted))).child(format!(
                    "最多 {} 行、{} KB。寫到一半的存在這台電腦，問 Natasha 時會帶給她看。",
                    wr::MAX_LINES,
                    wr::MAX_BYTES / 1024
                )),
            )
    }

    /// 送出鈕底下：一句結論、編不過的行、log、比對表
    fn write_result(&self, w: &Write, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let v = w.view();
        let p = &self.chip.write;
        let keys = (div().flex().flex_wrap().items_center().gap(px(8.)))
            .child(
                Button::new("write-send")
                    .primary()
                    .small()
                    .icon(Lucide::Play)
                    .label(if v.busy { "在跑…" } else { "送出" })
                    .loading(v.busy)
                    .disabled(v.busy)
                    .tooltip("用同一組測試跟標準答案比")
                    .on_click(cx.listener(|r, _, _, cx| r.write_send(cx))),
            )
            .children(v.busy.then(|| {
                Button::new("write-stop")
                    .ghost()
                    .small()
                    .label("不等了")
                    .on_click(cx.listener(|r, _, _, cx| r.write_stop(cx)))
            }))
            .children(v.wave.then(|| {
                Button::new("write-wave")
                    .ghost()
                    .small()
                    .icon(Lucide::AudioLines)
                    .label("看波形")
                    .tooltip("標準答案、你的、哪裡不一樣，疊在一起看")
                    .loading(p.fetching)
                    .disabled(p.fetching)
                    .on_click(cx.listener(|r, _, _, cx| r.write_wave(cx)))
            }))
            .child(
                Button::new("write-reset")
                    .ghost()
                    .small()
                    .label("重來")
                    .tooltip("把一開始給的那份放回框裡")
                    .disabled(!v.moved || v.busy)
                    .on_click(cx.listener(|r, _, w, cx| r.write_reset(w, cx))),
            );
        let color = match v.tone {
            Tone::Calm | Tone::Busy => t.muted,
            Tone::Good => t.ok,
            Tone::Bad => t.warn,
        };
        let mono = |s: String| {
            div()
                .font_family("monospace")
                .text_size(tx(12.))
                .line_height(tx(18.))
                .child(s)
        };
        (div().flex().flex_col().gap(px(10.)))
            .child(keys)
            .child(
                (div().text_size(tx(14.)).line_height(tx(22.)))
                    .text_color(rgb(color))
                    .when(v.tone == Tone::Good, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(v.say.clone()),
            )
            .children(v.stale.then(|| {
                (div().text_size(tx(12.)).text_color(rgb(t.muted)))
                    .child("這是改之前那份的結果；改好再送一次")
            }))
            .children(p.note.clone().map(|n| {
                (div().text_size(tx(12.)).text_color(rgb(t.warn))).child(format!("波形沒拿到：{n}"))
            }))
            .children((!v.errors.is_empty()).then(|| {
                (div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(8.))
                    .rounded(px(6.)))
                .border_1()
                .border_color(rgb(t.warn))
                .children(v.errors.iter().map(|(line, text)| {
                    let at = if *line > 0 {
                        format!("第 {line} 行：")
                    } else {
                        String::new()
                    };
                    mono(format!("{at}{text}"))
                }))
            }))
            .children((!v.log.is_empty()).then(|| {
                (div().flex().flex_col().p(px(8.)).rounded(px(6.)))
                    .bg(rgb(t.panel))
                    .text_color(rgb(t.muted))
                    .children(v.log.iter().cloned().map(mono))
            }))
            .children(
                (v.compare.as_ref())
                    .map(|c| sim::compare_table(&format!("write-{}", w.ex), c, false, t)),
            )
    }

    /// 題目在左、編輯框和結果在右；窄的上下排
    pub(super) fn write_view(
        &self,
        w: &Write,
        tight: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let task = self.write_task(w, t);
        let editor = (self.chip.write.box_.as_ref())
            .filter(|b| b.ex == w.ex)
            .map(|b| {
                let h = self.pane_auto(&WRITE_EDIT, WRITE_EDIT.def);
                (div().flex().flex_col())
                    .child(Editor::new(&b.state).h(px(h)))
                    .child(self.splitter_at(&WRITE_EDIT, h, t, cx))
            });
        let work = (div().flex().flex_col().gap(px(12.)))
            .children(editor)
            .child(self.write_result(w, t, cx));
        if tight {
            return (div().id("write").size_full().overflow_y_scroll())
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(task.flex_none())
                .child(work.flex_none())
                .into_any_element();
        }
        (div().size_full().flex())
            .child(crate::ui::apart(
                "pick-write-task",
                (div()
                    .id("write-task")
                    .flex_none()
                    .w(px(self.pane_w(&WRITE_TASK)))
                    .h_full())
                .overflow_y_scroll()
                .child(task),
            ))
            .child(
                (div().flex_none().h_full().px(px(10.))).child(self.splitter(&WRITE_TASK, t, cx)),
            )
            .child(
                (div().id("write-work").flex_1().min_w_0().h_full())
                    .overflow_y_scroll()
                    .child(work),
            )
            .into_any_element()
    }
}
