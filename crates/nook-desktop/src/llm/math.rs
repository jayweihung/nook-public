//! 數學課的互動（#1210，手機同一份）：先猜一句，每一段一張圖、幾支旋鈕、幾行數字，最下面是式子。
//! 圖、算式、字都在 `nook_draw::math`，這裡只畫旋鈕、把滑鼠交過去、記住撥過的（`nook_core::llm::map::Toys`）。

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::Sizable;
use gpui_kit::{
    div, prelude::*, rgb, Bounds, Context, Div, Entity, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Subscription, Window,
};
use nook_core::llm::map::{Build, Lesson, Make, Toys};
use nook_draw::math::{Knob, Line, Math, Part, Tone};
use nook_draw::stats::Colors;
use nook_draw::wave::WaveColors;

use crate::chip::{local, surface};
use crate::theme::{px, tx, unpx, zoom, Tokens};
use crate::{ui, Root};

/// 圖和旁邊那欄（數字、旋鈕）各至少這麼寬：放得下就並排，拖圖時數字才看得到；放不下數字排到圖下面
const PIC_W: f32 = 380.;
const SIDE_W: f32 = 280.;

/// 開著的那課
pub(crate) struct Toy {
    key: String,
    kind: &'static str,
    params: serde_json::Value,
    math: Math,
    /// 每張圖在畫面上的位置
    areas: Vec<Rc<Cell<Bounds<Pixels>>>>,
    dials: Vec<Dial>,
    /// 重設後課號不變，用計時器本身辨認舊回呼。
    timer: Option<Rc<()>>,
    /// 按著的是第幾張圖、按在哪、抓到東西了沒（沒抓到、沒移動就放開是「點」）
    press: Option<(usize, Point<Pixels>, bool)>,
}

/// 一支滑桿的狀態；按著在拖的時候不要拉回去
struct Dial {
    key: String,
    at: Entity<SliderState>,
    held: bool,
    _sub: Subscription,
}

impl Toy {
    fn new(key: &str, kind: &'static str, params: &serde_json::Value) -> Option<Toy> {
        let math = Math::new(kind, params)?;
        Some(Toy {
            key: key.to_owned(),
            kind,
            params: params.clone(),
            areas: math.parts().iter().map(|_| Rc::default()).collect(),
            math,
            dials: vec![],
            timer: None,
            press: None,
        })
    }

    fn keep(&self, dir: &Path, keep: bool) {
        Toys::stored(dir).put(&self.key, keep.then(|| self.math.save()), Some(dir));
    }

    fn start_timer(&mut self) -> Option<Rc<()>> {
        if !self.math.playing() {
            self.timer = None;
            return None;
        }
        if self.timer.is_some() {
            return None;
        }
        let timer = Rc::new(());
        self.timer = Some(timer.clone());
        Some(timer)
    }

    fn tick(&mut self, timer: &Rc<()>, dir: Option<&Path>) -> bool {
        if !self
            .timer
            .as_ref()
            .is_some_and(|active| Rc::ptr_eq(active, timer))
        {
            return false;
        }
        // 等計時器的這段時間可能已經暫停或重設，不能把清掉的進度又寫回去。
        if self.math.playing() {
            self.math.set("tick", 0.);
            if let Some(dir) = dir {
                self.keep(dir, true);
            }
        }
        if !self.math.playing() {
            self.timer = None;
        }
        self.timer.is_some()
    }

    pub(crate) fn seen(&self) -> Vec<String> {
        self.math.seen()
    }
}

/// 課回來了：同一課照撥到一半的，換了課接回上次撥過的；不是數學課、還不會畫是 None
pub(crate) fn open(old: Option<Toy>, l: &Lesson) -> Option<Toy> {
    let Make::Math(kind) = l.build.kind else {
        return None;
    };
    let p = &l.build.params;
    if let Some(t) = old.filter(|t| t.key == l.key && t.kind == kind && t.params == *p) {
        return Some(t);
    }
    let mut t = Toy::new(&l.key, kind, p)?;
    if let Some(v) = nook_core::eda::dir().and_then(|d| Toys::stored(&d).get(&l.key).cloned()) {
        t.math.load(&v);
    }
    Some(t)
}

impl Root {
    fn toy_do(&mut self, f: impl FnOnce(&mut Math), cx: &mut Context<Self>) {
        if let Some(t) = &mut self.llm.map.toy {
            f(&mut t.math);
            cx.notify();
        }
        self.toy_tick(cx);
    }

