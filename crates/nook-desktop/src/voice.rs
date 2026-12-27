//! 念稿、說話鍵錄音、一直聊的麥克風都在 common-voice-cpal（跟 qt-app 同一份），這裡只接 Nook 的後端和視窗。

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub use common_voice_cpal::mic::{
    can_barge, dead_note, frame, Mic, Recorder, Seen, Talk, SOUND_SETTINGS,
};
use common_voice_cpal::mic::{devices, Devices};
pub use common_voice_cpal::Speaker;
use gpui_kit::Context;
use nook_core::api::{ApiError, Client};

/// 看耳機換了沒，多久看一次
const EARS_MS: u64 = 300;
/// 耳機拔了，沒念的寫這句
const EARS: &str = "耳機、喇叭或麥克風換了，先不念，看字就好";

/// 現在接著的麥克風和喇叭；後面的數是測試裡拔了幾次耳機（假麥克風時前面的永遠一樣）
#[derive(Clone, PartialEq)]
pub struct Ears(Devices, u32);

static UNPLUGGED: AtomicU32 = AtomicU32::new(0);

pub fn ears() -> Ears {
    Ears(devices(), UNPLUGGED.load(Ordering::Relaxed))
}

/// 測試的一步 `do:unplug`：當作耳機拔了
pub fn unplug() {
    UNPLUGGED.fetch_add(1, Ordering::Relaxed);
}

/// Nook 不在最前面、螢幕鎖著：不聽。測試的視窗不搶到前面，用檔案當麥克風時不管這條
pub fn away(cx: &gpui_kit::App) -> bool {
    (cx.active_window().is_none() || common_voice_cpal::seat::locked())
        && common_voice_cpal::mic::fake_mic().is_none()
}

/// 測試不開真的麥克風：debug build 帶 `NOOK_SILENT` 又沒給聲音檔，就不自己開始聽
pub fn no_mic() -> bool {
    cfg!(debug_assertions)
        && std::env::var_os("NOOK_SILENT").is_some()
        && common_voice_cpal::mic::fake_mic().is_none()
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

impl crate::Root {
    /// 問了還沒念、正在念的時候看著耳機：拔掉就先停，不突然從喇叭念出來（Natasha、老師、Wiki、測驗都算）
    pub(crate) fn ears_start(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            (cx.background_executor())
                .timer(Duration::from_millis(EARS_MS))
                .await;
            if this.update(cx, |r, cx| r.ears_check(cx)).is_err() {
                return;
            }
        })
        .detach();
    }

    /// 要念之前也看一次。停過一次就認新的那副，之後問的、自己按的照常念
    pub(crate) fn ears_check(&mut self, cx: &mut Context<Self>) {
        let her = self.natasha_sounds();
        let teacher = self.teacher_sounds();
        let pages = [&self.wiki.speaker, &self.media.study.speaker];
        let page = (pages.into_iter().flatten()).any(Speaker::speaking);
        if !(her || teacher || page) {
            self.ears = None;
            return;
        }
        let now = ears();
        if self.ears.replace(now.clone()).is_none_or(|was| was == now) {
            return;
        }
        for s in pages.into_iter().flatten() {
            s.stop();
        }
        if her {
            self.natasha_unread(EARS);
        }
        if teacher {
            self.lecture_hold(cx);
            // 拔耳機停的：等他按才講，不會突然從喇叭出聲
            self.lecture_stay();
            self.hand_unread();
            if let Some(s) = self.classroom.seat.as_mut() {
                s.hand.note.get_or_insert_with(|| EARS.into());
            }
        }
        cx.notify();
    }
}
