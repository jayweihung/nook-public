//! 波形頁的協定翻譯（#936）：選 UART／SPI／I2C 和線，後端翻成字，畫成波形下面多出來的列。
//! 只有模擬機跑出來的和範例的波形能翻；使用者自己電腦上的檔不送後端（[`Root::dec_send`] 擋）。

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Selectable, Sizable};
use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, Entity, SharedString, Window};
use nook_core::proto::{self, Decoded, Options, Proto, PROTOS};
use nook_core::wave::{self as cw, SigId};

use super::Opened;
use crate::theme::{px, tx, Tokens};
use crate::Root;

#[derive(Default)]
pub(super) struct Panel {
    pub(super) open: bool,
    /// UART 每秒幾位元，空的就讓後端猜
    baud: Option<Entity<InputState>>,
}

/// 這個波形檔的翻譯
#[derive(Default)]
pub(super) struct Decode {
    /// PROTOS 的第幾個；None 還沒選
    pub(super) proto: Option<usize>,
    /// 協定的每條線接哪條訊號
    lines: Vec<Option<SigId>>,
    mode: u8,
    /// 送出去幾次：換了線、換了協定，舊的回來不接
    seq: u64,
    busy: bool,
    got: Option<Arc<Decoded>>,
    /// 下面那句：翻出幾格、為什麼不行
    say: Option<SharedString>,
}

impl Decode {
    /// 翻好的和是哪個協定（畫波形列用）
    pub(super) fn done(&self) -> Option<(Arc<Decoded>, &'static Proto)> {
        Some((self.got.clone()?, &PROTOS[self.proto?]))
    }

    /// 多出幾列
    pub(super) fn count(&self) -> usize {
        self.done().map_or(0, |(d, p)| d.count(p))
    }

    /// 選的東西變了：舊的結果拿掉
    fn reset(&mut self) {
        self.seq += 1;
        self.busy = false;
        self.got = None;
        self.say = None;
    }
}

