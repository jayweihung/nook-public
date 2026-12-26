//! Windows 的通話收音（WASAPI 的 Communications 類別）：系統或音效驅動把喇叭放出去、又被麥克風收回來的聲音減掉，
//! 跟手機的通話模式一樣。只設類別不保證有減：開了之後問系統真的有沒有在減，沒有就當開不成。
//! 參考是整個喇叭放的，系統自己拿，App 只收得到減完的。

use std::any::Any;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use common_voice::speech::RECORD_MAX_S;
use windows::core::{Interface, Result, PWSTR};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::AUDIO_EFFECT_TYPE_ACOUSTIC_ECHO_CANCELLATION;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};

use crate::lock;

const RATE: u32 = 48_000;
/// 系統幫忙留多久的聲音（單位 100 奈秒，這是 1 秒）：這條執行緒晚一點來拿也不會漏
const KEEP: i64 = 10_000_000;

/// 丟掉就關麥克風
struct Stream(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);

impl Drop for Stream {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
        if let Some(t) = self.1.take() {
            let _ = t.join();
        }
    }
}

/// 同 [`crate::input::open`]，收到的已經減掉喇叭的聲音；開不成說為什麼。聽到一半系統不減了 `echo` 變 true
pub fn open(
    buf: Arc<Mutex<Vec<f32>>>,
    max: Arc<AtomicUsize>,
    lost: Arc<AtomicBool>,
    echo: Arc<AtomicBool>,
) -> std::result::Result<(Box<dyn Any>, u32, usize), String> {
    max.store(RATE as usize * RECORD_MAX_S, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let end = stop.clone();
    // 系統的音訊物件都留在這條執行緒
    let t = std::thread::spawn(move || {
        // SAFETY: 這條執行緒第一次用 COM；下面拿到的都在它結束前放掉
        let mic = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            start()
        };
        let (client, mic) = match mic {
            Ok(m) => m,
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        let _ = tx.send(Ok(()));
        let mut look = Instant::now();
        while !end.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
            // SAFETY: 剛才開好的那支
            if unsafe { read(&mic, &buf, &max) }.is_err() {
                lost.store(true, Ordering::Relaxed);
                break;
            }
            if look.elapsed() > Duration::from_secs(1) {
                look = Instant::now();
                // SAFETY: 同上
                if !unsafe { cancels(&client) }.unwrap_or(false) {
                    echo.store(true, Ordering::Relaxed);
                }
            }
        }
        // SAFETY: 同上
        let _ = unsafe { client.Stop() };
    });
    let stream = Stream(stop, Some(t));
    match rx.recv() {
        Ok(Ok(())) => Ok((Box::new(stream), RATE, 1)),
        Ok(Err(e)) => Err(e),
        Err(_) => Err("系統的回音消除開不了".into()),
    }
}

unsafe fn start() -> std::result::Result<(IAudioClient2, IAudioCaptureClient), String> {
    let (client, mic) = client().map_err(|e| format!("系統的回音消除開不了：{e}"))?;
    if !cancels(&client).unwrap_or(false) {
        return Err("這支麥克風沒有系統的回音消除".into());
    }
    (client.Start()).map_err(|e| format!("麥克風開不了：{e}"))?;
    Ok((client, mic))
}

unsafe fn client() -> Result<(IAudioClient2, IAudioCaptureClient)> {
    let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let speaker = all.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let client: IAudioClient2 =
        (all.GetDefaultAudioEndpoint(eCapture, eConsole)?).Activate(CLSCTX_ALL, None)?;
    client.SetClientProperties(&AudioClientProperties {
        cbSize: size_of::<AudioClientProperties>() as u32,
        eCategory: AudioCategory_Communications,
        ..Default::default()
    })?;
    // 單聲道 16 位元，系統幫忙換
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, KEEP, 0, &format, None)?;
    // 減她在用的那個喇叭的聲音；有的驅動不給選，那就是系統預設的，同一個
    if let Ok(c) = client.GetService::<IAcousticEchoCancellationControl>() {
        let id = speaker.GetId()?;
        let set = c.SetEchoCancellationRenderEndpoint(PWSTR(id.0));
        CoTaskMemFree(Some(id.0 as _));
        set?;
    }
    // 開著通話時 Windows 會把別的聲音壓小，她的也算：我們自己放的不要壓
    let _ = (speaker.Activate::<IAudioSessionManager>(CLSCTX_ALL, None))
        .and_then(|m| m.GetAudioSessionControl(None, 0))
        .and_then(|s| s.cast::<IAudioSessionControl2>())
        .and_then(|s| s.SetDuckingPreference(true));
    let mic = client.GetService()?;
    Ok((client, mic))
}

/// 現在真的有在減回音；關著、能開就開。Windows 11 之前問不到，當作沒有
unsafe fn cancels(client: &IAudioClient2) -> Result<bool> {
    let all: IAudioEffectsManager = client.GetService()?;
    let (mut p, mut n) = (std::ptr::null_mut(), 0);
    all.GetAudioEffects(&mut p, &mut n)?;
    let mut got = None;
    if !p.is_null() {
        got = (std::slice::from_raw_parts(p, n as usize).iter().copied())
            .find(|e| e.id == AUDIO_EFFECT_TYPE_ACOUSTIC_ECHO_CANCELLATION);
        CoTaskMemFree(Some(p as _));
    }
    Ok(match got {
        Some(e) if e.state == AUDIO_EFFECT_STATE_ON => true,
        Some(e) if e.canSetState.as_bool() => {
            all.SetAudioEffectState(e.id, AUDIO_EFFECT_STATE_ON).is_ok()
        }
        _ => false,
    })
}

unsafe fn read(mic: &IAudioCaptureClient, buf: &Mutex<Vec<f32>>, max: &AtomicUsize) -> Result<()> {
    while mic.GetNextPacketSize()? > 0 {
        let (mut p, mut n, mut flags) = (std::ptr::null_mut(), 0, 0);
        mic.GetBuffer(&mut p, &mut n, &mut flags, None, None)?;
        {
            let mut b = lock(buf);
            let room = (max.load(Ordering::Relaxed).saturating_sub(b.len())).min(n as usize);
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || p.is_null() {
                b.extend(std::iter::repeat_n(0.0, room));
            } else {
                let s = std::slice::from_raw_parts(p as *const i16, room);
                b.extend(s.iter().map(|&s| s as f32 / 32768.0));
            }
        }
        mic.ReleaseBuffer(n)?;
    }
    Ok(())
}
