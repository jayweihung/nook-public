//! 點字存單字（#1471）：Natasha 的回答、單字庫的例句和說明裡，點一個英文字就出小卡，拖一小段（或點兩下）也行。
//! 按下時記住點在哪段字的哪裡，放開時（[`Root::ask_pick_up`]）才決定出小卡，還是「講解、複製」那排。

use std::ops::Range;

use gpui_kit::base::{CaretAffinity, TextViewState};
use gpui_kit::{
    div, point, prelude::*, rgb, Context, Div, Entity, FontWeight, HighlightStyle, MouseButton,
    MouseDownEvent, Pixels, Point, SharedString, TextLayout, Window,
};
use nook_core::words::text::{in_link, spot, spot_span};
use nook_core::words::Said;

use super::card::Src;
use crate::theme::{px, Tokens};
use crate::{askpick, Root};

/// 點在字旁邊這麼近也算點到
const NEAR: f32 = 10.;

/// 按下的那一點：哪段字、第幾個位元組
pub(crate) struct Tap {
    pub(crate) at: Point<Pixels>,
    text: String,
    byte: usize,
    said: Said,
    /// 在連結上：放開是開連結
    link: bool,
}

impl Root {
    /// 在她的回答上按下。還在寫的不要叫
    pub(crate) fn tap_md(
        &mut self,
        md: &Entity<TextViewState>,
        said: Said,
        e: &MouseDownEvent,
        cx: &Context<Self>,
    ) {
        self.words.tap = None;
        let md = md.read(cx);
        let Some(hit) = (md.source_offset_for_point(e.position)).filter(|h| h.atom().is_none())
        else {
            return;
        };
        let to = hit.offset();
        let text = md.rendered_text();
        // 句尾右邊的空白也會算到最後一個字：離太遠不算
        let near = [CaretAffinity::Downstream, CaretAffinity::Upstream].map(|a| {
            (md.bounds_for_source_offset(to, a)).is_some_and(|b| {
                (b.left() - e.position.x).abs() <= px(NEAR)
                    && b.top() <= e.position.y
                    && e.position.y <= b.bottom()
            })
        });
        let Some(at) = shown(text.source(), to, |r| text.range_for_source(r)) else {
            return;
        };
        if e.button == MouseButton::Left && near.contains(&true) {
            self.words.tap = Some(Tap {
                at: e.position,
                byte: on_word(text.as_str(), at),
                text: text.as_str().to_owned(),
                said,
                link: in_link(text.source(), to),
            });
        }
    }

    /// 在一般的字（例句、歌詞）上按下
    pub(super) fn tap_text(&mut self, lay: &TextLayout, said: Said, e: &MouseDownEvent) {
        self.words.tap = (lay.index_for_position(e.position).ok())
            .filter(|_| e.button == MouseButton::Left)
            .map(|byte| Tap {
                at: e.position,
                text: lay.text(),
                byte,
                said,
                link: false,
            });
    }

    /// 放開了：點到字、拖了一小段就出小卡。`sel` 是選的字，只點一下的是 None
    pub(crate) fn tap_up(
        &mut self,
        tap: Tap,
        sel: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // 本機檔開著時不連後端（#921）：查不了字
        if self.natasha_api().is_none() || (sel.is_none() && tap.link) {
            return false;
        }
        let hit = match sel.map(str::trim) {
            None => spot(&tap.text, tap.byte),
            Some(s) => (tap.text.match_indices(s))
                .min_by_key(|(i, _)| {
                    let end = i + s.len();
                    i.abs_diff(tap.byte).min(end.abs_diff(tap.byte))
                })
                .and_then(|(i, _)| spot_span(&tap.text, i..i + s.len())),
        };
        let Some(spot) = hit else { return false };
        let pick = spot.pick.clone();
        let src = Src::Said {
            home: self.section,
            text: spot.text.clone(),
            spot,
            said: tap.said,
        };
        // 卡放在字的下面，不蓋住
        self.card_open(src, Some(pick), tap.at + point(px(0.), px(-4.)), window, cx);
        true
    }

    /// 單字庫裡的一段字：選得起來、能複製；`said` 有的話點英文字出小卡
    pub(super) fn words_text(
        &self,
        id: impl Into<gpui_kit::ElementId>,
        text: impl Into<SharedString>,
        at: Option<Range<usize>>,
        said: Option<Said>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Div {
        let style = HighlightStyle {
            color: Some(rgb(t.accent).into()),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..HighlightStyle::default()
        };
        let text = gpui_kit::base::SelectableText::new(id, text)
            .in_paint_order()
            .highlights(at.map(|r| (r, style)));
        let lay = text.layout();
        div()
            .capture_any_mouse_down(cx.listener(move |r, e: &MouseDownEvent, _, _| {
                r.ask_pick_down(askpick::From::Talk, e);
                if let Some(said) = &said {
                    r.tap_text(&lay, said.clone(), e);
                }
            }))
            .child(text)
    }
}

/// 原文的 `at` 在畫出來的字的哪裡。只換得了有長度的一段，所以拿後面那個字換；後面是記號（粗體的 `**`）就拿前面那個
fn shown(
    source: &str,
    at: usize,
    range: impl Fn(Range<usize>) -> Option<Range<usize>>,
) -> Option<usize> {
    let next = source
        .get(at..)?
        .chars()
        .next()
        .map(|c| at..at + c.len_utf8());
    let prev = source[..at]
        .chars()
        .next_back()
        .map(|c| at - c.len_utf8()..at);
    (next.and_then(&range).map(|r| r.start)).or_else(|| prev.and_then(&range).map(|r| r.end))
}

/// 游標停在字尾（點在最後一個字母的右半邊）：算前面那個字
fn on_word(text: &str, at: usize) -> usize {
    let word = |c: char| c.is_alphanumeric();
    match text[..at].char_indices().next_back() {
        Some((i, c)) if word(c) && !text[at..].starts_with(word) => i,
        _ => at,
    }
}

#[cfg(test)]
mod tests {
    use super::{on_word, shown};

    #[test]
    fn 點在最後一個字母右半邊算那個字_中間的不動() {
        let s = "a lifeline.";
        assert_eq!(on_word(s, 10), 9);
        assert_eq!(on_word(s, 5), 5);
        assert_eq!(on_word(s, 2), 2);
        assert_eq!(on_word(s, 1), 0);
        assert_eq!((on_word("", 0), on_word("字", 0)), (0, 0));
    }

    #[test]
    fn 原文的位置換成畫面上的字_粗體的記號不算() {
        // 「a **big** 字」畫成「a big 字」；空的一段換不了
        let md = "a **big** 字";
        let range = |r: std::ops::Range<usize>| match r.start {
            _ if r.is_empty() => None,
            0..2 => Some(r),
            4..7 => Some(r.start - 2..r.end - 2),
            9.. => Some(r.start - 4..r.end - 4),
            _ => None,
        };
        let at = |i| shown(md, i, range);
        assert_eq!((at(0), at(4), at(5)), (Some(0), Some(2), Some(3)));
        assert_eq!(at(7), Some(5), "big 的尾巴，後面是 **");
        assert_eq!(at(md.len()), Some(md.len() - 4));
        assert_eq!((shown("", 0, range), at(99)), (None, None));
    }
}
