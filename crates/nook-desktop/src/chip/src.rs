//! 晶片頁的原始碼（#719 第二段）：模擬的設計的 .v／.sv（後端 /eda/designs/{名字} 帶的純文字，存到快取再照開檔那條路打開），
//! 本機的 .v／.sv 也能用「開檔」打開。只當純文字畫（不解 HTML、拿掉方向字元），左邊行號，
//! 主控台點錯誤那行跳過來會亮那一行。左邊列同一個設計的其他檔，點了換過去（像 Vivado 的 Sources）。
//! 關鍵字、註解、數字上色（切法在 nook_core::eda::hdl_tokens）；這個設計開過波形的話，點訊號名就到波形加上那條（交叉探測）。

use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme;
use gpui_kit::{
    div, prelude::*, rgb, uniform_list, AnyElement, Context, FontStyle, FontWeight, HighlightStyle,
    InteractiveText, ScrollStrategy, SharedString, StyledText, UniformListScrollHandle,
};
use nook_core::eda::{self, Tok};

use super::{file_name, Doc};
use crate::theme::{self, px, tx, Tokens};
use crate::Root;

pub(super) struct Src {
    pub(super) path: PathBuf,
    lines: Vec<SharedString>,
    /// 每一行上色的段
    toks: Vec<Vec<(Range<usize>, Tok)>>,
    /// 亮的那一行（從 0 起）
    pub(super) hl: Option<usize>,
    /// Shift＋點行號選一段時的另一頭（從 0 起）；沒有就只選 `hl` 那一行
    pub(super) to: Option<usize>,
    /// 剛複製了幾行（選的範圍一變就清掉），讀數那裡寫「已複製」
    copied: Option<usize>,
    /// 這個檔用到的語法和一句說明（右邊那欄）
    gloss: Vec<(&'static str, &'static str)>,
}

impl Src {
    /// 有沒有認得的語法（沒有就不出「說明」分頁）
    pub(super) fn has_gloss(&self) -> bool {
        !self.gloss.is_empty()
    }

    pub(super) fn info(&self) -> String {
        let n = self.lines.len();
        let mut s = match self.picked() {
            Some(r) if r.start() == r.end() => format!("{n} 行 · 第 {} 行", r.start() + 1),
            Some(r) => format!("{n} 行 · 第 {}–{} 行", r.start() + 1, r.end() + 1),
            None => format!("{n} 行"),
        };
        if let Some(c) = self.copied {
            s += &format!(" · 已複製 {c} 行");
        }
        s
    }

    /// 選的那幾行（從 0 起，含兩頭）
    pub(super) fn picked(&self) -> Option<std::ops::RangeInclusive<usize>> {
        let a = self.hl?;
        let b = self.to.unwrap_or(a);
        Some(a.min(b)..=a.max(b))
    }

    /// 選的那幾行的原文（換行接起來）
    pub(super) fn picked_text(&self) -> Option<String> {
        let r = self.picked()?;
        Some(self.lines.get(r)?.join("\n"))
    }

    /// 點行號：沒按 Shift 選這一行（再點一次取消）；按 Shift 從已選的那行選到這行
    fn click_line(&mut self, i: usize, shift: bool) {
        match self.hl {
            Some(_) if shift => self.to = Some(i),
            _ => {
                self.hl = (self.hl != Some(i) || self.to.is_some()).then_some(i);
                self.to = None;
            }
        }
        self.copied = None;
    }

    /// 複製選的行，沒選就整個檔；回寫進剪貼簿的字
    pub(super) fn copy(&mut self) -> String {
        let text = self.picked_text().unwrap_or_else(|| self.lines.join("\n"));
        self.copied = Some(self.picked().map_or(self.lines.len(), |r| r.count()));
        text
    }

