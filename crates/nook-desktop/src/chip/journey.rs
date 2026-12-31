//! 一顆晶片的旅程（#1148）：晶片首頁上面一塊「今天這一站」，點進去一站一頁：這站做什麼、動手玩、題目、去哪裡查，
//! 最後找 Natasha 討論。型別、送答案、進度都在 `nook_core::journey`（後端算，這台不存）；兩個動手的圖在 `nook_draw::play`。

use std::collections::{HashMap, HashSet};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::ActiveTheme;
use gpui_kit::{Entity, Subscription};
use nook_core::api::Client;
use nook_core::journey::{
    maze_line, name, not_sent, number, place_done, place_how, Answer, Drill, Game, Lab, Read,
    Study, EXAMPLE, LLM, MAZE_HOW, NOT_NUMBER,
};
use nook_core::natasha::Doing;
use nook_core::play::Play;
use nook_core::write::Write;
use nook_draw::play::{Maze, Placing, PLACE_GOAL};

use super::*;
use crate::media::WRONG;
use crate::split::{measure, DRILL_TOP, JR_WORDS};
use crate::wiki::today;

/// 一行字最寬到這裡，再寬眼睛要找下一行
const PAGE_W: f32 = 720.;
/// 內容區這麼寬就分兩欄
const TWO_W: f32 = 1040.;

/// 哪一條學習路：晶片頁的十二站，或 LLM 頁的六站（#1195）。兩條的進度、開著哪站各記各的；
/// 動手玩、後段流程、範例的動手題只有晶片那條有
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Jr {
    Chip,
    Llm,
}

impl Jr {
    pub(crate) fn ex(self) -> &'static str {
        match self {
            Jr::Chip => EXAMPLE,
            Jr::Llm => LLM,
        }
    }

    /// 等太久那句的鍵：兩條各等各的
    fn load_key(self) -> &'static str {
        match self {
            Jr::Chip => "journey",
            Jr::Llm => "llm-journey",
        }
    }

    fn lab_key(self) -> &'static str {
        match self {
            Jr::Chip => "jr-lab",
            Jr::Llm => "llm-jr-lab",
        }
    }
}

#[derive(Default)]
pub(crate) struct Panel {
    pub(crate) study: Study,
    /// 範例的動手題（#1147）做到哪；`drill_on` 是分頁開著，切走再回來從原來那題接
    pub(super) drill: Option<Drill>,
    pub(super) drill_on: bool,
    /// 從十二站開範例的動手題：正在拿、拿不到的原因
    own: Option<SharedString>,
    /// 哪一天問過後端（還沒有這塊，當天就不再問；開著過夜，隔天要再考的題才會出來）
    asked: Option<i64>,
    /// 答過的題：要再考時提示和填的字從頭來
    done: HashSet<String>,
    pub(super) loading: bool,
    /// 讀不到的原因
    pub(super) note: Option<SharedString>,
    /// 開著十二站那頁
    pub(crate) open: bool,
    /// 正在送的那題、答了什麼、第幾次送的（等太久可以再送，晚回來的那次不管）
    sending: Option<(String, Answer, u64)>,
    /// 沒送成的題、填的不是數字：寫在那題底下
    pub(crate) failed: HashMap<String, SharedString>,
    hints: HashSet<String>,
    /// 填數字的題的輸入框（畫到才建，要 window）
    inputs: HashMap<String, (Entity<InputState>, Subscription)>,
    pub(super) place: Option<Placing>,
    /// 迷宮走到第幾步
    maze: usize,
    area: Rc<Cell<Bounds<Pixels>>>,
    scroll: gpui_kit::ScrollHandle,
    /// 動手題那一欄：答完捲到底看結果，換題回到頂
    drill_scroll: gpui_kit::ScrollHandle,
    /// 後段流程那塊
    pub(super) flow: super::flow::Panel,
    /// LLM 全圖開著的那課的題（#1195）：判題、再考跟站的題同一套
    pub(crate) more: Vec<Lab>,
}

impl Panel {
    /// 答案在送、或沒送成（填的不是數字的不算，字還在框裡）
    pub(crate) fn unsent(&self) -> bool {
        self.sending.is_some() || self.failed.values().any(|e| *e != NOT_NUMBER)
    }
}

