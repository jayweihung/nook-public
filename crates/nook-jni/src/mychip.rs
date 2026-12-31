//! 我的晶片（#1452，同電腦版 chip/mine.rs）：自己寫一顆，從程式、模擬、合成做到版圖。
//! 清單、草稿、下一步該送什麼都在 `nook_core::mychip`，算在後端；這裡只留那一份、照順序送、轉 JSON 和 PNG。
//! mineStep、mineOpen 會連網，不要在 UI 執行緒叫。鎖只有自己這把，連網和叫別的模組時不拿著。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use jni::objects::{JClass, JString};
use jni::sys::{jbyteArray, jdouble, jlong, jstring};
use jni::JNIEnv;
use nook_core::api::ApiError;
use nook_core::flow;
use nook_core::gds::Layout;
use nook_core::mychip::{start_name, Mine, Tab, FEW_BEATS, MAX_LINES};
use nook_core::write::Tone;
use serde_json::{json, Value};

use crate::{api, api_err, call, chip, fail, guard, journey, lock, string, text, LATE};

static PAGE: LazyLock<Mutex<Page>> = LazyLock::new(Mutex::default);
/// 登出一次加 1：連網到一半登出，回來就丟掉
static LOGIN: AtomicU64 = AtomicU64::new(0);
/// 按了開哪張版圖；晚回來的舊的不要
static SHAPES: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Page {
    /// 開著這一頁
    on: bool,
    /// 從哪一課打開的：返回回那一課
    course: Option<String>,
    m: Mine,
    /// 撥不成的原因
    oops: Option<String>,
    /// 打開的那張版圖：哪一次跑的、哪一站
    shape: Option<(String, String, Arc<Layout>)>,
}

/// 登出、換帳號。放在這台的草稿由 nook_core::sign_out 連資料夾清掉
pub(crate) fn forget() {
    LOGIN.fetch_add(1, Ordering::SeqCst);
    *lock(&PAGE) = Page::default();
}

/// 給 Natasha：開著這頁時跑到哪；他寫的字、名字不帶（資安定的）
pub(crate) fn seen() -> Option<Vec<String>> {
    let g = lock(&PAGE);
    g.on.then(|| g.m.seen())
}

fn tone(t: Tone) -> &'static str {
    match t {
        Tone::Calm => "muted",
        Tone::Busy => "accent",
        Tone::Good => "ok",
        Tone::Bad => "warn",
    }
}

fn line((n, s): (usize, String)) -> String {
    match n {
        0 => s,
        n => format!("第 {n} 行：{s}"),
    }
}

/// 一排選一個的旋鈕
fn knob(what: &str, name: &str, unit: &str, all: &[f64], now: f64) -> Value {
    let one = |v: &f64| json!({"label": format!("{v}{unit}"), "value": v, "on": *v == now});
    json!({"what": what, "name": name, "all": all.iter().map(one).collect::<Vec<_>>()})
}

