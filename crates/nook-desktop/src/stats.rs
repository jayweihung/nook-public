//! 影音頁的「統計」分頁：近 30 天每天聽看多久、這一年的年曆格，點一天看那天多久。
//! 秒數是後端算好的（nook_core::media 的 media_daily），日期和時間的字跟 Android 同一份。

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::Sizable;
use gpui_kit::{
    canvas, div, point, prelude::*, rgb, AnyElement, Context, CursorStyle, DispatchPhase,
    FontWeight, HitboxBehavior, MouseButton, MouseDownEvent, ScrollHandle, SharedString,
};
use nook_core::api::ApiError;
use nook_core::media::{self, Listened};
use nook_draw::stats::{CalendarHeat, Colors, DailyBars};

use crate::theme::{px, tx, unpx, zoom, Tokens};
use crate::{ui, Root};

/// 年曆的一年 53 週（多算小半格：高度四捨五入時才不會少畫一週）；一週最小、最大多寬：
/// 中間跟著內容區變寬，再窄就橫著捲
const WEEKS: f32 = 53.6;
const WEEK_MIN: f32 = 16.;
const WEEK_MAX: f32 = 23.4;
const BARS_H: f32 = 180.;

/// 內容區 `width` 寬時年曆一格多寬
fn week_w(width: f32) -> f32 {
    (width / WEEKS).clamp(WEEK_MIN, WEEK_MAX)
}

/// 年曆多高：7 天＋上面的月份
fn year_h(week: f32) -> f32 {
    week * 7. + nook_draw::stats::MONTH_H as f32
}

#[derive(Default)]
pub(crate) struct Stats {
    /// 近一年每天，最後一筆是今天；None 是還沒拿到
    days: Option<Vec<Listened>>,
    /// 選的那天；None 是今天
    picked: Option<String>,
    note: Option<SharedString>,
    /// 內容區多寬（[`crate::media::width_probe`] 量）
    width: Rc<Cell<f32>>,
    /// 年曆橫著捲到哪
    year_scroll: ScrollHandle,
}

impl Root {
    /// 給 Natasha 看的（#1196）：上面那行、近 30 天有聽的那幾天（分鐘）
    pub(crate) fn stats_seen(&self) -> Vec<String> {
        let mut out = vec!["統計".to_owned()];
        let Some(days) = &self.media.study.stats.days else {
            return out;
        };
        if let Some((day, time)) =
            media::listened_line(days, self.media.study.stats.picked.as_deref())
        {
            out.push(format!("{day}：{time}"));
        }
        out.extend(
            days[days.len().saturating_sub(30)..]
                .iter()
                .filter(|d| d.seconds > 0)
                .map(|d| format!("{} 聽了 {} 分鐘", d.day, d.seconds.div_ceil(60))),
        );
        out
    }

