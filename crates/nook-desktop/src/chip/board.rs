//! 會亮的板子（#1147）：波形上面放一塊接好線的板子，開關、燈、七段照游標那一刻的值亮。
//! 哪條訊號接哪種零件由 `nook_core::board` 配（配不準的檔沒有板子），畫在 `nook_draw::board`。
//! 播放是一步一步走：每步跳到板子上下一個有變化的地方，變化太多的檔一次跳一段（`nook_core::board::play`）。

use std::time::Duration;

use nook_core::board as cb;
use nook_draw::wiki_chart::EstMeasurer;
use nook_draw::{bench, board as db, fsm};

use super::*;

/// 播放時每一步停多久，看得清楚哪顆燈變了
const STEP_MS: u64 = 450;

#[derive(Default)]
pub(super) struct Panel {
    off: bool,
    /// 正在播的是第幾次；停了是 None
    playing: Option<u64>,
    runs: u64,
    /// 自己撥開關（chip/play.rs）
    pub(super) play: super::play::Panel,
    area: Rc<Cell<Bounds<Pixels>>>,
}

fn to_draw(slots: &[cb::Slot], lit: &[String]) -> db::Board {
    let part = |(i, s): (usize, &cb::Slot)| db::Part {
        kind: match s.kind {
            cb::Kind::Led => db::Kind::Led,
            cb::Kind::Leds => db::Kind::Leds,
            cb::Kind::Switch => db::Kind::Switch,
            cb::Kind::SevenSeg => db::Kind::SevenSeg,
            cb::Kind::Traffic => db::Kind::Traffic,
            cb::Kind::Screen {
                width,
                height,
                cols,
                rows,
            } => db::Kind::Screen {
                width,
                height,
                cols,
                rows,
            },
        },
        name: s.name.clone(),
        bits: lit.get(i).cloned().unwrap_or_default(),
    };
    db::Board {
        parts: slots.iter().enumerate().map(part).collect(),
    }
}

fn states(m: &nook_core::fsm::Machine, t: u64) -> bench::States {
    let now = m.at(t);
    let state = |s: &nook_core::fsm::State| fsm::State {
        name: s.name.clone(),
        note: s.note.clone(),
    };
    let edge = |e: &(usize, usize, String)| fsm::Edge {
        from: e.0,
        to: e.1,
        when: e.2.clone(),
    };
    bench::States {
        fsm: fsm::Fsm {
            states: m.states.iter().map(state).collect(),
            edges: m.edges.iter().map(edge).collect(),
        },
        now: now.state,
        edge: now.edge,
        seen: now.seen,
    }
}

impl Root {
    /// 照游標那一刻畫；自己撥的時候，輸入照撥的畫成開關
    fn board_now(&self, o: &Opened) -> bench::Bench {
        let mut b = to_draw(&o.slots, &o.lit);
        if let Some(p) = self.play_on(o) {
            for (s, d) in o.slots.iter().zip(&mut b.parts) {
                if let Some(i) = p.input(&o.tree, s) {
                    (d.kind, d.bits) = (db::Kind::Switch, p.bits(i, o.now()));
                }
            }
        }
        bench::Bench {
            board: b,
            states: (o.machine.as_ref()).map(|m| states(m, o.now())),
        }
    }

    pub(super) fn board_toggle(&mut self, cx: &mut Context<Self>) {
        self.chip.board.off = !self.chip.board.off;
        self.chip.board.playing = None;
        cx.notify();
    }

    /// 工具列的「板子」：這個檔接得出板子才有
    pub(super) fn board_button(&self, o: &Opened, cx: &mut Context<Self>) -> Option<Button> {
        (!o.slots.is_empty()).then(|| {
            Button::new("chip-board")
                .ghost()
                .small()
                .label("板子")
                .selected(!self.chip.board.off)
                .tooltip("把輸入接上開關、輸出接上燈，照游標那一刻的值亮")
                .on_click(cx.listener(|r, _, _, cx| r.board_toggle(cx)))
        })
    }

    /// 上一步、下一步：游標跳到板子上有東西變的地方
    fn board_step(&mut self, fwd: bool, cx: &mut Context<Self>) {
        self.chip.board.playing = None;
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let ids = cb::ids(&o.slots, o.machine.as_ref());
        let from = o.now();
        if self.play_step(from, fwd, cx) {
            return;
        }
        let none = if fwd {
            "後面沒有變化了"
        } else {
            "前面沒有變化了"
        };
        self.chip_jump(move |w| w.edge(&ids, from, fwd), none, cx);
    }

