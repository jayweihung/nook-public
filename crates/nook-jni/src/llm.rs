//! LLM 頁（模型設計台）：算式和畫面上的字都在 `nook_core::llm`（電腦版同一份），不連網。
//! 設計到哪留在這裡，手機摺開摺合、切頁回來都還在；關掉 App 就從頭。
//!
//! 「跑自己的模型」也在這裡：讀檔、生成、每一步拆開看都在 `nook_core::llm::own`，這裡只轉 JSON。
//! 生成在 Kotlin 的背景執行緒叫 [`own_go`]（會一直算到寫完），畫面另外定時拿 [`own_view`] 畫進度。

use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use jni::objects::{JClass, JString};
use jni::sys::{jint, jstring};
use jni::JNIEnv;
use nook_core::llm::own::{Ask, Own, Picked, Talk};
use nook_core::llm::{Desk, HONEST};
use serde_json::{json, Value};

use crate::{call, fail, lock, string, text};

static DESK: LazyLock<Mutex<Desk>> = LazyLock::new(|| Mutex::new(Desk::default()));

/// 跑自己的模型：讀進來的那個、這次寫的紀錄、停的按鈕
#[derive(Default)]
struct Lab {
    /// 讀進來的模型和第幾份：關掉（登出）就換下一份，關之前開始讀的檔讀完也不放回來
    own: Mutex<(Option<Arc<Own>>, u64)>,
    /// 這次寫的紀錄：每次寫、關掉都換一份新的，還在寫的那次寫進舊的那份，畫面看不到
    talk: Mutex<Arc<Mutex<Talk>>>,
    stop: AtomicBool,
    /// 正在讀檔或寫字：這時不能換模型、不能再按生成
    busy: AtomicBool,
    /// 第幾次生成，當種子：每按一次不一樣，寫在畫面上可以照著重來
    round: Mutex<u64>,
}

static LAB: LazyLock<Lab> = LazyLock::new(Lab::default);

/// 佔住「忙」；放開時自動還
struct Busy<'a>(&'a AtomicBool);

