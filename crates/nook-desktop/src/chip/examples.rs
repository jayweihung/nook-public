//! 晶片頁左欄的「範例」（#687，型別和下載在 nook_core::eda）：後端固定的教學案例照入門、基礎、進階分組，
//! 點一個就把整包檔下載到快取（核過 sha256），用晶片頁同一條 chip_open 打開 `open` 那個檔，底下說比喻、看哪裡、術語；
//! 點開的範例底下固定五步 SystemC 模型 → RTL → 波形 → 電路圖 → 版圖（nook_core::eda::STEPS，缺的灰掉寫原因），
//! 有登記設計的接著放模擬的鈕和紀錄（#782：原本另一塊「模擬」列的設計就是這幾個範例的，併進來；
//! 不屬任何範例的設計留在「我的設計」）。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, FontWeight, SharedString};
use nook_core::api::ApiError;
use nook_core::eda::{self, Example};

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use crate::theme::{px, tx, Tokens};
use crate::{ui, Root};

#[derive(Default)]
pub(crate) struct Examples {
    /// None：還沒讀（畫晶片頁時讀一次）
    list: Option<Vec<Example>>,
    loading: bool,
    /// 點開的那個（左欄標起來）
    pick: Option<String>,
    /// 範例打開的檔和是哪個範例：晶片頁現在開的就是它時，畫面右邊放那個範例的說明（關掉或開別的檔就不放）。
    /// 照這裡的 id 找說明，不照 pick：點了別的範例下載失敗時，pick 換了但畫面還是原來的檔
    shown: Option<(PathBuf, String)>,
    /// 正在下載的那個
    fetching: Option<String>,
    note: Option<SharedString>,
    /// 按過標題收合、展開；None 照預設（沒開檔或正在看範例才展開）
    open: Option<bool>,
}

impl Root {
    /// 每次畫晶片頁：還沒讀就讀
    pub(super) fn ex_prepare(&mut self, cx: &mut Context<Self>) {
        let e = &self.chip.ex;
        if e.list.is_none() && !e.loading && self.api.is_some() {
            self.ex_load(cx);
        }
    }

