//! 實驗桌（#1452）：自己放零件、接線、撥開關，看電流和電壓。
//! 桌上的事都在 `nook_core::lab`、畫在 `nook_draw::lab`；算是後端 ngspice（`/eda/bench`），這裡只收點擊、排版面。

use std::time::Duration;

use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::Div;
use nook_core::api::ApiError;
use nook_core::lab::{Course, Knob, Lab, Pick, Shelf, Tool};
use nook_core::llm::map::Fetch;
use nook_draw::lab as dl;
use nook_draw::parts::Look;
use nook_draw::wiki_chart::EstMeasurer;

use super::*;
use crate::late;
use crate::spin::{self, Spin};

const KEY: &str = "chip-lab";
/// 連續撥旋鈕時，停手這麼久才送去算
const REST_MS: u64 = 150;
/// 後端說太多次了：隔這麼久再送一次
const BUSY_MS: u64 = 1500;
/// 右邊讀數那欄多寬；桌子最少留這麼寬，不夠就放到下面（高度固定，選零件時桌子不會跳）
const INFO_W: f32 = 216.;
const INFO_H: f32 = 168.;
/// 桌上有示波器時那欄放寬、放高，擺得下大波形圖
const SCOPE_W: f32 = 320.;
const SCOPE_H: f32 = 240.;
const DESK_MIN_W: f32 = 400.;
/// 選著的零件的立體圖：右邊那欄放最上面，放在下面時擺左邊
const PART_W: f32 = 168.;
const PART_LOW: f32 = 128.;

#[derive(Default)]
pub(super) struct Panel {
    /// 開著這一頁（開著檔時先看檔，關了檔回來還在）
    pub(super) on: bool,
    lab: Option<Lab>,
    /// 課的桌子和他自己的換著放
    shelf: Shelf,
    /// 零件表
    table: Fetch,
    /// 送出去第幾次；晚回來的不要
    run: u64,
    sending: bool,
    /// 沒連上（接法算不成的原因在 [`Lab::fault`]）
    note: Option<String>,
    /// 右邊那欄的滑桿是哪個零件的
    bars: Option<(String, Vec<Bar>)>,
    /// 選著的零件的立體圖
    spin: Option<Spin>,
    area: Rc<Cell<Bounds<Pixels>>>,
}

struct Bar {
    key: String,
    at: gpui_kit::Entity<SliderState>,
    _sub: gpui_kit::Subscription,
}

/// 課的零件這版還不認得（同手機版 Lab.kt）
const BAD: &str = "這課的桌子這版 Nook 還擺不出來，更新 Nook 再試";

/// 要做到的幾件事，做到的打勾，還沒輪到的字淡一點（課頁和桌子上同一份）
pub(crate) fn tasks_view(all: impl Iterator<Item = (String, bool)>, t: &Tokens) -> Div {
    let mut open = 0;
    (div().flex().flex_col().gap(px(4.))).children(all.map(|(say, done)| {
        open += usize::from(!done);
        let ink = if open > 1 { t.muted } else { t.fg };
        (div()
            .flex()
            .gap(px(8.))
            .text_size(tx(14.))
            .text_color(rgb(ink)))
        .child(
            (div().flex_none().size(px(20.)).flex().items_center())
                .children(
                    done.then(|| Icon::new(Lucide::Check).size(px(16.)).text_color(rgb(t.ok))),
                )
                .children((!done).then(|| {
                    (div().size(px(14.)).rounded(px(3.)).border_1()).border_color(rgb(t.muted))
                })),
        )
        .child(div().flex_1().min_w_0().child(say))
    }))
}

/// 示波器的大波形圖
fn lab_scope(s: &nook_core::lab::Scope) -> Div {
    let s = s.clone();
    let paint = canvas(
        |_, _, _| {},
        move |b, _, window, cx| {
            let m = qt_chart_gpui::GpuiMeasurer::new(window, cx, zoom);
            let font = window.text_style().font();
            let (w, h) = (unpx(b.size.width), unpx(b.size.height));
            for p in dl::scope_chart(&s, w.into(), h.into(), &chip_theme::COLORS, &m) {
                qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, b.origin, window, cx);
            }
        },
    );
    (div().w_full().h(px(SCOPE_H)).flex_none().rounded(px(6.)))
        .overflow_hidden()
        .bg(rgb(chip_theme::COLORS.bg))
        .child(paint.size_full())
}

