//! LLM 頁：模型設計台。左邊撥旋鈕，右邊的參數、記憶體、運算、速度馬上跟著變。
//! 算式和寫在畫面上的字都在 `nook_core::llm`（手機同一份），這裡只接畫面。

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::IndexPath;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::collapsible::Collapsible;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{
    canvas, div, prelude::*, relative, rgb, AnyElement, ClipboardItem, Context, Div, Entity,
    FontFeatures, FontWeight, SharedString, Subscription, Window,
};
use nook_core::llm::{Compare, Desk, Fact, Flops, Kind, Knob, Part, View, ROOF};

use crate::chip::journey::Jr;

/// LLM 全圖和課頁（#1195）
mod code;
mod map;
mod math;
mod train;
use crate::split::LLM_SIDE;
use crate::theme::{px, tx, unpx, zoom, Tokens};
use crate::{ui, Root};

/// 屋頂線圖多高
const ROOF_H: f32 = 240.;

/// 兩欄至少要這麼寬，再窄就上下排
const SPLIT_W: f32 = 680.;
/// 結果這麼寬，「用的時候」「訓練的時候」才並排
const PAIR_W: f32 = 640.;
/// 兩欄中間
const GAP: f32 = 32.;

type Menu = SelectState<Vec<SharedString>>;

#[derive(Default)]
pub(crate) struct Llm {
    pub(crate) desk: Desk,
    /// 每個旋鈕的拉桿或選單，第一次打開才建；別的種類是 None
    dials: Vec<Dial>,
    /// 展開看式子的那幾列
    open: HashSet<&'static str>,
    /// 預設收起的那幾組旋鈕，打開了哪幾組
    unfold: HashSet<&'static str>,
    /// 剛複製了設定：按鈕寫「已複製」，下一次撥旋鈕就換回來
    copied: bool,
    /// LLM 學習路（#1195）：六站、題目、進度跟晶片那條同一套，進度在後端
    pub(crate) jr: crate::chip::journey::Panel,
    /// 送去訓練（#1195）
    pub(crate) train: train::Train,
    /// LLM 全圖和課頁（#1195）：打開先是全圖；後端還沒有就照舊是設計台
    pub(crate) map: map::Panel,
    /// 程式練習（#1210）：全圖下面一塊，點一題進題目頁
    pub(crate) code: code::Panel,
}

impl Llm {
    /// 開 App 時：設計台接回上次撥到哪（登出時跟晶片的下載一起刪）
    pub(crate) fn stored() -> Llm {
        Llm {
            desk: nook_core::eda::dir().map_or_else(Desk::default, |d| Desk::stored(&d)),
            ..Default::default()
        }
    }
}

enum Dial {
    Slide {
        at: Entity<SliderState>,
        /// 手按著在拖：這時不要把拉桿拉回去
        held: bool,
        /// 這次按著已經設過的那格（見 [`fresh`]）
        last: Option<usize>,
        _sub: Subscription,
    },
    Menu {
        at: Entity<Menu>,
        /// 選單裡現在寫的
        items: Vec<SharedString>,
        _sub: Subscription,
    },
    /// 按鈕、開關不用自己記
    Plain,
}

/// 等寬數字：數字跳動時不會左右晃
fn digits(d: Div) -> Div {
    d.font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
}

impl Root {
    fn llm_do(&mut self, f: impl FnOnce(&mut Desk), cx: &mut Context<Self>) {
        f(&mut self.llm.desk);
        self.llm.copied = false;
        self.llm_store();
        cx.notify();
    }

    /// 設計台撥到哪記在這台，關掉再開接回（[`Desk::store`]）
    pub(crate) fn llm_store(&self) {
        if let Some(d) = nook_core::eda::dir() {
            self.llm.desk.store(&d);
        }
    }

    /// 學習路開了一站：設計台擺成這站的起點（站帶的 nook-llm 設定）；讀不懂的不動
    pub(crate) fn llm_open(&mut self, v: &serde_json::Value) {
        // 開著的課撥到哪先記下來，回那課還是撥過的（#107）
        self.map_hold();
        if self.llm.desk.enter(v).is_ok() {
            self.llm.copied = false;
            self.llm_store();
        }
    }

