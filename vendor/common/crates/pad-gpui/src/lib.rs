//! 手寫板畫到 GPUI（#1300）：一塊自己重畫的板子，寫字時不牽動 App 其他地方。
//! 筆劃、匯出、帶不帶都在 `common_pad`；要不要送、送給誰、清掉由 App 決定。筆劃只在記憶體。

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use common_chart::render::{PathOp, Prim};
use common_pad::carry::Carry;
use common_pad::{Ink, Pad, Tool};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    canvas, div, img, point, prelude::*, px, rgb, rgba, App, Bounds, Context, CursorStyle,
    DispatchPhase, Entity, EventEmitter, Image, ImageFormat, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathBuilder, PathStyle, Pixels, Point, ScrollHandle,
    SharedString, Window,
};

/// App 現在的顏色（0xRRGGBB）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub bg: u32,
    pub fg: u32,
    pub muted: u32,
    pub accent: u32,
}

/// 工具列多高（28 加上下各 4）
const BAR: f32 = 36.;

/// 板子要 App 做的事
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// 按了收起：寫的留著
    Close,
}

/// 按了放大（或縮回）：App 換地方、換大小。只有 [`Board::big`] 有值才看得到那顆
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resize;

pub struct Board {
    pub pad: Pad,
    pub carry: Carry,
    /// App 自己在板子旁邊放送出鈕：工具列就不寫「帶給誰」、不放那個勾
    pub plain: bool,
    /// 現在是不是放大的；None 沒有放大鈕
    pub big: Option<bool>,
    /// 這塊板跟誰談（「Natasha」「老師」）：送出前看得到送給誰
    who: SharedString,
    tool: Tool,
    /// 剛那一下寫不下
    full: bool,
    look: fn(&Window) -> Look,
    /// 這次畫的顏色
    now: Look,
    zoom: fn() -> f32,
    /// 板子畫在哪（含捲動），上一次畫的時候記的
    area: Rc<Cell<Bounds<Pixels>>>,
    down: bool,
    t0: Instant,
    scroll: ScrollHandle,
    /// 上次畫的縮放
    drawn: f32,
}

impl EventEmitter<Asked> for Board {}
impl EventEmitter<Resize> for Board {}

impl Board {
    /// `look`、`zoom` 每次畫都問：換主題、改縮放不用重建
    pub fn new(
        pad: Pad,
        who: impl Into<SharedString>,
        look: fn(&Window) -> Look,
        zoom: fn() -> f32,
    ) -> Self {
        Self {
            pad,
            carry: Carry::default(),
            plain: false,
            big: None,
            who: who.into(),
            tool: Tool::Pen,
            full: false,
            look,
            now: Look::default(),
            zoom,
            area: Rc::default(),
            down: false,
            t0: Instant::now(),
            scroll: ScrollHandle::new(),
            drawn: zoom(),
        }
    }

    fn at(&self, p: Point<Pixels>) -> (f64, f64, u64, f64) {
        let (b, z) = (self.area.get(), f64::from((self.zoom)()));
        let un = |v: Pixels| f64::from(f32::from(v)) / z;
        let t = self.t0.elapsed().as_millis() as u64;
        (
            un(p.x - b.origin.x),
            un(p.y - b.origin.y),
            t,
            un(b.size.width),
        )
    }