fn slot(r: &mut Root) -> &mut Option<Spin> {
    &mut r.chip.lab.spin
}

impl Root {
    pub(crate) fn lab_on(&self) -> bool {
        self.chip.lab.on && self.chip.cur.is_none() && !self.mychip_on()
    }

    /// 從課來的：問 Natasha 算那一課的
    pub(crate) fn lab_at(&self) -> Option<nook_core::natasha::ChipAt> {
        self.chip.lab.shelf.at()
    }

    /// 給 Natasha：桌上有什麼、量到多少
    pub(crate) fn lab_seen(&self) -> Vec<String> {
        let l = &self.chip.lab;
        let mut v: Vec<_> = l.shelf.seen().into_iter().collect();
        v.extend(l.lab.as_ref().map(Lab::seen).unwrap_or_default());
        let why = (l.lab.as_ref()).and_then(|b| b.fault.as_ref().map(|f| f.message.clone()));
        v.extend(
            why.or_else(|| l.note.clone())
                .map(|s| format!("算不成：{s}")),
        );
        v
    }

    /// 每次畫晶片頁之前：零件表還沒拿過就拿；後端還沒有就不出現入口
    pub(super) fn lab_tick(&mut self, cx: &mut Context<Self>) {
        if self.chip.lab.table == Fetch::Idle && self.api.is_some() {
            self.lab_load(cx);
        }
        self.lab_bars(cx);
        self.lab_spin(cx);
    }

    /// 選著的零件長什麼樣；阻值、開關、亮不亮變了跟著換
    fn lab_spin(&mut self, cx: &mut Context<Self>) {
        let look = (self.chip.lab.lab.as_ref().filter(|_| self.lab_on())).and_then(|b| {
            let p = b.picked()?;
            Some((p.id.clone(), Look::of(b, p)?))
        });
        match look {
            Some((id, look)) => {
                let now = look.key();
                self.spin_open(slot, id, now, move || Some(look.part()?.model), cx);
            }
            None => self.spin_close(slot, cx),
        }
    }

