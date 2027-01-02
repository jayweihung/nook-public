//! 「這版改了什麼」（#758，學 qt-app 電腦版）：更新後第一次打開跳一個浮層，列上次打開到這版之間每一版的說明
//! （nook-core changes，CHANGES.md 編進來的）；按「知道了」、Esc 或旁邊才記成看過。設定頁「改動紀錄」看得到以前每一版的。

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, FontWeight, KeyDownEvent, Window};
use gpui_kit::{Entity, ScrollHandle, Subscription};
use nook_core::changes::{self, Version};

use crate::settings::BUILD;
use crate::theme::{px, tx, Tokens};
use crate::Root;

/// 全部與搜尋結果各用一個捲動位置。關閉時只留下全部的位置。
#[derive(Default)]
pub(crate) struct History {
    search: Option<(Entity<InputState>, Subscription)>,
    matches: Option<Vec<Version>>,
    all_scroll: ScrollHandle,
    found_scroll: ScrollHandle,
}

fn search_history(all: &[Version], query: &str) -> Option<Vec<Version>> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    let mut found = Vec::new();
    for v in all {
        if v.name().contains(&q) || v.date.contains(&q) {
            found.push(v.clone());
        } else {
            let items: Vec<_> = v
                .items
                .iter()
                .filter(|s| s.to_lowercase().contains(&q))
                .cloned()
                .collect();
            if !items.is_empty() {
                found.push(Version {
                    build: v.build,
                    date: v.date.clone(),
                    items,
                });
            }
        }
    }
    Some(found)
}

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
    pub(crate) fn open_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.whats_new = changes::history(&changes::parse_for(changes::ALL, false), now());
        if self.whats_new.is_empty() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("搜尋版號、日期或內容"));
        let sub = cx.subscribe(&input, |r, input, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev {
                r.change_history.matches = search_history(&r.whats_new, &input.read(cx).value());
                r.change_history.found_scroll.set_offset(Default::default());
                cx.notify();
            }
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        self.change_history.search = Some((input, sub));
        cx.notify();
    }

    /// 換頁、開指令面板、開 Natasha 的快捷鍵：改動紀錄開著就先收，不然新開的會藏在它後面、還拿走焦點
    pub(crate) fn above_log(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) {
        self.close_whats_new(window, cx);
        go(self, window, cx);
    }

    fn close_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.whats_new.is_empty() {
            self.whats_new.clear();
            if self.change_history.search.take().is_some() {
                window.focus(&self.focus, cx);
                self.change_history.matches = None;
            } else {
                save_seen();
            }
            cx.notify();
        }
    }

    /// 歷史有搜尋框，保留 Enter 給輸入法。
    pub(crate) fn whats_new_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.whats_new.is_empty()
            || !(ev.keystroke.key == "escape"
                || (self.change_history.search.is_none() && ev.keystroke.key == "enter"))
        {
            return false;
        }
        self.close_whats_new(window, cx);
        true
    }

    pub(crate) fn whats_new_view(
        &self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.whats_new.first()?;
        let h = &self.change_history;
        let shown = h.matches.as_deref().unwrap_or(&self.whats_new);
        let title = if h.search.is_some() {
            "改動紀錄".to_owned()
        } else {
            format!("已更新到 0.1.{}", now())
        };
        let version = |v: &Version| {
            div()
                .flex_none()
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
                            .on_click(
                                cx.listener(|r, _, window, cx| r.close_whats_new(window, cx)),
                            ),
                    ),
            )
            .when_some(h.search.as_ref(), |d, (input, _)| {
                d.child(Input::new(input).cleanable(true))
            })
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
                    .when(h.search.is_some(), |d| {
                        d.track_scroll(if h.matches.is_some() {
                            &h.found_scroll
                        } else {
                            &h.all_scroll
                        })
                    })
                    .children(shown.iter().map(version)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_end()
                    .when(h.search.is_some(), |d| {
                        let note = if shown.is_empty() {
                            "沒有符合的改動".to_owned()
                        } else if h.matches.is_some() {
                            format!("找到 {} 版", shown.len())
                        } else {
                            format!("共 {} 版", shown.len())
                        };
                        d.child(
                            div()
                                .flex_1()
                                .text_size(tx(13.))
                                .text_color(rgb(t.muted))
                                .child(note),
                        )
                    })
                    .child(
                        Button::new("whatsnew-ok")
                            .primary()
                            .label("知道了")
                            .on_click(
                                cx.listener(|r, _, window, cx| r.close_whats_new(window, cx)),
                            ),
                    ),
            );
        Some(
            crate::ui::scrim(
                "whatsnew-scrim",
                cx.listener(|r, _, window, cx| r.close_whats_new(window, cx)),
            )
            .child(panel)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn 歷史搜尋保留標題和相符項目_清除回全表() {
        let all = super::changes::parse_for("## 0.1.42（2027-01-02）\n- 手機：Wiki\n- WiKi 連結\n- 新書\n## 0.1.41（2027-01-01）\n- 舊書", false);
        assert_eq!(all.len(), 2);
        let find = |q| super::search_history(&all, q);
        assert_eq!(find("  wiki  ").unwrap()[0].items, ["WiKi 連結"]);
        assert_eq!(find("0.1.42").unwrap(), all[..1]);
        assert_eq!(find("2027-01-01").unwrap(), all[1..]);
        assert_eq!(find("書").unwrap().len(), 2);
        assert!(find("手機").unwrap().is_empty());
        assert!(find("  ").is_none());
    }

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
