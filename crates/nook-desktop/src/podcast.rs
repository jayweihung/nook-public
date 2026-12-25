//! 播客來源設定（#541，網頁影音頁齒輪的 PodcastSourcesDialog）：蓋在畫面上的一塊，開關、每次抓幾集；
//! 新增、刪除、立刻收集不開給 App，放「到網頁管理」。API 和狀態文字在 nook_core::podcast；影音頁的齒輪叫 [`Root::open_podcasts`]。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::{
    div, prelude::*, rgb, AnyElement, Context, Entity, FontWeight, SharedString, Subscription,
    Window,
};
use nook_core::api::{ApiError, Client};
use nook_core::media::WEB_PAGE;
use nook_core::podcast::{self, Source, SourceEdit, Tone};

use crate::theme::{px, tx, Tokens};
use crate::{late, ui, Root};

enum List {
    Loading,
    Ready(Vec<Source>),
    Failed(String),
}

/// 每開一次浮層加一：關掉再開後，舊浮層送出的寫入回來就丟掉
static OPENS: AtomicU64 = AtomicU64::new(0);

pub(crate) struct Podcasts {
    /// 第幾次開的（[`OPENS`]）
    open: u64,
    list: List,
    /// 每拿一次清單加一；晚回來的舊清單丟掉
    seq: u64,
    /// 每個來源的集數輸入框；清單重拿就丟掉重建（值跟著後端）
    limits: HashMap<i64, (Entity<InputState>, Subscription)>,
    /// 沒改成的原因，蓋過上次收集的狀態
    notices: HashMap<i64, String>,
}

impl Root {
    /// 影音頁的齒輪：打開播客來源設定，每次開都重拿（管理資料要看現在的）
    pub(crate) fn open_podcasts(&mut self, cx: &mut Context<Self>) {
        if self.api.is_none() {
            return;
        }
        self.podcasts = Some(Podcasts {
            open: OPENS.fetch_add(1, Ordering::Relaxed),
            list: List::Loading,
            seq: 0,
            limits: HashMap::new(),
            notices: HashMap::new(),
        });
        self.load_podcasts(cx);
        cx.notify();
    }

    pub(crate) fn close_podcasts(&mut self, cx: &mut Context<Self>) {
        self.podcasts = None;
        cx.notify();
    }

    /// 背景請求回來時：換過金鑰或浮層重開過就丟掉；金鑰失效（401）關掉浮層回登入，不然人會一直按「稍後再試」
    fn podcast_reply(
        &mut self,
        api: &Arc<Client>,
        open: u64,
        unauthorized: bool,
        cx: &mut Context<Self>,
    ) -> Option<&mut Podcasts> {
        if !self.same_api(api) {
            return None;
        }
        if unauthorized {
            self.podcasts = None;
            self.expired();
            cx.notify();
            return None;
        }
        self.podcasts.as_mut().filter(|p| p.open == open)
    }

    /// 現在開著的浮層是第幾次開的（送背景請求前記下）
    fn podcast_open(&self) -> Option<u64> {
        self.podcasts.as_ref().map(|p| p.open)
    }

