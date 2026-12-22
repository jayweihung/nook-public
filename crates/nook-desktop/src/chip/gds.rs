//! 晶片 7d：GDS 版圖。core 的 Layout 讀檔、照視窗算要畫的（背景執行緒），nook-draw 的 gds::Frame 畫；
//! 圖層在背景先畫成一張圖，拖動、縮放時先移動、拉伸舊的那張，新的好了再換。
//! 左欄是圖層清單，可以勾；顏色用 nook_draw::gds::layer_color，跟畫面一致。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{
    div, point, prelude::*, rgb, size, AnyElement, Bounds, Context, Corners, Pixels, RenderImage,
    Window,
};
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
    /// 圖是照一個 CSS 像素幾個螢幕像素畫的（換到別的螢幕要重畫）
    view_k: f32,
    /// Shift＋拖拉量的尺規：量的時候的視窗、兩端（畫面座標）；視窗動了就不畫
    pub(super) ruler: Option<Ruler>,
}

/// 量尺規時的視窗、起點、終點
type Ruler = (Rect, (f64, f64), (f64, f64));

/// 背景算好的一次畫面：文字、哪一塊（core 的 LayoutView，多邊形和點畫完就清掉），和圖層畫成的圖
struct Shown {
    v: LayoutView,
    img: Option<Arc<RenderImage>>,
    /// 圖蓋住的寬、高（CSS 像素，照 v 的比例）
    w: f64,
    h: f64,
}

/// 一個像素幾個資料庫單位：跟 core 的 `LayoutView::db_per_px` 同一個算法
fn db_per_px(win: Rect, w: f64, h: f64) -> f64 {
    (win.width() / w.floor().max(1.)).max(win.height() / h.floor().max(1.))
}