    /// 圖說在播就每 0.4 秒走一步，播完或換了課就停
    fn toy_tick(&mut self, cx: &mut Context<Self>) {
        let Some(timer) = self.llm.map.toy.as_mut().and_then(Toy::start_timer) else {
            return;
        };
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(400))
                .await;
            let more = this.update(cx, |r, cx| {
                let Some(t) = r.llm.map.toy.as_mut() else {
                    return false;
                };
                let more = t.tick(&timer, nook_core::eda::dir().as_deref());
                cx.notify();
                more
            });
            if !more.unwrap_or(false) {
                break;
            }
        })
        .detach();
    }

    /// 撥到哪記在這台；None 是回到一開始，不記
    fn toy_keep(&self, keep: bool) {
        let (Some(t), Some(dir)) = (&self.llm.map.toy, nook_core::eda::dir()) else {
            return;
        };
        t.keep(&dir, keep);
    }

    /// 畫之前要 window 才能做的：滑桿跟旋鈕對齊
    pub(crate) fn toy_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.llm.map.toy else { return };
        let slides: Vec<_> = (t.math.parts().into_iter().flat_map(|p| p.knobs))
            .filter_map(|k| match k {
                Knob::Slide {
                    key,
                    lo,
                    hi,
                    step,
                    v,
                    ..
                } => Some((key, lo as f32, hi as f32, step as f32, v as f32)),
                _ => None,
            })
            .collect();
        for (key, lo, hi, step, v) in &slides {
            let has = |t: &Toy| t.dials.iter().any(|d| d.key == *key);
            if self.llm.map.toy.as_ref().is_some_and(has) {
                continue;
            }
            let at = cx.new(|_| {
                (SliderState::new().min(*lo).max(*hi))
                    .step(*step)
                    .default_value(*v)
            });
            let k = key.clone();
            let _sub = cx.subscribe(&at, move |r, _, ev: &SliderEvent, cx| {
                let (v, held) = match ev {
                    SliderEvent::Change(v) => (v.start(), true),
                    SliderEvent::Release(v) => (v.start(), false),
                };
                if let Some(t) = &mut r.llm.map.toy {
                    if let Some(d) = t.dials.iter_mut().find(|d| d.key == k) {
                        d.held = held;
                    }
                }
                r.toy_do(|m| m.set(&k, f64::from(v)), cx);
                if !held {
                    r.toy_keep(true);
                }
            });
            if let Some(t) = &mut self.llm.map.toy {
                t.dials.push(Dial {
                    key: key.clone(),
                    at,
                    held: false,
                    _sub,
                });
            }
        }
        let Some(t) = &self.llm.map.toy else { return };
        for d in t.dials.iter().filter(|d| !d.held) {
            let Some((_, lo, hi, step, v)) = slides.iter().find(|s| s.0 == d.key) else {
                continue;
            };
            d.at.update(cx, |s, cx| {
                if s.min_value() != *lo {
                    s.set_min(*lo, window, cx);
                }
                if s.max_value() != *hi {
                    s.set_max(*hi, window, cx);
                }
                // 滑桿記的是 f32：差不到半格就是同一格
                if (s.value().start() - v).abs() > step / 2. {
                    s.set_value(*v, window, cx);
                }
            });
        }
    }

    fn toy_down(&mut self, i: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(t) = &mut self.llm.map.toy {
            let (x, y, w, _) = local(&t.areas[i], at);
            t.press = Some((i, at, t.math.down(i, w, x, y)));
            cx.notify();
        }
    }

    fn toy_drag(&mut self, at: Point<Pixels>, held: bool, cx: &mut Context<Self>) {
        let Some(t) = &mut self.llm.map.toy else {
            return;
        };
        let Some((i, _, true)) = t.press else { return };
        if !held {
            return self.toy_up(at, cx);
        }
        let (x, y, w, _) = local(&t.areas[i], at);
        t.math.drag(i, w, x, y);
        cx.notify();
    }

    fn toy_up(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(t) = &mut self.llm.map.toy else {
            return;
        };
        let Some((i, from, grab)) = t.press.take() else {
            return;
        };
        let (x, y, w, _) = local(&t.areas[i], at);
        let still = unpx(at.x - from.x).hypot(unpx(at.y - from.y)) < 4.;
        t.math.up();
        if still {
            t.math.tap(i, w, x, y);
        }
        if still || grab {
            self.toy_keep(true);
        }
        cx.notify();
    }

    /// 互動圖的對照數字，跟規格表同一種樣子
    pub(crate) fn toy_table(&self) -> Option<nook_core::llm::map::Real> {
        let x = self.llm.map.toy.as_ref()?.math.table()?;
        Some(nook_core::llm::map::Real {
            title: x.title,
            cols: x.cols,
            rows: x.rows,
            ..Default::default()
        })
    }

    /// 「自己做」那塊：還不會畫這種時說明照寫，不留空框
    pub(crate) fn toy_view(&self, b: &Build, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let small = |s: &'static str| {
            (div().text_size(tx(13.)))
                .font_weight(FontWeight::MEDIUM)
                .child(s)
        };
        let toy = self.llm.map.toy.as_ref();
        let parts = toy.map_or(vec![], |x| x.math.parts());
        let steps = b.steps();
        let formula = b.formula();
        (div().flex().flex_col().gap(px(20.)))
            .children(b.guess().map(|g| {
                (div().flex().flex_col().gap(px(4.)))
                    .child(small("先猜"))
                    .child(super::map::para(g))
            }))
            .children((0..steps.len().max(parts.len())).map(|i| {
                (div().flex().flex_col().gap(px(8.)))
                    .children((steps.get(i)).map(|s| super::map::para(s).text_color(rgb(t.muted))))
                    .children((toy.zip(parts.get(i))).map(|(x, p)| self.toy_part(x, i, p, t, cx)))
            }))
            .children((!formula.is_empty()).then(|| {
                (div().flex().flex_col().gap(px(4.)))
                    .child(small("式子"))
                    .children(formula.into_iter().map(formula_line))
            }))
            .children(toy.map(|_| {
                div().flex().child(
                    Button::new("toy-reset")
                        .ghost()
                        .small()
                        .label("回到一開始")
                        .on_click(cx.listener(|r, _, _, cx| {
                            let p = &mut r.llm.map;
                            p.toy =
                                (p.toy.take()).and_then(|t| Toy::new(&t.key, t.kind, &t.params));
                            r.toy_keep(false);
                            cx.notify();
                        })),
                )
            }))
    }

    fn toy_part(&self, x: &Toy, i: usize, p: &Part, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let colors = colors(t);
        let math = x.math.clone();
        let w = f64::from(unpx(x.areas[i].get().size.width)).max(1.);
        let h = math.height(i, w) as f32;
        let paint = surface(x.areas[i].clone(), move |b, window, cx| {
            let m = qt_chart_gpui::GpuiMeasurer::new(window, cx, zoom);
            let font = window.text_style().font();
            for p in math.prims(i, f64::from(unpx(b.size.width)), &colors, &m) {
                qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, b.origin, window, cx);
            }
        });
        let picture = (div()
            .id(("toy-pic", i))
            // 寬的時候多的給圖，數字欄的名字和值不要離太遠
            .flex_grow(3.)
            .flex_basis(px(PIC_W))
            .min_w_0()
            .h(px(h))
            .flex()
            .child(paint))
        .cursor_pointer()
        .on_mouse_down(gpui_kit::MouseButton::Left, crate::ui::own_drag)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |r, ev: &MouseDownEvent, _, cx| r.toy_down(i, ev.position, cx)),
        )
        .on_mouse_move(cx.listener(|r, ev: &MouseMoveEvent, _, cx| {
            r.toy_drag(
                ev.position,
                ev.pressed_button == Some(MouseButton::Left),
                cx,
            );
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|r, ev: &MouseUpEvent, _, cx| r.toy_up(ev.position, cx)),
        );
        let side = (div().flex_grow(1.).flex_basis(px(SIDE_W)).min_w_0())
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                (div().flex().flex_col().gap(px(4.)))
                    .children(p.lines.iter().map(|l| toy_line(l, t))),
            )
            .children(
                // 連著的按鈕排同一列
                (p.knobs
                    .chunk_by(|a, b| matches!((a, b), (Knob::Press { .. }, Knob::Press { .. }))))
                .map(|ks| {
                    (div().flex().flex_wrap().gap(px(8.))).children(ks.iter().map(|k| {
                        self.toy_knob(x, k, t, cx)
                            .when(!matches!(k, Knob::Press { .. }), |d| d.w_full())
                    }))
                }),
            );
        (div().flex().flex_wrap().items_start().gap(px(20.)))
            .p(px(16.))
            .rounded(px(nook_draw::shape::CARD_R))
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.card))
            .child(picture)
            .child(side)
    }

    fn toy_knob(&self, x: &Toy, k: &Knob, t: &Tokens, cx: &mut Context<Self>) -> Div {
        match k {
            Knob::Slide {
                key, label, text, ..
            } => (div().flex().flex_col().gap(px(4.)))
                .child(
                    super::digits(div().flex().justify_between().text_size(tx(13.)))
                        .child(label.clone())
                        .child(div().font_weight(FontWeight::MEDIUM).child(text.clone())),
                )
                .children(x.dials.iter().find(|d| d.key == *key).map(|d| {
                    (div().px(px(8.))).child(Slider::new(&d.at).accessibility_label(label.clone()))
                })),
            Knob::Pick {
                key,
                label,
                options,
                at,
            } => (div().flex().flex_wrap().items_center().gap(px(8.)))
                .children(
                    (!label.is_empty()).then(|| div().text_size(tx(13.)).child(label.clone())),
                )
                .child(
                    // 選項多的（十個字、三個曲面）在卡片裡折行
                    (ui::well(t).flex_shrink_1().min_w_0().flex_wrap()).children(
                        options.iter().enumerate().map(|(n, o)| {
                            let key = key.clone();
                            let id = SharedString::from(format!("toy-{key}-{n}"));
                            ui::tab(id, o.clone(), n == *at, t).on_click(cx.listener(
                                move |r, _, _, cx| {
                                    r.toy_do(|m| m.set(&key, n as f64), cx);
                                    r.toy_keep(true);
                                },
                            ))
                        }),
                    ),
                ),
            Knob::Press { key, label } => {
                let k = key.clone();
                div().flex().child(
                    Button::new(SharedString::from(format!("toy-{key}")))
                        .secondary()
                        .small()
                        .label(label.clone())
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.toy_do(|m| m.set(&k, 0.), cx);
                            r.toy_keep(true);
                        })),
                )
            }
        }
    }
}