    fn press(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y, t, w) = self.at(p);
        let was = self.pad.revision();
        self.pad.down(x, y, t, w, self.tool);
        self.full = self.tool == Tool::Pen && self.pad.revision() == was;
        self.down = true;
        cx.notify();
    }

    fn drag(&mut self, p: Point<Pixels>, held: bool, cx: &mut Context<Self>) {
        if !self.down {
            return;
        }
        if !held {
            return self.lift(cx);
        }
        let (x, y, t, w) = self.at(p);
        if self.pad.drag(x, y, t, w) {
            cx.notify();
        }
    }

    fn lift(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.down) {
            self.pad.up();
            cx.notify();
        }
    }

    /// 她剛寫的捲到看得到；正在寫就不動
    pub fn show_hers(&mut self) {
        let z = f64::from((self.zoom)());
        let un = |v: Pixels| f64::from(f32::from(v)) / z;
        let (w, view) = (
            un(self.area.get().size.width),
            un(self.scroll.bounds().size.height),
        );
        if self.down || w <= 0.0 || view <= 0.0 {
            return;
        }
        let at = self.scroll.offset();
        let top = self.pad.reveal(w, -un(at.y), view, true);
        self.scroll.set_offset(point(at.x, px((-top * z) as f32)));
    }

    /// 整塊要多高（還沒乘縮放）才放得下她剛寫的；沒寫是 0
    pub fn tall(&self) -> f32 {
        let w = f64::from(f32::from(self.area.get().size.width) / (self.zoom)());
        match self.pad.hers_tall(w) {
            h if h > 0.0 => h as f32 + BAR,
            _ => 0.0,
        }
    }

    /// 工具列的一顆；`on` 是選著的，`off` 現在按不了
    #[allow(clippy::too_many_arguments)]
    fn key(
        &self,
        id: &'static str,
        icon: &str,
        tip: &'static str,
        on: bool,
        off: bool,
        cx: &mut Context<Self>,
        go: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let (l, z) = (self.now, (self.zoom)());
        div()
            .id(id)
            .role(gpui_kit::Role::Button)
            .aria_label(tip)
            .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
            .flex_none()
            .size(px(28. * z))
            .rounded(px(7. * z))
            .flex()
            .items_center()
            .justify_center()
            .when(on, |d| d.bg(rgba(l.accent << 8 | 0x26)))
            .child(
                img(draw(icon, if on { l.accent } else { l.fg }))
                    .size(px(16. * z))
                    .flex_none()
                    .when(off, |d| d.opacity(0.35)),
            )
            .when(!off, |d| {
                d.cursor_pointer()
                    .when(!on, |d| d.hover(|d| d.bg(rgba(l.fg << 8 | 0x14))))
                    .active(|d| d.bg(rgba(l.fg << 8 | 0x24)))
                    .on_click(cx.listener(move |b, _, _, cx| {
                        b.full = false;
                        go(b, cx);
                        cx.notify();
                    }))
            })
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (l, z) = (self.now, (self.zoom)());
        let (off, blank) = (self.carry.off(), self.pad.is_empty());
        let words: SharedString = match (self.full, blank, off) {
            (true, ..) => "寫滿了，清掉再寫".into(),
            (_, true, _) => format!("寫好直接問，會帶給{}", spaced(&self.who)).into(),
            (.., true) => "這句不帶".into(),
            _ => format!("帶給{}", spaced(&self.who)).into(),
        };
        let mark = if off { SKIP } else { CHECK };
        // 寫滿了不管誰放送出鈕都要說
        let said = !self.plain || self.full;
        let grow = self.big.map(|big| match big {
            true => ("縮回來", SHRINK),
            false => ("放大，寫得下比較多", GROW),
        });
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2. * z))
            .p(px(4. * z))
            .child(self.key(
                "pad-pen",
                PEN,
                "筆",
                self.tool == Tool::Pen,
                false,
                cx,
                |b, _| {
                    b.tool = Tool::Pen;
                },
            ))
            .child(self.key(
                "pad-eraser",
                ERASER,
                "橡皮擦：碰到的那一筆整筆擦掉",
                self.tool == Tool::Eraser,
                false,
                cx,
                |b, _| b.tool = Tool::Eraser,
            ))
            // 左邊挑工具，右邊動已經寫的
            .child(
                div()
                    .flex_none()
                    .mx(px(4. * z))
                    .w(px(1.))
                    .h(px(16. * z))
                    .bg(rgba(l.fg << 8 | 0x24)),
            )
            .child(self.key(
                "pad-undo",
                UNDO,
                "退一筆",
                false,
                !self.pad.can_undo(),
                cx,
                |b, _| {
                    b.pad.undo();
                },
            ))
            .child(self.key(
                "pad-clear",
                TRASH,
                "全部清掉（按退一筆救得回你寫的）",
                false,
                blank,
                cx,
                |b, _| {
                    b.pad.clear();
                    b.tool = Tool::Pen;
                },
            ))
            .child(div().flex_1())
            .children(said.then(|| {
                div()
                    .id("pad-carry")
                    .role(gpui_kit::Role::Button)
                    .aria_label(words.clone())
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(4. * z))
                    .px(px(8. * z))
                    .py(px(4. * z))
                    .rounded(px(7. * z))
                    .text_size(px(12. * z))
                    .text_color(rgb(if blank || off { l.muted } else { l.accent }))
                    .when(!blank, |d| {
                        d.cursor_pointer()
                            .hover(|d| d.bg(rgba(l.fg << 8 | 0x14)))
                            .active(|d| d.bg(rgba(l.fg << 8 | 0x24)))
                            .on_click(cx.listener(|b, _, _, cx| {
                                b.carry.set_off(!b.carry.off());
                                cx.notify();
                            }))
                    })
                    .when(!blank && !self.full, |d| {
                        let c = if off { l.muted } else { l.accent };
                        d.child(img(draw(mark, c)).size(px(14. * z)).flex_none())
                    })
                    .child(div().truncate().child(words))
            }))
            .children(grow.map(|(tip, icon)| {
                self.key("pad-big", icon, tip, false, false, cx, |_, cx| {
                    cx.emit(Resize);
                })
            }))
            .child(self.key(
                "pad-close",
                CLOSE,
                "收起手寫板（寫的留著）",
                false,
                false,
                cx,
                |_, cx| {
                    cx.emit(Asked::Close);
                },
            ))
    }
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.now = (self.look)(window);
        let (l, zoom) = (self.now, self.zoom);
        let z = zoom();
        // 放大縮小後她的字佔的地方變了，剛寫的那行可能掉到框外
        if std::mem::replace(&mut self.drawn, z) != z {
            cx.on_next_frame(window, |b, _, cx| {
                b.show_hers();
                cx.notify();
            });
        }
        let w = f64::from(f32::from(self.area.get().size.width) / z);
        let tall = if w > 0. {
            self.pad.height(w) as f32
        } else {
            0.
        };
        let (me, area) = (cx.entity(), self.area.clone());
        let paper = canvas(
            |_, _, _| {},
            move |b, _, window, cx| {
                // 寬變了，內容高度要重算
                if b.size.width != area.get().size.width {
                    window.on_next_frame(|w, _| w.refresh());
                }
                area.set(b);
                let ink = Ink {
                    me: l.fg,
                    her: l.accent,
                };
                let w = f64::from(f32::from(b.size.width) / z);
                for p in me.read(cx).pad.prims(w, &ink) {
                    paint(&p, zoom, b.origin, window, cx);
                }
                watch(&me, window);
            },
        )
        .w_full()
        .min_h_full()
        .h(px(tall * z));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(l.bg))
            .child(self.bar(cx))
            .child(
                div()
                    .id("pad-paper")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .cursor(CursorStyle::Crosshair)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|b, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            b.press(ev.position, cx);
                        }),
                    )
                    .child(paper),
            )
    }
}

