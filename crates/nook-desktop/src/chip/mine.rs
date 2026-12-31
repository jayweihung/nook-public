//! 我的晶片（#1452）：自己的一份設計，寫程式、模擬、合成、版圖都從它跑。
//! 存檔、送跑、哪一站過期都在 `nook_core::mychip`（手機同一份），這裡只接畫面。
//! 他寫的字、錯誤訊息一律當純文字畫；問 Natasha 時只說在哪一站（[`Root::mychip_seen`]）。

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::component::input::{
    Editor, EditorState, Input, InputEvent, InputState, LineDecorationCollection,
};
use gpui_kit::{Div, Entity, Hsla, Subscription};
use nook_core::eda::{self, Run};
use nook_core::flow;
use nook_core::llm::map::Fetch;
use nook_core::mychip::{self as mc, Mine, State, Tab};
use nook_core::write::Tone;

use super::write::Marks;
use super::*;
use crate::split::MINE_EDIT;

const KEY: &str = "chip-mine";
/// 設定那欄多寬；程式框最少留這麼寬，不夠就放到下面
const SET_W: f32 = 232.;
const CODE_MIN_W: f32 = 420.;

#[derive(Default)]
pub(super) struct Panel {
    pub(super) on: bool,
    /// 從哪一課打開的：返回回那一課
    pub(super) course: Option<String>,
    m: Mine,
    boxes: Option<Boxes>,
    /// 從這裡打開的波形、電路圖、版圖：關掉回這頁，也不把內容給 Natasha
    files: HashSet<PathBuf>,
    /// 按了刪除、等他再按一次的那顆
    drop: Option<String>,
    /// 開結果：正在拿哪一個、拿不到的原因
    opening: bool,
    pub(super) note: Option<String>,
    /// 撥輸入：選了哪一支、不行的原因
    pin: Option<String>,
    oops: Option<String>,
    /// 撥動很多拍時，展開看全部
    all_beats: bool,
    /// 每張圖畫在哪（一站一張）
    areas: [Rc<Cell<Bounds<Pixels>>>; 6],
}

/// 開著的那顆的輸入框
struct Boxes {
    id: String,
    name: Entity<InputState>,
    top: Entity<InputState>,
    clock: Entity<InputState>,
    beat: Entity<InputState>,
    value: Entity<InputState>,
    code: Entity<EditorState>,
    marks: LineDecorationCollection,
    shown: (Vec<usize>, Hsla),
    _subs: Vec<Subscription>,
}

impl Root {
    /// 在「我的晶片」，或開著從那裡打開的波形、電路圖、版圖
    pub(crate) fn mychip_on(&self) -> bool {
        let p = &self.chip.mine;
        p.on && (self.chip.cur.as_ref()).is_none_or(|d| p.files.contains(d.path()))
    }

    pub(crate) fn mychip_seen(&self) -> Vec<String> {
        self.chip.mine.m.seen()
    }

    /// 每次畫晶片頁之前：清單還沒拿過就拿
    pub(super) fn mychip_tick(&mut self, cx: &mut Context<Self>) {
        if self.chip.mine.m.at == Fetch::Idle && self.api.is_some() {
            self.mychip_pump(cx);
        }
    }

    /// 全圖上的入口；後端還沒有就不出現
    pub(super) fn mychip_door(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        let m = &self.chip.mine.m;
        if m.at == Fetch::Gone || m.at == Fetch::Idle && m.list.chips.is_empty() {
            return None;
        }
        let say = match m.list.chips.len() {
            0 => "自己寫一顆，從程式一路做到版圖".into(),
            n => format!("自己設計的 {n} 顆，從程式一路做到版圖"),
        };
        Some(
            (div().flex().flex_wrap().items_center().gap(px(12.)))
                .child(
                    Button::new("chip-mine")
                        .small()
                        .label("我的晶片")
                        .on_click(cx.listener(|r, _, _, cx| {
                            (r.chip.mine.on, r.chip.mine.course) = (true, None);
                            r.chip.jr.open = false;
                            r.mychip_do(Mine::reload, cx);
                        })),
                )
                .child(
                    (div().text_size(tx(13.)))
                        .text_color(rgb(t.muted))
                        .child(say),
                ),
        )
    }

