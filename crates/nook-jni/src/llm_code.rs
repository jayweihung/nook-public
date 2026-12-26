//! LLM 程式練習（#1210，同電腦版 llm/code.rs）：全圖底下列題目，點一題寫 Python、試跑、送出。
//! 寫到哪、送出去跑到哪、結果怎麼說在 `nook_core::llm::code`（電腦版同一份），這裡只轉 JSON。
//! 他打的字只存在這台（eda/code/<題號>.py），不寫進 log；開著這一題問 Natasha 的那一次會帶上。
//! codeLoad、codeStep 會連網，不要在 UI 執行緒叫。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use nook_core::api::ApiError;
use nook_core::eda::error_text;
use nook_core::llm::code::{self as cd, Board, Code, Mark, Mode, Tone};
use nook_core::llm::parts::Piece;
use nook_core::natasha::ChipAt;
use serde_json::{json, Value};

use crate::{api, api_err, call, lock, string, text};

static CODE: LazyLock<Mutex<Seat>> = LazyLock::new(Mutex::default);
/// 登出一次加 1：連網到一半登出，回來就丟掉
static LOGIN: AtomicU64 = AtomicU64::new(0);
/// 拿一次題目加 1：晚回來的那次不蓋掉後送的
static LOADS: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Seat {
    board: Option<Board>,
    /// 題目拿不到的原因
    err: Option<String>,
    /// 寫到一半的那題（關起來也留著，回來接著寫）
    now: Option<Code>,
    /// 開著題目頁
    on: bool,
}

/// 登出、換帳號
pub(crate) fn forget() {
    LOGIN.fetch_add(1, Ordering::SeqCst);
    *lock(&CODE) = Seat::default();
}

/// 給 Natasha：開著一題時她看得到的（同電腦版 map_seen），算晶片頁那條的 llm-from-scratch。
/// `full`（他問的那一次）才帶框裡的字
pub(crate) fn seen(full: bool) -> Option<(ChipAt, Vec<String>)> {
    let g = lock(&CODE);
    let c = g.now.as_ref().filter(|_| g.on)?;
    let (design, file) = (nook_core::journey::LLM.to_owned(), c.file());
    let at = if full {
        ChipAt::writing(design, file, &c.program())
    } else {
        ChipAt {
            design,
            file,
            ..Default::default()
        }
    };
    Some((at, c.tell()))
}

/// 問她時會不會帶上框裡的字（寫在「在聊」下面）；沒開著題是 None
pub(crate) fn hint() -> Option<&'static str> {
    let g = lock(&CODE);
    let c = g.now.as_ref().filter(|_| g.on)?;
    nook_core::natasha::writing_hint(&c.program())
}

fn tone(t: Tone) -> &'static str {
    match t {
        Tone::Calm => "calm",
        Tone::Busy => "busy",
        Tone::Good => "good",
        Tone::Bad => "bad",
    }
}

fn mark(m: Mark) -> &'static str {
    match m {
        Mark::New => "new",
        Mark::Tried => "tried",
        Mark::Again => "again",
        Mark::Passed => "passed",
    }
}

fn mode(m: Mode) -> &'static str {
    match m {
        Mode::Run => "run",
        Mode::Submit => "submit",
    }
}

/// 填空、選行、排順序那塊；題目沒有就是 null。`pieces` 照順序：照抄的字、第幾個洞
fn holes_json(c: &Code) -> Option<Value> {
    if !c.two_ways() {
        return None;
    }
    let Some((p, f)) = c.filling() else {
        return Some(json!({"whole": true, "way": c.way()}));
    };
    Some(json!({
        "whole": false, "way": c.way(),
        "pieces": p.pieces().iter().map(|x| match x {
            Piece::Text(s) => json!({"text": s}),
            Piece::Hole(i) => json!({"hole": i}),
        }).collect::<Vec<_>>(),
        "blanks": p.blanks.iter().zip(f.blanks()).map(|(b, s)| json!({"hint": b.hint, "options": b.options, "value": s})).collect::<Vec<_>>(),
        "lines": p.lines, "order": f.order(),
    }))
}

