//! 一顆晶片的旅程（#1148）：晶片首頁上面一塊「今天這一站」，點進去一站一頁：這站做什麼、動手玩、題目、去哪裡查，
//! 最後找 Natasha 討論。型別、送答案、進度都在 `nook_core::journey`（後端算，這台不存）；兩個動手的圖在 `nook_draw::play`。

use std::collections::{HashMap, HashSet};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{Entity, Subscription};
use nook_core::api::Client;
use nook_core::journey::{
    maze_line, not_sent, number, place_done, place_how, Answer, Game, Lab, Station, Study,
    MAZE_HOW, NOT_NUMBER,
};
use nook_draw::play::{Maze, Placing, PLACE_GOAL};

use super::*;
use crate::media::WRONG;

/// 一行字最寬到這裡，再寬眼睛要找下一行
const PAGE_W: f32 = 720.;

#[derive(Default)]
pub(super) struct Panel {
    study: Option<Study>,
    /// 問過後端了（還沒有這塊就不再問）
    asked: bool,
    loading: bool,
    /// 讀不到的原因
    note: Option<SharedString>,
    /// 開著十二站那頁
    pub(super) open: bool,
    /// 正在送的那題、答了什麼、第幾次送的（等太久可以再送，晚回來的那次不管）
    sending: Option<(String, Answer, u64)>,
    /// 沒送成的題、填的不是數字：寫在那題底下
    failed: HashMap<String, SharedString>,
    hints: HashSet<String>,
    /// 填數字的題的輸入框（畫到才建，要 window）
    inputs: HashMap<String, (Entity<InputState>, Subscription)>,
    place: Option<Placing>,
    /// 迷宮走到第幾步
    maze: usize,
    area: Rc<Cell<Bounds<Pixels>>>,
    scroll: gpui_kit::ScrollHandle,
}

