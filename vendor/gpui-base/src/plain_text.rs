//! NOOK: 一般文字（`div().child("…")`）預設就能反白、複製（任務 1492）。
//!
//! 掛鉤裝在 `vendor/gpui`：每畫一段字叫一次 [`paint`]，這裡替它登記成選字的一段，跟
//! [`crate::SelectableText`]、`TextView` 混在一起照畫面順序選。按鈕上的字不會叫到這裡。
//! 被「…」截掉的字：選到「…」就貼出原本整句剩下的部分，沒選到就照看到的貼。

use std::{cell::RefCell, collections::HashMap, ops::Range};

use gpui::{
    App, Bounds, ElementId, GlobalElementId, Hitbox, Pixels, SharedString, Subscription,
    TextLayout, Window, WindowId,
};

use crate::{
    SelectableText, TextSelectionHandle, TextSelectionRegistration, TextSelectionRun,
};

/// 一段字跨畫面留著的東西。
struct Kept {
    handle: TextSelectionHandle,
    _refresh: Subscription,
}

thread_local! {
    /// 這一幀裡，同一個上層已經畫了幾段字：拿來當那段字的編號。
    static COUNT: RefCell<HashMap<(WindowId, GlobalElementId), u64>> = RefCell::default();
}

/// 開 App 時裝一次。
pub(crate) fn init() {
    gpui::set_plain_text_hook(Some(paint));
}

/// 每一幀開始畫之前叫。
pub(crate) fn begin_frame(window: &Window) {
    let id = window.window_handle().window_id();
    COUNT.with_borrow_mut(|count| count.retain(|(window, _), _| *window != id));
}

fn paint(
    hitbox: &Hitbox,
    text: &SharedString,
    layout: &TextLayout,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if !crate::text_selection::has_layer(window, cx) {
        return;
    }
    let window_id = window.window_handle().window_id();
    let ordinal = window.with_global_id("plain-text".into(), |parent, _| {
        COUNT.with_borrow_mut(|count| {
            let next = count.entry((window_id, parent.clone())).or_default();
            *next += 1;
            *next
        })
    });
    window.with_global_id(ElementId::NamedInteger("plain-text".into(), ordinal), |id, window| {
        let handle = window.with_element_state(id, |kept: Option<Kept>, window| {
            let kept = kept.unwrap_or_else(|| {
                let handle = TextSelectionHandle::new(String::new(), cx);
                let refresh = handle.refresh_window_on_change(window, cx);
                Kept {
                    handle,
                    _refresh: refresh,
                }
            });
            (kept.handle.clone(), kept)
        });
        let registration = TextSelectionRegistration::new(hitbox.clone(), bounds)
            .with_text_bounds(vec![bounds])
            .with_rendered_element(&handle, window, cx)
            .in_paint_order();
        handle.register(registration, window, cx);

        let shown = shown(text, layout);
        let before = handle.projected_copy_text(cx);
        let projection = handle.update_runs(
            &[TextSelectionRun::new(shown.clone(), layout.clone(), bounds)],
            cx,
        );
        let range = projection.ranges().first().cloned().flatten();
        if let Some(range) = &range
            && shown != *text
        {
            handle.set_projected_copy_text(original(text, &shown, range.clone()), cx);
        }
        if before != handle.projected_copy_text(cx) {
            window.refresh();
        }
        if let Some(range) = range {
            let color = crate::Theme::global(cx).tokens.colors.selection;
            SelectableText::paint_selection(layout, range, color, window);
        }
    });
}

/// 畫面上真的畫出來的字：沒截斷就是原本那段。
fn shown(text: &SharedString, layout: &TextLayout) -> SharedString {
    if layout.len() == text.len() {
        return text.clone();
    }
    layout.text().into()
}

/// 截過的字要貼出什麼：碰到「…」就給原文剩下的全部。
fn original(text: &str, shown: &str, range: Range<usize>) -> String {
    let kept = text
        .char_indices()
        .zip(shown.chars())
        .find(|((_, a), b)| a != b)
        .map_or(text.len().min(shown.len()), |((at, _), _)| at);
    if range.end > kept {
        text[range.start.min(kept)..].to_string()
    } else {
        text[range].to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::original;

    #[test]
    fn 截掉的字選到點點點就貼整句() {
        let (text, shown) = ("Kuphaldt 電路六冊", "Kuphaldt 電…");
        assert_eq!(original(text, shown, 0..shown.len()), text);
        assert_eq!(original(text, shown, 0..8), "Kuphaldt");
        assert_eq!(original(text, shown, 9..shown.len()), "電路六冊");
        // 只選到「…」本身
        assert_eq!(original(text, shown, 12..shown.len()), "路六冊");
    }
}
