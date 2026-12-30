//! 十二站裡的後段流程（#1148）：轉旋鈕、送跑、看做到哪站，每站的數字跟上一次比、最慢的路、時脈樹、擁擠圖，版圖走開檔那條路。
//! 放什麼、怎麼比、停在哪都在 `nook_core::flow`；圖在 `nook_draw::flow`；這裡只畫。

use nook_core::flow::{Pic, Row, Shape, Stages, View, DESIGN};
use nook_draw::flow as draw;

use super::*;
use crate::Section;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Panel {
    /// 正在讀一輪，或等下一輪
    armed: bool,
    /// 正在讀一輪
    reading: bool,
    /// 打開版圖：正在拿、拿不到的原因
    pub(super) note: Option<SharedString>,
    area: Rc<Cell<Bounds<Pixels>>>,
}

/// 圖和它在 w 寬時多高
enum Plot {
    Path(draw::TimingPath),
    Clock(draw::ClockTree),
    Jam(draw::Congestion),
}

impl Plot {
    fn new(s: &Stages, pic: Pic) -> Option<Plot> {
        Some(match pic {
            Pic::Path => {
                let p = s.slowest()?;
                Plot::Path(draw::TimingPath {
                    stages: (p.steps.iter())
                        .map(|x| draw::PathStage {
                            name: x.name(),
                            ns: x.delay_ns,
                        })
                        .collect(),
                    period_ns: s.knobs?.clock_ns,
                    required_ns: p.need_ns,
                    slack_ns: p.slack_ns,
                })
            }
            Pic::Clock => Plot::Clock(draw::ClockTree {
                nodes: (s.clock_tree.iter())
                    .map(|n| draw::ClockNode {
                        parent: n.parent,
                        name: n.text(),
                        ns: n.at_ns,
                    })
                    .collect(),
                skew_ns: s.skew_ns.unwrap_or_default(),
            }),
            Pic::Jam => {
                let c = s.congestion.as_ref()?;
                Plot::Jam(draw::Congestion {
                    cols: c.cols,
                    rows: c.rows,
                    ratio: c.ratio.clone(),
                })
            }
        })
    }

    fn height(&self, w: f64) -> f64 {
        match self {
            Plot::Path(p) => p.height(),
            Plot::Clock(p) => p.height(),
            Plot::Jam(p) => p.height(w),
        }
    }
}

