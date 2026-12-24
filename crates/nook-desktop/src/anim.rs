//! 上課頁老師的動畫（重點的 anim）：黑板上按「播動畫」，蓋在內容上放一段沒有聲音的短片；播放、暫停、重播用網頁框內建的控制列。
//! 換張、離開教室、按 ✕ 或旁邊就關。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{
    canvas, div, prelude::*, AnyElement, Context, FontWeight, KeyDownEvent, SharedString, Window,
};
use nook_core::lesson::Anim;
use nook_core::media::{play_js, PlayerMsg};

use crate::theme::{px, tx};
use crate::{web, Root};

pub(crate) struct OpenAnim {
    caption: SharedString,
    url: String,
    page: web::Slot,
    /// 播不出來那一句
    status: Option<SharedString>,
}

const LOST: &str = "這段動畫播不出來，關掉再按一次試試";

impl Root {
    pub(crate) fn open_anim(&mut self, a: &Anim, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.api.as_ref().and_then(|api| api.media_url(&a.src));
        let page = web::Slot::default();
        let status = url.is_none().then(|| LOST.into());
        if url.is_some() {
            web::open(&page, web::Kind::Anim, window, cx);
        }
        self.classroom.anim = Some(OpenAnim {
            caption: a.caption.clone().into(),
            url: url.unwrap_or_default(),
            page,
            status,
        });
        cx.notify();
    }

    pub(crate) fn close_anim(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = self.classroom.anim.take() {
            if let Some(page) = a.page.borrow().as_ref() {
                page.blur();
            }
            cx.notify();
        }
    }

    /// Esc 關掉；吃掉這個鍵回 true
    pub(crate) fn anim_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let open = ev.keystroke.key == "escape" && self.classroom.anim.is_some();
        if open {
            self.close_anim(cx);
        }
        open
    }

    pub(crate) fn on_anim(&mut self, m: PlayerMsg, cx: &mut Context<Self>) {
        let Some(a) = self.classroom.anim.as_mut() else {
            return;
        };
        match m {
            PlayerMsg::Ready => {
                if let Some(page) = a.page.borrow().as_ref() {
                    page.eval(&play_js(&a.url, 0, 1., false));
                }
            }
            PlayerMsg::Esc => self.close_anim(cx),
            // 0 是沒有自動播：控制列還在，按播放就好
            PlayerMsg::Error(code) if code != 0 => {
                eprintln!("nook: 動畫播不出來（代碼 {code}）");
                self.anim_lost(LOST, cx);
            }
            _ => {}
        }
    }

    pub(crate) fn anim_lost(&mut self, why: &'static str, cx: &mut Context<Self>) {
        if let Some(a) = self.classroom.anim.as_mut() {
            // 點過影片的話鍵盤還在那一頁裡，按 Esc 才關得掉
            if let Some(page) = a.page.borrow().as_ref() {
                page.blur();
            }
            a.status = Some(why.into());
            cx.notify();
        }
    }

    /// 蓋在內容上那一層；`hidden` 是上面還有別的東西蓋著（原生網頁框要先收起來）
    pub(crate) fn anim_view(&self, hidden: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let a = self.classroom.anim.as_ref()?;
        let show = !hidden && a.status.is_none();
        if !show {
            if let Some(page) = a.page.borrow().as_ref() {
                page.place(None);
            }
        }
        let slot = a.page.clone();
        let white = gpui_kit::white();
        Some(
            div()
                .id("anim")
                .absolute()
                .inset_0()
                .occlude()
                .p(px(24.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .bg(gpui_kit::black())
                .on_click(cx.listener(|r, _, _, cx| r.close_anim(cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .text_color(white)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(tx(15.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(a.caption.clone()),
                        )
                        .child(
                            Button::new("anim-close")
                                .ghost()
                                .small()
                                .icon(Icon::new(Lucide::X).text_color(white))
                                .tooltip("關掉動畫")
                                .on_click(cx.listener(|r, _, _, cx| r.close_anim(cx))),
                        ),
                )
                .child(match a.status.clone().filter(|_| !show) {
                    Some(why) => div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(tx(15.))
                        .text_color(white)
                        .child(why)
                        .into_any_element(),
                    None => div()
                        .flex_1()
                        .min_h_0()
                        .child(
                            canvas(
                                |_, _, _| {},
                                move |b, _, _, _| {
                                    if let Some(page) = slot.borrow().as_ref().filter(|_| show) {
                                        page.place(Some(b));
                                    }
                                },
                            )
                            .size_full(),
                        )
                        .into_any_element(),
                })
                .into_any_element(),
        )
    }
}
