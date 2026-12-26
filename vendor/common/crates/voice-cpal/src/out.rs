//! 真的喇叭（cpal）

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;
pub use cpal::{DeviceId, Stream};

use crate::{lock, Play};

/// 現在用的喇叭
pub fn now() -> Option<DeviceId> {
    cpal::default_host().default_output_device()?.id().ok()
}

pub fn open(queue: Arc<Mutex<Play>>, level: Arc<AtomicU32>) -> Result<(Stream, u32), String> {
    let dev = cpal::default_host()
        .default_output_device()
        .ok_or("找不到喇叭")?;
    let cfg = dev
        .default_output_config()
        .map_err(|e| format!("喇叭開不了：{e}"))?;
    let (rate, ch) = (cfg.sample_rate(), cfg.channels().max(1) as usize);
    let fill = move |n: usize, put: &mut dyn FnMut(usize, f32)| {
        let mut q = lock(&queue);
        let (mut sum, mut got) = (0f32, 0usize);
        for f in 0..n / ch {
            let s = match q.pop() {
                Some(s) => {
                    sum += s * s;
                    got += 1;
                    s
                }
                None => 0.0,
            };
            for c in 0..ch {
                put(f * ch + c, s);
            }
        }
        let rms = if got == 0 {
            0.0
        } else {
            (sum / got as f32).sqrt()
        };
        level.store(rms.to_bits(), Ordering::Relaxed);
    };
    let err = |_| {};
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => dev.build_output_stream(
            cfg.config(),
            move |d: &mut [f32], _: &_| {
                let n = d.len();
                fill(n, &mut |i, s| d[i] = s)
            },
            err,
            None,
        ),
        SampleFormat::I16 => dev.build_output_stream(
            cfg.config(),
            move |d: &mut [i16], _: &_| {
                let n = d.len();
                fill(n, &mut |i, s| d[i] = (s.clamp(-1.0, 1.0) * 32767.0) as i16)
            },
            err,
            None,
        ),
        f => return Err(format!("喇叭的格式 {f} 不支援")),
    }
    .map_err(|e| format!("喇叭開不了：{e}"))?;
    stream.play().map_err(|e| format!("喇叭開不了：{e}"))?;
    Ok((stream, rate))
}