    fn load_podcasts(&mut self, cx: &mut Context<Self>) {
        self.wait("pod", cx);
        let (Some(api), Some(p)) = (self.api.clone(), self.podcasts.as_mut()) else {
            return;
        };
        p.seq += 1;
        let (seq, open) = (p.seq, p.open);
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.podcast_sources() })
                .await;
            let _ = this.update(cx, |r, cx| {
                let out = matches!(got, Err(ApiError::Unauthorized));
                let Some(p) = r
                    .podcast_reply(&api, open, out, cx)
                    .filter(|p| p.seq == seq)
                else {
                    return;
                };
                p.limits.clear();
                p.list = match got {
                    Ok(v) => List::Ready(v),
                    Err(e) => List::Failed(format!("拿不到播客來源：{e}")),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// 背景改一個來源；成功重拿清單，失敗把原因寫在那個來源那行
    fn podcast_edit(&mut self, id: i64, edit: SourceEdit, cx: &mut Context<Self>) {
        let (Some(api), Some(open)) = (self.api.clone(), self.podcast_open()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.podcast_edit(id, &edit) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let out = matches!(got, Err(ApiError::Unauthorized));
                let Some(p) = r.podcast_reply(&api, open, out, cx) else {
                    return;
                };
                match got {
                    Ok(()) => {
                        p.notices.remove(&id);
                        r.load_podcasts(cx);
                    }
                    Err(e) => {
                        p.notices.insert(id, podcast::describe_failure(&e));
                        // 集數沒改成：輸入框彈回原值
                        p.limits.remove(&id);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn podcast_toggle(&mut self, id: i64, on: bool, cx: &mut Context<Self>) {
        let edit = SourceEdit {
            enabled: Some(on),
            ..Default::default()
        };
        self.podcast_edit(id, edit, cx);
    }

    /// 集數輸入框離開焦點或按 Enter：整數、1–30（podcast::MAX_LIMIT）、有變才送；不然彈回原值
    fn podcast_commit_limit(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(p) = self.podcasts.as_mut() else {
            return;
        };
        let List::Ready(list) = &p.list else { return };
        let Some(cur) = list.iter().find(|s| s.id == id).map(|s| s.episode_limit) else {
            return;
        };
        let draft = p
            .limits
            .get(&id)
            .map(|(q, _)| q.read(cx).value().to_string())
            .unwrap_or_default();
        let Some(n) = podcast::parse_limit(&draft, cur) else {
            p.limits.remove(&id);
            cx.notify();
            return;
        };
        let edit = SourceEdit {
            episode_limit: Some(n),
            ..Default::default()
        };
        self.podcast_edit(id, edit, cx);
    }

    fn podcast_limit_input(
        &mut self,
        s: &Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<InputState>> {
        let p = self.podcasts.as_mut()?;
        if let Some((q, _)) = p.limits.get(&s.id) {
            return Some(q.clone());
        }
        let id = s.id;
        let v = s.episode_limit.to_string();
        let q = cx.new(|cx| {
            let mut st = InputState::new(window, cx);
            st.set_value(v, window, cx);
            st
        });
        let sub = cx.subscribe_in(&q, window, move |r, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                r.podcast_commit_limit(id, cx);
            }
        });
        let p = self.podcasts.as_mut()?;
        p.limits.insert(id, (q.clone(), sub));
        Some(q)
    }

    /// 蓋在畫面上的那塊（含後面的暗幕，點暗幕關掉）；沒開回 None
    pub(crate) fn podcasts_view(
        &mut self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sources: Vec<Source> = match &self.podcasts.as_ref()?.list {
            List::Ready(v) => v.clone(),
            _ => Vec::new(),
        };
        let limits: Vec<Option<Entity<InputState>>> = sources
            .iter()
            .map(|s| self.podcast_limit_input(s, window, cx))
            .collect();
        let p = self.podcasts.as_ref()?;
        let small = |s: SharedString| div().text_size(tx(12.)).child(s);

        let list = match &p.list {
            List::Loading => match self.late("pod", t, cx, Self::load_podcasts) {
                Some(d) => d.text_size(tx(12.)).into_any_element(),
                None => small("載入中…".into())
                    .text_color(rgb(t.muted))
                    .into_any_element(),
            },
            List::Failed(e) => div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(8.))
                .child(ui::alert(e.clone(), t))
                .child(late::retry("pod", cx, Self::load_podcasts))
                .into_any_element(),
            List::Ready(_) if sources.is_empty() => small("還沒有來源，到網頁加第一個".into())
                .py(px(16.))
                .text_color(rgb(t.muted))
                .into_any_element(),
            List::Ready(_) => div()
                .flex()
                .flex_col()
                .children(sources.iter().zip(limits).map(|(s, limit)| {
                    let id = s.id;
                    let (line, tone) = match p.notices.get(&id) {
                        Some(e) => (e.clone(), Tone::Error),
                        None => podcast::describe_last_run(s),
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .py(px(8.))
                        .child(
                            Switch::new(("podcast-on", id as u64))
                                .checked(s.enabled)
                                .accessibility_label(format!("啟用 {}", s.name))
                                .on_click(cx.listener(move |r, on: &bool, _, cx| {
                                    r.podcast_toggle(id, *on, cx)
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .items_baseline()
                                        .gap(px(6.))
                                        .child(div().truncate().child(s.name.clone()))
                                        .when(s.has_ads, |d| {
                                            d.child(
                                                div()
                                                    .text_size(tx(12.))
                                                    .text_color(rgb(t.muted))
                                                    .child("含廣告"),
                                            )
                                        }),
                                )
                                .child(small(line.into()).truncate().text_color(rgb(
                                    if tone == Tone::Error { t.warn } else { t.muted },
                                ))),
                        )
                        .children(limit.map(|q| {
                            (div().flex().items_center().gap(px(6.)))
                                .child(small("每次".into()).text_color(rgb(t.muted)))
                                .child(div().w(px(48.)).child(Input::new(&q).small()))
                                .child(small("集".into()).text_color(rgb(t.muted)))
                        }))
                }))
                .into_any_element(),
        };

        let panel = div()
            .id("podcast-panel")
            .absolute()
            .top(px(48.))
            .left_0()
            .right_0()
            .mx_auto()
            .w(px(560.))
            .max_h(window.viewport_size().height * 0.8)
            .overflow_y_scroll()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .bg(rgb(t.card))
            .rounded(px(crate::ui::CARD_R))
            .shadow_lg()
            // 點面板裡面不要關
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
                            .child("播客來源"),
                    )
                    .child(
                        Button::new("podcast-close")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip("關閉")
                            .accessibility_label("關閉")
                            .on_click(cx.listener(|r, _, _, cx| r.close_podcasts(cx))),
                    ),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        small(podcast::FOOTNOTE.into())
                            .flex_1()
                            .min_w_0()
                            .line_height(tx(19.))
                            .text_color(rgb(t.muted)),
                    )
                    .child(
                        Button::new("podcast-web")
                            .secondary()
                            .small()
                            .label("到網頁管理")
                            .on_click(|_, _, cx| {
                                cx.open_url(&format!("{}{WEB_PAGE}", crate::login::site()))
                            }),
                    ),
            );

        Some(
            div()
                .id("podcast-scrim")
                .absolute()
                .inset_0()
                .bg(gpui_kit::black().opacity(0.3))
                .on_click(cx.listener(|r, _, _, cx| r.close_podcasts(cx)))
                .child(panel)
                .into_any_element(),
        )
    }
}
