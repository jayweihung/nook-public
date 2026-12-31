//! LLM 頁（模型設計台）：算式和畫面上的字都在 `nook_core::llm`（電腦版同一份），不連網。
//! 設計到哪留在這裡，手機摺開摺合、切頁回來都還在；關掉 App 就從頭。
//!
//! 「跑自己的模型」也在這裡：讀檔、生成、每一步拆開看都在 `nook_core::llm::own`，這裡只轉 JSON。
//! 生成在 Kotlin 的背景執行緒叫 [`own_go`]（會一直算到寫完），畫面另外定時拿 [`own_view`] 畫進度。
//!
//! 「送去訓練」（#1195）：狀態和每一步怎麼說在 `nook_core::llm::train`（電腦版同一份）；連網的一步一步由 Kotlin 叫
//! llmTrainStep，練好的「拿來寫字」下載三個檔交給上面那個跑模型。

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use jni::objects::{JClass, JString};
use jni::sys::{jint, jstring};
use jni::JNIEnv;
use nook_core::llm::own::{Ask, Opening, Own, Picked, Talk};
use nook_core::llm::train::{Tone, Trainer, FILES};
use nook_core::llm::{Desk, HONEST, ROOF};
use serde_json::{json, Value};

use crate::{api, api_err, call, fail, lock, string, text, LATE};

static DESK: LazyLock<Mutex<Desk>> = LazyLock::new(|| Mutex::new(Desk::default()));
/// 設計台讀過這台記的了沒（eda 資料夾 init 時才有，所以第一次用才讀）
static DESK_READ: AtomicBool = AtomicBool::new(false);

/// 設計台：第一次用時接回上次撥到哪（同電腦版，[`Desk::stored`]）
fn desk() -> std::sync::MutexGuard<'static, Desk> {
    let mut g = lock(&DESK);
    if !DESK_READ.load(Ordering::SeqCst) {
        if let Some(d) = crate::chip::dir() {
            *g = Desk::stored(d);
            DESK_READ.store(true, Ordering::SeqCst);
        }
    }
    g
}

/// 撥到哪記在這台，關掉再開接回（[`Desk::store`]）
fn store(d: &Desk) {
    if let Some(dir) = crate::chip::dir() {
        d.store(dir);
    }
}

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

/// 換一個模型：讀不進來回 `{"error"}`。三個檔不齊、設定或詞表不能用時原本的留著；
/// 那些都過了才放掉原本的再讀模型檔（大模型換大模型不會兩份同時佔著），
/// 這時讀不進來回 `{"error", "dropped": true}`，畫面要把原本的拿掉
fn own_open(lab: &Lab, files: Vec<Picked<File>>) -> Value {
    own_load(lab, || Own::check(files))
}