    /// 給 Natasha 的內容：標行號，`scroll` 現在捲到哪就寫他看到哪幾行
    pub(super) fn tell(&self, scroll: &UniformListScrollHandle) -> String {
        let s = scroll.0.borrow();
        let seen = s.last_item_size.map(|z| {
            let row = f32::from(z.contents.height) / self.lines.len().max(1) as f32;
            let top = (-f32::from(s.base_handle.offset().y) / row.max(1.)).max(0.);
            let fit = f32::from(z.item.height) / row.max(1.);
            top as usize..(top + fit).ceil() as usize
        });
        nook_core::chip_text::source(&self.lines, seen)
    }

    /// 亮第 `line` 行（從 1 起）、捲到中間
    pub(super) fn goto(&mut self, line: usize, scroll: &UniformListScrollHandle) {
        let i = line
            .saturating_sub(1)
            .min(self.lines.len().saturating_sub(1));
        self.hl = Some(i);
        self.to = None;
        self.copied = None;
        scroll.scroll_to_item(i, ScrollStrategy::Center);
    }
}

/// 讀本機檔：太大、不是 UTF-8 就說不能開
type Lines = (
    Vec<SharedString>,
    Vec<Vec<(Range<usize>, Tok)>>,
    Vec<(&'static str, &'static str)>,
);

fn read(path: &Path) -> Result<Lines, String> {
    let name = file_name(path);
    let f = std::fs::File::open(path).map_err(|e| format!("{name}：{e}"))?;
    let mut buf = Vec::new();
    f.take(eda::SRC_MAX + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("{name}：{e}"))?;
    if buf.len() as u64 > eda::SRC_MAX {
        return Err(format!("{name}：超過 2MB，不當原始碼開"));
    }
    let text = String::from_utf8(buf).map_err(|_| format!("{name}：不是文字檔（UTF-8）"))?;
    let text = eda::src_text(&text);
    let lines = text
        .split('\n')
        .map(|l| SharedString::from(l.to_owned()))
        .collect();
    Ok((lines, eda::hdl_tokens(&text), eda::hdl_glossary(&text)))
}

impl Root {
    /// 打開原始碼；`self.chip.goto` 指到這個檔就亮那一行
    pub(super) fn chip_open_src(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.chip_loading(cx);
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let got = cx
                .background_executor()
                .spawn(async move { read(&p) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let line = (r.chip.goto.take()).and_then(|(p, l)| (p == path).then_some(l));
                let got = got.map(|(lines, toks, gloss)| {
                    let mut s = Src {
                        path,
                        lines,
                        toks,
                        hl: None,
                        to: None,
                        copied: None,
                        gloss,
                    };
                    match line {
                        Some(l) => s.goto(l, &r.chip.src_scroll),
                        None => r.chip.src_scroll.scroll_to_item(0, ScrollStrategy::Top),
                    }
                    Doc::Src(s)
                });
                r.chip_loaded(got, cx);
            });
        })
        .detach();
    }

    /// 中間：行號＋原始碼，一行一列（長的行不換行，超出畫面的切掉）
    pub(super) fn chip_src(&self, s: &Src, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let digits = s.lines.len().to_string().len();
        let mono = cx.theme().mono_font_family.clone();
        let list = div()
            .size_full()
            .rounded(px(8.))
            .bg(rgb(t.panel))
            .py(px(6.))
            .font_family(mono)
            .text_size(tx(13.))
            .child(
                uniform_list(
                    "chip-src",
                    s.lines.len(),
                    cx.processor(move |r, range: Range<usize>, window, cx| {
                        let t = theme::tokens(window);
                        let Some(Doc::Src(s)) = r.chip.cur.as_ref() else {
                            return Vec::new();
                        };
                        let wave = r.sim_wave_of(&s.path);
                        let me = cx.entity();
                        range
                            .filter_map(|i| Some((i, s.lines.get(i)?.clone())))
                            .map(|(i, l)| {
                                let on = s.picked().is_some_and(|r| r.contains(&i));
                                div()
                                    .flex()
                                    .w_full()
                                    .whitespace_nowrap()
                                    .when(on, |d| d.bg(rgb(t.sel)))
                                    .child({
                                        // 點行號選這一行（再點一次取消）、Shift＋點選一段：「請 Natasha 解釋」講這段附近，「複製」複製這段
                                        let me = me.downgrade();
                                        div()
                                            .id(("chip-src-ln", i))
                                            .flex_none()
                                            .w(px(10. + 8. * digits as f32))
                                            .pr(px(12.))
                                            .text_right()
                                            .cursor_pointer()
                                            .text_color(rgb(if on { t.fg } else { t.muted }))
                                            .when(on, |d| d.font_weight(FontWeight::SEMIBOLD))
                                            .hover(|d| d.text_color(rgb(t.fg)))
                                            .child((i + 1).to_string())
                                            .on_click(move |ev, _, cx| {
                                                let shift = ev.modifiers().shift;
                                                let _ = me.update(cx, |r, cx| {
                                                    if let Some(Doc::Src(s)) = r.chip.cur.as_mut() {
                                                        s.click_line(i, shift);
                                                    }
                                                    cx.notify();
                                                });
                                            })
                                    })
                                    .child(code(i, l, s.toks.get(i), wave.clone(), &me, t))
                                    .into_any_element()
                            })
                            .collect()
                    }),
                )
                .size_full()
                .track_scroll(&self.chip.src_scroll),
            );
        list.into_any_element()
    }
}

