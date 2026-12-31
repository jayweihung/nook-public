//! 「改數值」分頁（#1147）：負載、電阻、電晶體大小一格一格撥，曲線、量測表馬上換，上一格留成淡線比較。
//! 每一格的曲線都是後端先用 ngspice 算好的；撥到哪、差多少在 `nook_core::sweep`（手機同一份），這裡只接畫面。

use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::tooltip::Tooltip;
use nook_core::sweep::Sweep;
use nook_draw::scope as ds;

use super::circuit;
use super::*;
use crate::split::{SWEEP_PLOT, SWEEP_SIDE};

#[derive(Default)]
pub(super) struct Panel {
    /// 哪個範例的、撥到哪；切去別的分頁再回來還在
    pub(super) now: Option<(String, Sweep)>,
    pub(super) on: bool,
    /// 放大到哪一項量測（ROWS 的 key），None 看整段
    pick: Option<&'static str>,
    /// 每個旋鈕一條拉桿（能拖到中間的範例才有）：哪個範例的、拉桿
    bars: Option<(String, Vec<Bar>)>,
    /// 會動的電路圖（電路課）
    pub(super) circuit: circuit::Circuit,
}

struct Bar {
    at: gpui_kit::Entity<SliderState>,
    /// 手按著在拖：這時不要把拉桿拉回去
    held: bool,
    _sub: gpui_kit::Subscription,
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