    /// 切到這頁就重拿（剛聽的也算進來），舊的先留著看
    pub(crate) fn load_stats(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("stats", cx);
        let s = &mut self.media.study.stats;
        s.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.media_daily() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("stats", n) {
                    return; // 拿的途中登出或換了金鑰：不放回上一個帳號的
                }
                let s = &mut r.media.study.stats;
                match got {
                    Ok(d) => {
                        if s.days.is_none() {
                            s.year_scroll
                                .set_offset(point(gpui_kit::px(-100_000.), gpui_kit::px(0.)));
                        }
                        s.days = Some(d)
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => s.note = Some(e.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 一張圖：`year` 是年曆，不是就是近 30 天長條；點一天選它，再點一次回今天
    fn stats_chart(
        &self,
        days: &[Listened],
        year: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let all: Vec<(String, f64)> = days
            .iter()
            .map(|d| (d.day.clone(), f64::from(d.seconds)))
            .collect();
        let today = all.last().map(|d| d.0.clone()).unwrap_or_default();
        let colors = Colors {
            bg: t.bg,
            fg: t.fg,
            muted: t.muted,
            line: t.line,
            accent: t.accent,
        };
        // 沒點過就框今天
        let picked = (self.media.study.stats.picked.clone()).unwrap_or_else(|| today.clone());
        let bars = DailyBars {
            days: all[all.len().saturating_sub(30)..].to_vec(),
        };
        let heat = CalendarHeat {
            days: all,
            today,
            since: Some(media::LISTENED_SINCE_DAY.into()),
        };
        let me = cx.entity();
        let chart = canvas(
            |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
            move |b, hit, window, cx| {
                let (w, h) = (
                    f64::from(unpx(b.size.width)),
                    f64::from(unpx(b.size.height)),
                );
                let prims = if year {
                    heat.prims(w, h, &colors, Some(&picked))
                } else {
                    bars.prims(w, h, &colors, Some(&picked))
                };
                let font = window.text_style().font();
                for p in &prims {
                    qt_chart_gpui::paint_prim(&font, 1., zoom(), p, b.origin, window, cx);
                }
                window.set_cursor_style(CursorStyle::PointingHand, &hit);
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || e.button != MouseButton::Left
                        || !hit.is_hovered(window)
                    {
                        return;
                    }
                    let d = e.position - b.origin;
                    let (x, y) = (f64::from(unpx(d.x)), f64::from(unpx(d.y)));
                    let day = if year {
                        heat.hit(w, h, x, y)
                    } else {
                        bars.hit(w, h, x, y).map(str::to_string)
                    };
                    let Some(day) = day else { return };
                    me.update(cx, |r, cx| {
                        let s = &mut r.media.study.stats;
                        s.picked = (s.picked.as_deref() != Some(day.as_str())).then_some(day);
                        cx.notify();
                    });
                });
            },
        );
        if year {
            let week = week_w(self.media.study.stats.width.get());
            chart
                .w(px(week * WEEKS))
                .h(px(year_h(week)))
                .into_any_element()
        } else {
            chart.w_full().h(px(BARS_H)).into_any_element()
        }
    }

    pub(crate) fn stats_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.media.study.stats;
        let page = div()
            .id("media-stats")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(32.));
        if let Some(n) = s.note.clone() {
            return page
                .child(
                    ui::empty(Lucide::CloudOff, "拿不到統計", Some(n), t).child(
                        Button::new("stats-retry")
                            .secondary()
                            .small()
                            .label("再試一次")
                            .on_click(cx.listener(|r, _, _, cx| r.load_stats(cx))),
                    ),
                )
                .into_any_element();
        }
        let Some(days) = &s.days else {
            let block = |h: f32| {
                div()
                    .h(px(h))
                    .rounded(px(ui::CARD_R))
                    .bg(rgb(t.hover))
                    .into_any_element()
            };
            return page
                .children(self.late("stats", t, cx, Self::load_stats))
                .child(
                    div()
                        .max_w(px(WEEK_MAX * WEEKS))
                        .flex()
                        .flex_col()
                        .gap(px(24.))
                        .children([block(BARS_H), block(year_h(week_w(s.width.get())))]),
                )
                .into_any_element();
        };
        let (day, time) = media::listened_line(days, s.picked.as_deref()).unwrap_or_default();
        page.child(crate::media::width_probe(s.width.clone()))
            .child(
                div()
                    .max_w(px(WEEK_MAX * WEEKS))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(12.))
                            .child(
                                div()
                                    .text_size(tx(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(time),
                            )
                            .child(div().text_size(tx(14.)).text_color(rgb(t.muted)).child(day)),
                    )
                    .child(div().pt(px(16.)).child(ui::heading("近 30 天")))
                    .child(self.stats_chart(days, false, t, cx))
                    .child(div().pt(px(16.)).child(ui::heading("這一年")))
                    // 一年 53 週寬度固定：窄視窗橫著捲，打開停在最右邊（今天）
                    .child(
                        div()
                            .id("stats-year")
                            .overflow_x_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(&s.year_scroll)
                            .child(self.stats_chart(days, true, t, cx)),
                    )
                    .child(
                        div()
                            .text_size(tx(13.))
                            .text_color(rgb(t.muted))
                            .child(media::LISTENED_SINCE),
                    ),
            )
            .into_any_element()
    }
}
