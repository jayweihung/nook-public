//! 「改數值」上面那張會動的電路圖（#1452）：範例附的 .sch 加後端給的 `run.anim`。電流怎麼分、點走到哪在
//! `nook_core::anim`、畫法在 `nook_draw::anim`；這裡只管下載圖、播放鍵、時間拉桿。
//! 只有畫面上看得到時才走：下一格的計時器是這張圖排版時才排的，切到別頁就沒人排。

use std::time::{Duration, Instant};

use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use nook_core::eda;
use nook_core::sweep::Sweep;
use nook_draw::anim as da;
use nook_draw::sch as ds;

use super::*;

/// 一秒約 30 格
const FRAME: Duration = Duration::from_millis(33);

#[derive(Default)]
pub(super) struct Circuit {
    /// 哪個範例的；圖還在下載、或下載不成時 `doc` 是 None
    ex: String,
    doc: Option<da::Circuit>,
    paused: bool,
    ticking: std::cell::Cell<bool>,
    last: Option<Instant>,
    /// 圖量到多大：固定同一格，`surface` 照它看要不要重畫
    area: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    bar: Option<(gpui_kit::Entity<SliderState>, gpui_kit::Subscription)>,
}

impl Root {
    /// 每次畫之前：第一次看到就去拿圖；旋鈕換了換資料
    pub(super) fn circuit_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(anim) = self.sweeping().and_then(Sweep::anim).cloned() else {
            return;
        };
        let ex = self.chip.sweep.ex().unwrap_or_default().to_owned();
        if self.chip.sweep.circuit.ex != ex {
            return self.circuit_fetch(ex, anim, cx);
        }
        let c = &mut self.chip.sweep.circuit;
        let Some(d) = &mut c.doc else { return };
        d.player.load(&anim);
        let (a, b) = d.player.range();
        let at = ((d.player.t - a) / (b - a)) as f32;
        if let Some((bar, _)) = c.bar.as_ref().filter(|_| !c.paused) {
            bar.update(cx, |bar, cx| bar.set_value(at, window, cx));
        }
    }

    /// 在播就排下一格（已經排了就不再排）
    fn circuit_tick(&self, cx: &mut Context<Self>) {
        let c = &self.chip.sweep.circuit;
        if c.paused || c.ticking.replace(true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FRAME).await;
            let _ = this.update(cx, |r, cx| {
                let c = &mut r.chip.sweep.circuit;
                c.ticking.set(false);
                let now = Instant::now();
                // 切走再回來：從停的地方接著走，不跳過去
                let dt = c
                    .last
                    .replace(now)
                    .map_or(FRAME, |l| (now - l).min(FRAME * 3));
                if let Some(d) = c.doc.as_mut().filter(|_| !c.paused) {
                    d.player.step(dt.as_secs_f64());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn circuit_fetch(&mut self, id: String, anim: nook_core::anim::Anim, cx: &mut Context<Self>) {
        let c = &mut self.chip.sweep.circuit;
        *c = Circuit {
            ex: id.clone(),
            ..Circuit::default()
        };
        let found = self.chip.ex.full.get(&id).and_then(|x| x.circuit());
        let (Some(x), Some(api), Some(dir)) = (found, self.api.clone(), eda::dir()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let path = api.eda_example(&x, &dir).ok()?;
                    da::Circuit::open(&path, &anim)
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if r.chip.sweep.circuit.ex == id {
                    r.chip.sweep.circuit.doc = got;
                    r.circuit_bar(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn circuit_bar(&mut self, cx: &mut Context<Self>) {
        let at = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        // 手拖時間：停下來看那一刻
        let sub = cx.subscribe(&at, |r, _, ev: &SliderEvent, cx| {
            let (SliderEvent::Change(v) | SliderEvent::Release(v)) = ev;
            let c = &mut r.chip.sweep.circuit;
            if let Some(d) = &mut c.doc {
                c.paused = true;
                let (a, b) = d.player.range();
                d.player.seek(a + f64::from(v.start()) * (b - a));
                cx.notify();
            }
        });
        self.chip.sweep.circuit.bar = Some((at, sub));
    }

    /// 現在播到的時間，曲線上的直線畫在同一刻
    pub(super) fn circuit_at(&self, s: &Sweep) -> Option<f64> {
        s.anim()?;
        (self.chip.sweep.circuit.doc.as_ref()).map(|d| d.player.t)
    }

    pub(super) fn circuit_view(
        &self,
        s: &Sweep,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Div> {
        let c = &self.chip.sweep.circuit;
        let d = (c.doc.as_ref()).filter(|_| self.chip.sweep.ex() == Some(c.ex.as_str()))?;
        // 這個組合沒有算的只有圖，不用一直重畫
        if s.anim().is_some() {
            self.circuit_tick(cx);
        }
        let (shapes, bounds) = (d.shapes.clone(), d.player.bounds());
        // 蓋著在猜、這個組合沒算：只畫圖，不畫電
        let frame = s.anim().map(|_| d.player.frame());
        let ms = d.player.t / 1e6;
        let plot = surface(c.area.clone(), move |b, window, cx| {
            let font = window.text_style().font();
            let (w, h) = (
                f64::from(unpx(b.size.width)),
                f64::from(unpx(b.size.height)),
            );
            let cam = da::Circuit::fit(bounds, w, h);
            let colors = chip_theme::SCH;
            let mut prims = ds::prims(&shapes, &cam, w, h, &colors, None);
            if let Some(f) = &frame {
                prims.extend(nook_draw::anim::prims(f, &cam, &colors));
            }
            for p in &prims {
                qt_chart_gpui::paint_prim(&font, 1., zoom(), p, b.origin, window, cx);
            }
        });
        let keys = (div().flex().items_center().gap(px(10.)))
            .child(
                Button::new("circuit-play")
                    .ghost()
                    .small()
                    .icon(if c.paused {
                        Lucide::Play
                    } else {
                        Lucide::Pause
                    })
                    .label(if c.paused { "播放" } else { "暫停" })
                    .on_click(cx.listener(|r, _, _, cx| {
                        let c = &mut r.chip.sweep.circuit;
                        (c.paused, c.last) = (!c.paused, None);
                        cx.notify();
                    })),
            )
            .children(c.bar.as_ref().map(|(bar, _)| {
                (div().flex_1().min_w_0()).child(Slider::new(bar).accessibility_label("時間"))
            }))
            .child(
                (div().flex_none().text_size(tx(12.)))
                    .text_color(rgb(t.muted))
                    .child(format!("第 {ms:.1} 毫秒")),
            );
        let plot = (div().flex().flex_col().w_full().overflow_hidden())
            .h(px(300.))
            .bg(rgb(chip_theme::SCH.bg))
            .rounded(px(6.))
            .child(plot);
        Some(
            (div().flex().flex_col().flex_none().gap(px(6.)))
                .child(plot)
                .child(keys),
        )
    }
}
