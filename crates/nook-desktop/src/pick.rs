//! 每個地方的字都能反白複製（任務 1492）。`vendor/gpui` 畫字時叫 `vendor/gpui-base` 的 `plain_text`；
//! 哪一邊的掛鉤拿掉，或換 gpui 版本時漏搬，這裡就會紅。

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    base::TextSelection, div, point, px, AppContext, ClipboardItem, Context, Entity, FocusHandle,
    InteractiveElement, IntoElement, Modifiers, MouseButton, ParentElement, Render,
    StatefulInteractiveElement, Styled, TestAppContext, VisualTestContext, Window,
};

use crate::ui;

/// 一列 40 高：一般的字、可點的列、按鈕、截掉的字、時間碼加一句、密碼欄
struct Page {
    clicks: [usize; 2],
    key: Entity<InputState>,
    /// App 自己一直拿著焦點，⌘C 才有人接
    focus: FocusHandle,
}

const LONG: &str = "On Food and Cooking: The Science and Lore of the Kitchen";

const MIDDLE: &str = "Atom One Dark";

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = || div().h(px(40.)).w(px(600.)).flex().items_center();
        let clipped = ui::clipped(LONG, 12., 1);
        div()
            .size_full()
            .track_focus(&self.focus)
            .text_size(px(14.))
            .child(row().child("下載失敗：對方回了 404"))
            .child(
                row()
                    .id("row")
                    .on_click(cx.listener(|p, _, _, _| p.clicks[0] += 1))
                    .child("深度學習"),
            )
            .child(
                row().child(
                    Button::new("b")
                        .label("不用這本上課")
                        .on_click(cx.listener(|p, _, _, _| p.clicks[1] += 1)),
                ),
            )
            .child(row().child(clipped))
            .child(row().child(ui::unpicked("0:04")).child("First we need"))
            .child(row().child(Input::new(&self.key)))
            .child(
                row().children(
                    ["深度學習入門", "CMOS VLSI Design"].map(|s| div().w(px(200.)).child(s)),
                ),
            )
            .child(row())
            .child(row().child(div().w_full().text_center().child(MIDDLE)))
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<Page>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let mut page = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let key = cx.new(|cx| {
            InputState::new(w, cx)
                .masked(true)
                .default_value("nk_secret")
        });
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        let p = cx.new(|_| Page {
            clicks: [0; 2],
            key,
            focus,
        });
        page = Some(p.clone());
        gpui_kit::base::Root::new(p, w, cx)
    });
    cx.update(|w, _| w.activate_window());
    cx.run_until_parked();
    (page.unwrap(), cx)
}

/// 從第 a 列拖到第 b 列的右邊，回反白到的字
fn drag(cx: &mut VisualTestContext, a: usize, b: usize) -> String {
    let y = |n: usize| px(n as f32 * 40. + 20.);
    let none = Modifiers::default();
    cx.simulate_mouse_down(point(px(1.), y(a)), MouseButton::Left, none);
    for x in [100., 300., 590.] {
        cx.simulate_mouse_move(point(px(x), y(b)), MouseButton::Left, none);
    }
    cx.simulate_mouse_up(point(px(590.), y(b)), MouseButton::Left, none);
    cx.run_until_parked();
    cx.update(TextSelection::selected_text)
}

#[gpui_kit::test]
fn 沒特別寫的字拖過去就能複製(cx: &mut TestAppContext) {
    let (_, cx) = open(cx);
    cx.write_to_clipboard(ClipboardItem::new_string("他原本複製的".into()));
    assert_eq!(drag(cx, 0, 0), "下載失敗：對方回了 404");
    let held = |cx: &mut VisualTestContext| cx.read_from_clipboard()?.text();
    assert_eq!(
        held(cx).as_deref(),
        Some("他原本複製的"),
        "只反白，不動剪貼簿"
    );
    let copy = if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    };
    cx.simulate_keystrokes(copy);
    assert_eq!(held(cx).as_deref(), Some("下載失敗：對方回了 404"));
}

#[gpui_kit::test]
fn 可點的列拖過是選字_點一下照舊(cx: &mut TestAppContext) {
    let (page, cx) = open(cx);
    assert_eq!(drag(cx, 1, 1), "深度學習");
    assert_eq!(page.read_with(cx, |p, _| p.clicks[0]), 0, "拖過去不算點");
    cx.simulate_click(point(px(20.), px(60.)), Modifiers::default());
    assert_eq!(page.read_with(cx, |p, _| p.clicks[0]), 1);
}

#[gpui_kit::test]
fn 按鈕照樣一按就動_字不混進去(cx: &mut TestAppContext) {
    let (page, cx) = open(cx);
    assert_eq!(
        drag(cx, 0, 3),
        format!("下載失敗：對方回了 404\n深度學習\n{LONG}")
    );
    cx.simulate_click(point(px(20.), px(100.)), Modifiers::default());
    assert_eq!(page.read_with(cx, |p, _| p.clicks[1]), 1);
}

#[gpui_kit::test]
fn 時間碼和金鑰欄不會被帶走(cx: &mut TestAppContext) {
    let (_, cx) = open(cx);
    assert_eq!(drag(cx, 4, 4), "First we need");
    assert_eq!(drag(cx, 4, 5), "First we need");
}

#[gpui_kit::test]
fn 一排好幾段_拖到右下角整排都選到(cx: &mut TestAppContext) {
    let (_, cx) = open(cx);
    assert_eq!(drag(cx, 6, 7), "深度學習入門 CMOS VLSI Design");
}

#[gpui_kit::test]
fn 置中的字_指到哪個字就從哪個字選(cx: &mut TestAppContext) {
    let (_, cx) = open(cx);
    let none = Modifiers::default();
    let mut half = |from: f32, to: f32| {
        cx.simulate_mouse_down(point(px(from), px(340.)), MouseButton::Left, none);
        for x in [(from + to) / 2., to] {
            cx.simulate_mouse_move(point(px(x), px(340.)), MouseButton::Left, none);
        }
        cx.simulate_mouse_up(point(px(to), px(340.)), MouseButton::Left, none);
        cx.run_until_parked();
        cx.update(TextSelection::selected_text)
    };
    // 600 寬，切在中間偏左一點（正中間剛好是一個字母的中線）：兩邊合起來是整句
    let (left, right) = (half(1., 298.), half(298., 599.));
    assert!(!left.is_empty() && !right.is_empty(), "{left:?} {right:?}");
    assert_eq!(format!("{left}{right}"), MIDDLE);
}
