//! 頁裡的圖點一下放大看：蓋滿內容區，按一下或 Esc 關。家裡的 Wiki、這台電腦的 Wiki、本機 Natasha 共用（wiki::Body）。

use std::sync::Arc;

use gpui_kit::{
    div, img, prelude::*, rgb, AnyElement, App, Global, Image, KeyDownEvent, ObjectFit,
};

use crate::theme::px;
use crate::ui::CARD_R;

/// 正在放大看的那張；None 是沒開。第二個：沒有底的圖墊什麼色才看得清楚（粉筆色的墊黑板色、去背的貼圖墊淺色）
#[derive(Default)]
pub(crate) struct BigFig(pub(crate) Option<Arc<Image>>, pub(crate) Option<u32>);

impl Global for BigFig {}

/// Esc 關掉；吃掉這個鍵回 true
pub(crate) fn key(ev: &KeyDownEvent, cx: &mut App) -> bool {
    let open = ev.keystroke.key == "escape" && shown(cx).is_some();
    if open {
        cx.set_global(BigFig::default());
    }
    open
}

fn shown(cx: &App) -> Option<Arc<Image>> {
    cx.try_global::<BigFig>()?.0.clone()
}

pub(crate) fn view(cx: &App) -> Option<AnyElement> {
    let fig = shown(cx)?;
    let under = cx.global::<BigFig>().1;
    Some(
        div()
            .id("big-fig")
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui_kit::black().opacity(0.6))
            .cursor_pointer()
            .on_click(|_, _, cx| cx.set_global(BigFig::default()))
            .when_some(under, |d, c| {
                let back = div().absolute().inset(px(24.));
                d.child(back.bg(rgb(c)).rounded(px(CARD_R)))
            })
            // 外面這層先定好多大：直接放的話 gpui 照圖的寬算高，直的圖（書頁）下半截會跑出畫面
            .child(
                (div()
                    .absolute()
                    .inset(px(if under.is_some() { 40. } else { 24. })))
                .child((img(fig).absolute().size_full()).object_fit(ObjectFit::Contain)),
            )
            .into_any_element(),
    )
}
