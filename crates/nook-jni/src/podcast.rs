//! 影音頁的播客來源設定（Android）：API、狀態文字在 nook_core::podcast，跟桌面同一份；Kotlin 只畫。都會連網。

use jni::objects::{JClass, JString};
use jni::sys::{jlong, jstring};
use jni::JNIEnv;
use nook_core::api::ApiError;
use nook_core::media::WEB_PAGE;
use nook_core::podcast::{self, Source, SourceEdit, Tone};
use serde_json::{json, Value};

use crate::{api, api_err, call, fail, string, text};

/// `{"items":[{"id","name","on","limit","ads","line":上次收集那行,"bad":那行是錯誤}],"foot":說明,"web":管理來源的網頁路徑}`
pub fn list() -> Value {
    match api().and_then(|a| a.podcast_sources()) {
        Ok(l) => {
            json!({ "items": l.iter().map(row).collect::<Vec<_>>(), "foot": podcast::FOOTNOTE, "web": WEB_PAGE })
        }
        Err(e) => api_err(e),
    }
}

fn row(s: &Source) -> Value {
    let (line, tone) = podcast::describe_last_run(s);
    json!({
        "id": s.id, "name": s.name, "on": s.enabled, "limit": s.episode_limit, "ads": s.has_ads,
        "line": line, "bad": tone == Tone::Error,
    })
}

fn refused(e: &ApiError) -> Value {
    json!({ "error": podcast::describe_failure(e), "login": matches!(e, ApiError::Unauthorized) })
}

/// 改一個來源：on（n 是 1／0）、limit（n 集，至少 1）。`{}` 或 `{"error","login"}`
pub fn act(id: i64, what: &str, n: i64) -> Value {
    let a = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let edit = |enabled, episode_limit| {
        a.podcast_edit(
            id,
            &SourceEdit {
                enabled,
                episode_limit,
            },
        )
    };
    let r = match what {
        "on" => edit(Some(n != 0), None),
        "limit" if n >= 1 => edit(None, Some(n)),
        _ => return fail("不認得的動作"),
    };
    match r {
        Ok(()) => json!({}),
        Err(e) => refused(&e),
    }
}

// ---- JNI ----

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_podcasts<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(list())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_podcastDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    what: JString<'l>,
    n: jlong,
) -> jstring {
    call(env, |env| Ok(text(act(id, &string(env, &what)?, n))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 一列的樣子_過期要重新登入() {
        let s = |r: Value| -> Source {
            serde_json::from_value(json!({
                "id": 7, "name": "N", "enabled": true, "episode_limit": 3,
                "last_collected_at": "2026-12-17T09:15:00", "last_result": r,
            }))
            .unwrap()
        };
        let v = row(&s(json!({ "inserted": 2 })));
        assert_eq!(
            (v["line"].as_str(), v["bad"].as_bool(), v["limit"].as_i64()),
            (Some("12/17 09:15 · 新增 2"), Some(false), Some(3))
        );
        assert_eq!(row(&s(json!({ "errors": ["x"] })))["bad"], true);
        // 過期：畫面回登入頁；403 是金鑰缺權限，不是過期
        assert_eq!(refused(&ApiError::Unauthorized)["login"], true);
        assert_eq!(refused(&ApiError::Http(403))["login"], false);
    }
}
