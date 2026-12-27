//! 別的 App 現在有沒有在用麥克風（開會、通話、錄音）。有就不自己開始聽（#1260）：
//! 會議的聲音會被當成他說的送出去。只看有沒有，不看是誰、不存。

pub fn others_listening() -> bool {
    // 測試「開會中」用：debug build 帶 `VOICE_MEETING=<檔>`，有這個檔就算（正式版不認）
    let fake = cfg!(debug_assertions).then(|| std::env::var_os("VOICE_MEETING"));
    fake.flatten()
        .is_some_and(|f| std::path::Path::new(&f).exists())
        || system()
}

/// 一直在收音、但不是在開會的系統程式：等人喊「嘿 Siri」的；「系統設定 › 聲音」那頁（要畫輸入音量，
/// 開著就一直收）。整個 bundle id 一樣才算
#[cfg(target_os = "macos")]
const NOT_MEETING: [&str; 2] = ["com.apple.CoreSpeech", "com.apple.Sound-Settings.extension"];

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
    let me = std::process::id();
    all.into_iter().any(|p| {
        get(p, kAudioProcessPropertyIsRunningInput) == Some(1)
            && get(p, kAudioProcessPropertyPID).is_some_and(|pid| pid != me)
            && !name(p).is_some_and(|n| NOT_MEETING.contains(&n.as_str()))
    })
}

/// Windows：問每支麥克風上有哪些程式正在收音，扣掉自己。只看現在開著的：上次當掉的程式不會一直算在用
#[cfg(windows)]
fn system() -> bool {
    use windows::core::{Interface, Result};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    let me = std::process::id();
    // SAFETY: 呼叫者那條執行緒開過 COM 的，再開一次沒有影響；拿到的都在這一層放掉
    let mics = || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let mics = all.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        (0..mics.GetCount()?)
            .map(|i| mics.Item(i))
            .collect::<Result<Vec<_>>>()
    };
    // SAFETY: 同上
    let using = |app: IAudioSessionControl| unsafe {
        Result::Ok(
            app.GetState()? == AudioSessionStateActive
                && app.cast::<IAudioSessionControl2>()?.GetProcessId()? != me,
        )
    };
    // SAFETY: 同上
    let used = |mic: &IMMDevice| unsafe {
        let apps =
            (mic.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?).GetSessionEnumerator()?;
        let n = apps.GetCount()?;
        Result::Ok((0..n).any(|i| apps.GetSession(i).and_then(using).unwrap_or(false)))
    };
    // 一個程式、一支麥克風問不到，照樣看下一個
    (mics().unwrap_or_default().iter()).any(|m| used(m).unwrap_or(false))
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
