//! 全圖的樣子（#1452）：LLM 頁和晶片頁同一個，一段一條軌，軌上幾步、每步幾課，過關作品在最後。
//! 資料是 `nook_core::llm::map::Map`；點了開哪裡由各頁給。

use std::collections::HashMap;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, Div, FontWeight, SharedString};
use nook_core::llm::map::{Dot, Map, Rail, Stop};

use crate::theme::{px, tx, Tokens};
use crate::{ui, Root};

type Open = fn(&mut Root, String, &mut Context<Root>);
/// 哪一題、哪一課
type Again = fn(&mut Root, String, String, &mut Context<Root>);
/// 段收得起來（段很多的那張）：他按過的（沒按過就只打開現在在學的那段）、按了標題叫誰
pub(crate) struct Folds<'a> {
    pub at: &'a HashMap<String, bool>,
    pub flip: fn(&mut Root, String, bool, &mut Context<Root>),
}
/// 選一條走的那幾段，一條至少這麼寬才並排
const BRANCH_W: f32 = 260.;

fn muted(s: impl Into<SharedString>, t: &Tokens) -> Div {
    div()
        .text_size(tx(13.))
        .text_color(rgb(t.muted))
        .child(s.into())
}

/// 今天再考的先列幾題，其餘按了才展開
const FEW_DUE: usize = 3;

/// `今天再考 2 題` 和那幾題；沒有是 None。`all`：他展開了
pub(crate) fn again(
    m: &Map,
    all: bool,
    id: &'static str,
    t: &Tokens,
    cx: &mut Context<Root>,
    open: Again,
) -> Option<Div> {
    let line = m.again_line()?;
    let due = m.due();
    let more = due.len().saturating_sub(FEW_DUE);
    let n = if all { due.len() } else { FEW_DUE };
    let fold = (more > 0).then(|| {
        let say = match all {
            true => "收起來".to_owned(),
            false => format!("還有 {more} 題"),
        };
        (Button::new(SharedString::from(format!("{id}-again-all"))).ghost())
            .xsmall()
            .label(say)
            .on_click(cx.listener(|r, _, _, cx| {
                r.all_due ^= true;
                cx.notify();
            }))
    });
    Some(
        (div().flex().flex_wrap().items_center().gap(px(4.)))
            .child(muted(line, t).mr(px(4.)))
            .children(due.iter().take(n).enumerate().map(|(i, a)| {
                let (lab, lesson) = (a.lab.clone(), a.lesson.clone());
                let q: String = a.q.chars().take(24).collect();
                let q = if q.chars().count() < a.q.chars().count() {
                    format!("{q}…")
                } else {
                    q
                };
                let id = SharedString::from(format!("{id}-again-{i}"));
                (ui::chip(id, q, false, t).tooltip(a.q.clone())).on_click(
                    cx.listener(move |r, _, _, cx| open(r, lab.clone(), lesson.clone(), cx)),
                )
            }))
            .children(fold),
    )
}

/// 每一段。`w` 有給：選一條走的那幾段排在一起，放得下就並排
pub(crate) fn rails(
    m: &Map,
    id: &'static str,
    w: Option<f32>,
    folds: Option<&Folds>,
    open: Open,
    t: &Tokens,
    cx: &mut Context<Root>,
) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = vec![];
    let mut pick: Vec<Div> = vec![];
    let cols = w.map_or(1, |w| ((w / BRANCH_W) as u16).clamp(1, 3));
    let row = |pick: &mut Vec<Div>| {
        (!pick.is_empty()).then(|| {
            (div().flex().flex_col().gap(px(12.)))
                .child(muted("選一條走，也可以都走", t))
                .child(
                    div()
                        .grid()
                        .grid_cols(cols)
                        .gap(px(24.))
                        .children(std::mem::take(pick)),
                )
                .into_any_element()
        })
    };
    for r in m.rails() {
        let one = rail(&r, id, folds, open, t, cx);
        if r.branch {
            pick.push(one.min_w_0());
        } else {
            out.extend(row(&mut pick));
            out.push(one.into_any_element());
        }
    }
    out.extend(row(&mut pick));
    out
}

