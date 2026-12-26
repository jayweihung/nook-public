//! Mac：wry 的 WKWebView 當 gpui 那個 NSView 的子 view。
//! WKWebView 建立時不跑訊息迴圈，所以可以在畫面流程裡直接建（Windows 不行，見 win.rs）。
//!
//! 導覽改用自己的 WKNavigationDelegate：wry 的 navigation handler 只給網址，分不出主框架、子框架，
//! 這裡用 `WKNavigationAction.targetFrame.isMainFrame` 分開判斷（about:srcdoc 只准子框架）。
//! wry 的 delegate 只多做下載、頁面載入事件、evaluate_script 排隊；排隊要它的 delegate 才放行，
//! 換掉之後 `evaluate_script` 永遠送不出去，所以 JS 用 [`eval`] 直接叫 WKWebView。

use std::ptr::NonNull;

use gpui_kit::Window;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSView, NSWindow};
use objc2_foundation::NSObjectProtocol;
use objc2_web_kit::{
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationType, WKWebView,
};
use wry::WebViewExtMacOS;

pub fn build(window: &Window, kind: super::Kind) -> Result<super::Page, String> {
    let web = super::configure(wry::WebViewBuilder::new(), kind)
        .build_as_child(window)
        .map_err(|e| e.to_string())?;
    let mtm = MainThreadMarker::new().ok_or("不在主執行緒")?;
    let nav = NavDelegate::alloc(mtm).set_ivars(kind);
    let nav: Retained<NavDelegate> = unsafe { msg_send![super(nav), init] };
    // wry 建好時才開始載第一頁，決定導覽是之後的事件，所以第一頁也會問到這個 delegate。
    // navigationDelegate 是 weak，delegate 跟著 Page 留著。
    unsafe {
        web.webview()
            .setNavigationDelegate(Some(ProtocolObject::from_ref(&*nav)))
    };
    if kind == super::Kind::Video {
        load_video(&web)?;
    }
    let keys = (kind == super::Kind::Reader)
        .then(|| Keys::new(web.webview().into_super(), mtm))
        .flatten();
    Ok(super::Page {
        web,
        zoom: std::cell::Cell::new(1.),
        _nav: nav,
        _keys: keys,
    })
}

/// 鍵盤上 E 那一顆（看位置不看字：開著注音時字是「ㄍ」）
const KEY_E: u16 = 14;

/// EPUB 選字後鍵盤在書頁的 iframe 裡，WKWebView 不跑那裡的 listener，reader.js 收不到 E。
/// 這裡看到 E、鍵盤又在書上，就叫 reader.js 的 `explain`：工具列沒開、正在打字時它什麼都不做。
/// PDF 頁 reader.js 自己先收到、工具列已經收了，不會送兩次。按鍵照樣往下傳
pub struct Keys(Retained<AnyObject>);

impl Keys {
    fn new(web: Retained<WKWebView>, mtm: MainThreadMarker) -> Option<Self> {
        let seen = block2::RcBlock::new(move |e: NonNull<NSEvent>| {
            // SAFETY: AppKit 給的事件，這次呼叫裡都有效
            let key = unsafe { e.as_ref() };
            let mods = NSEventModifierFlags::Command
                | NSEventModifierFlags::Control
                | NSEventModifierFlags::Option;
            if key.keyCode() == KEY_E
                && !key.isARepeat()
                && !key.modifierFlags().intersects(mods)
                && key.window(mtm).is_some_and(|w| typing_in(&w, &web))
            {
                run(
                    &web,
                    "window.nook && window.nook.explain && window.nook.explain()",
                );
            }
            e.as_ptr()
        });
        // SAFETY: 回的就是收到的那個事件
        unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &seen)
        }
        .map(Self)
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        // SAFETY: 就是 addLocalMonitor 給的那個
        unsafe { NSEvent::removeMonitor(&self.0) };
    }
}

/// 鍵盤現在在不在這個 webview 裡
fn typing_in(window: &NSWindow, web: &WKWebView) -> bool {
    window
        .firstResponder()
        .and_then(|r| r.downcast::<NSView>().ok())
        .is_some_and(|v| v.isDescendantOf(web))
}

/// 影片頁：HTML 由 App 組好，掛在 https 的 base URL（YouTube 才認得出 App，見 mod.rs 的 VIDEO_PAGE）
fn load_video(web: &wry::WebView) -> Result<(), String> {
    use objc2_foundation::{NSString, NSURL};
    let html = super::video_html().ok_or("沒有要播的影片")?;
    let base =
        NSURL::URLWithString(&NSString::from_str(super::VIDEO_PAGE.0)).ok_or("base URL 不合法")?;
    unsafe {
        web.webview()
            .loadHTMLString_baseURL(&NSString::from_str(&html), Some(&base))
    };
    Ok(())
}

/// 直接叫 WKWebView 跑 JS（不走 wry 的排隊，見檔頭）。只在頁面送 ready 之後叫，頁面已經載好
pub fn eval(web: &wry::WebView, js: &str) {
    run(&web.webview(), js);
}

fn run(web: &WKWebView, js: &str) {
    unsafe {
        web.evaluateJavaScript_completionHandler(&objc2_foundation::NSString::from_str(js), None)
    };
}

define_class!(
    // SAFETY: NSObject 沒有子類別的要求，沒有 Drop
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = super::Kind]
    pub struct NavDelegate;

    unsafe impl NSObjectProtocol for NavDelegate {}

    unsafe impl WKNavigationDelegate for NavDelegate {
        /// 沒接的話 WebKit 會自己重載原本的網址：書跳回剛打開的那頁、還把那頁存成讀到哪；播放器變成沒有音檔
        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn gone(&self, _: &WKWebView) {
            super::gone(*self.ivars(), false);
        }

        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            web: &WKWebView,
            action: &WKNavigationAction,
            handler: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let url = unsafe { action.request() }
                .URL()
                .and_then(|u| u.absoluteString())
                .map(|u| u.to_string())
                .unwrap_or_default();
            let kind = *self.ivars();
            // 沒有 targetFrame 是開新視窗（target=_blank）：一律擋，影片頁的交給 App 用瀏覽器開（#534 審查意見 ④）
            let Some(frame) = (unsafe { action.targetFrame() }) else {
                super::new_window(&url, kind);
                handler.call((WKNavigationActionPolicy::Cancel,));
                return;
            };
            let main = unsafe { frame.isMainFrame() };
            // 滑鼠側鍵（wry 會叫 history.back()）：會退到空白的閱讀器、甚至上一本書，一律不要（#692）
            if unsafe { action.navigationType() } == WKNavigationType::BackForward {
                handler.call((WKNavigationActionPolicy::Cancel,));
                return;
            }
            // 影片頁的 base URL 不是真網站：重新載入會真的去網路要，擋掉（資安審查 72eb73a ②）
            if kind == super::Kind::Video
                && main
                && unsafe { action.navigationType() } == WKNavigationType::Reload
            {
                eprintln!("nook: 擋下影片頁重新載入");
                handler.call((WKNavigationActionPolicy::Cancel,));
                return;
            }
            if main && unsafe { action.navigationType() } == WKNavigationType::LinkActivated {
                let from = unsafe { web.URL() }
                    .and_then(|u| u.absoluteString())
                    .map(|u| u.to_string())
                    .unwrap_or_default();
                super::clicked(&from, &url, kind);
            }
            let ok = super::nav_check(&url, main, kind);
            handler.call((if ok {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }
    }
);
