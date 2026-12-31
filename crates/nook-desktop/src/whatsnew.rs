//! 「這版改了什麼」（#758，學 qt-app 電腦版）：更新後第一次打開跳一個浮層，列上次打開到這版之間每一版的說明
//! （nook-core changes，CHANGES.md 編進來的）；按「知道了」、Esc 或旁邊才記成看過。設定頁「改動紀錄」看得到以前每一版的。

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, FontWeight, KeyDownEvent, Window};
use nook_core::changes::{self, Version};

use crate::settings::BUILD;
use crate::theme::{px, tx, Tokens};
use crate::Root;

fn now() -> u32 {
    BUILD.parse().unwrap_or(0)
}

/// 上次打開的版本記在這台：書的快取資料夾旁邊的 seen-version（同 wiki.json）；登出不刪
fn seen_file() -> Option<PathBuf> {
    Some(
        nook_core::cache::default_dir()
            .ok()?
            .parent()?
            .join("seen-version"),
    )
}

// 寫不進去只是下次再跳一次，不擋畫面
fn save_seen() {
    if let Some(p) = seen_file() {
        let tmp = p.with_extension("part");
        if std::fs::write(&tmp, now().to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, p);
        }
    }
}

/// 開 App 時：要列的版本（空的就順手記成看過）。`used_before` 是登入過（有存金鑰）
pub(crate) fn on_start(used_before: bool) -> Vec<Version> {
    let seen = seen_file()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| s.trim().parse().ok());
    let list = changes::whats_new(
        &changes::parse_for(changes::ALL, false),
        seen,
        used_before,
        now(),
    );
    if list.is_empty() {
        save_seen();
    }
    list
}

impl Root {
    /// 設定頁「改動紀錄」：這版以前的每一版
    pub(crate) fn open_whats_new(&mut self, cx: &mut Context<Self>) {
        self.whats_new = changes::history(&changes::parse_for(changes::ALL, false), now());
        self.whats_new_asked = true;
        cx.notify();
    }

    pub(crate) fn close_whats_new(&mut self, cx: &mut Context<Self>) {
        if !self.whats_new.is_empty() {
            self.whats_new.clear();
            self.whats_new_asked = false;
            save_seen();
            cx.notify();
        }
    }

    /// Esc、Enter 關（輸入框之前先攔）
    pub(crate) fn whats_new_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.whats_new.is_empty() || !matches!(ev.keystroke.key.as_str(), "escape" | "enter") {
            return false;
        }
        self.close_whats_new(cx);
        true
    }

    pub(crate) fn whats_new_view(
        &self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.whats_new.first()?;
        let title = if self.whats_new_asked {
            "改動紀錄".to_owned()
        } else {
            format!("已更新到 0.1.{}", now())
        };
        let version = |v: &Version| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(format!("{}・{}", v.name(), v.date)),
                )
                .children(v.items.iter().map(|s| {
                    div()
                        .flex()
                        .gap(px(8.))
                        .line_height(tx(21.))
                        .child(
                            div()
                                .text_color(rgb(t.accent))
                                .child(crate::ui::unpicked("•")),
                        )
                        .child(div().flex_1().min_w_0().child(s.clone()))
                }))
        };
        let panel = div()
            .id("whatsnew-panel")
            .absolute()
            .top(px(64.))
            .left_0()
            .right_0()
            .mx_auto()
            .w(px(520.))
            .max_w(window.viewport_size().width - px(32.))
            .max_h(window.viewport_size().height * 0.8)
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(18.))
            .bg(rgb(t.card))
            .rounded(px(crate::ui::CARD_R))
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(tx(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        Button::new("whatsnew-close")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip("關閉")
                            .accessibility_label("關閉")
                            .on_click(cx.listener(|r, _, _, cx| r.close_whats_new(cx))),
                    ),
            )
            // 只捲中間：好幾版一起列時，「知道了」不會被擠到下面看不到
            .child(
                div()
                    .id("whatsnew-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .children(self.whats_new.iter().map(version)),
            )
            .child(
                div().flex().justify_end().child(
                    Button::new("whatsnew-ok")
                        .primary()
                        .label("知道了")
                        .on_click(cx.listener(|r, _, _, cx| r.close_whats_new(cx))),
                ),
            );
        Some(
            crate::ui::scrim(
                "whatsnew-scrim",
                cx.listener(|r, _, _, cx| r.close_whats_new(cx)),
            )
            .child(panel)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    /// 只給手機的寫成「手機上課：」這種，changes 認不得，電腦版會照樣列出來
    #[test]
    fn 只給手機的電腦版不列() {
        for v in nook_core::changes::parse_for(nook_core::changes::ALL, false) {
            for s in &v.items {
                assert!(
                    !s.starts_with("手機"),
                    "{}：開頭改成「手機：」：{s}",
                    v.name()
                );
            }
        }
    }
}
