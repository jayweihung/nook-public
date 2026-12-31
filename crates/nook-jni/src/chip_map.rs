//! 晶片全圖（#1452，同電腦版 chip/map.rs）：晶片頁沒開檔時先是它，跟 LLM 頁同一種地圖。
//! 地圖、下一課、點了開哪裡都在 `nook_core::llm::map`，這裡只轉 JSON。課開在各自的頁（範例、十二站、LLM、Wiki），由 Kotlin 接。
//! chipMapLoad 會連網，不要在 UI 執行緒叫；晚回來的不蓋掉後送的（Tour 的號碼）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use nook_core::api::ApiError;
use nook_core::llm::map::{home, Go, Map, Tour, CHIP};
use serde_json::{json, Value};

use crate::{api, api_err, call, lock, string, text};

/// 只用全圖那半
static MAP: LazyLock<Mutex<Tour>> = LazyLock::new(Mutex::default);
/// 登出一次加 1：連網到一半登出，回來就丟掉
static LOGIN: AtomicU64 = AtomicU64::new(0);

/// 登出、換帳號
pub(crate) fn forget() {
    LOGIN.fetch_add(1, Ordering::SeqCst);
    *lock(&MAP) = Tour::default();
}

/// 看一下這張全圖（llm_map.rs 開著晶片課時查名字、下一課）；`f` 裡不要再鎖這裡
pub(crate) fn with<T>(f: impl FnOnce(Option<&Map>) -> T) -> T {
    f(lock(&MAP).map.as_ref())
}

/// 給 Natasha：全圖做到哪；還沒有這張是空的
pub(crate) fn seen() -> Vec<String> {
    lock(&MAP).map.as_ref().map_or(vec![], Map::chip_seen)
}

/// `{map_at,map_error,map:{title,one,progress,head,next,now,again,due,rails,credits}}`；後端還沒有這張 map 是 null
fn view() -> Value {
    let g = lock(&MAP);
    let (at, error) = crate::llm_map::fetch(&g.map_at);
    let map = (g.map.as_ref()).map(|m| crate::llm_map::whole(m, m.chip_head()));
    json!({"map_at": at, "map_error": error, "map": map})
}

fn load() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let n = lock(&MAP).ask_map();
    let got = api().and_then(|a| a.chip_map());
    if let Err(ApiError::Unauthorized) = got {
        return api_err(ApiError::Unauthorized);
    }
    {
        let mut g = lock(&MAP);
        if LOGIN.load(Ordering::SeqCst) != login {
            return crate::fail(crate::LATE);
        }
        g.got_map(n, got);
    }
    view()
}

/// 點了一課：開哪裡（`example`、`station`、`llm`、`wiki`）；不會開的是空的
fn go(key: &str) -> &'static str {
    let g = lock(&MAP);
    // 全圖還沒拿到（重開接回來的）也認得晶片課
    let own = (home(key) == CHIP).then_some(Go::Llm);
    match g.map.as_ref().and_then(|m| m.go(key)).or(own) {
        Some(Go::Example) => "example",
        Some(Go::Station) => "station",
        Some(Go::Llm) => "llm",
        Some(Go::Wiki) => "wiki",
        None => "",
    }
}

/// 開著這課時的下一課 `{key,title}`；沒有是 null
fn after(key: &str) -> Value {
    let g = lock(&MAP);
    let next = g.map.as_ref().and_then(|m| m.after(key));
    next.map_or(Value::Null, |d| json!({"key": d.key, "title": d.title}))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipMapLoad<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(load())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipMapView<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(view())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chipMapGo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    key: JString<'l>,
) -> jstring {
    call(env, |env| {
        let key = string(env, &key)?;
        Ok(text(
            json!({"go": go(&key), "station": crate::journey::station(&key), "after": after(&key)}),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 全圖的字_點了開哪裡_登出就清() {
        let _one = crate::test_global();
        assert!(view()["map"].is_null(), "還沒拿過");
        let m = serde_json::from_value(nook_core::llm::map::chip_sample_json()).unwrap();
        {
            let mut g = lock(&MAP);
            let n = g.ask_map();
            g.got_map(n, Ok(Some(m)));
        }
        let v = view();
        assert_eq!(v["map"]["head"], "現在學：電路 · 電阻和電容");
        assert_eq!(v["map"]["due"][0]["lesson"], "rc-charge");
        let rails = v["map"]["rails"].as_array().unwrap();
        assert_eq!(
            rails[0]["steps"][0]["gate"]["title"],
            "過關作品：接亮一顆 LED"
        );
        assert_eq!(rails[3]["branch"], true);
        assert_eq!(
            (go("synth"), go("rc-charge"), go("沒有")),
            ("station", "example", "")
        );
        assert_eq!(after("bridge-rectifier")["key"], "synth");
        assert!(seen()[0].starts_with("晶片全圖"));
        forget();
        assert!(view()["map"].is_null() && seen().is_empty());
    }
}
