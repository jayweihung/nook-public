//! 晶片頁的示波器（#936）：模擬機用 ngspice 算好的電壓曲線，像示波器那樣看。
//! 左邊是量測表（三種負載並排，點一格就換那個負載、放大到量的那段），右邊輸入和輸出疊在一起；
//! 滾輪縮放、拖曳平移、點一下放游標看電壓。數字都是後端量好的，這裡只畫。

use std::path::PathBuf;

use gpui_kit::{div, prelude::*, rgb, AnyElement, Context, FontWeight, Pixels, Point};
use nook_core::scope::{self as cs, Load, Spice};
use nook_draw::chip_theme;
use nook_draw::scope as ds;

use super::{file_name, local, surface, Doc};
use crate::theme::{px, tx, unpx, zoom, Tokens};
use crate::Root;

pub(super) struct Scope {
    pub(super) path: PathBuf,
    spice: Spice,
    load: usize,
    pub(super) win: (f64, f64),
    range: (f64, f64),
    cursor: Option<f64>,
    /// Shift＋點放的第二條，量兩條差多久
    cursor2: Option<f64>,
    /// 選的量測（ROWS 的 key）
    pick: Option<&'static str>,
}

impl Scope {
    fn new(path: PathBuf, spice: Spice) -> Self {
        let mut s = Self {
            path,
            load: spice.first(),
            spice,
            win: (0., 0.),
            range: (0., 0.),
            cursor: None,
            cursor2: None,
            pick: None,
        };
        s.load(s.load);
        s
    }

    fn now(&self) -> Option<&Load> {
        self.spice.loads.get(self.load)
    }

    /// 換負載：看整段（每種負載算的時間可能不一樣長）
    fn load(&mut self, i: usize) {
        if let Some(r) = self.spice.loads.get(i).and_then(Load::range) {
            self.load = i;
            self.range = r;
            self.win = r;
        }
    }

    pub(super) fn fit(&mut self) {
        self.win = self.range;
    }

    /// 以畫面 x 那裡為中心縮放；沒給就以游標、沒游標以中間
    pub(super) fn zoom(&mut self, up: f64, at: Option<(f64, f64)>) {
        let at = (at.and_then(|(w, x)| ds::time_at(self.win, w, x)))
            .or(self.cursor)
            .unwrap_or((self.win.0 + self.win.1) / 2.);
        self.win = cs::zoom(self.win, at, 1. / up, self.range);
    }

    /// 從按下去那時的窗 `from` 拖了 dx 像素
    pub(super) fn drag(&mut self, from: (f64, f64), dx: f64, w: f64) {
        self.win = cs::pan(from, -dx / ds::plot_w(w) * (from.1 - from.0), self.range);
    }

    /// Esc：先收第二條游標，再收游標，再取消選的量測；都沒有回 false
    pub(super) fn clear(&mut self) -> bool {
        self.cursor2.take().is_some() || self.cursor.take().is_some() || self.pick.take().is_some()
    }

    /// 下面一行：條件、負載、游標
    pub(super) fn info(&self) -> String {
        let mut parts = vec![self.spice.setup()];
        if let Some(l) = self.now() {
            parts.push(format!("輸出掛 {}", l.label()));
        }
        match (self.cursor, self.cursor2) {
            (Some(a), Some(b)) => parts.push(format!(
                "游標 {} · 第二條 {} · 差 {}",
                cs::time(a),
                cs::time(b),
                cs::time((a - b).abs())
            )),
            (Some(a), None) => parts.push(format!("游標 {}", cs::time(a))),
            (None, Some(b)) => parts.push(format!("第二條 {}", cs::time(b))),
            (None, None) => {}
        }
        parts.join("　｜　")
    }

    pub(super) fn tell(&self, max: usize) -> String {
        self.spice.tell(self.load, self.win, self.cursor, max)
    }
}