fn rail(
    r: &Rail,
    id: &'static str,
    folds: Option<&Folds>,
    open: Open,
    t: &Tokens,
    cx: &mut Context<Root>,
) -> Div {
    let on = folds.is_none_or(|f| f.at.get(&r.key).copied().unwrap_or(r.here));
    let title = (div().flex().flex_wrap().items_baseline().gap_x(px(10.)))
        .child(ui::heading(r.title.clone()))
        .child(muted(r.progress.clone(), t).text_size(tx(12.)));
    let head = match folds {
        None => title.into_any_element(),
        Some(f) => {
            let (key, flip) = (r.key.clone(), f.flip);
            let arrow = if on {
                Lucide::ChevronDown
            } else {
                Lucide::ChevronRight
            };
            div()
                .id(SharedString::from(format!("{id}-fold-{}", r.key)))
                .flex()
                .items_center()
                .gap(px(6.))
                .py(px(4.))
                .rounded(px(6.))
                .cursor_pointer()
                .on_click(cx.listener(move |r, _, _, cx| flip(r, key.clone(), !on, cx)))
                .child(Icon::new(arrow).size(px(14.)).text_color(rgb(t.muted)))
                .child(title)
                .into_any_element()
        }
    };
    if !on {
        return div().child(head);
    }
    let steps: Vec<_> = (r.steps.iter()).map(|s| step(s, id, open, t, cx)).collect();
    (div().flex().flex_col().gap(px(10.)).pt(px(4.)))
        .child(head)
        .children((!r.one.is_empty()).then(|| muted(r.one.clone(), t)))
        .child(
            (div().flex().flex_col().gap(px(14.)))
                .pl(px(12.))
                .border_l_2()
                .border_color(rgb(t.line))
                .when(steps.is_empty(), |d| d.child(muted("課還在排", t)))
                .children(steps),
        )
}

fn step(s: &Stop, id: &'static str, open: Open, t: &Tokens, cx: &mut Context<Root>) -> Div {
    let head = (!s.title.is_empty()).then(|| {
        let mut tail = vec![];
        if !s.count.is_empty() {
            tail.push(s.count.clone());
        }
        if !s.needs.is_empty() {
            tail.push(format!("要先會：{}", s.needs.join("、")));
        }
        if !s.ready {
            tail.push("準備中".into());
        }
        (div().flex().flex_wrap().items_baseline().gap_x(px(8.)))
            .child(
                div()
                    .text_size(tx(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(s.title.clone()),
            )
            .child(muted(tail.join(" · "), t).text_size(tx(12.)))
    });
    let all = (s.lessons.iter().map(|d| (d, false))).chain(s.gate.iter().map(|g| (g, true)));
    let dots: Vec<_> = all.map(|(d, gate)| dot(d, gate, id, open, t, cx)).collect();
    (div().flex().flex_col().gap(px(6.)))
        .when(!s.ready, |d| d.opacity(0.7))
        .children(head)
        .children((!s.one.is_empty() && !s.title.is_empty()).then(|| muted(s.one.clone(), t)))
        .children((dots.is_empty() && s.ready).then(|| muted("課還在排", t)))
        .children((!dots.is_empty()).then(|| (div().flex().flex_wrap().gap(px(4.))).children(dots)))
}

/// 一課；`gate` 是過關作品
pub(crate) fn dot(
    d: &Dot,
    gate: bool,
    id: &'static str,
    open: Open,
    t: &Tokens,
    cx: &mut Context<Root>,
) -> Button {
    let key = d.key.clone();
    let name = d.title.clone();
    let label = if d.ready {
        name
    } else {
        format!("{name} · 準備中")
    };
    let kind = if gate { "gate" } else { "dot" };
    let b = ui::chip(
        SharedString::from(format!("{id}-{kind}-{}", d.key)),
        label,
        d.now,
        t,
    );
    let b = if d.done {
        b.icon(Icon::new(Lucide::Check).text_color(rgb(t.ok)))
    } else if d.now {
        b.icon(Icon::new(Lucide::ArrowRight).text_color(rgb(t.accent)))
    } else if gate {
        b.icon(Icon::new(Lucide::Flag).text_color(rgb(t.muted)))
    } else {
        b
    };
    let b = b.when(!d.one.is_empty(), |b| b.tooltip(d.one.clone()));
    if d.ready {
        b.on_click(cx.listener(move |r, _, _, cx| open(r, key.clone(), cx)))
    } else {
        b.disabled(true).opacity(0.5)
    }
}
