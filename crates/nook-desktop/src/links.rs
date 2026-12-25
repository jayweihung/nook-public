//! 連結（#679，字和規則在 nook_core::links）：上方提示條「有一筆連結待你核准」（新機器是「有一台新機器要登記」）＋「去核准」開網站那頁；
//! 設定頁一台機器一列，展開看它的連結和紀錄、可以中止。核准只在網站上用 Passkey 做，這裡沒有同意鈕。

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, SharedString};
use nook_core::links::{self, Host, Link, Pending};

use crate::settings::{card, group, row};
use crate::theme::{px, tx, Tokens};
use crate::{late, login, ui, Root};

#[derive(Default)]
pub(crate) struct Links {
    /// 提示條那筆
    pending: Option<Pending>,
    /// 30 秒後再讀的那次排好了（不排第二條）
    armed: bool,
    /// 設定頁：連著的；None 是還沒讀到、或後端沒有這支（404）
    active: Option<Vec<Link>>,
    /// 展開的那台機器：平常一台一列，點了才列它的連結
    host: Option<String>,
    /// 展開紀錄的那筆、紀錄每一行（None 是讀取中）
    open: Option<(String, Option<Vec<String>>)>,
    note: Option<SharedString>,
    /// 正在讀連著的
    loading: bool,
}

