//! 注音打到一半離開欄位：gpui-kit 1.1.0 的 `on_blur` 會把組字中的字先變成一般文字，系統輸入法那邊卻還在組，
//! 接著送來的字就多出一份。`vendor/gpui-base` 拿掉了那幾行；換 gpui-kit 版本時由這裡守著。

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    div, px, AppContext, Context, Entity, EntityInputHandler, IntoElement, ParentElement, Render,
    Styled, TestAppContext, VisualTestContext, Window,
};

struct Page([Entity<InputState>; 2]);
impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(300.)).children(self.0.iter().map(Input::new))
    }
}

/// 兩個輸入框，游標在第一個、輸入法正在組「ㄋㄧ」
fn composing(cx: &mut TestAppContext) -> ([Entity<InputState>; 2], &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let mut boxes = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let two = [0, 1].map(|_| cx.new(|cx| InputState::new(w, cx)));
        boxes = Some(two.clone());
        let page = cx.new(|_| Page(two));
        gpui_kit::base::Root::new(page, w, cx)
    });
    let boxes = boxes.unwrap();
    cx.update(|w, _| w.activate_window());
    focus(&boxes[0], cx);
    boxes[0].update_in(cx, |s, w, cx| {
        s.replace_and_mark_text_in_range(None, "ㄋ", None, w, cx);
        s.replace_and_mark_text_in_range(None, "ㄋㄧ", None, w, cx);
    });
    cx.run_until_parked();
    (boxes, cx)
}

fn focus(b: &Entity<InputState>, cx: &mut VisualTestContext) {
    b.update_in(cx, |s, w, cx| s.focus(w, cx));
    cx.run_until_parked();
}

fn text(b: &Entity<InputState>, cx: &mut VisualTestContext) -> String {
    b.read_with(cx, |s, _| s.value().to_string())
}

/// 換到別的欄位再回來接著打：輸入法送來的是整段組字，取代原本那段，不是再接一段
#[gpui_kit::test]
fn coming_back_goes_on_with_the_same_word(cx: &mut TestAppContext) {
    let ([a, b], cx) = composing(cx);
    focus(&b, cx);
    focus(&a, cx);
    a.update_in(cx, |s, w, cx| {
        s.replace_and_mark_text_in_range(None, "ㄋㄧˇ", None, w, cx);
        s.replace_text_in_range(None, "你", w, cx);
    });
    assert_eq!(text(&a, cx), "你");
    assert_eq!(text(&b, cx), "");
}

/// 切到別的 App：輸入法這時才把組到一半的字送出來，欄位裡只能有一份
#[gpui_kit::test]
fn switching_apps_keeps_one_copy(cx: &mut TestAppContext) {
    let ([a, _], cx) = composing(cx);
    cx.deactivate_window();
    a.update_in(cx, |s, w, cx| s.replace_text_in_range(None, "ㄋㄧ", w, cx));
    assert_eq!(text(&a, cx), "ㄋㄧ");
}
