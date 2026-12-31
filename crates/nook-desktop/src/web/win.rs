//! Windows：wry 的 WebView2 當 gpui 視窗（HWND）的子視窗。照 herdr-app 的 src/web/win.rs：
//!
//! - wry 等 WebView2 建好時會自己跑這條執行緒的訊息迴圈，在畫面流程（或 `cx.update`）裡建會讓
//!   gpui 在忙的時候又跑它的 task（panic）。所以交給一個 task，在外面只用 HWND 建，建好再 refresh。
//! - 頁面在 WebView2 是 `https://nook.localhost/`（wry 的變通，`with_https_scheme`；為什麼是 localhost 見 `super::PAGE`）；
//!   協定 handler 收到的網址 wry 會換回 `nook://localhost/`，導覽和訊息看到的是 https 那個（`super::PAGE`）。
//! - gpui 0.3.0 的 DirectComposition 不是 topmost（`CreateTargetForHwnd(hwnd, false)`），
//!   子視窗會蓋在 gpui 畫的東西上面，頁面看得到。
//! - wry 的 navigation handler 只管主框架（NavigationStarting）；子框架另外掛 FrameNavigationStarting，
//!   一樣走 `nav_check(url, false)`：只准 EPUB 書頁的 about:srcdoc（frame-src 之外多一層，資安審查 fc32e1f）。
//! - 資料（WebView2 的 user data）放 `%LOCALAPPDATA%\Nook\WebView2`，不放執行檔旁邊（安裝時會被換掉）。
//!   播放器頁放 `WebView2-player`：它多了自動播放的瀏覽器參數，同一個資料夾的 WebView2 參數要一樣，不然建不起來。
//!   熱門影片頁放 `WebView2-video`，而且是 InPrivate：YouTube 的 storage 不寫磁碟，跟閱讀器分開（#534 資安審查意見 ⑤）。

use std::num::NonZeroIsize;
use std::path::PathBuf;