impl Root {
    /// 每次畫晶片頁：還沒問過就問；開著的這一站有要填數字的題就建輸入框
    pub(super) fn jr_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let j = &self.chip.jr;
        if !j.asked && self.api.is_some() {
            self.jr_load(cx);
        }
        let j = &self.chip.jr;
        if !j.open {
            return;
        }
        let new: Vec<Lab> = (j.study.as_ref().and_then(Study::station))
            .map(|s| s.labs.iter())
            .into_iter()
            .flatten()
            .filter(|l| l.options.is_empty() && !j.inputs.contains_key(&l.id))
            .cloned()
            .collect();
        for l in new {
            let q = cx.new(|cx| InputState::new(window, cx).placeholder("填數字"));
            let id = l.id.clone();
            let sub = cx.subscribe_in(&q, window, move |r, _, ev: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    r.jr_fill(&id, cx);
                }
            });
            self.chip.jr.inputs.insert(l.id, (q, sub));
        }
    }

    fn jr_load(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("journey", cx);
        let j = &mut self.chip.jr;
        (j.asked, j.loading, j.note) = (true, true, None);
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.eda_journey() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("journey", n) {
                    return;
                }
                let j = &mut r.chip.jr;
                j.loading = false;
                match got {
                    Ok(all) => j.study = all.map(Study::new),
                    Err(e) => j.note = Some(nook_core::eda::error_text(&e).into()),
                }
                // 測試用：NOOK_OPEN=chip:journey[:<站 key>] 直接開那一站
                #[cfg(debug_assertions)]
                if let Some(k) = (std::env::var("NOOK_OPEN").ok())
                    .and_then(|s| s.strip_prefix("chip:journey").map(str::to_owned))
                {
                    let at = (r.chip.jr.study.as_ref())
                        .map(|s| s.all.find(k.trim_start_matches(':')).unwrap_or(s.at));
                    if let Some(at) = at {
                        r.jr_open(at, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 送一次（答題、記看到哪一站），回來時同一個帳號才算
    fn jr_send<T: Send + 'static>(
        &mut self,
        send: impl FnOnce(&Client) -> nook_core::api::Result<T> + Send + 'static,
        back: impl FnOnce(&mut Panel, u64, nook_core::api::Result<T>) + 'static,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let api = self.api.clone()?;
        let n = self.chip.jr.study.as_mut().map(Study::send)?;
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { send(&a) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if r.same_api(&api) {
                    back(&mut r.chip.jr, n, got);
                    cx.notify();
                }
            });
        })
        .detach();
        Some(n)
    }

    /// 開第幾站；後端記下看到這裡，下次從這站接
    fn jr_open(&mut self, at: usize, cx: &mut Context<Self>) {
        let j = &mut self.chip.jr;
        let Some(s) = j.study.as_mut() else { return };
        s.at = at;
        let Some(key) = s.station().map(|s| s.key.clone()) else {
            return;
        };
        j.open = true;
        (j.place, j.maze) = (None, 0);
        j.scroll.set_offset(gpui_kit::point(px(0.), px(0.)));
        cx.notify();
        // 沒記成不吵：下次開回上次記到的那一站
        self.jr_send(
            move |a| a.eda_station(&key),
            |j, n, got| {
                if let (Some(s), Ok(p)) = (j.study.as_mut(), got) {
                    s.moved(n, p);
                }
            },
            cx,
        );
    }

    fn jr_fill(&mut self, lab: &str, cx: &mut Context<Self>) {
        let j = &mut self.chip.jr;
        let Some((q, _)) = j.inputs.get(lab).filter(|_| j.sending.is_none()) else {
            return;
        };
        match number(&q.read(cx).value()) {
            Some(n) => self.jr_answer(lab.to_owned(), Answer::Num(n), cx),
            None => {
                (j.failed).insert(lab.to_owned(), NOT_NUMBER.into());
                cx.notify();
            }
        }
    }

    fn jr_answer(&mut self, lab: String, a: Answer, cx: &mut Context<Self>) {
        self.chip.jr.failed.remove(&lab);
        self.wait("jr-lab", cx);
        cx.notify();
        let (id, mine) = (lab.clone(), lab.clone());
        let n = self.jr_send(
            move |c| c.eda_answer(&id, a),
            move |j, n, got| {
                if j.sending.as_ref().is_none_or(|s| s.2 != n) {
                    return;
                }
                j.sending = None;
                match (j.study.as_mut(), got) {
                    (Some(s), Ok(v)) => s.got(n, &lab, a, v),
                    (_, Err(e)) => {
                        j.failed.insert(lab, not_sent(&e).into());
                    }
                    (None, Ok(_)) => {}
                }
            },
            cx,
        );
        self.chip.jr.sending = n.map(|n| (mine, a, n));
    }

    fn jr_place(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y, w, _) = local(&self.chip.jr.area, at);
        (self.chip.jr.place)
            .get_or_insert_with(Placing::lesson)
            .tap(w, x, y);
        cx.notify();
    }

    /// 給 Natasha 看的：開著哪一站、今天看了什麼、答錯哪題
    pub(crate) fn jr_seen(&self) -> Option<Vec<String>> {
        let j = &self.chip.jr;
        if !j.open || self.chip.cur.is_some() {
            return None;
        }
        let s = j.study.as_ref()?;
        s.all.ask(s.at).map(|(_, say)| say)
    }

    fn jr_ask(&mut self, cx: &mut Context<Self>) {
        let ask = (self.chip.jr.study.as_ref()).and_then(|s| s.all.ask(s.at));
        // 看到哪一站、答錯哪題由 [`Root::jr_seen`] 一起帶
        if let Some((ask, _)) = ask {
            self.natasha_ask_chip(ask, cx);
        }
    }

    /// 晶片首頁上面那塊：今天接著哪一站
    pub(super) fn jr_today(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let j = &self.chip.jr;
        if j.study.is_none() {
            let again = |r: &mut Root, cx: &mut Context<Root>| r.jr_load(cx);
            return match &j.note {
                Some(e) => Some(
                    (div().flex().flex_wrap().items_center().gap(px(12.)))
                        .text_size(tx(13.))
                        .text_color(rgb(t.muted))
                        .child(format!("晶片設計十二站讀不到：{e}"))
                        .child(crate::late::retry("journey", cx, again))
                        .into_any_element(),
                ),
                None if j.loading => {
                    (self.late("journey", t, cx, again)).map(|d| d.into_any_element())
                }
                None => None,
            };
        }
        let s = j.study.as_ref()?;
        let at = s.all.here();
        let now = s.all.stations.get(at)?;
        Some(
            ui::card(t)
                .flex_none()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child((div().text_size(tx(12.)).text_color(rgb(t.muted))).child(s.all.line()))
                .child(ui::heading(format!("第 {} 站：{}", now.no, now.title)))
                .child(para(&now.one))
                .child(
                    div().pt(px(6.)).flex().child(
                        Button::new("jr-go")
                            .primary()
                            .small()
                            .label("接著學")
                            .on_click(cx.listener(move |r, _, _, cx| r.jr_open(at, cx))),
                    ),
                )
                .into_any_element(),
        )
    }

    /// 十二站那頁
    pub(super) fn jr_view(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let j = &self.chip.jr;
        let s = j.study.as_ref().filter(|_| j.open)?;
        let st = s.station()?;
        let due: Vec<(usize, String)> = (s.all.due().into_iter())
            .map(|(i, l)| (i, l.id.clone()))
            .collect();
        let steps = s.all.stations.iter().enumerate().map(|(i, x)| {
            let b = ui::chip(("jr-st", i), format!("{} {}", x.no, x.title), i == s.at, t);
            if x.done {
                b.icon(Icon::new(Lucide::Check).text_color(rgb(t.ok)))
            } else {
                b
            }
            .on_click(cx.listener(move |r, _, _, cx| r.jr_open(i, cx)))
        });
        let top = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .pb(px(8.))
            .child(
                Button::new("jr-back")
                    .ghost()
                    .small()
                    .icon(Lucide::ArrowLeft)
                    .label("返回")
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.chip.jr.open = false;
                        cx.notify();
                    })),
            )
            .child(ui::heading("一顆晶片的旅程").truncate())
            .child((div().text_size(tx(12.)).text_color(rgb(t.muted))).child(s.all.progress()));
        let next = (s.all.stations.get(s.at + 1)).map(|n| {
            let at = s.at + 1;
            Button::new("jr-next")
                .secondary()
                .small()
                .label(format!("下一站：{}", n.title))
                .on_click(cx.listener(move |r, _, _, cx| r.jr_open(at, cx)))
        });
        let due_line = (!due.is_empty()).then(|| {
            (div().flex().flex_wrap().items_center().gap(px(4.)))
                .child(
                    (div().text_size(tx(13.)).text_color(rgb(t.muted)))
                        .child("上次答錯，今天再考："),
                )
                .children(due.iter().enumerate().map(|(k, (i, _))| {
                    let (i, st) = (*i, &s.all.stations[*i]);
                    ui::chip(("jr-due", k), format!("第 {} 站的題", st.no), false, t)
                        .on_click(cx.listener(move |r, _, _, cx| r.jr_open(i, cx)))
                }))
        });
        let body = div()
            .max_w(px(PAGE_W))
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(div().flex().flex_wrap().gap(px(4.)).children(steps))
            .children(due_line)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(tx(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("第 {} 站：{}", st.no, st.title)),
                    )
                    .child(div().text_size(tx(15.)).child(st.one.clone())),
            )
            .children((!st.goal.is_empty()).then(|| part("學完要會", &st.goal, t)))
            .children((!st.myth.is_empty()).then(|| part("常聽到、但不對的說法", &st.myth, t)))
            .children((!st.note.is_empty()).then(|| part("先知道", &st.note, t)))
            .children(st.game.map(|g| match g {
                Game::Place => self.jr_placing(t, cx),
                Game::Maze => self.jr_maze(t, cx),
            }))
            .children(st.broken.as_ref().map(|b| {
                (div().flex().flex_col().gap(px(10.)))
                    .child(ui::heading("故意弄壞一次"))
                    .child(part("做什麼", &b.act, t))
                    .child(part("會看到", &b.see, t))
                    .child(part("怎麼修", &b.fix, t))
            }))
            .children((!st.labs.is_empty()).then(|| {
                (div().flex().flex_col().gap(px(12.)))
                    .child(ui::heading("題目"))
                    .children((st.labs.iter()).map(|l| {
                        let again = due.iter().any(|(_, id)| *id == l.id);
                        self.jr_lab(s, l, again, t, cx)
                    }))
            }))
            .children(self.jr_read(st, t, cx))
            .children((!st.missing.is_empty()).then(|| part("還沒有的內容", &st.missing, t)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(
                        Button::new("jr-ask")
                            .primary()
                            .small()
                            .label("跟 Natasha 討論今天的")
                            .on_click(cx.listener(|r, _, _, cx| r.jr_ask(cx))),
                    )
                    .children(next),
            );
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(top)
                .child(
                    div()
                        .id("jr-page")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&j.scroll)
                        .pb(px(32.))
                        .child(body),
                )
                .into_any_element(),
        )
    }

    /// 去哪裡查：Wiki 的頁
    fn jr_read(&self, st: &Station, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut wiki = (st.read.iter())
            .filter(|r| r.kind == "wiki" && !r.slug.is_empty())
            .peekable();
        wiki.peek()?;
        let links = wiki.enumerate().map(|(i, r)| {
            let slug = r.slug.clone();
            div()
                .id(("jr-read", i))
                .text_size(tx(13.))
                .text_color(rgb(t.accent))
                .cursor_pointer()
                .hover(|d| d.underline())
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.open_wiki(slug.clone(), true, cx);
                    r.go(crate::Section::Wiki, cx);
                }))
                .child(if r.title.is_empty() {
                    r.slug.clone()
                } else {
                    r.title.clone()
                })
        });
        Some(
            (div().flex().flex_col().gap(px(6.)))
                .child(ui::heading("去 Wiki 看"))
                .children(links)
                .into_any_element(),
        )
    }

    /// 一題：選了（填了）就送後端判，對錯和為什麼寫在底下；答錯可以再答
    fn jr_lab(
        &self,
        s: &Study,
        l: &Lab,
        again: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let j = &self.chip.jr;
        let told = s.told.get(&l.id);
        let right = told.is_some_and(|(_, v)| v.ok);
        let busy = j.sending.is_some();
        let options = l
            .options
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let mark = told.filter(|(a, _)| *a == Answer::Pick(i)).map(|(_, v)| {
                    if v.ok {
                        (Lucide::Check, t.ok)
                    } else {
                        (Lucide::X, WRONG)
                    }
                });
                let id = l.id.clone();
                div()
                    .id(SharedString::from(format!("jr-{}-{i}", l.id)))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(9.))
                    .rounded(px(8.))
                    .text_size(tx(14.))
                    .bg(match mark {
                        Some((_, c)) => ui::tint(c, 0x26),
                        None => rgb(t.panel),
                    })
                    .when(right && mark.is_none(), |d| d.text_color(rgb(t.muted)))
                    .when(!right && !busy, |d| {
                        d.cursor_pointer()
                            .hover(|d| d.bg(rgb(t.hover)))
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.jr_answer(id.clone(), Answer::Pick(i), cx)
                            }))
                    })
                    .child(
                        (div().flex_none().w(px(16.)).text_color(rgb(t.muted)))
                            .child(char::from(b'A' + (i as u8 % 26)).to_string()),
                    )
                    .child(div().flex_1().min_w_0().child(o.clone()))
                    .children(mark.map(|(i, c)| Icon::new(i).size(px(16.)).text_color(rgb(c))))
            })
            .collect::<Vec<_>>();
        let fill = (j.inputs.get(&l.id))
            .filter(|_| l.options.is_empty())
            .map(|(q, _)| {
                let id = l.id.clone();
                (div().flex().items_center().gap(px(8.)))
                    .child(div().w(px(180.)).child(Input::new(q).small()))
                    .children(
                        (!l.unit.is_empty())
                            .then(|| div().text_size(tx(13.)).child(l.unit.clone())),
                    )
                    .child(
                        Button::new(SharedString::from(format!("jr-send-{}", l.id)))
                            .secondary()
                            .small()
                            .label("對答案")
                            .disabled(busy)
                            .on_click(cx.listener(move |r, _, _, cx| r.jr_fill(&id, cx))),
                    )
            });
        let muted = |s: SharedString| div().text_size(tx(13.)).text_color(rgb(t.muted)).child(s);
        let sending = j.sending.as_ref().filter(|s| s.0 == l.id);
        let tail = if let Some((id, a, _)) = sending {
            let (id, a) = (id.clone(), *a);
            let again = move |r: &mut Root, cx: &mut Context<Root>| r.jr_answer(id.clone(), a, cx);
            (self.late("jr-lab", t, cx, again)).or_else(|| Some(muted("對答案中…".into())))
        } else if let Some(e) = j.failed.get(&l.id) {
            Some(muted(e.clone()).text_color(rgb(t.warn)))
        } else {
            told.map(|(_, v)| {
                (div().flex().flex_col().gap(px(2.)))
                    .child(
                        (div().text_size(tx(13.)).font_weight(FontWeight::MEDIUM))
                            .text_color(rgb(if v.ok { t.ok } else { WRONG }))
                            .child(v.head()),
                    )
                    .children((!v.why.is_empty()).then(|| para(&v.why)))
            })
        };
        let hint = s.hint(l).map(|hint| {
            let id = l.id.clone();
            if j.hints.contains(&id) {
                part("提示", hint, t).into_any_element()
            } else {
                div()
                    .flex()
                    .child(
                        ui::chip(
                            SharedString::from(format!("jr-hint-{id}")),
                            "給我提示",
                            false,
                            t,
                        )
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.chip.jr.hints.insert(id.clone());
                            cx.notify();
                        })),
                    )
                    .into_any_element()
            }
        });
        ui::card(t)
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(muted(
                if again {
                    format!("{} · 上次答錯，再考一次", l.kind_label())
                } else {
                    l.kind_label().into()
                }
                .into(),
            ))
            .child(
                div()
                    .text_size(tx(15.))
                    .line_height(tx(23.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(l.q.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(options)
                    .children(fill),
            )
            .children(tail)
            .children(hint)
            .into_any_element()
    }

    /// 動手的那塊：標題、怎麼玩、圖、鈕；會變的那句放最下面，按的時候鈕不會跳位置
    fn jr_play(
        &self,
        head: &'static str,
        how: String,
        now: Option<String>,
        picture: impl IntoElement,
        buttons: gpui_kit::Div,
        t: &Tokens,
    ) -> AnyElement {
        (div().flex().flex_col().gap(px(8.)))
            .child(ui::heading(head))
            .child(para(&how).text_color(rgb(t.muted)))
            .child(picture)
            .child(buttons)
            .children(now.map(|s| para(&s)))
            .into_any_element()
    }

    fn jr_placing(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let j = &self.chip.jr;
        let new = Placing::lesson();
        let p = j.place.as_ref().unwrap_or(&new);
        let (now, picked, start) = (p.now.clone(), p.picked, p.start);
        let len = now.wirelength();
        let (how, done) = (place_how(PLACE_GOAL), place_done(len, PLACE_GOAL));
        let w = f64::from(unpx(j.area.get().size.width));
        let h = now.height(w) as f32;
        let paint = surface(j.area.clone(), move |b, window, cx| {
            let m = qt_chart_gpui::GpuiMeasurer::new(window, cx, zoom);
            let font = window.text_style().font();
            let w = f64::from(unpx(b.size.width));
            for p in now.prims(w, &chip_theme::WAVE, &m, picked, Some(start)) {
                qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, b.origin, window, cx);
            }
        });
        let picture = (div().id("jr-place").rounded(px(6.)))
            .bg(rgb(chip_theme::COLORS.bg))
            .cursor_pointer()
            .on_click(
                cx.listener(|r, e: &gpui_kit::ClickEvent, _, cx| r.jr_place(e.position(), cx)),
            )
            .child(div().h(px(h)).w_full().flex().child(paint));
        let buttons = div().flex().child(
            Button::new("jr-place-new")
                .ghost()
                .small()
                .label("重來")
                .disabled(j.place.is_none())
                .on_click(cx.listener(|r, _, _, cx| {
                    r.chip.jr.place = None;
                    cx.notify();
                })),
        );
        self.jr_play("動手：把元件擺好", how, done, picture, buttons, t)
    }

    fn jr_maze(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let j = &self.chip.jr;
        let maze = Maze::lesson();
        let route = maze.route();
        let (step, all) = (j.maze, route.steps());
        let now = maze_line(step, route.waves, all);
        let w = f64::from(unpx(j.area.get().size.width));
        let h = maze.height(w) as f32;
        let paint = surface(j.area.clone(), move |b, window, cx| {
            let font = window.text_style().font();
            for p in maze.prims(f64::from(unpx(b.size.width)), &chip_theme::WAVE, step) {
                qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, b.origin, window, cx);
            }
        });
        let picture = (div().rounded(px(6.)))
            .bg(rgb(chip_theme::COLORS.bg))
            .child(div().h(px(h)).w_full().flex().child(paint));
        let to =
            |id: &'static str, label: &'static str, at: Option<usize>, cx: &mut Context<Self>| {
                (Button::new(id).ghost().small().label(label))
                    .disabled(at.is_none())
                    .on_click(cx.listener(move |r, _, _, cx| {
                        r.chip.jr.maze = at.unwrap_or(0);
                        cx.notify();
                    }))
            };
        let buttons = (div().flex().gap(px(4.)))
            .child(to("jr-maze-prev", "上一步", step.checked_sub(1), cx))
            .child(to(
                "jr-maze-next",
                "下一步",
                (step < all).then_some(step + 1),
                cx,
            ))
            .child(to("jr-maze-end", "走到底", (step < all).then_some(all), cx))
            .child(to("jr-maze-new", "重來", (step > 0).then_some(0), cx));
        self.jr_play("動手：找一條路", MAZE_HOW.into(), now, picture, buttons, t)
    }
}
