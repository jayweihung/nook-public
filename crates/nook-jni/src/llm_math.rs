//! 數學課的互動（#1210，同電腦版 llm/math.rs）：圖、旋鈕、數字都在 `nook_draw::math`，這裡只留開著的那課、記住撥過的、轉 JSON 和 PNG。
//! 記在這台的是 `nook_core::llm::map::Toys`。鎖只有自己這把，別人鎖著時可以叫這裡，這裡鎖著時不叫別人。

use std::sync::{LazyLock, Mutex};

use jni::objects::{JClass, JIntArray, JString};
use jni::sys::{jbyteArray, jdouble, jint, jstring};
use jni::JNIEnv;
use nook_core::llm::map::{Lesson, Make, Toys};
use nook_draw::math::{Knob, Math, Part, Tone};
use nook_draw::stats::Colors;
use nook_draw::wave::WaveColors;
use nook_draw::wiki_chart::EstMeasurer;

use serde_json::{json, Value};

use crate::{call, guard, lock, string, text};

static TOY: LazyLock<Mutex<Option<Toy>>> = LazyLock::new(Mutex::default);

struct Toy {
    key: String,
    kind: &'static str,
    params: Value,
    math: Math,
}

fn fresh(key: &str, kind: &'static str, params: &Value) -> Option<Toy> {
    Some(Toy {
        key: key.to_owned(),
        kind,
        params: params.clone(),
        math: Math::new(kind, params)?,
    })
}

/// 登出、換帳號
pub(crate) fn forget() {
    *lock(&TOY) = None;
}

/// 課回來了：同一課照撥到一半的，換了課接回上次撥過的；不是數學課就收掉
pub(crate) fn open(l: &Lesson) {
    let mut g = lock(&TOY);
    let Make::Math(kind) = l.build.kind else {
        *g = None;
        return;
    };
    let p = &l.build.params;
    if (g.as_ref()).is_some_and(|t| t.key == l.key && t.kind == kind && t.params == *p) {
        return;
    }
    *g = fresh(&l.key, kind, p);
    if let (Some(t), Some(dir)) = (&mut *g, crate::chip::dir()) {
        if let Some(v) = Toys::stored(dir).get(&l.key) {
            t.math.load(v);
        }
    }
}

/// 給 Natasha：現在撥成什麼樣子
pub(crate) fn seen(key: &str) -> Vec<String> {
    (lock(&TOY).as_ref().filter(|t| t.key == key)).map_or(vec![], |t| t.math.seen())
}

/// 開著的這課每一段的旋鈕和數字；沒有互動是 null
pub(crate) fn parts(key: &str) -> Value {
    (lock(&TOY).as_ref().filter(|t| t.key == key)).map_or(Value::Null, |t| all(&t.math))
}

/// 對照的那張表，跟規格表同一種樣子
pub(crate) fn table(key: &str) -> Value {
    let g = lock(&TOY);
    let t = (g.as_ref().filter(|t| t.key == key)).and_then(|t| t.math.table());
    t.map_or(
        Value::Null,
        |t| json!({"title": t.title, "cols": t.cols, "rows": t.rows}),
    )
}

fn all(m: &Math) -> Value {
    m.parts().iter().map(part).collect()
}

fn part(p: &Part) -> Value {
    let knobs = p.knobs.iter().map(|k| match k {
        // 滑桿在 Android 是整數格：這裡先換成第幾格、共幾格，送回來再乘 step
        Knob::Slide {
            key,
            label,
            lo,
            hi,
            step,
            v,
            text,
        } => json!({"t": "slide", "key": key, "label": label, "lo": lo, "step": step,
            "last": ((hi - lo) / step).round() as i64, "at": ((v - lo) / step).round() as i64, "text": text}),
        Knob::Pick {
            key,
            label,
            options,
            at,
        } => json!({"t": "pick", "key": key, "label": label, "options": options, "at": at}),
        Knob::Press { key, label } => json!({"t": "press", "key": key, "label": label}),
    });
    let lines = p.lines.iter().map(|l| {
        let tone = match l.tone {
            Tone::Plain => "plain",
            Tone::Good => "good",
            Tone::Bad => "bad",
        };
        json!({"label": l.label, "value": l.value, "tone": tone})
    });
    json!({"knobs": knobs.collect::<Vec<_>>(), "lines": lines.collect::<Vec<_>>()})
}

