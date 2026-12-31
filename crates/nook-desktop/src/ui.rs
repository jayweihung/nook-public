//! 各頁共用的樣子：卡片、分頁鈕和放它的凹槽、篩選鈕、小標題、空狀態。顏色只從 [`Tokens`] 拿。
//!
//! 排版照這幾條（#559）：
//! - 間距是 4 的倍數；同一組裡 8、組和組之間 24。
//! - 不用框線圍東西：卡片靠底色和很淡的影子浮起來，一列一列的靠間距；分隔線只用在同一張卡的列和列之間。
//! - 圓角只有四種：卡片 12（[`CARD_R`]）、一列和鈕 8（[`R`]）、它們裡面的 6（[`R_IN`]）、膠囊。更小的只給線條和標記。
//! - 等內容時畫出它的樣子（[`bone`]），不要一行「讀取中」；換頁淡入（[`enter`]），動的只有這兩種。
//! - 主色只給主要的那顆鈕、選到的、讀到哪那條線。豐富的顏色留給封面、縮圖和人物。
//! - 字重 400、500，頁名和小標題 600；小字 12 以上。

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode};
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{Icon, IconName, Selectable, Sizable};
use gpui_kit::{
    div, ease_out_quint, hsla, point, prelude::*, relative, rgb, rgba, Anchor, Animation,
    AnimationExt, App, BoxShadow, ClickEvent, Div, ElementId, FontWeight, Hsla, Rgba, SharedString,
    Stateful, StyledText, Window,
};

use crate::theme::{px, tx, Tokens};

pub use nook_draw::shape::{CARD_R, R, R_IN};

/// 淡淡的一層色（選到的底、標籤底）
pub fn tint(c: u32, a: u8) -> Rgba {
    rgba((c << 8) | a as u32)
}

/// 小視窗後面那層暗的底，點它就關。擋住滑鼠：點旁邊關掉時不會按到後面的書，滾輪也不會捲到後面。
/// 在視窗裡選字、滑到外面才放開不算點旁邊，不然字還沒複製視窗就不見了
pub fn scrim(
    id: &'static str,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .bg(gpui_kit::black().opacity(0.3))
        .on_click(move |e, window, cx| {
            let dragged = matches!(e, ClickEvent::Mouse(m)
                if (m.up.position - m.down.position).magnitude() > 6.);
            if !dragged {
                close(e, window, cx);
            }
        })
}

/// 卡片：沒有框線。淺色靠一圈很淡的邊和影子浮起來，深色靠底色亮一階
pub fn card(t: &Tokens) -> Div {
    let d = div().rounded(px(CARD_R)).bg(rgb(t.card));
    if t.dark {
        return d;
    }
    d.shadow(hairline(t))
}

/// 淺色卡片外面那圈很淡的邊和影子
pub fn hairline(t: &Tokens) -> Vec<BoxShadow> {
    let fg = |a: f32| Hsla::from(rgb(t.fg)).opacity(a);
    vec![
        BoxShadow::new(px(0.), px(0.), fg(0.07)).spread_radius(px(1.)),
        BoxShadow::new(px(0.), px(1.), fg(0.05)).blur_radius(px(3.)),
    ]
}

/// 滑到可以按的卡片上
pub fn card_hover(t: &Tokens) -> Vec<BoxShadow> {
    let c = if t.dark {
        hsla(0., 0., 0., 0.45)
    } else {
        Hsla::from(rgb(t.fg)).opacity(0.14)
    };
    vec![BoxShadow {
        color: c,
        offset: point(px(0.), px(4.)),
        blur_radius: px(16.),
        spread_radius: px(0.),
        inset: false,
    }]
}

/// 放一排分頁鈕的凹槽
pub fn well(t: &Tokens) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(R))
        .bg(rgb(t.hover))
}

/// 凹槽裡的一顆：選到的浮起來
pub fn tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    t: &Tokens,
) -> Button {
    let b = Button::new(id)
        .ghost()
        .small()
        .rounded(ButtonRounded::Size(px(R_IN)))
        .h(px(24.))
        .px(px(11.))
        .label(label)
        .selected(on);
    if on {
        b.bg(rgb(if t.dark { t.sel } else { t.card }))
            .text_color(rgb(t.fg))
            .shadow_sm()
    } else {
        b.text_color(rgb(t.muted))
    }
}