/// 小工具圖的顏色
pub(crate) fn colors(t: &Tokens) -> WaveColors {
    WaveColors {
        c: Colors {
            bg: t.card,
            fg: t.fg,
            muted: t.muted,
            line: t.line,
            accent: t.accent,
        },
        // 紅、藍：每個主題裡都跟強調色分得開
        x: t.series5,
        z: t.series2,
    }
}

fn formula_line(runs: Vec<(String, bool)>) -> Div {
    (div()
        .flex()
        .flex_wrap()
        .text_size(tx(14.))
        .line_height(tx(22.)))
    .children(runs.into_iter().map(|(s, sub)| {
        let d = div().min_w_0().child(crate::said::said(&s));
        if sub {
            d.text_size(tx(10.)).relative().top(px(4.))
        } else {
            d
        }
    }))
}

/// 名字在左、值在右
fn toy_line(l: &Line, t: &Tokens) -> Div {
    let color = match l.tone {
        Tone::Plain => t.fg,
        Tone::Good => t.ok,
        Tone::Bad => t.warn,
    };
    super::digits(
        div()
            .flex()
            .justify_between()
            .gap(px(12.))
            .text_size(tx(14.)),
    )
    .child((div().flex_none().text_color(rgb(t.muted))).child(l.label.clone()))
    .child(
        // 值可能是一整句（猜對了為什麼）：折行，不要被卡片切掉
        (div().min_w_0().font_weight(FontWeight::MEDIUM))
            .text_color(rgb(color))
            .child(l.value.clone()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_survives_lesson_changes_and_reopening() {
        let dir = std::env::temp_dir().join(format!("nook-play-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let open_crc = || Toy::new("a", "crc", &serde_json::json!({"flip":[3]})).unwrap();
        let mut t = open_crc();
        t.math.set("play", 0.);
        t.keep(&dir, true);
        let timer = t.start_timer().unwrap();
        for step in 1..=10 {
            assert_eq!(t.tick(&timer, Some(&dir)), step < 10);
            assert_eq!(Toys::stored(&dir).get("a").unwrap()["step"], step);
        }
        drop(t);

        let mut other = Toy::new("b", "loops", &serde_json::json!({})).unwrap();
        other.math.set("play", 0.);
        let other_timer = other.start_timer().unwrap();
        other.tick(&other_timer, Some(&dir));
        drop(other);

        let mut back = open_crc();
        back.math.load(Toys::stored(&dir).get("a").unwrap());
        assert_eq!(back.math.save()["step"], 10);
        assert!(!back.math.playing());
        back.keep(&dir, false);
        assert!(!back.tick(&timer, Some(&dir)));
        let stored = Toys::stored(&dir);
        assert!(stored.get("a").is_none());
        assert_eq!(stored.get("b").unwrap()["step"], 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stale_timer_cannot_advance_restarted_lesson() {
        let new = || Toy::new("same", "crc", &serde_json::json!({})).unwrap();
        let mut old = new();
        old.math.set("play", 0.);
        let stale = old.start_timer().unwrap();
        drop(old);

        let mut current = new();
        current.math.set("play", 0.);
        let active = current.start_timer().unwrap();
        assert!(current.start_timer().is_none());
        assert!(!current.tick(&stale, None));
        assert_eq!(current.math.save()["step"], 0);
        assert!(current.tick(&active, None));
        assert!(!current.tick(&stale, None));
        assert_eq!(current.math.save()["step"], 1);
    }
}
