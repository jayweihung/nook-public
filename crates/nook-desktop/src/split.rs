//! 可以拖的分隔線：每一頁左右、上下分成兩塊的地方（站長 12/20：「分隔線可以調整，不用釘死」；12/26：整個 Nook 都要）。
//! 拖完記在這台的外觀設定（Look.widths），下次開一樣大；雙擊回預設。
//! 線本身不佔版面：零寬（上下排的是零高）的一條，伸出 6 點讓滑鼠抓得到，中間一小段淡色讓人看得出來。

use std::cell::RefCell;
use std::collections::HashMap;

use gpui_kit::{
    canvas, div, prelude::*, rgb, rgba, Context, CursorStyle, DispatchPhase, Div, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, WeakEntity, Window,
};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{IconName, Sizable};

use crate::theme::{self, px, Tokens};
use crate::Root;

/// 一個可以拖寬（`down` 是拖高）的欄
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
    /// 線在欄的右邊（往右拖變寬）；false 是線在左邊（Natasha 欄，往左拖變寬）。
    /// `down` 的一樣：線在下面（往下拖變高），false 是線在上面
    pub right: bool,
    /// 上下排的：拖的是高，幾成照視窗的高算
    pub down: bool,
}

/// 頁裡靠左的一欄，線在右邊
const fn col(key: &'static str, def: f32, min: f32, max: f32, share: f32) -> Pane {
    Pane {
        key,
        def,
        min,
        max,
        share,
        inner: true,
        right: true,
        down: false,
    }
}

/// 上下排靠上的一塊，線在下面
const fn row(key: &'static str, def: f32, min: f32, max: f32, share: f32) -> Pane {
    Pane {
        down: true,
        ..col(key, def, min, max, share)
    }
}

pub(crate) const SIDEBAR: Pane = Pane {
    key: "sidebar",
    def: 200.,
    min: 150.,
    max: 360.,
    share: 0.22,
    inner: false,
    right: true,
    down: false,
};
pub(crate) const NATASHA: Pane = Pane {
    key: "natasha",
    // 回答裡有圖：320 時橫的電路圖字小到看不清
    def: 440.,
    min: 260.,
    max: 720.,
    share: 0.4,
    inner: false,
    right: false,
    down: false,
};
pub(crate) const CHIP_LIST: Pane = Pane {
    key: "chip-list",
    def: 280.,
    min: 200.,
    max: 560.,
    share: 0.35,
    inner: true,
    right: true,
    down: false,
};
pub(crate) const CHIP_LEFT: Pane = Pane {
    key: "chip-left",
    def: 200.,
    min: 140.,
    max: 480.,
    share: 0.3,
    inner: true,
    right: true,
    down: false,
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
    down: false,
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
    down: false,
};

/// Wiki 的分類欄；沒拖過照視窗分（wiki.rs 的 tree_w），`def` 用不到。家裡的和這台電腦的一起收、一樣寬
pub(crate) const WIKI: Pane = col("wiki", 0., 132., 480., 0.35);
/// Wiki 右邊「這頁的目錄」；家裡的和這台電腦的一起收、一樣寬
pub(crate) const WIKI_TOC: Pane = Pane {
    right: false,
    ..col("wiki-toc", 200., 140., 420., 0.25)
};
/// 窄視窗的目錄接在分類下面：拖它上面那條改高；沒拖過最高佔那欄的 45%。
/// 上限不用夾：排的時候放不下就縮，分類至少留 min 這麼高
pub(crate) const WIKI_TOC_LOW: Pane = Pane {
    right: false,
    ..row("wiki-toc-low", 0., 80., 2000., 1.)
};

/// 手寫板（Natasha 欄、上課都是這塊的高），線在上面
pub(crate) const INK: Pane = Pane {
    right: false,
    inner: false,
    ..row("ink", 260., 140., 1400., 0.7)
};

/// LLM 設計台左邊的旋鈕
pub(crate) const LLM_SIDE: Pane = col("llm-side", 288., 220., 480., 0.45);
/// LLM 程式練習：題目在程式框左邊
pub(crate) const CODE_TASK: Pane = col("code-task", 320., 220., 560., 0.5);
/// LLM 程式練習的程式框；沒拖過照行數長，`def` 用不到
pub(crate) const CODE_EDIT: Pane = row("code-edit", 0., 120., 1200., 0.75);