/// 原始碼的「說明」分頁（語法說明）：這個檔用到的語法，照出現順序，一個一句（看不懂某個字時對照）
pub(super) fn gloss(s: &Src, t: &Tokens) -> AnyElement {
    let g = &s.gloss;
    {
        div()
            .id("chip-src-gloss")
            .size_full()
            .p(px(16.))
            .rounded(px(8.))
            .bg(rgb(t.card))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("這個檔用到的語法"),
            )
            .child(
                div()
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child("照這個檔第一次用到的順序；註解和字串裡的不算"),
            )
            .children(g.iter().map(|(k, d)| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .text_size(tx(13.))
                    .line_height(tx(20.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.accent))
                            .child(*k),
                    )
                    .child(div().text_color(rgb(t.fg)).child(*d))
            }))
            .into_any_element()
    }
}

/// 一行原始碼：照 [`Tok`] 上色；有波形時名字可以點（點了到波形加上那條）
fn code(
    i: usize,
    line: SharedString,
    toks: Option<&Vec<(Range<usize>, Tok)>>,
    wave: Option<PathBuf>,
    me: &gpui_kit::Entity<Root>,
    t: &Tokens,
) -> AnyElement {
    let toks = toks.map(Vec::as_slice).unwrap_or_default();
    let style = |k: Tok| HighlightStyle {
        color: Some(
            rgb(match k {
                Tok::Keyword | Tok::Directive => t.accent,
                Tok::Comment => t.muted,
                Tok::Number | Tok::Str => t.warn,
                Tok::Ident => t.fg,
            })
            .into(),
        ),
        font_weight: (k == Tok::Keyword).then_some(FontWeight::SEMIBOLD),
        font_style: (k == Tok::Comment).then_some(FontStyle::Italic),
        ..Default::default()
    };
    let hl: Vec<_> = (toks.iter())
        .filter(|(r, k)| {
            *k != Tok::Ident && line.is_char_boundary(r.start) && line.is_char_boundary(r.end)
        })
        .map(|(r, k)| (r.clone(), style(*k)))
        .collect();
    let text = StyledText::new(line.clone()).with_highlights(hl);
    let Some(wave) = wave else {
        return div().child(text).into_any_element();
    };
    let names: Vec<Range<usize>> = (toks.iter())
        .filter(|(r, k)| *k == Tok::Ident && line.get(r.clone()).is_some())
        .map(|(r, _)| r.clone())
        .collect();
    let me = me.downgrade();
    let picked = names.clone();
    InteractiveText::new(("chip-src-code", i), text)
        .on_click(names, move |ix, _, cx| {
            let Some(name) = picked.get(ix).and_then(|r| line.get(r.clone())) else {
                return;
            };
            let (name, wave) = (name.to_owned(), wave.clone());
            let _ = me.update(cx, |r, cx| r.chip_show_sig(wave, name, cx));
        })
        .into_any_element()
}
