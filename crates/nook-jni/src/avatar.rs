//! Natasha 和老師的人物（Android）：用 nook-draw 的 Avatar＋Offscreen 在畫面外畫（wgpu，Android 走 Vulkan），跟桌面同一份畫法。
//! 每幀把 RGBA（預乘 alpha）寫進 Kotlin 給的 direct ByteBuffer，Kotlin 用 `Bitmap.copyPixelsFromBuffer` 貼上：
//! ARGB_8888 的 Bitmap 在記憶體裡就是預乘的 RGBA，不用轉。
//! 模型檔由 App 放在私人資料夾（§5.4：授權不可再散佈），這裡只讀 Kotlin 給的路徑，不存別的地方。
//! 會等 GPU 畫完：不要在 UI 執行緒叫，用一條畫圖執行緒照順序叫。

use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use jni::objects::{JByteBuffer, JClass, JFloatArray, JString};
use jni::sys::{jboolean, jfloat, jint, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use nook_draw::avatar::render::Offscreen;
use nook_draw::avatar::wave::Wave;
use nook_draw::avatar::{motion::silent_level, Avatar, AvatarInput, AvatarState, Mood, Side};
use serde_json::{json, Value};

use crate::{call, fail, guard, opt_string, string, text};

static AV: Mutex<Option<Live>> = Mutex::new(None);

/// 量測最多記幾幀（約 60 fps 下 5 分鐘），滿了丟前一半
const KEEP: usize = 18_000;

struct Live {
    path: String,
    avatar: Avatar,
    gpu: Offscreen,
    w: u32,
    h: u32,
    last: Option<Instant>,
    /// 每幀總共（動作＋表情＋GPU 畫＋讀回）、其中 GPU 畫＋讀回，毫秒
    total: Vec<f64>,
    gpu_ms: Vec<f64>,
}

fn av() -> MutexGuard<'static, Option<Live>> {
    AV.lock().unwrap_or_else(|e| e.into_inner())
}

/// 開人物：同一個模型只換大小時不重讀模型。回 `{"gpu","w","h","ms"}`（ms 是讀模型＋開 GPU）或 `{"error"}`
fn open(path: &str, w: i32, h: i32) -> Value {
    let (Ok(w), Ok(h)) = (u32::try_from(w), u32::try_from(h)) else {
        return fail(format!("畫面大小不能用：{w}×{h}"));
    };
    let t = Instant::now();
    let mut slot = av();
    let avatar = match slot.take() {
        Some(l) if l.path == path => l.avatar,
        old => {
            // 先放掉舊的 GPU 和模型再讀新的，不同時佔兩份
            drop(old);
            let bytes = match std::fs::read(path) {
                Ok(b) => b,
                Err(e) => return fail(format!("讀不到模型檔：{e}")),
            };
            match Avatar::load(&bytes) {
                Ok(mut a) => {
                    // 檔名就是人物 id（tutor.math.vrm）：個性照它
                    let id = std::path::Path::new(path).file_stem();
                    a.set_persona(&id.unwrap_or_default().to_string_lossy());
                    a.high_point = true;
                    a
                }
                Err(e) => return fail(format!("模型讀不進來：{e}")),
            }
        }
    };
    let gpu = match Offscreen::new(&avatar.model, w, h) {
        Ok(g) => g,
        Err(e) => return fail(e.to_string()),
    };
    let v = json!({ "gpu": gpu.gpu.name, "w": w, "h": h, "ms": t.elapsed().as_secs_f64() * 1e3 });
    *slot = Some(Live {
        path: path.into(),
        avatar,
        gpu,
        w,
        h,
        last: None,
        total: vec![],
        gpu_ms: vec![],
    });
    v
}

/// 畫一幀寫進 out（寬×高×4）；還沒開回 false。out 大小不對回錯
fn draw(input: &AvatarInput, out: &mut [u8]) -> Result<bool, String> {
    let mut slot = av();
    let Some(l) = slot.as_mut() else {
        return Ok(false);
    };
    let need = l.w as usize * l.h as usize * 4;
    if out.len() < need {
        return Err(format!(
            "ByteBuffer 太小：{} < {need}（{}×{}×4）",
            out.len(),
            l.w,
            l.h
        ));
    }
    let now = Instant::now();
    // 第一幀照 1/60 秒走；之後照真的過了多久（幀率低時 Avatar 自己拆成小步走）
    let dt = l
        .last
        .map_or(1.0 / 60.0, |t| now.duration_since(t).as_secs_f64());
    l.last = Some(now);
    let frame = l.avatar.update(input, dt);
    let (px, tm) = l.gpu.draw(&l.avatar.model, &frame);
    out[..need].copy_from_slice(&px);
    if l.total.len() >= KEEP {
        l.total.drain(..KEEP / 2);
        l.gpu_ms.drain(..KEEP / 2);
    }
    l.total.push(now.elapsed().as_secs_f64() * 1e3);
    l.gpu_ms.push(tm.gpu);
    Ok(true)
}

fn pct(v: &[f64], p: f64) -> Option<f64> {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    (!v.is_empty()).then(|| v[((v.len() - 1) as f64 * p).round() as usize])
}

