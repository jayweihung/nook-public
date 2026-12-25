//! 晶片 7e：xschem 電路圖。core 的 SchView::open 讀 .sch（符號只從同資料夾和上一層找），nook-draw 的 sch::prims 畫。
//! 縮放平移用 core 的 Camera；滑鼠停在元件上框起來，上面一排寫名字和參數。
//! 點一條導線選它的網路（core 的 SchView::nets）：整個網路的導線加粗，下面一行寫網路名、幾條導線、接到哪些接腳；Esc 或點空白取消。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{AnyElement, Context, Pixels, Point};
use nook_core::sch::{self as cs, Camera, Instance, SchView};
use nook_draw::chip_theme;
use nook_draw::sch as ds;

use super::{file_name, local, surface, Doc};
use crate::theme::{unpx, zoom};
use crate::Root;

/// 只有模擬時才有值的字（xschem 圖層 15），開檔看的時候是空殼，不畫
const SIM_LAYER: u8 = 15;

pub(super) struct Sch {
    pub(super) path: PathBuf,
    /// 換好 nook-draw 型別的圖元；畫的時候借給 paint
    shapes: Arc<Vec<ds::Shape>>,
    /// 元件和範圍（shapes 已經搬到上面，這裡是空的）
    doc: SchView,
    /// 量到畫面大小之前是 None
    pub(super) cam: Option<Camera>,
    /// 上次照多大的畫面放的
    size: (f64, f64),
    /// 滑鼠停著的元件（insts 的索引）
    hover: Option<usize>,
    /// 點選的網路（doc.nets 的索引）；Esc 取消在 chip.rs 的 chip_key
    pub(super) net: Option<usize>,
}

impl Sch {
    pub(super) fn fit(&mut self, w: f64, h: f64) {
        self.size = (w, h);
        if let Some(b) = self.doc.bounds {
            self.cam = Some(Camera::fit(b, w, h));
        }
    }

    /// 下面一行寫的：選了網路先寫網路（點了就是要看它，導線常貼著元件，滑過不蓋掉）；
    /// 再來是停著的元件名字、符號、參數；都沒有寫有幾個元件
    pub(super) fn info(&self) -> Option<String> {
        if let Some(n) = self.net_info() {
            return Some(n);
        }
        let Some(i) = self.hovered() else {
            return Some(format!("{} 個元件", self.doc.instances.len()));
        };
        let mut s = format!("{}　{}", i.name, i.symbol);
        for (k, v) in &i.params {
            s.push_str(&format!("　{k}={v}"));
        }
        Some(s)
    }

    fn hovered(&self) -> Option<&Instance> {
        self.hover.and_then(|i| self.doc.instances.get(i))
    }

    /// 「網路 D · 3 條導線 · M1.d、M2.d、R1.P」；標籤元件（lab_pin、ipin…）自己的接腳不列
    /// 給 Natasha 的內容：元件、參數、接線、點著的網路
    pub(super) fn tell(&self, max: usize) -> String {
        nook_core::chip_text::schematic(&self.doc, self.net, max)
    }

    fn net_info(&self) -> Option<String> {
        const MAX: usize = 12;
        let n = self.doc.nets.get(self.net?)?;
        let pins: Vec<String> = (n.pins.iter())
            .filter_map(|&(i, k)| {
                let i = self.doc.instances.get(i)?;
                let p = i.pins.get(k)?;
                (i.label.is_none() || i.pins.len() != 1).then(|| format!("{}.{}", i.name, p.name))
            })
            .collect();
        let mut s = format!(
            "網路 {} · {} 條導線",
            n.name.as_deref().unwrap_or("（沒有名字）"),
            n.wires.len()
        );
        if !pins.is_empty() {
            s.push_str(" · ");
            s.push_str(&pins[..pins.len().min(MAX)].join("、"));
            if pins.len() > MAX {
                s.push_str(&format!(" 等 {} 個接腳", pins.len()));
            }
        }
        Some(s)
    }
}

/// core 的圖元換成 nook-draw 的（欄位一樣）；模擬才有的字丟掉
fn to_draw(s: cs::Shape) -> Option<ds::Shape> {
    let fill = |f: cs::Fill| match f {
        cs::Fill::None => ds::Fill::None,
        cs::Fill::Pattern => ds::Fill::Pattern,
        cs::Fill::Full => ds::Fill::Full,
    };
    Some(match s {
        cs::Shape::Wire {
            x1,
            y1,
            x2,
            y2,
            label,
        } => ds::Shape::Wire {
            x1,
            y1,
            x2,
            y2,
            label,
        },
        cs::Shape::Line { layer, .. }
        | cs::Shape::Rect { layer, .. }
        | cs::Shape::Arc { layer, .. }
        | cs::Shape::Poly { layer, .. }
        | cs::Shape::Text { layer, .. }
            if layer == SIM_LAYER =>
        {
            return None
        }
        cs::Shape::Line {
            layer,
            x1,
            y1,
            x2,
            y2,
        } => ds::Shape::Line {
            layer,
            x1,
            y1,
            x2,
            y2,
        },
        cs::Shape::Rect {
            layer,
            x1,
            y1,
            x2,
            y2,
            fill: f,
        } => ds::Shape::Rect {
            layer,
            x1,
            y1,
            x2,
            y2,
            fill: fill(f),
        },
        cs::Shape::Arc {
            layer,
            cx,
            cy,
            r,
            start,
            sweep,
            fill: f,
        } => ds::Shape::Arc {
            layer,
            cx,
            cy,
            r,
            start,
            sweep,
            fill: fill(f),
        },
        cs::Shape::Poly {
            layer,
            pts,
            fill: f,
        } => ds::Shape::Poly {
            layer,
            pts,
            fill: fill(f),
        },
        cs::Shape::Text {
            layer,
            x,
            y,
            rot,
            flip,
            xscale,
            yscale,
            hcenter,
            vcenter,
            text,
        } => ds::Shape::Text {
            layer,
            x,
            y,
            rot,
            flip,
            xscale,
            yscale,
            hcenter,
            vcenter,
            text,
        },
    })
}