    fn board_rewind(&mut self, cx: &mut Context<Self>) {
        self.chip.board.playing = None;
        if let Some(o) = self.chip.wave_mut() {
            o.cursor = Some(o.start);
            o.win = cw::show(o.win, o.start, o.range);
        }
        self.chip_changed(cx);
    }

    /// 播放／暫停；停在最後一個變化時再按一次從頭來
    fn board_play(&mut self, cx: &mut Context<Self>) {
        let b = &mut self.chip.board;
        if b.playing.take().is_some() {
            return cx.notify();
        }
        b.runs += 1;
        let run = b.runs;
        b.playing = Some(run);
        cx.notify();
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let ids = cb::ids(&o.slots, o.machine.as_ref());
        let (wave, range, start) = (o.wave.clone(), o.range, o.start);
        cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                // 播到一半點了波形：從點的那裡接著走（同手機）
                let now = this.update(cx, |r, _| {
                    let o = r.chip.wave_mut();
                    (o.filter(|o| Arc::ptr_eq(&o.wave, &wave))).and_then(|o| o.cursor)
                });
                let from = now.ok().flatten().unwrap_or(start);
                let (w, i) = (wave.clone(), ids.clone());
                let got = cx
                    .background_executor()
                    .spawn(async move {
                        let mut w = w.lock().map_err(|_| "波形檔壞了，請再開一次".to_string())?;
                        cb::play(&mut w, &i, from, range)
                    })
                    .await;
                let at = match got {
                    Ok(None) if first => Ok(Some(start)),
                    x => x,
                };
                first = false;
                let go = this.update(cx, |r, cx| {
                    let c = &mut r.chip;
                    if c.board.playing != Some(run) {
                        return false;
                    }
                    let Some(o) = c.wave_mut().filter(|o| Arc::ptr_eq(&o.wave, &wave)) else {
                        c.board.playing = None;
                        return false;
                    };
                    let on = match at {
                        Ok(Some(t)) => {
                            o.cursor = Some(t);
                            o.win = cw::show(o.win, t, o.range);
                            true
                        }
                        Ok(None) => false,
                        Err(e) => {
                            c.note = Some(e.into());
                            false
                        }
                    };
                    if !on {
                        c.board.playing = None;
                    }
                    r.chip_changed(cx);
                    on
                });
                if !matches!(go, Ok(true)) {
                    return;
                }
                (cx.background_executor())
                    .timer(Duration::from_millis(STEP_MS))
                    .await;
            }
        })
        .detach();
    }

    /// 點零件：波形上選起那條（沒勾的加進來）；點狀態：跳到下一次走進去的那一刻
    fn board_pick(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y, w, _) = local(&self.chip.board.area, at);
        let fit = self.chip_fit();
        let Some(Doc::Wave(o)) = self.chip.cur.as_ref() else {
            return;
        };
        let (i, bit) = match self.board_now(o).hit(w, x, y) {
            Some(bench::Hit::Part(i, bit)) => (i, bit),
            Some(bench::Hit::State(i)) => return self.board_enter(i, cx),
            None => return,
        };
        self.play_flip(i, bit);
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        for &id in &o.slots[i].sigs {
            if !o.picked.contains(&id) {
                o.picked.push(id);
            }
        }
        o.sel = o.slots[i].sigs.first().copied();
        o.reveal(fit);
        self.chip_changed(cx);
    }

    fn board_enter(&mut self, i: usize, cx: &mut Context<Self>) {
        self.chip.board.playing = None;
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let Some(m) = &o.machine else { return };
        let name = m.states[i].name.clone();
        match m.enter(i, o.now()) {
            Some(t) => {
                o.cursor = Some(t);
                o.win = cw::show(o.win, t, o.range);
            }
            None => self.chip.note = Some(format!("這段波形沒走進「{name}」").into()),
        }
        self.chip_changed(cx);
    }

    /// 波形上面那塊；收起來、接不出板子、還沒量到寬度時沒有
    pub(super) fn board_view(
        &self,
        o: &Opened,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let w = self.chip.area.get().size.width;
        let none = o.slots.is_empty() && o.machine.is_none();
        if none || self.chip.board.off || unpx(w) <= 0. {
            return None;
        }
        let board = self.board_now(o);
        let play = self.play_on(o);
        // 第一次跑還沒回來、沒跑成：開著的還是原來的波形，在這裡說
        let first = self.play_first(o);
        let h = board.height(f64::from(unpx(w)), &EstMeasurer) as f32;
        let pane = if o.machine.is_some() {
            &split::CHIP_FSM
        } else {
            &split::CHIP_BOARD
        };
        // 拖不過圖自己的高，再高也是空的
        let most = self.pane_max(pane).min(h);
        let area_h = self.pane_to(pane, h.min(pane.def), most);
        let playing = self.chip.board.playing.is_some();
        let step = |id: &'static str, icon, tip: &'static str| {
            (Button::new(id).ghost().small()).icon(icon).tooltip(tip)
        };
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .pb(px(4.))
            .flex_wrap()
            .child(
                step("board-first", Lucide::SkipBack, "回到開頭")
                    .on_click(cx.listener(|r, _, _, cx| r.board_rewind(cx))),
            )
            .child(
                step(
                    "board-prev",
                    Lucide::ChevronLeft,
                    if play.is_some() {
                        "上一拍"
                    } else {
                        "上一步"
                    },
                )
                .on_click(cx.listener(|r, _, _, cx| r.board_step(false, cx))),
            )
            .child(
                Button::new("board-play")
                    .ghost()
                    .small()
                    .icon(if playing { Lucide::Pause } else { Lucide::Play })
                    .label(if playing { "暫停" } else { "播放" })
                    .on_click(cx.listener(|r, _, _, cx| r.board_play(cx))),
            )
            .child(
                step(
                    "board-next",
                    Lucide::ChevronRight,
                    if play.is_some() {
                        "下一拍"
                    } else {
                        "下一步"
                    },
                )
                .on_click(cx.listener(|r, _, _, cx| r.board_step(true, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .pl(px(8.))
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child({
                        let t = o.now();
                        let at = cw::fmt_time(o.scale, t);
                        match play {
                            Some(p) => format!("第 {} 拍（{at}）", p.beat(t)),
                            None if first.is_some() => first.unwrap_or_default(),
                            None if o.machine.is_some() => {
                                format!("{at} · 點狀態跳到走進去的那一刻，點零件選那條波形")
                            }
                            None => format!(
                                "{at} · 開關是輸入、燈是輸出 · 點零件，下面的波形就選那一條"
                            ),
                        }
                    }),
            )
            .children(self.play_button(o, cx));
        let colors = chip_theme::WAVE;
        let paint = surface(self.chip.board.area.clone(), move |b, window, cx| {
            let font = window.text_style().font();
            // 量字跟算高度用同一個，條件字放在哪才會一樣
            for ((x, y), prims) in
                board.layers(f64::from(unpx(b.size.width)), &colors, &EstMeasurer)
            {
                let at = b.origin + gpui_kit::point(px(x as f32), px(y as f32));
                for p in prims {
                    qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, at, window, cx);
                }
            }
        });
        Some(
            div()
                .flex_none()
                .pb(px(8.))
                .child(bar)
                .children(play.map(|p| self.play_bar(p, o, t, cx)))
                .child(
                    div()
                        .id("chip-board-area")
                        .max_h(px(area_h))
                        .overflow_y_scroll()
                        .rounded(px(6.))
                        .bg(rgb(chip_theme::COLORS.bg))
                        .cursor_pointer()
                        .on_click(cx.listener(|r, e: &gpui_kit::ClickEvent, _, cx| {
                            r.board_pick(e.position(), cx)
                        }))
                        .child(div().h(px(h)).w_full().flex().child(paint)),
                )
                // 圖本來就矮的沒得拖
                .children((h > pane.min).then(|| self.splitter_to(pane, area_h, most, t, cx)))
                .children(o.machine.as_ref().map(|m| {
                    div()
                        .pt(px(6.))
                        // 窄的時候句子一行兩行換來換去，波形會跟著跳：先留兩行
                        .when(unpx(w) < 620., |d| d.min_h(px(46.)))
                        .text_size(tx(13.))
                        .text_color(rgb(t.fg))
                        .child(m.say(o.now()))
                }))
                .into_any_element(),
        )
    }
}
