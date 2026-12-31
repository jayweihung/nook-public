//! LLM 全圖和課頁（#1195，同電腦版 llm/map.rs）：LLM 頁打開先是全圖，點一課進課頁。
//! 全圖、課、狀態、每課撥過的設計台都在 `nook_core::llm::map`（電腦版同一份），這裡只轉 JSON。
//! 課的題、判題、答了什麼沿用 LLM 學習路那條（journey.rs 的 LLM 那份）。
//! 先鎖 journey.rs 的，再鎖這裡的，再鎖 llm.rs 的設計台；這裡鎖著時不叫 journey.rs。
//! mapLoad、mapLesson 會連網，不要在 UI 執行緒叫；晚回來的不蓋掉後送的（Tour 的號碼）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use jni::objects::{JClass, JString};
use jni::sys::{jint, jstring};
use jni::JNIEnv;
use nook_core::api::ApiError;
use nook_core::eda::Leaf;
use nook_core::journey::LLM;
use nook_core::lab::Course;
use nook_core::llm::map::{home, Bpe, Fetch, Lesson, Make, Map, Tour, CHIP, MYTH, MYTH_OPEN, NOTE};
use nook_core::natasha::{ChipAt, NO_FILE};
use serde_json::{json, Value};

use crate::{api, api_err, call, lock, string, text};

static MAP: LazyLock<Mutex<Seat>> = LazyLock::new(Mutex::default);
/// 登出一次加 1：連網到一半登出，回來就丟掉
static LOGIN: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Seat {
    tour: Tour,
    /// BPE 走到第幾步（換課從頭）
    bpe: usize,
    /// 答過題、開過課：回全圖時再拿一次
    stale: bool,
    /// 開課時拿到的號碼和哪課：mapLesson 照它拿
    want: Option<(u64, String)>,
    /// 停在這課的「從原理推」那頁
    leaf: bool,
}

/// 登出、換帳號
pub(crate) fn forget() {
    LOGIN.fetch_add(1, Ordering::SeqCst);
    *lock(&MAP) = Seat::default();
    crate::llm_math::forget();
}

/// 學習路的站要擺設計台：開著的課撥到哪先記下來
pub(crate) fn hold() {
    let mut g = lock(&MAP);
    crate::llm::with_desk(|d| g.tour.hold(d));
}

/// 畫面上看得到設計台的數字（同電腦版 desk_seen）；切到設計台那頁由畫面說
pub(crate) fn on_desk() -> bool {
    lock(&MAP).tour.on_desk()
}

/// 給 Natasha：全圖、開著一課時她看得到的（同電腦版 map_seen），算晶片頁那條的 llm-from-scratch
pub(crate) fn seen() -> Option<(ChipAt, Vec<String>)> {
    let g = lock(&MAP);
    let mut say = g.tour.seen()?;
    say.extend((g.tour.open.iter()).flat_map(|k| crate::llm_math::seen(k)));
    let sheet = (g.tour.lesson.as_ref()).filter(|_| g.leaf);
    if let Some((title, _)) = sheet.and_then(Lesson::derivation) {
        say.extend(Leaf::Derive.say(&title));
    }
    let at = ChipAt {
        design: g.tour.open.as_deref().map_or(LLM, home).into(),
        file: NO_FILE.into(),
        lesson: g.tour.open.clone(),
        ..Default::default()
    };
    Some((at, say))
}

pub(crate) fn fetch(f: &Fetch) -> (&'static str, Option<&str>) {
    match f {
        Fetch::Idle => ("idle", None),
        Fetch::Wait => ("wait", None),
        Fetch::Gone => ("gone", None),
        Fetch::Fail(e) => ("fail", Some(e)),
        Fetch::Done => ("done", None),
    }
}