/// 模擬、合成、版圖那一段
fn stage(g: &Page, t: Tab) -> Value {
    let (m, v) = (&g.m, g.m.stage(t));
    let mut out = json!({
        "key": t.key(), "about": v.about, "say": v.say, "tone": tone(v.tone), "busy": v.busy,
        "can": v.can.is_ok(), "why": v.can.err().filter(|s| !v.busy && !s.is_empty()),
        "again": m.mark(t).is_some(), "errors": v.errors.into_iter().map(line).collect::<Vec<_>>(),
        "log": v.log, "old": v.old,
    });
    if t == Tab::Sim {
        let pins = m.inputs();
        out["pins"] = json!(pins.iter().map(|p| &p.name).collect::<Vec<_>>());
        out["wide"] = json!((pins.iter().filter(|p| p.width > 8))
            .map(|p| &p.name)
            .collect::<Vec<_>>());
        let one = |(i, say): (usize, String)| json!({"i": i, "say": say});
        out["beats"] = json!((m.beats().into_iter())
            .map(|(at, v)| json!({"at": at, "sets": v.into_iter().map(one).collect::<Vec<_>>()}))
            .collect::<Vec<_>>());
        out["few"] = json!(FEW_BEATS);
        out["oops"] = json!(g.oops);
    } else if let (Some(c), Some(d)) = (&m.list.choices, m.draft()) {
        let mut v = vec![knob("clock_ns", "時脈週期", " ns", &c.clock_ns, d.clock_ns)];
        if t == Tab::Layout {
            v.push(knob("util", "塞多滿", "%", &c.util, d.util));
        }
        out["knobs"] = json!(v);
    }
    let Some(r) = m.result(t) else { return out };
    out["open"] = match t {
        Tab::Sim => json!(r.wave().map(|_| "看波形")),
        Tab::Synth => json!(r.netlist().then_some("看電路圖")),
        _ => Value::Null,
    };
    let Some(s) = &r.stages else { return out };
    let all = flow::parts(s, t == Tab::Layout);
    let one = all.len() == 1;
    let parts = all.into_iter().map(|(key, name, v)| {
        let shown = |(run, k, _): &&(String, String, Arc<Layout>)| *run == r.id && k == key;
        json!({
            "key": key, "title": (!one).then_some(name), "rows": v.rows, "pic": v.pic, "notes": v.notes,
            "gds": flow::shape_of(s, key).map(|_| format!("看{name}的版圖")),
            "shape": g.shape.as_ref().filter(shown).is_some(),
        })
    });
    out["parts"] = json!(parts.collect::<Vec<_>>());
    out
}

/// 欄位見 NativeNook.mineView
fn view_of(g: &mut Page) -> Value {
    let next = g.m.wait().map(|(beat, ms)| json!({"beat": beat, "ms": ms}));
    let m = &g.m;
    let (at, error) = crate::llm_map::fetch(&m.at);
    let chip = m.draft().map(|d| {
        let ports = m.ports();
        let port = |p: &nook_core::write::Port| json!([p.name, p.dir_text(), p.width_text()]);
        json!({
            "name": d.name, "top": d.top, "clock": d.clock, "code": d.code, "limit": MAX_LINES,
            "saved": m.saved(), "marks": m.marks(),
            "faults": m.faults().into_iter().map(line).collect::<Vec<_>>(),
            "ports": ports.map(|(p, _)| p.iter().map(port).collect::<Vec<_>>()),
            "ports_old": ports.is_some_and(|p| p.1), "clash": m.clash(),
            "tabs": Tab::ALL.map(|t| {
                let mark = m.mark(t);
                json!({"key": t.key(), "name": t.name(), "on": m.tab == t,
                    "mark": mark.map(|x| x.0), "tone": mark.map(|x| tone(x.1))})
            }),
            "stage": if m.tab == Tab::Code { Value::Null } else { stage(g, m.tab) },
        })
    });
    json!({
        "at": at, "error": error, "on": g.on, "course": g.course, "in": m.on().is_some(), "bad": m.bad(), "next": next,
        "chips": m.list.chips.iter().map(|c| json!({"id": c.id, "name": c.name, "line": c.line()})).collect::<Vec<_>>(),
        "from": m.list.from.iter().map(|x| json!({"key": x, "name": start_name(x)})).collect::<Vec<_>>(),
        "full": m.full(), "chip": chip,
    })
}

/// 還沒存上去的字放在這台
fn keep(g: &mut Page) {
    if let Some(d) = chip::dir() {
        g.m.keep(d);
    }
}