/// 開著的那題（欄位見 NativeNook.codeView）
fn open_json(c: &Code) -> Value {
    let p = &c.problem;
    let v = c.view();
    json!({
        "id": p.id, "title": format!("程式練習 {}：{}", p.id, p.title), "task": p.task,
        "signature": p.signature,
        "examples": p.examples.iter().map(|e| json!({"call": e.call, "want": e.want})).collect::<Vec<_>>(),
        "tests": p.tests, "connects": p.connects,
        "limits": format!("{}。最多 {} 行、{} KB。寫到一半的存在這台，問 Natasha 時會帶給她看。",
            p.rules(), nook_core::write::MAX_LINES, nook_core::write::MAX_BYTES / 1024),
        "code": c.code(), "holes": holes_json(c),
        "tone": tone(v.tone), "say": v.say, "busy": v.busy.map(mode), "stale": v.stale, "moved": v.moved,
        "line": v.line, "stdout": v.stdout,
        "checks": v.checks.iter().map(|k| {
            let miss = match (&k.want, &k.got) {
                (Some(w), Some(g)) if !k.ok => Some(format!("應該是 {w}，你的是 {g}")),
                _ => None,
            };
            json!({"show": k.show, "ok": k.ok, "explain": k.explain, "miss": miss})
        }).collect::<Vec<_>>(),
    })
}

fn view_of(g: &Seat) -> Value {
    let board = g.board.as_ref().map(|b| {
        json!({
            "summary": b.summary(),
            "worker": b.worker.as_ref().filter(|w| !w.online).map(|w| w.text()),
            "problems": b.problems.iter().map(|p| json!({"id": p.id, "title": p.title, "mark": mark(b.mark(&p.id))})).collect::<Vec<_>>(),
        })
    });
    json!({
        "board": board, "error": g.err,
        "open": g.now.as_ref().filter(|_| g.on).map(open_json),
    })
}

pub fn view() -> Value {
    view_of(&lock(&CODE))
}

/// 拿題目和進度（連網）。拿過的先留著畫，拿不到寫原因
pub fn load() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let n = LOADS.fetch_add(1, Ordering::SeqCst) + 1;
    let got = api().and_then(|a| a.code_board());
    if let Err(ApiError::Unauthorized) = got {
        return api_err(ApiError::Unauthorized);
    }
    let mut g = lock(&CODE);
    if LOGIN.load(Ordering::SeqCst) != login || LOADS.load(Ordering::SeqCst) != n {
        return crate::fail(crate::LATE);
    }
    took(&mut g, got);
    view_of(&g)
}

fn took(g: &mut Seat, got: Result<Board, ApiError>) {
    match got {
        Ok(b) => (g.board, g.err) = (Some(cd::clean(b)), None),
        Err(e) => g.err = Some(error_text(&e)),
    }
}

/// 不連網的操作：open（key 那題）、close（回全圖，寫的留著）、reset（放回起頭）、
/// whole／holes（整段寫、用洞作答）、put:第幾格（key 是填的）、tap（排順序，key 是第幾行）、run、submit、stop（不等了）
fn act(what: &str, key: &str) -> Value {
    let mut g = lock(&CODE);
    let g = &mut *g;
    match what {
        "open" => {
            if g.now.as_ref().is_none_or(|c| c.id() != key) {
                let Some(p) = g.board.as_ref().and_then(|b| b.problem(key)).cloned() else {
                    return view_of(g);
                };
                let dir = crate::chip::dir();
                let kept = dir.and_then(|d| cd::saved(d, key));
                let fill = dir.and_then(|d| cd::saved_fill(d, key));
                let wrote = kept.as_ref().is_some_and(|k| *k != p.stub);
                g.now = Some(Code::new(p, kept).holes(fill, wrote));
            }
            g.on = true;
        }
        "close" => g.on = false,
        "reset" => {
            if let Some(c) = &mut g.now {
                c.reset();
                keep(c);
            }
        }
        "whole" | "holes" => {
            if let Some(c) = &mut g.now {
                c.write_whole(what == "whole");
                keep(c);
            }
        }
        "tap" => {
            if let (Some(c), Ok(line)) = (&mut g.now, key.parse()) {
                c.tap(line);
                keep(c);
            }
        }
        _ if what.starts_with("put:") => {
            if let (Some(c), Ok(blank)) = (&mut g.now, what["put:".len()..].parse()) {
                c.put(blank, key);
                keep(c);
            }
        }
        "run" | "submit" => {
            if let Some(c) = &mut g.now {
                c.send(if what == "run" {
                    Mode::Run
                } else {
                    Mode::Submit
                });
            }
        }
        "stop" => {
            if let (Some(id), Ok(api)) = (g.now.as_mut().and_then(Code::stop), api()) {
                std::thread::spawn(move || {
                    if let Err(e) = api.eda_cancel(&id) {
                        eprintln!("nook: {e}");
                    }
                });
            }
        }
        _ => {}
    }
    view_of(g)
}

