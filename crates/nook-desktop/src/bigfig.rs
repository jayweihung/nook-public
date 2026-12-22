//! 頁裡的圖點一下放大看：蓋滿內容區，按一下或 Esc 關。家裡的 Wiki、這台電腦的 Wiki、本機 Natasha 共用（wiki::Body）。

use std::sync::Arc;

use gpui_kit::{div, img, prelude::*, AnyElement, App, Global, Image, KeyDownEvent, ObjectFit};

use crate::theme::px;

/// 正在放大看的那張；None 是沒開
#[derive(Default)]
pub(crate) struct BigFig(pub(crate) Option<Arc<Image>>);

impl Global for BigFig {}

/// Esc 關掉；吃掉這個鍵回 true
pub(crate) fn key(ev: &KeyDownEvent, cx: &mut App) -> bool {
    let open = ev.keystroke.key == "escape" && shown(cx).is_some();
    if open {
        cx.set_global(BigFig(None));
    }
    open
}

fn shown(cx: &App) -> Option<Arc<Image>> {
    cx.try_global::<BigFig>()?.0.clone()
}

pub(crate) fn view(cx: &App) -> Option<AnyElement> {
    let fig = shown(cx)?;
    Some(
        div()
            .id("big-fig")
            .absolute()
            .inset_0()
            .occlude()
            .p(px(24.))
            .bg(gpui_kit::black().opacity(0.6))
            .cursor_pointer()
            .on_click(|_, _, cx| cx.set_global(BigFig(None)))
            .child(img(fig).size_full().object_fit(ObjectFit::Contain))
            .into_any_element(),
    )
}