/// 上次叫到現在的效能，叫完重算：`{"gpu","w","h","frames","p50","p95","gpu_p50","gpu_p95"}`（毫秒）；還沒開是 null
fn stats() -> Option<Value> {
    let mut slot = av();
    let l = slot.as_mut()?;
    let v = json!({
        "gpu": l.gpu.gpu.name, "w": l.w, "h": l.h, "frames": l.total.len(),
        "p50": pct(&l.total, 0.5), "p95": pct(&l.total, 0.95),
        "gpu_p50": pct(&l.gpu_ms, 0.5), "gpu_p95": pct(&l.gpu_ms, 0.95),
    });
    l.total.clear();
    l.gpu_ms.clear();
    Some(v)
}

/// 語音對話的聲波：照現在的狀態和音量走一步，把 `wave::BARS` 條高度（0–1）填進 `out`。
/// UI 執行緒每幀叫一次（不到 1 微秒），不用開 GPU
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_voiceBars<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    state: JString<'l>,
    level: jfloat,
    out: JFloatArray<'l>,
) {
    static VOICE: Mutex<Option<(Wave, Instant)>> = Mutex::new(None);
    guard(&mut env, (), |env| {
        let state = AvatarState::parse(&string(env, &state)?);
        let mut held = VOICE.lock().unwrap_or_else(|e| e.into_inner());
        let (voice, last) = held.get_or_insert_with(|| (Wave::default(), Instant::now()));
        let now = Instant::now();
        let dt = now
            .duration_since(std::mem::replace(last, now))
            .as_secs_f64();
        env.set_float_array_region(&out, 0, voice.step(state, level, dt))?;
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_avatarOpen<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    path: JString<'l>,
    w: jint,
    h: jint,
) -> jstring {
    call(env, |env| Ok(text(open(&string(env, &path)?, w, h))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_atFigure<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    words: JString<'l>,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |env| {
        let words = string(env, &words)?;
        Ok(jboolean::from(nook_core::lesson::at_figure(&words)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_avatarDraw<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    state: JString<'l>,
    mood: JString<'l>,
    level: jfloat,
    words: JString<'l>,
    silent: jfloat,
    left: jboolean,
    pointing: jboolean,
    out: JByteBuffer<'l>,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |env| {
        let words = opt_string(env, &words)?.unwrap_or_default();
        let level = if silent >= 0.0 {
            silent_level(&words, f64::from(silent))
        } else {
            level.clamp(0.0, 1.0)
        };
        let input = AvatarInput {
            state: AvatarState::parse(&string(env, &state)?),
            mood: opt_string(env, &mood)?.as_deref().and_then(Mood::parse),
            level,
            words,
            look_at: (left != JNI_FALSE).then_some(Side::Left),
            pointing: pointing != JNI_FALSE,
        };
        let ptr = env.get_direct_buffer_address(&out)?;
        let len = env.get_direct_buffer_capacity(&out)?;
        // SAFETY: direct ByteBuffer 的位址和容量由 JVM 給，畫的這段時間 Kotlin 不動這個 buffer（同一條畫圖執行緒）
        let buf = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
        match draw(&input, buf) {
            Ok(drawn) => Ok(if drawn { JNI_TRUE } else { JNI_FALSE }),
            Err(e) => {
                env.throw_new("java/lang/IllegalArgumentException", e)?;
                Ok(JNI_FALSE)
            }
        }
    })
}

/// 馬上演一下（praise、regret…），不用在講話；不認得的字、還沒開人物就不做
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_avatarReact<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    mood: JString<'l>,
) {
    guard(&mut env, (), |env| {
        let mood = Mood::parse(&string(env, &mood)?);
        if let (Some(m), Some(l)) = (mood, av().as_mut()) {
            l.avatar.react(m);
        }
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_avatarStats<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(stats().and_then(text)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_avatarClose<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
) {
    guard(&mut env, (), |_| {
        close();
        Ok(())
    })
}

/// 放掉 GPU 和模型（登出、離開有人物的畫面）；模型檔另外由 avatarForget 刪
pub(crate) fn close() {
    *av() = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_errors_dont_keep_anything() {
        let _g = crate::test_global();
        close();
        assert!(open("/沒有/這個.vrm", 10, 10)["error"]
            .as_str()
            .unwrap()
            .starts_with("讀不到模型檔"));
        assert!(open("/x.vrm", -1, 10)["error"].is_string());
        let mut buf = [0u8; 4];
        let input = AvatarInput {
            state: AvatarState::Idle,
            mood: None,
            level: 0.0,
            words: String::new(),
            look_at: None,
            pointing: false,
        };
        assert_eq!(draw(&input, &mut buf), Ok(false));
        assert!(stats().is_none());
    }

    #[test]
    fn bad_model_is_error() {
        let _g = crate::test_global();
        let p = std::env::temp_dir().join(format!("nook-jni-bad-{}.vrm", std::process::id()));
        std::fs::write(&p, b"not a vrm").unwrap();
        let v = open(p.to_str().unwrap(), 10, 10);
        std::fs::remove_file(&p).unwrap();
        assert!(
            v["error"].as_str().unwrap().starts_with("模型讀不進來"),
            "{v}"
        );
        assert!(stats().is_none());
    }

    #[test]
    fn percentiles() {
        assert_eq!(pct(&[], 0.5), None);
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(pct(&v, 0.5), Some(51.0));
        assert_eq!(pct(&v, 0.95), Some(95.0));
    }
}
