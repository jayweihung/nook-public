//! 重點旁邊可以轉的立體模型（#1127）：拿 GLB、開 GPU，照 Kotlin 給的角度畫一張出去。
//! 畫法在 nook_draw::avatar::prop（跟桌面同一份）。一次只留一個，哪一個算數看 hold.rs。

use jni::objects::{JByteBuffer, JClass, JString};
use jni::sys::{jboolean, jfloat, jint, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use nook_draw::avatar::model::Model;
use nook_draw::avatar::prop;
use nook_draw::avatar::render::{Gpu, Offscreen};
use std::sync::Mutex;

use crate::hold::Hold;
use crate::{guard, lock};

struct Live {
    model: Model,
    gpu: Offscreen,
    /// 正方形，一邊幾像素
    side: u32,
}

static PROP: Hold<Live> = Hold::new();
/// 實驗桌選著的零件（#1452）：另外一個，不把老師那張換掉
static PART: Hold<Live> = Hold::new();

/// 回答裡手指抓著的那個零件（#1497）
static SHAPE: Hold<Live> = Hold::new();

/// 開好的 GPU：點別的零件、撥旋鈕只換模型。每次重開要零點幾秒到一秒，整個畫面跟著停
static KIT: Kit<Gpu> = Kit::new();

/// 留著的 GPU，和放掉過幾次：開到一半就離開的不能再留回來；只是又領了新號的照留
struct Kit<G>(Mutex<(u32, Option<G>)>);

impl<G: Clone> Kit<G> {
    const fn new() -> Self {
        Self(Mutex::new((0, None)))
    }

    fn get(&self) -> (u32, Option<G>) {
        lock(&self.0).clone()
    }

    /// 拿到之後沒放掉過才留
    fn keep(&self, was: u32, g: G) {
        let mut k = lock(&self.0);
        if k.0 == was {
            k.1 = Some(g);
        }
    }

    fn drop(&self) {
        let mut k = lock(&self.0);
        *k = (k.0.wrapping_add(1), None);
    }
}

/// 壞檔、開不了 GPU、這號已經不是最後領的，是 false
fn open(at: &Hold<Live>, no: i32, model: Option<Model>, side: u32) -> bool {
    let Some(model) = model else {
        return false;
    };
    let gpu = |kept: Option<Gpu>| kept.filter(|g| !g.lost()).or_else(|| Gpu::open().ok());
    swap(at, &KIT, no, gpu, |kit| {
        let gpu = Offscreen::on(kit, &model, side, side).ok()?;
        Some(Live { model, gpu, side })
    })
}

/// 用留著的 GPU（沒有就開）做出新的放進去
fn swap<T, G: Clone>(
    at: &Hold<T>,
    kit: &Kit<G>,
    no: i32,
    gpu: impl FnOnce(Option<G>) -> Option<G>,
    make: impl FnOnce(&G) -> Option<T>,
) -> bool {
    // 先看放掉過幾次再核號碼：中間離開的，不是號碼不對就是次數不對
    let (was, kept) = kit.get();
    if !at.clear(no) {
        return false;
    }
    let Some(g) = gpu(kept) else {
        return false;
    };
    let Some(it) = make(&g) else {
        return false;
    };
    kit.keep(was, g);
    at.put(no, it)
}

/// 畫第 no 個到 out；已經換掉、大小不合是 false
fn draw(at: &Hold<Live>, no: i32, yaw: f32, pitch: f32, out: &mut [u8]) -> bool {
    let drawn = at.with(no, |l| {
        if out.len() != l.side as usize * l.side as usize * 4 {
            return false;
        }
        let (px, _) = l.gpu.draw(&l.model, &prop::frame(yaw, pitch));
        out.copy_from_slice(&px);
        true
    });
    drawn.unwrap_or(false)
}

/// 回答裡的一個零件：只收名字和要標的部位，查自己的表；不認得是 None
fn shape(piece: &str) -> Option<Model> {
    let piece = serde_json::from_str(piece).ok()?;
    let shape = nook_draw::parts::Shape::all(&[piece]).pop()?;
    Some(shape.part()?.model)
}

/// 剛打開的角度畫一張，畫完就放掉
fn still(model: &Model, out: &mut [u8], side: u32) -> Option<()> {
    let (was, kept) = KIT.get();
    let gpu = kept.filter(|g| !g.lost()).or_else(|| Gpu::open().ok())?;
    let mut at = Offscreen::on(&gpu, model, side, side).ok()?;
    KIT.keep(was, gpu);
    let (px, _) = at.draw(model, &prop::frame(0.6, 0.35));
    (out.len() == px.len()).then(|| out.copy_from_slice(&px))
}

/// 下課、登出：放掉
pub fn close() {
    PROP.close();
    SHAPE.close();
    KIT.drop();
}

/// 離開實驗桌、登出：放掉
pub(crate) fn part_close() {
    PART.close();
    KIT.drop();
}

/// 領下一個編號（實驗桌的零件）
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_partNext<'l>(
    _: JNIEnv<'l>,
    _: JClass<'l>,
) -> jint {
    PART.next()
}

