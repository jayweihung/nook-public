//! 別的 App 現在有沒有在用麥克風（開會、通話、錄音）。有就不自己開始聽（#1260）：
//! 會議的聲音會被當成他說的送出去。只看有沒有，不看是誰、不存。

pub fn others_listening() -> bool {
    // 閘門跑「開會中」用：有這個檔就算。正式版不認
    #[cfg(debug_assertions)]
    if std::env::var_os("NOOK_MEETING").is_some_and(|f| std::path::Path::new(&f).exists()) {
        return true;
    }
    system()
}

/// Mac：問 CoreAudio 哪些程式正在收音，扣掉自己（14.2 起才有這份清單，更舊的查不到，當作沒有）
#[cfg(target_os = "macos")]
fn system() -> bool {
    use std::ptr::{null, NonNull};

    use objc2_core_audio::*;
    use objc2_core_foundation::{CFRetained, CFString};

    let at = |what| AudioObjectPropertyAddress {
        mSelector: what,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let get = |of: AudioObjectID, what| -> Option<u32> {
        let (mut at, mut size, mut v) = (at(what), 4u32, 0u32);
        // SAFETY: 都是這一層的變數，讀的是 4 個 byte 的值
        let r = unsafe {
            AudioObjectGetPropertyData(
                of,
                NonNull::from(&mut at),
                0,
                null(),
                NonNull::from(&mut size),
                NonNull::from(&mut v).cast(),
            )
        };
        (r == 0).then_some(v)
    };
    let name = |of: AudioObjectID| -> Option<String> {
        let mut at = at(kAudioProcessPropertyBundleID);
        let mut size = size_of::<*const CFString>() as u32;
        let mut v: *const CFString = null();
        // SAFETY: 同上，讀的是一個指標；成功時那個字串歸這裡放掉
        let r = unsafe {
            AudioObjectGetPropertyData(
                of,
                NonNull::from(&mut at),
                0,
                null(),
                NonNull::from(&mut size),
                NonNull::from(&mut v).cast(),
            )
        };
        let v = NonNull::new(v.cast_mut()).filter(|_| r == 0)?;
        // SAFETY: 系統給的時候已經加過一次，這裡接手
        Some(unsafe { CFRetained::from_raw(v) }.to_string())
    };
    let system = kAudioObjectSystemObject as AudioObjectID;
    let (mut list, mut size) = (at(kAudioHardwarePropertyProcessObjectList), 0u32);
    // SAFETY: 同上，只問要多大
    let r = unsafe {
        AudioObjectGetPropertyDataSize(
            system,
            NonNull::from(&mut list),
            0,
            null(),
            NonNull::from(&mut size),
        )
    };
    if r != 0 || size == 0 {
        return false;
    }
    let mut all = vec![0 as AudioObjectID; size as usize / 4];
    // SAFETY: `all` 有 `size` 個 byte；中間少了幾個，系統會把 `size` 改小
    let r = unsafe {
        AudioObjectGetPropertyData(
            system,
            NonNull::from(&mut list),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut all[0]).cast(),
        )
    };
    if r != 0 {
        return false;
    }
    all.truncate(size as usize / 4);
    // 等人喊「嘿 Siri」的那個系統程式：不是在開會，也不算
    let siri = |p| name(p).is_some_and(|n| n == "com.apple.CoreSpeech");
    let me = std::process::id();
    all.into_iter().any(|p| {
        get(p, kAudioProcessPropertyIsRunningInput) == Some(1)
            && get(p, kAudioProcessPropertyPID).is_some_and(|pid| pid != me)
            && !siri(p)
    })
}

/// Windows：系統記著每個程式最後一次用麥克風的起訖（工作列的麥克風圖示也看這個），還沒寫結束的就是正在用
#[cfg(windows)]
fn system() -> bool {
    use windows_registry::CURRENT_USER;

    const AT: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
    let me = std::env::current_exe().unwrap_or_default();
    let me = me.to_string_lossy().replace('\\', "#");
    [AT.to_owned(), format!(r"{AT}\NonPackaged")]
        .iter()
        .filter_map(|at| CURRENT_USER.open(at).ok())
        .any(|k| {
            let Ok(apps) = k.keys() else { return false };
            apps.filter(|app| !app.eq_ignore_ascii_case(&me))
                .filter_map(|app| k.open(app).ok())
                .any(|app| {
                    app.get_u64("LastUsedTimeStart").is_ok_and(|t| t > 0)
                        && app.get_u64("LastUsedTimeStop").is_ok_and(|t| t == 0)
                })
        })
}

/// Linux 電腦版沒有麥克風
#[cfg(not(any(target_os = "macos", windows)))]
fn system() -> bool {
    false
}

#[cfg(test)]
mod tests {
    // 看現在這台有沒有別的程式在收音：--nocapture 印出來，開著會議軟體時對一次
    #[test]
    fn asks_the_system() {
        println!("別的 App 在用麥克風：{}", super::others_listening());
    }
}