/// 晶片「自己寫」：題目在程式框左邊
pub(crate) const WRITE_TASK: Pane = col("write-task", 300., 200., 560., 0.42);
/// 晶片「自己寫」的程式框
pub(crate) const WRITE_EDIT: Pane = row("write-edit", 320., 120., 1200., 0.6);
/// 「我的晶片」的程式框
pub(crate) const MINE_EDIT: Pane = row("mine-edit", 420., 120., 1200., 0.7);
/// 晶片「改數值」：旋鈕在曲線左邊
pub(crate) const SWEEP_SIDE: Pane = col("sweep-side", 300., 200., 560., 0.42);
/// 晶片「改數值」窄視窗：曲線在旋鈕上面
pub(crate) const SWEEP_PLOT: Pane = row("sweep-plot", 240., 140., 900., 0.45);
/// 晶片動手題窄視窗：題目在波形上面；沒拖過最高佔六成
pub(crate) const DRILL_TOP: Pane = row("chip-drill-top", 0., 100., 900., 0.55);
/// 波形上面的板子、狀態圖：不會拖得比圖還高
pub(crate) const CHIP_BOARD: Pane = row("chip-board", 260., 80., 1200., 0.6);
pub(crate) const CHIP_FSM: Pane = row("chip-fsm", 400., 80., 1200., 0.6);
/// 波形左邊的訊號名；沒拖過照波形的寬（nook-draw 的 label_w），`def` 用不到
pub(crate) const WAVE_NAMES: Pane = col("wave-names", 0., 84., 480., 0.5);
/// 模擬主控台的 log
pub(crate) const SIM_LOG: Pane = row("sim-log", 260., 80., 1200., 0.7);
/// 學習路的一站：講解在跑出來的結果左邊；沒拖過平分，`def` 用不到
pub(crate) const JR_WORDS: Pane = col("jr-words", 0., 280., 1000., 0.6);

/// 熱門影片下面的「重點」，線在影片和它中間
pub(crate) const VIDEO_NOTES: Pane = Pane {
    right: false,
    ..row("video-notes", 240., 60., 800., 0.5)
};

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

thread_local! {
    /// 內容多少就多高的那幾塊現在畫多高：開始拖時從這裡算（畫面都在同一條執行緒）
    static DRAWN: RefCell<HashMap<&'static str, f32>> = RefCell::default();
}

/// 放在只有上限（max_h）的那塊裡（那塊要 relative），記它現在多高
pub(crate) fn measure(p: &'static Pane) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, _, _| {
            DRAWN.with_borrow_mut(|m| m.insert(p.key, theme::unpx(b.size.height)));
        },
    )
    .absolute()
    .inset_0()
}

/// 接在 [`measure`] 那塊下面的空也算進去
pub(crate) fn measure_more(p: &'static Pane) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, _, _| {
            DRAWN.with_borrow_mut(|m| {
                *m.entry(p.key).or_default() += theme::unpx(b.size.height);
            });
        },
    )
    .absolute()
    .inset_0()
}

fn cap(p: &Pane, w: f32) -> f32 {
    if w <= 0. {
        return p.max;
    }
    (w * p.share).floor().clamp(p.min, p.max)
}

/// 現在多大：拖過的夾在 min 和 max 之間，沒拖過照 `auto`（不夾，跟能拖之前一樣）
fn fit(p: &Pane, set: Option<f32>, auto: f32, max: f32) -> f32 {
    set.map_or(auto, |w| w.clamp(p.min, max.max(p.min)))
}

/// 正在拖的那條
pub(crate) struct Drag {
    p: &'static Pane,
    /// 按下去的地方：左右拖是 x、上下拖是 y
    at: Pixels,
    w0: f32,
    max: f32,
    now: f32,
}

