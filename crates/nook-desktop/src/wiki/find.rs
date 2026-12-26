//! 頁裡找字（⌘F）那一條：開著時在正文上面靠右，不蓋住字（浮著會蓋到頁名）。家裡的 Wiki、這台電腦的 Wiki 共用。
//! 比對在 nook_core::find::spots，標示和捲過去在 tall.rs；這裡只收字、寫第幾處。

use gpui_kit::base::TextSelection;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::{
    div, prelude::*, rgb, App, Context, Entity, FocusHandle, KeyDownEvent, ScrollHandle,
    Subscription, Window,
};

use super::tall::Tall;
use crate::theme::{self, px, tx};

/// 選的字太長就不拿來找
const SEED: usize = 60;

pub(crate) struct FindBar {
    q: Entity<InputState>,
    _sub: Subscription,
    tall: Tall,
    /// 關掉時焦點還給誰（翻頁鍵才收得到）
    back: FocusHandle,
}

/// 打開（開著就回到輸入框、整句選起來）；`seed` 是頁上選著的字，先填進去
fn open(
    bar: &mut Option<Entity<FindBar>>,
    (tall, scroll): (&Tall, &ScrollHandle),
    seed: Option<String>,
    back: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let seed = seed.map(|s| s.trim().to_owned());
    let seed = seed.filter(|s| !s.is_empty() && !s.contains('\n') && s.chars().count() <= SEED);
    let kept = bar.as_ref().map(|b| b.read(cx).q.read(cx).value());
    let text = seed.unwrap_or_else(|| kept.unwrap_or_default().to_string());
    let b = make(bar, tall, back, window, cx);
    b.read(cx).q.clone().update(cx, |q, cx| {
        q.set_value(text.clone(), window, cx);
        q.focus(window, cx);
        q.select_all(window, cx);
    });
    tall.find(&text, scroll.top_item());
    window.refresh();
}

/// 從搜尋結果點進來：直接找那個字，不搶焦點；頁裡沒有就不出現
pub(crate) fn seed(
    bar: &mut Option<Entity<FindBar>>,
    tall: &Tall,
    text: &str,
    back: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let b = make(bar, tall, back, window, cx);
    b.read(cx)
        .q
        .clone()
        .update(cx, |q, cx| q.set_value(text.to_owned(), window, cx));
    tall.find_if_any(text);
}

fn make(
    bar: &mut Option<Entity<FindBar>>,
    tall: &Tall,
    back: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> Entity<FindBar> {
    let new = || cx.new(|cx| FindBar::new(tall.clone(), back.clone(), window, cx));
    bar.get_or_insert_with(new).clone()
}

/// 正文上面那一條；沒在找就沒有
pub(crate) fn row(bar: &Option<Entity<FindBar>>, tall: &Tall) -> Option<impl IntoElement> {
    let bar = bar.clone().filter(|_| tall.finding())?;
    Some(div().flex_none().flex().justify_end().pb(px(8.)).child(bar))
}

/// 按了找字的鍵：⌘F 打開（選著的字先填進去）；還沒開就按 ⌘G 也是打開，找上次那個字
pub(crate) fn on_key(
    key: Key,
    bar: &mut Option<Entity<FindBar>>,
    at: (&Tall, &ScrollHandle),
    back: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    match key {
        Key::Close if !at.0.finding() => return false,
        Key::Close => at.0.find_close(),
        Key::Step(back) if at.0.finding() => at.0.find_step(back),
        Key::Step(_) => open(bar, at, None, back, window, cx),
        Key::Open => {
            let picked = TextSelection::selected_text(window, cx).to_string();
            open(bar, at, Some(picked), back, window, cx);
        }
    }
    window.refresh();
    true
}

/// 是不是找字的鍵（Mac ⌘、Windows Ctrl）
pub(crate) fn key(ev: &KeyDownEvent, cx: &App) -> Option<Key> {
    let m = ev.keystroke.modifiers;
    if ev.keystroke.key == "escape" && !m.modified() {
        return Some(Key::Close);
    }
    if !m.secondary(cx) || m.alt {
        return None;
    }
    match ev.keystroke.key.as_str() {
        "f" if !m.shift => Some(Key::Open),
        "g" => Some(Key::Step(m.shift)),
        _ => None,
    }
}

/// 找字的鍵
pub(crate) enum Key {
    Close,
    Open,
    /// true 是上一處
    Step(bool),
}

impl FindBar {
    fn new(tall: Tall, back: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let q = cx.new(|cx| InputState::new(window, cx).placeholder("在這頁找"));
        let sub = cx.subscribe_in(&q, window, |me, q, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { shift, .. } => me.step(*shift, window),
            InputEvent::Change => {
                me.tall.find(&q.read(cx).value(), 0);
                window.refresh();
            }
            _ => {}
        });
        FindBar {
            q,
            _sub: sub,
            tall,
            back,
        }
    }

    fn step(&self, back: bool, window: &mut Window) {
        self.tall.find_step(back);
        window.refresh();
    }

    fn close(&self, window: &mut Window, cx: &mut App) {
        self.tall.find_close();
        window.focus(&self.back, cx);
        window.refresh();
    }
}

impl Render for FindBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(window);
        let count = self.tall.find_count();
        let some = count.as_ref().is_some_and(|(_, some)| *some);
        let nav = |id: &'static str, icon, tip: &'static str| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(Icon::new(icon))
                .tooltip(tip)
                .accessibility_label(tip)
        };
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .capture_key_down(cx.listener(|me, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => me.close(window, cx),
                    // 下一處在 PressEnter 那裡走過了；放過去的話，全選著的字會被換行蓋掉
                    "enter" => {}
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div().w(px(200.)).child(
                    Input::new(&self.q)
                        .small()
                        .h(px(30.))
                        .prefix(Icon::new(IconName::Search).small()),
                ),
            )
            .child(
                div()
                    .min_w(px(64.))
                    .px(px(4.))
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .text_center()
                    .whitespace_nowrap()
                    .children(count.map(|(s, _)| s)),
            )
            .child(
                nav("find-prev", IconName::ChevronUp, "上一處（Shift+Enter）")
                    .disabled(!some)
                    .on_click(cx.listener(|me, _, window, _| me.step(true, window))),
            )
            .child(
                nav("find-next", IconName::ChevronDown, "下一處（Enter）")
                    .disabled(!some)
                    .on_click(cx.listener(|me, _, window, _| me.step(false, window))),
            )
            .child(
                nav("find-close", IconName::Close, "關掉（Esc）")
                    .on_click(cx.listener(|me, _, window, cx| me.close(window, cx))),
            )
    }
}
