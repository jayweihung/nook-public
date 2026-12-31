//! 課文裡寫成 `$…$` 的公式（#1498）：切法在 nook_core::math，畫法同 Wiki、回答。
//! 字級、粗細、顏色跟著外面那層；沒有公式的就是一般字。

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use gpui_kit::component::text::TextView;
use gpui_kit::*;

use crate::wiki::Maths;

/// 一段課文
pub(crate) fn said(s: &str) -> AnyElement {
    match s.contains('$') {
        true => Said(s.to_owned().into()).into_any_element(),
        false => s.to_owned().into_any_element(),
    }
}

#[derive(IntoElement)]
struct Said(SharedString);

impl RenderOnce for Said {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = window.text_style();
        let size = f32::from(style.font_size.to_pixels(window.rem_size()));
        let c = style.color.to_rgb();
        let hex = |x: f32| (x * 255.).round() as u8;
        let color = format!("#{:02x}{:02x}{:02x}", hex(c.r), hex(c.g), hex(c.b));
        // 字級、顏色也算進去：同一段字兩種樣子各留一份圖，不輪流重畫
        let mut h = DefaultHasher::new();
        (&self.0, size.to_bits(), &color).hash(&mut h);
        let id = ("said", h.finish());
        // 排一次就留著：每一格畫面都會來
        let laid = window.use_keyed_state(id, cx, |_, _| {
            nook_core::math::plain(&self.0).map(|(md, m)| (SharedString::from(md), Maths::new(m)))
        });
        let Some((md, maths)) = laid.read(cx).clone() else {
            return self.0.into_any_element();
        };
        TextView::markdown(id, md)
            .selectable(true)
            .image_source(move |url| match maths.at(url, size, &color) {
                Some(m) => ImageSource::Image(m),
                None => ImageSource::Custom(Arc::new(|_, _| None)),
            })
            .into_any_element()
    }
}
