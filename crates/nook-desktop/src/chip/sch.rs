//! 晶片 7e：xschem 電路圖。core 的 SchView::open 讀 .sch（符號只從同資料夾和上一層找），nook-draw 的 sch::prims 畫。
//! 縮放平移用 core 的 Camera；滑鼠停在元件上框起來，上面一排寫名字和參數。
//! Yosys 合成的網表（core 的 netlist::parse 排版）也走這裡，點元件先選起來（跟手機一樣），上面一排出「看第 N 行」「問 Natasha」；再點同一個也跳過去。
//! 點一條導線選它的網路（core 的 SchView::nets）：整個網路的導線加粗，下面一行寫網路名、幾條導線、接到哪些接腳；Esc 或點空白取消。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::Sizable;
use gpui_kit::{AnyElement, Context, Pixels, Point};
use nook_core::netlist::{self, Src};
use nook_core::sch::{Camera, Instance, SchView};
use nook_draw::chip_theme;
use nook_draw::sch as ds;

use super::{file_name, local, surface, Doc};
use crate::theme::{unpx, zoom};
use crate::Root;

pub(super) struct Sch {
    pub(super) path: PathBuf,
    /// 換好 nook-draw 型別的圖元；畫的時候借給 paint
    shapes: Arc<Vec<ds::Shape>>,
    /// 元件和範圍（shapes 已經搬到上面，這裡是空的）
    doc: SchView,
    /// 每個元件寫在原始碼哪裡（跟 doc.instances 一一對應）；只有合成的網表有
    src: Vec<Option<Src>>,
    /// 量到畫面大小之前是 None
    pub(super) cam: Option<Camera>,
    /// 上次照多大的畫面放的
    size: (f64, f64),
    /// 滑鼠停著的元件（insts 的索引）
    hover: Option<usize>,
    /// 點選的網路（doc.nets 的索引）；Esc 取消在 chip.rs 的 chip_key
    pub(super) net: Option<usize>,
    /// 點選的元件（doc.instances 的索引）；選了網路就沒有
    pick: Option<usize>,
}

impl Sch {
    /// 點元件跳得到原始碼
    pub(super) fn has_src(&self) -> bool {
        self.src.iter().any(Option::is_some)
    }

    /// 點選的元件寫在哪
    fn picked_src(&self) -> Option<&Src> {
        self.src.get(self.pick?)?.as_ref()
    }

    /// 取消點選的網路、元件；本來就沒選是 false
    pub(super) fn clear(&mut self) -> bool {
        self.net.take().is_some() | self.pick.take().is_some()
    }

    /// 「問 Natasha」問的那句；沒點東西是 None
    pub(super) fn ask(&self) -> Option<String> {
        self.doc.ask(self.net, self.pick)
    }

    pub(super) fn fit(&mut self, w: f64, h: f64) {
        self.size = (w, h);
        if let Some(b) = self.doc.bounds {
            self.cam = Some(Camera::fit(b, w, h));
        }
    }

    /// 下面一行寫的（手機版同一句）
    pub(super) fn info(&self) -> Option<String> {
        Some(self.doc.info(self.net, self.hover.or(self.pick)))
    }

    /// 框起來的元件：停著的，沒停在別的上面就是點選的
    fn framed(&self) -> Option<&Instance> {
        self.doc.instances.get(self.hover.or(self.pick)?)
    }

    /// 給 Natasha 的內容：元件、參數、接線、點著的網路或元件
    pub(super) fn tell(&self, max: usize) -> String {
        nook_core::chip_text::schematic(&self.doc, self.net, self.pick, max)
    }
}

impl Root {
    pub(super) fn chip_open_sch(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.chip_loading(cx);
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let name = file_name(&path);
                    let got = if name == nook_core::eda::NETLIST {
                        std::fs::read_to_string(&path)
                            .map_err(|e| format!("{name}：{e}"))
                            .and_then(|s| netlist::parse(&s))
                            .map(|c| (c.view, c.src))
                    } else {
                        SchView::open(&path)
                            .map(|v| (v, Vec::new()))
                            .map_err(|e| format!("{name}：{e}"))
                    };
                    let (mut doc, src) = got?;
                    let shapes = std::mem::take(&mut doc.shapes);
                    Ok(Doc::Sch(Sch {
                        path,
                        shapes: Arc::new(shapes.into_iter().filter_map(ds::from_core).collect()),
                        doc,
                        src,
                        cam: None,
                        size: (0., 0.),
                        hover: None,
                        net: None,
                        pick: None,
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

    /// 滑鼠離開圖：不再框停著的那個（去右邊打字問的時候，框著的要是點選的）
    pub(super) fn chip_unhover(&mut self, cx: &mut Context<Self>) {
        if let Some(Doc::Sch(s)) = self.chip.cur.as_mut() {
            if s.hover.take().is_some() {
                cx.notify();
            }
        }
    }

    /// 點選的元件寫在哪：上面一排「看第 N 行」
    pub(super) fn chip_sch_src(&mut self, cx: &mut Context<Self>) {
        let Some(Doc::Sch(s)) = self.chip.cur.as_ref() else {
            return;
        };
        if let Some(Src { file, line }) = s.picked_src().cloned() {
            self.sim_src_from(file, line as usize, cx);
        }
    }

    /// 上面一排：點了東西才有「看第 N 行」「問 Natasha」
    pub(super) fn chip_sch_buttons(&self, s: &Sch, cx: &mut Context<Self>) -> Vec<Button> {
        let src = s.picked_src().map(|at| {
            Button::new("chip-sch-src")
                .ghost()
                .small()
                .icon(Lucide::FileCode)
                .label(format!("看第 {} 行", at.line))
                .tooltip(format!(
                    "打開 {}，亮寫它的那行（再點一次元件也可以）",
                    at.file
                ))
                .on_click(cx.listener(|r, _, _, cx| r.chip_sch_src(cx)))
        });
        let ask = s.ask().map(|q| {
            Button::new("chip-sch-ask")
                .ghost()
                .small()
                .icon(Lucide::MessageCircle)
                .label("問 Natasha")
                .tooltip("問她點著的這個在電路裡做什麼")
                .on_click(cx.listener(move |r, _, _, cx| r.natasha_ask_chip(q.clone(), cx)))
        });
        src.into_iter().chain(ask).collect()
    }

    /// 點一下（沒拖）：點到導線選它的網路，點元件選那個元件，再點同一個跳到寫它的那行，點空白取消
    pub(super) fn chip_pick_net(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y, _, _) = local(&self.chip.area, at);
        let Some(Doc::Sch(s)) = self.chip.cur.as_mut() else {
            return;
        };
        let Some(cam) = s.cam else { return };
        let (wx, wy) = cam.to_world(x, y);
        // 螢幕上 4 像素內算點到
        let net = s.doc.net_at(wx, wy, 4. / cam.scale);
        let at = (s.doc.instance_at(wx, wy).filter(|_| net.is_none()))
            .and_then(|h| s.doc.instances.iter().position(|i| std::ptr::eq(i, h)));
        if at.is_some() && at == s.pick {
            return self.chip_sch_src(cx);
        }
        if (net, at) != (s.net, s.pick) {
            (s.net, s.pick) = (net, at);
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
        let sel = (s.framed()).map(|i| (i.bbox.x1, i.bbox.y1, i.bbox.x2, i.bbox.y2));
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