impl Root {
    /// 開 App、回前景、有待核准時每 30 秒：讀一次待核准的。錯了就當沒有（不報錯）
    pub(crate) fn links_check(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let now = chrono::Utc::now().timestamp_millis();
            let got = cx
                .background_executor()
                .spawn(async move { a.pending_link(now) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                r.links.pending = got.ok().flatten();
                if r.links.pending.as_ref().is_some_and(|p| p.poll) && !r.links.armed {
                    r.links.armed = true;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_secs(links::POLL_SECS))
                            .await;
                        let _ = this.update(cx, |r, cx| {
                            r.links.armed = false;
                            r.links_check(cx);
                        });
                    })
                    .detach();
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 標題列下面那條；沒有待核准就不畫
    pub(crate) fn links_banner(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.links.pending.as_ref()?;
        let url = p.url.clone();
        Some(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .px(px(16.))
                .py(px(8.))
                .bg(ui::tint(t.accent, 0x22))
                .child(div().min_w_0().truncate().child(p.text.clone()))
                .child(
                    Button::new("link-go")
                        .primary()
                        .small()
                        .label(p.go)
                        .tooltip(p.help)
                        .on_click(cx.listener(move |_, _, _, cx| login::open_page(&url, cx))),
                )
                .into_any_element(),
        )
    }

    /// 打開設定頁：讀連著的；錯了寫在「連結」那組下面
    pub(crate) fn links_load(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("links", cx);
        self.links.loading = true;
        self.links.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.active_links().map_err(|e| links::list_failure(&e)) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("links", n) {
                    return;
                }
                r.links.loading = false;
                match got {
                    // None＝後端沒有這支：整組不畫
                    Ok(v) => r.links.active = v,
                    Err(e) => r.links.note = Some(e.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 展開、收起一台機器
    fn links_host(&mut self, name: &str, cx: &mut Context<Self>) {
        let l = &mut self.links;
        l.host = (l.host.as_deref() != Some(name)).then(|| name.to_owned());
        l.open = None;
        cx.notify();
    }

    /// 展開、收起一筆的紀錄
    fn links_log(&mut self, id: String, cx: &mut Context<Self>) {
        if self.links.open.as_ref().is_some_and(|(o, _)| *o == id) {
            self.links.open = None;
            cx.notify();
            return;
        }
        self.links_log_load(id, cx);
    }

    fn links_log_load(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        self.links.open = Some((id.clone(), None));
        let n = self.wait("link-log", cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, i) = (api.clone(), id.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.link_log(&i) })
                .await;
            let lines = links::log_lines(got);
            let _ = this.update(cx, |r, cx| {
                // 中間收起、換開別筆、換帳號、又試了一次就不放
                if !r.same_api(&api) || !r.newest("link-log", n) {
                    return;
                }
                if let Some((_, l)) = r.links.open.as_mut().filter(|(o, _)| *o == id) {
                    *l = Some(lines);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 設定頁「連結」那組；後端沒有這支就整組不畫（連「允許新機器登記」）
    pub(crate) fn links_group(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = &self.links;
        let late = (s
            .loading
            .then(|| self.late("links", t, cx, Self::links_load)))
        .flatten();
        if s.active.is_none() && s.note.is_none() && late.is_none() {
            return None;
        }
        let active = s.active.as_deref().unwrap_or_default();
        // 允許登記、中止都在網站的連結頁按（Nook 金鑰只讀，資安審查 #6086）
        let page = (self.api.as_ref()).and_then(|a| links::enroll_url(a.site()));
        let enroll = page.clone().filter(|_| s.active.is_some());
        let one = |i: usize, l: &Link, cx: &mut Context<Self>| {
            let id = l.id.clone();
            let log = s.open.as_ref().filter(|(o, _)| *o == l.id).map(|(_, v)| v);
            row(t, false)
                .items_start()
                .pl(px(16.))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children(l.scope_lines().into_iter().map(|sc| {
                            div()
                                .text_size(tx(12.))
                                .text_color(rgb(if sc.danger { t.warn } else { t.fg }))
                                .child(sc.text)
                        }))
                        .child(
                            div()
                                .text_size(tx(12.))
                                .text_color(rgb(t.muted))
                                .child(l.times()),
                        )
                        .when(l.is_machine(), |d| {
                            let warn = div().text_size(tx(12.)).text_color(rgb(t.warn));
                            d.child(warn.child(l.revoke_help()))
                        })
                        .children(log.map(|v| {
                            let lines =
                                v.clone().unwrap_or_else(|| vec![links::LOG_LOADING.into()]);
                            let id = l.id.clone();
                            let again = move |r: &mut Root, cx: &mut Context<Root>| {
                                r.links_log_load(id.clone(), cx)
                            };
                            if let Some(d) = (v.is_none())
                                .then(|| self.late("link-log", t, cx, again))
                                .flatten()
                            {
                                return d.text_size(tx(12.));
                            }
                            div()
                                .pt(px(4.))
                                .text_size(tx(12.))
                                .text_color(rgb(t.muted))
                                .children(lines.into_iter().map(|x| div().child(x)))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(8.))
                        .child(
                            Button::new(("link-log", i))
                                .ghost()
                                .small()
                                .label(if log.is_some() {
                                    links::LOG_HIDE
                                } else {
                                    links::LOG_LABEL
                                })
                                .on_click(
                                    cx.listener(move |r, _, _, cx| r.links_log(id.clone(), cx)),
                                ),
                        )
                        .children(page.clone().map(|url| {
                            Button::new(("link-revoke", i))
                                .danger()
                                .small()
                                .label(l.revoke_label())
                                .tooltip(l.revoke_help())
                                .on_click(
                                    cx.listener(move |_, _, _, cx| login::open_page(&url, cx)),
                                )
                        })),
                )
        };
        let hosts = Host::group(active);
        let mut n = 0;
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, h) in hosts.iter().enumerate() {
            let on = s.host.as_deref() == Some(h.name.as_str());
            let (name, again) = (h.name.clone(), h.name.clone());
            let head = row(t, i == 0)
                .id(("link-host", i))
                .cursor_pointer()
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(h.name.clone())
                        .child(
                            div()
                                .text_size(tx(12.))
                                .text_color(rgb(t.muted))
                                .child(h.summary()),
                        ),
                )
                .child(
                    Button::new(("link-host-open", i))
                        .ghost()
                        .small()
                        .icon(if on {
                            IconName::ChevronUp
                        } else {
                            IconName::ChevronDown
                        })
                        .label(if on { "收起" } else { "看連結" })
                        .on_click(cx.listener(move |r, _, _, cx| {
                            // 整列也點得到：不要一次算兩下
                            cx.stop_propagation();
                            r.links_host(&again, cx);
                        })),
                )
                .on_click(cx.listener(move |r, _, _, cx| r.links_host(&name, cx)));
            rows.push(head.into_any_element());
            for l in &h.links {
                if on {
                    rows.push(one(n, l, cx).into_any_element());
                }
                n += 1;
            }
        }
        Some(
            group(links::GROUP)
                .child(card(t).children(rows).children(enroll.map(|url| {
                    row(t, active.is_empty())
                        .child(
                            div()
                                .text_size(tx(12.))
                                .text_color(rgb(t.muted))
                                .child(links::ENROLL_HELP),
                        )
                        .child(
                            Button::new("link-enroll")
                                .small()
                                .label(links::ENROLL_LABEL)
                                .on_click(
                                    cx.listener(move |_, _, _, cx| login::open_page(&url, cx)),
                                ),
                        )
                })))
                .children(late)
                .children(s.note.clone().map(|n| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .text_color(rgb(t.warn))
                        .child(div().min_w_0().child(n))
                        .child(late::retry("links", cx, Self::links_load))
                }))
                .into_any_element(),
        )
    }
}
