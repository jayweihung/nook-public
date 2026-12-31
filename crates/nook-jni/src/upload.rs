//! 館藏的「上傳」（#1494，Android）：規則、進度和每一句話在 nook_core::upload，跟桌面同一份；一次一本，留在這裡，
//! 對話框關掉也繼續傳。Kotlin 選檔時只給檔名和大小，按了「上傳」才開檔、把 fd 交過來。

use std::fs::File;
use std::sync::{Mutex, PoisonError};

use jni::objects::{JClass, JString};
use jni::sys::{jint, jlong, jstring};
use jni::JNIEnv;
use nook_core::upload::{Pick, Step, Upload, WHO};
use serde_json::{json, Value};

use crate::{api, api_err, call, fail, string, text};

/// 現在這一本和它的書名（按上傳時改過的）
static NOW: Mutex<Option<(Upload, String)>> = Mutex::new(None);

fn now<T>(f: impl FnOnce(&mut Option<(Upload, String)>) -> T) -> T {
    f(&mut NOW.lock().unwrap_or_else(PoisonError::into_inner))
}

/// 選好一個檔（還沒讀）：回 [`look`] 的樣子，不收的是 `{"error"}`。上一本還在傳就不換，回那一本的
fn pick(file: &str, size: u64) -> Value {
    let busy = now(|n| n.as_ref().is_some_and(|(u, _)| u.busy()));
    if !busy {
        match Pick::new(file, size) {
            Ok(p) => {
                let name = p.name.clone();
                now(|n| *n = Some((Upload::new(p), name)));
            }
            Err(e) => {
                forget();
                return fail(e);
            }
        }
    }
    look()
}

/// `{"state":"none"|"ready"|"going"|"done"|"failed","name","line","who","note","pct","doc","kind","again","relink"}`；登入過期是 `{"login":true}`
fn look() -> Value {
    now(|n| {
        let Some((u, name)) = n else {
            return json!({ "state": "none" });
        };
        let mut v =
            json!({ "name": name, "line": u.pick.line(), "who": WHO, "kind": u.pick.kind.ext() });
        let more = match u.look() {
            Step::Ready(note) => json!({ "state": "ready", "note": note }),
            Step::Going(p) => json!({ "state": "going", "pct": p }),
            Step::Done(id, note) => json!({ "state": "done", "doc": id, "note": note }),
            Step::Failed { why, again, relink } => {
                json!({ "state": "failed", "note": why, "again": again, "relink": relink })
            }
            Step::SignedOut => api_err(nook_core::api::ApiError::Unauthorized),
        };
        if let (Some(a), Value::Object(b)) = (v.as_object_mut(), more) {
            a.extend(b);
        }
        v
    })
}

/// 按了上傳、重送
fn start(name: &str, file: File) -> Value {
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    now(|n| {
        if let Some((u, kept)) = n {
            *kept = name.to_owned();
            u.start(api, name, move || Ok(file));
        }
    });
    look()
}

/// 不要了：還在送的馬上停。登出也走這裡
pub fn forget() {
    // 先拿出來再丟：停的時候不佔著鎖
    let _old = now(Option::take);
}

#[cfg(unix)]
fn file_of(fd: i32) -> Option<File> {
    use std::os::fd::{FromRawFd, OwnedFd};
    // SAFETY: Kotlin 用 detachFd() 把這個 fd 交出來，之後只有這裡用、這裡關
    (fd >= 0).then(|| File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
}

#[cfg(not(unix))]
fn file_of(_: i32) -> Option<File> {
    None
}

// ---- JNI ----

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_uploadPick<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    file: JString<'l>,
    size: jlong,
) -> jstring {
    call(env, |env| {
        Ok(text(pick(&string(env, &file)?, size.max(0) as u64)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_uploadStart<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    name: JString<'l>,
    fd: jint,
) -> jstring {
    // 先收下 fd：後面出錯也關得掉
    let file = file_of(fd);
    call(env, |env| {
        let name = string(env, &name)?;
        Ok(text(match file {
            Some(f) => start(&name, f),
            None => fail("打不開這個檔"),
        }))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_uploadLook<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(look())))
}

/// stop：取消這次、書名留著；不是 stop 就整本不要了
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_uploadStop<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    keep: jni::sys::jboolean,
) -> jstring {
    call(env, |_| {
        if keep == 0 {
            forget();
        } else {
            now(|n| {
                if let Some((u, _)) = n {
                    u.stop();
                }
            });
        }
        Ok(text(look()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 選了還沒傳_不收的講原因() {
        assert_eq!(look()["state"], "none");
        let v = pick("甲.pdf", 2048);
        assert_eq!((&v["state"], &v["name"]), (&json!("ready"), &json!("甲")));
        assert_eq!(v["line"], "PDF · 2 KB");
        assert!(pick("乙.txt", 9)["error"].as_str().unwrap().contains("TXT"));
        assert_eq!(look()["state"], "none", "不收的不留");
    }
}
