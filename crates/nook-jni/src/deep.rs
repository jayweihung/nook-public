//! 教室開場圖的前後層次（#1127）：Kotlin 解好圖和深度圖的像素交進來，照手機傾斜多少畫一張出去。
//! 畫法在 nook_draw::scene（跟桌面同一份）。一次只留一張，哪一張算數看 hold.rs。

use std::sync::Arc;

use jni::objects::{JByteBuffer, JClass};
use jni::sys::{jboolean, jfloat, jint, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use nook_draw::scene::Scene;

use crate::guard;
use crate::hold::Hold;

static SCENE: Hold<Arc<Scene>> = Hold::new();

/// pic、depth 都是 w×h 的 RGBA（深度圖是灰階，看紅色那格）；尺寸不合、這號已經不是最後領的，是 false。
/// full 是原圖多寬（圖縮過，標示也跟著縮）
fn open(no: i32, w: u32, h: u32, full: u32, pic: &[u8], depth: &[u8]) -> bool {
    let depth = depth.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
    let Some(mut scene) = Scene::new(w, h, pic.to_vec(), depth) else {
        return false;
    };
    scene.keep_label(full);
    SCENE.put(no, Arc::new(scene))
}

/// 畫第 no 張到 out；已經換張、大小不合是 false
fn draw(no: i32, x: f32, y: f32, out: &mut [u8]) -> bool {
    let Some(scene) = SCENE.with(no, |s| s.clone()) else {
        return false;
    };
    let (w, h) = scene.size();
    if out.len() != w as usize * h as usize * 4 {
        return false;
    }
    scene.render(x, y, out);
    true
}

/// 下課、登出：放掉
pub fn close() {
    SCENE.close();
}

/// direct ByteBuffer 的內容
///
/// # Safety
/// 用的這段時間 Kotlin 不動這個 buffer
pub(crate) unsafe fn bytes<'a>(
    env: &mut JNIEnv,
    b: &JByteBuffer,
) -> jni::errors::Result<&'a mut [u8]> {
    let ptr = env.get_direct_buffer_address(b)?;
    let len = env.get_direct_buffer_capacity(b)?;
    // SAFETY: 位址和容量由 JVM 給；呼叫端保證這段時間沒有別人用
    Ok(unsafe { std::slice::from_raw_parts_mut(ptr, len) })
}

/// 領下一個編號
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_deepNext<'l>(
    _: JNIEnv<'l>,
    _: JClass<'l>,
) -> jint {
    SCENE.next()
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_deepOpen<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    no: jint,
    w: jint,
    h: jint,
    full: jint,
    pic: JByteBuffer<'l>,
    depth: JByteBuffer<'l>,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |env| {
        let u = |x: jint| u32::try_from(x).unwrap_or(0);
        // SAFETY: Kotlin 剛配的兩塊 buffer，交進來之後不再用
        let (pic, depth) = unsafe { (bytes(env, &pic)?, bytes(env, &depth)?) };
        Ok(if open(no, u(w), u(h), u(full), pic, depth) {
            JNI_TRUE
        } else {
            JNI_FALSE
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_deepDraw<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    no: jint,
    x: jfloat,
    y: jfloat,
    out: JByteBuffer<'l>,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |env| {
        // SAFETY: 只有畫圖那條執行緒碰這塊 buffer，等這裡回去才讀
        let out = unsafe { bytes(env, &out)? };
        Ok(if draw(no, x, y, out) {
            JNI_TRUE
        } else {
            JNI_FALSE
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 換張之後舊的編號不能畫_大小不合不畫() {
        let _g = crate::test_global(); // 登出、下課的測試會關掉同一個 SCENE
        let (pic, depth) = (vec![9; 4 * 2 * 4], vec![128; 4 * 2 * 4]);
        let old = SCENE.next();
        assert!(!open(old, 4, 2, 4, &pic, &depth[4..]));
        assert!(open(old, 4, 2, 4, &pic, &depth));
        let mut out = vec![0; 32];
        assert!(draw(old, 0., 0., &mut out) && out == pic);
        assert!(!draw(old, 0., 0., &mut out[4..]));
        let new = SCENE.next();
        assert!(open(new, 4, 2, 4, &pic, &depth));
        assert!(!draw(old, 0., 0., &mut out) && draw(new, 0., 0., &mut out));
        close();
        assert!(!draw(new, 0., 0., &mut out));
    }
}