fn keep(c: &Code) {
    if let Some(d) = crate::chip::dir() {
        cd::save(d, c.id(), &c.problem.stub, c.code());
        if let Some(k) = c.kept() {
            cd::save_fill(d, c.id(), &k);
        }
    }
}

/// 框裡的字換了：記下來、存在這台。回 Kotlin 要的那幾個（「重來」能不能按、結果是不是舊的、那句）
fn edit(s: &str) -> Value {
    let mut g = lock(&CODE);
    let Some(c) = &mut g.now else {
        return json!({});
    };
    if c.code() != s {
        c.edit(s);
        keep(c);
    }
    let v = c.view();
    json!({"moved": v.moved, "stale": v.stale, "tone": tone(v.tone), "say": v.say})
}

/// 送出去、看跑到哪的一步（連網，會先等一下）；沒有要做的是 {"stale":true}。
/// 送出（不是試跑）跑完：再拿一次題目，打勾、該再寫的跟著換
pub fn step() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let stale = || json!({ "stale": true });
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let ask = lock(&CODE).now.as_mut().and_then(Code::ask);
    let Some((want, ms)) = ask else {
        return stale();
    };
    std::thread::sleep(Duration::from_millis(ms));
    let got = api.code_step(&want);
    if let Err(ApiError::Unauthorized) = got {
        return api_err(ApiError::Unauthorized);
    }
    let done = {
        let mut g = lock(&CODE);
        if LOGIN.load(Ordering::SeqCst) != login {
            return stale();
        }
        let Some(c) = &mut g.now else {
            return stale();
        };
        c.got(&want, got)
    };
    if done == Some(Mode::Submit) {
        let got = api.code_board();
        let mut g = lock(&CODE);
        if LOGIN.load(Ordering::SeqCst) == login && !matches!(got, Err(ApiError::Unauthorized)) {
            // 拿不到就留著舊的打勾，不蓋掉判題結果那句
            if let Ok(b) = got {
                took(&mut g, Ok(b));
            }
        }
    }
    view()
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_codeLoad<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(load())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_codeView<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(view())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_codeDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    key: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (what, key) = (string(env, &what)?, string(env, &key)?);
        Ok(text(act(&what, &key)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_codeEdit<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    code: JString<'l>,
) -> jstring {
    call(env, |env| {
        let s = string(env, &code)?;
        Ok(text(edit(&s)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_codeStep<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(step())))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: &str = "def dot(a, b):\n    return 0  # 我寫的祕密\n";

    fn board() -> Board {
        serde_json::from_value(json!({
            "problems": [{"id": "M01", "title": "點積", "task": "兩個 list 相乘加起來", "signature": "def dot(a, b)",
                "stub": "def dot(a, b):\n    pass\n", "tests": ["空的 list"], "examples": [{"call": "dot([1],[2])", "want": "2"}],
                "connects": "注意力", "imports": []}],
            "progress": {"passed": {}, "again": [], "tried": {"M01": 1}},
        }))
        .unwrap()
    }

    // mutation：open 不讀存的格子 → 換帳號再開是空的；put 沒存 → 同上；seen 帶整段寫那份 → 沒有 x.max()
    #[test]
    fn 用洞作答_填的存在這台_問_natasha_帶組好的那份() {
        let _g = crate::test_global();
        crate::test_cache();
        forget();
        let b: Board = serde_json::from_value(json!({"problems": [
            {"id": "H01", "title": "softmax", "stub": "def softmax(x):\n    ...\n", "parts": {
                "template": "def softmax(x):\n    z = ⟦1⟧\n    return ⟦2⟧\n",
                "blanks": [{"hint": "先減"}, {"hint": "除以總和", "options": ["e / e.sum()", "e"]}]}},
            {"id": "H02", "title": "排", "stub": "", "parts": {"template": "def f():\n⟦1⟧\n", "lines": ["    b", "    a"]}},
        ]}))
        .unwrap();
        took(&mut lock(&CODE), Ok(b.clone()));
        let v = act("open", "H01");
        let h = &v["open"]["holes"];
        assert_eq!(h["whole"], false, "{v}");
        assert_eq!(h["pieces"][1], json!({"hole": 0}));
        assert_eq!(v["open"]["say"], "還有 2 格沒填");
        act("put:0", "x - x.max()");
        act("put:1", "e / e.sum()");
        act("put:x", "壞的");
        let (at, _) = seen(true).unwrap();
        assert!(at
            .text
            .unwrap()
            .contains("z = x - x.max()\n    return e / e.sum()"));
        assert_eq!(
            act("whole", "")["open"]["holes"],
            json!({"whole": true, "way": "填空"})
        );
        act("holes", "");
        forget();
        took(&mut lock(&CODE), Ok(b.clone()));
        let v = act("open", "H01");
        assert_eq!(
            v["open"]["holes"]["blanks"][1]["value"], "e / e.sum()",
            "{v}"
        );
        let v = act("open", "H02");
        assert_eq!(v["open"]["holes"]["lines"][1], "    a");
        act("tap", "1");
        assert_eq!(act("tap", "0")["open"]["holes"]["order"], json!([1, 0]));
        assert_eq!(act("reset", "")["open"]["moved"], false);
        forget();
    }

    // mutation：關起來不收 → open 不是 null；seen 帶字 → 找得到「祕密」；edit 不存 → 重開不是 MINE
    #[test]
    fn 開題_寫_關起來留著_問_natasha_那一次才帶他寫的字() {
        let _g = crate::test_global();
        crate::test_cache();
        forget();
        took(&mut lock(&CODE), Ok(board()));
        let v = view();
        assert_eq!(v["board"]["problems"][0]["mark"], "tried", "{v}");
        assert!(v["open"].is_null());
        let v = act("open", "M01");
        assert_eq!(v["open"]["title"], "程式練習 M01：點積", "{v}");
        assert_eq!(v["open"]["moved"], false);
        assert!(
            v["open"]["limits"]
                .as_str()
                .unwrap()
                .starts_with("不能 import"),
            "{v}"
        );
        let e = edit(MINE);
        assert_eq!(e["moved"], true);
        let here = json!({"screen": "llm"});
        // 只算是哪一串：不帶；問的那一次：帶這一題的，題目和結果在 visible
        let t = crate::natasha::topic(&here.to_string());
        assert_eq!(t["topic"], "chip:llm-from-scratch");
        assert!(t["hint"].as_str().unwrap().contains("會帶上"), "{t}");
        let (at, _) = seen(false).unwrap();
        assert_eq!((at.text, at.mine), (None, false));
        let s = crate::natasha::seeing(&here).fit();
        assert!(!format!("{s:?}").contains("祕密"), "log 印得到他的字");
        let j = serde_json::to_value(&s).unwrap();
        assert_eq!(
            (&j["chip"]["text"], &j["chip"]["mine"]),
            (&json!(MINE), &json!(true))
        );
        assert!(j["chip"].get("selection").is_none());
        assert_eq!(j["chip"]["file"], "M01.py");
        // 寫程式時畫面上沒有設計台：那些數字不帶
        assert!(!s.visible.iter().any(|l| l.contains("設計台")), "{s:?}");
        let (_, say) = seen(true).unwrap();
        assert!(say.iter().any(|s| s.contains("點積")));
        assert!(!say.join("\n").contains("祕密"));
        let v = act("close", "");
        assert!(v["open"].is_null());
        assert!(seen(true).is_none());
        assert!(crate::natasha::topic(&here.to_string())["hint"].is_null());
        assert!(!serde_json::to_string(&crate::natasha::seeing(&here))
            .unwrap()
            .contains("祕密"));
        // 換帳號再開：從這台存的那份接著寫
        forget();
        took(&mut lock(&CODE), Ok(board()));
        assert_eq!(act("open", "M01")["open"]["code"], MINE);
        let v = act("reset", "");
        assert_eq!(v["open"]["moved"], false);
        // 沒有這題不開
        forget();
        took(&mut lock(&CODE), Ok(board()));
        assert!(act("open", "M99")["open"].is_null());
        forget();
    }
}
