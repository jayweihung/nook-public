//! LLM 頁的「送去訓練」（#1195）：旋鈕選的這份設定送到家裡的訓練機，看排隊、練到第幾步、取消，練好的下載下來。
//! 送之前擋什麼、每一步怎麼說都在 `nook_core::llm::train`（手機同一份），這裡只接連網和畫。

use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::{div, prelude::*, rgb, Context, Div, FontWeight};
use nook_core::eda;
use nook_core::llm::train::{Tone, Trainer};

use super::digits;
use crate::theme::{px, tx, Tokens};
use crate::{ui, Root};

/// 送去訓練那塊：在跑的那筆、練好的下載到哪
#[derive(Default)]
pub(crate) struct Train {
    pub(crate) t: Trainer,
    /// 接過上次記的那筆了（第一次打開 LLM 頁才讀，登出後重來）
    resumed: bool,
    /// 每秒重畫在跑（正在停、等 429 倒數）
    ticking: bool,
    /// 下載中
    pub(super) fetching: bool,
    /// 下載的結果：放在哪，或為什麼沒拿到
    note: Option<(bool, String)>,
}

impl Root {
    /// 第一次打開 LLM 頁：接回上次記的那筆；有在跑的就接著看（main.rs 的 render 叫，llm_prepare 裡）
    pub(super) fn train_prepare(&mut self, cx: &mut Context<Self>) {
        if !self.llm.train.resumed {
            self.llm.train.resumed = true;
            self.llm.train.t = Trainer::new(eda::dir());
        }
        // 有在跑的接著看；沒記的查一次清單（換了裝置、上次沒收到回覆）
        if self.llm.train.t.wants() {
            self.train_pump(cx);
        }
    }

    fn train_send(&mut self, cx: &mut Context<Self>) {
        self.llm.train.note = None;
        let desk = self.llm.desk.clone();
        self.llm.train.t.send(&desk, Instant::now());
        self.train_pump(cx);
        self.train_tick(cx);
    }

    fn train_stop(&mut self, cx: &mut Context<Self>) {
        self.llm.train.t.stop(Instant::now());
        self.train_pump(cx);
        self.train_tick(cx);
    }