/// 實驗桌現在選著的零件，樣子照現在的阻值、開關、亮不亮
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_partOpen<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    no: jint,
    side: jint,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |_| {
        let model = crate::lab::look().and_then(|l| Some(l.part()?.model));
        let side = u32::try_from(side).unwrap_or(0);
        Ok(if open(&PART, no, model, side) {
            JNI_TRUE
        } else {
            JNI_FALSE
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_partDraw<'l>(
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
        Ok(if draw(&PART, no, yaw, pitch, out) {
            JNI_TRUE
        } else {
            JNI_FALSE
        })
    })
}

/// 領下一個編號（回答裡的零件）
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_shapeNext<'l>(
    _: JNIEnv<'l>,
    _: JClass<'l>,
) -> jint {
    SHAPE.next()
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_shapeOpen<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    no: jint,
    piece: JString<'l>,
    side: jint,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |env| {
        let model = shape(&crate::string(env, &piece)?);
        Ok(open(&SHAPE, no, model, u32::try_from(side).unwrap_or(0)).into())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_shapeDraw<'l>(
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
        Ok(draw(&SHAPE, no, yaw, pitch, out).into())
    })
}

/// 沒人碰的時候那一張
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_shapeStill<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    piece: JString<'l>,
    side: jint,
    out: JByteBuffer<'l>,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |env| {
        let model = shape(&crate::string(env, &piece)?);
        // SAFETY: 只有畫圖那條執行緒碰這塊 buffer，等這裡回去才讀
        let out = unsafe { crate::deep::bytes(env, &out)? };
        let side = u32::try_from(side).unwrap_or(0);
        Ok(model.and_then(|m| still(&m, out, side)).is_some().into())
    })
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
        let model = glb.and_then(|b| prop::load(&b).ok());
        Ok(if open(&PROP, no, model, side) {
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
        Ok(if draw(&PROP, no, yaw, pitch, out) {
            JNI_TRUE
        } else {
            JNI_FALSE
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 開一個；做到一半先跑 mid。回 (放進去了, 有沒有重開 GPU)
    fn turn(at: &Hold<u8>, kit: &Kit<u8>, no: i32, mid: impl FnOnce()) -> (bool, bool) {
        let mut fresh = false;
        let gpu = |kept: Option<u8>| {
            kept.or_else(|| {
                fresh = true;
                Some(1)
            })
        };
        let on = swap(at, kit, no, gpu, |_| {
            mid();
            Some(0)
        });
        (on, fresh)
    }

    #[test]
    fn 旋鈕一直拖_gpu_只開一次() {
        let (at, kit) = (Hold::new(), Kit::new());
        // 第一個還沒開完就領了下一號：放不進去，GPU 照留
        assert_eq!(turn(&at, &kit, at.next(), || _ = at.next()), (false, true));
        for _ in 0..3 {
            assert_eq!(turn(&at, &kit, at.next(), || _ = at.next()), (false, false));
        }
        assert_eq!(turn(&at, &kit, at.next(), || ()), (true, false));
    }

    #[test]
    fn 離開就放掉_開到一半離開的也不留() {
        let (at, kit) = (Hold::new(), Kit::new());
        let leave = || {
            at.close();
            kit.drop();
        };
        assert_eq!(turn(&at, &kit, at.next(), || ()), (true, true));
        leave();
        assert!(kit.get().1.is_none());
        assert_eq!(turn(&at, &kit, at.next(), leave), (false, true));
        assert!(kit.get().1.is_none());
        // 離開前領的號，離開後才輪到
        let late = at.next();
        leave();
        assert_eq!(turn(&at, &kit, late, || ()), (false, false));
        assert!(kit.get().1.is_none());
    }
}