    /// 學習路這站要看設計台的哪一塊：參數、算力、推論那組（KV 快取在裡面），或瓶頸那組
    pub(crate) fn llm_look(
        &self,
        look: &str,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let v = self.llm.desk.view();
        let pair = self.main_w - self.pane_w(&LLM_SIDE) - GAP >= PAIR_W;
        let part = match look {
            "params" => self.llm_total(&v, pair, t, cx),
            "flops" => self.llm_flops(&v.flops, pair, t, cx),
            "kv" | "roof" => {
                let name = if look == "kv" { "推論" } else { ROOF };
                let g = v.groups.iter().find(|g| g.name == name)?;
                let n = g.facts.len();
                let chart = (look == "roof").then(|| self.llm_roof(t));
                div().flex().flex_col().children(chart).children(
                    (g.facts.iter().enumerate()).map(|(i, f)| self.llm_fact(f, i + 1 == n, t, cx)),
                )
            }
            _ => return None,
        };
        Some(
            (div().flex().flex_col().gap(px(8.)))
                .child(ui::heading("看設計台這裡"))
                .child(
                    (div().text_size(tx(13.)).text_color(rgb(t.muted)))
                        .child("旋鈕照這裡的起點擺好了，撥一撥，數字跟著變；撥過的再進來還在"),
                )
                .child(part.when(v.bad.is_some(), |d| d.opacity(0.4)))
                .into_any_element(),
        )
    }

