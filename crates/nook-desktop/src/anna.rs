//! 書庫的「找書」（#1521，網頁 AnnaSearchModal 搬來）：蓋在書庫上的一塊。
//! 搜尋要排找書那台的佇列，常等一兩分鐘，所以每幾秒問一次；貼書的網址或 md5 就跳過搜尋直接匯入。
//! API、狀態文字在 nook_core::anna；書庫標題列的「找書」叫 [`Root::open_anna`]。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::{
    div, img, prelude::*, rgb, AnyElement, Context, Entity, FontWeight, Image, ObjectFit,
    SharedString, Subscription, Window,
};
use nook_core::anna::{self, BookSource, Found, Progress, Quota, Search, Source, Started};
use nook_core::api::{ApiError, Client};

use crate::theme::{px, tx, Tokens};
use crate::{library, Root};

pub(crate) const SEARCH_HINT: &str = "書名或作者";

/// 每開一次加一：關掉再開後，舊的搜尋、匯入回來就丟掉
static OPENS: AtomicU64 = AtomicU64::new(0);

enum SourcePanel {
    Hidden,
    Loading,
    Saving,
    Ready(BookSource),
    Failed(String),
}

enum Phase {
    Idle,
    Submitting,
    /// 送出了，等找書那台；running＝輪到了正在找
    Waiting {
        running: bool,
        since: Instant,
    },
    Results(Vec<Found>),
    /// 沒結果、被擋、等太久、出錯
    Note(String),
}

/// 一本書按了匯入之後
enum Row {
    Starting,
    Going(Progress),
    /// 在書庫了（文件 id；書架上有這本就能直接打開）
    Have(Option<i64>),
    Failed {
        why: String,
        retry: bool,
    },
}

pub(crate) struct Anna {
    open: u64,
    q: Entity<InputState>,
    _sub: Subscription,
    phase: Phase,
    source: SourcePanel,
    /// 每搜一次加一；舊搜尋的輪詢看到不一樣就停
    seq: u64,
    quota_seq: u64,
    quota: Option<Quota>,
    /// 照 book_url
    rows: HashMap<String, Row>,
    covers: HashMap<String, Option<Arc<Image>>>,
}

fn secs(d: Duration) -> u64 {
    d.as_secs()
}