/// tap、down、drag、up（手指在第 `at` 張圖上，寬 `w`）、set（撥 `key` 到 `x`）、reset（回到一開始）
fn act(what: &str, key: &str, at: usize, w: f64, x: f64, y: f64) -> Value {
    let mut g = lock(&TOY);
    let Some(t) = &mut *g else {
        return json!({"grab": false, "parts": null});
    };
    let mut grab = false;
    match what {
        "down" => grab = t.math.down(at, w, x, y),
        "drag" => t.math.drag(at, w, x, y),
        "up" => t.math.up(),
        "tap" => t.math.tap(at, w, x, y),
        "set" => t.math.set(key, x),
        "reset" => {
            if let Some(new) = fresh(&t.key, t.kind, &t.params) {
                *t = new;
            }
        }
        _ => {}
    }
    if let (true, Some(dir)) = (keeps(what, key), crate::chip::dir()) {
        let now = (what != "reset").then(|| t.math.save());
        Toys::stored(dir).put(&t.key, now, Some(dir));
    }
    json!({"grab": grab, "parts": all(&t.math), "playing": t.math.playing()})
}

/// 這一下要不要記在這台。"pause" 是畫面每次打開課都送的，不是他撥的：記了，課改起始值後他還看到舊的
fn keeps(what: &str, key: &str) -> bool {
    matches!(what, "up" | "tap" | "set" | "reset") && key != "pause"
}

/// 第 `at` 張圖：w 寬（dp）、dpr 倍的 PNG，多高照圖
fn png(at: usize, w: f64, dpr: f64, c: &WaveColors) -> Option<Vec<u8>> {
    if !(w >= 1.0 && dpr > 0.0) {
        return None;
    }
    let math = lock(&TOY).as_ref()?.math.clone();
    let h = math.height(at, w);
    (h >= 1.0).then_some(())?;
    crate::chip::png_on(w, h, dpr, c.c.bg, &math.prims(at, w, c, &EstMeasurer))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mathDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    key: JString<'l>,
    at: jint,
    w: jdouble,
    x: jdouble,
    y: jdouble,
) -> jstring {
    call(env, |env| {
        let (what, key) = (string(env, &what)?, string(env, &key)?);
        Ok(text(act(&what, &key, at.max(0) as usize, w, x, y)))
    })
}

/// 畫面給的 [bg, fg, muted, line, accent, 紅, 藍]（ARGB，只取 RGB）
fn palette(env: &mut JNIEnv, colors: &JIntArray) -> jni::errors::Result<WaveColors> {
    let mut c = [0; 7];
    env.get_int_array_region(colors, 0, &mut c)?;
    let [bg, fg, muted, line, accent, x, z] = c.map(|v| v as u32 & 0xff_ffff);
    Ok(WaveColors {
        c: Colors {
            bg,
            fg,
            muted,
            line,
            accent,
        },
        x,
        z,
    })
}

/// 設計台「瓶頸」的屋頂線圖：w 寬、240 高（dp），dpr 倍的 PNG
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_roofPng<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    w: jdouble,
    dpr: jdouble,
    colors: JIntArray<'l>,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let c = palette(env, &colors)?;
        Ok(match crate::llm::roof_png(w, dpr, &c) {
            Some(b) => env.byte_array_from_slice(&b)?.into_raw(),
            None => std::ptr::null_mut(),
        })
    })
}

/// `colors` 見 [`palette`]
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mathPng<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    at: jint,
    w: jdouble,
    dpr: jdouble,
    colors: JIntArray<'l>,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let c = palette(env, &colors)?;
        Ok(match png(at.max(0) as usize, w, dpr, &c) {
            Some(b) => env.byte_array_from_slice(&b)?.into_raw(),
            None => std::ptr::null_mut(),
        })
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn opening_a_lesson_keeps_nothing() {
        assert!(!super::keeps("set", "pause"));
        assert!(super::keeps("set", "play"));
        assert!(super::keeps("reset", ""));
    }
}
