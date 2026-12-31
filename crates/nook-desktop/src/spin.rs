//! 可以拖著轉的立體模型：重點旁邊的（#1127）、實驗桌上選著的零件（#1452）。畫法在 nook_draw::avatar::prop。
//! 另開一條執行緒畫，沒人拖就停在那裡等，不重畫；翻到別張、選了別的就收掉。

use std::sync::{mpsc, Arc};

use gpui_kit::{
    div, img, prelude::*, px, rgb, Context, Div, ImageSource, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, RenderImage, SharedString, Stateful,
};
use nook_draw::avatar::model::Model;
use nook_draw::avatar::prop;
use nook_draw::avatar::render::Offscreen;

use crate::Root;

/// 畫面上多大（點）；畫的時候多一倍才不糊
pub(crate) const SIZE: f32 = 240.;
pub(crate) const CANVAS: u32 = 480;
/// 拖一點轉多少弧度：拖過整張大約半圈
const PER_PX: f32 = 0.012;
/// 一打開的角度：斜斜往下看，看得出是立體的
pub(crate) const START: [f32; 2] = [0.6, 0.35];
/// 上下最多轉多少：不翻到底朝天
const PITCH: f32 = 1.2;

/// 放在哪一格
pub(crate) type Slot = fn(&mut Root) -> &mut Option<Spin>;
/// 拿模型；在畫圖那條執行緒叫，可以連網
type Get = Box<dyn FnOnce() -> Option<Model> + Send>;

pub(crate) fn seat(r: &mut Root) -> &mut Option<Spin> {
    &mut r.classroom.spin
}

enum Ask {
    Turn([f32; 2]),
    /// 換成這個樣子（角度留著）
    Swap(Get),
}

pub(crate) struct Spin {
    /// 是哪一個東西
    who: String,
    /// 現在的樣子（零件換了顏色）；`who` 一樣、這個不一樣就換模型不換角度
    look: String,
    /// 認是不是同一次開的：翻走再翻回同一張，網址一樣、但舊的那次不算
    me: Arc<()>,
    /// 左右、上下轉到哪
    at: [f32; 2],
    grab: Option<Point<Pixels>>,
    ask: Option<mpsc::Sender<Ask>>,
    shown: Option<Arc<RenderImage>>,
    pub(crate) lost: bool,
}

/// 一條執行緒：讀模型、照要的角度畫。拖得快、旋鈕撥得快只畫最後那個
fn draw(ask: mpsc::Receiver<Ask>, out: async_channel::Sender<Arc<RenderImage>>) {
    let mut at = START;
    let mut on: Option<(Model, Offscreen)> = None;
    while let Ok(first) = ask.recv() {
        let mut swap = None;
        for a in std::iter::once(first).chain(ask.try_iter()) {
            match a {
                Ask::Turn(to) => at = to,
                Ask::Swap(get) => swap = Some(get),
            }
        }
        if let Some(get) = swap {
            // 舊的先放掉，不同時佔兩份
            drop(on.take());
            let Some(model) = get() else { return };
            let Ok(gpu) = Offscreen::new(&model, CANVAS, CANVAS) else {
                return;
            };
            on = Some((model, gpu));
        }
        let Some((model, gpu)) = &mut on else {
            continue;
        };
        let Some(img) = shot(gpu, model, at) else {
            return;
        };
        if out.send_blocking(img).is_err() {
            return;
        }
    }
}

/// 照這個角度畫一張
pub(crate) fn shot(gpu: &mut Offscreen, model: &Model, at: [f32; 2]) -> Option<Arc<RenderImage>> {
    let (mut px, _) = gpu.draw(model, &prop::frame(at[0], at[1]));
    // gpui 要 BGRA
    px.as_chunks_mut::<4>()
        .0
        .iter_mut()
        .for_each(|p| p.swap(0, 2));
    let buf = image::RgbaImage::from_raw(CANVAS, CANVAS, px)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buf)])))
}

impl Spin {
    pub(crate) fn is(&self, who: &str) -> bool {
        self.who == who
    }

    pub(crate) fn frame(&self) -> Option<Arc<RenderImage>> {
        self.shown.clone()
    }

    pub(crate) fn held(&self) -> bool {
        self.grab.is_some()
    }

    fn turn(&mut self, dx: f32, dy: f32) {
        self.at[0] += dx * PER_PX;
        self.at[1] = (self.at[1] + dy * PER_PX).clamp(-PITCH, PITCH);
        if let Some(a) = &self.ask {
            let _ = a.send(Ask::Turn(self.at));
        }
    }