    /// 課頁按「在我的晶片打開」：開過的那顆，沒有就從這個範例開一顆新的
    pub(crate) fn mychip_lesson(&mut self, key: String, from: &str, cx: &mut Context<Self>) {
        let p = &mut self.chip;
        (p.cur, p.drag, p.own, p.lab.on, p.jr.open) = (None, None, false, false, false);
        (p.mine.on, p.mine.course, p.mine.note) = (true, Some(key), None);
        self.go(crate::Section::Chip, cx);
        self.mychip_keep();
        self.mychip_do(|m| m.begin(from), cx);
    }

    /// 離開這頁：從課來的回那一課，不然回晶片全圖
    fn mychip_out(&mut self, cx: &mut Context<Self>) {
        self.mychip_keep();
        let p = &mut self.chip.mine;
        (p.on, p.note) = (false, None);
        let from = p.course.take();
        self.mychip_do(
            |m| {
                m.out();
                if m.on().is_some() {
                    m.leave();
                }
            },
            cx,
        );
        if let Some(key) = from {
            self.go(crate::Section::Llm, cx);
            if self.map_open_key().as_ref() != Some(&key) {
                self.map_back(key, cx);
            }
        }
    }

    /// 動一下、接著做該做的
    fn mychip_do(&mut self, f: impl FnOnce(&mut Mine), cx: &mut Context<Self>) {
        f(&mut self.chip.mine.m);
        self.mychip_keep();
        self.mychip_pump(cx);
    }

    /// 還沒存上去的字放在這台
    pub(super) fn mychip_keep(&mut self) {
        if let Some(d) = eda::dir() {
            self.chip.mine.m.keep(&d);
        }
    }