impl Root {
    /// 每次畫晶片頁：開著的這一站有這塊、還沒問過就問，有在跑就幾秒讀一輪
    pub(super) fn fl_prepare(&mut self, cx: &mut Context<Self>) {
        let j = &self.chip.jr;
        if j.flow.armed || !j.open || !j.study.flow.stale() || j.study.flow_view().is_none() {
            return;
        }
        if !j.study.flow.active() {
            return self.fl_read(cx);
        }
        self.chip.jr.flow.armed = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(nook_core::eda::POLL_SECS))
                .await;
            let _ = this.update(cx, |r, cx| {
                r.chip.jr.flow.armed = false;
                // 離開就停；回來畫的時候 fl_prepare 再排
                if r.section == Section::Chip && r.chip.jr.open {
                    r.fl_read(cx);
                }
            });
        })
        .detach();
    }

    fn fl_read(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("flow-read", cx);
        let j = &mut self.chip.jr;
        (j.flow.armed, j.flow.reading) = (true, true);
        let want = j.study.flow.want();
        cx.spawn(async move |this, cx| {
            let (a, w) = (api.clone(), want.clone());
            let got = (cx.background_executor())
                .spawn(async move { a.eda_flow(&w) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.newest("flow-read", n) {
                    return;
                }
                let j = &mut r.chip.jr;
                (j.flow.armed, j.flow.reading) = (false, false);
                if r.same_api(&api) {
                    r.chip.jr.study.flow.got(&want, got);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fl_again(&mut self, cx: &mut Context<Self>) {
        self.chip.jr.study.flow.retry();
        self.fl_read(cx);
        cx.notify();
    }

    fn fl_turn(&mut self, clock_ns: Option<f64>, util: Option<f64>, cx: &mut Context<Self>) {
        let s = &mut self.chip.jr.study;
        if let Some(all) = &s.all.layout {
            s.flow.turn(all, clock_ns, util);
        }
        cx.notify();
    }

    fn fl_run(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let s = &mut self.chip.jr.study;
        let Some(k) = (s.all.layout.as_ref()).and_then(|all| s.flow.start(all)) else {
            return;
        };
        let n = self.wait("flow-run", cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.eda_layout(k) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if r.same_api(&api) && r.newest("flow-run", n) {
                    r.chip.jr.study.flow.started(got);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn fl_stop(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(id) = self.chip.jr.study.flow.stop() else {
            return;
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.eda_cancel(&id) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if r.same_api(&api) {
                    r.chip.jr.study.flow.stopped(got);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 下載一站的版圖，用晶片頁的版圖檢視打開；按「返回」回到這一站
    fn fl_open(&mut self, s: Shape, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(dir) = nook_core::eda::dir() else {
            self.chip.jr.flow.note = Some("找不到快取資料夾，存不了版圖".into());
            return cx.notify();
        };
        self.chip.jr.flow.note = Some("打開中…".into());
        let n = self.wait("flow-gds", cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, x) = (api.clone(), s.clone());
            let got = (cx.background_executor())
                .spawn(async move { a.eda_shape(&x, &dir) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("flow-gds", n) {
                    return;
                }
                match got {
                    Ok(p) => {
                        r.chip.jr.flow.note = None;
                        r.chip.titles.insert(p.clone(), s.title.clone().into());
                        // 記成這個設計的：不是使用者自己電腦上的檔
                        r.sim_from(p.clone(), DESIGN, s.title);
                        r.chip_open(p, cx);
                    }
                    Err(e) => r.chip.jr.flow.note = Some(format!("版圖打不開：{e}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 後段流程那塊：旋鈕、跑到哪、這一站的結果
    pub(super) fn fl_view(&self, v: View, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let muted = |s: String| div().text_size(tx(13.)).text_color(rgb(t.muted)).child(s);
        let knob = |name: &'static str, picks: Vec<AnyElement>| {
            (div().flex().gap(px(4.)))
                .child(muted(name.into()).flex_none().w(px(60.)).pt(px(5.)))
                .child((div().flex().flex_1().min_w_0().flex_wrap().gap(px(4.))).children(picks))
        };
        let clocks = (v.clocks.iter().enumerate())
            .map(|(i, p)| {
                let x = p.value;
                ui::chip(("fl-clock", i), p.label.clone(), p.on, t)
                    .on_click(cx.listener(move |r, _, _, cx| r.fl_turn(Some(x), None, cx)))
                    .into_any_element()
            })
            .collect();
        let utils = (v.utils.iter().enumerate())
            .map(|(i, p)| {
                let x = p.value;
                ui::chip(("fl-util", i), p.label.clone(), p.on, t)
                    .on_click(cx.listener(move |r, _, _, cx| r.fl_turn(None, Some(x), cx)))
                    .into_any_element()
            })
            .collect();
        let run = match &v.busy {
            Some(b) => Button::new("fl-stop")
                .secondary()
                .small()
                .label("取消")
                .disabled(b.stopping)
                .on_click(cx.listener(|r, _, _, cx| r.fl_stop(cx))),
            None => Button::new("fl-run")
                .primary()
                .small()
                .label(if v.sending {
                    "送出中…"
                } else {
                    "跑一次"
                })
                .disabled(!v.can)
                .on_click(cx.listener(|r, _, _, cx| r.fl_run(cx))),
        };
        let busy = v.busy.as_ref().map(|b| {
            let steps = b.steps.iter().map(|s| {
                let on = s.state == "now";
                (div().flex().items_center().gap(px(4.)))
                    .text_size(tx(13.))
                    .text_color(rgb(if on { t.accent } else { t.muted }))
                    .when(on, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .children(
                        (s.state == "done")
                            .then(|| Icon::new(Lucide::Check).size(px(13.)).text_color(rgb(t.ok))),
                    )
                    .child(s.name)
            });
            (div().flex().flex_col().gap(px(6.)))
                .child(para(&b.line))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(14.))
                        .gap_y(px(4.))
                        .children(steps),
                )
        });
        let slow = if v.sending {
            self.late("flow-run", t, cx, |r, cx| {
                r.chip.jr.study.flow.give_up();
                r.fl_again(cx);
            })
        } else if self.chip.jr.flow.reading {
            self.late("flow-read", t, cx, |r, cx| r.fl_read(cx))
        } else {
            None
        };
        let bad = v.bad.map(|e| {
            (div().flex().flex_wrap().items_center().gap(px(12.)))
                .child(para(&e).max_w_full().text_color(rgb(t.warn)))
                .children(v.again.then(|| {
                    crate::late::retry("flow-read", cx, |r: &mut Root, cx| r.fl_again(cx))
                }))
        });
        let set = ui::card(t)
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(ui::heading("真的跑一次後段流程"))
            .child(muted(v.how))
            .child(knob("時脈週期", clocks))
            .child(knob("塞多滿", utils))
            .child(div().flex().child(run))
            .children(busy)
            .children(slow)
            .children(bad);

        let head = match &v.was {
            Some(w) => format!("{}，跟{w}比", v.now),
            None => v.now.clone(),
        };
        let shapes = (v.shapes.into_iter().enumerate()).map(|(i, s)| {
            Button::new(("fl-gds", i))
                .secondary()
                .small()
                .label(s.label.clone())
                .on_click(cx.listener(move |r, _, _, cx| r.fl_open(s.clone(), cx)))
        });
        let opening = self.chip.jr.flow.note.clone().map(|e| muted(e.to_string()));
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(set)
            .child(ui::heading(head))
            .children(v.stopped.map(|s| para(&s).text_color(rgb(t.warn))))
            .children(v.tip.iter().map(|s| para(s)))
            .children(v.here.map(muted))
            .children((!v.rows.is_empty()).then(|| table(&v.rows, v.was.is_some(), t)))
            .children(v.pic.and_then(|p| self.fl_plot(p)))
            .children(v.notes.into_iter().map(muted))
            // 放在鈕上面：鈕貼在視窗底時也看得到
            .children(opening)
            .child((div().flex().flex_wrap().items_center().gap(px(8.))).children(shapes))
            .into_any_element()
    }

    fn fl_plot(&self, pic: Pic) -> Option<AnyElement> {
        let j = &self.chip.jr;
        let all = j.study.flow.result(j.study.all.layout.as_ref()?);
        plot(all, pic, &j.flow.area)
    }
}

/// 一站的圖：最慢的路、時脈樹、擁擠圖
pub(super) fn plot(all: &Stages, pic: Pic, area: &Rc<Cell<Bounds<Pixels>>>) -> Option<AnyElement> {
    {
        let plot = Plot::new(all, pic)?;
        let h = plot.height(f64::from(unpx(area.get().size.width))) as f32;
        let paint = surface(area.clone(), move |b, window, cx| {
            let font = window.text_style().font();
            let w = f64::from(unpx(b.size.width));
            let m = qt_chart_gpui::GpuiMeasurer::new(window, cx, zoom);
            let c = &chip_theme::WAVE;
            let prims = match &plot {
                Plot::Path(p) => p.prims(w, c, &m),
                Plot::Clock(p) => p.prims(w, c, &m),
                Plot::Jam(p) => p.prims(w, c),
            };
            for p in prims {
                qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, b.origin, window, cx);
            }
        });
        Some(
            (div().rounded(px(6.)).bg(rgb(chip_theme::COLORS.bg)))
                .child(div().h(px(h)).w_full().flex().child(paint))
                .into_any_element(),
        )
    }
}

/// 這一站的數字：這次、上一次、差多少
pub(super) fn table(rows: &[Row], two: bool, t: &Tokens) -> AnyElement {
    let cell = |s: String, c: u32| {
        (div().flex_none().w(px(96.)))
            .text_right()
            .text_color(rgb(c))
            .child(s)
    };
    let head = two.then(|| {
        (div().flex().gap(px(8.)).pb(px(4.)))
            .text_size(tx(12.))
            .child(div().flex_1())
            .child(cell("這次".into(), t.muted))
            .child(cell("之前".into(), t.muted))
            .child(cell("差".into(), t.muted).w(px(64.)))
    });
    (div().flex().flex_col().text_size(tx(13.)))
        .children(head)
        .children(rows.iter().map(|r| {
            (div().flex().gap(px(8.)).py(px(5.)))
                .border_t_1()
                .border_color(rgb(t.line))
                .child((div().flex_1().min_w_0()).child(r.name))
                .child(cell(r.now.clone(), t.fg).font_weight(FontWeight::MEDIUM))
                .when(two, |d| {
                    d.child(cell(r.was.clone().unwrap_or_default(), t.muted))
                        .child(cell(r.diff.clone().unwrap_or_default(), t.fg).w(px(64.)))
                })
        }))
        .into_any_element()
}
