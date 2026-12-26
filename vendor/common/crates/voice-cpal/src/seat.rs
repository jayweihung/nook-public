//! 螢幕是不是鎖著。鎖住時系統不一定跟 App 說「你不在最前面了」，一直聊不能靠那個。

use std::sync::Mutex;
use std::time::{Duration, Instant};

static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// 螢幕鎖著（Mac、Windows；其他系統一律 false）。一秒最多問系統一次，每一幀叫也沒關係
pub fn locked() -> bool {
    let mut last = crate::lock(&LAST);
    match *last {
        Some((at, l)) if at.elapsed() < Duration::from_secs(1) => l,
        _ => {
            let l = ask();
            *last = Some((Instant::now(), l));
            l
        }
    }
}

#[cfg(target_os = "macos")]
fn ask() -> bool {
    use std::ffi::{c_char, c_void};
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGSessionCopyCurrentDictionary() -> *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCString(a: *const c_void, s: *const c_char, enc: u32)
            -> *const c_void;
        fn CFDictionaryGetValue(d: *const c_void, k: *const c_void) -> *const c_void;
        fn CFEqual(a: *const c_void, b: *const c_void) -> u8;
        static kCFBooleanTrue: *const c_void;
        fn CFRelease(x: *const c_void);
    }
    const UTF8: u32 = 0x0800_0100;
    // SAFETY: Copy、Create 回來的用完各放一次；Get 回來的是字典的，字典還在才拿來比
    unsafe {
        let d = CGSessionCopyCurrentDictionary();
        if d.is_null() {
            return false; // 沒有圖形登入
        }
        let k =
            CFStringCreateWithCString(std::ptr::null(), c"CGSSessionScreenIsLocked".as_ptr(), UTF8);
        let on = !k.is_null() && {
            let v = CFDictionaryGetValue(d, k);
            CFRelease(k);
            !v.is_null() && CFEqual(v, kCFBooleanTrue) != 0
        };
        CFRelease(d);
        on
    }
}

/// 鎖住時輸入在登入那個桌面，一般程式打不開它
#[cfg(target_os = "windows")]
fn ask() -> bool {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> *mut c_void;
        fn CloseDesktop(d: *mut c_void) -> i32;
    }
    const DESKTOP_SWITCHDESKTOP: u32 = 0x100;
    // SAFETY: 打得開的馬上關掉，不留
    unsafe {
        let d = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
        if d.is_null() {
            return true;
        }
        CloseDesktop(d);
        false
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn ask() -> bool {
    false
}
