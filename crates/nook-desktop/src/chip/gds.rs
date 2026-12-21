//! 晶片 7d：GDS 版圖。core 的 Layout 讀檔、照視窗算要畫的（背景執行緒），nook-draw 的 gds::Frame 畫。
//! 左欄是圖層清單，可以勾；顏色用 nook_draw::gds::layer_color，跟畫面一致。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{div, prelude::*, rgb, AnyElement, Context};
use nook_core::gds::{LayerInfo, Layout, LayoutView, Rect};
use nook_draw::chip_theme;
use nook_draw::gds as dg;

use super::{file_name, surface, Doc};
use crate::theme::{px, tx, unpx, zoom, Tokens};
use crate::Root;

pub(super) struct Gds {
    pub(super) path: PathBuf,
    lay: Arc<Layout>,
    infos: Vec<LayerInfo>,
    /// (layer, datatype)，跟 infos 同順序（Frame 要的）
    layers: Vec<(i16, i16)>,
    visible: Vec<bool>,
    /// 現在看的範圍；量到畫面大小之前是 None
    pub(super) win: Option<Rect>,
    view: Option<Arc<Shown>>,
    /// view 是照多寬、多高（CSS 像素）算的
    view_w: f32,
    view_h: f32,
    /// Shift＋拖拉量的尺規：量的時候的視窗、兩端（畫面座標）；視窗動了就不畫
    pub(super) ruler: Option<Ruler>,
}

/// 量尺規時的視窗、起點、終點
type Ruler = (Rect, (f64, f64), (f64, f64));

/// 背景算好的一次畫面：core 的 LayoutView，加上換成 nook-draw 型別的多邊形和點
struct Shown {
    v: LayoutView,
    polys: Vec<dg::Poly>,
    dots: Vec<dg::Dot>,
}

impl Gds {
    /// 勾著顯示的圖層名（跟左欄寫的一樣），給 Natasha
    pub(super) fn shown_layers(&self) -> Vec<String> {
        (self.infos.iter().zip(&self.visible))
            .filter(|(_, on)| **on)
            .map(|(l, _)| {
                dg::sky130_name(l.layer, l.datatype)
                    .map_or_else(|| format!("{}/{}", l.layer, l.datatype), |n| n.to_string())
            })
            .collect()
    }

    /// 給 Natasha 的內容：尺寸、標準元件、圖層、標的字
    pub(super) fn tell(&self) -> String {
        nook_core::chip_text::layout(&self.lay, dg::sky130_name)
    }

    /// 整張放進 w×h
    pub(super) fn fit(&mut self, w: f64, h: f64) {
        if let Some(b) = self.lay.bounds() {
            self.win = Some(Rect::fit(b, w.max(1.) as u32, h.max(1.) as u32));
        }
    }

    /// 上面一排寫的：頂層結構名、截斷、太擠
    pub(super) fn info(&self) -> Option<String> {
        let mut s = self.lay.tops.join("、");
        if self.lay.truncated {
            s.push_str("（太大，已截斷）");
        }
        if self.lay.bounds().is_none() {
            s.push_str("（版圖是空的）");
        }
        (!s.is_empty()).then_some(s)
    }
}

