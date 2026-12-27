//! 真的麥克風（cpal）

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common_voice::speech::RECORD_MAX_S;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
pub use cpal::DeviceId;
use cpal::SampleFormat;

use crate::lock;
use crate::mic::Opened;

/// 現在用的麥克風
pub fn now() -> Option<DeviceId> {
    cpal::default_host().default_input_device()?.id().ok()
}

/// 現在用的麥克風被按成靜音了沒（有的 USB 麥克風自己有靜音鍵，會告訴系統）；問不到是 `None`
#[cfg(target_os = "macos")]
pub fn muted() -> Option<bool> {
    use objc2_core_audio::*;
    use std::ptr::{null, NonNull};

    let dev = coreaudio::audio_unit::macos_helpers::get_default_device_id(true)?;
    // 有的整支一個開關，有的第一聲道才有
    [kAudioObjectPropertyElementMain, 1]
        .into_iter()
        .find_map(|element| {
            let mut at = AudioObjectPropertyAddress {
                mSelector: kAudioDevicePropertyMute,
                mScope: kAudioObjectPropertyScopeInput,
                mElement: element,
            };
            let (mut size, mut v) = (4u32, 0u32);
            // SAFETY: 都是這一層的變數，讀的是 4 個 byte 的值
            let r = unsafe {
                AudioObjectGetPropertyData(
                    dev,
                    NonNull::from(&mut at),
                    0,
                    null(),
                    NonNull::from(&mut size),
                    NonNull::from(&mut v).cast(),
                )
            };
            (r == 0).then_some(v != 0)
        })
}

/// Windows 還沒接：不知道
#[cfg(not(target_os = "macos"))]
pub fn muted() -> Option<bool> {
    None
}

/// 收進 `buf`（最多 `max` 個），裝置不見了 `lost` 變 true。回麥克風、取樣率、聲道數、麥克風的名字。
/// 裝置的預設格式只收 f32 和 i16，一律換成 f32
pub fn open(
    buf: Arc<Mutex<Vec<f32>>>,
    max: Arc<AtomicUsize>,
    lost: Arc<AtomicBool>,
) -> Result<Opened, String> {
    let dev = cpal::default_host()
        .default_input_device()
        .ok_or("找不到麥克風")?;
    let name = (dev.description()).map_or_else(|_| "麥克風".into(), |d| d.name().to_owned());
    let cfg = dev
        .default_input_config()
        .map_err(|e| format!("麥克風開不了：{e}"))?;
    let (rate, ch) = (cfg.sample_rate(), cfg.channels() as usize);
    max.store(rate as usize * ch * RECORD_MAX_S, Ordering::Relaxed);
    let push = move |b: &mut Vec<f32>, it: &mut dyn Iterator<Item = f32>| {
        let room = max.load(Ordering::Relaxed).saturating_sub(b.len());
        b.extend(it.take(room));
    };
    let err = move |e: cpal::Error| {
        // 一時來不及收、排不到優先的，聲音還會繼續來；其他的當裝置不見了
        if !matches!(
            e.kind(),
            cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied
        ) {
            lost.store(true, Ordering::Relaxed);
        }
    };
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => dev.build_input_stream(
            cfg.config(),
            move |d: &[f32], _: &_| push(&mut lock(&buf), &mut d.iter().copied()),
            err,
            None,
        ),
        SampleFormat::I16 => dev.build_input_stream(
            cfg.config(),
            move |d: &[i16], _: &_| {
                push(&mut lock(&buf), &mut d.iter().map(|&s| s as f32 / 32768.0))
            },
            err,
            None,
        ),
        f => return Err(format!("麥克風的格式 {f} 不支援")),
    }
    .map_err(|e| format!("麥克風開不了：{e}"))?;
    stream.play().map_err(|e| format!("麥克風開不了：{e}"))?;
    Ok((Box::new(stream), rate, ch, name))
}

#[cfg_attr(target_os = "macos", path = "call_mac.rs")]
#[cfg_attr(windows, path = "call_win.rs")]
mod call;

/// 同 [`open`]，但系統已經把喇叭放的聲音減掉（跟手機的通話模式一樣）；這台沒有就是錯誤。
/// 聽到一半不減了，`echo` 變 true
pub fn call(
    buf: Arc<Mutex<Vec<f32>>>,
    max: Arc<AtomicUsize>,
    lost: Arc<AtomicBool>,
    echo: Arc<AtomicBool>,
) -> Result<Opened, String> {
    let dev = cpal::default_host()
        .default_input_device()
        .ok_or("找不到麥克風")?;
    let name = (dev.description()).map_or_else(|_| "麥克風".into(), |d| d.name().to_owned());
    let (stream, rate, ch) = call::open(buf, max, lost, echo)?;
    Ok((stream, rate, ch, name))
}