    /// 每次畫之前：拉桿跟旋鈕對齊（撥格子、回到一開始、換範例都會動到）
    pub(super) fn sweep_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.circuit_prepare(window, cx);
        let Some(s) = self.sweeping().filter(|s| s.smooth()) else {
            return;
        };
        let at: Vec<f32> = (0..s.spec().knobs.len())
            .map(|k| s.slide(k) as f32)
            .collect();
        let ex = self.chip.sweep.ex().unwrap_or_default().to_owned();
        if (self.chip.sweep.bars.as_ref()).is_none_or(|b| b.0 != ex) {
            let bars = (at.iter().enumerate())
                .map(|(k, v)| self.sweep_bar(k, *v, cx))
                .collect();
            self.chip.sweep.bars = Some((ex, bars));
        }
        for (b, v) in self.chip.sweep.bars.iter().flat_map(|b| &b.1).zip(at) {
            if !b.held && (b.at.read(cx).value().start() - v).abs() > 1e-4 {
                b.at.update(cx, |b, cx| b.set_value(v, window, cx));
            }
        }
    }

    fn sweep_bar(&self, k: usize, v: f32, cx: &mut Context<Self>) -> Bar {
        let at = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.002)
                .default_value(v)
        });
        let _sub = cx.subscribe(&at, move |r, _, ev: &SliderEvent, cx| {
            let (v, held) = match ev {
                SliderEvent::Change(v) => (v.start(), true),
                SliderEvent::Release(v) => (v.start(), false),
            };
            if let Some(b) = (r.chip.sweep.bars.as_mut()).and_then(|b| b.1.get_mut(k)) {
                b.held = held;
            }
            r.sweep_do(
                |s| {
                    s.drag(k, f64::from(v));
                    if !held {
                        s.drop_knob();
                    }
                },
                cx,
            );
        });
        Bar {
            at,
            held: false,
            _sub,
        }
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
                                .map(|b| if s.on(k, i) { b.primary() } else { b.ghost() })
                                .label(knob.text(i))
                                .on_click(cx.listener(move |r, _, _, cx| {
                                    r.sweep_do(|s| _ = s.set(k, i), cx);
                                }))
                        })
                        .collect();
                    let bar = (self.chip.sweep.bars.as_ref())
                        .filter(|b| s.smooth() && Some(b.0.as_str()) == self.chip.sweep.ex())
                        .and_then(|b| b.1.get(k));
                    (div().flex().flex_col().gap(px(4.)))
                        .child(
                            (div().flex().items_baseline().gap(px(8.)).text_size(tx(14.)))
                                .font_weight(FontWeight::MEDIUM)
                                .child(div().flex_1().min_w_0().child(knob.name.clone()))
                                .children(bar.is_some().then(|| s.text(k))),
                        )
                        .children((!knob.why.is_empty()).then(|| {
                            (div().text_size(tx(12.)))
                                .text_color(rgb(t.muted))
                                .child(knob.why.clone())
                        }))
                        .children(bar.map(|b| {
                            (div().px(px(8.)).py(px(4.)))
                                .child(Slider::new(&b.at).accessibility_label(knob.name.clone()))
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
                    let (key, on) = (r.key, pick == Some(r.key) && !s.is_guessing());
                    let line = (div().flex().items_baseline().gap(px(8.)))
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
                        );
                    // 手算的對照一直看得到；點那一列才列公式、代進去的數字、出處
                    let hand = r.hand.map(|h| {
                        (div().flex().flex_col().gap(px(2.)).text_size(tx(12.)))
                            .text_color(rgb(t.muted))
                            .child(h.say)
                            .when(on, |d| d.children(h.how).child(r.how))
                    });
                    (div().id(r.key))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(on, |d| d.bg(rgb(t.sel)))
                        .when(!on, |d| d.hover(|d| d.bg(rgb(t.hover))))
                        // 點開後那句寫在下面，浮出來會蓋住公式
                        .when(!(on && hand.is_some()), |d| {
                            d.tooltip(move |w, cx| Tooltip::new(r.how).build(w, cx))
                        })
                        .child(line)
                        .children(hand)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            let p = &mut r.chip.sweep.pick;
                            *p = (*p != Some(key)).then_some(key);
                            cx.notify();
                        }))
                })
                .collect::<Vec<_>>(),
        )
    }

    /// 要畫的曲線和看哪一段；這個組合沒有算是 None
    fn sweep_scope(&self, s: &Sweep) -> Option<(ds::Scope, ds::Look)> {
        ds::of_sweep(s, self.chip.sweep.pick)
    }

    /// 在圖上猜：按下去、拖著都是放點
    fn sweep_pen(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y, w, h) = local(&self.chip.area, at);
        let to = (self.sweeping().filter(|s| s.covered()))
            .and_then(|s| self.sweep_scope(s))
            .and_then(|(v, look)| v.point_at(look.win, w, h, x, y));
        if let Some((t, v)) = to {
            self.sweep_do(|s| _ = s.draw(t, v), cx);
        }
    }

    fn sweep_plot(&self, s: &Sweep) -> AnyElement {
        let Some((view, look)) = self.sweep_scope(s) else {
            return div().into_any_element();
        };
        let mut look = look;
        look.cursor = self.circuit_at(s).or(look.cursor);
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
                    "{}。{}。",
                    s.setup(),
                    s.from()
                )),
            );
        let (guess, covered) = (s.is_guessing(), s.covered());
        let keys = (div().flex().flex_wrap().items_center().gap(px(8.)))
            .children(covered.then(|| {
                Button::new("sweep-open")
                    .primary()
                    .small()
                    .icon(Lucide::Eye)
                    .label("看答案")
                    .disabled(!s.can_open())
                    .on_click(cx.listener(|r, _, _, cx| r.sweep_do(Sweep::open, cx)))
            }))
            .children((covered && !s.drawn().is_empty()).then(|| {
                Button::new("sweep-wipe")
                    .ghost()
                    .small()
                    .label("擦掉重畫")
                    .on_click(cx.listener(|r, _, _, cx| r.sweep_do(Sweep::wipe, cx)))
            }))
            .children((!lab && (guess || s.can_guess())).then(|| {
                Button::new("sweep-guess")
                    .small()
                    .map(|b| if guess { b.outline() } else { b.ghost() })
                    .label(if guess { "不猜了" } else { "先猜再看" })
                    .when(!guess, |b| {
                        b.tooltip("撥了旋鈕先不給看新的曲線，自己在圖上畫一條，再疊上真的")
                    })
                    .on_click(cx.listener(move |r, _, _, cx| {
                        r.sweep_do(|s| s.guessing(!guess), cx);
                    }))
            }))
            .children((!lab).then(|| {
                Button::new("sweep-ask")
                    .map(|b| if covered { b.ghost() } else { b.primary() })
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
            .children(
                (self.chip.sweep.pick.is_some() && s.zooms() && !guess).then(|| {
                    Button::new("sweep-all")
                        .ghost()
                        .small()
                        .label("看整段")
                        .tooltip("左邊點一項量測，會放大到量的那段")
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.chip.sweep.pick = None;
                            cx.notify();
                        }))
                }),
            );
        let plot_h = self.pane_auto(&SWEEP_PLOT, SWEEP_PLOT.def);
        let plot = (div().flex().flex_col().gap(px(10.)))
            .child(
                (div().text_size(tx(15.)).line_height(tx(23.)))
                    .min_h(tx(46.))
                    .child(s.say(self.chip.sweep.pick)),
            )
            .children(self.circuit_view(s, t, cx))
            .child(
                (div().flex().flex_col().w_full().overflow_hidden())
                    .map(|d| {
                        if tight {
                            d.h(px(plot_h))
                        } else {
                            d.flex_1().min_h_0().max_h(px(520.))
                        }
                    })
                    .bg(rgb(chip_theme::COLORS.bg))
                    .rounded(px(6.))
                    .when(covered, |d| {
                        d.cursor(gpui_kit::CursorStyle::Crosshair)
                            .on_mouse_down(gpui_kit::MouseButton::Left, crate::ui::own_drag)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|r, ev: &MouseDownEvent, _, cx| {
                                    r.sweep_pen(ev.position, cx);
                                }),
                            )
                            .on_mouse_move(cx.listener(|r, ev: &MouseMoveEvent, _, cx| {
                                if ev.pressed_button == Some(MouseButton::Left) {
                                    r.sweep_pen(ev.position, cx);
                                }
                            }))
                    })
                    .child(self.sweep_plot(s)),
            )
            // 線要貼著曲線，不多佔一格的間距
            .children(tight.then(|| {
                (div().flex_none().mt(px(-10.))).child(self.splitter_at(&SWEEP_PLOT, plot_h, t, cx))
            }))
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
        let side_w = self.pane_w(&SWEEP_SIDE);
        (div().size_full().flex())
            .child(crate::ui::apart(
                "pick-sweep-side",
                side.flex_none().w(px(side_w)).h_full().overflow_y_scroll(),
            ))
            .child(
                (div().flex_none().h_full().px(px(10.))).child(self.splitter(&SWEEP_SIDE, t, cx)),
            )
            .child(plot.flex_1().min_w_0().h_full())
            .into_any_element()
    }
}