/// 篩選鈕：選到的底深一階、字清楚；沒選的淡淡一層底，折到第二行也看得出是從頭排起。
/// 名字後面接一格空白和數字的，數字淡一點
pub fn chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    t: &Tokens,
) -> Button {
    let label = label.into();
    let (name, n) = match label.rsplit_once(' ') {
        Some((a, n)) if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) => {
            (a.to_owned(), Some(n.to_owned()))
        }
        _ => (label.to_string(), None),
    };
    let b = Button::new(id)
        .ghost()
        .xsmall()
        .rounded(ButtonRounded::Size(px(14.)))
        .h(px(28.))
        .px(px(12.))
        .accessibility_label(label)
        .selected(on)
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(4.))
                .text_size(tx(12.))
                .child(name)
                .children(n.map(|n| div().text_size(tx(11.)).opacity(0.7).child(n))),
        );
    if on {
        b.bg(rgb(t.sel)).text_color(rgb(t.fg))
    } else {
        b.bg(tint(t.hover, 0x99)).text_color(rgb(t.muted))
    }
}

/// 輸入框有焦點：單一個字母的快捷鍵不算，字照打
pub fn typing(window: &Window) -> bool {
    window.context_stack().iter().any(|c| c.contains("Input"))
}

/// 鈕上寫的快捷鍵
pub fn key(k: &'static str, t: &Tokens) -> Div {
    div()
        .flex_none()
        .px(px(4.))
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(t.line))
        .text_size(tx(11.))
        .text_color(rgb(t.muted))
        .child(k)
}

/// 一段的小標題
pub fn heading(s: impl Into<SharedString>) -> Div {
    div()
        .text_size(tx(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(s.into())
}

/// 一排篩選：左邊固定寬的名字，右邊的鈕可以換行
pub fn filters(name: &'static str, name_w: f32, t: &Tokens) -> Div {
    div().flex().items_start().child(
        div()
            .w(px(name_w))
            .h(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .text_size(tx(12.))
            .text_color(rgb(t.muted))
            .child(name),
    )
}

/// [`filters`] 右邊放鈕的那塊
pub fn wrap() -> Div {
    div().flex_1().min_w_0().flex().flex_wrap().gap(px(4.))
}

/// 沒東西、拿不到：圖示、一句話、（可以做什麼）；要按鈕就接著 `.child(…)`
pub fn empty(
    icon: Lucide,
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    t: &Tokens,
) -> Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .py(px(64.))
        .child(
            div()
                .size(px(56.))
                .mb(px(8.))
                .rounded_full()
                .bg(rgb(t.hover))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(t.muted))
                .child(Icon::new(icon).size(px(24.))),
        )
        .child(
            div()
                .text_size(tx(15.))
                .font_weight(FontWeight::MEDIUM)
                .child(title.into()),
        )
        .children(hint.map(|h| {
            div()
                .max_w(px(420.))
                .text_center()
                .text_size(tx(13.))
                .text_color(rgb(t.muted))
                .child(h)
        }))
}

/// 等內容時的一塊灰：慢慢一明一暗（系統關掉動畫就不動）
pub fn bone() -> Skeleton {
    Skeleton::new().rounded(px(R_IN))
}

/// 點了用瀏覽器開網站的字
pub fn site(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    url: impl Into<String>,
) -> Button {
    let url = url.into();
    Button::new(id)
        .ghost()
        .small()
        .label(name)
        .icon(IconName::ExternalLink)
        .on_click(move |_, _, cx| cx.open_url(&url))
}

/// 等回答的那一行字：光慢慢掃過去，看得出還在處理（系統關掉動畫就不動）。`id` 固定，秒數變了不會重來
pub fn waiting(id: impl Into<ElementId>, line: String, t: &Tokens) -> Div {
    div()
        .text_size(tx(14.))
        .text_color(rgb(t.muted))
        .child(ShimmerText::new(line).id(id))
}

/// 等一段字：幾行長短不一的灰
pub fn bones(lines: usize) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .children((0..lines).map(|i| bone().h(px(12.)).w(relative([0.7, 0.9, 0.5][i % 3]))))
}

/// 等一格一格的卡片：`cols` 欄、`n` 張、每張 `h` 高
pub fn bone_cards(cols: u16, n: usize, h: f32) -> Div {
    (div().grid().grid_cols(cols).gap(px(12.)))
        .children((0..n).map(|_| bone().h(px(h)).rounded(px(CARD_R))))
}

/// 換到這一頁時淡入（系統關掉動畫就直接出現）。`id` 一頁一個：同一頁重畫不會再淡一次
pub fn enter(id: impl Into<ElementId>, page: impl IntoElement) -> impl IntoElement {
    (div().flex_1().min_h_0().flex().flex_col().child(page)).with_animation(
        id,
        Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
        |d, k| d.opacity(k),
    )
}

/// 可以按的一列：沒有框，滑到才墊一層底。放它的清單往左右各讓 12，字才跟標題對齊
pub fn row(id: impl Into<ElementId>, t: &Tokens) -> Stateful<Div> {
    let hover = rgb(t.hover);
    div()
        .id(id)
        .flex_none()
        .p(px(12.))
        .rounded(px(R))
        .hover(move |s| s.bg(hover))
}

