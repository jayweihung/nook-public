//! 晶片 7e：xschem 電路圖。core 的 SchView::open 讀 .sch（符號只從同資料夾和上一層找），nook-draw 的 sch::prims 畫。
//! 縮放平移用 core 的 Camera；滑鼠停在元件上框起來，上面一排寫名字和參數。
//! Yosys 合成的網表（core 的 netlist::parse 排版）也走這裡，點元件先選起來（跟手機一樣），上面一排出「看第 N 行」「問 Natasha」；再點同一個也跳過去。
//! 點一條導線選它的網路（core 的 SchView::nets）：整個網路的導線加粗，下面一行寫網路名、幾條導線、接到哪些接腳；Esc 或點空白取消。

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::Sizable;
use gpui_kit::{
    div, prelude::*, px, rgb, uniform_list, AnyElement, Context, Div, Pixels, Point as At,
};
use nook_core::circuit::Walk;
use nook_core::netlist::{Circuit, Go, Point, Src};
use nook_core::sch::{Camera, Instance, SchView};
use nook_draw::chip_theme;
use nook_draw::sch as ds;

use super::{local, surface, Doc};
use crate::theme::{self, tx, unpx, zoom, Tokens};
use crate::Root;

pub(super) struct Sch {
    pub(super) path: PathBuf,
    /// 換好 nook-draw 型別的圖元；畫的時候借給 paint
    shapes: Arc<Vec<ds::Shape>>,
    /// 元件和範圍（shapes 已經搬到上面，這裡是空的）
    pub(super) doc: SchView,
    /// 每個元件寫在原始碼哪裡（跟 doc.instances 一一對應）；只有合成的網表有
    src: Vec<Option<Src>>,
    /// 每個元件點了還能往哪去（子模組、切斷的線）；跟 src 一樣
    go: Vec<Option<Go>>,
    /// 走到哪一層；只有網表有
    walk: Option<Walk>,
    /// 這一層整張畫不下時，可以換著往回看的點
    points: Vec<Point>,
    /// 上一次點下去畫不出來的原因
    oops: Option<String>,
    /// 量到畫面大小之前是 None
    pub(super) cam: Option<Camera>,
    /// 上次照多大的畫面放的
    size: (f64, f64),
    /// 按過「全部」：畫面大小變了照樣放整張
    whole: bool,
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

    /// 點選的那塊還能往哪去
    fn picked_go(&self) -> Option<&Go> {
        self.go.get(self.pick?)?.as_ref()
    }

    /// 換一張（進子模組、換一個點往回看、回上一層）
    fn show(&mut self, o: ds::Opened) {
        self.points = self.walk.as_ref().map(Walk::points).unwrap_or_default();
        (self.shapes, self.doc) = (Arc::new(o.shapes), o.view);
        (self.src, self.go, self.oops) = (o.src, o.go, None);
        (self.hover, self.net, self.pick) = (None, None, None);
        let (w, h) = self.size;
        self.fit(w, h);
    }

    /// 走一步；畫不出來就留在原地，把原因寫在下面
    fn walk(&mut self, f: impl FnOnce(&mut Walk) -> Result<Circuit, String>) {
        let Some(w) = self.walk.as_mut() else { return };
        match f(w) {
            Ok(c) => self.show(c.into()),
            Err(e) => self.oops = Some(e),
        }
    }

    /// 取消點選的網路、元件；本來就沒選是 false
    pub(super) fn clear(&mut self) -> bool {
        self.net.take().is_some() | self.pick.take().is_some()
    }

    /// 「問 Natasha」問的那句；沒點東西是 None
    pub(super) fn ask(&self) -> Option<String> {
        self.doc.ask(self.net, self.pick)
    }

    /// 「全部」：整張放進去（很小的時候名字會不見）
    pub(super) fn whole(&mut self, w: f64, h: f64) {
        (self.size, self.whole) = ((w, h), true);
        self.cam = self.doc.bounds.map(|b| Camera::fit(b, w, h)).or(self.cam);
    }

    /// 一打開、換一層的樣子：看得到名字
    fn fit(&mut self, w: f64, h: f64) {
        (self.size, self.whole) = ((w, h), false);
        if let Some(b) = self.doc.bounds {
            self.cam = Some(ds::home(&self.shapes, b, w, h));
        }
    }

    /// 下面一行寫的（手機版同一句）
    pub(super) fn info(&self) -> Option<String> {
        let oops = self.oops.clone();
        oops.or_else(|| Some(self.doc.info(self.net, self.hover.or(self.pick))))
    }

