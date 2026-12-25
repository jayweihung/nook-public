//! 晶片頁的分頁列：主畫面（波形、原始碼、版圖、電路圖）一頁、說明一頁，同一個設計的波形和原始碼互相一鍵切過去；
//! 順序固定原始碼 → 波形 → 說明，切過去分頁列不變。開的是範例時，它有檔的每一步（模型、原始碼、波形、電路圖、版圖）都在上面。
//! 照 qt-app 持股頁那排分頁（細的一排、選中的字深、底下一條線）；外面的波形軟體（Vivado、Surfer）也是主畫面拿整塊，
//! 說明另開，不跟波形擠同一個畫面。Tab／Shift＋Tab 輪流切。

use std::path::PathBuf;

use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, FontWeight, SharedString};

use super::{src, Doc};
use crate::theme::{px, tx, Tokens};
use crate::Root;

#[derive(Clone, PartialEq)]
pub(super) enum Tab {
    /// 這個檔的主畫面
    Main,
    /// 說明（範例說明、怎麼看、語法說明）
    About,
    /// 同一個設計的波形（開過的那個）
    Wave(PathBuf),
    /// 同一個設計的原始碼
    Src(String, String),
    /// 同一個設計跑完、還沒下載的波形（run id）：點了才下載
    Fetch(String),
    /// 同一個範例的另一步：範例的 id、第幾個檔
    Step(String, usize),
    /// 這個範例改數值看曲線（範例的 id）
    Sweep(String),
    /// 這個範例自己寫 Verilog 跟標準答案比（範例的 id）
    Write(String),
    /// 這個範例的動手題（範例的 id）：題目在旁邊，波形、板子照樣看得到
    Labs(String),
}

impl Root {
    /// 現在這個檔有哪些分頁；只有一頁就不畫分頁列
    pub(super) fn chip_tab_list(&self, d: &Doc) -> Vec<(SharedString, Tab)> {
        let mut v: Vec<(SharedString, Tab)> = Vec::new();
        let ex = self.ex_card_for(d.path());
        // 開的是範例的檔：它有的每一步都放上來，不用回清單再點
        let steps = self.ex_step_tabs(d.path());
        let labs = (self.jr_has(d.path())).map(|id| ("動手題".into(), Tab::Labs(id)));
        let sweep = (self.sweep_has(d.path())).map(|id| ("改數值".into(), Tab::Sweep(id)));
        let write = (self.write_has(d.path())).map(|id| ("自己寫".into(), Tab::Write(id)));
        if steps.len() > 1 || sweep.is_some() || write.is_some() {
            v.extend(steps);
            v.extend(sweep);
            v.extend(write);
            v.extend(labs);
            v.push(("說明".into(), Tab::About));
            return v;
        }
        match d {
            // 原始碼、波形、說明：不管開的是哪一個，順序和名字都一樣（站長 12/20：換來換去不直覺）
            Doc::Wave(_) => {
                let src = self.sim_design_of_wave(d.path()).and_then(|design| {
                    let f = self.sim_first_src(design)?;
                    Some(Tab::Src(design.to_owned(), f))
                });
                if let Some(src) = src {
                    v.push(("原始碼".into(), src));
                }
                v.push(("波形".into(), Tab::Main));
                v.extend(labs);
                v.push(("說明".into(), Tab::About));
            }
            Doc::Scope(_) => {
                v.push(("示波器".into(), Tab::Main));
                v.push(("說明".into(), Tab::About));
            }
            Doc::Src(s) => {
                v.push(("原始碼".into(), Tab::Main));
                if let Some(w) = self.sim_wave_of(&s.path) {
                    v.push(("波形".into(), Tab::Wave(w)));
                } else if let Some(run) = self.sim_wave_run_of(&s.path) {
                    v.push(("波形".into(), Tab::Fetch(run.id.clone())));
                }
                if ex || s.has_gloss() {
                    v.push(("說明".into(), Tab::About));
                }
            }
            Doc::Gds(_) | Doc::Sch(_) => {
                let main = if matches!(d, Doc::Gds(_)) {
                    "版圖"
                } else {
                    "電路圖"
                };
                v.push((main.into(), Tab::Main));
                if ex {
                    v.push(("說明".into(), Tab::About));
                }
            }
        }
        v
    }

