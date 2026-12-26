//! 念稿、說話鍵錄音、一直聊的麥克風都在 common-voice-cpal（跟 qt-app 同一份），這裡只接 Nook 的後端和視窗。

use std::sync::Arc;

pub use common_voice_cpal::mic::{
    dead_note, devices, frame, Devices, Mic, Recorder, Seen, Talk, SOUND_SETTINGS,
};
pub use common_voice_cpal::Speaker;
use nook_core::api::{ApiError, Client};

/// Nook 不在最前面、螢幕鎖著：不聽。測試的視窗不搶到前面，用檔案當麥克風時不管這條
pub fn away(cx: &gpui_kit::App) -> bool {
    (cx.active_window().is_none() || common_voice_cpal::seat::locked())
        && common_voice_cpal::mic::fake_mic().is_none()
}

/// 她在念的時候也聽，他開口就停。要先用喇叭實際放過、確定她不會被自己的聲音打斷才打開；
/// 現在只有 debug build 帶 `NOOK_BARGE` 才開
pub fn barge() -> bool {
    cfg!(debug_assertions) && std::env::var_os("NOOK_BARGE").is_some()
}

/// 念稿。測試用：debug build 帶 `NOOK_SILENT` 不開喇叭，照時間把聲音丟掉
pub fn speaker(api: Arc<Client>) -> Speaker {
    let silent = cfg!(debug_assertions) && std::env::var_os("NOOK_SILENT").is_some();
    let open = move |who: Option<&str>, text: &str| {
        api.tts_as(who, text).map_err(|e| match e {
            ApiError::Http(503) => Some("現在念不出來，看字就好".to_string()),
            ApiError::Refused(503, _) | ApiError::Http(404 | 422) => {
                Some("這位老師還沒有聲音，看字就好".to_string())
            }
            ApiError::Http(429) => Some("念太多句了，等一分鐘".to_string()),
            ApiError::Unauthorized => None,
            e => Some(format!("念不出來：{e}")),
        })
    };
    Speaker::new(Box::new(open), silent)
}