/// 那條線。`w0` 是這塊現在畫多大、`max` 最大能拖到多大、`on` 正在拖它
pub(crate) fn line(
    p: &'static Pane,
    w0: f32,
    max: f32,
    on: bool,
    root: WeakEntity<Root>,
    t: &Tokens,
) -> Div {
    let accent = t.accent;
    let faint = move |a: u32| rgba(accent << 8 | a);
    let mark = (div().flex_none().rounded_full())
        .bg(rgb(if on { t.accent } else { t.muted }))
        .when(!on, |d| {
            d.opacity(0.45)
                .group_hover(p.key, move |d| d.bg(rgb(accent)).opacity(1.))
        });
    let grab = (div().id(SharedString::from(format!("split-{}", p.key))))
        .group(p.key)
        .absolute()
        .flex()
        .items_center()
        .justify_center()
        .map(|d| match p.down {
            false => (d.top_0().bottom_0().left(px(-3.)).w(px(6.)))
                .cursor(CursorStyle::ResizeLeftRight)
                // 跟著內容長的頁，中間可能在畫面外：最低放在 450
                .child(
                    (div().absolute().top_0().h_full().max_h(px(900.)))
                        .flex()
                        .items_center()
                        .child(mark.w(px(2.)).h(px(28.))),
                ),
            // 線在那塊的下面：整條放在它外面，不蓋住最後一行
            true => (d.left_0().right_0().h(px(6.)))
                .top(px(if p.right { 1. } else { -3. }))
                .cursor(CursorStyle::ResizeUpDown)
                .child(mark.w(px(28.)).h(px(2.))),
        })
        .when(on, |d| d.bg(faint(0x80)))
        .hover(move |d| d.bg(faint(0x59)))
        // 拖的時候不跳提示，免得擋住
        .when(!on, |d| {
            d.tooltip(|w, cx| Tooltip::new("拖著調整，點兩下回自動").build(w, cx))
        })
        .on_mouse_down(
            MouseButton::Left,
            move |ev: &MouseDownEvent, window, cx: &mut gpui_kit::App| {
                cx.stop_propagation();
                _ = root.update(cx, |r, cx| r.split_start(p, w0, max, ev, window, cx));
            },
        );
    (div().relative().flex_none())
        .map(|d| match p.down {
            false => d.w(px(0.)).h_full(),
            true => d.h(px(0.)).w_full(),
        })
        .child(grab)
}

impl Root {
    /// 拖成多大：正在拖就是拖到的，不然是記下的；沒拖過是 None
    pub(crate) fn pane_set(&self, p: &Pane) -> Option<f32> {
        match self.split.as_ref().filter(|d| d.p.key == p.key) {
            Some(d) => Some(d.now),
            None => theme::look().widths.get(p.key).map(|&w| w as f32),
        }
    }

    /// 這欄現在多寬：拖過的（超出範圍夾回去），沒拖過用預設；再照視窗（或中間那塊）的寬夾一次
    pub(crate) fn pane_w(&self, p: &Pane) -> f32 {
        let set = self.pane_set(p).unwrap_or(p.def);
        fit(p, Some(set), p.def, self.pane_max(p))
    }

    /// 同 [`Root::pane_w`]，沒拖過就是 `auto`（照內容、照視窗分的那個大小）
    pub(crate) fn pane_auto(&self, p: &Pane, auto: f32) -> f32 {
        self.pane_to(p, auto, self.pane_max(p))
    }

    /// 同 [`Root::pane_auto`]，最大到 `max`（那一塊自己知道旁邊還剩多少的時候）
    pub(crate) fn pane_to(&self, p: &Pane, auto: f32, max: f32) -> f32 {
        fit(p, self.pane_set(p), auto, max)
    }

    /// 上課的黑板現在多寬；`auto` 是沒拖過時照內容分的寬
    pub(crate) fn seat_board_w(&self, auto: f32) -> f32 {
        let p = &SEAT_BOARD;
        if let Some(d) = self.split.as_ref().filter(|d| d.p.key == p.key) {
            return d.now;
        }
        let w = (theme::look().widths.get(p.key)).map_or(auto, |&k| k as f32 / 1000. * self.main_w);
        w.clamp(p.min, self.pane_max(p))
    }

    /// 這欄在現在的視窗最寬（高）多少（不小於 min；還沒畫過、不知道視窗多大時照 max）
    pub(crate) fn pane_max(&self, p: &Pane) -> f32 {
        let all = match (p.down, p.inner) {
            (true, _) => self.view_h,
            (_, true) => self.main_w,
            _ => self.view_w,
        };
        cap(p, all)
    }

    /// 正在拖這條
    pub(crate) fn splitting(&self, p: &Pane) -> bool {
        self.split.as_ref().is_some_and(|d| d.p.key == p.key)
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
    ) -> Div {
        self.splitter_to(p, w0, self.pane_max(p), t, cx)
    }

