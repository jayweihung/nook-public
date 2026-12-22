//! 波形頁的觸發（#936）：像邏輯分析儀那樣等到某個條件才停。每條訊號設一個條件（0、1、↑、↓、等於某值），
//! 全部成立的那一刻把游標移過去；找的規則在 nook_core::wave::Wave::find。只讀開著的波形，本機檔也能用、不連後端。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::{
    div, prelude::*, rgb, AnyElement, Context, Entity, SharedString, Subscription, Window,
};
use nook_core::wave::{self as cw, Cond, SigId, Trig};

use super::Opened;
use crate::theme::{px, tx, Tokens};
use crate::Root;

#[derive(Default)]
pub(super) struct Panel {
    pub(super) open: bool,
    /// 匯流排要等的值
    value: Option<Entity<InputState>>,
    _sub: Option<Subscription>,
}

/// 一位元訊號的四個選擇
const BITS: [&str; 4] = ["0", "1", "↑", "↓"];

fn bit_cond(s: &str) -> Cond {
    match s {
        "↑" => Cond::Rise,
        "↓" => Cond::Fall,
        s => Cond::Is(s.into()),
    }
}

/// 條件寫成字：`clk ↑`、`data ＝ 1F`
fn say(name: &str, c: &Cond) -> String {
    match c {
        Cond::Rise => format!("{name} ↑"),
        Cond::Fall => format!("{name} ↓"),
        Cond::Is(v) => format!("{name} ＝ {}", v.to_uppercase()),
    }
}

impl Opened {
    pub(super) fn width(&self, id: SigId) -> u32 {
        (self.tree.iter())
            .flat_map(|m| &m.signals)
            .find(|s| s.id == id)
            .map_or(0, |s| s.width)
    }

    /// 一條訊號只留一個條件
    fn set_trig(&mut self, sig: SigId, cond: Cond) {
        let radix = self.rx(sig);
        let new = Trig { sig, radix, cond };
        match self.trigs.iter_mut().find(|t| t.sig == sig) {
            Some(t) => *t = new,
            None => self.trigs.push(new),
        }
    }
}

impl Root {
    /// 輸入框要 window 才建得起來，畫晶片頁前建一次
    pub(super) fn trig_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chip.trig.value.is_some() {
            return;
        }
        let v = cx.new(|cx| InputState::new(window, cx).placeholder("要等的值"));
        let sub = cx.subscribe_in(&v, window, |r, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                r.trig_value(cx);
            }
        });
        (self.chip.trig.value, self.chip.trig._sub) = (Some(v), Some(sub));
    }

    pub(super) fn trig_toggle(&mut self, cx: &mut Context<Self>) {
        self.chip.trig.open = !self.chip.trig.open;
        cx.notify();
    }

    /// 匯流排：把打的值設成選起來那條的條件
    fn trig_value(&mut self, cx: &mut Context<Self>) {
        let Some(text) = (self.chip.trig.value.as_ref()).map(|v| v.read(cx).value().to_string())
        else {
            return;
        };
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        let Some(s) = o.sel else { return };
        let note = match cw::cond(&text, o.rx(s), o.width(s)) {
            Ok(c) => {
                o.set_trig(s, c);
                None
            }
            Err(e) => Some(e.into()),
        };
        self.chip.note = note;
        cx.notify();
    }

    /// 從游標往後（往前）找全部條件成立的那一刻；沒游標就從檔頭（檔尾）找
    pub(super) fn trig_find(&mut self, fwd: bool, cx: &mut Context<Self>) {
        let Some(o) = self.chip.wave_mut() else {
            return;
        };
        if o.trigs.is_empty() {
            self.chip.trig.open = true;
            self.chip.note = Some("先點一條訊號的名字，選它要等什麼".into());
            cx.notify();
            return;
        }
        let (trigs, from) = (o.trigs.clone(), o.cursor);
        let none = match (from, fwd) {
            (None, _) => "整段波形裡，這些條件沒有同時成立過",
            (_, true) => "游標後面沒有再成立了",
            (_, false) => "游標前面沒有成立過",
        };
        self.chip_jump(move |w| w.find(&trigs, from, fwd), none, cx);
    }

    /// 波形上面那排：選起來那條要等什麼、已經設的條件、找上／下一次
    pub(super) fn trig_bar(&self, o: &Opened, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let gray = |s: SharedString| div().text_color(rgb(t.muted)).child(s);
        let pick = match o.sel.and_then(|s| Some((s, o.name(s)?))) {
            None => vec![gray("點一條訊號的名字，選它要等什麼".into()).into_any_element()],
            Some((s, name)) => {
                let mut v = vec![gray(format!("{name} 等到").into()).into_any_element()];
                if o.width(s) == 1 {
                    v.extend(BITS.map(|b| {
                        Button::new(b)
                            .outline()
                            .small()
                            .label(b)
                            .tooltip(match b {
                                "↑" => "從 0 變成 1 的那一刻",
                                "↓" => "從 1 變成 0 的那一刻",
                                "0" => "是 0 的時候",
                                _ => "是 1 的時候",
                            })
                            .on_click(cx.listener(move |r, _, _, cx| {
                                if let Some(o) = r.chip.wave_mut() {
                                    o.set_trig(s, bit_cond(b));
                                    cx.notify();
                                }
                            }))
                            .into_any_element()
                    }));
                } else if let Some(q) = &self.chip.trig.value {
                    v.push(
                        div()
                            .w(px(120.))
                            .child(Input::new(q).small())
                            .into_any_element(),
                    );
                    v.push(
                        Button::new("trig-set")
                            .outline()
                            .small()
                            .label("設定")
                            .tooltip(format!(
                                "照這條現在的寫法打（{}），x、z 也可以",
                                o.rx(s).label()
                            ))
                            .on_click(cx.listener(|r, _, _, cx| r.trig_value(cx)))
                            .into_any_element(),
                    );
                }
                v
            }
        };
        let set = o.trigs.iter().map(|tr| {
            let s = tr.sig;
            Button::new(("trig-del", s))
                .small()
                .icon(Lucide::X)
                .label(say(o.name(s).unwrap_or("?"), &tr.cond))
                .tooltip("拿掉這個條件")
                .on_click(cx.listener(move |r, _, _, cx| {
                    if let Some(o) = r.chip.wave_mut() {
                        o.trigs.retain(|t| t.sig != s);
                        cx.notify();
                    }
                }))
        });
        let none = o.trigs.is_empty();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .pb(px(8.))
            .text_size(tx(13.))
            .children(pick)
            .children(set)
            .child(
                Button::new("trig-prev")
                    .ghost()
                    .small()
                    .label("找上一次")
                    .disabled(none)
                    .tooltip("從游標往前找（Shift＋N）")
                    .on_click(cx.listener(|r, _, _, cx| r.trig_find(false, cx))),
            )
            .child(
                Button::new("trig-next")
                    .ghost()
                    .small()
                    .label("找下一次")
                    .disabled(none)
                    .tooltip("從游標往後找全部條件都成立的那一刻，沒放游標就從頭找（N）")
                    .on_click(cx.listener(|r, _, _, cx| r.trig_find(true, cx))),
            )
            .into_any_element()
    }
}
