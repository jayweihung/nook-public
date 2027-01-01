//! 晶片頁的原始碼（#719 第二段）：模擬的設計的 .v／.sv（後端 /eda/designs/{名字} 帶的純文字，存到快取再照開檔那條路打開），
//! 本機的 .v／.sv 也能用「開檔」打開。只當純文字畫（不解 HTML、拿掉方向字元），左邊行號，
//! 主控台點錯誤那行跳過來會亮那一行。左邊列同一個設計的其他檔，點了換過去（像 Vivado 的 Sources）。
//! 關鍵字、註解、數字上色（切法在 nook_core::eda::hdl_tokens）；這個設計開過波形的話，點訊號名就到波形加上那條（交叉探測）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::ActiveTheme;
use gpui_kit::{
    combine_highlights, div, prelude::*, rgb, uniform_list, AnyElement, Context, FontStyle,
    FontWeight, HighlightStyle, InteractiveText, MouseButton, Pixels, Point, ScrollStrategy,
    SharedString, StyledText, TextLayout, UniformListScrollHandle,
};
use nook_core::eda::{self, Tok};

use super::{file_name, Doc};
use crate::theme::{self, px, tx, Tokens};
use crate::Root;
use nook_core::spot::InChip;

pub(super) struct Src {
    pub(super) path: PathBuf,
    lines: Vec<SharedString>,
    widest: usize,
    /// 每一行上色的段
    toks: Vec<Vec<(Range<usize>, Tok)>>,
    /// 亮的那一行（從 0 起）
    pub(super) hl: Option<usize>,
    /// Shift＋點行號選一段時的另一頭（從 0 起）；沒有就只選 `hl` 那一行
    pub(super) to: Option<usize>,
    /// 剛複製了幾行（選的範圍一變就清掉），讀數那裡寫「已複製」
    copied: Option<usize>,
    /// 滑鼠拖選的一片字（按下那點、拖到的那點；各是第幾行、行裡第幾個 byte）。有它時不看 hl／to
    span: Option<(Pos, Pos)>,
    /// 按著左鍵在拖
    dragging: bool,
    /// 這個檔用到的語法和一句說明（右邊那欄）
    gloss: Vec<(&'static str, &'static str)>,
}

/// 原始碼裡的一個位置：第幾行（從 0 起）、行裡第幾個 byte
type Pos = (usize, usize);

