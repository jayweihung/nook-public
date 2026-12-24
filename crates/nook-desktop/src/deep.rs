//! 教室開場圖的前後層次（#1127）：圖＋深度圖交給 nook_draw::scene，滑鼠在黑板上移動時依遠近偏一點。
//! 只在滑鼠動了才重畫；系統設了減少動畫就不拿深度圖，照平面的放。

use std::sync::Arc;

use gpui_kit::{Context, Pixels, Point, RenderImage, Window};
use nook_draw::scene::Scene;

use crate::Root;

/// 每次畫走剩下的幾成：滑鼠一進來不會整張跳一下
const EASE: f32 = 0.2;

pub(crate) struct Deep {
    /// 像素是 BGRA（gpui 要的順序）
    scene: Scene,
    /// 滑鼠要它偏到哪、現在畫的是偏多少
    want: [f32; 2],
    at: [f32; 2],
    shown: Option<Arc<RenderImage>>,
}

/// 兩個檔解成一張景深圖；壞檔、尺寸不一樣是 None
pub(crate) fn open(pic: &[u8], depth: &[u8]) -> Option<Scene> {
    let mut pic = image::load_from_memory(pic).ok()?.into_rgba8();
    let depth = image::load_from_memory(depth).ok()?.into_luma8();
    if pic.dimensions() != depth.dimensions() {
        return None;
    }
    let (w, h) = pic.dimensions();
    pic.pixels_mut().for_each(|p| p.0.swap(0, 2));
    let mut scene = Scene::new(w, h, pic.into_raw(), depth.into_raw())?;
    scene.keep_label(w);
    Some(scene)
}

impl Deep {
    pub(crate) fn new(scene: Scene) -> Deep {
        Deep {
            scene,
            want: [0.; 2],
            at: [0.; 2],
            shown: None,
        }
    }

    pub(crate) fn frame(&self) -> Option<Arc<RenderImage>> {
        self.shown.clone()
    }

    /// 偏到下一步；已經到了、也畫過了就是 None（不用重畫）
    fn step(&mut self) -> Option<Arc<RenderImage>> {
        let far = (0..2).any(|i| (self.want[i] - self.at[i]).abs() > 0.004);
        if !far && self.shown.is_some() {
            return None;
        }
        for i in 0..2 {
            self.at[i] += (self.want[i] - self.at[i]) * EASE;
        }
        let (w, h) = self.scene.size();
        let mut out = vec![0; w as usize * h as usize * 4];
        self.scene.render(self.at[0], self.at[1], &mut out);
        let buf = image::RgbaImage::from_raw(w, h, out)?;
        Some(Arc::new(RenderImage::new([image::Frame::new(buf)])))
    }
}

impl Root {
    /// 這一張的開場圖現在該畫的樣子；沒有深度圖、還沒拿到是 None
    pub(crate) fn deep_now(&self, slide: &nook_core::lesson::Slide) -> Option<Arc<RenderImage>> {
        let url = slide
            .figure
            .as_ref()
            .filter(|f| f.svg.is_none())?
            .url
            .as_ref()?;
        self.classroom.deep.get(url)?.frame()
    }

    /// 滑鼠在上課頁上：照它在視窗的哪裡決定偏多少，正中間不偏
    pub(crate) fn deep_look(&mut self, p: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let all = window.viewport_size();
        let to =
            |v: Pixels, n: Pixels| (f32::from(v) / f32::from(n).max(1.) * 2. - 1.).clamp(-1., 1.);
        let want = [to(p.x, all.width), to(p.y, all.height)];
        for d in self.classroom.deep.values_mut() {
            d.want = want;
        }
        cx.notify();
    }

    /// 每次畫之前：現在這張有景深就偏到下一步，還沒到位就再約一幀；不在這堂課裡的丟掉
    pub(crate) fn deep_prepare(&mut self, window: &mut Window) {
        let c = &mut self.classroom;
        if c.deep.is_empty() {
            return;
        }
        let slides = c.seat.as_ref().map_or(&[][..], |s| &s.slides);
        let url = |x: &nook_core::lesson::Slide| x.figure.as_ref().and_then(|f| f.url.clone());
        let mine: Vec<String> = slides.iter().filter_map(url).collect();
        let now = c.seat.as_ref().and_then(|s| url(s.slide()?));
        let lost: Vec<String> = c
            .deep
            .keys()
            .filter(|u| !mine.contains(u))
            .cloned()
            .collect();
        for u in lost {
            if let Some(img) = c.deep.remove(&u).and_then(|d| d.shown) {
                let _ = window.drop_image(img);
            }
        }
        let Some(d) = now.and_then(|u| c.deep.get_mut(&u)) else {
            return;
        };
        if let Some(next) = d.step() {
            if let Some(old) = d.shown.replace(next) {
                let _ = window.drop_image(old);
            }
            window.request_animation_frame();
        }
    }
}