/// 做到了該做的時候：送 `beat` 那一步（連網）。等的時候又動過的不送，回現在的樣子
fn step(beat: u64) -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let want = lock(&PAGE).m.next(beat);
    let got = want.map(|w| (api().and_then(|a| a.eda_mine(&w)), w));
    if let Some((Err(ApiError::Unauthorized), _)) = got {
        return api_err(ApiError::Unauthorized);
    }
    let mut g = lock(&PAGE);
    if LOGIN.load(Ordering::SeqCst) != login {
        return fail(LATE);
    }
    if let Some((got, want)) = got {
        let had = g.m.draft().is_some();
        g.m.got(&want, got);
        // 剛打開：上次沒存上去的接回來
        if let (false, true, Some(d)) = (had, g.m.draft().is_some(), chip::dir()) {
            g.m.restore(d);
        }
        keep(&mut g);
    }
    view_of(&mut g)
}

/// 做了什麼見 NativeNook.mineDo
fn act(what: &str, key: &str, a: f64) -> Value {
    // 課那邊的鎖先放掉再鎖這邊
    let from = (what == "lesson").then(crate::llm_map::chip).flatten();
    let mut g = lock(&PAGE);
    let g = &mut *g;
    let tab = Tab::ALL.into_iter().find(|t| t.key() == key);
    let opened = g.m.on().is_some();
    g.oops = None;
    match what {
        "open" => {
            (g.on, g.course) = (true, None);
            g.m.reload();
        }
        // 課頁按「在我的晶片打開」
        "lesson" => {
            if let Some((key, from)) = from {
                (g.on, g.course) = (true, Some(key));
                g.m.begin(&from);
            }
        }
        "back" if opened && g.course.is_none() => g.m.leave(),
        // 從課來的一次回到那一課
        "back" => {
            g.m.out();
            if opened {
                g.m.leave();
            }
            (g.on, g.course) = (false, None);
        }
        "new" => g.m.create(Some(key).filter(|k| !k.is_empty())),
        "enter" => g.m.enter(key),
        "drop" => g.m.remove(key),
        "again" if opened => g.m.retry(),
        "again" => g.m.reload(),
        "theirs" => g.m.settle(false),
        "ours" => g.m.settle(true),
        "name" => g.m.edit(|d| d.name = key.into()),
        "top" => g.m.edit(|d| d.top = key.into()),
        "clock" => {
            g.m.edit(|d| d.clock = (!key.is_empty()).then(|| key.into()))
        }
        "code" => g.m.edit(|d| d.code = key.into()),
        "clock_ns" => g.m.edit(|d| d.clock_ns = a),
        "util" => g.m.edit(|d| d.util = a),
        // key 是「第幾拍 接腳 值」，值照他打的（可以是 0x1F）
        "poke" => {
            let mut p = key.splitn(3, ' ');
            let mut word = || p.next().unwrap_or_default();
            g.oops = g.m.poke_typed(word(), word(), word()).err();
        }
        "unpoke" => g.m.unpoke(a.max(0.) as usize),
        "tab" => g.m.tab = tab.unwrap_or(g.m.tab),
        "run" => tab.into_iter().for_each(|t| g.m.run(t)),
        "stop" => tab.into_iter().for_each(|t| g.m.stop(t)),
        _ => {}
    }
    keep(g);
    view_of(g)
}

