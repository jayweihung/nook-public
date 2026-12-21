//! 館藏的「原始碼」「網站」分頁（#765、#769，同桌面 wiki_src.rs）：字和規則在 nook_core::wiki_sources，
//! 這裡組成 Kotlin 直接畫的樣子。不留狀態。
//! 只有 admin 看得到：讀清單被拒（不是 admin、後端還沒有、金鑰不收）回 `{"hidden"}`，分頁只寫那句。

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jlong, jstring};
use jni::JNIEnv;
use nook_core::api::ApiError;
use nook_core::wiki_sources::{self as ws, Act, Listing};
use serde_json::{json, Value};

use crate::{api, call, string, text};

/// kind（repo、site）那個分頁：`{"help","rows":[{"id","title","badge":{"text","look","frac"},"line","problem","toggle","enabled",
/// "front","pages":[{"slug","label"}],"cover":{"label","units":[{"title","mark","look","note","open"}]}}],"open","pollSecs","empty","suggest":[{"label","url"}],"suggestHelp",
/// "hint","add","remove","removeHelp","keep","confirm"}`；empty 是沒登記任何一個時那句。
/// badge.look 是 off、waiting、running、done、trouble；front 是「看 Wiki」（字在 open）開的那頁，沒有頁是 null；
/// cover 是涵蓋表（#827），沒切過單元是 null；unit.open 有值就點了開那頁。
/// pollSecs 有值就隔那麼久重讀（有來源在等或在整理，#825）。
/// 看不到是 `{"hidden"}`；讀不到（網路）是 `{"error"}`：Kotlin 有畫過就留著、寫原因，沒畫過就寫原因。
/// suggest、title 裡的科名都是後端給的（#820），App 裡不放清單
fn group_json(got: Result<Option<Listing>, ApiError>, kind: &str) -> Value {
    let list = match got {
        Ok(None) => return json!({ "hidden": ws::HIDDEN }),
        Ok(Some(v)) => v,
        Err(e) => return json!({ "error": format!("讀不到來源：{e}") }),
    };
    let rows: Vec<Value> = list
        .sources
        .iter()
        .filter(|s| s.kind == kind)
        .map(|s| {
            let pages: Vec<Value> = s
                .pages
                .iter()
                .map(|p| json!({ "slug": p.slug, "label": p.label() }))
                .collect();
            let b = s.badge();
            let cover = s.cover_label().map(|label| {
                let units: Vec<Value> = s
                    .units()
                    .iter()
                    .map(|u| {
                        let (mark, look) = u.mark();
                        json!({
                            "title": u.title, "mark": mark, "look": look.id(),
                            "note": u.note(), "open": u.open(),
                        })
                    })
                    .collect();
                json!({ "label": label, "units": units })
            });
            json!({
                "id": s.id, "title": list.title(s), "front": s.front(),
                "badge": { "text": b.text, "look": b.look.id(), "frac": b.frac },
                "line": s.line(), "routed": list.routed(s), "problem": s.problem(),
                "toggle": s.toggle_label(), "enabled": s.enabled, "pages": pages,
                "cover": cover,
            })
        })
        .collect();
    let suggest: Vec<Value> = list
        .suggested
        .iter()
        .filter(|s| s.kind == kind)
        .map(|s| json!({ "label": s.label(), "url": s.link() }))
        .collect();
    let empty = rows.is_empty().then(|| ws::empty_line(kind));
    json!({
        "help": ws::HELP, "rows": rows, "empty": empty,
        "open": ws::OPEN_LABEL, "pollSecs": list.poll_secs(kind),
        "suggest": suggest, "suggestHelp": ws::ADD_HELP,
        "hint": ws::input_hint(kind), "add": ws::ADD_LABEL,
        "remove": ws::DELETE_LABEL, "removeHelp": ws::DELETE_HELP,
        "keep": ws::KEEP_LABEL, "confirm": ws::CONFIRM_DELETE,
    })
}

/// 貼的網址（建議鈕也走這裡）：`{"ok","note"}`；ok 是 false 時網址看不懂或不是這個分頁那種、沒送出，輸入框留著
fn add(url: &str, kind: &str) -> Value {
    match ws::parse_for(url, kind) {
        Ok(s) => match api() {
            Ok(a) => json!({ "ok": true, "note": a.wiki_source_do(&Act::Add(s)) }),
            Err(e) => json!({ "ok": true, "note": ws::failure(&e) }),
        },
        Err(why) => json!({ "ok": false, "note": why }),
    }
}