impl Root {
    pub(super) fn chip_open_sch(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.chip_loading(cx);
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let mut doc =
                        SchView::open(&path).map_err(|e| format!("{}：{e}", file_name(&path)))?;
                    let shapes = std::mem::take(&mut doc.shapes);
                    Ok(Doc::Sch(Sch {
                        path,
                        shapes: Arc::new(shapes.into_iter().filter_map(to_draw).collect()),
                        doc,
                        cam: None,
                        size: (0., 0.),
                        hover: None,
                        net: None,
                    }))
                })
                .await;
            let _ = this.update(cx, |r, cx| r.chip_loaded(got, cx));
        })
        .detach();
    }

    /// 第一次量到畫面大小：整張放進去。還停在「整張」（沒縮放、沒拖過）時大小變了就重新放：
    /// 剛從波形換過來那一下，量到的還是波形那塊的大小，照它放會縮成一小塊
    pub(super) fn chip_prepare_sch(&mut self) {
        let size = self.chip.area.get().size;
        let (w, h) = (f64::from(unpx(size.width)), f64::from(unpx(size.height)));
        if let Some(Doc::Sch(s)) = self.chip.cur.as_mut() {
            let whole = s.doc.bounds.map(|b| Camera::fit(b, s.size.0, s.size.1));
            let moved = s.cam.is_some() && s.cam != whole;
            if !moved && s.size != (w, h) && w >= 1. && h >= 1. {
                s.fit(w, h);
            }
        }
    }

    /// 滑鼠停在哪個元件上（換了才重畫）
    pub(super) fn chip_hover(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y, _, _) = local(&self.chip.area, at);
        let Some(Doc::Sch(s)) = self.chip.cur.as_mut() else {
            return;
        };
        let Some(cam) = s.cam else { return };
        let (wx, wy) = cam.to_world(x, y);
        let hit = (s.doc.instance_at(wx, wy))
            .and_then(|h| s.doc.instances.iter().position(|i| std::ptr::eq(i, h)));
        if hit != s.hover {
            s.hover = hit;
            cx.notify();
        }
    }

    /// 點一下（沒拖）：點到導線就選它的網路，點空白取消
    pub(super) fn chip_pick_net(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y, _, _) = local(&self.chip.area, at);
        let Some(Doc::Sch(s)) = self.chip.cur.as_mut() else {
            return;
        };
        let Some(cam) = s.cam else { return };
        let (wx, wy) = cam.to_world(x, y);
        // 螢幕上 4 像素內算點到
        let net = s.doc.net_at(wx, wy, 4. / cam.scale);
        if net != s.net {
            s.net = net;
            cx.notify();
        }
    }

    pub(super) fn chip_sch(&self, s: &Sch, cx: &mut Context<Self>) -> AnyElement {
        let colors = chip_theme::SCH;
        let shapes = s.shapes.clone();
        let cam = s.cam.map(|c| ds::Camera {
            scale: c.scale,
            ox: c.ox,
            oy: c.oy,
        });
        let sel = (s.hovered()).map(|i| (i.bbox.x1, i.bbox.y1, i.bbox.x2, i.bbox.y2));
        // 選的網路換成 shapes 裡那幾條導線的索引（nook-draw 的 net_prims 照索引畫亮線加兩端點）
        let net: Vec<usize> = (s.net.and_then(|n| s.doc.nets.get(n)))
            .map(|n| {
                (s.shapes.iter().enumerate())
                    .filter(|(_, sh)| {
                        matches!(sh, ds::Shape::Wire { x1, y1, x2, y2, .. }
                            if n.wires.contains(&[*x1, *y1, *x2, *y2]))
                    })
                    .map(|(i, _)| i)
                    .collect()
            })
            .unwrap_or_default();
        self.chip_surface(
            cx,
            surface(self.chip.area.clone(), move |b, window, cx| {
                let Some(cam) = cam else { return };
                let font = window.text_style().font();
                let (w, h) = (
                    f64::from(unpx(b.size.width)),
                    f64::from(unpx(b.size.height)),
                );
                let hi = ds::net_prims(&shapes, &net, &cam, w, h, chip_theme::COLORS.accent);
                for p in ds::prims(&shapes, &cam, w, h, &colors, sel)
                    .iter()
                    .chain(hi.iter())
                {
                    qt_chart_gpui::paint_prim(&font, 1., zoom(), p, b.origin, window, cx);
                }
            }),
        )
    }
}