/// [`own_open`] 的本體：`check` 是讀檔前的檢查（測試在這時按登出）
fn own_load<R: Read>(lab: &Lab, check: impl FnOnce() -> Result<Opening<R>, String>) -> Value {
    let Some(_busy) = Busy::take(&lab.busy) else {
        return fail(BUSY);
    };
    let was = lock(&lab.own).1;
    let opening = match check() {
        Ok(o) => o,
        Err(e) => return fail(e),
    };
    // 手機上 684MB 換 684MB，舊的留到讀完會衝到 1.5GB
    let dropped = {
        let mut own = lock(&lab.own);
        let had = own.1 == was && own.0.take().is_some();
        if had {
            *lock(&lab.talk) = Arc::default();
        }
        had
    };
    match opening.read() {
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
        Err(e) if dropped => json!({
            "error": format!("{e}（原本讀進來的那個已經放掉了，要用再選一次）"),
            "dropped": true,
        }),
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

/// 給 Natasha 看的幾行（有送去訓練的那筆，多一行練到哪）
pub fn seen() -> Vec<String> {
    let d = desk();
    let mut out = d.seen();
    out.extend(lock(&TRAIN).as_ref().and_then(|t| t.tell(&d)));
    out
}

/// 送去訓練：在跑、練完的那筆。第一次用才建，建的時候接回上次記的那筆（eda/train/last.json）
static TRAIN: Mutex<Option<Trainer>> = Mutex::new(None);
/// 登出一次加 1：連網到一半登出，回來就丟掉
static TRAIN_LOGIN: AtomicU64 = AtomicU64::new(0);

fn trainer(g: &mut Option<Trainer>) -> &mut Trainer {
    g.get_or_insert_with(|| Trainer::new(crate::chip::dir().map(Path::to_path_buf)))
}

/// 登出、換帳號：在跑的那筆不再看（記的那筆跟著快取一起清）
pub(crate) fn forget_train() {
    TRAIN_LOGIN.fetch_add(1, Ordering::SeqCst);
    *lock(&TRAIN) = None;
}

/// 畫面要的：`nook_core::llm::train::View` 的欄位，加 ticking（正在停、等 429 倒數，每秒重畫）
fn train_json(t: &Trainer, d: &Desk) -> Value {
    let now = Instant::now();
    let v = t.view(d, now);
    json!({
        "tone": match v.tone {
            Tone::Calm => "calm",
            Tone::Busy => "busy",
            Tone::Good => "good",
            Tone::Bad => "bad",
        },
        "say": v.say,
        "busy": v.busy,
        "stopping": v.stopping,
        "cancel": v.cancel,
        "send": v.send,
        "why_not": v.why_not,
        "hint": v.hint,
        "facts": v.facts,
        "usable": v.usable,
        "unusable": v.unusable,
        "ticking": t.ticking(now),
        // 要接著叫 train_step：有在跑的，或要查一次清單（沒記的、練完的）
        "pump": t.wants(),
    })
}

/// 現在怎樣（不連網）
fn train_view() -> Value {
    let d = desk();
    let mut g = lock(&TRAIN);
    train_json(trainer(&mut g), &d)
}

/// `send`（送旋鈕現在這份）、`stop`（取消）；回的同 [`train_view`]，接著要叫 [`train_step`]
fn train_do(what: &str) -> Value {
    let d = desk();
    let mut g = lock(&TRAIN);
    let t = trainer(&mut g);
    match what {
        "send" => _ = t.send(&d, Instant::now()),
        "stop" => _ = t.stop(Instant::now()),
        _ => {}
    }
    train_json(t, &d)
}

/// 送出去、看練到哪、取消的一步（連網，會先等一下）；沒有要做的（另一步在跑、沒有在練的）是 {"stale":true}
fn train_step() -> Value {
    let login = TRAIN_LOGIN.load(Ordering::SeqCst);
    let stale = || json!({ "stale": true });
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let Some((want, ms)) = trainer(&mut lock(&TRAIN)).ask() else {
        return stale();
    };
    std::thread::sleep(Duration::from_millis(ms));
    let got = api.eda_train(&want);
    let d = desk();
    let mut g = lock(&TRAIN);
    if TRAIN_LOGIN.load(Ordering::SeqCst) != login {
        return stale();
    }
    let t = trainer(&mut g);
    t.got(&want, got, Instant::now());
    train_json(t, &d)
}

/// 拿來寫字（連網、下載）：設定、模型、詞表下載下來核過 sha256，交給跑模型；回的同 [`own_view`]，不行是 {"error"}
fn train_use() -> Value {
    let login = TRAIN_LOGIN.load(Ordering::SeqCst);
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let Some(dir) = crate::chip::dir() else {
        return fail("找不到快取資料夾，存不了模型檔");
    };
    let Some(got) = lock(&TRAIN).as_ref().and_then(|t| t.usable().cloned()) else {
        return fail("這筆沒有練好的模型可以拿");
    };
    let paths = match api.train_files(&got, dir) {
        Ok(p) => p,
        Err(e) => return fail(format!("模型檔沒拿到：{e}")),
    };
    if TRAIN_LOGIN.load(Ordering::SeqCst) != login {
        return fail(LATE);
    }
    let files = (paths.iter().zip(FILES))
        .map(|(p, name)| {
            let file = File::open(p)?;
            Ok(Picked {
                name: name.to_string(),
                size: file.metadata()?.len(),
                file,
            })
        })
        .collect::<std::io::Result<Vec<_>>>();
    match files {
        Ok(fs) => own_open(&LAB, fs),
        Err(e) => fail(format!("下載的模型檔打不開：{e}")),
    }
}

/// LLM 學習路開了一站（#1195，同電腦版 llm_open）：設計台擺成那站的起點（站帶的 nook-llm 設定）；讀不懂的不動，回原因
pub(crate) fn open(v: &Value) -> Result<(), String> {
    let mut d = desk();
    d.enter(v)?;
    store(&d);
    Ok(())
}

/// LLM 全圖（#1195，llm_map.rs）：照課擺設計台、記下撥過的
pub(crate) fn with_desk<R>(f: impl FnOnce(&mut Desk) -> R) -> R {
    let mut d = desk();
    let r = f(&mut d);
    store(&d);
    r
}

/// 屋頂線圖多高（dp）
const ROOF_H: f64 = 240.;

pub(crate) fn roof_png(w: f64, dpr: f64, c: &nook_draw::wave::WaveColors) -> Option<Vec<u8>> {
    if !(w >= 1.0 && dpr > 0.0) {
        return None;
    }
    let (machine, roof) = desk().roof();
    let m = nook_draw::wiki_chart::EstMeasurer;
    let all = nook_draw::math::roof_chart(&roof, machine, w, ROOF_H, c, &m);
    crate::chip::png_on(w, ROOF_H, dpr, c.c.bg, &all)
}

/// LLM 學習路這站要看設計台的哪一塊（同電腦版 llm_look），欄位同 llmView 的那幾塊：
/// params 是總參數那塊 {total,parts}、flops 是 {flops}、kv 是推論那組、roof 是瓶頸那組 {facts}；都帶 kind 和 bad（設定不行，數字是上一份可以用的）。
/// 不認得的、沒有那組是 null
pub(crate) fn look(kind: &str) -> Value {
    let v = desk().view();
    let mut out = match kind {
        "params" => json!({"total": v.total, "parts": v.parts}),
        "flops" => json!({"flops": v.flops}),
        "kv" | "roof" => {
            let name = if kind == "kv" { "推論" } else { ROOF };
            match v.groups.iter().find(|g| g.name == name) {
                Some(g) => json!({"facts": g.facts}),
                None => return Value::Null,
            }
        }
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
    call(env, |_| Ok(text(json(&desk()))))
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
        let mut d = desk();
        act(&mut d, &what, a, b);
        // 登出時（new）不寫：記的檔跟晶片的下載一起刪了
        if what != "new" {
            store(&d);
        }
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

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_llmTrain<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(train_view())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_llmTrainDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
) -> jstring {
    call(env, |env| {
        let what = string(env, &what)?;
        Ok(text(train_do(&what)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_llmTrainStep<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(train_step())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_llmTrainUse<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(train_use())))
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
        assert!(v["dropped"].is_null());
        assert!(!own_view(&lab)["info"].is_null());

        // 檢查都過、模型檔讀到一半壞了：原本的已經放掉（不跟新的同時佔著），說一聲
        let cut = dir.join("cut.safetensors");
        let whole = std::fs::read(&fs[1].1).unwrap();
        std::fs::write(&cut, &whole[..whole.len() - 8]).unwrap();
        let mut bad = picked(&fs);
        bad[1] = Picked {
            name: "cut.safetensors".into(),
            size: 0,
            file: File::open(&cut).unwrap(),
        };
        let v = own_open(&lab, bad);
        assert_eq!(v["dropped"], true, "{v}");
        assert!(v["error"].as_str().unwrap().contains("已經放掉了"), "{v}");
        assert!(own_view(&lab)["info"].is_null());
        assert!(!own_open(&lab, picked(&fs))["info"].is_null());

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
            Own::check(picked(&fs))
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

    /// 假後端：照第一行回；收到的（第一行和 body）記下來
    fn serve_train(
        reply: impl Fn(&str) -> (&'static str, Vec<u8>) + Send + Sync + 'static,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (log, reply) = (seen.clone(), Arc::new(reply));
        std::thread::spawn(move || {
            for s in l.incoming() {
                let (mut s, log, reply) = (s.unwrap(), log.clone(), reply.clone());
                std::thread::spawn(move || {
                    let mut got = Vec::new();
                    let mut buf = [0u8; 8192];
                    // 讀完標頭和 Content-Length 那麼長的 body
                    let body_at = loop {
                        let n = s.read(&mut buf).unwrap_or(0);
                        got.extend_from_slice(&buf[..n]);
                        if let Some(i) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                        if n == 0 {
                            return;
                        }
                    };
                    let head = String::from_utf8_lossy(&got[..body_at]).to_lowercase();
                    let len = (head.lines())
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|n| n.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    while got.len() < body_at + len {
                        let n = s.read(&mut buf).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        got.extend_from_slice(&buf[..n]);
                    }
                    let line = head.lines().next().unwrap_or("").to_string();
                    let body = String::from_utf8_lossy(&got[body_at..]).into_owned();
                    lock(&log).push(format!("{line} {body}"));
                    let (status, out) = reply(&line);
                    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len());
                    let _ = s.write_all(&out);
                });
            }
        });
        (site, seen)
    }

    // mutation：取消鈕沒在練時能按 → busy 對不上；送的不是旋鈕那份 → 找不到 nook-llm；
    // 拿來寫字沒交給跑模型 → info 是 null；登出不清 → 還在 busy
    #[test]
    fn 送去訓練_送出_練好_拿來寫字_登出從頭() {
        use sha2::{Digest, Sha256};
        let _g = crate::test_global();
        crate::test_cache();
        crate::set_token("http://127.0.0.1:9", None).unwrap();
        act(&mut desk(), "new", 0, 0);
        act(&mut desk(), "begin", 0, 0); // 小字母：詞表跟訓練資料一樣才送得出去
        own_do(&LAB, "close", 0, 0, 0);
        let v = train_view();
        assert_eq!(
            (&v["busy"], &v["send"], &v["cancel"]),
            (&json!(false), &json!(true), &json!("取消訓練"))
        );
        let files: Vec<(String, Vec<u8>)> = (own_files(&tmp("train-src")).into_iter())
            .map(|(n, p)| (n, std::fs::read(p).unwrap()))
            .collect();
        let arts: Vec<Value> = (files.iter())
            .map(|(n, b)| json!({"name": n, "size": b.len(), "sha256": format!("{:x}", Sha256::digest(b))}))
            .collect();
        let done = json!({"id": "run9", "status": "done", "artifacts": arts, "model_url": "/m",
            "result": {"status": "done", "steps": 40, "train_s": 12.5, "loss": 1.25}, "worker": {"online": true, "reason": null}})
        .to_string();
        let (site, asked) = serve_train(move |line| {
            if line.starts_with("post /api/v1/eda/runs ") {
                return ("202 Accepted", br#"{"id":"run9","status":"queued","worker":{"online":true,"busy":false,"reason":null}}"#.to_vec());
            }
            if line.starts_with("get /api/v1/eda/runs/run9 ") {
                return ("200 OK", done.clone().into_bytes());
            }
            for (n, b) in &files {
                if line.starts_with(&format!(
                    "get /api/v1/eda/runs/run9/artifacts/{} ",
                    n.to_lowercase()
                )) {
                    return ("200 OK", b.clone());
                }
            }
            ("404 Not Found", b"{}".to_vec())
        });
        crate::set_token(&site, Some("k".into())).unwrap();
        let v = train_do("send");
        assert_eq!((&v["busy"], &v["send"]), (&json!(true), &json!(false)));
        train_step(); // 送出去
        assert!(lock(&TRAIN).as_ref().unwrap().busy());
        let v = train_step(); // 讀進度：練好了
        assert_eq!((&v["busy"], &v["usable"]), (&json!(false), &json!(true)));
        assert!(
            v["say"].as_str().unwrap().starts_with("練好了：40 步"),
            "{v}"
        );
        assert!(seen().iter().any(|l| l.starts_with("送去訓練：練好了")));
        let sent = lock(&asked).clone();
        let body: Value = serde_json::from_str(
            sent[0]
                .split_once(" {")
                .map(|x| x.1)
                .map(|b| format!("{{{b}"))
                .unwrap()
                .as_str(),
        )
        .unwrap();
        assert_eq!(
            (&body["flow"], &body["design"]),
            (&json!("train"), &json!("llm"))
        );
        assert_eq!(body["config"]["model"]["format"], "nook-llm");
        assert_eq!(body.as_object().unwrap().len(), 3, "只送這三樣");
        let own = train_use();
        assert!(!own["info"].is_null(), "{own}");
        // 登出：那筆不再看
        crate::set_token("http://127.0.0.1:9", None).unwrap();
        assert_eq!(train_view()["usable"], false);
        own_do(&LAB, "close", 0, 0, 0);
    }

    // mutation：sign_out 不叫 forget_train → 回覆到了 busy、last.json 寫回、下一個帳號接著看 runold
    #[test]
    fn 等送出回覆時按登出_晚回來的丟掉_下一個帳號從頭() {
        let _g = crate::test_global();
        crate::test_cache();
        crate::set_token("http://127.0.0.1:9", None).unwrap();
        act(&mut desk(), "new", 0, 0);
        act(&mut desk(), "begin", 0, 0); // 小字母：詞表跟訓練資料一樣才送得出去
        let (site, _asked) = serve_train(|line| {
            if line.starts_with("post /api/v1/eda/runs ") {
                std::thread::sleep(Duration::from_millis(800));
                return (
                    "202 Accepted",
                    br#"{"id":"runold","status":"queued"}"#.to_vec(),
                );
            }
            ("404 Not Found", b"{}".to_vec())
        });
        crate::set_token(&site, Some("k".into())).unwrap();
        assert_eq!(train_do("send")["busy"], true);
        let step = std::thread::spawn(train_step);
        std::thread::sleep(Duration::from_millis(300));
        let _ = crate::sign_out();
        assert_eq!(step.join().unwrap()["stale"], true, "晚回來的丟掉");
        let dir = crate::chip::dir().unwrap();
        assert!(
            nook_core::llm::train::kept(dir).is_none(),
            "last.json 不寫回"
        );
        crate::set_token(&site, Some("k2".into())).unwrap();
        let v = train_view();
        assert_eq!((&v["busy"], &v["send"]), (&json!(false), &json!(true)));
    }
}
