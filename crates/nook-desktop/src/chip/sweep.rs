//! 「改數值」分頁（#1147）：負載、電阻、電晶體大小一格一格撥，曲線、量測表馬上換，上一格留成淡線比較。
//! 每一格的曲線都是後端先用 ngspice 算好的；撥到哪、差多少在 `nook_core::sweep`（手機同一份），這裡只接畫面。

use gpui_kit::component::tooltip::Tooltip;
use nook_core::sweep::Sweep;
use nook_draw::scope as ds;

use super::*;

/// 圖至少這麼高（窄視窗上下排的時候）
const PLOT_H: f32 = 240.;

#[derive(Default)]
pub(super) struct Panel {
    /// 哪個範例的、撥到哪；切去別的分頁再回來還在
    now: Option<(String, Sweep)>,
    pub(super) on: bool,
    /// 放大到哪一項量測（ROWS 的 key），None 看整段
    pick: Option<&'static str>,
}

impl Panel {
    pub(super) fn ex(&self) -> Option<&str> {
        self.now.as_ref().map(|n| n.0.as_str())
    }
}

impl Root {
    /// 這個檔的範例有先算好的曲線可以撥：範例的 id
    pub(super) fn sweep_has(&self, path: &Path) -> Option<String> {
        let x = self.ex_of(path)?;
        x.sweepable().map(|_| x.id.clone())
    }

    /// 畫面上是可以撥的曲線：「改數值」開著，或動手題看的是曲線（沒蓋著）；開的檔也是那個範例的
    pub(super) fn sweeping(&self) -> Option<&Sweep> {
        let p = &self.chip.sweep;
        let study = &self.chip.jr.study;
        let lab = || {
            let d = self.drilling()?;
            (d.lab()?.curve() && !d.covered(study)).then_some(())
        };
        let (id, s) = p.now.as_ref()?;
        p.on.then_some(()).or_else(lab)?;
        (self.ex_of(self.chip.cur.as_ref()?.path())?.id == *id).then_some(s)
    }

    pub(super) fn sweep_open(&mut self, id: &str, cx: &mut Context<Self>) {
        self.chip.sweep.on = self.sweep_get(id).is_some();
        cx.notify();
    }

    /// 這個範例的曲線：沒拿過就從一開始那組來
    fn sweep_get(&mut self, id: &str) -> Option<&mut Sweep> {
        if self.chip.sweep.ex() != Some(id) {
            let s = (self.chip.ex.get(id)).and_then(|x| Sweep::new(x.sweepable()?.clone()))?;
            self.chip.sweep.pick = s.first();
            self.chip.sweep.now = Some((id.to_owned(), s));
        }
        self.chip.sweep.now.as_mut().map(|n| &mut n.1)
    }

    /// 動手題的曲線：答完了擺到那一組；還沒答又是剛換過來的（`fresh`）擺在題目說的原本那組，不留別題的答案
    pub(super) fn sweep_lab(&mut self, fresh: bool) {
        let j = &self.chip.jr;
        let Some(d) = j.drill.as_ref().filter(|_| j.drill_on) else {
            return;
        };
        let Some(turn) = d.turn(&j.study).filter(|c| fresh || c.to.is_some()) else {
            return;
        };
        let Some(s) = self.sweep_get(&turn.ex) else {
            return;
        };
        s.show(turn.from.as_deref(), turn.to.as_deref());
        self.chip.sweep.pick = s.pick(&turn.row);
    }

    fn sweep_do(&mut self, f: impl FnOnce(&mut Sweep), cx: &mut Context<Self>) {
        if let Some((_, s)) = &mut self.chip.sweep.now {
            f(s);
        }
        cx.notify();
    }

    /// 每個旋鈕一排格子：點哪格就換到哪格
    fn sweep_knobs(&self, s: &Sweep, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let knobs = s.spec().knobs.iter().enumerate();
        (div().flex().flex_col().gap(px(14.))).children(
            knobs
                .map(|(k, knob)| {
                    let cells: Vec<_> = (0..knob.values.len())
                        .map(|i| {
                            Button::new(SharedString::from(format!("sweep-{k}-{i}")))
                                .small()
                                .map(|b| if s.at(k) == i { b.primary() } else { b.ghost() })
                                .label(knob.text(i))
                                .on_click(cx.listener(move |r, _, _, cx| {
                                    r.sweep_do(|s| _ = s.set(k, i), cx);
                                }))
                        })
                        .collect();
                    (div().flex().flex_col().gap(px(4.)))
                        .child(
                            (div().text_size(tx(14.)))
                                .font_weight(FontWeight::MEDIUM)
                                .child(knob.name.clone()),
                        )
                        .children((!knob.why.is_empty()).then(|| {
                            (div().text_size(tx(12.)))
                                .text_color(rgb(t.muted))
                                .child(knob.why.clone())
                        }))
                        .child(div().flex().flex_wrap().gap(px(2.)).children(cells))
                })
                .collect::<Vec<_>>(),
        )
    }