/// 中文和英文名字中間空一格
fn spaced(who: &str) -> String {
    let gap = who.starts_with(|c: char| c.is_ascii_alphanumeric());
    format!("{}{who}", if gap { " " } else { "" })
}

/// 按著時掛在視窗上聽：劃出板子外面、在別的元件上放開都收得到，而且只有板子收，底下的不會跟著動
fn watch(me: &Entity<Board>, window: &mut Window) {
    let b = me.clone();
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture && b.read(cx).down {
            cx.stop_propagation();
            let held = ev.pressed_button == Some(MouseButton::Left);
            b.update(cx, |b, cx| b.drag(ev.position, held, cx));
        }
    });
    let b = me.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture && b.read(cx).down {
            cx.stop_propagation();
            b.update(cx, |b, cx| b.lift(cx));
        }
    });
}

/// 筆劃的頭尾和轉角要圓的（一點也看得到）；其他照 chart-gpui
fn paint(p: &Prim, zoom: fn() -> f32, o: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let z = zoom();
    let Prim::Stroke {
        path, color, width, ..
    } = p
    else {
        let font = window.text_style().font();
        return common_chart_gpui::paint_prim(&font, 1., z, p, o, window, cx);
    };
    let at = |x: f64, y: f64| o + point(px(x as f32 * z), px(y as f32 * z));
    let mut pb = PathBuilder::stroke(px(*width as f32 * z));
    if let PathStyle::Stroke(s) = &mut pb.style {
        s.line_cap = gpui_kit::LineCap::Round;
        s.line_join = gpui_kit::LineJoin::Round;
    }
    for op in path {
        match *op {
            PathOp::MoveTo(x, y) => pb.move_to(at(x, y)),
            PathOp::LineTo(x, y) => pb.line_to(at(x, y)),
            _ => {}
        }
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, common_chart_gpui::color(color));
    }
}

// lucide 的線條圖（ISC）：放這裡，App 不用另外帶
const PEN: &str = r#"<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/>"#;
const ERASER: &str = r#"<path d="m7 21-4.3-4.3c-1-1-1-2.5 0-3.4l9.6-9.6c1-1 2.5-1 3.4 0l5.6 5.6c1 1 1 2.5 0 3.4L13 21"/><path d="M22 21H7"/><path d="m5 11 9 9"/>"#;
const UNDO: &str = r#"<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>"#;
const TRASH: &str = r#"<path d="M3 6h18"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>"#;
const CHECK: &str = r#"<path d="M20 6 9 17l-5-5"/>"#;
const SKIP: &str = r#"<circle cx="12" cy="12" r="9"/><path d="m5.7 5.7 12.6 12.6"/>"#;
const CLOSE: &str = r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#;
const GROW: &str =
    r#"<path d="M15 3h6v6"/><path d="m21 3-7 7"/><path d="m3 21 7-7"/><path d="M9 21H3v-6"/>"#;
const SHRINK: &str =
    r#"<path d="m14 10 7-7"/><path d="M20 10h-6V4"/><path d="m3 21 7-7"/><path d="M4 14h6v6"/>"#;
/// App 放在輸入列「打開手寫板」那顆的圖
pub const HAND: &str = r#"<path d="M12 20h9"/><path d="M16.376 3.622a1 1 0 0 1 3.002 3.002L7.368 18.635a2 2 0 0 1-.855.506l-2.872.838.838-2.872a2 2 0 0 1 .506-.854z"/>"#;

/// 一個圖示照顏色出一張
pub fn draw(icon: &str, color: u32) -> Arc<Image> {
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 24 24" fill="none" stroke="#{color:06x}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{icon}</svg>"##
    );
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
}