use gpui_kit::{App, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2NavigationStartingEventArgs, ICoreWebView2NavigationStartingEventArgs3,
    COREWEBVIEW2_NAVIGATION_KIND, COREWEBVIEW2_NAVIGATION_KIND_BACK_OR_FORWARD,
    COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
};
use webview2_com::{
    take_pwstr, FocusChangedEventHandler, NavigationStartingEventHandler, ProcessFailedEventHandler,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_core::{Interface, BOOL, PWSTR};
use wry::{WebContext, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

pub fn open_later(slot: super::Slot, kind: super::Kind, window: &mut Window, cx: &mut App) {
    let here = match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd,
        _ => {
            return super::opened(&slot, kind, Err("拿不到視窗的 HWND".into()));
        }
    };
    window
        .spawn(cx, async move |cx| {
            super::opened(&slot, kind, build(here, kind));
            let _ = cx.update(|window, _| window.refresh());
        })
        .detach();
}

/// 鍵盤在網頁裡，就還給 gpui 的視窗（已經在那裡時系統什麼都不做）
pub fn keys_back(window: &Window) {
    if let Ok(RawWindowHandle::Win32(h)) =
        HasWindowHandle::window_handle(window).map(|h| h.as_raw())
    {
        // SAFETY: 視窗還在（借著 `window`），handle 有效
        if let Err(e) = unsafe { SetFocus(Some(HWND(h.hwnd.get() as *mut _))) } {
            eprintln!("nook: 鍵盤拿不回來：{e}");
        }
    }
}

/// 滑鼠側鍵、手勢的上一頁／下一頁：會退到空白的閱讀器、甚至上一本書，一律不要（#692）。
/// 舊的 WebView2 沒有這個介面，分不出來就照常走
fn back_forward(args: &ICoreWebView2NavigationStartingEventArgs) -> bool {
    let mut kind = COREWEBVIEW2_NAVIGATION_KIND::default();
    args.cast::<ICoreWebView2NavigationStartingEventArgs3>()
        .is_ok_and(|a| unsafe { a.NavigationKind(&mut kind) }.is_ok())
        && kind == COREWEBVIEW2_NAVIGATION_KIND_BACK_OR_FORWARD
}

fn build(hwnd: NonZeroIsize, kind: super::Kind) -> Result<super::Page, String> {
    // 頁面是這個視窗的子視窗，跟著視窗走；視窗在，handle 就有效
    let parent =
        unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))) };
    // 沒有 LOCALAPPDATA 就不開頁面，不退到 temp（別的使用者、清理程式碰得到）
    let base = std::env::var_os("LOCALAPPDATA").ok_or("沒有 LOCALAPPDATA，不建頁面資料夾")?;
    let dir = match kind {
        super::Kind::Reader => "WebView2",
        super::Kind::Player => "WebView2-player",
        // 影片頁是 InPrivate（configure 的 with_incognito），這個資料夾只放瀏覽器自己的東西
        super::Kind::Video => "WebView2-video",
        super::Kind::Anim => "WebView2-anim",
    };
    let mut context = WebContext::new(Some(PathBuf::from(base).join("Nook").join(dir)));
    let web = super::configure(WebViewBuilder::new_with_web_context(&mut context), kind)
        .with_https_scheme(true)
        // 瀏覽器自己的快捷鍵（重新整理、尋找、縮放）不要
        .with_browser_accelerator_keys(false)
        .build_as_child(&parent)
        .map_err(|e| e.to_string())?;
    let mut token = 0i64;
    // 掛不上就不開頁面：少了子框架這層不放行
    unsafe {
        web.webview().add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                // 讀不到網址就擋（審查 f54d523）
                let ok = args.Uri(&mut uri).is_ok()
                    && super::nav_check(&take_pwstr(uri), false, kind)
                    && !back_forward(&args);
                args.SetCancel(!ok)?;
                Ok(())
            })),
            &mut token,
        )
    }
    .map_err(|e| format!("掛不上子框架的導覽檢查：{e}"))?;
    // 畫頁面的程序死了，頁面重載就好；整個瀏覽器程序死了，網頁框要重建。掛不上只是當掉時沒有提示
    let mut token = 0i64;
    let hung = unsafe {
        web.webview().add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let mut what = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                if let Some(args) = args {
                    args.ProcessFailedKind(&mut what)?;
                }
                if what == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                    super::gone(kind, false);
                } else if what == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                    super::gone(kind, true);
                }
                Ok(())
            })),
            &mut token,
        )
    };
    if let Err(e) = hung {
        eprintln!("nook: 頁面當掉時不會知道：{e}");
    }
    // 鍵盤進了這一頁
    let mut token = 0i64;
    let heard = FocusChangedEventHandler::create(Box::new(|_, _| {
        let _ = super::pressed_chan().0.try_send(());
        Ok(())
    }));
    if let Err(e) = unsafe { web.controller().add_GotFocus(&heard, &mut token) } {
        eprintln!("nook: 按進頁面時不會知道：{e}");
    }
    // 主框架的網址 wry 已經擋（它先掛、先跑，這裡再取消不會被蓋掉）；這裡擋上一頁／下一頁，
    // 閱讀器再看是不是使用者按的連結（報告的交給系統瀏覽器）
    let mut token = 0i64;
    let hung = unsafe {
        web.webview().add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |page, args| {
                let (Some(page), Some(args)) = (page, args) else {
                    return Ok(());
                };
                if back_forward(&args) {
                    return args.SetCancel(true);
                }
                let mut by_user = BOOL::default();
                args.IsUserInitiated(&mut by_user)?;
                if kind == super::Kind::Reader && by_user.as_bool() {
                    let (mut uri, mut from) = (PWSTR::null(), PWSTR::null());
                    args.Uri(&mut uri)?;
                    let uri = take_pwstr(uri);
                    page.Source(&mut from)?;
                    super::clicked(&take_pwstr(from), &uri, kind);
                }
                Ok(())
            })),
            &mut token,
        )
    };
    if let Err(e) = hung {
        eprintln!("nook: 滑鼠側鍵會退掉這頁、報告的連結按了不會開：{e}");
    }
    Ok(super::Page {
        web,
        zoom: std::cell::Cell::new(1.),
        dark: std::cell::Cell::new(None),
        _context: context,
    })
}