fn credits(all: &[nook_core::llm::map::Credit]) -> Vec<Value> {
    (all.iter())
        .map(|c| {
            let line = [c.title.as_str(), c.license.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            json!({"line": line, "url": c.url})
        })
        .collect()
}

/// 全圖那頁要的字：最上面那塊、每條軌；`head` 是最上面那行（晶片全圖也用這支）
pub(crate) fn whole(m: &Map, head: String) -> Value {
    json!({
        "title": m.title, "one": m.one, "progress": m.progress(), "head": head,
        "next": m.next_line().unwrap_or_else(|| "全部的課都上完了".into()), "now": m.now(),
        "again": m.again_line(),
        "due": m.due().iter().map(|a| {
            let q: String = a.q.chars().take(24).collect();
            let q = if q.chars().count() < a.q.chars().count() { format!("{q}…") } else { q };
            json!({"lab": a.lab, "lesson": a.lesson, "label": q})
        }).collect::<Vec<_>>(),
        "rails": m.rails(),
        "credits": credits(&m.credits),
    })
}

/// BPE 那塊：第 `at` 步每個詞切成幾塊，新合的那塊 new 是 true
fn bpe(x: &Bpe, at: usize) -> Value {
    let last = x.steps.len().saturating_sub(1);
    let at = at.min(last);
    let s = &x.steps[at];
    let merged = format!("{}{}", s.pair.0, s.pair.1);
    json!({
        "text": format!("「{}」", x.text), "at": at, "last": last, "line": x.line(at),
        "words": s.words.iter().map(|w| w.iter().map(|p| json!({"t": p, "new": at > 0 && *p == merged})).collect::<Vec<_>>()).collect::<Vec<_>>(),
    })
}

/// 課頁要的字；題目另外從 journey.rs 補（`labs`）
/// 開著的課在哪張全圖上，拿來看一下
fn atlas<T>(t: &Tour, f: impl FnOnce(Option<&Map>) -> T) -> T {
    crate::chip_map::with(|chip| f(t.atlas(chip)))
}

/// 這題是開著的課的：在哪個範例底下
pub(crate) fn lab_home(lab: &str) -> Option<&'static str> {
    lock(&MAP).tour.lab_home(lab)
}

/// 開著的課擺好的那張桌子（lab.rs 打開）
pub(crate) fn bench() -> Option<Course> {
    let g = lock(&MAP);
    let l = (g.tour.lesson.as_ref()).filter(|l| l.build.kind == Make::Bench)?;
    Some(Course {
        key: l.key.clone(),
        title: l.title.clone(),
        params: l.build.params.clone(),
    })
}

/// 開著的課要在「我的晶片」開哪個範例起頭的：(課, 範例)
pub(crate) fn chip() -> Option<(String, String)> {
    let g = lock(&MAP);
    let l = g.tour.lesson.as_ref()?;
    Some((l.key.clone(), l.build.chip()?.to_owned()))
}

fn lesson(g: &Seat, l: &Lesson) -> Value {
    let (needs, (prev, next)) = atlas(&g.tour, |map| {
        let name = |k: &String| map.map_or_else(|| k.clone(), |m| m.name(k));
        let needs: Vec<_> = l.needs.iter().map(name).collect();
        (needs.join("、"), g.tour.near(map))
    });
    let b = &l.build;
    let kind = match b.kind {
        Make::Desk => "desk",
        Make::Bpe => "bpe",
        Make::Attn => "attn",
        Make::Math(_) => "math",
        Make::Bench => "bench",
        Make::Chip => "chip",
        Make::None => "none",
    };
    let look = match b.kind {
        Make::Desk | Make::Attn => crate::llm::look(b.look()),
        _ => Value::Null,
    };
    let done = crate::lab::done(&l.key);
    let tasks = b.tasks().into_iter().enumerate();
    let tasks: Vec<_> = tasks
        .map(|(i, s)| json!({"say": s, "done": done.get(i) == Some(&true)}))
        .collect();
    let read = (l.read.iter())
        .filter(|r| r.kind == "wiki" && !r.slug.is_empty())
        .map(|r| json!({"slug": r.slug, "title": if r.title.is_empty() { &r.slug } else { &r.title }}));
    json!({
        "key": l.key, "no": l.no, "title": l.title,
        "needs": (!l.needs.is_empty()).then(|| format!("先學過：{needs}")),
        "goal": (!l.goal.is_empty()).then(|| format!("學完：{}", l.goal)),
        "note": (!l.note.is_empty()).then(|| json!({"name": NOTE, "paras": l.notes()})),
        "myth": (!l.myth.is_empty()).then(|| json!({"name": MYTH, "open": MYTH_OPEN, "text": l.myth})),
        "problem": if l.problem.is_empty() { "（這課的問題還沒寫）" } else { &l.problem },
        "build": {
            "kind": kind, "say": b.say, "look": look, "desk": g.tour.desk_says(),
            "bpe": b.bpe().map(|x| bpe(&x, g.bpe)),
            "math": matches!(b.kind, Make::Math(_) | Make::Bench).then(|| json!({
                "guess": b.guess(), "steps": b.steps(), "formula": b.formula(),
                "parts": crate::llm_math::parts(&l.key), "table": crate::llm_math::table(&l.key),
            })),
            "tasks": tasks,
        },
        "derive": l.derivation().map(|(title, _)| title),
        "real": l.real.as_ref().map(|x| json!({
            "name": l.real_name(),
            "title": x.title, "cols": x.cols, "rows": x.rows, "note": x.note, "link": x.link(),
        })),
        "keep": l.keep,
        "terms": l.terms.iter().map(|t| json!({"term": t.term, "one": t.one})).collect::<Vec<_>>(),
        "read": read.collect::<Vec<_>>(),
        "credits": credits(&l.cited()),
        "prev": prev, "next": next,
    })
}