impl Root {
    pub(super) fn chip_open_gds(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.chip_loading(cx);
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let lay =
                        Layout::open(&path).map_err(|e| format!("{}：{e}", file_name(&path)))?;
                    let infos = lay.layers().to_vec();
                    Ok(Doc::Gds(Gds {
                        path,
                        layers: infos.iter().map(|l| (l.layer, l.datatype)).collect(),
                        visible: vec![true; infos.len()],
                        infos,
                        lay: Arc::new(lay),
                        win: None,
                        ruler: None,
                        view: None,
                        view_w: 0.,
                        view_h: 0.,
                    }))
                })
                .await;
            let _ = this.update(cx, |r, cx| r.chip_loaded(got, cx));
        })
        .detach();
    }

    /// 視窗、勾的圖層動過，或畫面大小變了，就在背景重算一次 LayoutView
    pub(super) fn chip_prepare_gds(&mut self, cx: &mut Context<Self>) {
        let size = self.chip.area.get().size;
        let (w, h) = (unpx(size.width), unpx(size.height));
        let c = &mut self.chip;
        let Some(Doc::Gds(g)) = c.cur.as_mut() else {
            return;
        };
        let resized = (g.view_w - w).abs() > 0.5 || (g.view_h - h).abs() > 0.5;
        if c.busy || w < 1. || h < 1. || !(c.dirty || resized) {
            return;
        }
        let (pw, ph) = (w as u32, h as u32);
        match g.win {
            None => g.fit(f64::from(w), f64::from(h)),
            // 還停在「整張」（沒縮放、沒拖過）時畫面變了（例如右邊說明卡出來）：重新放整張，不然窄了會切掉一半
            Some(r)
                if resized
                    && g.lay
                        .bounds()
                        .map(|b| Rect::fit(b, g.view_w as u32, g.view_h as u32))
                        == Some(r) =>
            {
                g.fit(f64::from(w), f64::from(h))
            }
            // 畫面大小變了：左上角和比例不動，看到的範圍跟著畫面長寬
            Some(r) if resized && g.view_w > 0. => {
                let k = r.width() / f64::from(g.view_w);
                g.win = Some(Rect {
                    x0: r.x0,
                    y1: r.y1,
                    x1: r.x0 + f64::from(w) * k,
                    y0: r.y1 - f64::from(h) * k,
                });
            }
            Some(_) => {}
        }
        let Some(win) = g.win else { return };
        c.busy = true;
        c.dirty = false;
        let (lay, visible) = (g.lay.clone(), g.visible.clone());
        let mine = lay.clone();
        cx.spawn(async move |this, cx| {
            let shown = cx
                .background_executor()
                .spawn(async move {
                    let v = lay.view(win, pw, ph, &visible);
                    let polys = (v.polygons.iter())
                        .map(|p| dg::Poly {
                            layer: p.layer,
                            start: p.start,
                            len: p.len,
                        })
                        .collect();
                    let dots = (v.dots.iter())
                        .map(|d| dg::Dot {
                            layer: d.layer,
                            at: d.at,
                        })
                        .collect();
                    Shown { v, polys, dots }
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.chip.busy = false;
                // 算的時候換了檔：丟掉
                if let Some(Doc::Gds(g)) = r.chip.cur.as_mut() {
                    if Arc::ptr_eq(&g.lay, &mine) {
                        g.view = Some(Arc::new(shown));
                        (g.view_w, g.view_h) = (w, h);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn chip_layer_toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(Doc::Gds(g)) = self.chip.cur.as_mut() {
            if let Some(v) = g.visible.get_mut(i) {
                *v = !*v;
                self.chip_changed(cx);
            }
        }
    }

    /// 版圖左邊的圖層清單：色塊、sky130 認得的名字＋layer/datatype、幾個多邊形
    pub(super) fn chip_layers(&self, g: &Gds, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .pb(px(2.))
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(format!("圖層（{}）", g.infos.len())),
            )
            .children(g.infos.iter().enumerate().map(|(i, l)| {
                let on = g.visible.get(i).copied().unwrap_or(true);
                div()
                    .id(("chip-layer", i))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(tx(13.))
                    .hover(|d| d.bg(rgb(t.hover)))
                    .child(super::tick(on, t))
                    .child(
                        div()
                            .flex_none()
                            .size(px(10.))
                            .rounded(px(2.))
                            .bg(rgb(dg::layer_color(l.layer, l.datatype))),
                    )
                    .child({
                        let num = format!("{}/{}", l.layer, l.datatype);
                        match dg::sky130_name(l.layer, l.datatype) {
                            Some(n) => div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .gap(px(6.))
                                .child(div().min_w_0().truncate().child(n))
                                .child(div().flex_none().text_color(rgb(t.muted)).child(num)),
                            None => div().flex_1().min_w_0().truncate().child(num),
                        }
                    })
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(t.muted))
                            .child(format!("{}", l.polygons + l.texts)),
                    )
                    .on_click(cx.listener(move |r, _, _, cx| r.chip_layer_toggle(i, cx)))
            }))
            .into_any_element()
    }

    /// 版圖：還沒算好就只佔位置（量到大小就會算）
    pub(super) fn chip_gds(&self, g: &Gds, cx: &mut Context<Self>) -> AnyElement {
        let colors = chip_theme::COLORS;
        let ruler = g.ruler.filter(|r| Some(r.0) == g.win).map(|r| (r.1, r.2));
        let (shown, layers, visible) = (g.view.clone(), g.layers.clone(), g.visible.clone());
        let (truncated, unit, db_in_user) = (g.lay.truncated, g.lay.unit(), g.lay.db_in_user);
        self.chip_surface(
            cx,
            surface(self.chip.area.clone(), move |b, window, cx| {
                let Some(s) = shown else { return };
                let texts: Vec<dg::Label> = (s.v.texts.iter())
                    .map(|x| dg::Label {
                        layer: x.layer,
                        at: x.at,
                        text: &x.text,
                    })
                    .collect();
                let f = dg::Frame {
                    x0: s.v.window.x0,
                    y0: s.v.window.y0,
                    db_per_px: s.v.db_per_px,
                    db_in_user,
                    unit,
                    layers: &layers,
                    visible: &visible,
                    points: &s.v.points,
                    polygons: &s.polys,
                    dots: &s.dots,
                    texts: &texts,
                    truncated,
                    crowded: s.v.crowded,
                };
                let m = qt_chart_gpui::GpuiMeasurer::new(window, cx, zoom);
                let font = window.text_style().font();
                let (w, h) = (
                    f64::from(unpx(b.size.width)),
                    f64::from(unpx(b.size.height)),
                );
                // shortcut: 每一幀都重出 Prim（最多 20 萬個多邊形併成每層一條路徑）；拖起來卡再改成算好存著
                // 座標格線（KLayout 的 grid）在圖層上面淡淡一層，尺規在最上面；
                // 不畫圖例：左邊的圖層清單就是（同 KLayout 的圖層面板），畫在圖上只會蓋住版圖
                let ruler = ruler.map(|(a, b)| f.ruler(a, b, &colors, &m));
                for p in f
                    .prims(w, h, &colors, &m)
                    .into_iter()
                    .chain(f.grid(w, h, &colors))
                    .chain(ruler.into_iter().flatten())
                {
                    qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, b.origin, window, cx);
                }
            }),
        )
    }
}