/// 照 (x0, y0, 比例) `from` 畫的 `w`×`h` 圖，畫面現在是 `to`、高 `h_now`：該貼在哪（x、y、寬、高，CSS 像素）。
/// 兩邊都是左下角對資料庫座標、y 朝上
fn place(from: [f64; 3], (w, h): (f64, f64), to: [f64; 3], h_now: f64) -> [f64; 4] {
    let k = from[2] / to[2];
    let bottom = h_now - (from[1] - to[1]) / to[2];
    [(from[0] - to[0]) / to[2], bottom - h * k, w * k, h * k]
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

    /// 給 Natasha 的內容：尺寸、標準元件、圖層、標的字；放大了寫現在畫著的是哪一區、裡面標的字
    pub(super) fn tell(&self, max: usize) -> String {
        let shown = self.view.as_ref().map(|s| &s.v);
        nook_core::chip_text::layout(&self.lay, dg::sky130_name, shown, max)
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
                        view_k: 0.,
                    }))
                })
                .await;
            let _ = this.update(cx, |r, cx| r.chip_loaded(got, cx));
        })
        .detach();
    }

    /// 換了一張圖（或換檔、關檔）：舊的從顯示卡放掉
    pub(super) fn chip_swap_gds(&mut self, window: &mut Window) {
        let now = match self.chip.cur.as_ref() {
            Some(Doc::Gds(g)) => g.view.as_ref().and_then(|s| s.img.clone()),
            _ => None,
        };
        if self.chip.gds_img.as_ref().map(|i| i.id) == now.as_ref().map(|i| i.id) {
            return;
        }
        if let Some(old) = std::mem::replace(&mut self.chip.gds_img, now) {
            let _ = window.drop_image(old);
        }
    }

    /// 視窗、勾的圖層動過，或畫面大小變了，就在背景重算一次 LayoutView、重畫圖層
    pub(super) fn chip_prepare_gds(&mut self, window: &Window, cx: &mut Context<Self>) {
        let k = zoom() * window.scale_factor();
        let size = self.chip.area.get().size;
        let (w, h) = (unpx(size.width), unpx(size.height));
        let c = &mut self.chip;
        let Some(Doc::Gds(g)) = c.cur.as_mut() else {
            return;
        };
        let resized = (g.view_w - w).abs() > 0.5 || (g.view_h - h).abs() > 0.5;
        if c.busy || w < 1. || h < 1. || !(c.dirty || resized || g.view_k != k) {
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
        let (lay, layers, visible) = (g.lay.clone(), g.layers.clone(), g.visible.clone());
        let mine = lay.clone();
        cx.spawn(async move |this, cx| {
            let shown = cx
                .background_executor()
                .spawn(async move {
                    let mut v = lay.view(win, pw, ph, &visible);
                    let polys: Vec<_> = (v.polygons.iter())
                        .map(|p| dg::Poly {
                            layer: p.layer,
                            start: p.start,
                            len: p.len,
                        })
                        .collect();
                    let dots: Vec<_> = (v.dots.iter())
                        .map(|d| dg::Dot {
                            layer: d.layer,
                            at: d.at,
                        })
                        .collect();
                    let (w, h) = (f64::from(w), f64::from(h));
                    let img = dg::Frame {
                        x0: v.window.x0,
                        y0: v.window.y0,
                        db_per_px: v.db_per_px,
                        db_in_user: v.db_in_user,
                        unit: "",
                        layers: &layers,
                        visible: &visible,
                        points: &v.points,
                        polygons: &polys,
                        dots: &dots,
                        texts: &[],
                        truncated: false,
                        crowded: v.crowded,
                    }
                    .image(w, h, f64::from(k), chip_theme::COLORS.bg)
                    .and_then(|i| image::RgbaImage::from_raw(i.w, i.h, i.bgra))
                    .map(|b| Arc::new(RenderImage::new([image::Frame::new(b)])));
                    // 已經在圖裡了，不留著占記憶體
                    v.points = vec![];
                    v.polygons = vec![];
                    v.dots = vec![];
                    Shown { v, img, w, h }
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.chip.busy = false;
                // 算的時候換了檔：丟掉
                if let Some(Doc::Gds(g)) = r.chip.cur.as_mut() {
                    if Arc::ptr_eq(&g.lay, &mine) {
                        g.view = Some(Arc::new(shown));
                        (g.view_w, g.view_h, g.view_k) = (w, h, k);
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
        let win = g.win;
        self.chip_surface(
            cx,
            surface(self.chip.area.clone(), move |b, window, cx| {
                let (Some(s), Some(win)) = (shown, win) else {
                    return;
                };
                let (w, h) = (
                    f64::from(unpx(b.size.width)),
                    f64::from(unpx(b.size.height)),
                );
                let now = db_per_px(win, w, h);
                if let Some(img) = &s.img {
                    let from = [s.v.window.x0, s.v.window.y0, s.v.db_per_px];
                    let [x, y, iw, ih] = place(from, (s.w, s.h), [win.x0, win.y0, now], h);
                    let at: Bounds<Pixels> = Bounds::new(
                        b.origin + point(px(x as f32), px(y as f32)),
                        size(px(iw as f32), px(ih as f32)),
                    );
                    let _ = window.paint_image(b, at, Corners::default(), img.clone(), 0, false);
                }
                let texts: Vec<dg::Label> = (s.v.texts.iter())
                    .map(|x| dg::Label {
                        layer: x.layer,
                        at: x.at,
                        text: &x.text,
                    })
                    .collect();
                let f = dg::Frame {
                    x0: win.x0,
                    y0: win.y0,
                    db_per_px: now,
                    db_in_user,
                    unit,
                    layers: &layers,
                    visible: &visible,
                    points: &[],
                    polygons: &[],
                    dots: &[],
                    texts: &texts,
                    truncated,
                    crowded: s.v.crowded,
                };
                let m = qt_chart_gpui::GpuiMeasurer::new(window, cx, zoom);
                let font = window.text_style().font();
                // 座標格線（KLayout 的 grid）在圖層上面淡淡一層，尺規在最上面；
                // 不畫圖例：左邊的圖層清單就是（同 KLayout 的圖層面板），畫在圖上只會蓋住版圖
                let ruler = ruler.map(|(a, b)| f.ruler(a, b, &colors, &m));
                for p in f
                    .marks(w, h, &colors, &m)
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

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：y 沒從下面算、比例乘反 → 紅
    #[test]
    fn 舊圖跟著視窗移動縮放() {
        let old = [100., 200., 2.];
        assert_eq!(
            place(old, (400., 300.), old, 300.),
            [0., 0., 400., 300.],
            "沒動就剛好蓋滿"
        );
        // 視窗往右、往上移 20 db（10 像素）：圖往左、往下
        assert_eq!(
            place(old, (400., 300.), [120., 220., 2.], 300.),
            [-10., 10., 400., 300.]
        );
        // 左下角不動、放大一倍：圖變兩倍大，底邊還貼著畫面底
        assert_eq!(
            place(old, (400., 300.), [100., 200., 1.], 300.),
            [0., -300., 800., 600.]
        );
    }

    #[test]
    fn 比例跟_core_算的一樣() {
        let win = Rect {
            x0: 0.,
            y0: 0.,
            x1: 1000.,
            y1: 300.,
        };
        assert_eq!(db_per_px(win, 100.7, 50.2), 10.);
        assert_eq!(db_per_px(win, 100.7, 10.2), 30.);
    }
}