    fn lab_load(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let w = self.wait(KEY, cx);
        self.chip.lab.table = Fetch::Wait;
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.lab_table() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !(r.same_api(&api) && r.newest(KEY, w)) {
                    return;
                }
                let l = &mut r.chip.lab;
                l.table = match got {
                    Ok(t) => {
                        l.shelf.loaded(&mut l.lab, t);
                        Fetch::Done
                    }
                    Err(ApiError::Http(404)) => Fetch::Gone,
                    Err(e) => Fetch::Fail(e.to_string()),
                };
                if l.on {
                    r.lab_send(0, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn lab_open(&mut self, cx: &mut Context<Self>) {
        let l = &mut self.chip.lab;
        l.shelf.leave(&mut l.lab);
        l.on = true;
        self.chip.jr.open = false;
        self.lab_send(0, cx);
        cx.notify();
    }

    /// 課頁按「打開實驗桌」：這課擺好的那張蓋在最上面，他自己的桌子收著
    pub(crate) fn lab_lesson(&mut self, c: Course, cx: &mut Context<Self>) {
        let p = &mut self.chip;
        p.lab.shelf.open(&mut p.lab.lab, c);
        (p.lab.on, p.lab.bars, p.lab.note) = (true, None, None);
        (p.cur, p.drag, p.own, p.mine.on, p.jr.open) = (None, None, false, false, false);
        self.go(crate::Section::Chip, cx);
        self.lab_send(0, cx);
    }

    /// 返回：從課來的回那課，桌上換回他自己的
    fn lab_leave(&mut self, cx: &mut Context<Self>) {
        let l = &mut self.chip.lab;
        l.on = false;
        let from = l.shelf.course.as_ref().map(|c| c.key.clone());
        l.shelf.leave(&mut l.lab);
        (l.bars, l.note) = (None, None);
        if let Some(key) = from {
            self.go(crate::Section::Llm, cx);
            if self.map_open_key().as_ref() != Some(&key) {
                self.map_back(key, cx);
            }
        }
        cx.notify();
    }

    /// 課頁上的任務做到了哪幾件
    pub(crate) fn lab_done(&self, key: &str) -> Vec<bool> {
        let l = &self.chip.lab;
        l.shelf.done(l.lab.as_ref(), key)
    }

    /// 全圖上的入口：一行說明、一個鈕
    pub(super) fn lab_door(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        if matches!(self.chip.lab.table, Fetch::Idle | Fetch::Gone) {
            return None;
        }
        Some(
            (div().flex().flex_wrap().items_center().gap(px(12.)))
                .child(
                    Button::new("chip-lab")
                        .small()
                        .label("實驗桌")
                        .on_click(cx.listener(|r, _, _, cx| r.lab_open(cx))),
                )
                .child(
                    (div().text_size(tx(13.)))
                        .text_color(rgb(t.muted))
                        .child("自己放零件、接線，看電流和電壓"),
                ),
        )
    }

    /// 改了桌上的東西：停手一下就送去算，晚回來的舊答案不要
    fn lab_send(&mut self, wait_ms: u64, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let l = &mut self.chip.lab;
        l.run += 1;
        let run = l.run;
        l.sending = l.lab.is_some();
        cx.notify();
        cx.spawn(async move |this, cx| {
            (cx.background_executor())
                .timer(Duration::from_millis(wait_ms))
                .await;
            let ask = this.update(cx, |r, cx| {
                let l = &mut r.chip.lab;
                if l.run != run {
                    return None;
                }
                let ask = l.lab.as_mut().and_then(Lab::ask);
                if ask.is_none() {
                    (l.sending, l.note) = (false, None);
                    cx.notify();
                }
                ask
            });
            let Ok(Some((rev, ask))) = ask else { return };
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.lab_run(&ask) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let l = &mut r.chip.lab;
                if l.run != run || !r.api.as_ref().is_some_and(|x| Arc::ptr_eq(x, &api)) {
                    return;
                }
                let l = &mut r.chip.lab;
                match got {
                    Err(ApiError::Http(429)) => return r.lab_send(BUSY_MS, cx),
                    Err(e) => l.note = Some(e.to_string()),
                    Ok(x) => {
                        l.note = None;
                        if let Some(b) = &mut l.lab {
                            b.got(rev, x);
                        }
                    }
                }
                l.sending = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// 動桌子：接法、旋鈕變了才送
    fn lab_do(&mut self, f: impl FnOnce(&mut Lab), cx: &mut Context<Self>) {
        let Some(b) = &mut self.chip.lab.lab else {
            return;
        };
        let was = b.rev();
        f(b);
        if b.rev() != was {
            self.lab_send(REST_MS, cx);
        }
        cx.notify();
    }

    fn lab_tap(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y, w, _) = local(&self.chip.lab.area, at);
        self.lab_do(
            |b| {
                let cam = dl::Camera::fit(b.bounds(), w);
                b.tap(cam.x + x / cam.k, cam.y + y / cam.k, (8. / cam.k).max(0.6));
            },
            cx,
        );
    }

    /// Esc 放下手上的、⌫ 拿掉選著的；有處理回 true
    pub(super) fn lab_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(b) = self.chip.lab.lab.as_ref() else {
            return false;
        };
        match key {
            "escape" if b.tool != Tool::Idle || b.pick.is_some() => self.lab_do(Lab::cancel, cx),
            "delete" | "backspace" if b.pick.is_some() => self.lab_do(Lab::remove, cx),
            _ => return false,
        }
        true
    }

    pub(super) fn lab_undo(&mut self, cx: &mut Context<Self>) {
        self.lab_do(Lab::undo, cx);
        self.chip.lab.bars = None;
    }

    /// 選了別的零件就換一組滑桿；同一個零件的值被按鈕、復原改了就跟過去
    fn lab_bars(&mut self, cx: &mut Context<Self>) {
        let l = &self.chip.lab;
        let part = l.lab.as_ref().and_then(|b| {
            let p = b.picked()?;
            let set = b.kind(&p.kind)?.set.iter().filter(|k| k.key != "on");
            let at = |k: &Knob| p.set.get(&k.key).copied().unwrap_or(k.init);
            let set: Vec<_> = set
                .map(|k| (k.key.clone(), k.stops().len(), k.stop(at(k))))
                .collect();
            Some((p.id.clone(), set))
        });
        let Some((id, set)) = part else {
            self.chip.lab.bars = None;
            return;
        };
        if l.bars.as_ref().is_some_and(|b| b.0 == id) {
            return;
        }
        let bars = set.into_iter().map(|(key, n, at)| {
            let top = n.saturating_sub(1).max(1) as f32;
            let bar =
                cx.new(|_| (SliderState::new().min(0.).max(top).step(1.)).default_value(at as f32));
            let k = key.clone();
            let sub = cx.subscribe(&bar, move |r, _, ev: &SliderEvent, cx| {
                let (SliderEvent::Change(v) | SliderEvent::Release(v)) = ev;
                let stop = v.start().round() as usize;
                r.lab_do(|b| b.turn_to(&k, stop), cx);
            });
            Bar {
                key,
                at: bar,
                _sub: sub,
            }
        });
        let bars = bars.collect();
        self.chip.lab.bars = Some((id, bars));
    }

    /// 按鈕走一格；滑桿重建就跟上
    fn lab_step(&mut self, key: &str, to: usize, cx: &mut Context<Self>) {
        self.lab_do(|b| b.turn_to(key, to), cx);
        self.chip.lab.bars = None;
    }

    pub(super) fn lab_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let l = &self.chip.lab;
        let course = l.shelf.course.as_ref();
        let small = |s: String, c: u32| div().text_size(tx(13.)).text_color(rgb(c)).child(s);
        let bar = (div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.)))
        .child(
            Button::new("lab-back")
                .ghost()
                .small()
                .icon(Lucide::ArrowLeft)
                .label("返回")
                .on_click(cx.listener(|r, _, _, cx| r.lab_leave(cx))),
        )
        .child(
            (div().flex_1().min_w_0().text_size(tx(15.)))
                .font_weight(FontWeight::SEMIBOLD)
                .child(course.map_or("實驗桌".into(), |c| format!("實驗桌：{}", c.title))),
        );
        let page = |bar: Div| (div().size_full().flex().flex_col().gap(px(10.))).child(bar);
        let Some(b) = &l.lab else {
            let body = match &l.table {
                _ if l.shelf.bad => small(BAD.into(), t.warn).into_any_element(),
                Fetch::Gone => small("後端還沒有實驗桌".into(), t.warn).into_any_element(),
                Fetch::Fail(e) => (div().flex().flex_wrap().items_center().gap(px(12.)))
                    .child(small(format!("零件表讀不到：{e}"), t.warn))
                    .child(late::retry(KEY, cx, Self::lab_load))
                    .into_any_element(),
                _ => (self.late(KEY, t, cx, Self::lab_load))
                    .map(IntoElement::into_any_element)
                    .unwrap_or_else(|| small("載入中…".into(), t.muted).into_any_element()),
            };
            return page(bar).child(body).into_any_element();
        };
        let bar = bar
            .child(
                Button::new("lab-undo")
                    .ghost()
                    .small()
                    .label("復原")
                    .disabled(!b.can_undo())
                    .on_click(cx.listener(|r, _, _, cx| r.lab_undo(cx))),
            )
            .children(course.map(|_| {
                Button::new("lab-restart")
                    .ghost()
                    .small()
                    .label("回到這課的起點")
                    .on_click(cx.listener(|r, _, _, cx| {
                        let l = &mut r.chip.lab;
                        l.shelf.again(&mut l.lab);
                        l.bars = None;
                        r.lab_send(0, cx);
                    }))
            }))
            .child(
                Button::new("lab-clear")
                    .ghost()
                    .small()
                    .label("清空")
                    .disabled(b.parts.is_empty())
                    .on_click(cx.listener(|r, _, _, cx| r.lab_do(Lab::clear, cx))),
            );
        // 算不成、沒連上比「接著點哪裡」重要，但手上拿著東西時先說怎麼放
        let bad = (b.fault.as_ref().map(|f| f.message.clone())).or_else(|| l.note.clone());
        let say = match bad.filter(|_| b.tool == Tool::Idle && b.oops.is_none()) {
            Some(s) => (div().flex().flex_wrap().items_center().gap(px(12.)))
                .child(small(s, t.warn))
                .children(l.note.is_some().then(|| {
                    Button::new("lab-again")
                        .ghost()
                        .small()
                        .label("再試一次")
                        .on_click(cx.listener(|r, _, _, cx| r.lab_send(0, cx)))
                })),
            None => div().child(small(
                b.hint(),
                if b.oops.is_some() { t.warn } else { t.fg },
            )),
        };
        let line = (div().flex().flex_none().items_center().gap(px(12.)))
            .min_h(px(28.))
            .child(say.flex_1().min_w_0())
            .child(
                (div().flex_none().w(px(48.)))
                    .children(l.sending.then(|| small("算…".into(), t.muted))),
            );
        // 看桌上有沒有示波器，不看算好了沒：等答案時桌子不會變寬又變窄
        let scope = b.parts.iter().any(|p| p.kind == "scope");
        let info_w = if scope { SCOPE_W } else { INFO_W };
        let info_h = if scope { SCOPE_H + 8. } else { INFO_H };
        let wide = self.main_w >= info_w + 16. + DESK_MIN_W;
        let tray = b.tray().map(|k| {
            let kind = k.kind.clone();
            let held = matches!(&b.tool, Tool::Place(x, _) if *x == k.kind);
            Button::new(SharedString::from(format!("lab-take-{}", k.kind)))
                .ghost()
                .small()
                .label(k.title.clone())
                .selected(held)
                .tooltip(k.about.clone())
                .on_click(cx.listener(move |r, _, _, cx| r.lab_do(|b| b.take(&kind), cx)))
        });
        let tray = (div().flex().flex_none().flex_wrap().gap(px(2.))).children(tray);
        let desk = self.lab_desk(b, cx);
        let info = self.lab_info(b, t, wide, cx);
        let info = match b.screen().filter(|_| scope) {
            Some(s) if wide => (div().flex().flex_col().gap(px(12.)))
                .child(lab_scope(s))
                .child(info),
            Some(s) => (div().flex().gap(px(16.)))
                .child(lab_scope(s).flex_1().min_w_0())
                .child(info.flex_1().min_w_0()),
            None => info,
        };
        let info = (div().id("lab-info").flex_none().overflow_y_scroll()).child(info);
        let body = (div().flex_1().min_h_0().flex().gap(px(16.)))
            .when(!wide, |d| d.flex_col())
            .child(desk)
            .child(match wide {
                true => info.w(px(info_w)),
                false => info.h(px(info_h)),
            });
        let held = l.spin.as_ref().is_some_and(Spin::held);
        let tasks = b.tasks.iter().map(|x| (x.say.clone(), x.done));
        spin::follow(page(bar), held, slot, cx)
            .children((!b.tasks.is_empty()).then(|| tasks_view(tasks, t).flex_none()))
            .child(line)
            .child(tray)
            .child(body)
            .into_any_element()
    }

    /// 桌子：照寬放滿，比視窗高就捲
    fn lab_desk(&self, b: &Lab, cx: &mut Context<Self>) -> AnyElement {
        let area = self.chip.lab.area.clone();
        let w = f64::from(unpx(area.get().size.width)).max(1.);
        let box_ = b.bounds();
        let h = (box_[3] - box_[1]) * dl::Camera::fit(box_, w).k;
        let b = b.clone();
        let paint = surface(area, move |at, window, cx| {
            let font = window.text_style().font();
            let (w, h) = (
                f64::from(unpx(at.size.width)),
                f64::from(unpx(at.size.height)),
            );
            let cam = dl::Camera::fit(b.bounds(), w);
            for p in dl::prims(&b, &cam, w, h, &chip_theme::WAVE, &EstMeasurer) {
                qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, at.origin, window, cx);
            }
        });
        div()
            .id("lab-desk")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .rounded(px(6.))
            .bg(rgb(chip_theme::COLORS.bg))
            .cursor_pointer()
            .on_click(cx.listener(|r, e: &gpui_kit::ClickEvent, _, cx| r.lab_tap(e.position(), cx)))
            .child(div().h(px(h as f32)).w_full().flex().child(paint))
            .into_any_element()
    }