    /// 屋頂線圖：讀提示、寫一個字兩點，撥旋鈕跟著移動
    fn llm_roof(&self, t: &Tokens) -> Div {
        let (machine, roof) = self.llm.desk.roof();
        let colors = math::colors(t);
        let paint = canvas(
            |_, _, _| {},
            move |b, _, window, cx| {
                let m = qt_chart_gpui::GpuiMeasurer::new(window, cx, zoom);
                let font = window.text_style().font();
                let (w, h) = (unpx(b.size.width), unpx(b.size.height));
                let all =
                    nook_draw::math::roof_chart(&roof, machine, w.into(), h.into(), &colors, &m);
                for p in all {
                    qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, b.origin, window, cx);
                }
            },
        );
        (div().w_full().max_w(px(640.)).h(px(ROOF_H)).mb(px(8.))).child(paint.size_full())
    }

    /// 畫之前要 window 才能做的：建拉桿和選單，跟旋鈕對齊（main.rs 的 render 叫）
    pub(crate) fn llm_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.map_tick(cx);
        self.code_prepare(window, cx);
        self.jr_prepare(Jr::Llm, window, cx);
        self.train_prepare(cx);
        self.toy_prepare(window, cx);
        let knobs = self.llm.desk.view().knobs;
        if self.llm.dials.is_empty() {
            self.llm.dials = (knobs.iter().enumerate())
                .map(|(k, knob)| match knob.kind {
                    Kind::Slide => self.llm_slide(k, cx),
                    Kind::Menu => self.llm_menu(k, window, cx),
                    _ => Dial::Plain,
                })
                .collect();
        }
        for (dial, knob) in self.llm.dials.iter_mut().zip(knobs) {
            match dial {
                Dial::Slide { at, held, .. } => {
                    let (max, v) = ((knob.options.len() - 1).max(1) as f32, knob.at as f32);
                    at.update(cx, |s, cx| {
                        // KV 頭數能選幾個跟著頭數變
                        if s.max_value() != max {
                            s.set_max(max, window, cx);
                        }
                        if !*held && s.value().start() != v {
                            s.set_value(v, window, cx);
                        }
                    });
                }
                Dial::Menu { at, items, .. } => {
                    let now: Vec<SharedString> = knob.options.into_iter().map(Into::into).collect();
                    let to = Some(IndexPath::default().row(knob.at));
                    if *items != now {
                        at.update(cx, |s, cx| s.set_items(now.clone(), window, cx));
                        *items = now;
                        at.update(cx, |s, cx| s.set_selected_index(to, window, cx));
                    } else if at.read(cx).selected_index(cx) != to {
                        at.update(cx, |s, cx| s.set_selected_index(to, window, cx));
                    }
                }
                Dial::Plain => {}
            }
        }
    }

    fn llm_slide(&self, k: usize, cx: &mut Context<Self>) -> Dial {
        let at = cx.new(|_| SliderState::new().min(0.).max(1.).step(1.));
        let _sub = cx.subscribe(&at, move |r, _, ev: &SliderEvent, cx| {
            let (v, now) = match ev {
                SliderEvent::Change(v) => (v.start(), true),
                SliderEvent::Release(v) => (v.start(), false),
            };
            let i = v.round() as usize;
            let mut go = true;
            if let Some(Dial::Slide { held, last, .. }) = r.llm.dials.get_mut(k) {
                *held = now;
                go = fresh(last, i, !now);
            }
            if go {
                r.llm_do(|d| _ = d.set(k, i), cx);
            } else {
                cx.notify();
            }
        });
        Dial::Slide {
            at,
            held: false,
            last: None,
            _sub,
        }
    }

    fn llm_menu(&self, k: usize, window: &mut Window, cx: &mut Context<Self>) -> Dial {
        let at = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let _sub = cx.subscribe(&at, move |r, _, ev: &SelectEvent<Vec<SharedString>>, cx| {
            let SelectEvent::Confirm(Some(label)) = ev else {
                return;
            };
            let Some(Dial::Menu { items, .. }) = r.llm.dials.get(k) else {
                return;
            };
            if let Some(i) = items.iter().position(|x| x == label) {
                r.llm_do(|d| _ = d.set(k, i), cx);
            }
        });
        Dial::Menu {
            at,
            items: Vec::new(),
            _sub,
        }
    }

    pub(crate) fn llm_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        // 打開先是全圖（課頁）；後端還沒有全圖、切到設計台才是下面這頁
        if let Some(page) = self.map_page(t, cx) {
            return div().flex_1().min_h_0().child(page).into_any_element();
        }
        let v = self.llm.desk.view();
        let wide = self.main_w >= SPLIT_W;
        let side_w = self.pane_w(&LLM_SIDE);
        let result_w = if wide {
            self.main_w - side_w - GAP
        } else {
            self.main_w
        };
        let top = (div().flex().flex_none().flex_col().gap(px(8.)))
            .children(self.map_bar(t, cx))
            .child(self.llm_starts(&v, t, cx));
        let knobs = self.llm_knobs(&v, wide, t, cx);
        // 學習路開著一站：右邊（窄的時候上面）是那站；沒開，結果上面放今天接著哪站
        let station = (self.llm.jr.open)
            .then(|| self.jr_view(Jr::Llm, t, cx))
            .flatten();
        let studying = station.is_some();
        let result = match station {
            Some(s) => div().size_full().child(s),
            None => (div().flex().flex_col().gap(px(24.)))
                .children(self.jr_today(Jr::Llm, t, cx))
                .child(self.llm_result(&v, result_w, t, cx)),
        };
        let page = |id: &'static str| {
            (div().id(id))
                .h_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .pb(px(24.))
        };
        if wide {
            return (div().flex_1().min_h_0().flex().flex_col().gap(px(20.)))
                .child(top)
                .child(
                    (div().flex_1().min_h_0().flex())
                        .child(crate::ui::apart(
                            "pick-llm-side",
                            page("llm-side").w(px(side_w)).flex_none().child(knobs),
                        ))
                        .child(
                            (div().flex_none().h_full().px(px(GAP / 2.)))
                                .child(self.splitter(&LLM_SIDE, t, cx)),
                        )
                        .child(if studying {
                            // 那站自己會捲：外面不再包一層捲的
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .child(result)
                                .into_any_element()
                        } else {
                            // 兩邊留一點：滑過一列的底色、卡片的邊不會被切掉
                            page("llm-main")
                                .flex_1()
                                .min_w_0()
                                .pt(px(1.))
                                .px(px(8.))
                                .mx(px(-8.))
                                .child(result)
                                .into_any_element()
                        }),
                )
                .into_any_element();
        }
        // 窄的時候整頁給那站（旋鈕要撥，回到清單或拉寬視窗）
        if studying {
            return (div().flex_1().min_h_0().flex().flex_col().gap(px(20.)))
                .child(top)
                .child(div().flex_1().min_h_0().child(result))
                .into_any_element();
        }
        (div().flex_1().min_h_0())
            .child(
                page("llm-page")
                    .gap(px(24.))
                    .child(top)
                    .child(result)
                    .child(knobs),
            )
            .into_any_element()
    }

    /// 從哪個模型開始：一排；下面一句它是什麼、改了什麼，右邊回到起點、釘住比較、複製設定、問 Natasha
    fn llm_starts(&self, v: &View, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let tip = v.line.clone();
        let (pinned, copied) = (self.llm.desk.pinned(), self.llm.copied);
        (div().flex().flex_none().flex_col().gap(px(8.)))
            .child(
                ui::wrap().children(v.starts.iter().enumerate().map(|(i, s)| {
                    ui::chip(("llm-start", i), s.name, i == v.start, t)
                        .on_click(cx.listener(move |r, _, _, cx| r.llm_do(|d| d.begin(i), cx)))
                })),
            )
            .child(
                (div().flex().items_center().gap(px(8.)))
                    .child(
                        // 改得多也只佔一行，旋鈕才不會被推下去；滑過去看完整的
                        (digits(div()).id("llm-line"))
                            .flex_1()
                            .min_w_0()
                            // 標點後面的「…」畫出來比量的寬：右邊留一點，才不會整個被裁掉
                            .pr(px(16.))
                            .truncate()
                            .text_size(tx(13.))
                            .text_color(rgb(t.muted))
                            .child(v.line.clone())
                            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
                    )
                    .children((!v.changes.is_empty()).then(|| {
                        Button::new("llm-reset")
                            .ghost()
                            .small()
                            .icon(Lucide::RotateCcw)
                            .label("回到起點")
                            .on_click(cx.listener(|r, _, _, cx| r.llm_do(Desk::reset, cx)))
                    }))
                    .child(
                        // 釘住這份，之後撥的跟它並排比；只在記憶體裡，不存檔
                        Button::new("llm-pin")
                            .ghost()
                            .small()
                            .icon(if pinned { Lucide::PinOff } else { Lucide::Pin })
                            .label(if pinned {
                                "取消比較"
                            } else {
                                "釘住比較"
                            })
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.llm_do(|d| if pinned { d.unpin() } else { d.pin() }, cx)
                            })),
                    )
                    .child(
                        // 欄位就是訓練程式收的那幾個旋鈕
                        Button::new("llm-copy")
                            .ghost()
                            .small()
                            .icon(if copied { Lucide::Check } else { Lucide::Copy })
                            .label(if copied { "已複製" } else { "複製 JSON" })
                            .on_click(cx.listener(|r, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    r.llm.desk.export(),
                                ));
                                r.llm.copied = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("llm-ask")
                            .ghost()
                            .small()
                            .icon(Lucide::MessageCircle)
                            .label("請 Natasha 講")
                            .on_click(cx.listener(|r, _, _, cx| {
                                r.natasha_ask_chip(r.llm.desk.ask().into(), cx)
                            })),
                    ),
            )
    }

    /// 旋鈕分組；進階和訓練那兩組預設收起，點標題打開。上下排的時候兩欄
    fn llm_knobs(&self, v: &View, wide: bool, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let mut groups: Vec<(&'static str, Vec<AnyElement>)> = Vec::new();
        for (k, knob) in v.knobs.iter().enumerate() {
            if groups.last().is_none_or(|g| g.0 != knob.group) {
                groups.push((knob.group, Vec::new()));
            }
            let shut = v.folded.contains(&knob.group) && !self.llm.unfold.contains(knob.group);
            if let Some(g) = groups.last_mut().filter(|_| !shut) {
                g.1.push(self.llm_knob(k, knob, t, cx).into_any_element());
            }
        }
        (div().flex().flex_col().gap(px(24.))).children(groups.into_iter().map(|(name, knobs)| {
            let folds = v.folded.contains(&name);
            let head = if folds {
                let open = self.llm.unfold.contains(name);
                // 改過的旋鈕在收起的組裡也看得出來
                let moved = (v.knobs.iter())
                    .filter(|k| k.group == name && k.was.is_some())
                    .count();
                (div().id(name))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .mx(px(-8.))
                    .py(px(4.))
                    .my(px(-4.))
                    .rounded(px(ui::R_IN))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(t.hover)))
                    .child(
                        Icon::new(if open {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        })
                        .size(px(14.))
                        .flex_none()
                        .text_color(rgb(t.muted)),
                    )
                    .child(ui::heading(name))
                    .children((moved > 0).then(|| {
                        (div().text_size(tx(12.)))
                            .text_color(rgb(t.muted))
                            .child(format!("改了 {moved} 個"))
                    }))
                    .on_click(cx.listener(move |r, _, _, cx| {
                        if !r.llm.unfold.remove(name) {
                            r.llm.unfold.insert(name);
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                ui::heading(name).into_any_element()
            };
            (div().flex().flex_col().gap(px(12.)))
                .child(head)
                .children((!knobs.is_empty()).then(|| {
                    if wide {
                        div().flex().flex_col().gap(px(16.)).children(knobs)
                    } else {
                        (div().grid().grid_cols(2).gap_x(px(24.)).gap_y(px(16.))).children(knobs)
                    }
                }))
        }))
    }

    fn llm_knob(&self, k: usize, knob: &Knob, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let why = knob.why;
        let now = knob.options[knob.at].clone();
        let slides = knob.kind == Kind::Slide;
        // 改過的：前面寫起點是多少
        let was = knob.was.as_ref().map(|w| {
            let s = if slides {
                format!("{w} →")
            } else {
                format!("起點 {w}")
            };
            (div().flex_none().text_size(tx(12.)))
                .text_color(rgb(t.muted))
                .child(s)
        });
        let head = digits(div())
            .flex()
            .items_center()
            .gap(px(6.))
            .min_h(px(20.))
            .text_size(tx(13.))
            .child(
                // 技術名詞，旁邊淡一點的白話；滑過去看為什麼
                (div().id(("llm-why", k)))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(6.))
                    .child(div().flex_none().child(knob.name))
                    .child(
                        (div().flex_1().min_w_0().truncate())
                            .text_size(tx(12.))
                            .text_color(rgb(t.muted))
                            .child(knob.plain),
                    )
                    .tooltip(move |w, cx| Tooltip::new(why).build(w, cx)),
            )
            .children(was)
            .children(slides.then(|| {
                (div().flex_none())
                    .font_weight(FontWeight::MEDIUM)
                    .child(now.clone())
            }));
        let body = match (&knob.kind, self.llm.dials.get(k)) {
            (Kind::Switch, _) => None,
            (Kind::Pick, _) => Some(
                (div().flex())
                    .child(
                        ui::well(t).children(knob.options.iter().enumerate().map(|(i, o)| {
                            ui::tab(
                                SharedString::from(format!("llm-{k}-{i}")),
                                o.clone(),
                                i == knob.at,
                                t,
                            )
                            .on_click(cx.listener(
                                move |r, _, _, cx| {
                                    r.llm_do(|d| _ = d.set(k, i), cx);
                                },
                            ))
                        })),
                    )
                    .into_any_element(),
            ),
            (_, Some(Dial::Slide { at, .. })) => Some(
                (div().px(px(8.)).py(px(2.)))
                    .child(
                        Slider::new(at)
                            .disabled(knob.options.len() < 2)
                            .accessibility_label(knob.name),
                    )
                    .into_any_element(),
            ),
            (_, Some(Dial::Menu { at, .. })) => Some(
                Select::new(at)
                    .small()
                    .accessibility_label(knob.name)
                    .into_any_element(),
            ),
            _ => None,
        };
        let head = head.children((knob.kind == Kind::Switch).then(|| {
            Switch::new(("llm-switch", k))
                .checked(knob.at == 1)
                .small()
                .accessibility_label(knob.name)
                .on_click(cx.listener(move |r, on: &bool, _, cx| {
                    let on = usize::from(*on);
                    r.llm_do(|d| _ = d.set(k, on), cx);
                }))
        }));
        (div().flex().flex_col().gap(px(6.)))
            .child(head)
            .children(body)
            .children((!knob.hint.is_empty()).then(|| {
                (div().text_size(tx(12.)))
                    // 拉桿自己上下有留白，拉近一點才像同一組
                    .when(slides, |d| d.mt(px(-6.)))
                    .text_color(rgb(t.muted))
                    .child(knob.hint.clone())
            }))
    }

    /// 右邊：總參數和組成是主角；有釘住一份就接著並排比，再來 FLOPs 拆開和四組數字。
    /// 設定不行時蓋淡、留上一份
    fn llm_result(&self, v: &View, w: f32, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let pair = w >= PAIR_W;
        let groups: Vec<Div> = (v.groups.iter())
            .map(|g| {
                let n = g.facts.len();
                (div().min_w_0().flex().flex_col().gap(px(8.)))
                    .child(ui::heading(g.name))
                    .child(
                        div().flex().flex_col().children(
                            (g.facts.iter().enumerate())
                                .map(|(i, f)| self.llm_fact(f, i + 1 == n, t, cx)),
                        ),
                    )
            })
            .collect();
        (div().flex().flex_col().gap(px(24.)))
            .child(self.train_card(t, cx))
            .children(v.bad.as_ref().map(|b| {
                ui::alert(b.why.clone(), t).child(
                    Button::new("llm-fix")
                        .small()
                        .primary()
                        .label(b.fix.clone())
                        .on_click(cx.listener(|r, _, _, cx| r.llm_do(Desk::fix, cx))),
                )
            }))
            .child(
                (div().flex().flex_col().gap(px(24.)))
                    .when(v.bad.is_some(), |d| d.opacity(0.4))
                    .child(self.llm_total(v, pair, t, cx))
                    .children(v.compare.as_ref().map(|c| self.llm_compare(c, pair, t)))
                    .child(self.llm_flops(&v.flops, pair, t, cx))
                    .child(if pair {
                        (div().grid().grid_cols(2).gap_x(px(GAP)).gap_y(px(24.))).children(groups)
                    } else {
                        div().flex().flex_col().gap(px(24.)).children(groups)
                    }),
            )
    }

    /// 釘住的 A 跟現在的 B 一列一列比；下面寫旋鈕哪裡不一樣
    fn llm_compare(&self, c: &Compare, pair: bool, t: &Tokens) -> Div {
        let (wa, wb, wv) = if pair {
            (120., 120., 72.)
        } else {
            (84., 84., 56.)
        };
        let cell =
            |s: SharedString, w: f32| div().w(px(w)).flex_none().text_right().truncate().child(s);
        let head = (div().flex().gap(px(12.)).pb(px(6.)))
            .border_b_1()
            .border_color(rgb(t.line))
            .text_size(tx(12.))
            .text_color(rgb(t.muted))
            .child(div().flex_1().min_w_0())
            .child(cell("A".into(), wa))
            .child(cell("B".into(), wb))
            .child(cell("B ÷ A".into(), wv));
        let rows = c.rows.iter().map(|r| {
            (digits(div()).flex().items_center().gap(px(12.)).py(px(4.)))
                .text_size(tx(13.))
                .child(div().flex_1().min_w_0().truncate().child(r.name))
                .child(cell(r.a.clone().into(), wa).text_color(rgb(t.muted)))
                .child(cell(r.b.clone().into(), wb).font_weight(FontWeight::MEDIUM))
                .child(
                    cell(r.versus.clone().into(), wv)
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted)),
                )
        });
        let diffs = if c.diffs.is_empty() {
            "旋鈕跟 A 一模一樣".to_string()
        } else {
            format!("改了：{}", c.diffs.join("、"))
        };
        ui::card(t)
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(ui::heading("並排比"))
            .child(
                (div().pb(px(4.)).text_size(tx(12.)))
                    .text_color(rgb(t.muted))
                    .child(format!("{}　{}（只在這次打開時記著，不存檔）", c.a, c.b)),
            )
            .child(head)
            .children(rows)
            .child(
                (div().pt(px(8.)).text_size(tx(12.)))
                    .text_color(rgb(t.muted))
                    .child(diffs),
            )
    }

    /// FLOPs 拆成七塊：佔幾成、每 token、整段；點一列看式子
    fn llm_flops(&self, f: &Flops, pair: bool, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let col = |s: SharedString, w: f32| div().w(px(w)).flex_none().text_right().child(s);
        let head = (div().flex().gap(px(8.)).pb(px(4.)))
            .text_size(tx(12.))
            .text_color(rgb(t.muted))
            .child(div().flex_1().min_w_0())
            .child(col("佔".into(), 72.))
            .child(col("每 token".into(), 88.))
            .children(pair.then(|| col("整段".into(), 88.)))
            // 箭頭那格
            .child(div().w(px(14.)).flex_none());
        let n = f.rows.len();
        let rows = f.rows.iter().enumerate().map(|(i, r)| {
            let name = (div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_baseline()
                .gap(px(6.)))
            .child(div().flex_none().child(r.name.clone()))
            .child(
                (div().flex_1().min_w_0().truncate())
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(r.plain),
            );
            let mut cells = vec![
                name.into_any_element(),
                col(r.percent.clone().into(), 72.)
                    .text_color(rgb(t.muted))
                    .into_any_element(),
                col(r.token.clone().into(), 88.)
                    .font_weight(FontWeight::MEDIUM)
                    .into_any_element(),
            ];
            if pair {
                cells.push(col(r.whole.clone().into(), 88.).into_any_element());
            }
            self.llm_line(r.key, cells, &[], &r.formula, &r.sub, t, cx)
                .when(i + 1 < n, |d| d.border_b_1().border_color(rgb(t.line)))
        });
        let sum = (digits(div()).flex().gap(px(8.)).pt(px(6.)))
            .border_t_1()
            .border_color(rgb(t.line))
            .text_size(tx(13.))
            .font_weight(FontWeight::MEDIUM)
            .child(div().flex_1().min_w_0().child("合計"))
            .child(col(f.token.clone().into(), 88.))
            .children(pair.then(|| col(f.whole.clone().into(), 88.)))
            .child(div().w(px(14.)).flex_none());
        ui::card(t)
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(ui::heading("FLOPs 拆開"))
            .child(head)
            .children(rows)
            .child(sum)
            .child(
                (div().pt(px(8.)).text_size(tx(12.)))
                    .text_color(rgb(t.muted))
                    .child(if pair {
                        f.note.clone()
                    } else {
                        format!("{}。整段合計 {}", f.note, f.whole)
                    }),
            )
    }

    fn llm_total(&self, v: &View, pair: bool, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let colors = part_colors(t);
        let mut parts: Vec<AnyElement> = (v.parts.iter().zip(colors))
            .map(|(p, c)| self.llm_part(p, c, t, cx))
            .collect();
        let bar = (div().flex().gap(px(2.)).h(px(28.)))
            .rounded(px(ui::R_IN))
            .overflow_hidden()
            .children(
                (v.parts.iter().zip(colors).enumerate())
                    .filter(|(_, (p, _))| p.share > 0.)
                    .map(|(i, (p, c))| {
                        let tip = format!("{} {} {}", p.name, p.plain, p.percent);
                        (div().id(("llm-bar", i)))
                            .h_full()
                            .w(relative(p.share as f32))
                            .min_w(px(2.))
                            .flex_shrink(1.)
                            .bg(rgb(c))
                            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    }),
            );
        ui::card(t)
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                digits(div())
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        (div().text_size(tx(36.)))
                            .line_height(relative(1.15))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(v.total.value.clone()),
                    )
                    .child(
                        (div().text_size(tx(13.)))
                            .text_color(rgb(t.muted))
                            .child(v.total.note.clone()),
                    ),
            )
            .child(bar)
            .child(if pair {
                let right = parts.split_off(3);
                (div().flex().items_start().gap(px(GAP)))
                    .child(div().flex_1().min_w_0().children(parts))
                    .child(div().flex_1().min_w_0().children(right))
            } else {
                div().children(parts)
            })
            .child(self.llm_trade(v, t))
    }

    /// 換到什麼、賠掉什麼；沒改過留一句提示，那塊不會忽然冒出來
    fn llm_trade(&self, v: &View, t: &Tokens) -> Div {
        let base = digits(div())
            .flex()
            .flex_col()
            .gap(px(2.))
            .pt(px(12.))
            .border_t_1()
            .border_color(rgb(t.line))
            .text_size(tx(13.));
        let small = |s: &'static str| (div().text_size(tx(12.))).text_color(rgb(t.muted)).child(s);
        if v.changes.is_empty() {
            return base.child(small("動一個旋鈕，這裡會說換到什麼、賠掉什麼。"));
        }
        let line = |name: &'static str, all: &[String], c: u32| {
            let s = if all.is_empty() {
                "沒有算得出來的".to_string()
            } else {
                all.join("、")
            };
            (div().flex().gap(px(8.)))
                .child(div().flex_none().text_color(rgb(c)).child(name))
                .child(div().flex_1().min_w_0().child(s))
        };
        base.child(line("換到", &v.gain, t.ok))
            .child(line("賠掉", &v.cost, t.warn))
            .child(small(nook_core::llm::HONEST))
    }

    fn llm_part(&self, p: &Part, c: u32, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let row = (div().size(px(10.)).flex_none().rounded(px(3.)))
            .bg(rgb(c))
            .when(p.share == 0., |d| d.opacity(0.35));
        let cells = vec![
            row.into_any_element(),
            (div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_baseline()
                .gap(px(6.)))
            .child(div().flex_none().child(p.name))
            .child(
                (div().flex_1().min_w_0().truncate())
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(p.plain),
            )
            .into_any_element(),
            (div().flex_none().text_color(rgb(t.muted)))
                .child(p.percent.clone())
                .into_any_element(),
            (div().w(px(120.)).flex_none().text_right())
                .child(p.value.clone())
                .into_any_element(),
        ];
        self.llm_line(p.name, cells, &[], &p.formula, &p.sub, t, cx)
            .into_any_element()
    }

    fn llm_fact(&self, f: &Fact, last: bool, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let cells = vec![
            (div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .items_baseline()
                .gap(px(6.)))
            .child(div().flex_none().child(f.name.clone()))
            .child(
                (div().flex_1().min_w_0().truncate())
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(f.plain.clone()),
            )
            .into_any_element(),
            (div().flex_none().text_size(tx(12.)))
                .text_color(rgb(t.muted))
                .child(f.versus.clone())
                .into_any_element(),
            (div().flex_none().font_weight(FontWeight::MEDIUM))
                .child(f.value.clone())
                .into_any_element(),
        ];
        self.llm_line(f.key, cells, &[&f.note], &f.formula, &f.sub, t, cx)
            .when(!last, |d| d.border_b_1().border_color(rgb(t.line)))
            .into_any_element()
    }

    /// 一列，點一下在下面展開：前提、式子、代進去的數
    #[allow(clippy::too_many_arguments)]
    fn llm_line(
        &self,
        key: &'static str,
        cells: Vec<AnyElement>,
        notes: &[&String],
        formula: &str,
        sub: &str,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Collapsible {
        let open = self.llm.open.contains(key);
        let caret = if open {
            Lucide::ChevronDown
        } else {
            Lucide::ChevronRight
        };
        Collapsible::new()
            .open(open)
            .motion_id(key)
            .child(
                (digits(div()).id(key))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .mx(px(-8.))
                    .py(px(6.))
                    .rounded(px(ui::R_IN))
                    .text_size(tx(13.))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(t.hover)))
                    .children(cells)
                    .child(
                        Icon::new(caret)
                            .size(px(14.))
                            .flex_none()
                            .text_color(rgb(t.muted)),
                    )
                    .on_click(cx.listener(move |r, _, _, cx| {
                        if !r.llm.open.remove(key) {
                            r.llm.open.insert(key);
                        }
                        cx.notify();
                    })),
            )
            .content(
                digits(div())
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .pt(px(2.))
                    .pb(px(10.))
                    .text_size(tx(12.))
                    .child(div().child(formula.to_owned()))
                    .children((!sub.is_empty()).then(|| div().child(sub.to_owned())))
                    .children(
                        notes
                            .iter()
                            .map(|n| div().text_color(rgb(t.muted)).child(n.to_string())),
                    ),
            )
    }
}