    /// 那一格：有圖才抓得住；`size` 是邊長
    pub(crate) fn face(
        spin: Option<&Spin>,
        slot: Slot,
        id: &'static str,
        size: f32,
        cx: &mut Context<Root>,
    ) -> Stateful<Div> {
        let shown = spin.and_then(Spin::frame);
        (div().id(SharedString::from(id)).flex_none().size(px(size)))
            .rounded(px(crate::ui::CARD_R))
            .bg(rgb(prop::PAPER))
            .when(shown.is_some(), |d| {
                d.cursor_grab().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |r, ev: &MouseDownEvent, _, cx| {
                        r.spin_grab(slot, Some(ev.position), cx);
                        cx.stop_propagation();
                    }),
                )
            })
            .children(shown.map(|i| img(ImageSource::Render(i)).size_full()))
    }
}

/// 拖著的時候接在整頁上：滑鼠跑出那一格也照樣跟
pub(crate) fn follow<D: InteractiveElement>(
    d: D,
    held: bool,
    slot: Slot,
    cx: &mut Context<Root>,
) -> D {
    if !held {
        return d;
    }
    d.on_mouse_move(cx.listener(move |r, ev: &MouseMoveEvent, _, cx| {
        r.spin_drag(slot, ev.position, ev.dragging(), cx);
    }))
    .on_mouse_up(
        MouseButton::Left,
        cx.listener(move |r, _, _, cx| r.spin_grab(slot, None, cx)),
    )
}

impl Root {
    pub(crate) fn spin_close(&mut self, slot: Slot, cx: &mut Context<Self>) {
        if let Some(img) = slot(self).take().and_then(|s| s.shown) {
            cx.drop_image(img, None);
        }
    }

    /// 這一張有模型就去拿（跟開著的是同一個就不動，拿不到的翻回來再拿一次）；沒有就收掉
    pub(crate) fn spin_load(&mut self, cx: &mut Context<Self>) {
        let c = &self.classroom;
        let slide = c.seat.as_ref().and_then(|s| s.slide());
        let url = slide.and_then(|x| Some(x.prop.as_ref()?.url.clone()));
        let (Some(api), Some(url)) = (self.api.clone(), url) else {
            self.spin_close(seat, cx);
            return;
        };
        let (who, look) = (url.clone(), String::new());
        let get = move || prop::load(&api.lesson_prop(&url).ok()?).ok();
        if self.classroom.spin.as_ref().is_some_and(|s| s.lost) {
            self.spin_close(seat, cx);
        }
        self.spin_open(seat, who, look, get, cx);
    }

    /// 開 `who`：已經開著就不動，樣子變了只換模型；拿不到過的不自己重試
    pub(crate) fn spin_open(
        &mut self,
        slot: Slot,
        who: String,
        look: String,
        get: impl FnOnce() -> Option<Model> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Some(s) = slot(self).as_mut().filter(|s| s.who == who) {
            if s.look != look {
                s.look = look;
                if let Some(a) = &s.ask {
                    let _ = a.send(Ask::Swap(Box::new(get)));
                }
            }
            return;
        }
        let (ask, asked) = mpsc::channel();
        let me = Arc::new(());
        let _ = ask.send(Ask::Swap(Box::new(get)));
        self.spin_close(slot, cx);
        *slot(self) = Some(Spin {
            who,
            look,
            me: me.clone(),
            at: START,
            grab: None,
            ask: Some(ask),
            shown: None,
            lost: false,
        });
        let (out, frames) = async_channel::bounded(1);
        std::thread::spawn(move || draw(asked, out));
        cx.spawn(async move |this, cx| {
            // 還是同一次開的那個
            let mine = |r: &mut Root| {
                let s = slot(r).as_mut().filter(|s| Arc::ptr_eq(&s.me, &me));
                s.is_some()
            };
            while let Ok(img) = frames.recv().await {
                let on = this.update(cx, |r, cx| {
                    let on = mine(r);
                    if let Some(s) = slot(r).as_mut().filter(|_| on) {
                        if let Some(old) = s.shown.replace(img) {
                            cx.drop_image(old, None);
                        }
                        cx.notify();
                    }
                    on
                });
                if !matches!(on, Ok(true)) {
                    return;
                }
            }
            // 執行緒自己收了：拿不到、讀不了、畫不出來
            let _ = this.update(cx, |r, cx| {
                if mine(r) {
                    if let Some(s) = slot(r).as_mut() {
                        (s.lost, s.ask, s.grab) = (true, None, None);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn spin_grab(
        &mut self,
        slot: Slot,
        p: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(s) = slot(self).as_mut() {
            s.grab = p;
            cx.notify();
        }
    }

    /// 按著拖：轉；在視窗外放開的，回來沒按著就當放開了
    fn spin_drag(&mut self, slot: Slot, p: Point<Pixels>, held: bool, cx: &mut Context<Self>) {
        let Some(s) = slot(self).as_mut() else {
            return;
        };
        match s.grab.replace(p) {
            Some(from) if held => s.turn(f32::from(p.x - from.x), f32::from(p.y - from.y)),
            _ => self.spin_grab(slot, None, cx),
        }
    }
}