    pub(super) fn ex_load(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        self.chip.ex.loading = true;
        self.chip.ex.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_examples() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let e = &mut r.chip.ex;
                e.loading = false;
                // 讀不到也當讀過（不然每次畫都再打一次），按「模擬」的「重新整理」再讀
                let (list, note): (_, Option<SharedString>) = match got {
                    Ok(v) => (v, None),
                    Err(ApiError::Http(404)) => (Vec::new(), Some("後端還沒有範例清單".into())),
                    Err(err) => (Vec::new(), Some(eda::error_text(&err).into())),
                };
                // 測試用：NOOK_OPEN=chip:<範例 id> 讀到清單就打開那個範例
                #[cfg(debug_assertions)]
                let auto = std::env::var("NOOK_OPEN").ok().and_then(|s| {
                    let id = s.strip_prefix("chip:")?.to_owned();
                    list.iter().find(|x| x.id == id).cloned()
                });
                (e.list, e.note) = (Some(list), note);
                #[cfg(debug_assertions)]
                if let Some(x) = auto {
                    r.ex_open(x, None, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Natasha 的連結：開那個設計（名字照 [`Root::chip_at`] 給她的）的那個檔、亮那一行。
    /// 登記過的原始碼照設計名讀；其他（波形、版圖、沒登記的範例）從範例開，清單還沒讀過就先讀
    pub(crate) fn chip_open_at(
        &mut self,
        design: String,
        file: String,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let ext = file.rsplit_once('.').map_or("", |(_, e)| e);
        let src = eda::SRC_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e));
        if let Some(list) = &self.chip.ex.list {
            let hit = list
                .iter()
                .find_map(|x| x.file_of(&design, &file).map(|k| (x, k)));
            match hit {
                Some((x, k)) if x.design.is_none() || !src => {
                    let mut x = x.clone();
                    x.open = x.files[k].name.clone();
                    self.ex_open(x, line, cx);
                }
                _ if src => self.sim_src(design, file, line, cx),
                _ => self.chip.note = Some(format!("範例裡沒有 {design} 的 {file}").into()),
            }
            return cx.notify();
        }
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_examples() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                // 讀不到當空的：登記過的原始碼照樣開得了
                r.chip.ex.list.get_or_insert(got.unwrap_or_default());
                r.chip_open_at(design, file, line, cx);
            });
        })
        .detach();
    }

    /// 下載整包到快取，好了用晶片頁開本機檔那條路打開 `open`；`line` 是原始碼要亮的那行
    fn ex_open(&mut self, ex: Example, line: Option<usize>, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let (title, id) = (SharedString::from(ex.title.clone()), ex.id.clone());
        // 有設計的範例：模擬的鈕和紀錄接在範例底下，選這個設計
        if let Some(d) = ex.design.clone() {
            if self.chip.sim.pick.as_deref() != Some(d.as_str()) {
                self.sim_pick(d, cx);
            }
        }
        let e = &mut self.chip.ex;
        e.pick = Some(ex.id.clone());
        e.note = None;
        let Some(dir) = eda::dir() else {
            e.note = Some("找不到快取資料夾，存不了範例".into());
            return cx.notify();
        };
        e.fetching = Some(ex.id.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.eda_example(&ex, &dir) })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.chip.ex.fetching = None;
                if !r.same_api(&api) {
                    return cx.notify();
                }
                match got {
                    Ok(p) => {
                        r.chip.titles.insert(p.clone(), title);
                        r.chip.ex.shown = Some((p.clone(), id));
                        r.chip.goto = line.map(|l| (p.clone(), l));
                        r.chip_open(p, cx);
                    }
                    Err(e) => r.chip.ex.note = Some(e.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 左欄那一塊
    pub(super) fn ex_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let e = &self.chip.ex;
        let small = |x: String| div().text_size(tx(12.)).text_color(rgb(t.muted)).child(x);
        // 開著檔、又不是在看範例時先收起來，左欄留給訊號和模擬
        let open = (e.open).unwrap_or(self.chip.cur.is_none() || e.pick.is_some());
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .pb(px(12.))
            .mb(px(8.))
            .border_b_1()
            .border_color(rgb(t.line));
        let fold = div()
            .id("ex-fold")
            .flex()
            .items_center()
            .gap(px(4.))
            .cursor_pointer()
            .child(
                Icon::new(if open {
                    Lucide::ChevronDown
                } else {
                    Lucide::ChevronRight
                })
                .size(px(14.))
                .text_color(rgb(t.muted)),
            )
            .child(div().font_weight(FontWeight::MEDIUM).child("範例"))
            .children((!open).then(|| {
                let n = e.list.as_ref().map_or(0, Vec::len);
                div()
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(format!("{n} 個"))
            }))
            .on_click(cx.listener(move |r, _, _, cx| {
                r.chip.ex.open = Some(!open);
                cx.notify();
            }));
        let s = &self.chip.sim;
        let busy = e.loading || s.loading;
        col = col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(fold)
                .child(
                    Button::new("sim-reload")
                        .ghost()
                        .xsmall()
                        .icon(Lucide::RefreshCw)
                        .loading(busy)
                        .tooltip("重新讀範例、設計和模擬紀錄")
                        .disabled(busy || self.api.is_none())
                        .on_click(cx.listener(|r, _, _, cx| r.chip_reload(cx))),
                ),
        );
        // 模擬機狀態一行（收起來也看得到）、讀設計或送模擬的錯
        if self.api.is_some() {
            col = col
                .children(s.worker.as_ref().map(|w| {
                    div()
                        .text_size(tx(12.))
                        .text_color(rgb(if w.online { t.muted } else { t.warn }))
                        .child(w.text())
                }))
                .children(
                    s.note
                        .clone()
                        .map(|n| div().text_size(tx(13.)).text_color(rgb(t.warn)).child(n)),
                );
        }
        if !open {
            return col.into_any_element();
        }
        if self.api.is_none() {
            return col
                .child(small("登入後才能看範例".into()))
                .into_any_element();
        }
        if e.loading {
            col = col.child(small("讀取中…".into()));
        }
        col = col.children(
            e.note
                .clone()
                .map(|n| div().text_size(tx(13.)).text_color(rgb(t.warn)).child(n)),
        );
        let list = e.list.as_deref().unwrap_or_default();
        // 級別的順序和「其他」core 排好了：換一級就畫一個標題
        let mut level = "";
        for (i, x) in list.iter().enumerate() {
            if x.level != level {
                level = &x.level;
                col = col.child(div().pt(px(4.)).child(small(level.to_owned())));
            }
            col = col.child(self.ex_item(i, x, t, cx));
        }
        col.into_any_element()
    }

    /// 一個範例：標題一列；下載中底下寫一行（說明在「說明」分頁，見 ex_card）
    fn ex_item(&self, i: usize, x: &Example, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let e = &self.chip.ex;
        let on = e.pick.as_deref() == Some(x.id.as_str());
        let busy = e.fetching.is_some() || self.chip.loading;
        let x0 = x.clone();
        let row = div()
            .id(("chip-example", i))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .truncate()
            .text_size(tx(13.))
            .map(|d| {
                if on {
                    d.bg(rgb(t.sel)).font_weight(FontWeight::MEDIUM)
                } else {
                    d.hover(|d| d.bg(rgb(t.hover)))
                }
            })
            .when(!busy, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |r, _, _, cx| r.ex_open(x0.clone(), None, cx)))
            })
            .child(x.title.clone());
        let fetching = e.fetching.as_deref() == Some(x.id.as_str());
        if !on && !fetching {
            return row.into_any_element();
        }
        let small = |s: String| {
            div()
                .px(px(8.))
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(s)
        };
        let mut col = div().flex().flex_col().gap(px(4.)).child(row);
        if fetching {
            col = col.child(small("下載中…".into()));
        }
        if !on {
            return col.into_any_element();
        }
        // 晶片頁現在開的是這個範例的哪個檔
        let here = (e.shown.as_ref())
            .filter(|(p, id)| *id == x.id && self.chip.cur.as_ref().is_some_and(|c| c.path() == p))
            .and_then(|(p, _)| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let steps = x.steps();
        let buttons = steps.iter().enumerate().map(|(n, st)| {
            let label = format!("{} {}", n + 1, st.label);
            let cur = st
                .file
                .is_some_and(|f| Some(&x.files[f].name) == here.as_ref());
            let b = ui::chip(
                SharedString::from(format!("ex-step-{}-{}", x.id, st.key)),
                label,
                cur,
                t,
            );
            match (st.file.and_then(|f| x.with_open(f)), st.run) {
                (Some(go), _) => b
                    .tooltip(go.open.clone())
                    .disabled(busy)
                    .on_click(cx.listener(move |r, _, _, cx| r.ex_open(go.clone(), None, cx))),
                // 沒檔、送模擬機跑（電路圖：Yosys 合成），結果在底下的紀錄
                (None, Some(flow)) => b
                    .tooltip("送模擬機跑，結果在底下的紀錄")
                    .disabled(self.chip.sim.starting || self.chip.sim.pick != x.design)
                    .on_click(cx.listener(move |r, _, _, cx| r.sim_start(flow, cx))),
                (None, None) => b.disabled(true).tooltip(st.why.clone()),
            }
        });
        col = col.child(
            div()
                .px(px(4.))
                .flex()
                .flex_wrap()
                .gap(px(2.))
                .children(buttons),
        );
        // 缺的寫原因（灰掉的鈕滑過去也有）
        for st in steps.iter().filter(|s| s.file.is_none() && s.run.is_none()) {
            col = col.child(small(format!("{}：{}", st.label, st.why)));
        }
        if let Some(d) = x.design.clone() {
            col = if self.chip.sim.pick.as_deref() == Some(d.as_str()) {
                col.child(self.sim_picked(false, t, cx))
            } else {
                // 中間在「我的設計」選了別的：按一下換回這個範例的設計
                col.child(
                    div().px(px(8.)).child(
                        Button::new(SharedString::from(format!("ex-sim-{}", x.id)))
                            .small()
                            .icon(Lucide::Play)
                            .label("模擬")
                            .on_click(cx.listener(move |r, _, _, cx| r.sim_pick(d.clone(), cx))),
                    ),
                )
            };
        }
        div()
            .rounded(px(8.))
            .pb(px(8.))
            .bg(rgb(t.sel))
            .child(col)
            .into_any_element()
    }

    /// 畫面右邊的範例說明：比喻、看哪裡、術語、「跑模擬」；晶片頁開的是這個範例的檔才放
    /// 晶片頁現在開的檔是哪個範例：從範例開的照 shown；從模擬紀錄開的波形，照它的設計：
    /// 設計自己有說明（#698，寫的就是這個設計的波形）先用它，沒寫的那幾段拿同設計的範例補
    pub(super) fn ex_here(&self, path: &Path) -> Option<Cow<'_, Example>> {
        let e = &self.chip.ex;
        let list = e.list.as_deref().unwrap_or_default();
        if let Some((_, id)) = e.shown.as_ref().filter(|(p, _)| p == path) {
            return list.iter().find(|x| x.id == *id).map(Cow::Borrowed);
        }
        let design = self.sim_design_of_wave(path)?;
        let ex = list.iter().find(|x| x.design.as_deref() == Some(design));
        let Some(g) = self.sim_design(design) else {
            return ex.map(Cow::Borrowed);
        };
        let mine = |s: &Option<String>| {
            s.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        if mine(&g.story).is_none() && mine(&g.look_at).is_none() && g.concepts.is_empty() {
            return ex.map(Cow::Borrowed);
        }
        let mut x = ex.cloned().unwrap_or_else(|| Example {
            id: design.to_owned(),
            title: design.to_owned(),
            design: Some(design.to_owned()),
            ..Example::default()
        });
        x.story = mine(&g.story).unwrap_or(x.story);
        x.look_at = mine(&g.look_at).unwrap_or(x.look_at);
        if !g.concepts.is_empty() {
            x.concepts = g.concepts.clone();
        }
        Some(Cow::Owned(x))
    }

    /// 範例用到的設計名（這些在範例底下跑，不放「我的設計」）
    pub(super) fn ex_designs(&self) -> Vec<&str> {
        (self.chip.ex.list.iter().flatten())
            .filter_map(|x| x.design.as_deref())
            .collect()
    }

    /// 現在這個檔有沒有範例說明（有才出「說明」分頁）
    pub(super) fn ex_card_for(&self, path: &Path) -> bool {
        self.ex_here(path).is_some()
    }

    /// 範例說明卡：這個設計在做什麼、看哪裡、名詞、跑模擬
    pub(super) fn ex_card(
        &self,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Stateful<gpui_kit::Div>> {
        let path = self.chip.cur.as_ref()?.path();
        let x = self.ex_here(path)?;
        let run = x.design.clone().map(|design| {
            Button::new(SharedString::from(format!("chip-example-run-{}", x.id)))
                .small()
                .label("跑模擬")
                .tooltip("用 Icarus 跑這個設計，結果在左邊這個範例底下")
                .on_click(cx.listener(move |r, _, _, cx| r.sim_try(design.clone(), cx)))
        });
        Some(
            explain(
                "chip-example-panel",
                x.title.clone(),
                "回到主畫面",
                t,
                cx,
                |r| r.chip.about = false,
            )
            .when(!x.story.trim().is_empty(), |d| d.child(para(&x.story)))
            .when(!x.look_at.trim().is_empty(), |d| {
                d.child(part("看哪裡", &x.look_at, t))
            })
            .when(!x.concepts.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(tx(12.))
                                .text_color(rgb(t.muted))
                                .child("名詞"),
                        )
                        .children(x.concepts.iter().map(|c| {
                            div()
                                .text_size(tx(13.))
                                .line_height(tx(21.))
                                .child(div().font_weight(FontWeight::MEDIUM).child(c.term.clone()))
                                .child(c.text.clone())
                        })),
                )
            })
            .children(run.map(|b| div().child(b))),
        )
    }
}

/// 說明卡裡的一段
pub(super) fn para(s: &str) -> gpui_kit::Div {
    div()
        .text_size(tx(13.))
        .line_height(tx(21.))
        .child(s.to_owned())
}

/// 說明卡裡有小標的一段
pub(super) fn part(l: &str, s: &str, t: &Tokens) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(l.to_owned()),
        )
        .child(para(s))
}

/// 畫面右邊的說明卡（範例說明、怎麼看波形）：標題和 ✕，內容由呼叫的接在後面
pub(super) fn explain(
    id: &'static str,
    title: impl Into<SharedString>,
    close_tip: &'static str,
    t: &Tokens,
    cx: &mut Context<Root>,
    close: impl Fn(&mut Root) + 'static,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .flex_none()
        .w(px(300.))
        .max_h_full()
        .ml(px(16.))
        .p(px(16.))
        .rounded(px(ui::CARD_R))
        .bg(rgb(t.card))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(tx(15.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title.into()),
                )
                .child(
                    Button::new(SharedString::from(format!("{id}-close")))
                        .ghost()
                        .small()
                        .icon(Lucide::X)
                        .tooltip(close_tip)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            close(r);
                            cx.notify();
                        })),
                ),
        )
}