    /// 做下一步，一步一步到沒事
    fn mychip_pump(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(api) = self.api.clone() else { return };
        let Some((beat, ms)) = self.chip.mine.m.wait() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let bg = cx.background_executor().clone();
            bg.timer(Duration::from_millis(ms)).await;
            let want = this.update(cx, |r, cx| {
                let want = r.same_api(&api).then(|| r.chip.mine.m.next(beat)).flatten();
                if want.is_some() {
                    r.wait(KEY, cx);
                }
                want
            });
            let Ok(Some(want)) = want else { return };
            let (a, w) = (api.clone(), want.clone());
            let got = bg.spawn(async move { a.eda_mine(&w) }).await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let p = &mut r.chip.mine;
                let had = p.m.draft().is_some();
                p.m.got(&want, got);
                // 剛打開：上次沒存上去的接回來
                if let (false, true, Some(d)) = (had, p.m.draft().is_some(), eda::dir()) {
                    p.m.restore(&d);
                }
                r.mychip_keep();
                r.mychip_pump(cx);
            });
        })
        .detach();
    }

    /// 每次畫之前：開了別顆、草稿從外面換掉，就換一組框；編不過的那幾行標紅
    pub(super) fn mychip_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = &mut self.chip.mine;
        let id = p.m.on().map(str::to_owned);
        let (Some(id), Some(d)) = (id, p.m.draft()) else {
            p.boxes = None;
            return;
        };
        let clock = d.clock.clone().unwrap_or_default();
        let fresh = p.boxes.as_ref().is_some_and(|b| {
            b.id == id
                && b.name.read(cx).value() == d.name
                && b.top.read(cx).value() == d.top
                && b.clock.read(cx).value() == clock
                && b.code.read(cx).value() == d.code
        });
        let color = Hsla {
            a: 0.22,
            ..Hsla::from(rgb(crate::theme::tokens(window).warn))
        };
        if !fresh {
            let d = d.clone();
            let mut line = |v: String, hint: &'static str, cx: &mut Context<Self>| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(hint)
                        .default_value(v)
                })
            };
            let name = line(d.name, "名字", cx);
            let top = line(d.top, "例如 counter", cx);
            let clock = line(clock, "沒有就留空", cx);
            let beat = line("0".into(), "拍", cx);
            let value = line("1".into(), "值", cx);
            let code = cx.new(|cx| EditorState::new(window, cx).default_value(d.code));
            let marks = code.update(cx, |s, cx| {
                s.create_line_decorations_collection(Rc::new(Marks::none(color)), cx)
            });
            let mut subs = vec![cx.subscribe(&code, |r, s, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    let v = s.read(cx).value().to_string();
                    r.mychip_do(|m| m.edit(|d| d.code = v), cx);
                }
            })];
            type Set = fn(&mut mc::Draft, String);
            let sets: [(&Entity<InputState>, Set); 3] = [
                (&name, |d, v| d.name = v),
                (&top, |d, v| d.top = v),
                (&clock, |d, v| d.clock = (!v.is_empty()).then_some(v)),
            ];
            for (q, set) in sets {
                subs.push(cx.subscribe(q, move |r, s, ev: &InputEvent, cx| {
                    if let InputEvent::Change = ev {
                        let v = s.read(cx).value().to_string();
                        r.mychip_do(|m| m.edit(|d| set(d, v)), cx);
                    }
                }));
            }
            for q in [&beat, &value] {
                subs.push(cx.subscribe(q, |r, _, ev: &InputEvent, cx| {
                    if let InputEvent::PressEnter { .. } = ev {
                        r.mychip_poke(cx);
                    }
                }));
            }
            self.chip.mine.boxes = Some(Boxes {
                id,
                name,
                top,
                clock,
                beat,
                value,
                code,
                marks,
                shown: (vec![], color),
                _subs: subs,
            });
        }
        let p = &mut self.chip.mine;
        let rows: Vec<usize> = p.m.marks().iter().map(|n| n - 1).collect();
        if let Some(b) = p
            .boxes
            .as_mut()
            .filter(|b| b.shown != (rows.clone(), color))
        {
            b.shown = (rows.clone(), color);
            b.marks.set_provider(Rc::new(Marks::new(rows, color)), cx);
        }
    }

    fn mychip_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.chip.mine.note = None;
        self.mychip_do(|m| m.tab = tab, cx);
    }

    /// 加一次撥動
    fn mychip_poke(&mut self, cx: &mut Context<Self>) {
        let p = &mut self.chip.mine;
        let Some(b) = &p.boxes else { return };
        let text = |q: &Entity<InputState>| q.read(cx).value().to_string();
        let pin = p.m.inputs();
        let pin = (pin.iter())
            .find(|x| Some(&x.name) == p.pin.as_ref())
            .or(pin.first())
            .map(|x| x.name.clone());
        let (at, v) = (text(&b.beat), text(&b.value));
        let got = p.m.poke_typed(&at, &pin.unwrap_or_default(), &v);
        // 剛加的那筆可能排在收起來的那幾拍裡
        p.all_beats |= got.is_ok();
        p.oops = got.err();
        self.mychip_do(|_| {}, cx);
    }

    /// 打開一份結果：波形、電路圖、版圖。關掉回這一頁
    fn mychip_open(&mut self, run: Run, file: String, what: String, cx: &mut Context<Self>) {
        let (Some(api), Some(dir)) = (self.api.clone(), eda::dir()) else {
            self.chip.mine.note = Some("找不到快取資料夾，存不了檔".into());
            return cx.notify();
        };
        let name = self.chip.mine.m.draft().map(|d| d.name.clone());
        let title = format!("{} · {what}", name.unwrap_or_default().trim());
        (self.chip.mine.opening, self.chip.mine.note) = (true, None);
        let n = self.wait("mine-open", cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = (cx.background_executor())
                .spawn(async move {
                    match file == eda::NETLIST {
                        true => a.eda_netlist_of(&run, &dir),
                        false => a.eda_artifact(&run, &file, &dir),
                    }
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("mine-open", n) {
                    return;
                }
                r.chip.mine.opening = false;
                match got {
                    Ok(p) if r.mychip_on() => {
                        r.chip.titles.insert(p.clone(), title.into());
                        r.chip.mine.files.insert(p.clone());
                        r.chip.back.clear();
                        r.chip_open(p, cx);
                    }
                    Ok(_) => {}
                    Err(e) => r.chip.mine.note = Some(format!("打不開：{e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn mychip_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.chip.mine;
        let back = |id: &'static str, label: &'static str| {
            (Button::new(id).ghost().small())
                .icon(Lucide::ArrowLeft)
                .label(label)
        };
        let bar = || {
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
        };
        let page = || div().size_full().flex().flex_col().gap(px(12.));
        if p.m.on().is_none() {
            let bar = bar()
                .child(
                    back(
                        "mine-out",
                        if p.course.is_some() {
                            "回這一課"
                        } else {
                            "返回"
                        },
                    )
                    .on_click(cx.listener(|r, _, _, cx| r.mychip_out(cx))),
                )
                .child(
                    (div().flex_1().min_w_0().text_size(tx(15.)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("我的晶片"),
                );
            return page()
                .child(bar)
                .children(self.mychip_bad(t, cx))
                .child(
                    (div().id("mine-list").flex_1().min_h_0().overflow_y_scroll())
                        .child(self.mychip_list(t, cx)),
                )
                .into_any_element();
        }
        let bar = bar().child(back("mine-back", "我的晶片").on_click(cx.listener(
            |r, _, _, cx| {
                r.mychip_keep();
                r.chip.mine.note = None;
                r.mychip_do(Mine::leave, cx);
            },
        )));
        let (Some(b), Some(_)) = (&p.boxes, p.m.draft()) else {
            let wait = (self.late(KEY, t, cx, |r, cx| r.mychip_do(Mine::retry, cx)))
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| small("載入中…", t.muted).into_any_element());
            let bad = self.mychip_bad(t, cx);
            return page()
                .child(bar)
                .child(bad.map_or(wait, IntoElement::into_any_element))
                .into_any_element();
        };
        let ok = p.m.saved().is_some_and(|s| s == "存好了" || s == "存檔中…");
        let bar = bar
            .child((div().w(px(240.)).max_w_full()).child(Input::new(&b.name).small()))
            .children((p.m.saved()).map(|s| small(s, if ok { t.muted } else { t.warn })));
        let tabs = Tab::ALL.map(|x| {
            let on = p.m.tab == x;
            let mark = p.m.mark(x).map(|(s, tone)| (s, color(tone, t)));
            let id = SharedString::from(format!("mine-tab-{}", x.key()));
            (div().id(id).flex().items_baseline().gap(px(6.)))
                .px(px(12.))
                .py(px(6.))
                .rounded(px(8.))
                .cursor_pointer()
                .text_size(tx(14.))
                .map(|d| match on {
                    true => d.bg(rgb(t.sel)).font_weight(FontWeight::MEDIUM),
                    false => d.hover(|d| d.bg(rgb(t.hover))),
                })
                .child(x.name())
                .children(mark.map(|(s, c)| small(s, c)))
                .on_click(cx.listener(move |r, _, _, cx| r.mychip_tab(x, cx)))
        });
        let body = match p.m.tab {
            Tab::Code => self.mychip_code(b, t, cx),
            x => self.mychip_stage(x, b, t, cx).into_any_element(),
        };
        page()
            .child(bar)
            .child((div().flex().flex_none().flex_wrap().gap(px(4.))).children(tabs))
            .children(self.mychip_clash(t, cx))
            .children(self.mychip_bad(t, cx))
            .child((div().id("mine-body").flex_1().min_h_0().overflow_y_scroll()).child(body))
            .into_any_element()
    }

    /// 上一步沒成：為什麼、再試一次
    fn mychip_bad(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        let m = &self.chip.mine.m;
        let list = match &m.at {
            Fetch::Fail(e) if m.on().is_none() => Some(format!("清單讀不到：{e}")),
            _ => None,
        };
        let why = m.bad().map(str::to_owned).or(list)?;
        Some(
            (div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(8.)))
            .child(small(why, t.warn))
            .child(
                (Button::new("mine-again").ghost().small())
                    .label("再試一次")
                    .on_click(cx.listener(|r, _, _, cx| {
                        let list = r.chip.mine.m.on().is_none();
                        r.mychip_do(if list { Mine::reload } else { Mine::retry }, cx)
                    })),
            ),
        )
    }

    /// 別台也改過：留哪一份
    fn mychip_clash(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        self.chip.mine.m.clash().then(|| {
            (ui::card(t).p(px(12.)).flex().flex_none().flex_wrap())
                .items_center()
                .gap(px(8.))
                .child(para("這顆在別的地方也改過了。選一份留下來，另一份會不見"))
                .child(
                    (Button::new("mine-theirs").secondary().small())
                        .label("用那邊的")
                        .on_click(cx.listener(|r, _, _, cx| r.mychip_do(|m| m.settle(false), cx))),
                )
                .child(
                    (Button::new("mine-ours").secondary().small())
                        .label("用這台的")
                        .on_click(cx.listener(|r, _, _, cx| r.mychip_do(|m| m.settle(true), cx))),
                )
        })
    }

    /// 清單、新的一顆
    fn mychip_list(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.chip.mine;
        let l = &p.m.list;
        if matches!(p.m.at, Fetch::Idle | Fetch::Wait) && l.chips.is_empty() {
            return (self.late(KEY, t, cx, |r, cx| r.mychip_do(Mine::reload, cx)))
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| small("載入中…", t.muted).into_any_element());
        }
        let mut rows = vec![];
        for c in &l.chips {
            let ask = p.drop.as_ref() == Some(&c.id);
            let (id, gone) = (c.id.clone(), c.id.clone());
            let set = |to: Option<String>| {
                move |r: &mut Root, cx: &mut Context<Root>| {
                    r.chip.mine.drop.clone_from(&to);
                    cx.notify();
                }
            };
            let (hold, off) = (set(Some(c.id.clone())), set(None));
            let key = |k: &str| SharedString::from(format!("mine-{k}-{}", c.id));
            let end = match ask {
                false => (div().flex().flex_none()).child(
                    (Button::new(key("drop")).ghost().small())
                        .label("刪除")
                        .on_click(cx.listener(move |r, _, _, cx| {
                            cx.stop_propagation();
                            hold(r, cx)
                        })),
                ),
                true => (div().flex().flex_none().items_center().gap(px(4.)))
                    .child(small("刪掉就找不回來", t.warn))
                    .child(
                        (Button::new(key("gone")).danger().small())
                            .label("刪掉")
                            .on_click(cx.listener(move |r, _, _, cx| {
                                cx.stop_propagation();
                                r.chip.mine.drop = None;
                                r.mychip_do(|m| m.remove(&gone), cx)
                            })),
                    )
                    .child(
                        (Button::new(key("stay")).ghost().small())
                            .label("留著")
                            .on_click(cx.listener(move |r, _, _, cx| {
                                cx.stop_propagation();
                                off(r, cx)
                            })),
                    ),
            };
            let row = (div().id(key("row")).flex().flex_wrap().items_center())
                .gap(px(12.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|d| d.bg(rgb(t.hover)))
                .child(
                    (div().flex_1().min_w(px(180.)).flex().flex_col())
                        .gap(px(2.))
                        .child(
                            (div().truncate().text_size(tx(14.)))
                                .font_weight(FontWeight::MEDIUM)
                                .child(c.name.clone()),
                        )
                        .child(small(c.line(), t.muted)),
                )
                .child(end)
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.chip.mine.drop = None;
                    r.mychip_do(|m| m.enter(&id), cx)
                }));
            rows.push(row);
        }
        let full = p.m.full();
        let new = |i: usize, label: String, from: Option<String>, cx: &mut Context<Self>| {
            (Button::new(("mine-new", i)).secondary().small())
                .label(label)
                .disabled(full)
                .on_click(
                    cx.listener(move |r, _, _, cx| r.mychip_do(|m| m.create(from.as_deref()), cx)),
                )
        };
        let mut start = vec![new(0, "空白".into(), None, cx)];
        for (i, f) in l.from.iter().enumerate() {
            start.push(new(i + 1, mc::start_name(f).into(), Some(f.clone()), cx));
        }
        let say = match full {
            true => format!("最多 {} 顆，要再開先刪掉一顆", mc::MAX_CHIPS),
            false => "從範例開始會先複製一份，怎麼改都不會動到範例".into(),
        };
        (div().flex().flex_col().gap(px(24.)).max_w(px(720.)))
            .children(
                (!l.chips.is_empty()).then(|| div().flex().flex_col().gap(px(4.)).children(rows)),
            )
            .child(
                (div().flex().flex_col().gap(px(8.)))
                    .child(ui::heading("開一顆新的"))
                    .child(small(say, t.muted))
                    .child((div().flex().flex_wrap().gap(px(8.))).children(start)),
            )
            .into_any_element()
    }

    /// 寫程式：左邊程式、右邊設定和接腳；窄的上下排
    fn mychip_code(&self, b: &Boxes, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let m = &self.chip.mine.m;
        let h = self.pane_auto(&MINE_EDIT, MINE_EDIT.def);
        // 游標停在那行時，墊的底色會被「目前這行」蓋住：下面再列一次
        let bad = m.faults();
        let code = (div().flex().flex_col())
            .child(Editor::new(&b.code).h(px(h)))
            .child(self.splitter_at(&MINE_EDIT, h, t, cx))
            .child(div().h(px(8.)))
            .children((!bad.is_empty()).then(|| faults(&bad, t).mb(px(8.))))
            .child(small(
                format!(
                    "Verilog，最多 {} 行。改了自己會存；換一台打開是同一顆",
                    mc::MAX_LINES
                ),
                t.muted,
            ));
        let field = |name: &str, q: &Entity<InputState>| {
            (div().flex().flex_col().gap(px(4.)))
                .child(small(name.to_owned(), t.muted))
                .child(Input::new(q).small())
        };
        let ports = m.ports().map(|(ports, old)| {
            let row = |p: &nook_core::write::Port| {
                (div().flex().gap(px(8.)).text_size(tx(13.)))
                    .child(
                        (div().flex_1().min_w_0().truncate())
                            .font_family("monospace")
                            .child(p.name.clone()),
                    )
                    .child(div().text_color(rgb(t.muted)).child(p.dir_text()))
                    .child(p.width_text())
            };
            (div().flex().flex_col().gap(px(4.)))
                .child(small(
                    if old {
                        "接腳（改之前的）"
                    } else {
                        "接腳"
                    },
                    t.muted,
                ))
                .children(ports.iter().map(row))
        });
        let set = (div().flex().flex_col().gap(px(16.)))
            .child(field("最外層模組", &b.top))
            .child(field("時脈那支腳", &b.clock))
            .children(ports)
            .children(
                m.ports()
                    .is_none()
                    .then(|| small("接腳跑過一次模擬或合成就會列在這裡", t.muted)),
            );
        let wide = self.main_w >= SET_W + 24. + CODE_MIN_W;
        (div().flex().gap(px(24.)))
            .when(!wide, |d| d.flex_col())
            .child(code.when(wide, |d| d.flex_1().min_w_0()))
            .child(set.flex_none().when(wide, |d| d.w(px(SET_W))))
            .into_any_element()
    }

    /// 模擬、合成、版圖：說明、設定、跑、結果
    fn mychip_stage(&self, x: Tab, b: &Boxes, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let p = &self.chip.mine;
        let v = p.m.stage(x);
        let run = match v.busy {
            true => (Button::new("mine-stop").secondary().small())
                .label("取消")
                .on_click(cx.listener(move |r, _, _, cx| r.mychip_do(|m| m.stop(x), cx))),
            false => (Button::new("mine-run").primary().small())
                .icon(Lucide::Play)
                .label(match p.m.state(x) {
                    State::None => "跑一次",
                    _ => "再跑一次",
                })
                .disabled(v.can.is_err())
                .on_click(cx.listener(move |r, _, _, cx| r.mychip_do(|m| m.run(x), cx))),
        };
        // 在跑時「在跑了」不用再說一次
        let cannot = v.can.err().filter(|_| !v.busy);
        let line = (div().flex().flex_wrap().items_center().gap(px(12.)))
            .child(run)
            .child(small(v.say, color(v.tone, t)))
            .children(cannot.map(|s| small(s, t.warn)));
        let errors = (!v.errors.is_empty()).then(|| {
            (div().flex().flex_col().gap(px(8.)))
                .child(faults(&v.errors, t))
                .child(
                    div().flex().child(
                        (Button::new("mine-fix").ghost().small())
                            .label("去改程式")
                            .on_click(cx.listener(|r, _, _, cx| r.mychip_tab(Tab::Code, cx))),
                    ),
                )
        });
        let log = (!v.log.is_empty()).then(|| {
            (div().flex().flex_col().p(px(12.)).rounded(px(8.)))
                .bg(rgb(t.panel))
                .text_color(rgb(t.muted))
                .children(v.log.iter().cloned().map(mono))
        });
        let set = match x {
            Tab::Sim => Some(self.mychip_pokes(b, t, cx)),
            Tab::Synth | Tab::Layout => self.mychip_knobs(x, t, cx),
            Tab::Code => None,
        };
        let head = v.old.map(|old| {
            ui::heading(match old {
                true => "結果（這是改之前的）",
                false => "結果",
            })
        });
        (div().flex().flex_col().gap(px(16.)).max_w(px(860.)))
            .child(small(v.about, t.muted))
            .children(set)
            .child(line)
            .children(errors)
            .children(log)
            .children(head)
            .children((p.m.result(x)).map(|r| self.mychip_result(x, r, t, cx)))
            .children((p.note.clone()).map(|n| small(n, t.warn)))
    }

    /// 第幾拍把哪支輸入撥成多少
    fn mychip_pokes(&self, b: &Boxes, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let p = &self.chip.mine;
        let ins = p.m.inputs();
        let col = (div().flex().flex_col().gap(px(8.)))
            .child(small("輸入一開始都是 0，在這裡排第幾拍撥成多少", t.muted));
        let beats = self.mychip_beats(t, cx);
        if ins.is_empty() {
            let say = match beats {
                Some(_) => "先照這些跑一次，讀出接腳後就能再加",
                None => "先照現在的跑一次，讀出接腳後就能排",
            };
            return col.children(beats).child(small(say, t.muted));
        }
        let on = (ins.iter().position(|x| Some(&x.name) == p.pin.as_ref())).unwrap_or(0);
        let pins = ins.iter().enumerate().map(|(i, x)| {
            let name = x.name.clone();
            let label = match x.width {
                1 => x.name.clone(),
                w => format!("{}（{w} 位元）", x.name),
            };
            ui::chip(("mine-pin", i), label, i == on, t).on_click(cx.listener(
                move |r, _, _, cx| {
                    r.chip.mine.pin = Some(name.clone());
                    cx.notify();
                },
            ))
        });
        let num = |q: &Entity<InputState>| div().w(px(72.)).child(Input::new(q).small());
        col.child((div().flex().flex_wrap().gap(px(4.))).children(pins))
            .child(
                (div().flex().flex_wrap().items_center().gap(px(8.)))
                    .child(small("第", t.muted))
                    .child(num(&b.beat))
                    .child(small("拍，撥成", t.muted))
                    .child(num(&b.value))
                    .child(
                        (Button::new("mine-poke-add").secondary().small())
                            .label("加上去")
                            .on_click(cx.listener(|r, _, _, cx| r.mychip_poke(cx))),
                    )
                    .children(p.oops.clone().map(|s| small(s, t.warn))),
            )
            .children(beats)
    }

    /// 排好的撥動：一拍一行，太多拍先列前幾拍
    fn mychip_beats(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        let p = &self.chip.mine;
        let all = p.m.beats();
        if all.is_empty() {
            return None;
        }
        let more = all.len().saturating_sub(mc::FEW_BEATS);
        let n = if p.all_beats {
            all.len()
        } else {
            mc::FEW_BEATS
        };
        let rows = all.into_iter().take(n).map(|(at, sets)| {
            let chips = sets.into_iter().map(|(i, say)| {
                (Button::new(("mine-poke", i)).outline().xsmall())
                    .icon(Lucide::X)
                    .label(say)
                    .tooltip("拿掉這一次")
                    .on_click(cx.listener(move |r, _, _, cx| r.mychip_do(|m| m.unpoke(i), cx)))
            });
            (div().flex().items_start().gap(px(8.)))
                .child(small(format!("第 {at} 拍"), t.muted).w(px(64.)).flex_none())
                .child((div().flex_1().min_w_0().flex().flex_wrap().gap(px(4.))).children(chips))
        });
        let rows: Vec<_> = rows.collect();
        let fold = (more > 0).then(|| {
            let say = match p.all_beats {
                true => "收起來".to_owned(),
                false => format!("還有 {more} 拍"),
            };
            (div().flex()).child(
                (Button::new("mine-beats").ghost().xsmall())
                    .label(say)
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.chip.mine.all_beats ^= true;
                        cx.notify();
                    })),
            )
        });
        Some(
            (div().flex().flex_col().gap(px(4.)))
                .children(rows)
                .children(fold),
        )
    }

    /// 時脈週期、塞多滿
    fn mychip_knobs(&self, x: Tab, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        let m = &self.chip.mine.m;
        let (c, d) = (m.list.choices.as_ref()?, m.draft()?);
        type Set = fn(&mut mc::Draft, f64);
        let row = |id: &'static str,
                   name: &'static str,
                   all: &[f64],
                   now: f64,
                   unit: &str,
                   set: Set,
                   cx: &mut Context<Self>| {
            let picks: Vec<_> = (all.iter().enumerate())
                .map(|(i, &v)| {
                    ui::chip((id, i), format!("{v}{unit}"), v == now, t).on_click(
                        cx.listener(move |r, _, _, cx| r.mychip_do(|m| m.edit(|d| set(d, v)), cx)),
                    )
                })
                .collect();
            (div().flex().items_center().gap(px(8.)))
                .child(small(name, t.muted).flex_none().w(px(64.)))
                .child((div().flex().flex_wrap().gap(px(4.))).children(picks))
        };
        let clock = row(
            "mine-clock",
            "時脈週期",
            &c.clock_ns,
            d.clock_ns,
            " ns",
            |d, v| d.clock_ns = v,
            cx,
        );
        let util = (x == Tab::Layout).then(|| {
            let set: Set = |d, v| d.util = v;
            row("mine-util", "塞多滿", &c.util, d.util, "%", set, cx)
        });
        Some(
            (div().flex().flex_col().gap(px(8.)))
                .child(clock)
                .children(util),
        )
    }

    /// 跑成的那次：打開的鈕、每一站的數字和圖
    fn mychip_result(&self, x: Tab, r: &Run, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let p = &self.chip.mine;
        let open = |id: SharedString, label: &str, file: String, cx: &mut Context<Self>| {
            let (run, what) = (r.clone(), label.trim_start_matches('看').to_owned());
            (Button::new(id).secondary().small())
                .label(label.to_owned())
                .disabled(p.opening)
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.mychip_open(run.clone(), file.clone(), what.clone(), cx)
                }))
        };
        let file = match x {
            Tab::Sim => r.wave().map(|f| ("看波形", f.to_owned())),
            Tab::Synth => r.netlist().then(|| ("看電路圖", eda::NETLIST.to_owned())),
            _ => None,
        };
        let main = file.map(|(label, f)| div().flex().child(open(label.into(), label, f, cx)));
        let parts = r.stages.as_ref().map(|s| {
            let all = flow::parts(s, x == Tab::Layout);
            let one = all.len() == 1;
            let list = all.into_iter().enumerate().map(|(i, (key, name, v))| {
                let label = format!("看{name}的版圖");
                let gds = flow::shape_of(s, key).map(str::to_owned);
                let gds = gds.map(|f| open(format!("mine-gds-{key}").into(), &label, f, cx));
                let plot = v.pic.and_then(|c| super::flow::plot(s, c, &p.areas[i % 6]));
                (div().flex().flex_col().gap(px(8.)))
                    .children((!one).then(|| {
                        (div().flex().items_center().gap(px(12.)))
                            .child(ui::heading(name).flex_1())
                            .children(gds)
                    }))
                    .child(super::flow::table(&v.rows, false, t))
                    .children(plot)
                    .children(v.notes.into_iter().map(|n| small(n, t.muted)))
            });
            (div().flex().flex_col().gap(px(24.))).children(list)
        });
        (div().flex().flex_col().gap(px(16.)))
            .children(main)
            .children(parts)
    }
}

fn color(tone: Tone, t: &Tokens) -> u32 {
    match tone {
        Tone::Calm => t.muted,
        Tone::Busy => t.accent,
        Tone::Good => t.ok,
        Tone::Bad => t.warn,
    }
}

fn mono(s: String) -> Div {
    (div().font_family("monospace").text_size(tx(12.)))
        .line_height(tx(18.))
        .child(s)
}

/// 哪一行錯什麼；0 是說不出哪一行
fn faults(v: &[(usize, String)], t: &Tokens) -> Div {
    (div().flex().flex_col().gap(px(4.)).p(px(12.)))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(t.warn))
        .children(v.iter().map(|(n, s)| match n {
            0 => mono(s.clone()),
            n => mono(format!("第 {n} 行：{s}")),
        }))
}

fn small(s: impl Into<SharedString>, c: u32) -> Div {
    (div().text_size(tx(13.)).line_height(tx(20.)))
        .text_color(rgb(c))
        .child(s.into())
}
