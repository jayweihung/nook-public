//! 連結（#679，同桌面 links.rs）：字和規則在 nook_core::links，這裡組成 Kotlin 直接畫的樣子。不留狀態。

use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use nook_core::api::ApiError;
use nook_core::links::{self, Host, Link};
use serde_json::{json, Value};

use crate::{api, call, string, text};

/// 提示條：`{"text","url","go","help","poll"}`（poll 是待核准、要每 30 秒重讀）；沒有待核准、後端沒有這支、拿不到都是 `{}`（不報錯）
fn pending() -> Value {
    match api().and_then(|a| a.pending_link(crate::now_ms())) {
        Ok(Some(p)) => {
            json!({"text": p.text, "url": p.url, "go": p.go, "help": p.help, "poll": p.poll})
        }
        _ => json!({}),
    }
}

/// 設定頁那組：`{"group","hosts":[{"name","summary","rows":[{"id","scopes":[{"text","danger"}],"times","revoke","revokeHelp","note"}]}],
/// "enroll":{"label","help","url"}|null,"page","log","hide","loading"}`；後端沒有這支（404）是 `{}`。
/// err 是剛剛中止沒成功、或讀不到的原因；site 是組「允許新機器登記」網址用的
fn rows_json(got: Result<Option<Vec<Link>>, ApiError>, site: &str) -> Value {
    let (rows, err) = match got {
        Ok(None) => return json!({}),
        Ok(v) => (v, None),
        Err(e) => (None, Some(links::list_failure(&e))),
    };
    // 讀得到列表（後端有這支）才放「允許新機器登記」
    let enroll = rows
        .as_ref()
        .and(links::enroll_url(site))
        .map(|url| json!({"label": links::ENROLL_LABEL, "help": links::ENROLL_HELP, "url": url}));
    let rows = rows.unwrap_or_default();
    let row = |l: &Link| {
        json!({
            "id": l.id, "times": l.times(),
            "revoke": l.revoke_label(), "revokeHelp": l.revoke_help(),
            // 機器那筆：鈕旁邊明寫會撤整台
            "note": l.is_machine().then_some(l.revoke_help()),
            "scopes": l.scope_lines().iter().map(|s| json!({"text": s.text, "danger": s.danger})).collect::<Vec<_>>(),
        })
    };
    let hosts: Vec<Value> = (Host::group(&rows).iter())
        .map(|h| {
            json!({
                "name": h.name, "summary": h.summary(),
                "rows": h.links.iter().map(row).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "group": links::GROUP, "hosts": hosts, "error": err, "enroll": enroll,
        // 中止開網站的連結頁按（Nook 金鑰只讀，資安審查 #6086）
        "page": links::enroll_url(site),
        "log": links::LOG_LABEL, "hide": links::LOG_HIDE, "loading": links::LOG_LOADING,
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_linkPending<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(pending())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_links<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| {
        let v = match api() {
            Ok(a) => rows_json(a.active_links(), a.site()),
            Err(e) => rows_json(Err(e), ""),
        };
        Ok(text(v))
    })
}

/// 一條的紀錄：`{"lines":[…]}`
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_linkLog<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: JString<'l>,
) -> jstring {
    call(env, |env| {
        let id = string(env, &id)?;
        let lines = links::log_lines(api().and_then(|a| a.link_log(&id)));
        Ok(text(json!({ "lines": lines })))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 設定頁那組_後端沒有就整組不畫_錯了照寫() {
        const SITE: &str = "https://www.quarktech.org";
        // 404：連「允許新機器登記」都不畫
        assert_eq!(rows_json(Ok(None), SITE), json!({}));
        // 有這支、還沒有連著的：只放「允許新機器登記」
        let v = rows_json(Ok(Some(vec![])), SITE);
        assert_eq!(v["hosts"], json!([]));
        assert_eq!(v["enroll"]["url"], "https://www.quarktech.org/links");
        let l: Link = serde_json::from_value(json!({
            "id": "u-1", "status": "active", "machine": "home",
            "scopes": [{"scope": "holdings:read", "text": "看持股", "danger": true}]
        }))
        .unwrap();
        let v = rows_json(Ok(Some(vec![l])), SITE);
        assert_eq!(
            v["hosts"][0]["rows"][0]["scopes"][0],
            json!({"text": "看持股", "danger": true})
        );
        assert_eq!(v["hosts"][0]["rows"][0]["times"], "還沒用過");
        assert_eq!(v["hosts"][0]["rows"][0]["revoke"], "中止");
        // 中止開網站的連結頁
        assert_eq!(v["page"], "https://www.quarktech.org/links");
        assert_eq!(v["error"], Value::Null);
        let v = rows_json(Err(ApiError::Http(401)), SITE);
        assert_eq!(
            (
                v["hosts"].as_array().unwrap().len(),
                &v["error"],
                &v["enroll"]
            ),
            (
                0,
                &json!(links::list_failure(&ApiError::Http(401))),
                &Value::Null
            )
        );
    }
}