    /// 送出去、看跑到哪、取消，一步一步到結束
    fn train_pump(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(api) = self.api.clone() else {
            return;
        };
        let Some((want, ms)) = self.llm.train.t.ask() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let bg = cx.background_executor().clone();
            bg.timer(Duration::from_millis(ms)).await;
            let (a, w) = (api.clone(), want.clone());
            let got = bg.spawn(async move { a.eda_train(&w) }).await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                r.llm.train.t.got(&want, got, Instant::now());
                r.train_pump(cx);
                r.train_tick(cx);
            });
        })
        .detach();
    }

    /// 正在停、等 429 倒數時每秒重畫，數字才會走
    fn train_tick(&mut self, cx: &mut Context<Self>) {
        if self.llm.train.ticking || !self.llm.train.t.ticking(Instant::now()) {
            return;
        }
        self.llm.train.ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let go = this.update(cx, |r, cx| {
                cx.notify();
                let go = r.llm.train.t.ticking(Instant::now());
                r.llm.train.ticking = go;
                go
            });
            if !go.unwrap_or(false) {
                break;
            }
        })
        .detach();
    }

    /// 練好的三個檔下載到這台，打開那個資料夾
    fn train_fetch(&mut self, cx: &mut Context<Self>) {
        let (Some(got), Some(api)) = (self.llm.train.t.usable().cloned(), self.api.clone()) else {
            return;
        };
        let Some(dir) = eda::dir() else {
            self.llm.train.note = Some((false, "找不到快取資料夾，存不了模型檔".into()));
            return cx.notify();
        };
        self.llm.train.fetching = true;
        self.llm.train.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move { a.train_files(&got, &dir) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 下載到一半登出、換帳號：不打開資料夾、不把上一個人的寫在畫面上
                if !r.same_api(&api) {
                    return;
                }
                r.llm.train.fetching = false;
                r.llm.train.note = Some(match got {
                    Ok(ps) => {
                        cx.reveal_path(&ps[1]);
                        let at = ps[1].parent().map(|p| p.display().to_string());
                        (
                            true,
                            format!(
                                "下載好了，放在 {}。電腦版還沒有跑模型的頁：手機 LLM 頁的「跑模型」選這三個檔就能寫字",
                                at.unwrap_or_default()
                            ),
                        )
                    }
                    Err(e) => (false, format!("模型檔沒拿到：{e}")),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// 送去訓練那塊：一句現在怎樣、送出和取消（取消一直擺著，沒在練時按不下去）、練完的數字、拿模型檔
    pub(super) fn train_card(&self, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let tr = &self.llm.train;
        let v = tr.t.view(&self.llm.desk, Instant::now());
        let color = match v.tone {
            Tone::Calm | Tone::Busy => t.fg,
            Tone::Good => t.ok,
            Tone::Bad => t.warn,
        };
        let keys = (div().flex().flex_wrap().items_center().gap(px(8.)))
            .child(
                Button::new("train-send")
                    .small()
                    .primary()
                    .icon(Lucide::Play)
                    .label("送去訓練")
                    .tooltip("只送旋鈕選的這份設定（複製 JSON 那份），練好可以拿來寫字")
                    .disabled(!v.send)
                    .on_click(cx.listener(|r, _, _, cx| r.train_send(cx))),
            )
            // 取消一直擺著：沒有在練的時候按不下去
            .child(
                Button::new("train-stop")
                    .small()
                    .icon(Lucide::Square)
                    .label(v.cancel)
                    .tooltip(if v.busy {
                        "叫訓練機停下來，最多約 22 秒"
                    } else {
                        "現在沒有在練的，不用取消"
                    })
                    .disabled(!v.busy)
                    .on_click(cx.listener(|r, _, _, cx| r.train_stop(cx))),
            )
            .children(v.usable.then(|| {
                Button::new("train-fetch")
                    .small()
                    .ghost()
                    .icon(Lucide::Download)
                    .label("下載模型檔")
                    .tooltip("設定、模型、詞表三個檔下載到這台，核過 sha256")
                    .loading(tr.fetching)
                    .disabled(tr.fetching)
                    .on_click(cx.listener(|r, _, _, cx| r.train_fetch(cx)))
            }));
        let small = |s: String, c: u32| (div().text_size(tx(12.)).text_color(rgb(c))).child(s);
        let facts = (!v.facts.is_empty()).then(|| {
            (digits(div())
                .flex()
                .flex_wrap()
                .gap_x(px(24.))
                .gap_y(px(8.))
                .pt(px(4.)))
            .children(v.facts.iter().map(|(name, value)| {
                (div().flex().flex_col())
                    .child(small(name.to_string(), t.muted))
                    .child(
                        (div().text_size(tx(15.)))
                            .font_weight(FontWeight::MEDIUM)
                            .child(value.clone()),
                    )
            }))
        });
        // 不能送的原因：在跑、正在等 429 的時候上面那句已經講了
        let why_not = v.why_not.clone().filter(|_| !v.busy && v.tone != Tone::Bad);
        ui::card(t)
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(ui::heading("送去訓練"))
            .child(
                (digits(div()).text_size(tx(14.)).line_height(tx(22.)))
                    .text_color(rgb(color))
                    .when(v.tone == Tone::Good, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(v.say.clone()),
            )
            .children(facts)
            .children(v.unusable.clone().map(|u| small(u, t.muted)))
            .children(why_not.map(|w| small(w, t.warn)))
            .children(
                (v.hint.clone())
                    .filter(|_| v.send)
                    .map(|h| small(h, t.muted)),
            )
            .child(keys)
            .children((tr.note.clone()).map(|(ok, n)| small(n, if ok { t.muted } else { t.warn })))
    }
}
