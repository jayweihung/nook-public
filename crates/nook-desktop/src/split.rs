//! 可以拖的分隔線：主選單、Natasha 欄、晶片頁的清單和檔案欄（站長 12/20：「分隔線可以調整，不用釘死」）。
//! 拖完記在這台的外觀設定（Look.widths），下次開一樣寬；雙擊回預設。
//! 線本身不佔版面：零寬的一條，裡面左右各伸 3 點讓滑鼠抓得到。

use gpui_kit::{
    canvas, div, prelude::*, rgb, Context, CursorStyle, DispatchPhase, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Window,
};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable};

use crate::theme::{self, px, Tokens};
use crate::Root;

/// 一個可以拖寬的欄
pub(crate) struct Pane {
    /// 記在 Look.widths 的名字
    pub key: &'static str,
    pub def: f32,
    pub min: f32,
    pub max: f32,
    /// 最多佔幾成：視窗窄時再夾一次，中間不被擠掉（記下的寬度不動，視窗拉寬就回來）
    pub share: f32,
    /// 幾成是照中間那塊的寬算（晶片頁裡的欄）；false 照整個視窗
    pub inner: bool,
    /// 線在欄的右邊（往右拖變寬）；false 是線在左邊（Natasha 欄，往左拖變寬）
    pub right: bool,
}

pub(crate) const SIDEBAR: Pane = Pane {
    key: "sidebar",
    def: 200.,
    min: 150.,
    max: 360.,
    share: 0.22,
    inner: false,
    right: true,
};
pub(crate) const NATASHA: Pane = Pane {
    key: "natasha",
    def: 320.,
    min: 260.,
    max: 720.,
    share: 0.4,
    inner: false,
    right: false,
};
pub(crate) const CHIP_LIST: Pane = Pane {
    key: "chip-list",
    def: 280.,
    min: 200.,
    max: 560.,
    share: 0.35,
    inner: true,
    right: true,
};
pub(crate) const CHIP_LEFT: Pane = Pane {
    key: "chip-left",
    def: 200.,
    min: 140.,
    max: 480.,
    share: 0.3,
    inner: true,
    right: true,
};
/// 晶片動手題：題目在波形左邊
pub(crate) const CHIP_DRILL: Pane = Pane {
    key: "chip-drill",
    def: 360.,
    min: 280.,
    max: 560.,
    share: 0.45,
    inner: true,
    right: true,
};

/// 上課：黑板在講解左邊。記的是千分之幾（視窗、Natasha 欄變寬變窄都照比例跟著分）；
/// 沒拖過照這張的內容分（lesson.rs 的 board_auto），`def` 用不到
pub(crate) const SEAT_BOARD: Pane = Pane {
    key: "seat-board",
    def: 0.,
    min: 300.,
    max: f32::MAX,
    share: 0.66,
    inner: true,
    right: true,
};

/// Wiki 的分類欄（寬度照視窗，不能拖）；家裡的和這台電腦的一起收
pub(crate) const WIKI: &str = "wiki";
/// Wiki 右邊「這頁的目錄」；家裡的和這台電腦的一起收
pub(crate) const WIKI_TOC: &str = "wiki-toc";

/// 這欄收起來了
pub(crate) fn folded(key: &str) -> bool {
    theme::look().folded.contains(key)
}

/// 收起、打開左欄的鈕；記在這台，下次打開照舊
pub(crate) fn fold_button<V: 'static>(
    key: &'static str,
    what: &str,
    cx: &mut Context<V>,
) -> Button {
    let tip = format!("{}{what}", if folded(key) { "打開" } else { "收起" });
    Button::new(SharedString::from(format!("fold-{key}")))
        .ghost()
        .small()
        .icon(IconName::PanelLeft)
        .tooltip(tip.clone())
        .accessibility_label(tip)
        .on_click(cx.listener(move |_, _, window, cx| {
            theme::change(|l| l.fold(key), window, cx);
            cx.notify();
        }))
}

fn cap(p: &Pane, w: f32) -> f32 {
    if w <= 0. {
        return p.max;
    }
    (w * p.share).floor().clamp(p.min, p.max)
}

/// 正在拖的那條
pub(crate) struct Drag {
    key: &'static str,
    x0: Pixels,
    w0: f32,
    min: f32,
    max: f32,
    right: bool,
    now: f32,
}

impl Root {
    /// 這欄現在多寬：正在拖就是拖到的，不然是記下的（超出範圍夾回去），沒記過用預設；再照視窗（或中間那塊）的寬夾一次
    pub(crate) fn pane_w(&self, p: &Pane) -> f32 {
        if let Some(d) = self.split.as_ref().filter(|d| d.key == p.key) {
            return d.now;
        }
        let w = (theme::look().widths.get(p.key)).map_or(p.def, |&w| w as f32);
        w.clamp(p.min, self.pane_max(p))
    }