impl Root {
    pub(super) fn chip_open_scope(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.chip_loading(cx);
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    match Spice::open(&path) {
                        Ok(s) => Ok(Doc::Scope(Box::new(Scope::new(path, s)))),
                        Err(e) => Err(format!("{}：{e}", file_name(&path))),
                    }
                })
                .await;
            let _ = this.update(cx, |r, cx| r.chip_loaded(got, cx));
        })
        .detach();
    }

    /// 點一下（沒拖）：放游標；Shift 放第二條
    pub(super) fn chip_scope_click(
        &mut self,
        at: Point<Pixels>,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        let (x, _, w, _) = local(&self.chip.area, at);
        let Some(Doc::Scope(s)) = self.chip.cur.as_mut() else {
            return;
        };
        let Some(t) = ds::time_at(s.win, w, x) else {
            return;
        };
        if shift {
            s.cursor2 = Some(t);
        } else {
            s.cursor = Some(t);
        }
        cx.notify();
    }

    /// 量測表點一格：換到那個負載；那個量測有量到就放大到那段（再點一次看整段）
    fn chip_scope_pick(&mut self, load: usize, key: Option<&'static str>, cx: &mut Context<Self>) {
        let Some(Doc::Scope(s)) = self.chip.cur.as_mut() else {
            return;
        };
        let again = s.load == load && s.pick == key;
        s.load(load);
        s.pick = key.filter(|_| !again);
        let mark = s.pick.and_then(|k| s.now()?.mark(k)).map(|m| (m.t0, m.t1));
        if let Some((a, b)) = mark {
            s.win = cs::around(a, b, s.range);
        }
        cx.notify();
    }

    /// 左邊的量測表
    pub(super) fn chip_measures(
        &self,
        s: &Scope,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cell = |i: usize, key: Option<&'static str>, text: String, cx: &mut Context<Self>| {
            let on = s.load == i && (key.is_none() || s.pick == key);
            div()
                .id((key.unwrap_or("load"), i))
                .flex_1()
                .min_w_0()
                .px(px(4.))
                .py(px(3.))
                .rounded(px(4.))
                .cursor_pointer()
                .truncate()
                .text_size(tx(12.))
                .text_color(rgb(if s.load == i { t.fg } else { t.muted }))
                .when(on, |d| d.bg(rgb(t.sel)).font_weight(FontWeight::MEDIUM))
                .when(!on, |d| d.hover(|d| d.bg(rgb(t.hover))))
                .child(text)
                .on_click(cx.listener(move |r, _, _, cx| r.chip_scope_pick(i, key, cx)))
        };
        let loads = &s.spice.loads;
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child("輸出掛多大的電容（後面接越多顆閘越大）"),
            )
            .child(
                div().flex().gap(px(2.)).children(
                    (loads.iter().enumerate())
                        .map(|(i, l)| cell(i, None, l.label(), cx))
                        .collect::<Vec<_>>(),
                ),
            );
        for (key, name, how) in cs::ROWS {
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(tx(13.)).child(name))
                    .child(div().text_size(tx(11.)).text_color(rgb(t.muted)).child(how))
                    .child(
                        div().flex().gap(px(2.)).children(
                            (loads.iter().enumerate())
                                .map(|(i, l)| cell(i, Some(key), l.measure.text(key), cx))
                                .collect::<Vec<_>>(),
                        ),
                    ),
            );
        }
        out.into_any_element()
    }

    pub(super) fn chip_scope(&self, s: &Scope, cx: &mut Context<Self>) -> AnyElement {
        let Some(l) = s.now() else {
            return div().into_any_element();
        };
        let view = ds::Scope {
            t: l.t.clone(),
            vdd: s.spice.vdd,
            ghosts: vec![],
            guess: vec![],
            amps: vec![],
            amps_peak: None,
            amps_inrush: None,
            ripple: None,
            bode: None,
            traces: (l.signals.iter().enumerate())
                .map(|(i, x)| ds::Trace {
                    name: x.name.clone(),
                    input: x.input,
                    v: x.v.clone(),
                    at: s.cursor.and_then(|c| l.at(i, c)),
                })
                .collect(),
        };
        let look = ds::Look {
            win: s.win,
            band: (s.pick.and_then(|k| l.mark(k))).map(|m| (m.t0, m.t1)),
            cursor: s.cursor,
            cursor2: s.cursor2,
        };
        self.chip_surface(
            cx,
            surface(self.chip.area.clone(), move |b, window, cx| {
                let m = qt_chart_gpui::GpuiMeasurer::new(window, cx, zoom);
                let font = window.text_style().font();
                let (w, h) = (
                    f64::from(unpx(b.size.width)),
                    f64::from(unpx(b.size.height)),
                );
                for p in view.prims(&look, w, h, &chip_theme::COLORS, &m) {
                    qt_chart_gpui::paint_prim(&font, 1., zoom(), &p, b.origin, window, cx);
                }
            }),
        )
    }

    /// 「說明」分頁：怎麼看示波器
    pub(super) fn scope_help(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        use super::{explain, para, part};
        let item = |l: &str, s: &str| part(l, s, t).w(px(280.));
        explain("chip-scope-help", "怎麼看示波器", "回到示波器", t, cx, |r| {
            r.chip.about = false
        })
        .w_full()
        .ml(px(0.))
        .child(para(
            "波形那頁只有 0 和 1；真的電路裡電壓是慢慢爬上去、掉下來的，這裡看的就是那段過程。直的是電壓，橫的是時間（ns，十億分之一秒）。",
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(16.))
                .child(item(
                    "三條虛線",
                    "由下往上是 0、電源的一半、電源。過了一半，後面那顆閘就開始當它是另一個值，所以延遲量的是兩條線各自過一半的時間差。",
                ))
                .child(item(
                    "量測",
                    "左邊每一列量一件事，三欄是三種負載。點一格就放大到量的那段（淡綠底），再點一次看整段。",
                ))
                .child(item(
                    "負載",
                    "輸出後面接越多顆閘、線拉越長，要充放的電容越大，就越慢。換著看三種，就看得出為什麼晶片裡一顆閘不能推太多顆。",
                ))
                .child(item(
                    "游標",
                    "點一下放游標，上面寫每條線那一刻幾伏特；Shift＋點放第二條，下面寫兩條差多久。Esc 收掉。",
                )),
        )
        .into_any_element()
    }
}
