//! 自己撥開關再跑（#1147）：板子上的開關照游標那一拍撥，按「跑一次」送出去，回來換成新的波形、停在同一拍。
//! 撥了什麼、跑到哪在 `nook_core::play`（手機同一份），這裡只接畫面。

use std::path::Path;
use std::time::Duration;

use nook_core::eda::{self, ViewTime, WaveSave};
use nook_core::play::{Play, Tone};

use super::*;

#[derive(Default)]
pub(super) struct Panel {
    pub(super) now: Option<Play>,
    /// 從哪個波形開始的（範例原來的那個）
    from: PathBuf,
    /// 換成新跑的波形時，照原本勾的訊號、時間
    keep: Option<(PathBuf, WaveSave)>,
}

impl Root {
    /// 開著的就是自己撥的那個波形
    pub(super) fn play_on(&self, o: &Opened) -> Option<&Play> {
        (self.chip.board.play.now.as_ref()).filter(|p| p.wave() == Some(&o.path))
    }

    /// 「看哪裡」的標題：裡面寫的時間是範例那份波形的，自己撥出來的對不上，講清楚是哪一份
    pub(super) fn play_look(&self) -> &'static str {
        match self.chip.cur.as_ref() {
            Some(Doc::Wave(o)) if self.play_on(o).is_some() => "看哪裡（講的是原來的波形）",
            _ => "看哪裡",
        }
    }

    /// 第一次跑還沒有波形：在等、沒跑成的那句
    pub(super) fn play_first(&self, o: &Opened) -> Option<String> {
        let p = self.chip.board.play.now.as_ref()?;
        let v = (p.wave().is_none() && self.ex_of(&o.path)?.id == p.ex).then(|| p.view())?;
        matches!(v.tone, Tone::Busy | Tone::Bad).then_some(v.say)
    }

    pub(super) fn play_kept(&mut self, path: &Path) -> Option<WaveSave> {
        let k = self.chip.board.play.keep.take()?;
        (k.0 == path).then_some(k.1)
    }

    /// 板子那排的「自己撥」：範例可以撥才有；在撥的時候再按一次回原來的波形
    pub(super) fn play_button(&self, o: &Opened, cx: &mut Context<Self>) -> Option<Button> {
        let x = self.ex_of(&o.path).filter(|x| x.playable().is_some())?;
        if self.drilling().is_some() {
            return None;
        }
        let on = self.play_on(o).is_some();
        let p = self.chip.board.play.now.as_ref();
        // 第一次還在跑：開著的還是原來的波形
        let first = !on && p.is_some_and(|p| p.ex == x.id && p.wave().is_none() && p.view().busy);
        Some(
            Button::new("play-on")
                .small()
                .map(|b| if on { b.ghost() } else { b.primary() })
                .label(if on {
                    "看原來的波形"
                } else {
                    "自己撥"
                })
                .loading(first)
                .disabled(first)
                .tooltip(if on {
                    "回範例原來那個波形；撥過的留著"
                } else {
                    "開關自己撥，真的再跑一次看燈怎麼變"
                })
                .on_click(cx.listener(|r, _, _, cx| r.play_toggle(cx))),
        )
    }

    fn play_toggle(&mut self, cx: &mut Context<Self>) {
        let Some(Doc::Wave(o)) = self.chip.cur.as_ref() else {
            return;
        };
        if self.play_on(o).is_some() {
            let from = self.chip.board.play.from.clone();
            return self.chip_open(from, cx);
        }
        let Some(x) = self.ex_of(&o.path) else { return };
        let (id, path) = (x.id.clone(), o.path.clone());
        let Some(spec) = x.playable().cloned() else {
            return;
        };
        let b = &mut self.chip.board.play;
        if let Some(w) = (b.now.as_ref().filter(|p| p.ex == id)).and_then(|p| p.wave()) {
            let w = w.to_owned();
            return self.chip_open(w, cx);
        }
        b.from = path;
        // 先照沒撥過的跑一次，燈才對得上開關
        let mut p = Play::new(&id, spec);
        p.run();
        b.now = Some(p);
        self.play_pump(cx);
    }

    /// 點到第 `slot` 個零件的第 `bit` 位：是輸入就撥過去
    pub(super) fn play_flip(&mut self, slot: usize, bit: Option<usize>) {
        let Some(Doc::Wave(o)) = self.chip.cur.as_ref() else {
            return;
        };
        let Some(i) = (self.play_on(o)).and_then(|p| p.input(&o.tree, &o.slots[slot])) else {
            return;
        };
        let t = o.now();
        if let (Some(p), Some(k)) = (&mut self.chip.board.play.now, bit) {
            p.flip(i, k as u32, t);
        }
    }

    /// 在撥的時候，上一步、下一步是一拍一拍走；不是在撥回 false
    pub(super) fn play_step(&mut self, from: u64, fwd: bool, cx: &mut Context<Self>) -> bool {
        let Some(Doc::Wave(o)) = self.chip.cur.as_ref() else {
            return false;
        };
        let Some(p) = self.play_on(o) else {
            return false;
        };
        let to = p.turn_beat(from, fwd, o.range.1);
        if to.is_none() && fwd {
            self.chip.note = Some("到最後一拍了；按「多跑幾拍」再往後看".into());
        }
        if let (Some(t), Some(o)) = (to, self.chip.wave_mut()) {
            o.cursor = Some(t);
            o.win = cw::show(o.win, t, o.range);
        }
        self.chip_changed(cx);
        true
    }

    fn play_do(&mut self, f: impl FnOnce(&mut Play), cx: &mut Context<Self>) {
        if let Some(p) = &mut self.chip.board.play.now {
            f(p);
        }
        self.play_pump(cx);
    }

    fn play_stop(&mut self, cx: &mut Context<Self>) {
        let id = self.chip.board.play.now.as_mut().and_then(Play::stop);
        if let (Some(id), Some(api)) = (id, self.api.clone()) {
            (cx.background_executor())
                .spawn(async move { api.eda_cancel(&id) })
                .detach();
        }
        cx.notify();
    }

    /// 送出去、看跑到哪，一步一步到跑完
    fn play_pump(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let (Some(api), Some(dir)) = (self.api.clone(), eda::dir()) else {
            return;
        };
        let Some((want, ms)) = self.chip.board.play.now.as_mut().and_then(Play::ask) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let bg = cx.background_executor().clone();
            bg.timer(Duration::from_millis(ms)).await;
            let (a, w) = (api.clone(), want.clone());
            let got = bg.spawn(async move { a.eda_play(&w, &dir) }).await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let Some(p) = &mut r.chip.board.play.now else {
                    return;
                };
                let was = p.wave().map(Path::to_path_buf);
                let done = p.got(&want, got);
                // 跑完或失敗：說明頁最近那筆換成這次，不留著上一筆
                if !p.view().busy {
                    r.sim_runs(cx);
                }
                if done {
                    r.play_show(was, cx);
                }
                r.play_pump(cx);
            });
        })
        .detach();
    }

    /// 跑完了：還在看板子就換成新的波形（勾的訊號、停在哪一拍照舊）；去看別的、回原來的波形了就不拉回來
    fn play_show(&mut self, was: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some((id, new)) = (self.chip.board.play.now.as_ref())
            .and_then(|p| Some((p.ex.clone(), p.wave()?.to_owned())))
        else {
            return;
        };
        if let Some(x) = self.ex_shown(&new, &id) {
            let (title, design) = (x.title.clone(), x.seen_name().into_owned());
            let title = SharedString::from(format!("自己撥：{title}"));
            self.chip.titles.insert(new.clone(), title);
            self.sim_from(new.clone(), &design, "自己撥開關跑的波形".into());
        }
        let from = self.chip.board.play.from.clone();
        let Some(Doc::Wave(o)) = self.chip.cur.as_ref() else {
            return;
        };
        let again = was.as_ref() == Some(&o.path);
        let first = was.is_none() && o.path == from;
        if !(again || first) || self.chip.loading || self.drilling().is_some() {
            return;
        }
        if again {
            let picked: Vec<_> = o.picked.iter().map(|&i| (i, o.rx(i))).collect();
            // 看整段的，換了長度照樣看整段
            let win = if o.win == cw::full_window(o.range) {
                (0, u64::MAX)
            } else {
                o.win
            };
            let t = ViewTime {
                win,
                cursor: o.cursor,
                cursor2: o.cursor2,
                marks: o.marks.clone(),
            };
            let view = WaveSave::new(&o.tree, o.scale, &picked, t);
            self.chip.board.play.keep = Some((new.clone(), view));
            // 上一次跑的不留在「開過的」和「返回」
            self.chip.files.retain(|f| Some(f) != was.as_ref());
            self.chip.backing = true;
        }
        self.chip_open(new, cx);
    }

    /// 在撥的時候多的那塊：現在怎樣、撥過哪幾次、跑
    pub(super) fn play_bar(
        &self,
        p: &Play,
        o: &Opened,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let v = p.view_at(&o.tree, &o.slots, &o.lit);
        let small =
            |id: &'static str, label: &'static str| Button::new(id).ghost().small().label(label);
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.))
                    .text_size(tx(13.))
                    .text_color(rgb(match v.tone {
                        Tone::Calm | Tone::Busy => t.muted,
                        Tone::Stale => t.fg,
                        Tone::Bad => t.warn,
                    }))
                    .child(v.say),
            )
            .when(!v.pokes.is_empty(), |d| {
                d.child(
                    small("play-clear", "全部清掉")
                        .on_click(cx.listener(|r, _, _, cx| r.play_do(Play::clear, cx))),
                )
            })
            .child(
                small("play-more", "多跑幾拍")
                    .disabled(!v.can_more)
                    .tooltip("開關不動，再往後跑 8 拍")
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.play_do(
                            |p| {
                                p.more();
                            },
                            cx,
                        )
                    })),
            )
            .child(if v.busy {
                (small("play-stop", "不等了")).on_click(cx.listener(|r, _, _, cx| r.play_stop(cx)))
            } else {
                (Button::new("play-run").small().label("跑一次"))
                    .map(|b| {
                        if v.tone == Tone::Calm {
                            b.ghost()
                        } else {
                            b.primary()
                        }
                    })
                    .tooltip("照現在撥的真的模擬一次")
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.play_do(
                            |p| {
                                p.run();
                            },
                            cx,
                        )
                    }))
            });
        let chips = v.pokes.into_iter().enumerate().map(|(k, s)| {
            Button::new(("play-poke", k))
                .outline()
                .xsmall()
                .icon(Lucide::X)
                .label(s)
                .tooltip("拿掉這一次")
                .on_click(cx.listener(move |r, _, _, cx| r.play_do(|p| p.remove(k), cx)))
        });
        div()
            .pb(px(6.))
            .child(row)
            .child(
                div()
                    .id("play-pokes")
                    .max_h(px(64.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .children(chips),
            )
            .into_any_element()
    }
}