/// 開著的課的「從原理推」，排成網頁（同 chipLeaf）；沒有是 null
fn leaf() -> Value {
    let page = {
        let t = &lock(&MAP).tour;
        (t.lesson.as_ref().filter(|_| t.open.is_some())).and_then(Lesson::derivation)
    };
    page.map_or(Value::Null, |(title, md)| {
        crate::wiki::plain_page(&title, &md)
    })
}

/// 現在的樣子（欄位見 NativeNook.mapView）
fn view_of(g: &Seat, labs: Vec<Value>) -> Value {
    let t = &g.tour;
    let (map_at, map_err) = fetch(&t.map_at);
    let (lesson_at, lesson_err) = fetch(&t.lesson_at);
    let title = match t.lesson.as_ref() {
        Some(l) => l.name(),
        None => (t.open.as_ref())
            .and_then(|k| atlas(t, |m| m?.find(k)))
            .map_or_else(String::new, |b| b.title),
    };
    let mut l = t.lesson.as_ref().map(|l| lesson(g, l));
    if let Some(l) = &mut l {
        l["labs"] = json!(labs);
    }
    json!({
        "map_at": map_at, "map_error": map_err, "map": t.map.as_ref().map(|m| whole(m, m.head())),
        "open": t.open, "title": title, "lesson_at": lesson_at, "lesson_error": lesson_err,
        "lesson": l, "leaf": g.leaf, "stale": g.stale, "ask": t.ask(),
        "chip": t.open.as_deref().is_some_and(|k| home(k) == CHIP),
    })
}

/// 現在的樣子；開著的課的題從 journey.rs 補（先放開這裡再叫它）
pub fn view() -> Value {
    let due: Vec<String> = {
        let g = lock(&MAP);
        atlas(&g.tour, |m| {
            m.map_or(vec![], |m| m.due().iter().map(|a| a.lab.clone()).collect())
        })
    };
    let labs = crate::journey::llm_labs(&due);
    view_of(&lock(&MAP), labs)
}

/// 拿全圖（連網）。拿過的先留著畫，拿不到寫原因
pub fn load() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let n = {
        let mut g = lock(&MAP);
        g.stale = false;
        g.tour.ask_map()
    };
    let got = api().and_then(|a| a.llm_map());
    if let Err(ApiError::Unauthorized) = got {
        return api_err(ApiError::Unauthorized);
    }
    {
        let mut g = lock(&MAP);
        if LOGIN.load(Ordering::SeqCst) != login {
            return crate::fail(crate::LATE);
        }
        g.tour.got_map(n, got);
    }
    view()
}

/// 拿 mapDo("open") 開的那課（連網）；後端記下看到這課（沒記成不吵）
pub fn fetch_lesson() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let Some((n, key)) = lock(&MAP).want.clone() else {
        return view();
    };
    if !lock(&MAP).tour.review {
        crate::journey::llm_mark(&key);
    }
    let got = api().and_then(|a| a.llm_lesson(&key));
    if let Err(ApiError::Unauthorized) = got {
        return api_err(ApiError::Unauthorized);
    }
    if LOGIN.load(Ordering::SeqCst) != login {
        return crate::fail(crate::LATE);
    }
    took(n, &key, got);
    view()
}

