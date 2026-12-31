//! `org.quarktech.pad.PadCore`（android/pad）的 JNI。出錯、panic 都不丟到 Kotlin：板子畫不出來，App 照常用。

use std::panic::{catch_unwind, AssertUnwindSafe};

use common_pad::Ink;
use jni::objects::{JFloatArray, JObject, JString};
use jni::sys::{jboolean, jbyteArray, jfloat, jint, jlong};
use jni::JNIEnv;

use crate::{asked, draw, freeze, open, pack, told, tool, with, Side};

fn safe<T>(env: &mut JNIEnv, none: T, f: impl FnOnce(&mut JNIEnv) -> jni::errors::Result<T>) -> T {
    match catch_unwind(AssertUnwindSafe(|| f(&mut *env))) {
        Ok(Ok(v)) => v,
        _ => {
            let _ = env.exception_clear();
            none
        }
    }
}

fn text(env: &mut JNIEnv, s: &JString) -> jni::errors::Result<String> {
    Ok(env.get_string(s)?.into())
}

/// 動一下那塊板；沒有那塊是 `none`
fn on<T: Copy>(mut env: JNIEnv, key: &JString, none: T, f: impl FnOnce(&mut Side) -> T) -> T {
    safe(&mut env, none, |env| {
        Ok(with(&text(env, key)?, f).unwrap_or(none))
    })
}

fn bytes(env: &JNIEnv, b: &[u8]) -> jni::errors::Result<jbyteArray> {
    Ok(env.byte_array_from_slice(b)?.into_raw())
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_open<'l>(
    mut env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
    id: JString<'l>,
) {
    safe(&mut env, (), |env| {
        open(&text(env, &key)?, &text(env, &id)?);
        Ok(())
    })
}

/// 座標、寬都是 dp；回還寫不寫得下
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_down<'l>(
    env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
    x: jfloat,
    y: jfloat,
    t: jlong,
    w: jfloat,
    eraser: jboolean,
) -> jboolean {
    on(env, &key, 1, |s| {
        let was = s.pad.revision();
        s.pad
            .down(x.into(), y.into(), t as u64, w.into(), tool(eraser != 0));
        jboolean::from(eraser != 0 || s.pad.revision() != was)
    })
}

/// `at`：這一格裡走過的每一點 x、y、比 `t` 早幾毫秒（不漏掉中間的，快寫也圓）；回要不要重畫
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_drag<'l>(
    mut env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
    at: JFloatArray<'l>,
    t: jlong,
    w: jfloat,
) -> jboolean {
    safe(&mut env, 0, |env| {
        let mut xy = vec![0f32; env.get_array_length(&at)? as usize];
        env.get_float_array_region(&at, 0, &mut xy)?;
        let moved = with(&text(env, &key)?, |s| {
            xy.as_chunks::<3>()
                .0
                .iter()
                .fold(false, |on, &[x, y, ago]| {
                    let t = (t as u64).saturating_sub(ago as u64);
                    s.pad.drag(x.into(), y.into(), t, w.into()) || on
                })
        });
        Ok(moved.unwrap_or(false).into())
    })
}

/// 0 提筆、1 這筆不算（變成捲動、系統收走）、2 退一筆、3 全部清掉
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_act<'l>(
    env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
    what: jint,
) {
    on(env, &key, (), |s| match what {
        0 => s.pad.up(),
        1 => s.pad.cancel(),
        2 => {
            s.pad.undo();
        }
        _ => s.pad.clear(),
    })
}

/// 這句不帶（`off`）／照樣帶
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_setOff<'l>(
    env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
    off: jboolean,
) {
    on(env, &key, (), |s| s.carry.set_off(off != 0))
}

/// 問出一句了：「這句不帶」只管那一句
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_asked<'l>(
    mut env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
) {
    safe(&mut env, (), |env| {
        asked(&text(env, &key)?);
        Ok(())
    })
}

/// 第 `no` 份跟著問出去了；`ok` 是 false：沒送成
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_told(
    _: JNIEnv<'_>,
    _: JObject<'_>,
    no: jlong,
    ok: jboolean,
) {
    told(no, ok != 0)
}

/// 1 他寫了字、2 退得了、4 這句不帶、8 寫了還沒送過；沒有這塊是 0
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_state<'l>(
    env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
) -> jint {
    on(env, &key, 0, |s| {
        jint::from(!s.pad.is_empty())
            | jint::from(s.pad.can_undo()) << 1
            | jint::from(s.carry.off()) << 2
            | jint::from(s.carry.fresh(&s.pad)) << 3
    })
}

/// 內容多高（dp，含接著寫的空間）
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_height<'l>(
    env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
    w: jfloat,
) -> jfloat {
    on(env, &key, 0., |s| s.pad.height(w.into()) as f32)
}

/// 捲到哪才看得到剛寫的，見 `Pad::reveal`
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_reveal<'l>(
    env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
    w: jfloat,
    top: jfloat,
    view: jfloat,
    hers: jboolean,
) -> jfloat {
    on(env, &key, top, |s| {
        s.pad.reveal(w.into(), top.into(), view.into(), hers != 0) as f32
    })
}

/// 要多高才放得下她剛寫的（dp）；沒寫是 0
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_hersTall<'l>(
    env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
    w: jfloat,
) -> jfloat {
    on(env, &key, 0., |s| s.pad.hers_tall(w.into()) as f32)
}

/// 照 android/draw 的 FrameReader 讀；`still` 見 [`draw`]
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_draw<'l>(
    mut env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
    w: jfloat,
    dpr: jfloat,
    me: jint,
    her: jint,
    still: jboolean,
) -> jbyteArray {
    safe(&mut env, std::ptr::null_mut(), |env| {
        let ink = Ink {
            me: me as u32 & 0xff_ffff,
            her: her as u32 & 0xff_ffff,
        };
        let key = text(env, &key)?;
        bytes(env, &draw(&key, w.into(), &ink, dpr.into(), still != 0))
    })
}

/// 送出那一刻：凍結，回號碼；沒寫字、他關掉了是 0
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_freeze<'l>(
    mut env: JNIEnv<'l>,
    _: JObject<'l>,
    key: JString<'l>,
) -> jlong {
    safe(&mut env, 0, |env| Ok(freeze(&text(env, &key)?)))
}

/// 凍結的那份的 PNG（背景叫）；沒有是 null
#[no_mangle]
pub extern "system" fn Java_org_quarktech_pad_PadCore_picture<'l>(
    mut env: JNIEnv<'l>,
    _: JObject<'l>,
    no: jlong,
) -> jbyteArray {
    safe(&mut env, std::ptr::null_mut(), |env| match pack(no) {
        Some(p) => bytes(env, &p.png),
        None => Ok(std::ptr::null_mut()),
    })
}
