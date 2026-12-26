//! 外觀：顏色、字大小、縮放（色票和設定在 nook-core 的 look）。
//! 整個畫面的尺寸都過這裡的 [`px`]、字過 [`tx`]，改縮放就一起變；元件庫的尺寸跟著 rem（主題的 font.size）。

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::{Theme, ThemeConfig};
use gpui_kit::{App, Pixels, Window, WindowAppearance};
use nook_core::look::{Look, Mode};
pub use nook_core::look::{Theme as Palette, Tokens};

/// 縮放、字大小的倍率（f32 的 bits）；畫每一塊都要讀，不上鎖
static ZOOM: AtomicU32 = AtomicU32::new(0x3f80_0000);
static TEXT: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// 現在套著哪組（[`apply`] 存的；網頁要用時手上沒有 window）
static NOW: Mutex<Option<&'static Palette>> = Mutex::new(None);

fn now() -> Option<&'static Tokens> {
    NOW.lock().ok()?.map(|p| &p.t)
}

#[cfg(windows)]
pub fn dark() -> Option<bool> {
    now().map(|t| t.dark)
}

/// 閱讀器頁跟著換色的那段 JS
pub fn reader_js() -> String {
    now().map(nook_core::look::reader_js).unwrap_or_default()
}

pub fn zoom() -> f32 {
    f32::from_bits(ZOOM.load(Ordering::Relaxed))
}

fn text() -> f32 {
    f32::from_bits(TEXT.load(Ordering::Relaxed))
}

/// 照縮放放大的長度
pub fn px(v: f32) -> Pixels {
    gpui_kit::px(v * zoom())
}

/// 字級：縮放再乘字大小
pub fn tx(v: f32) -> Pixels {
    px(v * text())
}

/// 量到的長度換回沒縮放的數字（[`px`] 的反過來）
pub fn unpx(v: Pixels) -> f32 {
    f32::from(v) / zoom()
}

fn file() -> Option<PathBuf> {
    let d = nook_core::cache::default_dir().ok()?;
    Some(d.parent()?.join("look.json"))
}

fn state() -> MutexGuard<'static, Look> {
    static L: OnceLock<Mutex<Look>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(file().map(|p| Look::load(&p)).unwrap_or_default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub fn look() -> Look {
    state().clone()
}

fn palette(a: WindowAppearance) -> &'static Palette {
    state().theme(matches!(
        a,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    ))
}

/// 這個視窗現在該用哪組
pub fn tokens(window: &Window) -> &'static Tokens {
    &palette(window.appearance()).t
}

/// 改設定、存檔、套上去。存不進去只是下次不記得，不擋畫面
pub fn change(edit: impl FnOnce(&mut Look), window: &mut Window, cx: &mut App) {
    {
        let mut l = state();
        edit(&mut l);
        if let Some(Err(e)) = file().map(|p| l.save(&p)) {
            eprintln!("nook: 外觀存不進去：{e}");
        }
    }
    apply(window, cx);
}

/// 記住現在在哪頁（打開時回到這裡）；沒變就不寫檔
pub fn remember(page: &str) {
    let mut l = state();
    if l.last != page {
        l.last = page.into();
        if let Some(Err(e)) = file().map(|p| l.save(&p)) {
            eprintln!("nook: 上次那頁存不進去：{e}");
        }
    }
}

/// 套到視窗外觀（標題列、選單、網頁的深淺色）和元件庫
pub fn apply(window: &Window, cx: &mut App) {
    let l = look();
    ZOOM.store((l.zoom as f32 / 100.).to_bits(), Ordering::Relaxed);
    TEXT.store(l.text.scale().to_bits(), Ordering::Relaxed);
    let (forced, a) = match l.mode {
        Mode::System => (None, window.appearance()),
        Mode::Light => (Some(WindowAppearance::Light), WindowAppearance::Light),
        Mode::Dark => (Some(WindowAppearance::Dark), WindowAppearance::Dark),
    };
    // 換回「跟系統」時 window.appearance() 還是舊的；系統的真的換過來會再叫一次（observe_window_appearance）
    cx.set_window_appearance(forced);
    let p = palette(a);
    if let Ok(mut n) = NOW.lock() {
        *n = Some(p);
    }
    let config = Rc::new(config(p));
    Theme::update(cx, |t| t.apply_config(&config));
}

