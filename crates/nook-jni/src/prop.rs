//! 重點旁邊可以轉的立體模型（#1127）：拿 GLB、開 GPU，照 Kotlin 給的角度畫一張出去。
//! 畫法在 nook_draw::avatar::prop（跟桌面同一份）。一次只留一個，哪一個算數看 hold.rs。

use jni::objects::{JByteBuffer, JClass};
use jni::sys::{jboolean, jfloat, jint, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use nook_draw::avatar::model::Model;
use nook_draw::avatar::{prop, render::Offscreen};

use crate::guard;
use crate::hold::Hold;

struct Live {
    model: Model,
    gpu: Offscreen,
    /// 正方形，一邊幾像素
    side: u32,
}

static PROP: Hold<Live> = Hold::new();

/// 壞檔、開不了 GPU、這號已經不是最後領的，是 false
fn open(no: i32, glb: &[u8], side: u32) -> bool {
    let Ok(model) = prop::load(glb) else {
        return false;
    };
    if !PROP.clear(no) {
        return false;
    }
    let Ok(gpu) = Offscreen::new(&model, side, side) else {
        return false;
    };
    PROP.put(no, Live { model, gpu, side })
}

/// 畫第 no 個到 out；已經換掉、大小不合是 false
fn draw(no: i32, yaw: f32, pitch: f32, out: &mut [u8]) -> bool {
    let drawn = PROP.with(no, |l| {
        if out.len() != l.side as usize * l.side as usize * 4 {
            return false;
        }
        let (px, _) = l.gpu.draw(&l.model, &prop::frame(yaw, pitch));
        out.copy_from_slice(&px);
        true
    });
    drawn.unwrap_or(false)
}

/// 下課、登出：放掉
pub fn close() {
    PROP.close();
}

/// 領下一個編號
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_propNext<'l>(
    _: JNIEnv<'l>,
    _: JClass<'l>,
) -> jint {
    PROP.next()
}

/// 第 n 張黑板的模型（會連網），畫成一邊 side 像素的正方形；no 是剛領的編號
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_propOpen<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    no: jint,
    n: jint,
    side: jint,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |_| {
        let glb = usize::try_from(n).ok().and_then(crate::lesson::prop);
        let side = u32::try_from(side).unwrap_or(0);
        Ok(if glb.is_some_and(|b| open(no, &b, side)) {
            JNI_TRUE
        } else {
            JNI_FALSE
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_propPaper<'l>(
    _: JNIEnv<'l>,
    _: JClass<'l>,
) -> jint {
    (0xff00_0000 | prop::PAPER) as jint
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_propDraw<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    no: jint,
    yaw: jfloat,
    pitch: jfloat,
    out: JByteBuffer<'l>,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |env| {
        // SAFETY: 只有畫圖那條執行緒碰這塊 buffer，等這裡回去才讀
        let out = unsafe { crate::deep::bytes(env, &out)? };
        Ok(if draw(no, yaw, pitch, out) {
            JNI_TRUE
        } else {
            JNI_FALSE
        })
    })
}
