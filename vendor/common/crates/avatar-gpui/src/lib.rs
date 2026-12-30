//! 右下角的人物（從 Nook 桌面版 stage.rs 的 `corner` 來）：去背的上半身站在輸入列後面，沒有框，背後一圈主色的光淡到邊緣就沒了。
//! 要多大、什麼顏色、什麼時候畫由 App 決定；畫每一幀的是 `common_avatar::stage::Stage`。

use std::sync::Arc;

use common_avatar::stage::Shot;
use gpui_kit::{
    div, img, point, prelude::*, px, BoxShadow, Div, Hsla, ImageSource, RenderImage, SharedString,
};

/// 圖的高是框高的幾倍：只露頭和肩膀，框很小，臉要夠大才看得出表情
pub const ZOOM: f32 = 2.3;

/// `Stage` 開 `bgra` 畫好的一幀 → GPUI 的圖。換掉的舊圖要 `Window::drop_image`，不然佔著顯示記憶體
pub fn picture(s: Shot) -> Option<Arc<RenderImage>> {
    let px = image::RgbaImage::from_raw(s.w, s.h, s.px)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(px)])))
}

/// 框寬 `w`、高 `h`（點）。`loud`（0..1）越大光越亮，不出聲是 0；還沒畫好是圓裡一個字 `name`
pub fn corner(
    shot: Option<Arc<RenderImage>>,
    name: impl Into<SharedString>,
    loud: f32,
    size: (f32, f32),
    accent: Hsla,
) -> Div {
    corner_reach(shot, name, loud, size, 0., accent)
}

/// [`corner`] 加一段往左多露的寬（她抬手指左邊的內容時手伸出框外）：佔的位置、人物的大小和位置都不變，
/// 多出來的蓋在左邊的東西上，透明的地方看得穿
pub fn corner_reach(
    shot: Option<Arc<RenderImage>>,
    name: impl Into<SharedString>,
    loud: f32,
    (w, h): (f32, f32),
    reach: f32,
    accent: Hsla,
) -> Div {
    let at = |size: f32| {
        div()
            .absolute()
            .top(px((h - size) / 2.))
            .left(px((w - size) / 2.))
            .size(px(size))
            .rounded_full()
    };
    let base = div()
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .overflow_hidden()
        .child(at(w * 0.3).shadow(vec![BoxShadow {
            color: accent.opacity(0.2 + 0.2 * loud),
            offset: point(px(0.), px(0.)),
            blur_radius: px(w * 0.3),
            spread_radius: px(0.),
            inset: false,
        }]));
    let Some(f) = shot else {
        return base.child(
            at(w * 0.45)
                .flex()
                .items_center()
                .justify_center()
                .bg(accent.opacity(0.14))
                .text_color(accent)
                .text_size(px(w * 0.18))
                .child(name.into()),
        );
    };
    let fh = h * ZOOM;
    let fw = fh * 2. / 3.;
    let picture = img(ImageSource::Render(f))
        .absolute()
        .top_0()
        .left(px((w - fw) / 2. + reach))
        .w(px(fw))
        .h(px(fh));
    if reach <= 0. {
        return base.child(picture);
    }
    // 往左長出去的那層自己裁；光暈照舊在原本的框裡
    div()
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .child(base)
        .child(
            div()
                .absolute()
                .top_0()
                .left(px(-reach))
                .w(px(w + reach))
                .h(px(h))
                .overflow_hidden()
                .child(picture),
        )
}
