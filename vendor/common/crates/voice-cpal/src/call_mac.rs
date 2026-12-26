//! Mac 的通話收音（VoiceProcessingIO）：系統把喇叭放出去、又被麥克風收回來的聲音減掉，跟手機的通話模式一樣。
//! 參考是整個喇叭放的，系統自己拿，App 只收得到減完的。她的聲音照舊從 [`crate::out`] 放。

use std::any::Any;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common_voice::speech::RECORD_MAX_S;
use coreaudio::audio_unit::audio_format::LinearPcmFlags;
use coreaudio::audio_unit::macos_helpers::get_default_device_id;
use coreaudio::audio_unit::render_callback::{data, Args};
use coreaudio::audio_unit::{AudioUnit, Element, IOType, SampleFormat, Scope, StreamFormat};
use objc2_audio_toolbox::{
    kAUVoiceIOProperty_OtherAudioDuckingConfiguration, kAUVoiceIOProperty_VoiceProcessingEnableAGC,
    kAudioOutputUnitProperty_CurrentDevice, AUVoiceIOOtherAudioDuckingConfiguration,
    AUVoiceIOOtherAudioDuckingLevel,
};

use crate::lock;

/// 同 [`crate::input::open`]，收到的已經減掉喇叭的聲音；開不成說為什麼
pub fn open(
    buf: Arc<Mutex<Vec<f32>>>,
    max: Arc<AtomicUsize>,
    _: Arc<AtomicBool>,
    _: Arc<AtomicBool>,
) -> Result<(Box<dyn Any>, u32, usize), String> {
    let mic = get_default_device_id(true).ok_or("找不到麥克風")?;
    let speaker = get_default_device_id(false).ok_or("找不到喇叭")?;
    start(mic, speaker, buf, max).map_err(|e| format!("系統的回音消除開不了：{e}"))
}

fn start(
    mic: u32,
    speaker: u32,
    buf: Arc<Mutex<Vec<f32>>>,
    max: Arc<AtomicUsize>,
) -> Result<(Box<dyn Any>, u32, usize), coreaudio::Error> {
    let mut unit = AudioUnit::new_uninitialized(IOType::VoiceProcessingIO)?;
    // 收哪支麥克風、減哪個喇叭的聲音
    let device = kAudioOutputUnitProperty_CurrentDevice;
    unit.set_property(device, Scope::Global, Element::Input, Some(&mic))?;
    unit.set_property(device, Scope::Global, Element::Output, Some(&speaker))?;
    // 它會把別的聲音壓小，她的也算：調到最少（macOS 14 起才有，舊的照它自己的）
    let duck = AUVoiceIOOtherAudioDuckingConfiguration {
        mEnableAdvancedDucking: 0,
        mDuckingLevel: AUVoiceIOOtherAudioDuckingLevel::Min,
    };
    let _ = unit.set_property(
        kAUVoiceIOProperty_OtherAudioDuckingConfiguration,
        Scope::Global,
        Element::Output,
        Some(&duck),
    );
    // 不要它自動調音量：安靜時會把剩一點點的回音放大
    unit.set_property(
        kAUVoiceIOProperty_VoiceProcessingEnableAGC,
        Scope::Global,
        Element::Input,
        Some(&0u32),
    )?;
    // 只有單聲道，進出要同一個取樣率：照麥克風的
    let rate = unit
        .stream_format(Scope::Input, Element::Input)?
        .sample_rate;
    let format = StreamFormat {
        sample_rate: rate,
        sample_format: SampleFormat::F32,
        flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
        channels: 1,
    };
    unit.set_stream_format(format, Scope::Output, Element::Input)?;
    unit.set_stream_format(format, Scope::Input, Element::Output)?;
    max.store(rate as usize * RECORD_MAX_S, Ordering::Relaxed);
    unit.set_input_callback(move |a: Args<data::Interleaved<f32>>| {
        let mut b = lock(&buf);
        let room = max.load(Ordering::Relaxed).saturating_sub(b.len());
        b.extend(a.data.buffer.iter().take(room));
        Ok(())
    })?;
    // 它的喇叭那邊一定要有人給聲音：給安靜的
    unit.set_render_callback(|a: Args<data::Interleaved<f32>>| {
        a.data.buffer.fill(0.0);
        Ok(())
    })?;
    unit.initialize()?;
    unit.start()?;
    Ok((Box::new(unit), rate as u32, 1))
}
