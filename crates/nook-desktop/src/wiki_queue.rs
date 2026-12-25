//! 「整理名單」：蓋在書庫、影音上的一塊，看正在整理哪一件、誰在排、最近完成的，還沒開始的可以取消。
//! 名單和句子在 nook_core::wiki_queue；標題列的鈕叫 [`Root::open_wiki_queue`]。

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::{
    div, prelude::*, rgb, AnyElement, Context, FontWeight, KeyDownEvent, SharedString, Window,
};
use nook_core::api::ApiError;
use nook_core::wiki_queue::{cancel_error, Queue, Row, IDLE_MS};

use crate::theme::{px, tx, Tokens};
use crate::{Root, Section};

/// 每開一次加一：關掉再開後，舊的那圈就停
static OPENS: AtomicU64 = AtomicU64::new(0);

pub(crate) struct WikiQueue {
    open: u64,
    /// 影音那份；不然是書那份
    video: bool,
    list: Option<Queue>,
    /// 拿不到名單、取消沒成功
    note: Option<SharedString>,
    /// 正在取消的
    busy: HashSet<i64>,
}

/// 標題列的「整理名單」（書庫、影音各一顆）
pub(crate) fn button(video: bool, cx: &mut Context<Root>) -> Button {
    Button::new("wiki-queue")
        .ghost()
        .small()
        .icon(Icon::new(Lucide::ListChecks))
        .label("整理名單")
        .tooltip("正在整理進 Wiki 的、誰在排隊；還沒開始的可以取消")
        .on_click(cx.listener(move |r, _, _, cx| r.open_wiki_queue(video, cx)))
}