impl Root {
    pub(crate) fn open_anna(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.is_none() {
            return;
        }
        let q = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH_HINT));
        let sub = cx.subscribe_in(&q, window, |r, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                r.anna_search(cx);
            }
        });
        q.update(cx, |s, cx| s.focus(window, cx));
        self.anna = Some(Anna {
            open: OPENS.fetch_add(1, Ordering::Relaxed),
            q,
            _sub: sub,
            phase: Phase::Idle,
            source: SourcePanel::Hidden,
            seq: 0,
            quota_seq: 0,
            quota: None,
            rows: HashMap::new(),
            covers: HashMap::new(),
        });
        self.anna_source(None, cx);
        cx.notify();
    }

    pub(crate) fn close_anna(&mut self, cx: &mut Context<Self>) {
        self.anna = None;
        cx.notify();
    }

    /// 背景回來時：換過金鑰、浮層關掉重開過就丟掉；金鑰失效關掉回登入
    fn anna_reply(
        &mut self,
        api: &Arc<Client>,
        open: u64,
        unauthorized: bool,
        cx: &mut Context<Self>,
    ) -> Option<&mut Anna> {
        if !self.same_api(api) {
            return None;
        }
        if unauthorized {
            self.anna = None;
            self.expired();
            cx.notify();
            return None;
        }
        self.anna.as_mut().filter(|a| a.open == open)
    }

    // 來源設定一次只送一筆。寫入失敗時重讀，不能假設伺服器一定沒收到。
    fn anna_source(&mut self, change: Option<Source>, cx: &mut Context<Self>) {
        let (Some(api), Some(s)) = (self.api.clone(), self.anna.as_mut()) else {
            return;
        };
        if matches!(s.source, SourcePanel::Saving | SourcePanel::Loading) {
            return;
        }
        let open = s.open;
        s.source = if change.is_some() {
            if matches!(s.phase, Phase::Idle) {
                s.quota_seq += 1;
                s.quota = None;
            }
            SourcePanel::Saving
        } else {
            SourcePanel::Loading
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.book_source(change) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let out = matches!(got, Err(ApiError::Unauthorized));
                let Some(s) = r.anna_reply(&api, open, out, cx) else {
                    return;
                };
                s.source = match got {
                    Ok(None) => SourcePanel::Hidden,
                    Ok(Some(config)) => SourcePanel::Ready(config),
                    Err(e) => SourcePanel::Failed(e.to_string()),
                };
                if matches!(s.phase, Phase::Idle) {
                    r.anna_quota(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn anna_quota(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(s)) = (self.api.clone(), self.anna.as_mut()) else {
            return;
        };
        let source = match &s.phase {
            Phase::Idle => match &s.source {
                SourcePanel::Ready(c) => Some(c.source),
                _ => None,
            },
            Phase::Results(list) => list.first().map(|f| f.source),
            _ => return,
        };
        s.quota_seq += 1;
        let (open, request) = (s.open, s.quota_seq);
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.anna_quota(source) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let out = matches!(got, Err(ApiError::Unauthorized));
                if let Some(s) = r
                    .anna_reply(&api, open, out, cx)
                    .filter(|s| s.quota_seq == request)
                {
                    s.quota = got
                        .ok()
                        .filter(|q| source.is_none_or(|src| src == q.source));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn anna_search(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(s) = self.anna.as_mut() else { return };
        let text = s.q.read(cx).value().trim().to_string();
        if text.is_empty()
            || matches!(s.source, SourcePanel::Saving)
            || matches!(s.phase, Phase::Submitting)
        {
            return;
        }
        s.seq += 1;
        s.quota_seq += 1;
        s.quota = None;
        let (seq, open) = (s.seq, s.open);
        if let Some(m) = anna::md5_of(&text) {
            s.phase = Phase::Results(vec![anna::pasted(&m)]);
            self.anna_quota(cx);
            cx.notify();
            return;
        }
        let since = Instant::now();
        s.phase = Phase::Submitting;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.anna_search(&text) })
                .await;
            let job = match got {
                Ok(j) => {
                    let _ = this.update(cx, |r, cx| {
                        if let Some(s) =
                            r.anna_reply(&api, open, false, cx).filter(|s| s.seq == seq)
                        {
                            s.phase = Phase::Waiting {
                                running: false,
                                since,
                            };
                            cx.notify();
                        }
                    });
                    j
                }
                Err(e) => {
                    let _ = this.update(cx, |r, cx| {
                        let out = matches!(e, ApiError::Unauthorized);
                        if let Some(s) = r.anna_reply(&api, open, out, cx).filter(|s| s.seq == seq)
                        {
                            s.phase = Phase::Note(anna::search_failure(&e));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(anna::POLL_MS))
                    .await;
                let (a, j) = (api.clone(), job.clone());
                let got = cx
                    .background_executor()
                    .spawn(async move { a.anna_poll(&j) })
                    .await;
                let go_on = this.update(cx, |r, cx| {
                    let out = matches!(got, Err(ApiError::Unauthorized));
                    let Some(s) = r.anna_reply(&api, open, out, cx).filter(|s| s.seq == seq) else {
                        return false;
                    };
                    let next = match got {
                        Ok(Search::Waiting { .. }) | Err(_)
                            if since.elapsed() > Duration::from_millis(anna::GIVE_UP_MS) =>
                        {
                            Phase::Note(anna::TIMEOUT.into())
                        }
                        Ok(Search::Waiting { running }) => Phase::Waiting { running, since },
                        // 一次沒問到（網路晃一下）就再問
                        Err(_) => return true,
                        Ok(Search::Failed(message)) => Phase::Note(message),
                        Ok(Search::Done { results, blocked }) if results.is_empty() => Phase::Note(
                            if blocked {
                                anna::BLOCKED
                            } else {
                                anna::NOTHING
                            }
                            .into(),
                        ),
                        Ok(Search::Done { results, .. }) => Phase::Results(results),
                    };
                    let waiting = matches!(next, Phase::Waiting { .. });
                    s.phase = next;
                    if !waiting {
                        r.anna_source(None, cx);
                        r.anna_quota(cx);
                        r.anna_covers(cx);
                        #[cfg(debug_assertions)]
                        r.debug_anna_import(cx);
                    }
                    cx.notify();
                    waiting
                });
                if !matches!(go_on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// 結果的封面一張一張拿（外站的圖，拿不到就留書的圖示）
    fn anna_covers(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(s) = self.anna.as_mut() else { return };
        let Phase::Results(list) = &s.phase else {
            return;
        };
        let urls: Vec<String> = list
            .iter()
            .filter_map(|f| f.cover_url.clone())
            .filter(|u| !s.covers.contains_key(u))
            .collect();
        for u in &urls {
            s.covers.insert(u.clone(), None);
        }
        let open = s.open;
        // shortcut: 一次一張、不存磁碟；一頁結果不多，慢了再同時拿幾張
        cx.spawn(async move |this, cx| {
            for u in urls {
                let (a, key) = (api.clone(), u.clone());
                let pic = cx
                    .background_executor()
                    .spawn(async move { a.anna_cover(&key).ok().and_then(library::cover) })
                    .await;
                let alive = this.update(cx, |r, cx| {
                    let Some(s) = r.anna_reply(&api, open, false, cx) else {
                        return false;
                    };
                    if pic.is_some() {
                        s.covers.insert(u, pic);
                        cx.notify();
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    fn anna_import(&mut self, f: Found, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(s) = self.anna.as_mut() else { return };
        let (key, open) = (f.book_url.clone(), s.open);
        s.rows.insert(key.clone(), Row::Starting);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.anna_import(&f) })
                .await;
            let task = match got {
                Ok(Started::Task(t)) => t,
                other => {
                    let _ = this.update(cx, |r, cx| {
                        let out = matches!(other, Err(ApiError::Unauthorized));
                        let Some(s) = r.anna_reply(&api, open, out, cx) else {
                            return;
                        };
                        let row = match other {
                            Ok(Started::Have(id)) => Row::Have(Some(id).filter(|i| *i > 0)),
                            Err(ApiError::Http(429)) => Row::Failed {
                                why: "匯入太頻繁，等一下再按".into(),
                                retry: true,
                            },
                            Err(e) => Row::Failed {
                                why: format!("沒送出：{e}"),
                                retry: true,
                            },
                            Ok(Started::Task(_)) => unreachable!(),
                        };
                        s.rows.insert(key.clone(), row);
                        cx.notify();
                    });
                    return;
                }
            };
            // 最後一次拿到進度的時候：一直錯（5xx、斷網）超過 GIVE_UP_MS 就放棄，不要浮層開著就永遠打
            let mut last_ok = Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(anna::IMPORT_POLL_MS))
                    .await;
                let (a, t) = (api.clone(), task.clone());
                let got = cx
                    .background_executor()
                    .spawn(async move { a.anna_progress(&t) })
                    .await;
                let got_ok = got.is_ok();
                let go_on = this.update(cx, |r, cx| {
                    let out = matches!(got, Err(ApiError::Unauthorized));
                    let Some(s) = r.anna_reply(&api, open, out, cx) else {
                        return false;
                    };
                    let (row, more) = match got {
                        Err(_) if last_ok.elapsed() < Duration::from_millis(anna::GIVE_UP_MS) => {
                            return true
                        }
                        Err(e) => (
                            Row::Failed {
                                why: format!("一直看不到進度（{e}），到書架看看有沒有進來"),
                                retry: true,
                            },
                            false,
                        ),
                        Ok(None) => (
                            Row::Failed {
                                why: "看不到進度了（只留幾分鐘），到書架看看有沒有進來".into(),
                                retry: false,
                            },
                            false,
                        ),
                        Ok(Some(p)) if p.done() => (Row::Have(p.doc_id), false),
                        Ok(Some(p)) if p.failed() => (
                            Row::Failed {
                                retry: p.retry(),
                                why: if p.message.is_empty() {
                                    "匯入失敗".into()
                                } else {
                                    p.message
                                },
                            },
                            false,
                        ),
                        Ok(Some(p)) => (Row::Going(p), true),
                    };
                    let done = matches!(row, Row::Have(_));
                    s.rows.insert(key.clone(), row);
                    if !more {
                        // 用掉一本額度，順便看剩幾本；進了書庫就重拿書架
                        r.anna_quota(cx);
                        if done {
                            r.load_shelf(cx);
                        }
                    }
                    cx.notify();
                    more
                });
                if !matches!(go_on, Ok(true)) {
                    return;
                }
                if got_ok {
                    last_ok = Instant::now();
                }
            }
        })
        .detach();
    }

    fn anna_row(
        &self,
        i: usize,
        f: &Found,
        a: &Anna,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let small = |s: SharedString| div().text_size(tx(12.)).child(s);
        let pic = f
            .cover_url
            .as_ref()
            .and_then(|u| a.covers.get(u).cloned().flatten());
        let cover = div()
            .flex_none()
            .w(px(48.))
            .h(px(68.))
            .rounded(px(6.))
            .overflow_hidden()
            .bg(rgb(t.hover))
            .map(|d| match pic {
                Some(p) => d.child(img(p).size_full().object_fit(ObjectFit::Cover)),
                None => d.flex().items_center().justify_center().child(
                    Icon::new(Lucide::BookOpenText)
                        .size(px(18.))
                        .text_color(rgb(t.muted)),
                ),
            });
        let row = a.rows.get(&f.book_url);
        let ok = f.can_download();
        let action: AnyElement = match row {
            None => {
                let f2 = f.clone();
                Button::new(("anna-import", i))
                    .primary()
                    .small()
                    .label("匯入")
                    .disabled(!ok)
                    .on_click(cx.listener(move |r, _, _, cx| r.anna_import(f2.clone(), cx)))
                    .into_any_element()
            }
            Some(Row::Starting) | Some(Row::Going(_)) => small("匯入中".into())
                .text_color(rgb(t.muted))
                .into_any_element(),
            Some(Row::Have(id)) => {
                // 書架重拿回來、這本在書架上，才給「打開」（不在自己書架上的只寫已在書庫）
                let book = match &self.shelf {
                    crate::Shelf::Ready(l) => {
                        id.and_then(|id| l.iter().find(|b| b.id == id).cloned())
                    }
                    _ => None,
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(tx(12.))
                            .text_color(rgb(t.accent))
                            .child(Icon::new(Lucide::Check).size(px(14.)))
                            .child("已在書庫"),
                    )
                    .children(book.map(|b| {
                        Button::new(("anna-open", i))
                            .secondary()
                            .small()
                            .label("打開")
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.anna = None;
                                r.open_book(&b, cx);
                            }))
                    }))
                    .into_any_element()
            }
            Some(Row::Failed { retry: true, .. }) => {
                let f2 = f.clone();
                Button::new(("anna-retry", i))
                    .secondary()
                    .small()
                    .label("重試")
                    .on_click(cx.listener(move |r, _, _, cx| r.anna_import(f2.clone(), cx)))
                    .into_any_element()
            }
            Some(Row::Failed { .. }) => div().into_any_element(),
        };
        // 書名下面第三行：平常是格式大小；匯入中換成進度，失敗換成原因
        let (line, warn, pct) = match row {
            Some(Row::Starting) => (String::from("送出中…"), false, Some(0.)),
            Some(Row::Going(p)) => {
                let (line, percent) = p.words();
                (line, false, Some(f32::from(percent) / 100.))
            }
            Some(Row::Failed { why, .. }) => (why.clone(), true, None),
            _ => (f.meta(), !ok, None),
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(8.))
            .child(cover)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().truncate().child(f.name().to_string()))
                    .when(!f.by().is_empty(), |d| {
                        d.child(small(f.by().into()).truncate().text_color(rgb(t.muted)))
                    })
                    .child(small(line.into()).truncate().text_color(rgb(if warn {
                        t.warn
                    } else {
                        t.muted
                    })))
                    .children(pct.map(|p| {
                        div()
                            .mt(px(4.))
                            .h(px(3.))
                            .w_full()
                            .rounded(px(2.))
                            .bg(rgb(t.line))
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui_kit::relative(p))
                                    .rounded(px(2.))
                                    .bg(rgb(t.accent)),
                            )
                    })),
            )
            .child(div().flex_none().child(action))
            .into_any_element()
    }

    /// 蓋在書庫上的那塊（含暗幕，點暗幕關掉）；沒開回 None
    pub(crate) fn anna_view(
        &mut self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let a = self.anna.as_ref()?;
        let small = |s: SharedString| div().text_size(tx(12.)).child(s);
        let body: AnyElement = match &a.phase {
            Phase::Idle => {
                small("可匯入 EPUB、PDF。已有 Anna 書籍網址或 md5，也可以直接貼上。".into())
                    .line_height(tx(19.))
                    .text_color(rgb(t.muted))
                    .into_any_element()
            }
            Phase::Submitting => small("送出中…".into()).into_any_element(),
            Phase::Waiting { running, since } => {
                small(anna::wait_words(*running, secs(since.elapsed())).into())
                    .py(px(16.))
                    .text_color(rgb(t.muted))
                    .into_any_element()
            }
            Phase::Note(s) => small(s.clone().into())
                .py(px(16.))
                .line_height(tx(19.))
                .text_color(rgb(t.warn))
                .into_any_element(),
            Phase::Results(list) => div()
                .flex()
                .flex_col()
                .children(
                    list.iter()
                        .enumerate()
                        .map(|(i, f)| self.anna_row(i, f, a, t, cx))
                        .collect::<Vec<_>>(),
                )
                .into_any_element(),
        };
        let quota = a.quota.as_ref().and_then(Quota::words);
        let submitting = matches!(a.phase, Phase::Submitting);
        let waiting = submitting || matches!(a.phase, Phase::Waiting { .. });
        let q = a.q.clone();
        let source = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(8.))
            .text_size(tx(13.));
        let source = match &a.source {
            SourcePanel::Hidden => None,
            SourcePanel::Loading => Some(source.child("正在確認找書來源…")),
            SourcePanel::Saving => Some(source.child("正在切換找書來源…")),
            SourcePanel::Failed(why) => Some(
                source
                    .child(small(format!("無法確認找書來源，{why}").into()).text_color(rgb(t.warn)))
                    .child(
                        Button::new("anna-source-retry")
                            .small()
                            .label("重新讀取")
                            .on_click(cx.listener(|r, _, _, cx| r.anna_source(None, cx))),
                    ),
            ),
            SourcePanel::Ready(c) => Some(source.child("下次搜尋").children(
                [Source::Zlib, Source::Anna].into_iter().map(|src| {
                    let selected = c.source == src;
                    let unavailable = src == Source::Zlib && !c.zlib_ready;
                    let label = if unavailable {
                        "Z-Library（還不能用）"
                    } else {
                        src.name()
                    };
                    let button = Button::new(src.name())
                        .small()
                        .label(label)
                        .disabled(unavailable || submitting)
                        .accessibility_label(if selected {
                            format!("{label}，已選取")
                        } else {
                            label.to_string()
                        });
                    if selected {
                        button.primary().icon(IconName::Check)
                    } else {
                        button
                            .secondary()
                            .on_click(cx.listener(move |r, _, _, cx| r.anna_source(Some(src), cx)))
                    }
                }),
            )),
        };

        let panel = div()
            .id("anna-panel")
            .absolute()
            .top(px(48.))
            .left_0()
            .right_0()
            .mx_auto()
            .w(px(600.))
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
                            .child("找書"),
                    )
                    .child(
                        Button::new("anna-close")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip("關閉")
                            .accessibility_label("關閉")
                            .on_click(cx.listener(|r, _, _, cx| r.close_anna(cx))),
                    ),
            )
            .children(source)
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_1().child(Input::new(&q).cleanable(true)))
                    .child(
                        Button::new("anna-go")
                            .primary()
                            .label("搜尋")
                            .disabled(waiting || matches!(a.source, SourcePanel::Saving))
                            .on_click(cx.listener(|r, _, _, cx| r.anna_search(cx))),
                    ),
            )
            .children(quota.map(|(s, warn)| {
                small(s.into()).text_color(rgb(if warn { t.warn } else { t.muted }))
            }))
            .child(body);

        Some(
            crate::ui::scrim("anna-scrim", cx.listener(|r, _, _, cx| r.close_anna(cx)))
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(debug_assertions)]
impl Root {
    /// 測試用（NOOK_OPEN=anna:<書名>）：打開、填好、送出
    pub(crate) fn debug_anna(&mut self, q: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_anna(window, cx);
        if let Some(a) = self.anna.as_ref() {
            a.q.update(cx, |s, cx| s.set_value(q, window, cx));
        }
        self.anna_search(cx);
    }

    /// 測試用（NOOK_ANNA_AUTO=1）：結果一到就把能下載的都按匯入，截得到匯入中、已在書庫、失敗
    fn debug_anna_import(&mut self, cx: &mut Context<Self>) {
        if std::env::var("NOOK_ANNA_AUTO").is_err() {
            return;
        }
        let Some(Phase::Results(list)) = self.anna.as_ref().map(|a| &a.phase) else {
            return;
        };
        for f in list.clone().into_iter().filter(Found::can_download) {
            self.anna_import(f, cx);
        }
    }
}
