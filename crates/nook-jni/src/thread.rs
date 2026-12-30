//! Natasha 那欄畫著的對話（#1317）：換頁接著聊，規則跟電腦版同一份 [`nook_core::thread`]。
//! Kotlin 照回來的整份畫；一則就是 [`crate::natasha`] 給的那個 JSON，手機自己放的（剛說的、寫到一半的）id 是負的。

use std::sync::Mutex;

use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use nook_core::thread::{Row, Spot, Thread, Turned};
use serde_json::{json, Value};

use crate::{call, string, text};

#[derive(Debug, Clone)]
struct Line(Value);

impl Row for Line {
    fn id(&self) -> i64 {
        self.0["id"].as_i64().unwrap_or(0)
    }
    fn has(&self, id: i64) -> bool {
        self.id() == id
            || (self.0["ids"].as_array()).is_some_and(|a| a.iter().any(|x| x.as_i64() == Some(id)))
    }
}

static THREAD: Mutex<Option<Thread<Line>>> = Mutex::new(None);

/// 登出、換人：上一個帳號的對話不留
pub fn forget() {
    *THREAD.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn clock() -> i64 {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    d.map_or(0, |d| d.as_secs() as i64)
}

/// 做一件事，回畫面要的整份：
/// `{"lines","parts":[{"from","label","older":收著幾則}],"topic","label","keep":重開後要接回的 {"topic","label"}|null}`，
/// 加上 `turned`（turn）、`put`（around：插進對話的在第幾則）、`spot`（spot：在不在）。
/// op：new、resume、turn、name（topic、label、now）、load（第一次拿到；手機上的都留著）、
/// merge（keep：還沒送出的那則）、older、around（topic、lines）、push（line；now 不給就是現在）、set、remove、spot（id）、unfold（at）
fn act(q: &Value) -> Value {
    let mut g = THREAD.lock().unwrap_or_else(|e| e.into_inner());
    let t = g.get_or_insert_with(Thread::default);
    let topic = q["topic"].as_str().filter(|s| !s.is_empty());
    let own = topic.map(str::to_owned);
    let label = || q["label"].as_str().unwrap_or_default().to_owned();
    let id = q["id"].as_i64().unwrap_or(0);
    let now = q["now"].as_i64();
    let rows = || -> Vec<Line> {
        let a = q["lines"].as_array().cloned().unwrap_or_default();
        a.into_iter().map(Line).collect()
    };
    let mut more = json!({});
    match q["op"].as_str().unwrap_or_default() {
        "new" => *t = Thread::new(own, label()),
        "resume" => *t = Thread::resume(own, label()),
        "turn" => {
            more["turned"] = json!(match t.turn(own, label(), now.unwrap_or(0)) {
                Turned::Same => "same",
                Turned::Kept => "kept",
                Turned::Back => "back",
                Turned::Fresh => "fresh",
            })
        }
        // 一般那串這次說過話以後，名字照說的時候那一頁
        "name" if t.follows() => t.name(label()),
        "load" => {
            t.arrived();
            let mut rows = rows();
            // 載入中就先說了一句，後端已經收進去了：不留兩次
            let mine = |l: &Line| l.0["mine"] == true;
            let body = rows.last().filter(|l| mine(l)).map(|l| l.0["body"].clone());
            if body.is_some_and(|b| (t.lines().iter()).any(|l| l.id() < 0 && l.0["body"] == b)) {
                rows.pop();
            }
            t.merge(topic, rows, |id| id < 0);
        }
        "merge" => {
            let keep = q["keep"].as_i64();
            t.merge(topic, rows(), |id| Some(id) == keep);
            if let Some(now) = now {
                t.spoke(now);
            }
        }
        "older" => t.older(topic, rows()),
        "around" => more["put"] = json!(t.around(topic, rows()).unwrap_or_default()),
        // 送出那一刻就算說過話（同電腦版）：她還沒回完、沒送成、按停之後換頁，剛才那句都要留著
        "push" => {
            t.push(Line(q["line"].clone()));
            t.spoke(now.unwrap_or_else(clock));
        }
        "set" => {
            if let (Some(l), Some(with)) = (t.find(id), q["with"].as_object()) {
                for (k, v) in with {
                    l.0[k] = v.clone();
                }
            }
        }
        "remove" => t.remove(id),
        "unfold" => t.unfold(q["at"].as_u64().unwrap_or(0) as usize),
        "spot" => {
            more["spot"] = json!(match t.spot(id) {
                Some(Spot::Line(_)) => true,
                Some(Spot::Folded(i)) => {
                    more["open"] = json!([t.parts()[i].from, t.parts()[i].older.len()]);
                    t.unfold(i);
                    true
                }
                None => false,
            })
        }
        _ => {}
    }
    let part = |p: &nook_core::thread::Part<Line>| json!({ "from": p.from, "label": p.label, "older": p.older.len() });
    more["lines"] = t.lines().iter().map(|l| l.0.clone()).collect();
    more["parts"] = t.parts().iter().map(part).collect();
    more["topic"] = json!(t.topic());
    more["label"] = json!(t.label());
    more["keep"] = t
        .talk()
        .map_or(Value::Null, |(t, l)| json!({ "topic": t, "label": l }));
    more
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaThread<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    q: JString<'l>,
) -> jstring {
    call(env, |env| {
        let q = serde_json::from_str(&string(env, &q)?).unwrap_or(Value::Null);
        Ok(text(act(&q)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 對話是整個程式共用一份：一次跑一題，都從新的開始
    fn one() -> std::sync::MutexGuard<'static, ()> {
        // 換帳號的測試會從 natasha::forget 清掉這串對話。
        let g = crate::test_global();
        forget();
        g
    }
    fn row(id: i64, mine: bool, body: &str) -> Value {
        json!({ "id": id, "mine": mine, "body": body })
    }
    fn bodies(j: &Value) -> Vec<&str> {
        let a = j["lines"].as_array().unwrap();
        a.iter().map(|l| l["body"].as_str().unwrap()).collect()
    }
    /// 館藏那頁問一句，她回了，說話的時間是 `now`
    fn asked(topic: &str, now: i64) -> Value {
        act(&json!({ "op": "new", "topic": topic, "label": "館藏" }));
        act(&json!({ "op": "load", "topic": topic, "lines": [] }));
        act(&json!({ "op": "push", "line": row(-11, true, "問") }));
        let both = [row(1, true, "問"), row(2, false, "答")];
        act(&json!({ "op": "merge", "topic": topic, "lines": both, "now": now }))
    }
    fn turn(topic: &str, label: &str, now: i64) -> Value {
        act(&json!({ "op": "turn", "topic": topic, "label": label, "now": now }))
    }

    #[test]
    fn 她還在回就換頁_回答接回原本那段() {
        let _g = one();
        act(&json!({ "op": "new", "topic": "library", "label": "館藏" }));
        act(&json!({ "op": "push", "line": row(-11, true, "問") }));
        act(
            &json!({ "op": "merge", "topic": "library", "lines": [row(1, true, "問")], "now": 100 }),
        );
        turn("wiki:a", "Wiki", 101);
        act(&json!({ "op": "push", "line": row(-12, true, "這頁的") }));
        let both = [row(1, true, "問"), row(2, false, "答")];
        let j = act(&json!({ "op": "merge", "topic": "library", "lines": both, "keep": -12 }));
        assert_eq!(bodies(&j), ["問", "答", "這頁的"]);
        assert_eq!(j["parts"][1]["from"], 2);
        assert_eq!(j["topic"], "wiki:a");
    }

    #[test]
    fn 她還沒回完就去別頁再問_剛才那句和寫到一半的都留著() {
        let _g = one();
        act(&json!({ "op": "new", "topic": "library", "label": "館藏" }));
        act(&json!({ "op": "load", "topic": "library", "lines": [] }));
        // 時間不給：Kotlin 就是這樣叫的
        act(&json!({ "op": "push", "line": row(-11, true, "問") }));
        act(&json!({ "op": "push", "line": row(-12, false, "寫到一半") }));
        let j = turn("wiki:a", "Wiki", clock() + 10);
        assert_eq!(j["turned"], "kept");
        assert_eq!(bodies(&j), ["問", "寫到一半"]);
    }

    #[test]
    fn 沒送成的那句收尾時留著_一般那串說過話就不改名() {
        let _g = one();
        act(&json!({ "op": "new", "label": "館藏" }));
        act(&json!({ "op": "name", "label": "影音" }));
        act(&json!({ "op": "push", "line": row(-11, true, "沒送成") }));
        let j = act(&json!({ "op": "name", "label": "Wiki" }));
        assert_eq!(j["label"], "影音");
        let got = || [row(1, true, "早"), row(2, false, "答")];
        let j = act(&json!({ "op": "merge", "lines": got(), "keep": -11 }));
        assert_eq!(bodies(&j), ["早", "答", "沒送成"]);
        let j = act(&json!({ "op": "merge", "lines": got() }));
        assert_eq!(bodies(&j), ["早", "答"]);
    }

    #[test]
    fn 三十分鐘內換頁留著_超過才換掉() {
        let _g = one();
        asked("library", 1000);
        // 模擬同時跑的登出測試。拿不到共用鎖就不能清掉這一題的對話。
        if let Ok(_other) = crate::TEST_STATE.try_lock() {
            crate::set_token("", None).unwrap();
        }
        let j = turn("wiki:a", "Wiki", 1000 + 29 * 60);
        assert_eq!((j["turned"].as_str(), bodies(&j).len()), (Some("kept"), 2));
        let _ = asked("library", 1000);
        let j = turn("wiki:a", "Wiki", 1000 + 31 * 60);
        assert_eq!((j["turned"].as_str(), bodies(&j).len()), (Some("fresh"), 0));
    }

    #[test]
    fn 日報和本機檔不記_重開接不回() {
        let _g = one();
        assert_eq!(asked("library", 1)["keep"]["topic"], "library");
        for t in ["daily:2026-12-28", "chip:本機檔/a.v"] {
            assert!(asked(t, 1)["keep"].is_null(), "{t}");
        }
    }

    #[test]
    fn 登出後什麼都不剩() {
        let _g = one();
        asked("library", 1);
        crate::natasha::forget();
        let j = act(&json!({ "op": "spot", "id": 1 }));
        assert!(bodies(&j).is_empty() && j["keep"].is_null() && j["spot"] == false);
    }

    #[test]
    fn 重開接回關掉前那串_再接上現在這頁() {
        let _g = one();
        act(&json!({ "op": "resume", "topic": "library", "label": "館藏" }));
        let both = [row(1, true, "問"), row(2, false, "答")];
        act(&json!({ "op": "load", "topic": "library", "lines": both }));
        let j = turn("wiki:a", "Wiki", 9_999_999);
        assert_eq!((j["turned"].as_str(), bodies(&j).len()), (Some("kept"), 2));
    }

    #[test]
    fn 載入中就先說的那句不出現兩次() {
        let _g = one();
        act(&json!({ "op": "new", "topic": "library", "label": "館藏" }));
        act(&json!({ "op": "push", "line": row(-11, true, "新的") }));
        let got = [
            row(1, true, "舊"),
            row(2, false, "答"),
            row(3, true, "新的"),
        ];
        let j = act(&json!({ "op": "load", "topic": "library", "lines": got }));
        assert_eq!(bodies(&j), ["舊", "答", "新的"]);
        assert_eq!(j["lines"][2]["id"], -11);
    }

    #[test]
    fn 收著的找得到就展開_說展開幾則() {
        let _g = one();
        act(&json!({ "op": "new", "topic": "library", "label": "館藏" }));
        let here = [row(11, true, "問"), row(12, false, "答")];
        act(&json!({ "op": "merge", "topic": "library", "lines": here, "now": 1 }));
        turn("wiki:a", "Wiki", 2);
        let old = [row(5, true, "早"), row(6, false, "早答")];
        let j = act(&json!({ "op": "older", "topic": "wiki:a", "lines": old }));
        assert_eq!((bodies(&j).len(), &j["parts"][1]["older"]), (2, &json!(2)));
        let j = act(&json!({ "op": "spot", "id": 6 }));
        assert_eq!((&j["spot"], &j["open"]), (&json!(true), &json!([2, 2])));
        assert_eq!(bodies(&j), ["問", "答", "早", "早答"]);
        assert_eq!(act(&json!({ "op": "spot", "id": 77 }))["spot"], false);
    }
}