fn act(a: Act) -> Value {
    let note = api().map_or_else(|e| ws::failure(&e), |c| c.wiki_source_do(&a));
    json!({ "note": note })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiSources<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    kind: JString<'l>,
) -> jstring {
    call(env, |env| {
        let k = string(env, &kind)?;
        Ok(text(group_json(api().and_then(|a| a.wiki_sources()), &k)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiSourceAdd<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    url: JString<'l>,
    kind: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (u, k) = (string(env, &url)?, string(env, &kind)?);
        Ok(text(add(&u, &k)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiSourceSet<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    on: jboolean,
) -> jstring {
    call(env, |_| Ok(text(act(Act::Enable(id, on != 0)))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiSourceDelete<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
) -> jstring {
    call(env, |_| Ok(text(act(Act::Delete(id)))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(v: Value) -> Listing {
        Listing::from_value(v).unwrap()
    }

    #[test]
    fn 分頁只列那種_看不到寫原因_讀不到寫原因() {
        assert_eq!(
            group_json(Ok(None), "repo"),
            json!({ "hidden": ws::HIDDEN })
        );
        let v = group_json(Err(ApiError::Http(500)), "repo");
        assert!(
            v["error"].as_str().unwrap().starts_with("讀不到來源"),
            "panicked {v}"
        );
        assert!(v.get("rows").is_none());
        // 舊後端只回陣列：沒有建議
        let list = listing(json!([
            {"id": 7, "kind": "repo", "url": "https://github.com/openwrt/mt76", "editor": "tech",
            "enabled": false, "status": "error", "error": "抓不到",
            "pages": [{"slug": "科技/mt76/mac", "title": null}]},
            {"id": 8, "kind": "site", "url": "https://a.com", "status": "ok"}
        ]));
        let v = group_json(Ok(Some(list.clone())), "repo");
        assert_eq!(v["rows"].as_array().unwrap().len(), 1);
        assert_eq!(v["rows"][0]["id"], 7);
        assert_eq!(v["rows"][0]["toggle"], "打開");
        assert_eq!(v["rows"][0]["problem"], "抓不到");
        assert_eq!(
            v["rows"][0]["pages"],
            json!([{"slug": "科技/mt76/mac", "label": "mac"}])
        );
        assert_eq!(
            v["rows"][0]["badge"],
            json!({"text": "停用", "look": "off", "frac": null})
        );
        assert_eq!(v["rows"][0]["front"], "科技/mt76/mac");
        assert_eq!(v["pollSecs"], Value::Null);
        assert_eq!(v["empty"], Value::Null);
        assert_eq!(v["hint"], ws::input_hint("repo"));
        assert_eq!(v["suggest"], json!([]), "panicked {v}");
        let v = group_json(Ok(Some(list)), "site");
        assert_eq!(v["rows"][0]["id"], 8);
        assert_eq!(v["rows"][0]["front"], Value::Null);
        assert_eq!(v["pollSecs"], ws::WAIT_SECS);
        let v = group_json(Ok(Some(listing(json!([])))), "site");
        assert_eq!(v["empty"], ws::empty_line("site"));
    }

    #[test]
    fn 科和建議照後端給的() {
        let v = group_json(
            Ok(Some(listing(json!({
                "sources": [{"id": 1, "kind": "repo", "url": "https://github.com/a/b", "editor": "lang"}],
                "colleges": [{"id": "lang", "name": "語言"}, {"id": "tech", "name": "科技"}],
                "suggested": [{"kind": "repo", "url": "https://github.com/c/d/tree/main/x"}, {"kind": "site", "url": "https://e.com"}]
            })))),
            "repo",
        );
        assert_eq!(v["rows"][0]["title"], "a/b · 語言");
        assert_eq!(
            v["suggest"],
            json!([{"label": "登記 c/d（main/x）", "url": "https://github.com/c/d/tree/main/x"}])
        );
    }

    #[test]
    fn 涵蓋表() {
        let v = group_json(
            Ok(Some(listing(json!([
                {"id": 1, "kind": "repo", "url": "https://github.com/a/b", "work": {"stage": "processing", "coverage": [
                    {"key": "mac", "title": "MAC", "mode": "detail", "state": "done", "page": "科技/b/mac"},
                    {"key": "t", "title": "工具", "mode": "skip", "state": "skipped", "reason": "只有測試"}]}},
                {"id": 2, "kind": "repo", "url": "https://github.com/a/c", "work": {"stage": "done", "coverage": null}}
            ])))),
            "repo",
        );
        assert_eq!(
            v["rows"][0]["cover"],
            json!({"label": "涵蓋表：細寫 1、略過 1", "units": [
                {"title": "MAC", "mark": "寫好了", "look": "done", "note": null, "open": "科技/b/mac"},
                {"title": "工具", "mark": "略過", "look": "off", "note": "只有測試", "open": null}]})
        );
        assert_eq!(v["rows"][1]["cover"], Value::Null);
    }

    #[test]
    fn 看不懂或放錯分頁的網址不送出() {
        assert_eq!(add("", "repo"), json!({"ok": false, "note": "先貼網址"}));
        assert_eq!(add("http://a.com", "site")["ok"], false);
        assert_eq!(
            add("https://a.com", "repo"),
            json!({"ok": false, "note": "這是網站的網址，到「網站」分頁登記"})
        );
    }
}
