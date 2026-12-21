//! Wiki 內文裡的 K 線圖（nook-draw 的 wiki_chart）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{
    canvas, div, fill, point, prelude::*, rgb, size, AnyElement, Bounds, ContentMask,
    DispatchPhase, HitboxBehavior, MouseMoveEvent,
};
use nook_draw::wiki_chart::{layers, EstMeasurer, Palette, WikiChart};

use crate::theme::{px, tx, unpx, zoom, Tokens};

/// Wiki 內文裡的 K 線圖（滑過有十字線）：同一頁每張建一次，換頁、登出清掉
#[derive(Default, Clone)]
pub struct Charts(Rc<RefCell<HashMap<ChartKey, OneChart>>>);

/// 第幾段、段裡第幾塊、主題底色（換主題重建，顏色是建的時候給的）
type ChartKey = (usize, usize, u32);

/// None＝payload 畫不出來（不再重試）
type OneChart = Rc<RefCell<Option<WikiChart>>>;

impl Charts {
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// 一張圖：標題＋圖（照網頁的高）；畫不出來是一行說明
    pub fn view(&self, key: (usize, usize), kind: &str, payload: &str, t: &Tokens) -> AnyElement {
        let hex = |c: u32| format!("#{c:06x}");
        let (r, g, b) = (t.muted >> 16, (t.muted >> 8) & 0xff, t.muted & 0xff);
        let p = Palette {
            text: hex(t.muted),
            faint: format!("rgba({r}, {g}, {b}, 0.55)"),
            grid: hex(t.line),
            ma20: hex(t.series2),
            ma60: hex(t.series3),
        };
        let chart = (self.0.borrow_mut())
            .entry((key.0, key.1, t.bg))
            // 寬度先給 600，畫的時候照真的寬改；shortcut: 量字用估的（EstMeasurer），軸寬可能差一兩 px，要準再在 paint 換 GpuiMeasurer
            .or_insert_with(|| {
                let m = || Box::new(EstMeasurer) as Box<dyn nook_draw::wiki_chart::TextMeasurer>;
                Rc::new(RefCell::new(WikiChart::new(kind, payload, &p, 600., &m)))
            })
            .clone();
        let Some((title, h)) = chart.borrow().as_ref().map(|c| (c.title.clone(), c.height)) else {
            return div()
                .text_size(tx(13.))
                .text_color(rgb(t.muted))
                .child("（圖：請在網頁看）")
                .into_any_element();
        };
        let sep = qt_chart_gpui::color(&p.grid);
        div()
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .children((!title.is_empty()).then(|| {
                div()
                    .text_size(tx(14.))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(title)
            }))
            .child(
                canvas(
                    |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
                    move |b, hit, window, cx| {
                        let (me, view) = (chart.clone(), window.current_view());
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                            if phase != DispatchPhase::Bubble {
                                return;
                            }
                            let at = hit.is_hovered(window).then(|| {
                                let d = e.position - b.origin;
                                (f64::from(unpx(d.x)), f64::from(unpx(d.y)))
                            });
                            if me.borrow_mut().as_mut().is_some_and(|c| c.hover(at)) {
                                cx.notify(view);
                            }
                        });
                        let mut c = chart.borrow_mut();
                        let Some(c) = c.as_mut() else { return };
                        c.resize(f64::from(unpx(b.size.width)));
                        let f = c.render();
                        let font = window.text_style().font();
                        let at = |x: f64, y: f64| b.origin + point(px(x as f32), px(y as f32));
                        for l in layers(&f) {
                            let (cx0, cy0, cw, ch) = l.clip;
                            let mask = ContentMask {
                                bounds: Bounds::new(
                                    at(cx0, cy0),
                                    size(px(cw as f32), px(ch as f32)),
                                ),
                            };
                            let o = at(l.origin.0, l.origin.1);
                            window.with_content_mask(Some(mask), |window| {
                                for p in l.prims {
                                    qt_chart_gpui::paint_prim(&font, 1., zoom(), p, o, window, cx);
                                }
                            });
                        }
                        for &y in &f.separators {
                            window.paint_quad(fill(
                                Bounds::new(at(0., y), size(b.size.width, px(1.))),
                                sep,
                            ));
                        }
                    },
                )
                .w_full()
                .h(px(h as f32)),
            )
            .into_any_element()
    }
}
