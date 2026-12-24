//! 重點旁邊可以轉的立體模型（#1127）：GLB 交給 nook_draw::avatar::prop，拖著轉。
//! 另開一條執行緒畫，沒人拖就停在那裡等，不重畫；翻到別張就收掉。

use std::sync::{mpsc, Arc};

use gpui_kit::{Context, Pixels, Point, RenderImage};
use nook_draw::avatar::prop;
use nook_draw::avatar::render::Offscreen;

use crate::Root;

/// 畫面上多大（點）；畫的時候多一倍才不糊
pub(crate) const SIZE: f32 = 240.;
const CANVAS: u32 = 480;
/// 拖一點轉多少弧度：拖過整張大約半圈
const PER_PX: f32 = 0.012;
/// 一打開的角度：斜斜往下看，看得出是立體的
const START: [f32; 2] = [0.6, 0.35];
/// 上下最多轉多少：不翻到底朝天
const PITCH: f32 = 1.2;

pub(crate) struct Spin {
    url: String,
    /// 認是不是同一次開的：翻走再翻回同一張，網址一樣、但舊的那次不算
    me: Arc<()>,
    /// 左右、上下轉到哪
    at: [f32; 2],
    grab: Option<Point<Pixels>>,
    ask: Option<mpsc::Sender<[f32; 2]>>,
    shown: Option<Arc<RenderImage>>,
    pub(crate) lost: bool,
}

/// 一條執行緒：讀模型、照要的角度畫。拖得快只畫最後那個角度
fn draw(glb: Vec<u8>, ask: mpsc::Receiver<[f32; 2]>, out: async_channel::Sender<Arc<RenderImage>>) {
    let Ok(model) = prop::load(&glb) else { return };
    let Ok(mut gpu) = Offscreen::new(&model, CANVAS, CANVAS) else {
        return;
    };
    while let Ok(mut at) = ask.recv() {
        while let Ok(next) = ask.try_recv() {
            at = next;
        }
        let (mut px, _) = gpu.draw(&model, &prop::frame(at[0], at[1]));
        // gpui 要 BGRA
        px.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|p| p.swap(0, 2));
        let Some(buf) = image::RgbaImage::from_raw(CANVAS, CANVAS, px) else {
            return;
        };
        let img = Arc::new(RenderImage::new([image::Frame::new(buf)]));
        if out.send_blocking(img).is_err() {
            return;
        }
    }
}

impl Spin {
    pub(crate) fn frame(&self) -> Option<Arc<RenderImage>> {
        self.shown.clone()
    }

    fn turn(&mut self, dx: f32, dy: f32) {
        self.at[0] += dx * PER_PX;
        self.at[1] = (self.at[1] + dy * PER_PX).clamp(-PITCH, PITCH);
        if let Some(a) = &self.ask {
            let _ = a.send(self.at);
        }
    }
}

impl Root {
    pub(crate) fn spin_close(&mut self, cx: &mut Context<Self>) {
        if let Some(img) = self.classroom.spin.take().and_then(|s| s.shown) {
            cx.drop_image(img, None);
        }
    }

    /// 這一張有模型就去拿（跟開著的是同一個就不動，拿不到的翻回來再拿一次）；沒有就收掉
    pub(crate) fn spin_load(&mut self, cx: &mut Context<Self>) {
        let c = &self.classroom;
        let slide = c.seat.as_ref().and_then(|s| s.slide());
        let url = slide.and_then(|x| Some(x.prop.as_ref()?.url.clone()));
        let (Some(api), Some(url)) = (self.api.clone(), url) else {
            self.spin_close(cx);
            return;
        };
        if c.spin.as_ref().is_some_and(|s| s.url == url && !s.lost) {
            return;
        }
        let (ask, asked) = mpsc::channel();
        let me = Arc::new(());
        let _ = ask.send(START);
        self.spin_close(cx);
        self.classroom.spin = Some(Spin {
            url: url.clone(),
            me: me.clone(),
            at: START,
            grab: None,
            ask: Some(ask),
            shown: None,
            lost: false,
        });
        let (out, frames) = async_channel::bounded(1);
        std::thread::spawn(move || {
            if let Ok(glb) = api.lesson_prop(&url) {
                draw(glb, asked, out);
            }
        });
        cx.spawn(async move |this, cx| {
            let mine =
                |r: &Root| (r.classroom.spin.as_ref()).is_some_and(|s| Arc::ptr_eq(&s.me, &me));
            while let Ok(img) = frames.recv().await {
                let on = this.update(cx, |r, cx| {
                    let on = mine(r);
                    if let Some(s) = r.classroom.spin.as_mut().filter(|_| on) {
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
                    if let Some(s) = r.classroom.spin.as_mut() {
                        (s.lost, s.ask) = (true, None);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn spin_held(&self) -> bool {
        let spin = self.classroom.spin.as_ref();
        spin.is_some_and(|s| s.grab.is_some())
    }

    pub(crate) fn spin_grab(&mut self, p: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if let Some(s) = self.classroom.spin.as_mut() {
            s.grab = p;
            cx.notify();
        }
    }

    /// 按著拖：轉；在視窗外放開的，回來沒按著就當放開了
    pub(crate) fn spin_drag(&mut self, p: Point<Pixels>, held: bool, cx: &mut Context<Self>) {
        let Some(s) = self.classroom.spin.as_mut() else {
            return;
        };
        match s.grab.replace(p) {
            Some(from) if held => s.turn(f32::from(p.x - from.x), f32::from(p.y - from.y)),
            _ => self.spin_grab(None, cx),
        }
    }
}
