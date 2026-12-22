//! 本機 Natasha 用這台電腦自己的聲音念（#921）：直接叫系統的語音介面，不開別的程式、不寫檔、不連網，
//! 所以別的程式看不到念的字，Nook 關掉或當掉聲音就停。聲音只用系統內建的那幾個，沒有就說沒有，不用系統預設
//! （預設可能是別人裝的、會連網的）。錯誤只寫錯誤碼。crates/nook-core/tests/local_wiki.rs 檢查這個檔。

use std::time::Duration;

/// 多久看一次念完沒
pub(crate) const EVERY: Duration = Duration::from_millis(300);
/// 這個系統有沒有做
pub(crate) const HAS: bool = cfg!(any(target_os = "macos", windows));

pub(crate) enum Now {
    Talking,
    Done,
    Failed(String),
}

#[cfg(any(target_os = "macos", windows))]
const NONE: &str = "這台電腦沒有內建的中文語音，不能念";

pub(crate) use os::Voice;

#[cfg(target_os = "macos")]
mod os {
    use std::time::{Duration, Instant};

    use nook_core::say::pick;
    use objc2::rc::Retained;
    use objc2_avf_audio::{
        AVSpeechBoundary, AVSpeechSynthesisVoice, AVSpeechSynthesizer, AVSpeechUtterance,
    };
    use objc2_foundation::NSString;

    use super::{Now, NONE};

    /// 第一次念要載入聲音，慢的電腦這麼久還沒開始才算念不出來
    const START: Duration = Duration::from_secs(5);

    /// 念一段字；丟掉就停
    pub(crate) struct Voice {
        s: Retained<AVSpeechSynthesizer>,
        began: bool,
        since: Instant,
    }

    impl Voice {
        pub(crate) fn say(text: &str) -> Result<Voice, String> {
            // SAFETY: 都在畫面的執行緒叫，參數是剛建好、還活著的物件
            unsafe {
                let all = AVSpeechSynthesisVoice::speechVoices().to_vec();
                let names: Vec<(String, String)> = (all.iter())
                    .map(|v| (v.identifier().to_string(), v.language().to_string()))
                    .collect();
                let i = pick(names.iter().map(|(a, b)| (a.as_str(), b.as_str()))).ok_or(NONE)?;
                let u = AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(text));
                u.setVoice(Some(&all[i]));
                let s = AVSpeechSynthesizer::new();
                s.speakUtterance(&u);
                Ok(Voice {
                    s,
                    began: false,
                    since: Instant::now(),
                })
            }
        }

        pub(crate) fn now(&mut self) -> Now {
            // SAFETY: 只讀狀態
            if unsafe { self.s.isSpeaking() } {
                self.began = true;
                Now::Talking
            } else if self.began {
                Now::Done
            } else if self.since.elapsed() < START {
                Now::Talking
            } else {
                Now::Failed("這台電腦念不出來".into())
            }
        }
    }

    impl Drop for Voice {
        fn drop(&mut self) {
            // SAFETY: 沒在念時叫也可以，回 false
            unsafe { self.s.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate) };
        }
    }
}

#[cfg(windows)]
mod os {
    use windows::core::{w, Result as Res, HSTRING, PCWSTR};
    use windows::Win32::Media::Speech::{
        ISpObjectToken, ISpVoice, SpObjectToken, SpVoice, SPF_ASYNC, SPF_IS_NOT_XML,
        SPF_PURGEBEFORESPEAK, SPRS_DONE, SPVOICESTATUS,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

    use super::{Now, NONE};

    /// Windows 內建的中文聲音，先台灣（Hanhan）再大陸（Huihui）。寫死：這台登記的別的聲音可能是連網的
    const VOICES: [PCWSTR; 2] = [
        w!(r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Speech\Voices\Tokens\TTS_MS_ZH-TW_HANHAN_11.0"),
        w!(r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Speech\Voices\Tokens\TTS_MS_ZH-CN_HUIHUI_11.0"),
    ];

    /// 念一段字；丟掉就停
    pub(crate) struct Voice {
        v: ISpVoice,
        began: bool,
    }

    fn bad(e: windows::core::Error) -> String {
        format!("這台電腦念不出來（{:08X}）", e.code().0)
    }

    impl Voice {
        pub(crate) fn say(text: &str) -> Result<Voice, String> {
            let token = VOICES.into_iter().find_map(|id| token(id).ok());
            start(&token.ok_or(NONE)?, text).map_err(bad)
        }

        pub(crate) fn now(&mut self) -> Now {
            let mut s = SPVOICESTATUS::default();
            // SAFETY: s 在這個函式裡一直活著；書籤不要
            if let Err(e) = unsafe { self.v.GetStatus(&mut s, std::ptr::null_mut()) } {
                return Now::Failed(bad(e));
            }
            if s.hrLastResult.is_err() {
                return Now::Failed(bad(s.hrLastResult.into()));
            }
            // 剛排進去、還沒開始時，狀態還是上一次的「念完了」
            let done = s.dwRunningState == SPRS_DONE.0 as u32;
            self.began |= !done || s.ulCurrentStream >= s.ulLastStreamQueued;
            if done && self.began {
                Now::Done
            } else {
                Now::Talking
            }
        }
    }

    fn token(id: PCWSTR) -> Res<ISpObjectToken> {
        // SAFETY: 畫面的執行緒，gpui 開了 COM；不在就回錯，不建立
        unsafe {
            let t: ISpObjectToken = CoCreateInstance(&SpObjectToken, None, CLSCTX_INPROC_SERVER)?;
            t.SetId(PCWSTR::null(), id, false)?;
            Ok(t)
        }
    }

    fn start(token: &ISpObjectToken, text: &str) -> Res<Voice> {
        // SAFETY: Speak 會自己留一份字，回來後 text 可以丟
        unsafe {
            let v: ISpVoice = CoCreateInstance(&SpVoice, None, CLSCTX_INPROC_SERVER)?;
            v.SetVoice(token)?;
            let how = SPF_ASYNC.0 | SPF_IS_NOT_XML.0;
            v.Speak(&HSTRING::from(text), how as u32, None)?;
            Ok(Voice { v, began: false })
        }
    }

    impl Drop for Voice {
        fn drop(&mut self) {
            // SAFETY: 空的加上清掉前面的，就是馬上停
            let _ = unsafe {
                self.v
                    .Speak(PCWSTR::null(), SPF_PURGEBEFORESPEAK.0 as u32, None)
            };
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod os {
    pub(crate) struct Voice;

    impl Voice {
        pub(crate) fn say(_: &str) -> Result<Voice, String> {
            Err("這個系統還不能念".into())
        }

        pub(crate) fn now(&mut self) -> super::Now {
            super::Now::Done
        }
    }
}