/// 拉桿這一格要不要設：同一次按著、已經設過的格不再設。
/// 選項會跟著變（n_kv_heads 不是 n_heads 的因數時，現在的值插在中間，選到別格它就不見、後面的號碼往前移），
/// 用舊號碼再設一次會跳到隔壁那格；放開時清掉，下一次按重新算
fn fresh(last: &mut Option<usize>, i: usize, release: bool) -> bool {
    let go = *last != Some(i);
    *last = if release { None } else { Some(i) };
    go
}

/// 六塊的顏色：詞表和輸出層是同一類，用相近的兩色
fn part_colors(t: &Tokens) -> [u32; 6] {
    [
        t.series1, t.series6, t.series2, t.series3, t.series5, t.series4,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(d: &Desk, k: usize, label: &str) -> usize {
        let v = d.view();
        (v.knobs[k].options.iter())
            .position(|o| o == label)
            .unwrap_or_else(|| panic!("{label} 不在 {:?}", v.knobs[k].options))
    }

    /// n_heads 6、n_kv_heads 3，再把 n_heads 拉到 16（3 不是 16 的因數，插在選項中間）：
    /// 拖到 4、拖的時候又送幾次同一格、放開，要停在 4，不能跳到 8
    #[test]
    fn kv_slider_stays_where_it_was_dropped() {
        let (heads, kv) = (2, 3);
        assert_eq!(
            nook_core::llm::Desk::default().view().knobs[kv].name,
            "n_kv_heads"
        );
        let mut d = Desk::default();
        d.set(kv, pick(&d, kv, "3"));
        d.set(heads, pick(&d, heads, "16"));
        let now = |d: &Desk| d.view().knobs[kv].options[d.view().knobs[kv].at].clone();
        assert_eq!(now(&d), "3");
        let i = pick(&d, kv, "4");
        let mut last = None;
        for release in [false, false, true] {
            if fresh(&mut last, i, release) {
                d.set(kv, i);
            }
        }
        assert_eq!(now(&d), "4");
        // 放開後重新按，同一格又可以設
        assert!(fresh(&mut last, i, false));
    }
}