impl Root {
    pub(super) fn dec_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chip.dec.baud.is_none() {
            let q = cx.new(|cx| InputState::new(window, cx).placeholder("每秒位元，空的就猜"));
            self.chip.dec.baud = Some(q);
        }
    }

    pub(super) fn dec_toggle(&mut self, cx: &mut Context<Self>) {
        self.chip.dec.open = !self.chip.dec.open;
        cx.notify();
    }

    /// 選協定：照訊號名字先猜每條線
    fn dec_proto(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let names: Vec<(SigId, &str)> = (o.tree.iter())
            .flat_map(|m| &m.signals)
            .filter(|s| s.width == 1)
            .map(|s| (s.id, s.name.as_str()))
            .collect();
        o.dec.lines = PROTOS[i].guess(&names);
        o.dec.proto = Some(i);
        o.dec.reset();
        self.chip_changed(cx);
    }

    /// 按某條線：接上選起來那條訊號；已經是它就拿掉
    fn dec_line(&mut self, l: usize, cx: &mut Context<Self>) {
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let sel = o.sel.filter(|&s| o.width(s) == 1);
        let now = o.dec.lines.get(l).copied().flatten();
        if sel.is_none() && now.is_none() {
            // 寫在按的這排旁邊：寫在頁頂的說明列，按的人看不到
            o.dec.say = Some("先在波形點一條一個位元的訊號名字，再按這裡接上去".into());
            return self.chip_changed(cx);
        }
        if let Some(x) = o.dec.lines.get_mut(l) {
            *x = sel.filter(|&s| now != Some(s));
        }
        o.dec.reset();
        self.chip_changed(cx);
    }

    /// 送後端翻。使用者自己電腦上的檔不送，沒有放行的辦法
    fn dec_send(&mut self, cx: &mut Context<Self>) {
        if self.chip_local().is_some() {
            return;
        }
        let Some(api) = self.api.clone() else { return };
        let baud = (self.chip.dec.baud.as_ref()).map(|q| q.read(cx).value().trim().to_owned());
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let Some(p) = o.dec.proto.map(|i| &PROTOS[i]) else {
            return;
        };
        if o.dec.busy {
            return;
        }
        o.dec.reset();
        let on: Vec<bool> = o.dec.lines.iter().map(Option::is_some).collect();
        let baud = match baud.filter(|b| p.id == "uart" && !b.is_empty()) {
            None => Ok(None),
            Some(b) => (b.parse::<u32>().ok().filter(|b| *b > 0))
                .map(Some)
                .ok_or("每秒位元要打數字，例如 9600；空的就猜"),
        };
        let baud = match (p.missing(&on), baud) {
            (Some(e), _) => {
                o.dec.say = Some(e.into());
                return self.chip_changed(cx);
            }
            (None, Err(e)) => {
                o.dec.say = Some(e.into());
                return self.chip_changed(cx);
            }
            (None, Ok(b)) => b,
        };
        let opt = Options {
            baud,
            mode: o.dec.mode,
        };
        let (at, ids): (Vec<usize>, Vec<SigId>) = (o.dec.lines.iter().enumerate())
            .filter_map(|(i, s)| Some((i, (*s)?)))
            .unzip();
        o.dec.busy = true;
        o.dec.say = Some("翻譯中…".into());
        let (seq, scale) = (o.dec.seq, o.scale);
        let wave = o.wave.clone();
        let mine = wave.clone();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let ch = (wave.lock())
                        .map_err(|_| "波形檔壞了，請再開一次".to_string())?
                        .changes(&ids, proto::MAX)?;
                    let lines: Vec<(usize, usize)> =
                        at.into_iter().enumerate().map(|(i, l)| (l, i)).collect();
                    let d = (api.eda_decode(p, &lines, &ch, opt))
                        .map_err(|e| nook_core::eda::error_text(&e))?;
                    let cut = (ch.cut).then(|| {
                        let t = scale.map_or(0., |s| ch.end / s.ns());
                        cw::fmt_time(scale, t.round() as u64)
                    });
                    Ok::<_, String>((d.say(cut.as_deref()), d))
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                let Some(o) =
                    (r.chip.wave_mut()).filter(|o| Arc::ptr_eq(&o.wave, &mine) && o.dec.seq == seq)
                else {
                    return;
                };
                o.dec.busy = false;
                match got {
                    Ok((say, d)) => {
                        o.dec.say = Some(say.into());
                        o.dec.got = Some(Arc::new(d));
                    }
                    Err(e) => o.dec.say = Some(e.into()),
                }
                r.chip_changed(cx);
            });
        })
        .detach();
        self.chip_changed(cx);
    }

    /// 波形上面那排：選協定、每條線接哪條、翻譯
    pub(super) fn dec_bar(&self, o: &Opened, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .pb(px(8.))
            .text_size(tx(13.))
            .text_color(rgb(t.muted));
        if self.chip_local().is_some() {
            return bar
                .child("翻譯要送到家裡算。這是你電腦上的檔，不會送出去，所以不能翻譯")
                .into_any_element();
        }
        if self.api.is_none() {
            return bar.child("登入後才能翻譯").into_any_element();
        }
        let d = &o.dec;
        let bar = bar.children(PROTOS.iter().enumerate().map(|(i, p)| {
            Button::new(("dec-proto", i))
                .outline()
                .small()
                .label(p.name)
                .selected(d.proto == Some(i))
                .on_click(cx.listener(move |r, _, _, cx| r.dec_proto(i, cx)))
        }));
        let Some(p) = d.proto.map(|i| &PROTOS[i]) else {
            return bar
                .child("選波形裡走的是哪一種，會把一個一個位元翻成字")
                .into_any_element();
        };
        bar.children(p.lines.iter().enumerate().map(|(i, l)| {
            let on = d.lines.get(i).copied().flatten().and_then(|s| o.name(s));
            Button::new(("dec-line", i))
                .ghost()
                .small()
                .label(match on {
                    Some(n) => format!("{}：{n}", l.name),
                    None if l.need => format!("{}：還沒選", l.name),
                    None => format!("{}：沒有", l.name),
                })
                .tooltip("先點訊號的名字，再按這裡接上去；再按一次拿掉")
                .on_click(cx.listener(move |r, _, _, cx| r.dec_line(i, cx)))
        }))
        .children(
            (self.chip.dec.baud.as_ref())
                .filter(|_| p.id == "uart")
                .map(|q| div().w(px(160.)).child(Input::new(q).small())),
        )
        .children((p.id == "spi").then(|| {
            Button::new("dec-mode")
                .ghost()
                .small()
                .label(format!("模式 {}", d.mode))
                .tooltip("SPI 模式 0–3：時脈平常是 0 還是 1、在哪個邊讀資料。點一下換")
                .on_click(cx.listener(|r, _, _, cx| {
                    if let Some(o) = r.chip.wave_mut() {
                        o.dec.mode = (o.dec.mode + 1) % 4;
                        o.dec.reset();
                        r.chip_changed(cx);
                    }
                }))
        }))
        .child(
            Button::new("dec-go")
                .small()
                .label("翻譯")
                .loading(d.busy)
                .on_click(cx.listener(|r, _, _, cx| r.dec_send(cx))),
        )
        .children(d.say.clone())
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // mutation：拿掉 dec_send 開頭那行 → 自己電腦上的波形會送到家裡（公司的檔不能出公司電腦）
    #[test]
    fn 送翻譯前先看是不是本機檔() {
        let src = include_str!("decode.rs");
        let (_, body) = src.split_once("fn dec_send(").unwrap();
        let first = body.split_once("{\n").unwrap().1.trim_start();
        assert!(first.starts_with("if self.chip_local().is_some() {\n            return;"));
        let code = src.split("#[cfg(test)]").next().unwrap();
        assert_eq!(code.matches(".eda_decode(").count(), 1, "只有這一個入口");
    }
}