    /// 現在看的是哪個分頁
    fn chip_tab_now(&self) -> Tab {
        match self.drilling() {
            _ if self.chip.about => Tab::About,
            Some(d) => Tab::Labs(d.ex.clone()),
            None if self.sweeping().is_some() => {
                Tab::Sweep(self.chip.sweep.ex().unwrap_or_default().into())
            }
            None => match self.writing() {
                Some(w) => Tab::Write(w.ex.clone()),
                None => Tab::Main,
            },
        }
    }

    pub(super) fn chip_tab_go(&mut self, tab: Tab, cx: &mut Context<Self>) {
        // 說明是蓋上去看一下，關掉還在原來那頁
        if tab != Tab::About {
            self.chip.jr.drill_on = false;
            self.chip.sweep.on = false;
            self.chip.write.on = false;
        }
        match tab {
            Tab::Main => self.chip.about = false,
            Tab::About => self.chip.about = true,
            Tab::Wave(p) => {
                self.chip.about = false;
                self.chip_open(p, cx);
            }
            Tab::Src(design, file) => {
                self.chip.about = false;
                self.sim_src(design, file, None, cx);
            }
            Tab::Step(id, file) => {
                self.chip.about = false;
                self.ex_open_file(&id, file, cx);
            }
            Tab::Sweep(id) => {
                self.chip.about = false;
                self.sweep_open(&id, cx);
            }
            Tab::Write(id) => {
                self.chip.about = false;
                self.write_open(&id, cx);
            }
            Tab::Labs(id) => {
                self.chip.about = false;
                self.jr_drill(&id, None, cx);
            }
            Tab::Fetch(id) => {
                self.chip.about = false;
                self.sim_wave_by_id(&id, cx);
            }
        }
        cx.notify();
    }

    /// Tab／Shift＋Tab：輪流切到下一個／上一個分頁；只有一頁回 false（Tab 照常給元件換焦點）
    pub(super) fn chip_tab_step(&mut self, back: bool, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.chip.cur.as_ref() else {
            return false;
        };
        let list = self.chip_tab_list(d);
        if list.len() < 2 {
            return false;
        }
        let now = self.chip_tab_now();
        let i = list.iter().position(|(_, t)| *t == now).unwrap_or(0);
        let n = list.len();
        let j = if back { (i + n - 1) % n } else { (i + 1) % n };
        let tab = list[j].1.clone();
        self.chip_tab_go(tab, cx);
        true
    }

    /// 分頁列（標題列底下）
    pub(super) fn chip_tabs(
        &self,
        d: &Doc,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let list = self.chip_tab_list(d);
        if list.len() < 2 {
            return None;
        }
        let now = self.chip_tab_now();
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .pb(px(6.))
                .mb(px(12.))
                .border_b_1()
                .border_color(rgb(t.line))
                .children(list.into_iter().enumerate().map(|(i, (label, tab))| {
                    let on = tab == now;
                    div()
                        .id(("chip-tab", i))
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .text_size(tx(13.))
                        .cursor_pointer()
                        .text_color(rgb(if on { t.fg } else { t.muted }))
                        .when(on, |d| d.bg(rgb(t.sel)).font_weight(FontWeight::MEDIUM))
                        .when(!on, |d| d.hover(|d| d.text_color(rgb(t.fg))))
                        .child(label)
                        .on_click(cx.listener(move |r, _, _, cx| r.chip_tab_go(tab.clone(), cx)))
                }))
                .child(
                    div()
                        .flex_1()
                        .text_right()
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child("Tab 切換"),
                )
                .into_any_element(),
        )
    }

    /// 「說明」分頁的內容
    pub(super) fn chip_about(&self, d: &Doc, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("chip-about")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(16.))
            // 這個設計的範例說明（看哪裡、出處）在前：比每個設計都一樣的操作說明、語法說明有用
            .children(
                self.ex_card(t, cx)
                    .map(|c| c.w_full().ml(px(0.)).flex_none()),
            )
            .children(match d {
                Doc::Wave(_) => Some(self.wave_help(t, cx)),
                Doc::Scope(_) => Some(self.scope_help(t, cx)),
                Doc::Src(s) => s.has_gloss().then(|| src::gloss(s, t)),
                Doc::Gds(_) | Doc::Sch(_) => None,
            })
            .into_any_element()
    }
}