    /// 框起來的元件：停著的，沒停在別的上面就是點選的
    fn framed(&self) -> Option<&Instance> {
        self.doc.instances.get(self.hover.or(self.pick)?)
    }

    /// 給 Natasha 的內容：元件、參數、接線、點著的網路或元件
    pub(super) fn tell(&self, max: usize) -> String {
        let at = self.walk.as_ref().and_then(Walk::tell).unwrap_or_default();
        let max = max.saturating_sub(at.chars().count());
        at + &nook_core::chip_text::schematic(&self.doc, self.net, self.pick, max)
    }
}

impl Root {
    pub(super) fn chip_open_sch(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.chip_loading(cx);
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let (o, walk) = ds::open(&path)?;
                    Ok(Doc::Sch(Box::new(Sch {
                        path,
                        shapes: Arc::new(o.shapes),
                        doc: o.view,
                        src: o.src,
                        go: o.go,
                        points: walk.as_ref().map(Walk::points).unwrap_or_default(),
                        walk,
                        oops: None,
                        cam: None,
                        size: (0., 0.),
                        whole: false,
                        hover: None,
                        net: None,
                        pick: None,
                    })))
                })
                .await;
            let _ = this.update(cx, |r, cx| r.chip_loaded(got, cx));
        })
        .detach();
    }

    /// 第一次量到畫面大小：放進去。沒縮放、沒拖過時大小變了就重新放（按過「全部」的放整張）：
    /// 剛從波形換過來那一下，量到的還是波形那塊的大小，照它放會縮成一小塊
    pub(super) fn chip_prepare_sch(&mut self) {
        let size = self.chip.area.get().size;
        let (w, h) = (f64::from(unpx(size.width)), f64::from(unpx(size.height)));
        if let Some(Doc::Sch(s)) = self.chip.cur.as_mut() {
            if w >= 1. && h >= 1. {
                let new = ds::refit(&s.shapes, s.doc.bounds, s.whole, s.cam, s.size, (w, h));
                (s.cam, s.size) = (new.or(s.cam), (w, h));
            }
        }
    }

    /// 滑鼠停在哪個元件上（換了才重畫）
    pub(super) fn chip_hover(&mut self, at: At<Pixels>, cx: &mut Context<Self>) {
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
        let Some(Src { file, line }) = s.picked_src().cloned() else {
            return;
        };
        match self.ex_src(&s.path, &file) {
            Some((ex, k)) => self.ex_open_line(&ex, k, line as usize, cx),
            None => self.sim_src_from(file, line as usize, cx),
        }
    }

    /// 這張圖是範例的檔：`file` 是那個範例的第幾個檔；範例沒收那個檔是 None
    fn ex_src(&self, path: &Path, file: &str) -> Option<(String, usize)> {
        let x = self.ex_here(path)?;
        Some((x.id.clone(), x.file_of(&x.id, file)?))
    }

    /// 點選的那塊走進去：子模組、切斷的線
    fn chip_sch_go(&mut self, cx: &mut Context<Self>) {
        let Some(Doc::Sch(s)) = self.chip.cur.as_mut() else {
            return;
        };
        let at = s.pick.and_then(|i| s.doc.instances.get(i));
        if let (Some(go), Some(at)) = (s.picked_go().cloned(), at) {
            let label = at.name.clone();
            s.walk(|w| w.go(&go, &label));
            cx.notify();
        }
    }

    /// 上面一排：點了東西才有「進去看」「看第 N 行」「問 Natasha」
    pub(super) fn chip_sch_buttons(&self, s: &Sch, cx: &mut Context<Self>) -> Vec<Button> {
        let go = s.picked_go().map(|g| {
            Button::new("chip-sch-go")
                .ghost()
                .small()
                .icon(Lucide::CornerDownRight)
                .label(g.say())
                .tooltip("再點一次那一塊也可以")
                .on_click(cx.listener(|r, _, _, cx| r.chip_sch_go(cx)))
        });
        // 沒收進範例的檔（別的資料夾的 .h）打不開：不放鈕，寫在哪一行照樣在下面那句
        let here = |at: &&Src| self.ex_src(&s.path, &at.file).is_some() || self.sim_has(&s.path);
        let src = s.picked_src().filter(here).map(|at| {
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
        // 我的晶片裡的名字不送給她
        let ask = s.ask().filter(|_| !self.mychip_on()).map(|q| {
            Button::new("chip-sch-ask")
                .ghost()
                .small()
                .icon(Lucide::MessageCircle)
                .label("問 Natasha")
                .tooltip("問她點著的這個在電路裡做什麼")
                .on_click(cx.listener(move |r, _, _, cx| r.natasha_ask_chip(q.clone(), cx)))
        });
        go.into_iter().chain(src).chain(ask).collect()
    }

    /// 點一下（沒拖）：點到導線選它的網路，點元件選那個元件，再點同一個走進去（子模組、切斷的線）、
    /// 沒地方走的跳到寫它的那行，點空白取消
    pub(super) fn chip_pick_net(&mut self, at: At<Pixels>, cx: &mut Context<Self>) {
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
            return match s.picked_go() {
                Some(_) => self.chip_sch_go(cx),
                None => self.chip_sch_src(cx),
            };
        }
        s.oops = None;
        if (net, at) != (s.net, s.pick) {
            (s.net, s.pick) = (net, at);
            cx.notify();
        }
    }

    /// 左邊：這一層整張畫不下時，挑一個輸出或暫存器往回看
    pub(super) fn chip_points(
        &self,
        s: &Sch,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if s.points.is_empty() {
            return None;
        }
        let list = uniform_list(
            "chip-points",
            s.points.len(),
            cx.processor(|r, range: Range<usize>, window, cx| {
                let t = theme::tokens(window);
                let Some(Doc::Sch(s)) = r.chip.cur.as_ref() else {
                    return Vec::new();
                };
                // 輸出直接接暫存器的，兩列是同一條線：只亮前面那列
                let from = s.walk.as_ref().and_then(Walk::from);
                let from = s.points.iter().position(|p| Some(p.key.as_str()) == from);
                range
                    .filter_map(|i| Some((i, s.points.get(i)?)))
                    .map(|(i, p)| {
                        let on = from == Some(i);
                        let key = p.key.clone();
                        div()
                            .id(("chip-point", i))
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(6.))
                            .py(px(3.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_size(tx(13.))
                            .when(on, |d| d.bg(rgb(t.sel)))
                            .when(!on, |d| d.hover(|d| d.bg(rgb(t.hover))))
                            .child(div().flex_1().min_w_0().truncate().child(p.label.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(tx(12.))
                                    .text_color(rgb(t.muted))
                                    .child(if p.register { "暫存器" } else { "輸出" }),
                            )
                            .on_click(cx.listener(move |r, _, _, cx| {
                                if let Some(Doc::Sch(s)) = r.chip.cur.as_mut() {
                                    s.walk(|w| w.pick(&key));
                                    cx.notify();
                                }
                            }))
                    })
                    .collect()
            }),
        );
        Some(
            div()
                .flex()
                .flex_col()
                .size_full()
                .gap(px(4.))
                .child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(format!("從哪裡往回看（{} 個）", s.points.len())),
                )
                .child(list.flex_1().min_h_0())
                .into_any_element(),
        )
    }

    /// 圖上面：走到哪一層（點了回去）、這張只有一段時說明
    fn chip_sch_head(&self, s: &Sch, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        let w = s.walk.as_ref()?;
        let (crumbs, note) = (w.crumbs(), w.note());
        if crumbs.len() < 2 && note.is_none() {
            return None;
        }
        let last = crumbs.len() - 1;
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .text_size(tx(13.))
            .children(crumbs.into_iter().enumerate().flat_map(|(i, name)| {
                let to =
                    (i > 0).then(|| div().text_color(rgb(t.muted)).child("›").into_any_element());
                let name = div()
                    .id(("chip-crumb", i))
                    .px(px(4.))
                    .rounded(px(4.))
                    .text_color(rgb(if i == last { t.fg } else { t.muted }))
                    .when(i < last, |d| {
                        d.cursor_pointer()
                            .hover(|d| d.bg(rgb(t.hover)))
                            .on_click(cx.listener(move |r, _, _, cx| {
                                if let Some(Doc::Sch(s)) = r.chip.cur.as_mut() {
                                    if let Some(c) = s.walk.as_mut().and_then(|w| w.jump(i)) {
                                        s.show(c.into());
                                        cx.notify();
                                    }
                                }
                            }))
                    })
                    .child(name)
                    .into_any_element();
                to.into_iter().chain([name])
            }));
        let note = note.map(|n| {
            div()
                .px(px(4.))
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(n)
        });
        Some(div().flex_none().pb(px(8.)).child(row).children(note))
    }

    pub(super) fn chip_sch(&self, s: &Sch, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let head = self.chip_sch_head(s, t, cx);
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
        let map = self.chip_surface(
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
        );
        match head {
            None => map,
            Some(head) => div()
                .flex()
                .flex_col()
                .size_full()
                .child(head)
                .child(map)
                .into_any_element(),
        }
    }
}