/// 課回來了：算數就照課擺設計台，課的題交給學習路那條
fn took(n: u64, key: &str, got: Result<Option<Lesson>, ApiError>) {
    let labs = {
        let mut g = lock(&MAP);
        let g = &mut *g;
        if !g.tour.got_lesson(n, key, got) {
            return;
        }
        crate::llm::with_desk(|d| g.tour.place(d));
        if let Some(l) = &g.tour.lesson {
            crate::llm_math::open(l);
        }
        g.tour.lesson.as_ref().map_or(vec![], |l| l.labs.clone())
    };
    crate::journey::llm_more(labs);
}

/// 不連網的操作：open（`key` 那課，接著叫 mapLesson）、review（同 open，從「今天再考」來的，不記成看到這課）、close（回全圖；stale 是要再拿一次全圖）、
/// redo（`key` 那題今天再考，之前答的不算）、bpe（a＝走到第幾步）、reset-desk（設計台回這課的起點）、answered（答了一題）
fn act(what: &str, key: &str, a: i32) -> Value {
    if what == "redo" {
        crate::journey::llm_redo(&[key.to_owned()]);
        return view();
    }
    let clear = {
        let mut g = lock(&MAP);
        let g = &mut *g;
        match what {
            "open" | "review" if !key.is_empty() => {
                let fresh = g.tour.open.as_deref() != Some(key);
                if fresh {
                    g.bpe = 0;
                }
                g.leaf = false;
                // 換課：設計台上一課撥到哪記下來
                crate::llm::with_desk(|d| g.tour.hold(d));
                g.stale = true;
                let n = g.tour.ask_lesson(key);
                g.tour.review |= what == "review";
                g.want = Some((n, key.to_owned()));
                fresh
            }
            "close" => {
                crate::llm::with_desk(|d| g.tour.close(d));
                g.want = None;
                g.leaf = false;
                true
            }
            "leaf" => {
                g.leaf = Leaf::of(key) == Some(Leaf::Derive);
                false
            }
            "bpe" => {
                g.bpe = a.max(0) as usize;
                false
            }
            "reset-desk" => {
                let l = g
                    .tour
                    .lesson
                    .as_ref()
                    .filter(|l| l.build.kind == Make::Desk);
                if let Some(l) = l {
                    let _ = crate::llm::open(l.build.design());
                }
                false
            }
            "answered" => {
                g.stale = true;
                false
            }
            _ => false,
        }
    };
    if clear {
        crate::journey::llm_more(vec![]);
    }
    view()
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mapLoad<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(load())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mapView<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(view())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mapLesson<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(fetch_lesson())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mapDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    key: JString<'l>,
    a: jint,
) -> jstring {
    call(env, |env| {
        let (what, key) = (string(env, &what)?, string(env, &key)?);
        Ok(text(act(&what, &key, a)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mapLeaf<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(leaf())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mapAsk<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(lock(&MAP).tour.ask()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn got_map(m: Option<Map>) -> Value {
        let n = lock(&MAP).tour.ask_map();
        lock(&MAP).tour.got_map(n, Ok(m));
        view()
    }

    /// 開一課：課的題接到學習路那條（判題找得到）、課頁帶得出題目；回全圖題目收掉、要再拿一次全圖
    #[test]
    fn 全圖_開課_題目接得上() {
        let _g = crate::test_global(); // 登出、學習路的測試會清掉同一份
        forget();
        let v = got_map(Some(nook_core::llm::map::sample()));
        assert_eq!(v["map_at"], "done", "{v}");
        assert!(
            v["map"]["rails"].as_array().is_some_and(|r| r.len() >= 5),
            "{v}"
        );
        assert!(
            v["map"]["head"]
                .as_str()
                .is_some_and(|s| s.starts_with("我的模型")),
            "{v}"
        );
        // 在全圖上問 Natasha：帶全圖，不帶設計台的數字；切到設計台那頁才帶設計台（同電腦版）
        crate::journey::forget();
        let see = |here: Value| crate::natasha::seeing(&here);
        let s = see(json!({"screen": "llm", "desk": false}));
        assert_eq!(s.screen, "chip");
        assert!(s.visible[0].starts_with("LLM 全圖：做完"), "{s:?}");
        assert!(!s.visible.iter().any(|l| l.contains("設計台")), "{s:?}");
        let s = see(json!({"screen": "llm", "desk": true}));
        assert_eq!(s.screen, "natasha");
        assert!(s.visible[0].starts_with("模型設計台"), "{s:?}");
        let v = act("open", "tokens", 0);
        assert_eq!(v["lesson_at"], "wait");
        assert_eq!(v["open"], "tokens");
        let n = lock(&MAP).want.clone().unwrap().0;
        let l = serde_json::from_value(json!({
            "key": "tokens", "no": "1.1", "title": "字怎麼變成數字", "problem": "電腦只認數字",
            "goal": "會切字", "note": "一段。\n\n二段。", "myth": "一個字一塊",
            "sources": [{"title": "論文", "url": "https://arxiv.org/abs/1"}],
            "build": {"kind": "magic", "say": "看就好"},
            "labs": [{"id": "tok-1", "kind": "calc", "q": "幾塊？", "unit": "塊"}],
            "derive": {"title": "從位元推", "md": "$$2^8 = 256$$"},
        }))
        .unwrap();
        took(n, "tokens", Ok(Some(l)));
        let v = view();
        assert_eq!(v["lesson_at"], "done", "{v}");
        assert_eq!(v["title"], "第 1.1 課：字怎麼變成數字");
        assert_eq!(v["lesson"]["labs"][0]["id"], "tok-1", "{v}");
        assert_eq!(v["lesson"]["goal"], "學完：會切字");
        assert_eq!(v["lesson"]["note"]["paras"], json!(["一段。", "二段。"]));
        assert_eq!(v["lesson"]["myth"]["text"], "一個字一塊");
        assert_eq!(v["lesson"]["credits"][0]["line"], "論文");
        // 不認得的動手種類當沒有
        assert_eq!(v["lesson"]["build"]["kind"], "none");
        // 「從原理推」那頁：Natasha 知道停在那裡，換課、回全圖就收起來
        assert_eq!(v["lesson"]["derive"], "從位元推");
        assert_eq!(act("leaf", "derive", 0)["leaf"], true);
        assert!(leaf()["html"].as_str().unwrap().contains("從位元推"));
        let s = see(json!({"screen": "llm", "desk": false}));
        assert!(
            s.visible.iter().any(|l| l.contains("正在看「從原理推」")),
            "{s:?}"
        );
        let v = act("close", "", 0);
        assert!(v["open"].is_null() && v["leaf"] == false, "{v}");
        assert!(leaf().is_null());
        assert_eq!(v["stale"], true);
        assert!(crate::journey::llm_labs(&[]).is_empty());
        forget();
    }

    /// 晚回來的課不算：開了 A 又開 B，A 回來不蓋掉
    #[test]
    fn 晚回來的課不算() {
        let _g = crate::test_global();
        forget();
        got_map(Some(nook_core::llm::map::sample()));
        act("open", "tokens", 0);
        let a = lock(&MAP).want.clone().unwrap().0;
        act("open", "attention", 0);
        let l = serde_json::from_value(json!({"key": "tokens", "title": "切字"})).unwrap();
        took(a, "tokens", Ok(Some(l)));
        let v = view();
        assert_eq!(v["open"], "attention");
        assert_eq!(v["lesson_at"], "wait", "{v}");
        forget();
    }

    /// 從「今天再考」進一課不記成看到這課（「下一課」不動）；再試一次也一樣，換一課才照記
    #[test]
    fn 再考不動下一課() {
        let _g = crate::test_global();
        forget();
        got_map(Some(nook_core::llm::map::sample()));
        let mark = |what, key| {
            act(what, key, 0);
            !lock(&MAP).tour.review
        };
        assert!(!mark("review", "tokens"));
        assert!(!mark("open", "tokens"), "再試一次");
        assert!(mark("open", "attention"), "按下一課");
        act("review", "tokens", 0);
        act("close", "", 0);
        assert!(mark("open", "tokens"), "回全圖自己點進來");
        forget();
    }

    /// 後端沒有全圖：gone（照舊畫設計台和學習路），不是錯
    #[test]
    fn 後端沒有全圖_是_gone() {
        let _g = crate::test_global();
        forget();
        let v = got_map(None);
        assert_eq!(v["map_at"], "gone", "{v}");
        assert!(v["map"].is_null());
        forget();
    }
}