impl Root {
    pub(crate) fn open_wiki_queue(&mut self, video: bool, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let open = OPENS.fetch_add(1, Ordering::Relaxed);
        self.wiki_queue = Some(WikiQueue {
            open,
            video,
            list: None,
            note: None,
            busy: HashSet::new(),
        });
        self.wait("queue", cx);
        cx.notify();
        // 開著就一直重拿；關掉、換金鑰就停
        cx.spawn(async move |this, cx| loop {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.wiki_queue(video) })
                .await;
            let next = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return None;
                }
                let s = r.wiki_queue.as_mut().filter(|s| s.open == open)?;
                match got {
                    Ok(q) => {
                        // 取消沒成功的那句留著，上次拿不到名單的才清
                        if s.list.is_none() {
                            s.note = None;
                        }
                        s.list = Some(q);
                    }
                    Err(ApiError::Unauthorized) => {
                        r.wiki_queue = None;
                        r.expired();
                        cx.notify();
                        return None;
                    }
                    // 已經有名單的留著舊的
                    Err(e) if s.list.is_none() => s.note = Some(format!("拿不到名單：{e}").into()),
                    Err(_) => {}
                }
                cx.notify();
                Some(s.list.as_ref().map_or(IDLE_MS, Queue::poll_ms))
            });
            let Ok(Some(ms)) = next else { return };
            cx.background_executor()
                .timer(Duration::from_millis(ms))
                .await;
            // 等的時候關掉了就不要再打一次
            let still = this.update(cx, |r, _| {
                r.same_api(&api) && r.wiki_queue.as_ref().is_some_and(|s| s.open == open)
            });
            if !matches!(still, Ok(true)) {
                return;
            }
        })
        .detach();
    }

    pub(crate) fn close_wiki_queue(&mut self, cx: &mut Context<Self>) {
        self.wiki_queue = None;
        cx.notify();
    }

    /// Esc 關
    pub(crate) fn wiki_queue_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let open = ev.keystroke.key == "escape" && self.wiki_queue.is_some();
        if open {
            self.close_wiki_queue(cx);
        }
        open
    }

    fn cancel_wiki(&mut self, id: i64, cx: &mut Context<Self>) {
        let (Some(api), Some(s)) = (self.api.clone(), self.wiki_queue.as_mut()) else {
            return;
        };
        if !s.busy.insert(id) {
            return;
        }
        s.note = None;
        let video = s.video;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            // 取消完順便重拿：後面的順序、最上面那句都跟著變
            let (got, list) = cx
                .background_executor()
                .spawn(async move { (a.wiki_cancel(id), a.wiki_queue(video)) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                if matches!(got, Err(ApiError::Unauthorized)) {
                    r.wiki_queue = None;
                    r.expired();
                    cx.notify();
                    return;
                }
                // 中途關掉重開過的那份自己會拿；同一種的照樣更新
                if let Some(s) = r.wiki_queue.as_mut().filter(|s| s.video == video) {
                    s.busy.remove(&id);
                    match list {
                        Ok(q) => s.list = Some(q),
                        // 沒重拿到：取消掉的先拿走
                        Err(_) if got.is_ok() => {
                            if let Some(q) = s.list.as_mut() {
                                q.waiting.retain(|w| w.id != id);
                            }
                        }
                        Err(_) => {}
                    }
                    s.note = got.as_ref().err().map(|e| cancel_error(e).into());
                }
                // 卡片上的「W 排隊」要跟著拿掉
                if got.is_ok() {
                    if video {
                        r.refresh_list(cx);
                    } else {
                        r.refresh_shelf(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn wiki_queue_row(
        &self,
        n: Option<usize>,
        row: &Row,
        busy: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id;
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(6.))
            .children(n.map(|n| {
                div()
                    .flex_none()
                    .w(px(24.))
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(format!("{n}."))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().w_full().truncate().child(row.name.clone()))
                    .when(!row.sub.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .text_size(tx(12.))
                                .text_color(rgb(if row.bad { t.warn } else { t.muted }))
                                .child(row.sub.clone()),
                        )
                    })
                    .children(row.pct.map(|p| {
                        div()
                            .mt(px(4.))
                            .h(px(3.))
                            .w_full()
                            .rounded(px(2.))
                            .bg(rgb(t.line))
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui_kit::relative(f32::from(p) / 100.))
                                    .rounded(px(2.))
                                    .bg(rgb(t.accent)),
                            )
                    })),
            )
            .when(n.is_some(), |d| {
                d.child(
                    Button::new(SharedString::from(format!("wiki-cancel-{id}")))
                        .secondary()
                        .small()
                        .label(if busy { "取消中" } else { "取消" })
                        .disabled(busy)
                        .on_click(cx.listener(move |r, _, _, cx| r.cancel_wiki(id, cx))),
                )
            })
            .children(row.page.clone().map(|page| {
                Button::new(SharedString::from(format!("wiki-page-{id}")))
                    .secondary()
                    .small()
                    .label("Wiki 頁")
                    .on_click(cx.listener(move |r, _, _, cx| {
                        r.wiki_queue = None;
                        r.open_wiki(page.clone(), true, cx);
                        r.go(Section::Wiki, cx);
                    }))
            }))
            .into_any_element()
    }

    /// 蓋在上面的那塊（含暗幕，點暗幕關掉）；沒開回 None
    pub(crate) fn wiki_queue_view(
        &mut self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let s = self.wiki_queue.as_ref()?;
        let group = |title: String, rows: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(title),
                )
                .children(rows)
        };
        let mut parts: Vec<AnyElement> = Vec::new();
        if let Some(q) = &s.list {
            parts.push(
                div()
                    .w_full()
                    .line_height(tx(21.))
                    .child(q.line.clone())
                    .into_any_element(),
            );
            let mut add = |title: String, rows: &[Row], number: bool, cx: &mut Context<Self>| {
                if rows.is_empty() {
                    return;
                }
                let rows = (rows.iter().enumerate())
                    .map(|(i, r)| {
                        let n = number.then_some(i + 1);
                        self.wiki_queue_row(n, r, s.busy.contains(&r.id), t, cx)
                    })
                    .collect();
                parts.push(group(title, rows).into_any_element());
            };
            add("已經開始的".into(), &q.running, false, cx);
            add(format!("排隊 {}", q.waiting.len()), &q.waiting, true, cx);
            add("最近完成".into(), &q.finished, false, cx);
        } else if s.note.is_none() {
            let video = s.video;
            let late = self.late("queue", t, cx, move |r, cx| r.open_wiki_queue(video, cx));
            parts.push(
                late.unwrap_or_else(|| div().text_color(rgb(t.muted)).child("載入中…"))
                    .into_any_element(),
            );
        }
        let title = if s.video {
            "影音整理名單"
        } else {
            "書的整理名單"
        };

        let panel = div()
            .id("wiki-queue-panel")
            .absolute()
            .top(px(48.))
            .left_0()
            .right_0()
            .mx_auto()
            .w(px(600.))
            .max_w(window.viewport_size().width - px(32.))
            .max_h(window.viewport_size().height * 0.8)
            .overflow_y_scroll()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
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
                        Button::new("wiki-queue-close")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip("關閉")
                            .accessibility_label("關閉")
                            .on_click(cx.listener(|r, _, _, cx| r.close_wiki_queue(cx))),
                    ),
            )
            .children(s.note.clone().map(|n| {
                div()
                    .w_full()
                    .text_size(tx(13.))
                    .text_color(rgb(t.warn))
                    .child(n)
            }))
            .children(parts);

        Some(
            div()
                .id("wiki-queue-scrim")
                .absolute()
                .inset_0()
                .bg(gpui_kit::black().opacity(0.3))
                .on_click(cx.listener(|r, _, _, cx| r.close_wiki_queue(cx)))
                .child(panel)
                .into_any_element(),
        )
    }
}