/// 元件庫（按鈕、輸入框、選單、提示、捲軸）用的顏色；沒寫到的由它照這些推
fn config(p: &Palette) -> ThemeConfig {
    let t = &p.t;
    let c = |v: u32| format!("#{v:06x}");
    // 次要按鈕：深色的 hover 跟卡片幾乎同色，按鈕會看起來只是一行字，改用 sel
    let (button, button_on) = if t.dark {
        (c(t.sel), format!("{}cc", c(t.sel)))
    } else {
        (c(t.hover), c(t.sel))
    };
    let colors: std::collections::BTreeMap<&str, String> = [
        ("background", c(t.bg)),
        ("foreground", c(t.fg)),
        ("border", c(t.line)),
        ("input.border", c(t.line)),
        ("ring", c(t.accent)),
        ("caret", c(t.accent)),
        ("muted.background", c(t.hover)),
        ("muted.foreground", c(t.muted)),
        ("accent.background", c(t.hover)),
        ("accent.foreground", c(t.fg)),
        ("primary.background", c(t.accent)),
        ("primary.hover.background", format!("{}e6", c(t.accent))),
        ("primary.active.background", format!("{}cc", c(t.accent))),
        ("primary.foreground", c(t.on_accent)),
        ("secondary.background", button),
        ("secondary.hover.background", button_on.clone()),
        ("secondary.active.background", button_on),
        ("secondary.foreground", c(t.fg)),
        ("popover.background", c(t.card)),
        ("popover.foreground", c(t.fg)),
        ("link", c(t.accent)),
        ("link.hover", c(t.accent)),
        ("link.active", c(t.accent)),
        ("list.background", c(t.bg)),
        ("list.hover.background", c(t.hover)),
        ("list.active.background", c(t.sel)),
        ("list.active.border", c(t.accent)),
        ("progress.bar.background", c(t.accent)),
        ("slider.background", c(t.accent)),
        ("slider.thumb.background", c(t.card)),
        ("switch.background", c(t.sel)),
        ("selection.background", format!("{}40", c(t.accent))),
        ("scrollbar.background", format!("{}00", c(t.bg))),
        ("scrollbar.thumb.background", format!("{}66", c(t.muted))),
        (
            "scrollbar.thumb.hover.background",
            format!("{}aa", c(t.muted)),
        ),
        ("skeleton.background", c(t.hover)),
        ("title_bar.background", c(t.panel)),
        ("title_bar.border", c(t.line)),
        ("sidebar.background", c(t.panel)),
        ("sidebar.border", c(t.line)),
        ("tab.active.background", c(t.sel)),
        ("tab.active.foreground", c(t.fg)),
        ("tab.foreground", c(t.muted)),
        ("warning.background", c(t.warn)),
        ("success.background", c(t.ok)),
    ]
    .into();
    let mut config: ThemeConfig = serde_json::from_value(serde_json::json!({
        "name": p.name,
        "mode": if t.dark { "dark" } else { "light" },
        "font.size": 16. * zoom() * text(),
        "mono_font.size": 13. * zoom() * text(),
        "radius": (8. * zoom()).round() as usize,
        "radius.lg": (12. * zoom()).round() as usize,
        "colors": colors,
    }))
    .expect("主題的欄位是寫死的");
    // 程式框的底色在另一組，沒給就一直是淺色那份：深色時白底淺字看不到
    let mut code = if t.dark {
        HighlightTheme::default_dark()
    } else {
        HighlightTheme::default_light()
    }
    .style
    .clone();
    let ink = |v: u32| Some(gpui_kit::rgb(v).into());
    code.editor_background = ink(t.card);
    code.editor_foreground = ink(t.fg);
    code.editor_active_line = ink(t.hover);
    code.editor_line_number = ink(t.muted);
    code.editor_active_line_number = ink(t.fg);
    config.highlight = Some(code);
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_palette_makes_a_component_theme() {
        for p in nook_core::look::themes() {
            let c = config(p);
            assert_eq!(c.mode.is_dark(), p.t.dark, "{}", p.key);
            let code = c.highlight.unwrap();
            assert_eq!(
                code.editor_background,
                Some(gpui_kit::rgb(p.t.card).into()),
                "{}：程式框跟著深淺色",
                p.key
            );
        }
    }
}
