//! 書庫的「找書」（Anna，#621，Android）：API、狀態文字在 nook_core::anna，跟桌面同一份；Kotlin 只畫、只排每幾秒問一次。都會連網。

use jni::objects::{JClass, JString};
use jni::sys::{jbyteArray, jlong, jstring};
use jni::JNIEnv;
use nook_core::anna::{self, Found, Progress, Search, Started};
use nook_core::api::ApiError;
use serde_json::{json, Value};

use crate::{api, api_err, call, fail, guard, raster, string, text};

fn row(f: &Found) -> Value {
    json!({
        "name": f.name(), "by": f.by(), "meta": f.meta(), "ok": f.can_download(),
        "cover": f.cover_url, "raw": f,
    })
}

fn rows(list: &[Found]) -> Value {
    json!({ "results": list.iter().map(row).collect::<Vec<_>>() })
}

/// 送出搜尋：`{"job"}`；貼的是網址或 md5 直接回 `{"results":[...]}`；`{"note"}` 是送不出去的原因
pub fn search(q: &str) -> Value {
    let q = q.trim();
    if q.is_empty() {
        return fail("先打書名");
    }
    if let Some(m) = anna::md5_of(q) {
        return rows(&[anna::pasted(&m)]);
    }
    match api().and_then(|a| a.anna_search(q)) {
        Ok(job) => json!({ "job": job }),
        Err(e @ ApiError::Unauthorized) => api_err(e),
        Err(e) => json!({ "note": anna::search_failure(&e) }),
    }
}

/// 問一次（secs＝已等幾秒）：`{"wait":等待那行}`、`{"results"}`、`{"note"}`；一次沒問到回 `{"wait"}` 再問
pub fn poll(job: &str, secs: u64) -> Value {
    let late = secs * 1000 > anna::GIVE_UP_MS;
    let wait = |running| {
        if late {
            json!({ "note": anna::TIMEOUT })
        } else {
            json!({ "wait": anna::wait_words(running, secs) })
        }
    };
    match api().and_then(|a| a.anna_poll(job)) {
        Ok(Search::Waiting { running }) => wait(running),
        Ok(Search::Failed) => json!({ "note": anna::BLOCKED }),
        Ok(Search::Done { results, blocked }) if results.is_empty() => {
            json!({ "note": if blocked { anna::BLOCKED } else { anna::NOTHING } })
        }
        Ok(Search::Done { results, .. }) => rows(&results),
        Err(e @ ApiError::Unauthorized) => api_err(e),
        Err(_) => wait(false),
    }
}

/// 匯入（raw＝結果的 raw）：`{"task"}`、`{"have":true,"doc":文件 id}`、`{"error"}`
pub fn import(raw: &str) -> Value {
    let Ok(f) = serde_json::from_str::<Found>(raw) else {
        return fail("這一筆讀不懂");
    };
    match api().and_then(|a| a.anna_import(&f)) {
        Ok(Started::Task(t)) => json!({ "task": t }),
        Ok(Started::Have(id)) => json!({ "have": true, "doc": id }),
        Err(ApiError::Http(429)) => fail("匯入太頻繁，等一下再按"),
        Err(e @ ApiError::Unauthorized) => api_err(e),
        Err(e) => fail(format!("沒送出：{e}")),
    }
}

fn progress_json(p: Option<Progress>) -> Value {
    match p {
        None => {
            json!({ "failed": "看不到進度了（只留幾分鐘），到書架看看有沒有進來", "retry": false })
        }
        Some(p) if p.done() => json!({ "have": true, "doc": p.doc_id }),
        Some(p) if p.failed() => json!({
            "failed": if p.message.is_empty() { "匯入失敗".to_string() } else { p.message.clone() },
            "retry": p.retry(),
        }),
        Some(p) => {
            let pct = p.progress.clamp(0., 100.) as i64;
            let what = if p.message.is_empty() {
                &p.status
            } else {
                &p.message
            };
            json!({ "line": format!("{what} {pct}%"), "pct": pct })
        }
    }
}

/// 匯入進度：`{"line","pct"}`（還在跑）、`{"have":true,"doc"}`、`{"failed","retry"}`；一次沒問到回 `{"line":""}` 再問
pub fn progress(task: &str) -> Value {
    match api().and_then(|a| a.anna_progress(task)) {
        Ok(p) => progress_json(p),
        Err(e @ ApiError::Unauthorized) => api_err(e),
        Err(_) => json!({ "line": "", "pct": -1 }),
    }
}

/// 頂端那行：`{"line","warn"}`；還沒回報過或拿不到回 `{}`
pub fn quota() -> Value {
    match api()
        .and_then(|a| a.anna_quota())
        .ok()
        .and_then(|q| q.words())
    {
        Some((line, warn)) => json!({ "line": line, "warn": warn }),
        None => json!({}),
    }
}

// ---- JNI ----

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_annaSearch<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    q: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(search(&string(env, &q)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_annaPoll<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    job: JString<'l>,
    secs: jlong,
) -> jstring {
    call(env, |env| {
        Ok(text(poll(&string(env, &job)?, secs.max(0) as u64)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_annaImport<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    raw: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(import(&string(env, &raw)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_annaProgress<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    task: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(progress(&string(env, &task)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_annaQuota<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(quota())))
}

/// 結果的封面（外站的圖，只拿 https、不帶金鑰）；拿不到回 null
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_annaCover<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    url: JString<'l>,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let url = string(env, &url)?;
        match api()
            .ok()
            .and_then(|a| a.anna_cover(&url).ok())
            .filter(|b| raster(b))
        {
            Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
            None => Ok(std::ptr::null_mut()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 貼_md5_不用送出_進度三種結局() {
        let v = search("0123456789abcdef0123456789abcdef");
        assert_eq!(v["results"][0]["name"], "貼上的書籍連結");
        assert!(v["results"][0]["raw"]["book_url"]
            .as_str()
            .unwrap()
            .ends_with("/md5/0123456789abcdef0123456789abcdef"));
        assert!(search("  ")["error"].is_string());
        let raw = v["results"][0]["raw"].to_string();
        assert!(serde_json::from_str::<Found>(&raw).is_ok());

        assert_eq!(progress_json(None)["retry"], false);
        let p = |status: &str, reason: Option<&str>| Progress {
            status: status.into(),
            progress: 45.,
            message: "下載中".into(),
            reason: reason.map(Into::into),
            ..Progress::default()
        };
        assert_eq!(
            progress_json(Some(p("downloading", None)))["line"],
            "下載中 45%"
        );
        assert_eq!(progress_json(Some(p("completed", None)))["have"], true);
        assert_eq!(
            progress_json(Some(p("failed", Some("quota"))))["retry"],
            false
        );
        assert_eq!(progress_json(Some(p("failed", None)))["retry"], true);
    }
}
