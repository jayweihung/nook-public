//! 晶片頁的分頁列：主畫面（波形、原始碼、版圖、電路圖）一頁、說明一頁，同一個設計的波形和原始碼互相一鍵切過去；
//! 順序固定原始碼 → 波形 → 說明，切過去分頁列不變。開的是範例時，它有檔的每一步（模型、原始碼、波形、電路圖、版圖）都在上面。
//! 照 qt-app 持股頁那排分頁（細的一排、選中的字深、底下一條線）；外面的波形軟體（Vivado、Surfer）也是主畫面拿整塊，
//! 說明另開，不跟波形擠同一個畫面。Tab／Shift＋Tab 輪流切。

use std::path::PathBuf;

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, FontWeight, SharedString};
use nook_core::eda::Leaf;

use super::{src, Doc};
use crate::theme::{px, tx, Tokens};
use crate::Root;

#[derive(Clone, PartialEq)]
pub(super) enum Tab {
    /// 這個檔的主畫面
    Main,
    /// 說明（範例說明、怎麼看、語法說明）
    About,
    /// 整頁都是字的：從原理推、實際接
    Leaf(Leaf),
    /// 同一個設計的波形（開過的那個）
    Wave(PathBuf),
    /// 同一個設計的原始碼
    Src(String, String),
    /// 同一個設計跑完、還沒下載的波形（run id）：點了才下載
    Fetch(String),
    /// 同一個範例的另一步：範例的 id、第幾個檔
    Step(String, usize),
    /// 這個設計合成的電路圖：合成過就開，還沒有就先跑
    Circuit(String),
    /// 這個範例改數值看曲線（範例的 id）
    Sweep(String),
    /// 這個範例自己寫 Verilog 跟標準答案比（範例的 id）
    Write(String),
    /// 這個範例的動手題（範例的 id）：題目在旁邊，波形、板子照樣看得到
    Labs(String),
}

/// 分頁列右邊的一行字，太長截掉。`bad` 是沒弄成的原因：靠左（靠右的話截掉時會少掉開頭），停在上面看全文
pub(super) fn one_line(text: SharedString, bad: bool, t: &Tokens) -> impl IntoElement {
    let full = text.clone();
    div()
        .id("chip-doing")
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(tx(12.))
        .text_color(rgb(if bad { t.warn } else { t.muted }))
        .child(text)
        .when(!bad, |d| d.text_right())
        .when(bad, |d| {
            d.pl(px(8.))
                .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
        })
}

impl Root {
    /// 現在這個檔有哪些分頁；只有一頁就不畫分頁列
    pub(super) fn chip_tab_list(&self, d: &Doc) -> Vec<(SharedString, Tab)> {
        let mut v = self.tabs_of(d);
        let about = v.iter().position(|(_, tab)| *tab == Tab::About);
        if let Some(i) = about {
            let leaves = self.leaves(d.path()).into_iter();
            v.splice(i..i, leaves.map(|l| (l.name().into(), Tab::Leaf(l))));
        }
        v
    }

    fn tabs_of(&self, d: &Doc) -> Vec<(SharedString, Tab)> {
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
                // 自己的設計合成的：旁邊就是它的原始碼
                let src = self.sim_src_tab(d.path());
                v.extend(src.map(|s| ("原始碼".into(), s)));
                v.push((main.into(), Tab::Main));
                if ex {
                    v.push(("說明".into(), Tab::About));
                }
            }
        }
        v
    }

    /// 模擬機跑出來的電路圖是哪個設計的：開它的第一個原始碼
    fn sim_src_tab(&self, path: &std::path::Path) -> Option<Tab> {
        let design = self.sim_netlist_of(path)?;
        Some(Tab::Src(design.into(), self.sim_first_src(design)?))
    }

    /// 現在看的是哪個分頁
    pub(super) fn chip_tab_now(&self) -> Tab {
        match self.drilling() {
            _ if self.chip.about => self.leaf_now().map_or(Tab::About, Tab::Leaf),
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
        if !matches!(tab, Tab::About | Tab::Leaf(_)) {
            self.chip.jr.drill_on = false;
            self.chip.sweep.on = false;
            self.chip.write.on = false;
        }
        match tab {
            Tab::Main => self.chip.about = false,
            Tab::About => (self.chip.about, self.chip.leaf.on) = (true, None),
            Tab::Leaf(l) => self.leaf_open(l, cx),
            Tab::Wave(p) => {
                self.chip.about = false;
                self.last_step();
                self.chip_open(p, cx);
            }
            Tab::Src(design, file) => {
                self.chip.about = false;
                self.last_step();
                self.sim_src(design, file, None, cx);
            }
            Tab::Step(id, file) => {
                self.chip.about = false;
                self.ex_open_file(&id, file, cx);
            }
            Tab::Circuit(design) => {
                self.chip.about = false;
                self.sim_sch(design, None, cx);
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
        // 還沒合成過的電路圖要點了才跑：按 Tab 經過就跳過
        let next = (1..n).map(|k| if back { i + n - k } else { i + k } % n);
        let Some(j) = { next }.find(|&j| match &list[j].1 {
            Tab::Circuit(d) => self.sim_synthed(d),
            _ => true,
        }) else {
            return true;
        };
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
        // 這一步不只一個檔：分頁列底下再一排，點了換
        let beside = (now == Tab::Main)
            .then(|| self.ex_beside(d.path()))
            .filter(|v| !v.is_empty());
        let more = beside.map(|v| {
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .gap(px(4.))
                .mb(px(12.))
                .children(v.into_iter().map(|(label, tab, on)| {
                    div()
                        .id(SharedString::from(format!("chip-beside-{label}")))
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(6.))
                        .text_size(tx(12.))
                        .cursor_pointer()
                        .text_color(rgb(if on { t.fg } else { t.muted }))
                        .when(on, |d| d.bg(rgb(t.sel)))
                        .when(!on, |d| {
                            d.hover(|d| d.text_color(rgb(t.fg))).on_click(
                                cx.listener(move |r, _, _, cx| r.chip_tab_go(tab.clone(), cx)),
                            )
                        })
                        .child(label)
                }))
        });
        let tabs = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .pb(px(6.))
            .mb(px(if more.is_some() { 8. } else { 12. }))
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
                // 右邊只寫一件事：範例的另一步在下載 → 模擬、電路圖在準備或沒弄成 → 那一步沒下載成。
                // 左欄這時是訊號，只有這裡看得到。高度固定，換字時底下不跳
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(26.))
                    .items_center()
                    .justify_end()
                    .child(self.tab_doing(d.path(), t, cx)),
            );
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .child(tabs)
                .children(more)
                .into_any_element(),
        )
    }

    fn tab_doing(&self, path: &std::path::Path, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        if let Some(x) = self.ex_doing(path, t, cx) {
            return x;
        }
        let sim = self.sim_doing();
        if let Some(x) = (sim.is_none().then(|| self.ex_failed(path, t, cx))).flatten() {
            return x;
        }
        let (text, bad) = sim.unwrap_or(("Tab 切換".into(), false));
        one_line(text, bad, t).into_any_element()
    }

    /// 「說明」分頁的內容
    pub(super) fn chip_about(&self, d: &Doc, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        if self.chip.leaf.on.is_some() {
            return self.leaf_view(t, cx);
        }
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