    /// 上課的黑板現在多寬；`auto` 是沒拖過時照內容分的寬
    pub(crate) fn seat_board_w(&self, auto: f32) -> f32 {
        let p = &SEAT_BOARD;
        if let Some(d) = self.split.as_ref().filter(|d| d.key == p.key) {
            return d.now;
        }
        let w = (theme::look().widths.get(p.key)).map_or(auto, |&k| k as f32 / 1000. * self.main_w);
        w.clamp(p.min, self.pane_max(p))
    }

    /// 這欄在現在的視窗最寬多少（不小於 min；還沒畫過、不知道視窗多寬時照 max）
    fn pane_max(&self, p: &Pane) -> f32 {
        cap(p, if p.inner { self.main_w } else { self.view_w })
    }

    /// 欄邊那條線（放在欄的右邊或左邊，跟欄同一層）
    pub(crate) fn splitter(
        &self,
        p: &'static Pane,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.splitter_at(p, self.pane_w(p), t, cx)
    }

    /// 同 [`Root::splitter`]，`w0` 是這欄現在畫多寬
    pub(crate) fn splitter_at(
        &self,
        p: &'static Pane,
        w0: f32,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let on = self.split.as_ref().is_some_and(|d| d.key == p.key);
        let accent = t.accent;
        div().relative().flex_none().w(px(0.)).h_full().child(
            div()
                .id(SharedString::from(format!("split-{}", p.key)))
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(-3.))
                .w(px(6.))
                .cursor(CursorStyle::ResizeLeftRight)
                .when(on, |d| d.bg(rgb(accent)).opacity(0.5))
                .hover(move |d| d.bg(rgb(accent)).opacity(0.35))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |r, ev: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        if ev.click_count >= 2 {
                            r.split = None;
                            r.set_look(|l| _ = l.widths.remove(p.key), window, cx);
                            return;
                        }
                        r.split = Some(Drag {
                            key: p.key,
                            x0: ev.position.x,
                            w0,
                            min: p.min,
                            max: r.pane_max(p),
                            right: p.right,
                            now: w0,
                        });
                        cx.notify();
                    }),
                ),
        )
    }

    /// 拖著線的時候掛在視窗上聽滑鼠（不管滑到哪個元件上、拖出元件外都收得到），底下的波形、閱讀器不跟著動
    pub(crate) fn split_watch(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        self.split.as_ref()?;
        let me = cx.entity().downgrade();
        let watch = move |_, _, window: &mut Window, _: &mut gpui_kit::App| {
            let m = me.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let held = ev.pressed_button == Some(MouseButton::Left);
                _ = m.update(cx, |r, cx| r.split_move(ev.position, held, window, cx));
                cx.stop_propagation();
            });
            let m = me.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                _ = m.update(cx, |r, cx| r.split_end(window, cx));
                cx.stop_propagation();
            });
        };
        Some(canvas(|_, _, _| {}, watch).absolute().size_0())
    }

    /// 拖著線滑鼠動了：改寬；放開了（移出視窗放開也算）就記下來
    fn split_move(
        &mut self,
        at: Point<Pixels>,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self.split.as_mut() else { return };
        if !held {
            return self.split_end(window, cx);
        }
        let dx = theme::unpx(at.x - d.x0);
        let w = d.w0 + if d.right { dx } else { -dx };
        d.now = w.clamp(d.min, d.max).round();
        cx.notify();
    }

    /// 放開：記進外觀設定
    fn split_end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.split.take() else { return };
        if d.now != d.w0 {
            let w = if d.key == SEAT_BOARD.key {
                d.now / self.main_w.max(1.) * 1000.
            } else {
                d.now
            };
            self.set_look(
                |l| _ = l.widths.insert(d.key.into(), w.round() as u32),
                window,
                cx,
            );
        } else {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 視窗窄時欄寬照視窗夾_不小於最小寬() {
        // 還沒畫過：照 max
        assert_eq!(cap(&NATASHA, 0.), 720.);
        // 寬螢幕：照 max
        assert_eq!(cap(&NATASHA, 2400.), 720.);
        // 1200 寬：Natasha 最多 480、主選單最多 264，中間還留 1200-64-480-264=392
        assert_eq!(cap(&NATASHA, 1200.), 480.);
        assert_eq!(cap(&SIDEBAR, 1200.), 264.);
        // 很窄：不小於 min
        assert_eq!(cap(&NATASHA, 500.), 260.);
    }

    #[test]
    fn 上課黑板拖到底_講解也留得下() {
        // 剛好分兩欄的寬：黑板 300 到 633，另一邊至少剩三分之一
        assert_eq!(cap(&SEAT_BOARD, 960.), 633.);
        // 視窗縮小再拉回來都照比例，不超過這時的上限
        assert_eq!(cap(&SEAT_BOARD, 1600.), 1056.);
    }
}