/// 打開一份結果（連網、讀檔）：`key` 是 sim、synth 時開成一個檔，回 chipView；是版圖的某一站時圖放在那一站底下，回 mineView
fn open(key: &str) -> Value {
    let Some(dir) = chip::dir() else {
        return fail("找不到快取資料夾，存不了檔");
    };
    let tab = Tab::RUNS.into_iter().find(|t| t.key() == key);
    let tab = tab.filter(|t| *t != Tab::Layout).unwrap_or(Tab::Layout);
    let got = {
        let g = lock(&PAGE);
        let name = g.m.draft().map(|d| d.name.trim().to_owned());
        g.m.result(tab).cloned().zip(name)
    };
    let Some((run, name)) = got else {
        return fail(LATE);
    };
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    match tab {
        Tab::Synth => chip::open_own(format!("{name} · 電路圖"), || {
            api.eda_netlist_of(&run, dir)
        }),
        Tab::Layout => {
            let (n, login) = (
                SHAPES.fetch_add(1, Ordering::SeqCst) + 1,
                LOGIN.load(Ordering::SeqCst),
            );
            let file = (run.stages.as_ref()).and_then(|s| flow::shape_of(s, key));
            let Some(file) = file else { return fail(LATE) };
            let got = api.eda_artifact(&run, file, dir).and_then(|p| {
                std::panic::catch_unwind(|| Layout::open(&p)).unwrap_or(Err("看不懂這個檔".into()))
            });
            let l = match got {
                Ok(l) => Arc::new(l),
                Err(e) => return fail(format!("版圖打不開：{e}")),
            };
            let mut g = lock(&PAGE);
            if LOGIN.load(Ordering::SeqCst) != login {
                return fail(LATE);
            }
            if SHAPES.load(Ordering::SeqCst) == n {
                g.shape = Some((run.id.clone(), key.into(), l));
            }
            view_of(&mut g)
        }
        _ => {
            let Some(file) = run.wave().map(str::to_owned) else {
                return fail("這次沒有波形");
            };
            chip::open_own(format!("{name} · 波形"), || {
                api.eda_artifact(&run, &file, dir)
            })
        }
    }
}

/// 版圖（kind 是 layout）或那一段的圖（path、clock、jam），w 寬（dp）、dpr 倍
fn png(kind: &str, w: f64, dpr: f64) -> Option<Vec<u8>> {
    if !(w >= 1.0 && dpr > 0.0) {
        return None;
    }
    let g = lock(&PAGE);
    if kind == "layout" {
        let l = g.shape.as_ref()?.2.clone();
        drop(g);
        return journey::layout_png(&l, w, dpr);
    }
    let (h, prims) = journey::plot(g.m.result(g.m.tab)?.stages.as_ref()?, kind, w)?;
    drop(g);
    chip::png_on(w, h, dpr, nook_draw::chip_theme::COLORS.bg, &prims)
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mineView<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(view_of(&mut lock(&PAGE)))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mineStep<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    beat: jlong,
) -> jstring {
    call(env, |_| Ok(text(step(beat.max(0) as u64))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mineDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    key: JString<'l>,
    a: jdouble,
) -> jstring {
    call(env, |env| {
        let (what, key) = (string(env, &what)?, string(env, &key)?);
        Ok(text(act(&what, &key, a)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mineOpen<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    key: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(open(&string(env, &key)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_minePng<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    kind: JString<'l>,
    w: jdouble,
    dpr: jdouble,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let kind = string(env, &kind)?;
        match png(&kind, w, dpr) {
            Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
            None => Ok(std::ptr::null_mut()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 開著才告訴natasha_不帶他寫的字_登出就清() {
        let _one = crate::test_global();
        forget();
        assert_eq!(seen(), None);
        let v = act("open", "", 0.);
        assert_eq!(
            (v["on"].as_bool(), v["in"].as_bool()),
            (Some(true), Some(false))
        );
        assert_eq!(
            (v["at"].as_str(), v["next"]["ms"].is_u64()),
            (Some("idle"), true)
        );
        let list = json!({"chips": [{"id": "c1", "name": "我的祕密計數器"}]});
        lock(&PAGE).m.list = serde_json::from_value(list).unwrap();
        assert_eq!(
            view_of(&mut lock(&PAGE))["chips"][0]["name"],
            "我的祕密計數器"
        );
        let said = seen().expect("開著");
        assert!(!said.join("\n").contains("祕密"), "{said:?}");
        // 返回一次離開這頁；登出連清單也沒了
        assert_eq!(act("back", "", 0.)["on"], false);
        assert_eq!(seen(), None);
        act("open", "", 0.);
        forget();
        assert_eq!((seen(), lock(&PAGE).m.list.chips.len()), (None, 0));
    }
}