/// 一列的動作：平常淡淡的（鍵盤走過來還看得到），滑到 `group` 那一列才清楚
pub fn actions(group: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .opacity(0.5)
        .group_hover(group, |s| s.opacity(1.))
}

/// 小圓點：來源、狀態
pub fn dot(c: u32) -> Div {
    div().flex_none().size(px(7.)).rounded_full().bg(rgb(c))
}

/// 提示的外框：一條或好幾條 [`note`] 放一組
pub fn notes(t: &Tokens) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .self_start()
        .max_w_full()
        .py(px(4.))
        .rounded(px(R))
        .bg(rgb(t.hover))
}

/// 一條提示：小圖示、一句話；關閉鈕接著 `.child(…)`
pub fn note(icon: impl Into<Icon>, color: u32, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .pl(px(12.))
        .pr(px(6.))
        .py(px(4.))
        .text_size(tx(13.))
        .child(icon.into().size(px(15.)).flex_none().text_color(rgb(color)))
        .child(div().flex_1().min_w_0().child(text.into()))
}

/// 名字第一個字的小圓章（老師、線的頭像）；同一個名字永遠同一色（圖表那六色輪流）
pub fn seal(name: &str, size: f32, t: &Tokens) -> Div {
    let h = name.bytes().fold(2_166_136_261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16_777_619)
    });
    let c = [
        t.series1, t.series2, t.series3, t.series4, t.series5, t.series6,
    ][h as usize % 6];
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(tint(c, 0x30))
        .text_size(tx(size * 0.48))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(t.fg))
        .children(name.chars().next().map(|c| c.to_string()))
}

/// 長段文字切到 `lines` 行、補「…」；`line` 是一行放幾個中文字（還沒量到寬度就給 0 以下，不切）。
/// gpui 的 line_clamp 用主字型量中文，量得太窄，「…」會畫到框外，所以先自己切
pub fn clip(s: &str, line: f32, lines: u8) -> String {
    // 每行折行時最多空一兩個字，最後留一個給「…」
    let room = (line - 1.5) * f32::from(lines) - 1.;
    let mut used = 0.;
    let end = s.char_indices().find(|&(_, c)| {
        used += match c {
            ' ' => 0.3,
            c if c.is_ascii() => 0.58,
            _ => 1.,
        };
        used > room
    });
    match end {
        Some((i, _)) if room > 0. => format!("{}…", s[..i].trim_end()),
        _ => s.to_owned(),
    }
}

/// [`clip`] 切過的一段字：反白到「…」時貼出整段
pub fn clipped(s: &str, line: f32, lines: u8) -> StyledText {
    StyledText::new(clip(s, line, lines)).copy_as(s.to_owned())
}

/// 搜尋結果的兩行摘要；`width` 是清單多寬（[`crate::media::width_probe`] 量的），一列最寬 `max`
pub fn hit_snippet(s: &str, width: f32, max: f32, t: &Tokens) -> Div {
    let line = (width.min(max) - 24.) / crate::theme::unpx(tx(13.));
    div()
        .pt(px(4.))
        .text_size(tx(13.))
        .line_height(tx(21.))
        .text_color(rgb(t.muted))
        .line_clamp(2)
        .text_ellipsis()
        .child(clipped(s, line, 2))
}

/// 滑到 `group` 那張卡片上才出的鈕；鍵盤走到它時也看得到
pub fn reveal(b: Button, group: &'static str) -> Button {
    b.opacity(0.)
        .group_hover(group, |s| s.opacity(1.))
        .focus_visible(|s| s.opacity(1.))
}

/// 要注意的一行：小圖示、一句話、淡底；要按鈕就接著 `.child(…)`
pub fn alert(s: impl Into<SharedString>, t: &Tokens) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(R))
        .bg(tint(t.warn, 0x1a))
        .text_size(tx(13.))
        .child(
            Icon::new(Lucide::TriangleAlert)
                .size(px(14.))
                .flex_none()
                .text_color(rgb(t.warn)),
        )
        .child(div().flex_1().min_w_0().child(s.into()))
}

/// 排序：一顆鈕寫現在怎麼排，按了出選單（方向鍵、Enter 也能選）
pub fn sort_menu(
    id: &'static str,
    labels: Vec<impl Into<SharedString>>,
    on: usize,
    pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    t: &Tokens,
) -> impl IntoElement {
    pick_menu(
        id,
        Lucide::ArrowDownWideNarrow,
        "換排序",
        labels,
        on,
        pick,
        t,
    )
}