    /// 量測表：現在、上一格；點一列放大到量的那段，再點一次看整段
    fn sweep_rows(&self, s: &Sweep, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let pick = self.chip.sweep.pick;
        (div().flex().flex_col().gap(px(2.))).children(
            (s.rows().into_iter())
                .map(|r| {
                    let (key, on) = (r.key, pick == Some(r.key));
                    (div().id(r.key))
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(on, |d| d.bg(rgb(t.sel)))
                        .when(!on, |d| d.hover(|d| d.bg(rgb(t.hover))))
                        .tooltip(move |w, cx| Tooltip::new(r.how).build(w, cx))
                        .child(
                            (div().flex_1().min_w_0().truncate().text_size(tx(13.))).child(r.name),
                        )
                        .children(r.before.map(|b| {
                            (div().flex_none().text_size(tx(12.)))
                                .text_color(rgb(t.muted))
                                .child(format!("{b} →"))
                        }))
                        .child(
                            (div().flex_none().text_size(tx(14.)))
                                .font_weight(FontWeight::MEDIUM)
                                .child(r.now),
                        )
                        .on_click(cx.listener(move |r, _, _, cx| {
                            let p = &mut r.chip.sweep.pick;
                            *p = (*p != Some(key)).then_some(key);
                            cx.notify();
                        }))
                })
                .collect::<Vec<_>>(),
        )
    }

    fn sweep_plot(&self, s: &Sweep) -> AnyElement {
        let pick = self.chip.sweep.pick;
        let (Some(l), Some(win)) = (s.now(), s.win(pick)) else {
            return div().into_any_element();
        };
        let view = ds::Scope {
            t: l.t.clone(),
            vdd: s.spec().vdd,
            traces: (l.signals.iter())
                .map(|x| ds::Trace {
                    name: x.name.clone(),
                    input: x.input,
                    v: x.v.clone(),
                    at: None,
                })
                .collect(),
            ghosts: (s.before().into_iter())
                .flat_map(|b| {
                    (b.signals.iter().filter(|x| !x.input)).map(|x| (b.t.clone(), x.v.clone()))
                })
                .collect(),
        };
        let look = ds::Look {
            win,
            band: pick.and_then(|k| l.mark(k)).map(|m| (m.t0, m.t1)),
            ..Default::default()
        };
        surface(self.chip.area.clone(), move |b, window, cx| {
            let m = qt_chart_gpui::GpuiMeasurer::new(window, cx, zoom);
            let font = window.text_style().font();
            let (w, h) = (
                f64::from(unpx(b.size.width)),
                f64::from(unpx(b.size.height)),
            );
            for p in view.prims(&look, w, h, &chip_theme::COLORS, &m) {
                qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, b.origin, window, cx);
            }
        })
        .into_any_element()
    }

    /// 旋鈕和量測在左、差多少一句和曲線在右；窄的曲線在上、旋鈕在下
    pub(super) fn sweep_view(
        &self,
        s: &Sweep,
        tight: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // 在做題：題目那欄自己有「請 Natasha 講」
        let lab = self.drilling().is_some();
        let side = (div().id("sweep-side"))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.sweep_knobs(s, t, cx))
            .child(self.sweep_rows(s, t, cx))
            .child(
                (div().text_size(tx(12.)).text_color(rgb(t.muted))).child(format!(
                    "{}。每一格都是 ngspice 先算好的，不是用公式估的。",
                    s.setup()
                )),
            );
        let keys = (div().flex().flex_wrap().gap(px(8.)))
            .children((!lab).then(|| {
                Button::new("sweep-ask")
                    .primary()
                    .small()
                    .icon(Lucide::MessageCircle)
                    .label("問 Natasha 為什麼")
                    .on_click(cx.listener(|r, _, _, cx| {
                        if let Some(ask) = r.sweeping().map(|s| s.ask(r.chip.sweep.pick)) {
                            r.natasha_ask_chip(ask, cx);
                        }
                    }))
            }))
            .child(
                Button::new("sweep-reset")
                    .ghost()
                    .small()
                    .label("回到一開始")
                    .disabled(!s.moved())
                    .on_click(cx.listener(|r, _, _, cx| r.sweep_do(Sweep::reset, cx))),
            )
            .children(self.chip.sweep.pick.is_some().then(|| {
                Button::new("sweep-all")
                    .ghost()
                    .small()
                    .label("看整段")
                    .tooltip("左邊點一項量測，會放大到量的那段")
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.chip.sweep.pick = None;
                        cx.notify();
                    }))
            }));
        let plot = (div().flex().flex_col().gap(px(10.)))
            .child(
                (div().text_size(tx(15.)).line_height(tx(23.)))
                    .min_h(tx(46.))
                    .child(s.say(self.chip.sweep.pick)),
            )
            .child(
                (div().flex().flex_col().w_full().overflow_hidden())
                    .map(|d| {
                        if tight {
                            d.h(px(PLOT_H))
                        } else {
                            d.flex_1().min_h_0().max_h(px(520.))
                        }
                    })
                    .bg(rgb(chip_theme::COLORS.bg))
                    .rounded(px(6.))
                    .child(self.sweep_plot(s)),
            )
            .child(keys);
        if tight {
            return (div().id("sweep").size_full().overflow_y_scroll())
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(plot.flex_none())
                .child(side.flex_none())
                .into_any_element();
        }
        (div().size_full().flex().gap(px(20.)))
            .child(side.flex_none().w(px(300.)).h_full().overflow_y_scroll())
            .child(plot.flex_1().min_w_0().h_full())
            .into_any_element()
    }
}
