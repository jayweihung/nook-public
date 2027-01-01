//! 書庫的「找書」（#1521，Android）：API、狀態文字在 nook_core::anna，跟桌面同一份；Kotlin 只畫、只排每幾秒問一次。都會連網。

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
        Ok(Search::Failed(message)) => json!({ "note": message }),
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
            json!({ "failed": anna::MISSING_PROGRESS, "retry": false })
        }
        Some(p) if p.done() => json!({ "have": true, "doc": p.doc_id }),
        Some(p) if p.failed() => json!({
            "failed": if p.message.is_empty() { "匯入失敗".to_string() } else { p.message.clone() },
            "retry": p.retry(),
        }),
        Some(p) => {
            let (line, pct) = p.words();
            json!({ "line": line, "pct": pct })
        }
    }
}

/// 匯入進度：`{"line","pct"}`（還在跑）、`{"have":true,"doc"}`、`{"failed","retry"}`；一次沒問到回 `{"line":""}` 再問
pub fn progress(task: &str, since_ok_ms: u64) -> Value {
    progress_reply(api().and_then(|a| a.anna_progress(task)), since_ok_ms)
}

fn progress_reply(got: Result<Option<Progress>, ApiError>, since_ok_ms: u64) -> Value {
    if anna::keep_polling(&got, since_ok_ms) {
        return json!({ "line": "", "pct": -1 });
    }
    match got {
        Ok(p) => progress_json(p),
        Err(e @ ApiError::Unauthorized) => api_err(e),
        Err(e) => json!({
            "failed": format!("一直看不到進度（{e}），到書架看看有沒有進來"),
            "retry": true,
        }),
    }
}

/// 頂端那行：`{"line","warn","source"}`；還沒回報過或拿不到回 `{}`
fn quota(source: &str) -> Value {
    let Ok(src) = source_arg(source) else {
        return json!({});
    };
    let Ok(q) = api().and_then(|a| a.anna_quota(src)) else {
        return json!({});
    };
    quota_json(&q)
}

fn quota_json(q: &anna::Quota) -> Value {
    match q.words() {
        Some((line, warn)) => json!({ "line": line, "warn": warn, "source": q.source }),
        None => json!({}),
    }
}

fn source_arg(s: &str) -> Result<Option<anna::Source>, ()> {
    match s {
        "" => Ok(None),
        "anna" => Ok(Some(anna::Source::Anna)),
        "zlib" => Ok(Some(anna::Source::Zlib)),
        _ => Err(()),
    }
}

fn book_source(change: &str) -> Value {
    let Ok(target) = source_arg(change) else {
        return fail("找書來源不正確");
    };
    match api().and_then(|a| a.book_source(target)) {
        Ok(Some(c)) => json!(c),
        Ok(None) => json!({}),
        Err(e) => api_err(e),
    }
}

// ---- JNI ----

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_bookSource<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    change: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(book_source(&string(env, &change)?))))
}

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
    since_ok_ms: jlong,
) -> jstring {
    call(env, |env| {
        Ok(text(progress(
            &string(env, &task)?,
            since_ok_ms.max(0) as u64,
        )))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_annaQuota<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    source: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(quota(&string(env, &source)?))))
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
    fn 匯入進度斷線只等五分鐘_有回覆仍照常處理() {
        assert_eq!(progress_reply(Ok(None), 2000)["pct"], -1);
        assert_eq!(progress_reply(Ok(None), 299_999)["pct"], -1);
        assert_eq!(progress_reply(Ok(None), 300_000)["retry"], false);
        let offline = |ms| progress_reply(Err(ApiError::Http(503)), ms);
        assert_eq!(offline(299_999), json!({"line":"", "pct":-1}));
        let late = offline(300_000);
        assert!(late["failed"].as_str().unwrap().contains("書架"));
        assert_eq!(late["retry"], true);
        let p = Progress {
            status: "downloading".into(),
            progress: 0.25,
            ..Progress::default()
        };
        assert_eq!(progress_reply(Ok(Some(p)), 310_000)["pct"], 25);
        assert_eq!(progress_reply(Ok(None), 310_000)["retry"], false);
        assert_eq!(
            progress_reply(Err(ApiError::Unauthorized), 310_000)["login"],
            true
        );
    }

    #[test]
    fn 只接受兩種來源_空字串讀取() {
        assert_eq!(source_arg(""), Ok(None));
        assert_eq!(source_arg("zlib"), Ok(Some(anna::Source::Zlib)));
        assert_eq!(source_arg("anna"), Ok(Some(anna::Source::Anna)));
        assert!(book_source("other")["error"].is_string());
    }

    #[test]
    fn 額度和結果都有來源_供畫面核對() {
        let q = serde_json::from_str(r#"{"source":"zlib","left":1}"#).unwrap();
        assert_eq!(quota_json(&q)["source"], "zlib");
        assert_eq!(row(&anna::pasted("ab"))["raw"]["source"], "anna");
        assert_eq!(quota_json(&anna::Quota::default()), json!({}));
    }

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
            progress: 0.45,
            message: "下載中".into(),
            reason: reason.map(Into::into),
            ..Progress::default()
        };
        assert_eq!(
            progress_json(Some(p("downloading", None))),
            json!({"line":"下載中 45%", "pct":45})
        );
        assert_eq!(progress_json(Some(p("completed", None)))["have"], true);
        assert_eq!(
            progress_json(Some(p("failed", Some("quota"))))["retry"],
            false
        );
        assert_eq!(progress_json(Some(p("failed", None)))["retry"], true);
    }
}
