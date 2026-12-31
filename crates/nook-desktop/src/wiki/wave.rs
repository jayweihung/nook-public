//! 英語聽力頁：播一句剪好的小檔時，頁面下面多一條這一句的聲波圖（同網頁 wikiWave，那邊畫在播放器上面）。
//! 看得到哪裡重、哪裡連在一起、哪裡停；點或拖到哪裡就從哪裡聽。直條怎麼算在 nook_core::audio。

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::{
    canvas, div, fill, point, prelude::*, rgb, size, AnyElement, Bounds, Context, DispatchPhase,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Task,
};
use nook_core::audio;

use crate::theme::{px, tx, unpx, Tokens};
use crate::Root;

const HEIGHT: f32 = 56.;

/// 正在聽的這一句
pub(super) struct Wave {
    rate: u32,
    /// 單聲道 s16le
    pcm: Vec<u8>,
    bars: Rc<Vec<f32>>,
    /// 這次從哪裡開始播（0–1）
    from: f32,
    /// 拖到哪了，放開才跳過去
    drag: Option<f32>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    _tick: Task<()>,
}

impl Wave {
    fn secs(&self) -> f32 {
        (self.pcm.len() / 2) as f32 / self.rate.max(1) as f32
    }
}

impl Root {
    /// 開始播的這段要不要畫：逐句小檔才畫，而且人在 Wiki 頁上
    pub(super) fn wiki_wave_set(
        &mut self,
        link: &str,
        rate: u32,
        pcm: &[u8],
        cx: &mut Context<Self>,
    ) {
        if self.section != crate::Section::Wiki || !audio::is_line(link) || pcm.is_empty() {
            self.wiki.wave = None;
            return;
        }
        let _tick = cx.spawn(async move |this, cx| {
            let mut was = true;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                let on = this.update(cx, |r, cx| {
                    let on = r.wiki_wave_on();
                    // 停下來的那一下也要畫：按鈕換回播放
                    if on || was {
                        cx.notify();
                    }
                    on
                });
                match on {
                    Ok(on) => was = on,
                    Err(_) => break,
                }
            }
        });
        self.wiki.wave = Some(Wave {
            rate,
            pcm: pcm.to_vec(),
            bars: Rc::new(audio::bars(pcm, audio::BARS)),
            from: 0.,
            drag: None,
            bounds: Rc::default(),
            _tick,
        });
    }

    /// 正在出聲（暫停、播完都不算）
    fn wiki_wave_on(&self) -> bool {
        (self.wiki.speaker.as_ref()).is_some_and(|s| s.speaking() && !s.paused())
    }

    /// 念到這一句的哪裡（0–1）
    fn wiki_wave_at(&self, w: &Wave) -> f32 {
        let said = self.wiki.speaker.as_ref().map_or(0., |s| s.played());
        (w.from + said / w.secs().max(0.001)).min(1.)
    }

    /// 從 `at`（0–1）開始聽
    fn wiki_wave_seek(&mut self, at: f32) {
        // 剛點了別句、還在拿的不等了：最後按的算
        self.wiki.play_seq += 1;
        let (Some(w), Some(s)) = (&mut self.wiki.wave, &self.wiki.speaker) else {
            return;
        };
        w.from = at;
        s.stop();
        s.play(w.rate, w.pcm[audio::byte_at(w.pcm.len(), at)..].to_vec());
    }

    fn wiki_wave_toggle(&mut self) {
        let (Some(w), Some(s)) = (&self.wiki.wave, &self.wiki.speaker) else {
            return;
        };
        if s.speaking() {
            s.pause(!s.paused());
        } else {
            let at = self.wiki_wave_at(w);
            // 播完了就從頭再聽一次
            self.wiki_wave_seek(if at >= 0.999 { 0. } else { at });
        }
    }

    pub(super) fn wiki_wave_view(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let w = self.wiki.wave.as_ref()?;
        let at = w.drag.unwrap_or_else(|| self.wiki_wave_at(w));
        let on = self.wiki_wave_on();
        let (bars, bounds) = (w.bars.clone(), w.bounds.clone());
        let (said, rest) = (rgb(t.accent), rgb(t.muted).opacity(0.45));
        let dragging = w.drag.is_some();
        let hit = {
            let bounds = w.bounds.clone();
            move |x: Pixels| {
                let b = bounds.get();
                (unpx(x - b.origin.x) / unpx(b.size.width).max(1.)).clamp(0., 1.)
            }
        };
        let entity = cx.entity().downgrade();
        let wave = div()
            .id("wiki-wave")
            .flex_1()
            .min_w_0()
            .h(px(HEIGHT))
            .cursor_pointer()
            .on_mouse_down(gpui_kit::MouseButton::Left, crate::ui::own_drag)
            .on_mouse_down(MouseButton::Left, {
                let hit = hit.clone();
                cx.listener(move |r, ev: &MouseDownEvent, _, cx| {
                    if let Some(w) = &mut r.wiki.wave {
                        w.drag = Some(hit(ev.position.x));
                        cx.notify();
                    }
                })
            })
            .child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, _| {
                        bounds.set(b);
                        let (bw, bh) = (unpx(b.size.width), unpx(b.size.height));
                        let step = bw / bars.len().max(1) as f32;
                        for (i, v) in bars.iter().enumerate() {
                            let h = (v * bh).max(2.);
                            let c = if (i as f32 + 0.5) / bars.len() as f32 <= at {
                                said
                            } else {
                                rest
                            };
                            window.paint_quad(
                                fill(
                                    Bounds::new(
                                        point(
                                            b.origin.x + px(i as f32 * step),
                                            b.origin.y + px((bh - h) / 2.),
                                        ),
                                        size(px((step * 0.66).max(1.)), px(h)),
                                    ),
                                    c,
                                )
                                .corner_radii(px(1.)),
                            );
                        }
                        if !dragging {
                            return;
                        }
                        // 拖出這條外面也要跟著：整個視窗聽移動和放開
                        let (e, at) = (entity.clone(), hit.clone());
                        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                            if phase != DispatchPhase::Bubble
                                || ev.pressed_button != Some(MouseButton::Left)
                            {
                                return;
                            }
                            let _ = e.update(cx, |r, cx| {
                                if let Some(w) = &mut r.wiki.wave {
                                    w.drag = Some(at(ev.position.x));
                                    cx.notify();
                                }
                            });
                        });
                        let e = entity.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                            if phase != DispatchPhase::Bubble {
                                return;
                            }
                            let _ = e.update(cx, |r, cx| {
                                if let Some(at) = r.wiki.wave.as_mut().and_then(|w| w.drag.take()) {
                                    r.wiki_wave_seek(at);
                                    cx.notify();
                                }
                            });
                        });
                    },
                )
                .size_full(),
            );
        let (icon, tip) = if on {
            (IconName::Pause, "暫停")
        } else {
            (IconName::Play, "播放這一句")
        };
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .items_center()
                .px(px(8.))
                .py(px(8.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(12.))
                        .bg(rgb(t.panel))
                        .child(
                            Button::new("wiki-wave-play")
                                .ghost()
                                .icon(icon)
                                .tooltip(tip)
                                .accessibility_label(tip)
                                .on_click(cx.listener(|r, _, _, cx| {
                                    r.wiki_wave_toggle();
                                    cx.notify();
                                })),
                        )
                        .child(wave)
                        .child(
                            div()
                                .flex_none()
                                .text_size(tx(12.))
                                .text_color(rgb(t.muted))
                                .child(format!("{:.1} / {:.1} 秒", at * w.secs(), w.secs())),
                        )
                        .child(
                            Button::new("wiki-wave-close")
                                .ghost()
                                .small()
                                .icon(IconName::Close)
                                .tooltip("收起來")
                                .accessibility_label("收起聲波圖")
                                .on_click(cx.listener(|r, _, _, cx| {
                                    r.wiki_hush();
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}
