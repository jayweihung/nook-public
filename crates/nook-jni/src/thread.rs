//! Natasha 那欄畫著的對話（#1317、#1473）：換頁就換成那頁自己的，規則跟電腦版同一份 [`nook_core::thread`]。
//! Kotlin 照回來的整份畫；一則就是 [`crate::natasha`] 給的那個 JSON，手機自己放的（剛說的、寫到一半的）id 是負的。

use std::sync::Mutex;

use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use nook_core::thread::{Row, Spot, Thread};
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

/// 做一件事，回畫面要的整份：
/// `{"lines","older":收著幾則更早的,"topic","label"}`，
/// 加上 `turned`（turn：換了、清空了）、`put`（around：插進對話的在第幾則）、`spot`（spot：在不在）、`open`（spot、unfold：最前面多了幾則）。
/// op：turn、name（topic、label）、load（剛換到這一串，第一次拿到；手機上的都留著）、
/// merge（keep：還沒送出的那則）、around（topic、lines）、push（line）、set、remove、spot（id）、unfold
fn act(q: &Value) -> Value {
    let mut g = THREAD.lock().unwrap_or_else(|e| e.into_inner());
    let t = g.get_or_insert_with(Thread::default);
    let topic = q["topic"].as_str().filter(|s| !s.is_empty());
    let own = topic.map(str::to_owned);
    let label = || q["label"].as_str().unwrap_or_default().to_owned();
    let id = q["id"].as_i64().unwrap_or(0);
    let rows = || -> Vec<Line> {
        let a = q["lines"].as_array().cloned().unwrap_or_default();
        a.into_iter().map(Line).collect()
    };
    let mut more = json!({});
    match q["op"].as_str().unwrap_or_default() {
        "turn" => more["turned"] = json!(t.turn(own, label())),
        // 一般那串這次說過話以後，名字照說的時候那一頁
        "name" if t.follows() => t.name(label()),
        "load" => {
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
        }
        "around" => more["put"] = json!(t.around(topic, rows()).unwrap_or_default()),
        "push" => t.push(Line(q["line"].clone())),
        "set" => {
            if let (Some(l), Some(with)) = (t.find(id), q["with"].as_object()) {
                for (k, v) in with {
                    l.0[k] = v.clone();
                }
            }
        }
        "remove" => t.remove(id),
        "unfold" => more["open"] = json!(t.unfold()),
        "spot" => {
            more["spot"] = json!(match t.spot(id) {
                Some(Spot::Line(_)) => true,
                Some(Spot::Folded) => {
                    more["open"] = json!(t.unfold());
                    true
                }
                None => false,
            })
        }
        _ => {}
    }
    more["lines"] = t.lines().iter().map(|l| l.0.clone()).collect();
    more["older"] = json!(t.older().len());
    more["topic"] = json!(t.topic());
    more["label"] = json!(t.label());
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
    fn turn(topic: &str, label: &str) -> Value {
        act(&json!({ "op": "turn", "topic": topic, "label": label }))
    }
    /// 影片那頁問一句，她回了
    fn asked() {
        turn("media:a", "影片");
        act(&json!({ "op": "load", "topic": "media:a", "lines": [] }));
        act(&json!({ "op": "push", "line": row(-11, true, "問") }));
        let both = [row(1, true, "問"), row(2, false, "答")];
        act(&json!({ "op": "merge", "topic": "media:a", "lines": both }));
    }

    /// 站長 12/31：在 Wiki 看得到剛才影音的討論（#1473）
    #[test]
    fn 剛說完話就換頁_也只看得到那頁自己的() {
        let _g = one();
        asked();
        let j = turn("wiki:a", "頁");
        assert_eq!((&j["turned"], bodies(&j).len()), (&json!(true), 0));
        assert_eq!((&j["topic"], &j["label"]), (&json!("wiki:a"), &json!("頁")));
        // 她還在回影片那句就來這頁問：影片那輪晚到的不畫到這裡
        act(&json!({ "op": "push", "line": row(-12, true, "這頁的") }));
        let late = [row(1, true, "問"), row(2, false, "答")];
        let j = act(&json!({ "op": "merge", "topic": "media:a", "lines": late }));
        assert_eq!(bodies(&j), ["這頁的"]);
        assert_eq!(turn("wiki:a", "頁")["turned"], false);
    }

    #[test]
    fn 沒送成的那句收尾時留著_一般那串說過話就不改名() {
        let _g = one();
        act(&json!({ "op": "turn", "label": "館藏" }));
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
    fn 登出後什麼都不剩() {
        let _g = one();
        asked();
        crate::natasha::forget();
        let j = act(&json!({ "op": "spot", "id": 1 }));
        assert!(bodies(&j).is_empty() && j["topic"].is_null() && j["spot"] == false);
    }

    #[test]
    fn 載入中就先說的那句不出現兩次() {
        let _g = one();
        turn("library", "館藏");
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
        asked();
        act(&json!({ "op": "merge", "topic": "media:a", "lines": [row(11, true, "問")] }));
        let old = [row(5, true, "早"), row(6, false, "早答")];
        let j = act(&json!({ "op": "around", "topic": "media:a", "lines": old }));
        assert_eq!((bodies(&j).len(), &j["older"]), (1, &json!(2)));
        let j = act(&json!({ "op": "spot", "id": 6 }));
        assert_eq!((&j["spot"], &j["open"]), (&json!(true), &json!(2)));
        assert_eq!(bodies(&j), ["早", "早答", "問"]);
        assert_eq!(act(&json!({ "op": "spot", "id": 77 }))["spot"], false);
    }
}