impl<'a> Busy<'a> {
    fn take(b: &'a AtomicBool) -> Option<Busy<'a>> {
        (!b.swap(true, Ordering::SeqCst)).then(|| Busy(b))
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

const BUSY: &str = "還在讀檔或寫字，等它好了，或先按停";

/// 讀進來的模型和這次寫的：`{"info", "talk", "busy"}`，沒讀過模型時 info 是 null
fn own_view(lab: &Lab) -> Value {
    let own = lock(&lab.own).0.clone();
    let talk = lock(&lab.talk).clone();
    let talk = lock(&talk);
    json!({
        "info": own.as_ref().map(|o| o.info()),
        "talk": own.as_ref().filter(|_| talk.running || !talk.is_empty() || talk.error().is_some()).map(|o| o.view(&talk)),
        "busy": lab.busy.load(Ordering::SeqCst),
    })
}

/// 換一個模型：讀不進來回 `{"error"}`，原本讀進來的那個留著
fn own_open(lab: &Lab, files: Vec<Picked<File>>) -> Value {
    own_load(lab, || Own::open(files))
}

/// [`own_open`] 的本體：`read` 是真的去讀檔那段（測試在讀的時候按登出）
fn own_load(lab: &Lab, read: impl FnOnce() -> Result<Own, String>) -> Value {
    let Some(_busy) = Busy::take(&lab.busy) else {
        return fail(BUSY);
    };
    let was = lock(&lab.own).1;
    match read() {
        Ok(o) => {
            let mut own = lock(&lab.own);
            // 讀的時候關掉了（登出）：讀好的不放回來
            if own.1 == was {
                own.0 = Some(Arc::new(o));
                *lock(&lab.talk) = Arc::default();
            }
            drop((own, _busy));
            own_view(lab)
        }
        Err(e) => fail(e),
    }
}

/// Kotlin 給的檔：`[{"name","fd","size"}]`，fd 是 `ParcelFileDescriptor.detachFd()` 拿到的，交給這裡關
#[cfg(unix)]
fn own_files(list: &str) -> Result<Vec<Picked<File>>, String> {
    use std::os::fd::{FromRawFd, OwnedFd};
    let v: Value = serde_json::from_str(list).map_err(|e| e.to_string())?;
    let items = v.as_array().ok_or("檔案清單不是陣列")?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for it in items {
        let fd = it["fd"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .filter(|&n| n >= 0);
        let Some(fd) = fd.filter(|n| seen.insert(*n)) else {
            return Err("檔案清單裡的 fd 不對".into());
        };
        // SAFETY: Kotlin 用 detachFd() 把這個 fd 交出來，之後只有這裡用、這裡關；同一個 fd 上面擋掉了不會收兩次
        let file = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        out.push(Picked {
            name: it["name"].as_str().unwrap_or("?").into(),
            size: it["size"].as_u64().unwrap_or(0),
            file,
        });
    }
    Ok(out)
}

#[cfg(not(unix))]
fn own_files(_: &str) -> Result<Vec<Picked<File>>, String> {
    Err("這台不能用".into())
}

/// 寫字：算到寫完、寫滿或按停才回，回的同 [`own_view`]。溫度是 ×100 的整數
fn own_go(lab: &Lab, prompt: String, n: usize, temp: i32) -> Value {
    let Some(own) = lock(&lab.own).0.clone() else {
        return fail("先選模型檔");
    };
    let Some(_busy) = Busy::take(&lab.busy) else {
        return fail(BUSY);
    };
    lab.stop.store(false, Ordering::SeqCst);
    let seed = {
        let mut r = lock(&lab.round);
        *r += 1;
        *r
    };
    let ask = Ask {
        prompt,
        n,
        temp: temp.max(0) as f32 / 100.,
        seed,
        ..Ask::default()
    };
    let talk = Arc::new(Mutex::new(Talk::default()));
    *lock(&lab.talk) = talk.clone();
    own.generate(ask, &lab.stop, &talk);
    drop(_busy);
    own_view(lab)
}

/// 停、展開一步、看注意力、關掉
fn own_do(lab: &Lab, what: &str, a: i32, b: i32, c: i32) -> Value {
    let n = |x: i32| usize::try_from(x).ok();
    let own = lock(&lab.own).0.clone();
    let talk = lock(&lab.talk).clone();
    match (what, own) {
        ("stop", _) => {
            lab.stop.store(true, Ordering::SeqCst);
            Value::Null
        }
        // 登出也走這裡：在忙也馬上清，還在讀、還在寫的那次結果不會再放回來
        ("close", _) => {
            lab.stop.store(true, Ordering::SeqCst);
            {
                let mut own = lock(&lab.own);
                *own = (None, own.1 + 1);
                *lock(&lab.talk) = Arc::default();
            }
            own_view(lab)
        }
        ("step", Some(o)) => n(a).map_or(Value::Null, |i| o.step(&lock(&talk), i)),
        ("look", Some(o)) => match (n(a), n(b)) {
            (Some(i), Some(l)) => o.look(&lock(&talk), i, l, n(c)),
            _ => Value::Null,
        },
        _ => Value::Null,
    }
}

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

/// LLM 學習路開了一站（#1195，同電腦版 llm_open）：設計台擺成那站的起點（站帶的 nook-llm 設定）；讀不懂的不動，回原因
pub(crate) fn open(v: &Value) -> Result<(), String> {
    lock(&DESK).open(v)
}

/// LLM 學習路這站要看設計台的哪一塊（同電腦版 llm_look），欄位同 llmView 的那幾塊：
/// params 是總參數那塊 {total,parts}、flops 是 {flops}、kv 是推論那組 {facts}；都帶 kind 和 bad（設定不行，數字是上一份可以用的）。
/// 不認得的、沒有那組是 null
pub(crate) fn look(kind: &str) -> Value {
    let v = lock(&DESK).view();
    let mut out = match kind {
        "params" => json!({"total": v.total, "parts": v.parts}),
        "flops" => json!({"flops": v.flops}),
        "kv" => match v.groups.iter().find(|g| g.name == "推論") {
            Some(g) => json!({"facts": g.facts}),
            None => return Value::Null,
        },
        _ => return Value::Null,
    };
    out["kind"] = json!(kind);
    out["bad"] = json!(v.bad.is_some());
    out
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

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_llmOwnView<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(own_view(&LAB))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_llmOwnOpen<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    files: JString<'l>,
) -> jstring {
    call(env, |env| {
        let list = string(env, &files)?;
        Ok(text(match own_files(&list) {
            Ok(fs) => own_open(&LAB, fs),
            Err(e) => fail(e),
        }))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_llmOwnGo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    prompt: JString<'l>,
    n: jint,
    temp: jint,
) -> jstring {
    call(env, |env| {
        let prompt = string(env, &prompt)?;
        let n = usize::try_from(n).unwrap_or(0);
        Ok(text(own_go(&LAB, prompt, n, temp)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_llmOwnDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    a: jint,
    b: jint,
    c: jint,
) -> jstring {
    call(env, |env| {
        let what = string(env, &what)?;
        let v = own_do(&LAB, &what, a, b, c);
        Ok((!v.is_null()).then(|| v.to_string()))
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

    /// 跑自己的模型用的三個檔：照 nook-core 測試的造法存一個小模型
    fn own_files(dir: &std::path::Path) -> Vec<(String, std::path::PathBuf)> {
        use nook_core::llm::run::sample;
        let c = nook_core::llm::Config {
            layers: 2,
            width: 16,
            heads: 4,
            kv: 2,
            context: 16,
            vocab: 5,
            ..nook_core::llm::PRESETS
                .iter()
                .find(|p| p.key == "base")
                .unwrap()
                .config
        };
        std::fs::create_dir_all(dir).unwrap();
        let put = |name: &str, b: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, b).unwrap();
            (name.to_string(), p)
        };
        vec![
            put("config.json", c.export().as_bytes()),
            put("model.safetensors", &sample::file(&c, 3)),
            put(
                "vocab.json",
                br#"{"kind":"char","tokens":["\n"," ","a","b","c"]}"#,
            ),
        ]
    }

    fn picked(fs: &[(String, std::path::PathBuf)]) -> Vec<Picked<File>> {
        fs.iter()
            .map(|(name, p)| Picked {
                name: name.clone(),
                size: std::fs::metadata(p).unwrap().len(),
                file: File::open(p).unwrap(),
            })
            .collect()
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("nook-jni-{name}-{}", std::process::id()))
    }

    #[test]
    fn own_model_reads_writes_and_opens_up() {
        let dir = tmp("own");
        let fs = own_files(&dir);
        let lab = Lab::default();
        // 還沒讀：沒有 info，也不能寫
        assert!(own_view(&lab)["info"].is_null());
        assert_eq!(own_go(&lab, "a".into(), 3, 0)["error"], "先選模型檔");

        let v = own_open(&lab, picked(&fs));
        assert_eq!(
            v["info"]["files"],
            "config.json、model.safetensors、vocab.json"
        );
        assert_eq!(v["info"]["settings"][1]["name"], "d_model");
        assert_eq!(v["info"]["settings"][1]["value"], "16");
        assert!(v["talk"].is_null());
        assert_eq!(v["busy"], false);

        let v = own_go(&lab, "ab".into(), 4, 0);
        let t = &v["talk"];
        assert_eq!(t["count"], 4);
        assert_eq!(t["prompt"], "ab");
        assert!(t["speed"]["rate"].as_str().unwrap().starts_with("每秒 "));
        assert!(t["kv"].as_str().unwrap().ends_with("（5 個 token）"));
        assert_eq!(t["steps"].as_array().unwrap().len(), 4);
        assert_eq!(v["busy"], false);

        // 點開第 2 步：前幾名、注意力（每頭、平均）
        let s = own_do(&lab, "step", 1, 0, 0);
        assert_eq!(s["pos"], 2);
        assert_eq!(
            (s["layers"].as_u64(), s["heads"].as_u64()),
            (Some(2), Some(4))
        );
        assert_eq!(s["before"][0]["picked"], true, "溫度 0 選第一名");
        let l = own_do(&lab, "look", 1, 1, -1);
        assert_eq!(l["cells"].as_array().unwrap().len(), 3);
        assert!(l["say"]
            .as_str()
            .unwrap()
            .starts_with("第 2 層 4 個頭平均："));
        assert!(own_do(&lab, "look", 1, 1, 3)["say"]
            .as_str()
            .unwrap()
            .starts_with("第 2 層第 4 頭："));
        for (a, b, c) in [(9, 0, 0), (1, 5, 0), (1, 0, 4), (-1, 0, 0)] {
            assert!(own_do(&lab, "look", a, b, c).is_null(), "{a} {b} {c}");
        }
        assert!(own_do(&lab, "step", 4, 0, 0).is_null());

        // 種子每次換：溫度 1 寫兩次，紀錄上的種子不一樣
        let a = own_go(&lab, "a".into(), 3, 100)["talk"]["how"].clone();
        let b = own_go(&lab, "a".into(), 3, 100)["talk"]["how"].clone();
        assert_ne!(a, b);

        // 開頭有詞表沒有的字：白話說哪個字
        let v = own_go(&lab, "aZ".into(), 3, 0);
        assert_eq!(v["talk"]["error"], "「Z」不在詞表裡，換掉它再試");

        // 換一個讀不進來的：說原因，原本的留著
        let mut bad = picked(&fs);
        bad.remove(0);
        let v = own_open(&lab, bad);
        assert!(v["error"].as_str().unwrap().starts_with("還少設定檔"));
        assert!(!own_view(&lab)["info"].is_null());

        // 寫的時候不能換模型、不能再寫；按停會停
        let busy = Busy::take(&lab.busy).unwrap();
        assert_eq!(own_open(&lab, picked(&fs))["error"], BUSY);
        assert_eq!(own_go(&lab, "a".into(), 3, 0)["error"], BUSY);
        drop(busy);
        assert!(own_do(&lab, "stop", 0, 0, 0).is_null());
        assert!(lab.stop.load(Ordering::SeqCst));
        assert!(own_do(&lab, "close", 0, 0, 0)["info"].is_null());

        // 寫到一半登出：馬上清空，那次寫完也不放回來，讀到一半的檔讀完也不放回來
        own_open(&lab, picked(&fs));
        own_go(&lab, "ab".into(), 2, 0);
        let busy = Busy::take(&lab.busy).unwrap();
        let writing = lock(&lab.talk).clone();
        let v = own_do(&lab, "close", 0, 0, 0);
        assert!(v["info"].is_null() && v["talk"].is_null(), "在忙也清");
        writing.lock().unwrap().running = true;
        assert!(own_view(&lab)["talk"].is_null(), "舊的那份寫進去也看不到");
        drop(busy);
        let v = own_load(&lab, || {
            assert!(own_do(&lab, "close", 0, 0, 0)["info"].is_null());
            Own::open(picked(&fs))
        });
        assert!(v["info"].is_null(), "讀到一半登出，讀好的不放回來");
        assert!(own_view(&lab)["info"].is_null());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Kotlin 交過來的是 fd：照清單收下來讀，壞的清單不收
    #[cfg(unix)]
    #[test]
    fn own_files_take_fds() {
        use std::os::fd::IntoRawFd;
        let dir = tmp("fd");
        let fs = own_files(&dir);
        let list: Vec<Value> = fs
            .iter()
            .map(|(name, p)| {
                let fd = File::open(p).unwrap().into_raw_fd();
                json!({"name": name, "fd": fd, "size": std::fs::metadata(p).unwrap().len()})
            })
            .collect();
        let got = super::own_files(&Value::Array(list).to_string()).unwrap();
        let lab = Lab::default();
        assert_eq!(own_open(&lab, got)["info"]["vocab"], "字元詞表 5 個");
        for bad in ["{}", "[{\"fd\": -1}]", "[{\"name\": \"a\"}]", "x"] {
            assert!(super::own_files(bad).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