impl Panel {
    /// 這一題，和它是哪個範例的；`ex` 是這條學習路的（[`Jr::ex`]）
    fn lab(&self, ex: &str, id: &str) -> Option<(String, Lab)> {
        let drill = self.drill.iter().flat_map(|d| {
            let ex = d.ex.as_str();
            d.labs.iter().map(move |l| (ex, l))
        });
        let stations = self.study.all.stations.iter().flat_map(|s| &s.labs);
        let stations = stations.chain(&self.more);
        (drill.chain(stations.map(|l| (ex, l))))
            .find(|(_, l)| l.id == id)
            .map(|(ex, l)| (ex.to_owned(), l.clone()))
    }
}

impl Root {
    pub(crate) fn jp(&self, w: Jr) -> &Panel {
        match w {
            Jr::Chip => &self.chip.jr,
            Jr::Llm => &self.llm.jr,
        }
    }

    fn jp_mut(&mut self, w: Jr) -> &mut Panel {
        match w {
            Jr::Chip => &mut self.chip.jr,
            Jr::Llm => &mut self.llm.jr,
        }
    }

    /// 每次畫晶片頁（LLM 頁）：還沒問過就問；開著的這一站有要填數字的題就建輸入框
    pub(crate) fn jr_prepare(&mut self, w: Jr, window: &mut Window, cx: &mut Context<Self>) {
        if self.jp(w).asked != Some(today()) && self.api.is_some() {
            self.jr_load(w, cx);
        }
        if w == Jr::Chip {
            self.fl_prepare(cx);
        }
        let j = self.jp_mut(w);
        let told = &j.study.told;
        for id in (j.done).extract_if(|id| !told.contains_key(id)) {
            j.inputs.remove(&id);
            j.hints.remove(&id);
        }
        if j.done.len() < told.len() {
            j.done = told.keys().cloned().collect();
        }
        let j = self.jp(w);
        let station = j.study.station().filter(|_| j.open);
        let drill = (w == Jr::Chip).then(|| self.drilling().and_then(Drill::lab));
        let new: Vec<Lab> = (drill.flatten().into_iter())
            .chain(station.into_iter().flat_map(|s| &s.labs))
            .chain(&j.more)
            .filter(|l| l.options.is_empty() && !j.inputs.contains_key(&l.id))
            .cloned()
            .collect();
        for l in new {
            let q = cx.new(|cx| InputState::new(window, cx).placeholder("填數字"));
            let id = l.id.clone();
            let sub = cx.subscribe_in(&q, window, move |r, _, ev: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    r.jr_fill(w, &id, cx);
                }
            });
            self.jp_mut(w).inputs.insert(l.id, (q, sub));
        }
    }

    pub(super) fn jr_load(&mut self, w: Jr, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait(w.load_key(), cx);
        let j = self.jp_mut(w);
        (j.asked, j.loading, j.note) = (Some(today()), true, None);
        let sent = j.study.send();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.eda_journey(w.ex()) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest(w.load_key(), n) {
                    return;
                }
                let j = r.jp_mut(w);
                j.loading = false;
                match got {
                    Ok(all) => j.study.load(sent, all.unwrap_or_default(), j.open),
                    Err(e) => j.note = Some(nook_core::eda::error_text(&e).into()),
                }
                // 測試用：NOOK_OPEN=chip:journey[:<站 key>]（LLM 那條 llm:journey[:<站 key>]）直接開那一站
                #[cfg(debug_assertions)]
                if let Some(k) = (std::env::var("NOOK_OPEN").ok()).and_then(|s| {
                    let head = if w == Jr::Chip {
                        "chip:journey"
                    } else {
                        "llm:journey"
                    };
                    s.strip_prefix(head).map(str::to_owned)
                }) {
                    let s = &r.jp(w).study;
                    r.jr_open(w, s.all.find(k.trim_start_matches(':')).unwrap_or(s.at), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 送一次（答題、記看到哪一站），回來時同一個帳號才算
    pub(crate) fn jr_send<T: Send + 'static>(
        &mut self,
        w: Jr,
        send: impl FnOnce(&Client) -> nook_core::api::Result<T> + Send + 'static,
        back: impl FnOnce(&mut Self, u64, nook_core::api::Result<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let api = self.api.clone()?;
        let n = self.jp_mut(w).study.send();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { send(&a) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if r.same_api(&api) {
                    back(r, n, got, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        Some(n)
    }

    /// 開第幾站；後端記下看到這裡，下次從這站接。LLM 那條把設計台擺成這站的起點
    pub(super) fn jr_open(&mut self, w: Jr, at: usize, cx: &mut Context<Self>) {
        let j = self.jp_mut(w);
        j.study.at = at;
        let Some(key) = j.study.station().map(|s| s.key.clone()) else {
            return;
        };
        if !j.open {
            j.study.flow.reopen();
        }
        j.open = true;
        (j.place, j.maze, j.own, j.flow.note) = (None, 0, None, None);
        j.scroll.set_offset(gpui_kit::point(px(0.), px(0.)));
        let design = j.study.station().and_then(|s| s.design.clone());
        if let Some(d) = design.filter(|_| w == Jr::Llm) {
            self.llm_open(&d);
        }
        cx.notify();
        // 沒記成不吵：下次開回上次記到的那一站
        self.jr_send(
            w,
            move |a| a.eda_station(w.ex(), &key),
            move |r, n, got, _| {
                if let Ok(p) = got {
                    r.jp_mut(w).study.moved(n, p);
                }
            },
            cx,
        );
    }

    fn jr_fill(&mut self, w: Jr, lab: &str, cx: &mut Context<Self>) {
        let j = self.jp_mut(w);
        let Some((q, _)) = j.inputs.get(lab).filter(|_| j.sending.is_none()) else {
            return;
        };
        match number(&q.read(cx).value()) {
            Some(n) => self.jr_answer(w, lab.to_owned(), Answer::Num(n), cx),
            None => {
                (j.failed).insert(lab.to_owned(), NOT_NUMBER.into());
                cx.notify();
            }
        }
    }

    fn jr_answer(&mut self, w: Jr, id: String, a: Answer, cx: &mut Context<Self>) {
        let Some((mut ex, lab)) = self.jp(w).lab(w.ex(), &id) else {
            return;
        };
        if let Some(home) = (self.llm.map.tour.lab_home(&id)).filter(|_| w == Jr::Llm) {
            ex = home.into();
        }
        self.jp_mut(w).failed.remove(&id);
        self.wait(w.lab_key(), cx);
        cx.notify();
        let mine = id.clone();
        let n = self.jr_send(
            w,
            move |c| c.eda_answer(&ex, &id, a),
            move |r, n, got, cx| {
                let j = r.jp_mut(w);
                if j.sending.as_ref().is_none_or(|s| s.2 != n) {
                    return;
                }
                j.sending = None;
                match got {
                    Ok(v) => {
                        let ok = v.ok;
                        j.study.got(n, &lab, a, v);
                        r.natasha_react(ok);
                        if w == Jr::Llm {
                            r.map_answered();
                            return;
                        }
                        r.ex_labs_changed();
                        let j = &mut r.chip.jr;
                        j.drill_scroll.scroll_to_bottom();
                        r.jr_look(cx);
                    }
                    Err(e) => {
                        j.failed.insert(lab.id, not_sent(&e).into());
                    }
                }
            },
            cx,
        );
        self.jp_mut(w).sending = n.map(|n| (mine, a, n));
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
        j.study.ask(EXAMPLE).map(|(_, say)| say)
    }

    /// 晶片頁畫面上看得到的、檔案內容以外的：十二站、動手題、自己撥
    pub(crate) fn chip_seen(&self) -> Vec<String> {
        if let Some(v) = self.jr_seen() {
            return v;
        }
        match (self.drilling(), &self.chip.cur) {
            _ if self.chip.about => self.leaf_say().unwrap_or_default(),
            (Some(d), _) => d.say(&self.chip.jr.study),
            _ if self.writing().is_some() => self.writing().map(Write::tell).unwrap_or_default(),
            (_, Some(super::Doc::Wave(o))) => {
                let mut v = self.play_on(o).map(Play::tell).unwrap_or_default();
                let at = o.now();
                v.extend((o.machine.as_ref()).map(|m| format!("狀態圖：{}", m.say(at))));
                v
            }
            _ => vec![],
        }
    }

    /// 晶片頁現在在做什麼（[`nook_core::natasha::starters`]）
    pub(crate) fn chip_doing(&self) -> Doing {
        match (self.drilling(), &self.chip.cur) {
            (_, None) if self.chip.jr.open => Doing::Station,
            _ if self.chip.about => self.leaf_now().map_or(Doing::Look, Doing::Leaf),
            (Some(d), _) => d.doing(&self.chip.jr.study),
            _ if self.sweeping().is_some() => Doing::Sweep,
            _ if self.writing().is_some() => Doing::Write,
            (_, Some(super::Doc::Wave(o))) if self.play_on(o).is_some() => Doing::Play,
            _ => Doing::Look,
        }
    }

    fn jr_ask(&mut self, w: Jr, cx: &mut Context<Self>) {
        let ask = self.jp(w).study.ask(w.ex());
        // 看到哪一站、答錯哪題由 [`Root::jr_seen`] 一起帶
        if let Some((ask, _)) = ask {
            self.natasha_ask_chip(ask, cx);
        }
    }

    /// 晶片首頁（LLM 頁）上面那塊：今天接著哪一站
    pub(crate) fn jr_today(&self, w: Jr, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let j = self.jp(w);
        let s = &j.study;
        if s.all.stations.is_empty() {
            let again = move |r: &mut Root, cx: &mut Context<Root>| r.jr_load(w, cx);
            return match &j.note {
                Some(e) => Some(
                    (div().flex().flex_wrap().items_center().gap(px(12.)))
                        .text_size(tx(13.))
                        .text_color(rgb(t.muted))
                        .child(format!("{}讀不到：{e}", name(w.ex())))
                        .child(crate::late::retry(w.load_key(), cx, again))
                        .into_any_element(),
                ),
                None if j.loading => {
                    (self.late(w.load_key(), t, cx, again)).map(|d| d.into_any_element())
                }
                None => None,
            };
        }
        let at = s.all.here();
        let now = s.all.stations.get(at)?;
        Some(
            ui::card(t)
                .flex_none()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    (div().text_size(tx(12.)).text_color(rgb(t.muted))).child(s.all.line(w.ex())),
                )
                .child(ui::heading(format!("第 {} 站：{}", now.no, now.title)))
                .child(para(&now.one))
                .child(
                    div().pt(px(6.)).flex().child(
                        Button::new("jr-go")
                            .primary()
                            .small()
                            .label("接著學")
                            .on_click(cx.listener(move |r, _, _, cx| r.jr_open(w, at, cx))),
                    ),
                )
                .into_any_element(),
        )
    }

    /// 十二站（六站）那頁
    pub(crate) fn jr_view(&self, w: Jr, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chip = w == Jr::Chip;
        let j = self.jp(w);
        let s = &j.study;
        let st = s.station().filter(|_| j.open)?;
        let due: Vec<(usize, String)> = (s.all.due().into_iter())
            .map(|(i, l)| (i, l.id.clone()))
            .collect();
        let steps = (s.all.stations.iter().enumerate()).map(|(i, x)| {
            let b = ui::chip(("jr-st", i), format!("{} {}", x.no, x.title), i == s.at, t);
            if x.done {
                b.icon(Icon::new(Lucide::Check).text_color(rgb(t.ok)))
            } else {
                b
            }
            .on_click(cx.listener(move |r, _, _, cx| r.jr_open(w, i, cx)))
        });
        let steps: Vec<_> = steps.collect();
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
                    .on_click(cx.listener(move |r, _, _, cx| {
                        r.jp_mut(w).open = false;
                        cx.notify();
                    })),
            )
            .child(ui::heading(name(w.ex())).truncate())
            .child((div().text_size(tx(12.)).text_color(rgb(t.muted))).child(s.all.progress()));
        let next = (s.all.stations.get(s.at + 1)).map(|n| {
            let at = s.at + 1;
            Button::new("jr-next")
                .secondary()
                .small()
                .label(format!("下一站：{}", n.title))
                .on_click(cx.listener(move |r, _, _, cx| r.jr_open(w, at, cx)))
        });
        // 範例自己的動手題只有晶片那條有
        let own = (s.all.own().first())
            .filter(|_| chip)
            .map(|id| (*id).to_owned());
        let due_line = (!due.is_empty() || own.is_some()).then(|| {
            (div().flex().flex_wrap().items_center().gap(px(4.)))
                .child(
                    (div().text_size(tx(13.)).text_color(rgb(t.muted)))
                        .child("上次答錯，今天再考："),
                )
                .children(due.iter().enumerate().map(|(k, (i, _))| {
                    let (i, st) = (*i, &s.all.stations[*i]);
                    ui::chip(("jr-due", k), format!("第 {} 站的題", st.no), false, t)
                        .on_click(cx.listener(move |r, _, _, cx| r.jr_open(w, i, cx)))
                }))
                .children(own.map(|id| {
                    ui::chip("jr-own", "計數器的動手題", false, t)
                        .on_click(cx.listener(move |r, _, _, cx| r.jr_own(id.clone(), cx)))
                }))
                .children(
                    (self.jr_own_note().filter(|_| chip))
                        .map(|e| (div().text_size(tx(13.)).text_color(rgb(t.muted))).child(e)),
                )
        });
        let flow = (s.flow_view().filter(|_| chip)).map(|v| self.fl_view(v, t, cx));
        // 放得下就兩欄：左邊講解和題目，右邊跑出來的結果
        let two = flow.is_some() && self.main_w >= TWO_W;
        let column = || div().flex().flex_col().gap(px(20.));
        let (flow, side) = if two { (None, flow) } else { (flow, None) };
        // 沒拖過兩欄平分；拖到底右邊也留得下 JR_WORDS.min
        let room = self.main_w - self.pane_w(&crate::split::CHIP_LIST) - 28. - 32.;
        let words_most = room - JR_WORDS.min;
        let words_w = self.pane_to(&JR_WORDS, (room / 2.).min(PAGE_W), words_most);
        let words = column()
            .map(|d| {
                if two {
                    d.flex_none().w(px(words_w))
                } else {
                    d.w_full().max_w(px(PAGE_W)) // 不寫寬度會照最長那行撐開，選項多出打勾時右邊被切掉
                }
            })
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
            .children(flow)
            // 這站要看設計台的哪一塊：旋鈕撥了這裡跟著變
            .children((!chip).then(|| self.llm_look(&st.look, t, cx)).flatten())
            .children(st.game.filter(|_| chip).map(|g| match g {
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
                        self.jr_lab(w, l, again, t, cx)
                    }))
            }))
            .children(self.jr_read(&st.read, t, cx))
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
                            .on_click(cx.listener(move |r, _, _, cx| r.jr_ask(w, cx))),
                    )
                    .children(next),
            );
        let body = column()
            .child(
                (div().flex().flex_wrap().gap(px(4.)))
                    .when(!two, |d| d.max_w(px(PAGE_W)))
                    .children(steps),
            )
            .child(
                (div().flex().items_start())
                    .when(!two, |d| d.flex_col())
                    .child(words)
                    .when(two, |d| {
                        d.child(
                            (div().flex_none().self_stretch().px(px(16.)))
                                .child(self.splitter_to(&JR_WORDS, words_w, words_most, t, cx)),
                        )
                    })
                    .children(side.map(|f| div().flex_1().min_w_0().max_w(px(PAGE_W)).child(f))),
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
    pub(crate) fn jr_read(
        &self,
        read: &[Read],
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut wiki = (read.iter())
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
    pub(crate) fn jr_lab(
        &self,
        w: Jr,
        l: &Lab,
        again: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let j = self.jp(w);
        let s = &j.study;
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
                                r.jr_answer(w, id.clone(), Answer::Pick(i), cx)
                            }))
                    })
                    .child(
                        (div().flex_none().w(px(16.)).text_color(rgb(t.muted)))
                            .child(char::from(b'A' + (i as u8 % 26)).to_string()),
                    )
                    .child(div().flex_1().min_w_0().child(crate::said::said(o)))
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
                            .on_click(cx.listener(move |r, _, _, cx| r.jr_fill(w, &id, cx))),
                    )
            });
        let muted = |s: SharedString| div().text_size(tx(13.)).text_color(rgb(t.muted)).child(s);
        let sending = j.sending.as_ref().filter(|s| s.0 == l.id);
        let tail = if let Some((id, a, _)) = sending {
            let (id, a) = (id.clone(), *a);
            let again =
                move |r: &mut Root, cx: &mut Context<Root>| r.jr_answer(w, id.clone(), a, cx);
            (self.late(w.lab_key(), t, cx, again)).or_else(|| Some(muted("對答案中…".into())))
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
                            r.jp_mut(w).hints.insert(id.clone());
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
            .child(
                (div().flex().items_center().gap(px(4.)))
                    .children(s.did(l, again).then(|| {
                        (Icon::new(Lucide::Check).size(px(14.)).flex_none()).text_color(rgb(t.ok))
                    }))
                    .child(muted(s.label(l, again).into())),
            )
            .child(
                div()
                    .text_size(tx(15.))
                    .line_height(tx(23.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(crate::said::said(&l.q)),
            )
            .children((!l.code.is_empty()).then(|| code(&l.code, t, cx)))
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

    /// 這個檔的範例有動手題：範例的 id（分頁列要不要出「動手題」）
    pub(super) fn jr_has(&self, path: &Path) -> Option<String> {
        Some(Drill::new(self.ex_of(path)?, None)?.ex)
    }

    /// 動手題開著、畫面上就是它要看的那個檔（波形，或曲線蓋在上面的那個）
    pub(super) fn drilling(&self) -> Option<&Drill> {
        let j = &self.chip.jr;
        let d = j.drill.as_ref().filter(|_| j.drill_on)?;
        let path = self.chip.cur.as_ref()?.path();
        let here = self.ex_of(path)?.id == d.ex && file_name(path) == d.lab()?.wave;
        here.then_some(d)
    }

    /// 開範例 `ex` 的動手題：同一個範例從上次那題接，`lab` 是指定哪一題。波形沒開著就下載、打開
    pub(super) fn jr_drill(&mut self, ex: &str, lab: Option<&str>, cx: &mut Context<Self>) {
        let Some(x) = self.chip.ex.get(ex) else {
            return;
        };
        let j = &mut self.chip.jr;
        if lab.is_some() || j.drill.as_ref().is_none_or(|d| d.ex != ex) {
            j.drill = Drill::new(x, lab);
        }
        j.drill_on = j.drill.is_some();
        j.drill_scroll.set_offset(Default::default());
        self.chip.sweep.on = false;
        self.chip.write.on = false;
        self.jr_drill_wave(cx);
    }

    /// 「今天再考」：`labs` 這幾題重新答，從第一題開始；這個範例沒有動手題回 false
    pub(super) fn jr_again(&mut self, ex: &str, labs: &[String], cx: &mut Context<Self>) -> bool {
        self.chip.jr.study.redo(labs);
        self.jr_drill(ex, labs.first().map(String::as_str), cx);
        self.chip.jr.drill_on
    }

    /// 這一題要看的波形、曲線：開著就跳到那一刻、那一組（答完了的），沒開就打開
    fn jr_drill_wave(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.sweep_lab(true);
        if self.drilling().is_some() {
            return self.jr_look(cx);
        }
        let j = &self.chip.jr;
        let Some((d, l)) = (j.drill.as_ref()).and_then(|d| Some((d, d.lab()?))) else {
            return;
        };
        let file =
            (self.chip.ex.get(&d.ex)).and_then(|x| x.files.iter().position(|f| f.name == l.wave));
        if let Some(i) = file {
            let id = d.ex.clone();
            self.ex_open_file(&id, i, cx);
        }
    }

    /// 答完了：游標停到那一刻，要看的訊號都勾起來、選最後一條；看曲線的題撥到那一組
    pub(super) fn jr_look(&mut self, cx: &mut Context<Self>) {
        self.sweep_lab(false);
        let look = (self.drilling()).and_then(|d| d.look(&self.chip.jr.study).cloned());
        let (Some(look), Some(Doc::Wave(o))) = (look, self.chip.cur.as_mut()) else {
            return;
        };
        let (at, sigs) = look.at(&o.tree, o.range);
        o.cursor = Some(at);
        o.win = cw::show(o.win, at, o.range);
        o.sel = sigs.last().copied().or(o.sel);
        for id in sigs {
            if !o.picked.contains(&id) {
                o.picked.push(id);
            }
        }
        self.chip_changed(cx);
    }

    /// 十二站那頁點「計數器的動手題」：範例還沒拿過就先拿
    fn jr_own(&mut self, lab: String, cx: &mut Context<Self>) {
        self.chip.jr.own = None;
        if (self.chip.ex.get(EXAMPLE)).is_some_and(|x| !x.is_summary()) {
            return self.jr_drill(EXAMPLE, Some(&lab), cx);
        }
        let Some(api) = self.api.clone() else { return };
        self.chip.jr.own = Some("打開中…".into());
        let n = self.wait("jr-own", cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.eda_example_detail(EXAMPLE) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("jr-own", n) {
                    return;
                }
                match got {
                    Ok(x) => {
                        r.chip.jr.own = None;
                        r.ex_keep(x);
                        r.jr_drill(EXAMPLE, Some(&lab), cx);
                    }
                    Err(e) => {
                        let e = nook_core::eda::error_text(&e);
                        r.chip.jr.own = Some(format!("打不開（{e}），再按一次").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn jr_own_note(&self) -> Option<SharedString> {
        let j = &self.chip.jr;
        let file = || {
            j.drill_on.then_some(())?;
            if self.ex_busy() {
                return Some("打開中…".into());
            }
            self.ex_note().map(|e| SharedString::from(e.to_owned()))
        };
        j.own.clone().or_else(file)
    }

    /// 波形那邊先蓋著：答案就在波形上
    pub(super) fn jr_cover(&self, d: &Drill, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .rounded(px(ui::CARD_R))
            .bg(rgb(t.panel))
            .child(
                (div()
                    .px(px(16.))
                    .text_size(tx(15.))
                    .text_color(rgb(t.muted)))
                .child(d.words().cover),
            )
            .child(
                Button::new("jr-peek")
                    .ghost()
                    .small()
                    .label(d.words().peek)
                    .on_click(cx.listener(|r, _, _, cx| {
                        let j = &mut r.chip.jr;
                        if let Some(l) = j.drill.as_ref().and_then(Drill::lab) {
                            j.study.peek(&l.id);
                        }
                        r.chip_changed(cx);
                    })),
            )
            .into_any_element()
    }

    /// 動手題那一欄：第幾題、題目，答完了給「看那一刻」「請 Natasha 講那一刻」、複習的 Wiki、下一題
    pub(super) fn jr_drill_view(
        &self,
        d: &Drill,
        tight: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = &self.chip.jr.study;
        let to = |id: &'static str,
                  icon,
                  tip: &'static str,
                  at: Option<usize>,
                  cx: &mut Context<Self>| {
            (Button::new(id).ghost().small().icon(icon).tooltip(tip))
                .disabled(at.is_none())
                .on_click(cx.listener(move |r, _, _, cx| r.jr_drill_go(at, cx)))
        };
        let next = Some(d.at + 1).filter(|&i| i < d.labs.len());
        let top = (div().flex().items_center().gap(px(4.)))
            .child(ui::heading("動手題"))
            .child(
                (div().flex_1().min_w_0().pl(px(4.)))
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(d.place()),
            )
            .child(to(
                "jr-lab-prev",
                Lucide::ChevronLeft,
                "上一題",
                d.at.checked_sub(1),
                cx,
            ))
            .child(to("jr-lab-next", Lucide::ChevronRight, "下一題", next, cx));
        let lab = d.lab();
        let done = lab.filter(|l| s.settled(&l.id)).map(|l| {
            let wiki = (!l.wiki.is_empty()).then(|| {
                let slug = l.wiki.clone();
                Button::new("jr-lab-wiki")
                    .ghost()
                    .small()
                    .icon(Lucide::BookOpen)
                    .label(format!("Wiki：{}", l.wiki_title()))
                    .on_click(cx.listener(move |r, _, _, cx| {
                        r.open_wiki(slug.clone(), true, cx);
                        r.go(crate::Section::Wiki, cx);
                    }))
            });
            let source = l.link().map(|url| {
                Button::new("jr-lab-source")
                    .ghost()
                    .small()
                    .icon(gpui_kit::component::IconName::ExternalLink)
                    .label("參考資料")
                    .tooltip(url.clone())
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
            });
            (div().flex().flex_wrap().gap(px(8.)))
                .child(
                    Button::new("jr-lab-ask")
                        .primary()
                        .small()
                        .label(d.words().ask)
                        .on_click(cx.listener(|r, _, _, cx| r.jr_lab_ask(cx))),
                )
                .children((l.look.is_some() || l.curve()).then(|| {
                    Button::new("jr-lab-look")
                        .secondary()
                        .small()
                        .label(d.words().look)
                        .on_click(cx.listener(|r, _, _, cx| r.jr_look(cx)))
                }))
                .children(next.map(|_| {
                    Button::new("jr-lab-more")
                        .secondary()
                        .small()
                        .label("下一題")
                        .on_click(cx.listener(move |r, _, _, cx| r.jr_drill_go(next, cx)))
                }))
                .children(wiki)
                .children(source)
        });
        let body = (div().id("jr-drill").min_h_0())
            .overflow_y_scroll()
            .track_scroll(&self.chip.jr.drill_scroll)
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(lab.map(|l| {
                let again = s.all.own().contains(&l.id.as_str());
                self.jr_lab(Jr::Chip, l, again, t, cx)
            }))
            .children(done);
        div()
            .flex_none()
            .map(|e| {
                if tight {
                    let e = e.relative().w_full().pb(px(12.));
                    match self.pane_set(&DRILL_TOP) {
                        Some(_) => e.max_h(px(self.pane_auto(&DRILL_TOP, 0.))),
                        None => e.max_h(gpui_kit::relative(0.6)),
                    }
                } else {
                    e.h_full().w(px(self.pane_w(&crate::split::CHIP_DRILL)))
                }
            })
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(top)
            .child(body)
            // 線放在底下留的那 12 裡
            .when(tight, |d| {
                d.child(measure(&DRILL_TOP)).child(
                    (div().absolute().left_0().right_0().bottom(px(10.)))
                        .child(self.splitter_at(&DRILL_TOP, 0., t, cx)),
                )
            })
            .into_any_element()
    }

    fn jr_drill_go(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        if let (Some(d), Some(at)) = (&mut self.chip.jr.drill, at) {
            d.go(at);
        }
        self.chip.jr.drill_scroll.set_offset(Default::default());
        self.jr_drill_wave(cx);
    }

    fn jr_lab_ask(&mut self, cx: &mut Context<Self>) {
        self.jr_look(cx);
        if let Some(ask) = self.drilling().and_then(|d| d.ask(&self.chip.jr.study)) {
            self.natasha_ask_chip(ask, cx);
        }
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

/// 找錯題的那段程式：有行號，題目的選項照行號講
fn code(s: &str, t: &Tokens, cx: &mut Context<Root>) -> AnyElement {
    div()
        .rounded(px(6.))
        .bg(rgb(t.panel))
        .px(px(12.))
        .py(px(8.))
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(tx(12.))
        .line_height(tx(19.))
        .children(s.lines().enumerate().map(|(i, l)| {
            // 會換行：找錯的那一段常在行尾，切掉就答不了
            div()
                .flex()
                .child(
                    (div().flex_none().w(px(22.)).text_color(rgb(t.muted)))
                        .child((i + 1).to_string()),
                )
                .child(div().flex_1().min_w_0().child(l.to_owned()))
        }))
        .into_any_element()
}