/// 畫面上那幾行排好的字（第幾行 → 排版），每次畫只留看得到的
pub(super) type Shown = Rc<RefCell<HashMap<usize, TextLayout>>>;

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

    /// 拖選的一片，前面的在前；沒拖出範圍（只點一下）是 None
    fn span(&self) -> Option<(Pos, Pos)> {
        let (a, b) = self.span?;
        (a != b).then(|| (a.min(b), a.max(b)))
    }

    /// 第 `i` 行被拖選到的 byte 範圍（畫底色用）
    fn span_in(&self, i: usize) -> Option<Range<usize>> {
        let ((l1, b1), (l2, b2)) = self.span()?;
        let len = self.lines.get(i)?.len();
        (l1..=l2).contains(&i).then(|| {
            let from = if i == l1 { b1 } else { 0 };
            let to = if i == l2 { b2 } else { len };
            from.min(len)..to.min(len)
        })
    }

    /// 選的那幾行（從 0 起，含兩頭）；拖選的話是拖到的那幾行
    pub(super) fn picked(&self) -> Option<std::ops::RangeInclusive<usize>> {
        if let Some(((l1, _), (l2, _))) = self.span() {
            return Some(l1..=l2);
        }
        let a = self.hl?;
        let b = self.to.unwrap_or(a);
        Some(a.min(b)..=a.max(b))
    }

    /// 選的原文：拖選的就是拖到的那一片字，點行號選的是那幾行（換行接起來）
    pub(super) fn picked_text(&self) -> Option<String> {
        if let Some(((l1, _), (l2, _))) = self.span() {
            let parts: Vec<&str> = (l1..=l2)
                .filter_map(|i| self.lines.get(i)?.get(self.span_in(i)?))
                .collect();
            return Some(parts.join("\n"));
        }
        let r = self.picked()?;
        Some(self.lines.get(r)?.join("\n"))
    }

    /// 滑鼠位置是第幾行的第幾個字；`clamp`：在字的上面、下面、左邊也算最近的那個（拖出去時用）
    fn hit(&self, shown: &Shown, p: Point<Pixels>, clamp: bool) -> Option<Pos> {
        let shown = shown.borrow();
        let mut rows: Vec<(usize, &TextLayout)> = shown.iter().map(|(i, l)| (*i, l)).collect();
        rows.sort_by_key(|(i, _)| *i);
        let (first, last) = (rows.first()?, rows.last()?);
        let row = rows.iter().find(|(_, l)| {
            let b = l.bounds();
            p.y >= b.top() && p.y < b.bottom()
        });
        let (i, l) = match row {
            Some(r) => *r,
            None if !clamp => return None,
            None if p.y < first.1.bounds().top() => return Some((first.0, 0)),
            None => return Some((last.0, self.lines.get(last.0).map_or(0, |s| s.len()))),
        };
        let b = l.bounds();
        if p.x < b.left() {
            return clamp.then_some((i, 0));
        }
        let ix = l.index_for_position(p).unwrap_or_else(|e| e);
        Some((i, ix.min(self.lines.get(i).map_or(0, |s| s.len()))))
    }

    /// 在字上按下左鍵：從這裡開始拖選（行號選的清掉）
    fn press(&mut self, shown: &Shown, p: Point<Pixels>) -> bool {
        let Some(at) = self.hit(shown, p, false) else {
            return false;
        };
        self.span = Some((at, at));
        self.dragging = true;
        self.hl = None;
        self.to = None;
        self.copied = None;
        true
    }

    /// 拖著移動：選到這裡
    fn drag(&mut self, shown: &Shown, p: Point<Pixels>) -> bool {
        if !self.dragging {
            return false;
        }
        let Some(at) = self.hit(shown, p, true) else {
            return false;
        };
        let Some((_, b)) = self.span.as_mut() else {
            return false;
        };
        let changed = *b != at;
        *b = at;
        if changed {
            self.copied = None;
        }
        changed
    }

    /// 點行號：沒按 Shift 選這一行（再點一次取消）；按 Shift 從已選的那行選到這行
    fn click_line(&mut self, i: usize, shift: bool) {
        self.span = None;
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
    pub(super) fn tell(&self, scroll: &UniformListScrollHandle, max: usize) -> String {
        let s = scroll.0.borrow();
        let seen = s.last_item_size.map(|z| {
            let row = f32::from(z.contents.height) / self.lines.len().max(1) as f32;
            let top = (-f32::from(s.base_handle.offset().y) / row.max(1.)).max(0.);
            let fit = f32::from(z.item.height) / row.max(1.);
            top as usize..(top + fit).ceil() as usize
        });
        nook_core::chip_text::source(&self.lines, seen, max)
    }

    /// 亮第 `line` 行（從 1 起），讓行首可見
    pub(super) fn goto(&mut self, line: usize, scroll: &UniformListScrollHandle) {
        let i = line
            .saturating_sub(1)
            .min(self.lines.len().saturating_sub(1));
        self.hl = Some(i);
        self.to = None;
        self.span = None;
        self.copied = None;
        // 同檔跳行會沿用捲動位置，先回到行首，避免短行整行落在畫面左側。
        let handle = scroll.0.borrow().base_handle.clone();
        handle.set_offset(gpui_kit::point(Pixels::ZERO, handle.offset().y));
        scroll.scroll_to_item(i, ScrollStrategy::Center);
    }
}

// GPUI 的清單只量一行。中文字型的實際寬度不一定是等寬英文字的兩倍。
fn widest_line<W: Ord>(
    lines: &[SharedString],
    mut measure: impl FnMut(usize, &SharedString) -> W,
) -> usize {
    lines
        .iter()
        .enumerate()
        .max_by_key(|(i, line)| measure(*i, line))
        .map_or(0, |(i, _)| i)
}

fn token_font(k: Tok) -> HighlightStyle {
    HighlightStyle {
        font_weight: (k == Tok::Keyword).then_some(FontWeight::SEMIBOLD),
        font_style: (k == Tok::Comment).then_some(FontStyle::Italic),
        ..Default::default()
    }
}

/// 讀本機檔：太大、不是 UTF-8 就說不能開
type Lines = (
    usize,
    Vec<SharedString>,
    Vec<Vec<(Range<usize>, Tok)>>,
    Vec<(&'static str, &'static str)>,
);

fn read(
    path: &Path,
    system: std::sync::Arc<gpui_kit::TextSystem>,
    mono: SharedString,
    size: Pixels,
) -> Result<Lines, String> {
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
    let lines: Vec<_> = text
        .split('\n')
        .map(|l| SharedString::from(l.to_owned()))
        .collect();
    let toks = eda::hdl_tokens(&text);
    let style = gpui_kit::TextStyle {
        font_family: mono,
        ..Default::default()
    };
    // 在讀檔的背景工作量一次，每批釋放排版快取，避免整份檔案的字形常駐。
    let mut layout = gpui_kit::WindowTextSystem::new(system.clone());
    let mut runs = Vec::new();
    let widest = widest_line(&lines, |i, line| {
        if i != 0 && i % 512 == 0 {
            layout = gpui_kit::WindowTextSystem::new(system.clone());
        }
        if line.is_empty() {
            return Pixels::default();
        }
        runs.clear();
        let mut start = 0;
        for (range, token) in &toks[i] {
            if !matches!(token, Tok::Keyword | Tok::Comment) {
                continue;
            }
            if start < range.start {
                runs.push(style.to_run(range.start - start));
            }
            runs.push(
                style
                    .clone()
                    .highlight(token_font(*token))
                    .to_run(range.len()),
            );
            start = range.end;
        }
        if start < line.len() {
            runs.push(style.to_run(line.len() - start));
        }
        layout.layout_line(line.clone(), size, &runs, None).width
    });
    Ok((widest, lines, toks, eda::hdl_glossary(&text)))
}

