//! 本機 Wiki 點了 `檔案:行號` 開的原檔（#921）：唯讀的文字，亮那幾行。內容不離開這個畫面，不當程式碼跑，也不連後端。

use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Sizable};
use gpui_kit::{
    div, prelude::*, rgb, uniform_list, AnyElement, ClipboardItem, Context, ScrollStrategy,
    SharedString, UniformListScrollHandle,
};
use nook_local::origin::Spot;

use crate::local_wiki::LocalWiki;
use crate::theme::{self, px, tx, Tokens};

pub(crate) struct Src {
    name: SharedString,
    lines: Rc<Vec<SharedString>>,
    /// 亮的那幾行（從 0 起，含兩頭）
    from: usize,
    to: usize,
    /// 頁裡寫的行號比檔案還長：檔案改過了
    past: bool,
    scroll: UniformListScrollHandle,
}

impl Src {
    pub(crate) fn new(spot: &Spot, lines: Vec<String>) -> Src {
        let last = lines.len().saturating_sub(1);
        let scroll = UniformListScrollHandle::new();
        let from = (spot.from - 1).min(last);
        scroll.scroll_to_item(from, ScrollStrategy::Center);
        Src {
            name: spot.name.clone().into(),
            from,
            to: (spot.to - 1).min(last),
            past: spot.to > last + 1,
            lines: Rc::new(lines.into_iter().map(Into::into).collect()),
            scroll,
        }
    }

    pub(crate) fn view(&self, t: &Tokens, cx: &mut Context<LocalWiki>) -> AnyElement {
        let at = if self.from == self.to {
            format!("第 {} 行", self.from + 1)
        } else {
            format!("第 {}–{} 行", self.from + 1, self.to + 1)
        };
        let (from, to, lines) = (self.from, self.to, self.lines.clone());
        let copy = self.lines.clone();
        let wide = px(18. + 8. * self.lines.len().to_string().len() as f32);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().min_w_0().truncate().child(self.name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .text_size(tx(13.))
                            .text_color(rgb(t.muted))
                            .child(at),
                    )
                    .child(
                        Button::new("local-src-copy")
                            .ghost()
                            .small()
                            .icon(Lucide::Copy)
                            .label("複製這幾行")
                            .on_click(move |_, _, cx| {
                                let s = copy.get(from..=to).unwrap_or_default().join("\n");
                                cx.write_to_clipboard(ClipboardItem::new_string(s));
                            }),
                    )
                    .child(
                        Button::new("local-src-close")
                            .small()
                            .label("回到 Wiki")
                            .on_click(cx.listener(|me, _, _, cx| me.close_src(cx))),
                    ),
            )
            .when(self.past, |d| {
                d.child(
                    div()
                        .text_size(tx(13.))
                        .text_color(rgb(t.warn))
                        .child("檔案沒有這麼多行，寫這頁之後改過了；用函式名找比較準"),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(8.))
                    .bg(rgb(t.panel))
                    .py(px(6.))
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(tx(13.))
                    .child(
                        uniform_list("local-src", lines.len(), move |range, window, _| {
                            let t = theme::tokens(window);
                            range
                                .map(|i| {
                                    let on = (from..=to).contains(&i);
                                    div()
                                        .flex()
                                        .w_full()
                                        .whitespace_nowrap()
                                        .when(on, |d| d.bg(rgb(t.sel)))
                                        .child(
                                            div()
                                                .flex_none()
                                                .w(wide)
                                                .pr(px(12.))
                                                .text_right()
                                                .text_color(rgb(if on { t.fg } else { t.muted }))
                                                .child((i + 1).to_string()),
                                        )
                                        .child(lines[i].clone())
                                })
                                .collect()
                        })
                        .size_full()
                        .track_scroll(&self.scroll),
                    ),
            )
            .into_any_element()
    }
}
