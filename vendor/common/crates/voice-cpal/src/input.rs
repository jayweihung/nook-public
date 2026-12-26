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
