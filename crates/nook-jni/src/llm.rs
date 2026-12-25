//! LLM 頁（模型設計台）：算式和畫面上的字都在 `nook_core::llm`（電腦版同一份），不連網。
//! 設計到哪留在這裡，手機摺開摺合、切頁回來都還在；關掉 App 就從頭。

use std::sync::{LazyLock, Mutex};

use jni::objects::{JClass, JString};
use jni::sys::{jint, jstring};
use jni::JNIEnv;
use nook_core::llm::{Desk, HONEST};
use serde_json::{json, Value};

use crate::{call, lock, string, text};

static DESK: LazyLock<Mutex<Desk>> = LazyLock::new(|| Mutex::new(Desk::default()));

/// `nook_core::llm::View` 加上 honest（提醒那句）、ask（替使用者問 Natasha 的那句）、
/// pinned（有沒有釘住一份在比）、export（「複製 JSON」要放進剪貼簿的那份設定）
fn json(d: &Desk) -> Value {
    let mut v = json!(d.view());
    v["honest"] = json!(HONEST);
    v["ask"] = json!(d.ask());
    v["pinned"] = json!(d.pinned());
    v["export"] = json!(d.export());
    v
}

fn act(d: &mut Desk, what: &str, a: i32, b: i32) {
    let n = |x: i32| usize::try_from(x).unwrap_or(usize::MAX);
    match what {
        "begin" => d.begin(n(a)),
        "set" => _ = d.set(n(a), n(b)),
        "fix" => d.fix(),
        "reset" => d.reset(),
        "pin" => d.pin(),
        "unpin" => d.unpin(),
        "new" => *d = Desk::default(),
        _ => {}
    }
}

/// 給 Natasha 看的幾行
pub fn seen() -> Vec<String> {
    lock(&DESK).seen()
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_llmView<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(json(&lock(&DESK)))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_llmDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    a: jint,
    b: jint,
) -> jstring {
    call(env, |env| {
        let what = string(env, &what)?;
        let mut d = lock(&DESK);
        act(&mut d, &what, a, b);
        Ok(text(json(&d)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knobs_move_and_come_back() {
        let mut d = Desk::default();
        let v = json(&d);
        assert_eq!(v["total"]["value"], "7,155,360");
        for k in ["honest", "ask", "line", "export"] {
            assert!(!v[k].as_str().unwrap().is_empty(), "{k}");
        }
        // Kotlin 照這幾個字挑畫法
        let kinds: Vec<&str> = (v["knobs"].as_array().unwrap().iter())
            .map(|k| k["kind"].as_str().unwrap())
            .collect();
        assert!(["slide", "pick", "menu", "switch"]
            .iter()
            .all(|k| kinds.contains(k)));

        act(&mut d, "begin", 3, 0);
        assert_eq!(json(&d)["total"]["value"], "124,439,808");
        act(&mut d, "set", 0, 0);
        let v = json(&d);
        assert_eq!(v["changes"].as_array().unwrap().len(), 1);
        assert!(v["knobs"][0]["was"].is_string());
        act(&mut d, "reset", 0, 0);
        assert_eq!(json(&d)["changes"], json!([]));
        // 沒有的旋鈕、起點、動作：不動
        for (what, a, b) in [
            ("set", 99, 0),
            ("set", -1, -1),
            ("begin", -1, 0),
            ("?", 0, 0),
        ] {
            act(&mut d, what, a, b);
        }
        assert_eq!(json(&d)["total"]["value"], "124,439,808");
        // 釘住一份，撥一個旋鈕就有並排比；設定 JSON 跟著現在的走
        act(&mut d, "pin", 0, 0);
        act(&mut d, "set", 0, 2);
        let v = json(&d);
        assert_eq!(v["pinned"], true);
        assert!(!v["compare"]["rows"].as_array().unwrap().is_empty());
        let e: Value = serde_json::from_str(v["export"].as_str().unwrap()).unwrap();
        assert_eq!(e["format"], "nook-llm");
        act(&mut d, "unpin", 0, 0);
        assert!(json(&d)["compare"].is_null());
        act(&mut d, "new", 0, 0);
        assert_eq!(d, Desk::default());
    }
}