/// 選一個的選單鈕：鈕上寫現在選的，選項多、放不成一排時用
pub fn pick_menu(
    id: &'static str,
    icon: Lucide,
    tip: &'static str,
    labels: Vec<impl Into<SharedString>>,
    on: usize,
    pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    t: &Tokens,
) -> impl IntoElement {
    let pick = Rc::new(pick);
    let labels: Vec<SharedString> = labels.into_iter().map(Into::into).collect();
    Button::new(id)
        .ghost()
        .small()
        .icon(icon)
        .label(labels.get(on).cloned().unwrap_or_default())
        .dropdown_caret(true)
        .tooltip(tip)
        .text_color(rgb(t.muted))
        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
            for (i, label) in labels.iter().enumerate() {
                let pick = pick.clone();
                menu = menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(i == on)
                        .on_click(move |_, window, cx| pick(i, window, cx)),
                );
            }
            menu
        })
}

/// 捲動區右邊加一條一直看得到、可以直接拉的捲軸；`body` 要自己填滿（`size_full`）、自己捲。
/// 捲軸畫在頁面右邊的留白，不蓋到內容
pub fn with_scrollbar<H: ScrollbarHandle + Clone>(
    id: &'static str,
    handle: &H,
    body: impl IntoElement,
) -> Div {
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .mr(px(-16.))
        .pr(px(16.))
        .child(body)
        .child(
            div().absolute().inset_0().child(
                Scrollbar::vertical(handle)
                    .id(id)
                    .mode(ScrollbarMode::Always)
                    .viewport_from_layout(),
            ),
        )
}

/// 閱讀頁的鍵盤捲動：PageDown／空白往下一頁、PageUp／Shift＋空白往上、Home／End 到頭尾。
/// gpui 的捲動區本身不接鍵盤；有接到回 true
pub fn page_keys(h: &gpui_kit::ScrollHandle, key: &str, shift: bool) -> bool {
    let view = h.bounds().size.height;
    let max = h.max_offset().y;
    let y = -h.offset().y;
    let page = (view - gpui_kit::px(48.)).max(view * 0.5);
    let to = match key {
        "pagedown" => y + page,
        "space" if !shift => y + page,
        "pageup" => y - page,
        "space" => y - page,
        "home" => gpui_kit::px(0.),
        "end" => max,
        _ => return false,
    };
    let to = to.max(gpui_kit::px(0.)).min(max);
    h.set_offset(gpui_kit::point(h.offset().x, -to));
    true
}

/// 反白時跳過的小字（字幕前面的時間、「廣告」標籤）：複製一段字幕只要句子
pub(crate) fn unpicked(s: impl Into<SharedString>) -> StyledText {
    StyledText::new(s).own_selection()
}

/// 一欄、一個小視窗各自反白：在裡面按下去拖，不會連隔壁欄的字一起選
pub(crate) fn apart(id: &'static str, e: impl IntoElement) -> impl IntoElement {
    gpui_kit::base::contain_text_selection(id, e)
}

/// 這裡按住拖是在做別的事（拉波形、播放條、旋鈕、按住說話），不要順便把旁邊的字反白
pub(crate) fn own_drag(_: &gpui_kit::MouseDownEvent, _: &mut Window, cx: &mut App) {
    gpui_kit::base::GlobalState::suppress_text_selection(cx);
}

#[cfg(test)]
mod tests {
    use super::{clip, scrim};
    use gpui_kit::{div, prelude::*, Context, Modifiers, TestAppContext, Window};

    /// 後面一本書、前面一層底，記各被點幾次
    #[derive(Default)]
    struct Two(i32, i32);
    impl Render for Two {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .id("book")
                        .size_full()
                        .on_click(cx.listener(|t, _, _, _| t.0 += 1)),
                )
                .child(scrim("s", cx.listener(|t, _, _, _| t.1 += 1)))
        }
    }

    #[gpui_kit::test]
    fn scrim_keeps_clicks_off_what_is_behind(cx: &mut TestAppContext) {
        let (v, cx) = cx.add_window_view(|_, _| Two::default());
        cx.run_until_parked();
        let at = gpui_kit::point(gpui_kit::px(20.), gpui_kit::px(20.));
        cx.simulate_click(at, Modifiers::default());
        assert_eq!(v.read_with(cx, |t, _| (t.0, t.1)), (0, 1));
        // 選字滑出來才放開：不關
        let far = gpui_kit::point(gpui_kit::px(200.), gpui_kit::px(20.));
        cx.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(far, gpui_kit::MouseButton::Left, Modifiers::default());
        assert_eq!(v.read_with(cx, |t, _| (t.0, t.1)), (0, 1));
    }

    #[test]
    fn clip_long_text() {
        let s = "字".repeat(30);
        assert_eq!(clip(&s, 11.5, 2), format!("{}…", "字".repeat(19)));
        assert_eq!(clip("短的", 11.5, 2), "短的");
        assert_eq!(clip(&s, -2., 2), s);
    }
}