    /// 同 [`Root::splitter_at`]，最大拖到 `max`（跟 [`Root::pane_to`] 給一樣的）
    pub(crate) fn splitter_to(
        &self,
        p: &'static Pane,
        w0: f32,
        max: f32,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Div {
        line(p, w0, max, self.splitting(p), cx.weak_entity(), t)
    }

    /// 按在線上：開始拖；雙擊回預設
    fn split_start(
        &mut self,
        p: &'static Pane,
        w0: f32,
        max: f32,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ev.click_count >= 2 {
            self.split = None;
            return self.set_look(|l| _ = l.widths.remove(p.key), window, cx);
        }
        let w0 = DRAWN.with_borrow(|m| m.get(p.key).copied()).unwrap_or(w0);
        self.split = Some(Drag {
            p,
            at: if p.down { ev.position.y } else { ev.position.x },
            w0,
            max: max.max(p.min),
            now: w0,
        });
        cx.notify();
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
        let dx = theme::unpx(if d.p.down { at.y } else { at.x } - d.at);
        let w = d.w0 + if d.p.right { dx } else { -dx };
        d.now = w.clamp(d.p.min, d.max).round();
        cx.notify();
    }

    /// 放開：記進外觀設定
    fn split_end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.split.take() else { return };
        if d.now != d.w0 {
            let w = if d.p.key == SEAT_BOARD.key {
                d.now / self.main_w.max(1.) * 1000.
            } else {
                d.now
            };
            self.set_look(
                |l| _ = l.widths.insert(d.p.key.into(), w.round() as u32),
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

    #[test]
    fn 沒拖過跟原本一樣_拖過才夾() {
        // 1000 寬：分類欄最多 350、目錄最多 250，正文至少留一半以上
        let (wiki, toc) = (cap(&WIKI, 1000.), cap(&WIKI_TOC, 1000.));
        assert_eq!((wiki, toc), (350., 250.));
        assert_eq!(fit(&WIKI, None, 208., wiki), 208.);
        // 自動算的比上限大也照自動的，不然還沒拖就變了樣子
        assert_eq!(fit(&WIKI, None, 400., wiki), 400.);
        assert_eq!(fit(&WIKI, Some(480.), 208., wiki), 350.);
        assert_eq!(fit(&WIKI, Some(10.), 208., wiki), 132.);
        // 上限比最小還小（很窄、圖很矮）：照最小，不會出錯
        assert_eq!(fit(&CHIP_BOARD, Some(300.), 60., 60.), 80.);
    }

    #[test]
    fn 並排的最窄視窗_預設放得下_拖到底另一邊還在() {
        // (欄, 這一頁最窄多寬還並排, 左邊可能還有的清單佔幾成)
        for (p, narrowest) in [
            (&LLM_SIDE, 680.),
            (&CODE_TASK, 880.),
            (&WRITE_TASK, 720.),
            (&SWEEP_SIDE, 720.),
        ] {
            let max = cap(p, narrowest);
            assert!(p.def <= max, "{}：預設 {} 超過 {max}", p.key, p.def);
            assert!(narrowest - max >= 300., "{}：另一邊只剩一點", p.key);
        }
        // 晶片頁 1000 寬才有清單：清單和題目都拖到底，程式框還有 180
        let rest = 1000. - cap(&CHIP_LIST, 1000.) - cap(&WRITE_TASK, 1000.) - 48.;
        assert!(rest >= 180., "只剩 {rest}");
    }

    #[test]
    fn 上下排照視窗的高夾() {
        // 700 高：程式框、曲線、板子拖到底，下面都還看得到
        for p in [
            &CODE_EDIT,
            &WRITE_EDIT,
            &MINE_EDIT,
            &SWEEP_PLOT,
            &DRILL_TOP,
            &CHIP_BOARD,
            &CHIP_FSM,
            &SIM_LOG,
            &VIDEO_NOTES,
        ] {
            assert!(p.down);
            assert!(cap(p, 700.) <= 525., "{}", p.key);
            assert!(cap(p, 360.) <= 270., "{}", p.key);
        }
    }

    #[test]
    fn 名字沒有重複() {
        let all = [
            &SIDEBAR,
            &NATASHA,
            &CHIP_LIST,
            &CHIP_LEFT,
            &CHIP_DRILL,
            &SEAT_BOARD,
            &WIKI,
            &WIKI_TOC,
            &WIKI_TOC_LOW,
            &LLM_SIDE,
            &CODE_TASK,
            &CODE_EDIT,
            &WRITE_TASK,
            &WRITE_EDIT,
            &SWEEP_SIDE,
            &SWEEP_PLOT,
            &DRILL_TOP,
            &CHIP_BOARD,
            &CHIP_FSM,
            &WAVE_NAMES,
            &SIM_LOG,
            &JR_WORDS,
            &VIDEO_NOTES,
        ];
        let keys: std::collections::HashSet<_> = all.iter().map(|p| p.key).collect();
        assert_eq!(keys.len(), all.len());
    }
}
