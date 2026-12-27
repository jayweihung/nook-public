//! 單字的圖（後端畫的，存了字才開始畫）：畫面上那張卡要的才去拿，拿過的留著；還在畫的寫一句，好了自己換上。

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::Sizable;
use gpui_kit::{div, prelude::*, rgb, Context, Div};
use nook_core::media::Illustration;
use nook_core::words::{say, Item};

use super::{small, View};
use crate::bigfig::BigFig;
use crate::figs::{svg_size, Pic as Fig};
use crate::lesson::svg_image;
use crate::media::STICKER_BG;
use crate::picture::{self, Thumb};
use crate::study::Tab;
use crate::theme::{px, Tokens};
use crate::{ui, Root, Section};

/// 圖最高多少；方的貼圖矮一點，不然比字還搶眼
const TALL: f32 = 240.;
const SQUARE: f32 = 168.;
/// 小卡裡
const IN_CARD: f32 = 120.;

pub(super) enum Pic {
    Wait,
    Here(Fig),
    /// 這次沒拿到：按「再試一次」、重新拿清單再拿
    Miss,
}

/// 同一張圖的名字：站內的路徑，或那張 svg 自己
fn key(i: &Illustration) -> Option<&str> {
    i.svg.as_deref().or(i.image.as_deref())
}

/// 畫多大：比例不變，不超過 `w` 寬、`tall` 高
fn fits(ratio: f32, w: f32, tall: f32) -> f32 {
    let tall = if ratio < 1.2 { tall.min(SQUARE) } else { tall };
    w.min(tall * ratio)
}

impl Root {
    /// 畫面上看得到例句和圖的那幾張。`ahead`：複習還沒翻面的也算（先把圖拿好，翻過去就有）
    fn words_out<'a>(&self, v: &'a View, ahead: bool) -> Vec<&'a Item> {
        let mut out: Vec<&Item> = Vec::new();
        if let Some(c) = &self.words.card {
            out.extend(c.word().and_then(|w| v.has(w)));
        }
        let page = self.section == Section::Media
            && self.media.study.tab == Tab::Vocab
            && !self.player_on();
        if page {
            match v.session.as_ref().filter(|s| s.open) {
                Some(s) => out
                    .extend((s.card().filter(|_| s.shown || ahead)).and_then(|c| c.word.as_ref())),
                None if !self.words.dict => {
                    out.extend(self.words.sel.and_then(|id| v.item(id)));
                }
                None => {}
            }
        }
        out
    }

    /// 看得到的卡還有例句在寫、圖在畫，這次該再拿清單了
    pub(super) fn words_due(&self, beat: u32) -> bool {
        let v = self.words_view();
        (self.words_out(&v, false).into_iter()).any(|i| i.again(beat))
    }

    /// 畫之前叫：看得到的圖還沒拿的去拿
    pub(crate) fn words_pics(&mut self, cx: &mut Context<Self>) {
        let v = self.words_view();
        let want: Vec<Illustration> = (self.words_out(&v, true).into_iter())
            .filter_map(|i| i.illustration.clone())
            .filter(|i| key(i).is_some_and(|k| !self.words.pics.contains_key(k)))
            .collect();
        let Some(api) = self.api.clone() else { return };
        for i in want {
            if let Some(svg) = i.svg {
                let (w, h) = svg_size(&svg).unwrap_or((8., 5.));
                let image = svg_image(&svg);
                let pic = Pic::Here(Thumb { image, w, h }.into());
                self.words.pics.insert(svg, pic);
                continue;
            }
            let Some(url) = i.image else { continue };
            self.words.pics.insert(url.clone(), Pic::Wait);
            let api = api.clone();
            cx.spawn(async move |this, cx| {
                let (a, u) = (api.clone(), url.clone());
                let got = (cx.background_executor())
                    .spawn(async move { picture::whole(a.lesson_paint(&u).ok()?) })
                    .await;
                let _ = this.update(cx, |r, cx| {
                    if r.same_api(&api) {
                        let pic = got.map_or(Pic::Miss, |p| Pic::Here(p.into()));
                        r.words.pics.insert(url, pic);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// 這個字的圖；沒有圖、也沒在畫是 None。`w`：最多多寬。`card`：放在小卡裡（矮一點、不能點開）
    pub(super) fn words_pic(
        &self,
        i: &Item,
        w: f32,
        card: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let Some(ill) = &i.illustration else {
            return i.drawing().then(|| small(say::DRAWING, t));
        };
        let fig = match self.words.pics.get(key(ill)?) {
            Some(Pic::Here(f)) => f,
            Some(Pic::Miss) => {
                let k = key(ill)?.to_owned();
                return Some(
                    (div().flex().items_center().gap(px(8.)))
                        .child(small(say::NO_PIC, t))
                        .child(
                            Button::new(("word-pic-again", usize::from(card)))
                                .ghost()
                                .xsmall()
                                .label("再試一次")
                                .on_click(cx.listener(move |r, _, _, cx| {
                                    r.words.pics.remove(&k);
                                    cx.notify();
                                })),
                        ),
                );
            }
            _ => return Some(small("圖載入中…", t)),
        };
        let Thumb {
            image,
            w: pw,
            h: ph,
        } = fig.thumb();
        let ratio = (pw / ph).clamp(0.4, 4.);
        let w = fits(ratio, w, if card { IN_CARD } else { TALL });
        let big = image.clone();
        let pic = div()
            .id(("word-pic", usize::from(card)))
            .w(px(w))
            .max_w_full()
            .aspect_ratio(ratio)
            .rounded(px(ui::R))
            .overflow_hidden()
            // 貼圖去背：墊淺色底，深色主題也看得清楚
            .bg(rgb(STICKER_BG))
            .child(
                gpui_kit::img(fig.at(w))
                    .size_full()
                    .rounded(px(ui::R))
                    .object_fit(gpui_kit::ObjectFit::Contain),
            )
            .when(!card, |d| {
                d.cursor_pointer()
                    .tooltip(|w, cx| Tooltip::new("點一下放大").build(w, cx))
                    .on_click(move |_, _, cx| {
                        cx.set_global(BigFig(Some(big.clone()), Some(STICKER_BG)))
                    })
            });
        let cap = ill.cap().map(|c| small(c.to_owned(), t));
        Some((div().flex().flex_col().gap(px(2.)).child(pic)).children(cap))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 圖照比例縮_窄欄跟著窄_方的不要太大() {
        assert_eq!(fits(4. / 3., 600., TALL), 320.);
        assert_eq!(fits(4. / 3., 200., TALL), 200.);
        assert_eq!(fits(1., 600., TALL), SQUARE);
        assert_eq!(fits(1., 600., IN_CARD), IN_CARD);
    }
}