impl Root {
    /// 打開原始碼；`self.chip.goto` 指到這個檔就亮那一行
    pub(super) fn chip_open_src(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.chip_loading(cx);
        let system = cx.text_system().clone();
        let mono = cx.theme().mono_font_family.clone();
        let size = tx(13.);
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let got = cx
                .background_executor()
                .spawn(async move { read(&p, system, mono, size) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let line = match r.chip.goto.take() {
                    Some((p, InChip::Line(l))) if p == path => Some(l),
                    _ => None,
                };
                let got = got.map(|(widest, lines, toks, gloss)| {
                    r.chip.src_scroll = UniformListScrollHandle::new();
                    let mut s = Src {
                        path,
                        widest,
                        lines,
                        toks,
                        hl: None,
                        to: None,
                        copied: None,
                        span: None,
                        dragging: false,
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

    /// 中間：行號＋原始碼，一行一列（長行左右捲動）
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
                        // 只留這次看得到的行（拖選換位置用）
                        let shown = r.chip.src_shown.clone();
                        shown.borrow_mut().retain(|i, _| range.contains(i));
                        range
                            .filter_map(|i| Some((i, s.lines.get(i)?.clone())))
                            .map(|(i, l)| {
                                let on = s.picked().is_some_and(|r| r.contains(&i));
                                // 拖選的只塗拖到的字，點行號選的塗整行
                                let row = on && s.span.is_none();
                                div()
                                    .flex()
                                    .w_full()
                                    .whitespace_nowrap()
                                    .when(row, |d| d.bg(rgb(t.sel)))
                                    .child({
                                        // 點行號選這一行（再點一次取消）、Shift＋點選一段：「請 Natasha 解釋」講這段附近，「複製」複製這段
                                        let me = me.downgrade();
                                        div()
                                            .id(("chip-src-ln", i))
                                            .flex_none()
                                            .w(px(22. + 8. * digits as f32))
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
                                    .child(code(
                                        (i, l),
                                        s.toks.get(i),
                                        s.span_in(i),
                                        &shown,
                                        wave.clone(),
                                        &me,
                                        t,
                                    ))
                                    .into_any_element()
                            })
                            .collect()
                    }),
                )
                .size_full()
                .with_width_from_item(Some(s.widest))
                .with_horizontal_sizing_behavior(
                    gpui_kit::ListHorizontalSizingBehavior::Unconstrained,
                )
                .track_scroll(&self.chip.src_scroll),
            )
            // 在字上按住拖：選一片字（像一般編輯器），複製鈕、⌘C／Ctrl+C 拿走；行號那欄照舊點選整行
            .on_mouse_down(gpui_kit::MouseButton::Left, crate::ui::own_drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|r, ev: &gpui_kit::MouseDownEvent, _, cx| {
                    let shown = r.chip.src_shown.clone();
                    if let Some(Doc::Src(s)) = r.chip.cur.as_mut() {
                        if s.press(&shown, ev.position) {
                            cx.notify();
                        }
                    }
                }),
            )
            .on_mouse_move(cx.listener(|r, ev: &gpui_kit::MouseMoveEvent, _, cx| {
                let shown = r.chip.src_shown.clone();
                if let Some(Doc::Src(s)) = r.chip.cur.as_mut() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        s.dragging = false;
                    } else if s.drag(&shown, ev.position) {
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|r, _: &gpui_kit::MouseUpEvent, _, _| {
                    if let Some(Doc::Src(s)) = r.chip.cur.as_mut() {
                        s.dragging = false;
                    }
                }),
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
            .w_full()
            .flex_none()
            .p(px(16.))
            .rounded(px(8.))
            .bg(rgb(t.card))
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
    (i, line): (usize, SharedString),
    toks: Option<&Vec<(Range<usize>, Tok)>>,
    sel: Option<Range<usize>>,
    shown: &Shown,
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
        ..token_font(k)
    };
    let hl: Vec<_> = (toks.iter())
        .filter(|(r, k)| {
            *k != Tok::Ident && line.is_char_boundary(r.start) && line.is_char_boundary(r.end)
        })
        .map(|(r, k)| (r.clone(), style(*k)))
        .collect();
    // 拖選到的字塗底色（跟上色的段疊在一起）
    let sel = (sel.into_iter())
        .filter(|r| line.is_char_boundary(r.start) && line.is_char_boundary(r.end))
        .map(|r| {
            let bg = HighlightStyle {
                background_color: Some(rgb(t.sel).into()),
                ..Default::default()
            };
            (r, bg)
        });
    let hl: Vec<_> = combine_highlights(hl, sel).collect();
    let text = StyledText::new(line.clone()).with_highlights(hl);
    shown.borrow_mut().insert(i, text.layout().clone());
    let Some(wave) = wave else {
        return div().cursor_text().child(text).into_any_element();
    };
    let names: Vec<Range<usize>> = (toks.iter())
        .filter(|(r, k)| *k == Tok::Ident && line.get(r.clone()).is_some())
        .map(|(r, _)| r.clone())
        .collect();
    let me = me.downgrade();
    let picked = names.clone();
    let text =
        InteractiveText::new(("chip-src-code", i), text).on_click(names, move |ix, _, cx| {
            let Some(name) = picked.get(ix).and_then(|r| line.get(r.clone())) else {
                return;
            };
            let (sig, wave) = (Some(name.to_owned()), wave.clone());
            let at = nook_core::wave::Point { time: None, sig };
            let _ = me.update(cx, |r, cx| r.chip_point(wave, at, cx));
        });
    div().cursor_text().child(text).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_source_uses_layout_width_instead_of_column_count() {
        // macOS Menlo 13：欄數是 20、18，但實際排版寬度是 130、140.88。
        let lines = ["中文中文中文中文中文", "abcdefghijklmnopqr"].map(SharedString::from);
        let measure = |_: usize, line: &SharedString| if line.is_ascii() { 14088 } else { 13000 };
        assert_eq!(widest_line(&lines, measure), 1);
        let [a, b] = lines;
        assert_eq!(widest_line(&[b, a], measure), 0);
        assert_eq!(widest_line(&[], measure), 0);
    }

    fn src(lines: &[&str]) -> Src {
        Src {
            path: PathBuf::from("a.v"),
            widest: 0,
            lines: lines
                .iter()
                .map(|l| SharedString::from(l.to_string()))
                .collect(),
            toks: Vec::new(),
            hl: None,
            to: None,
            copied: None,
            span: None,
            dragging: false,
            gloss: Vec::new(),
        }
    }

    #[test]
    fn jump_to_line_reveals_start_after_scrolling_right() {
        let mut s = src(&["// a very long comment", "endmodule"]);
        let scroll = UniformListScrollHandle::new();
        let handle = scroll.0.borrow().base_handle.clone();
        handle.set_offset(gpui_kit::point(gpui_kit::px(-120.), gpui_kit::px(-16.)));
        s.span = Some(((0, 3), (0, 4)));

        s.goto(2, &scroll);

        assert_eq!(
            handle.offset(),
            gpui_kit::point(Pixels::ZERO, gpui_kit::px(-16.))
        );
        assert_eq!(s.picked(), Some(1..=1));
        assert_eq!(s.copy(), "endmodule");
    }

    #[test]
    fn 拖選一片字_跨行取到拖的那段_倒著拖也一樣() {
        let mut s = src(&["module adder(", "  input a, // 加數", "endmodule"]);
        // 第 1 行「adder(」拖到第 2 行「input a」
        s.span = Some(((0, 7), (1, 9)));
        assert_eq!(s.picked_text().as_deref(), Some("adder(\n  input a"));
        assert_eq!(s.picked(), Some(0..=1));
        // 從後往前拖
        s.span = Some(((1, 9), (0, 7)));
        assert_eq!(s.picked_text().as_deref(), Some("adder(\n  input a"));
        // 同一行裡一段（中文註解，byte 位置在字的邊界）
        let c = "  input a, // ".len();
        s.span = Some(((1, c), (1, c + "加數".len())));
        assert_eq!(s.picked_text().as_deref(), Some("加數"));
        assert_eq!(s.copy(), "加數");
        assert_eq!(s.info(), "3 行 · 第 2 行 · 已複製 1 行");
        // 只點一下沒拖：不算選了，複製整個檔
        s.span = Some(((1, 3), (1, 3)));
        assert_eq!(s.picked_text(), None);
        assert_eq!(s.copy(), "module adder(\n  input a, // 加數\nendmodule");
        // 點行號：拖選的清掉，改選整行
        s.click_line(2, false);
        assert_eq!(s.span, None);
        assert_eq!(s.picked_text().as_deref(), Some("endmodule"));
    }
}