    /// 選著的零件：值、旋鈕、現在幾伏幾安；沒選就說電路現在怎麼了
    fn lab_info(&self, b: &Lab, t: &Tokens, wide: bool, cx: &mut Context<Self>) -> Div {
        let col = || div().flex().flex_col().gap(px(10.));
        let small = |s: String, c: u32| div().text_size(tx(13.)).text_color(rgb(c)).child(s);
        let del = |cx: &mut Context<Self>| {
            Button::new("lab-remove")
                .ghost()
                .small()
                .label("拿掉")
                .on_click(cx.listener(|r, _, _, cx| r.lab_do(Lab::remove, cx)))
        };
        let row = |k: &str, v: String| {
            (div()
                .flex()
                .justify_between()
                .gap(px(8.))
                .text_size(tx(13.)))
            .child(div().text_color(rgb(t.muted)).child(k.to_owned()))
            .child(v)
        };
        let head = |s: String| (div().font_weight(FontWeight::MEDIUM)).child(s);
        let Some(p) = b.picked() else {
            if let Some(Pick::Wire(i)) = b.pick {
                let volt = b.wires.get(i).and_then(|w| b.volt(&w.a));
                return col()
                    .child(head("這條線".into()))
                    .children(volt.map(|v| row("電壓", nook_core::lab::si(v, "V"))))
                    .child(del(cx));
            }
            let warns = b.reply.iter().flat_map(|r| &r.warnings).map(|w| {
                let who = b.part(&w.part).map_or(String::new(), |p| b.title(p) + "：");
                small(who + &w.say(), t.warn)
            });
            // 沒選東西：每個零件現在的電壓、電流排在一起看
            let all = b.parts.iter().filter_map(|p| {
                let f = b.facts(p);
                let (v, i) = (&f.first()?.1, &f.get(1)?.1);
                Some(row(&b.title(p), format!("{v} · {i}")))
            });
            let when = b.moment().map(|s| small(s.into(), t.muted));
            return col().children(warns).children(all).children(when);
        };
        let kind = b.kind(&p.kind);
        let knobs = kind.map_or(&[][..], |k| &k.set).iter().map(|k| {
            let v = p.set.get(&k.key).copied().unwrap_or(k.init);
            if k.key == "on" {
                let (on, key) = (v > 0.5, k.key.clone());
                return (div().flex())
                    .child(
                        Button::new("lab-switch")
                            .small()
                            .label(if on { "斷開" } else { "接通" })
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.lab_do(|b| b.turn_to(&key, usize::from(!on)), cx)
                            })),
                    )
                    .into_any_element();
            }
            let (at, last) = (k.stop(v), k.stops().len().saturating_sub(1));
            let step = |id: &str, icon, to: usize, off: bool, cx: &mut Context<Self>| {
                let key = k.key.clone();
                Button::new(SharedString::from(format!("lab-{id}-{key}")))
                    .ghost()
                    .small()
                    .icon(icon)
                    .disabled(off)
                    .on_click(cx.listener(move |r, _, _, cx| r.lab_step(&key, to, cx)))
            };
            let bar = (self.chip.lab.bars.as_ref())
                .and_then(|(_, b)| b.iter().find(|b| b.key == k.key))
                .map(|b| Slider::new(&b.at).accessibility_label(k.name().to_owned()));
            (div().flex().flex_col().gap(px(4.)))
                .child(row(k.name(), k.say(v)))
                .child(
                    (div().flex().items_center().gap(px(6.)))
                        .child(step(
                            "less",
                            Lucide::Minus,
                            at.saturating_sub(1),
                            at == 0,
                            cx,
                        ))
                        .child(div().flex_1().min_w_0().children(bar))
                        .child(step("more", Lucide::Plus, at + 1, at >= last, cx)),
                )
                .into_any_element()
        });
        let knobs: Vec<_> = knobs.collect();
        let board = matches!(p.place, nook_core::lab::Place::Board(_));
        let look = Look::of(b, p).map(|l| l.say().to_owned());
        let body = col()
            .child(head(b.title(p)))
            .children(look.map(|s| small(s, t.muted)))
            .children(knobs)
            .children(b.facts(p).into_iter().map(|(k, v)| row(k, v)))
            .children(b.warn(&p.id).map(|w| small(w.say(), t.warn)))
            .children(
                kind.filter(|k| !k.about.is_empty())
                    .map(|k| small(k.about.clone(), t.muted)),
            )
            .child(
                (div().flex().gap(px(4.)))
                    .children(board.then(|| {
                        Button::new("lab-swap")
                            .ghost()
                            .small()
                            .label("左右對調")
                            .on_click(cx.listener(|r, _, _, cx| r.lab_do(Lab::swap, cx)))
                    }))
                    .child(del(cx)),
            );
        // 畫不出來（沒有顯示卡）就不佔位子
        let Some(spin) = self.chip.lab.spin.as_ref().filter(|s| !s.lost) else {
            return body;
        };
        let size = if wide { PART_W } else { PART_LOW };
        let face = Spin::face(Some(spin), slot, "lab-part", size, cx);
        match wide {
            true => (div().flex().flex_col().gap(px(12.)))
                .child(face)
                .child(body),
            false => (div().flex().gap(px(16.)))
                .child(face)
                .child(body.flex_1().min_w_0()),
        }
    }
}
