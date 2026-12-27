//! 影音頁的「聽力測驗」「單字庫」（Android）：規則在 nook_core::quiz，跟桌面同一份；Kotlin 只畫。
//! 單字、題目、測到哪放在 Rust，登出、過期清掉。測驗音檔走 Wiki 朗讀那條（wikiAudioRead 讀）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use jni::objects::{JClass, JIntArray, JString};
use jni::sys::{jint, jintArray, jstring};
use jni::JNIEnv;
use nook_core::api::Client;
use nook_core::quiz::{self, Quiz, VocabWord, LEVELS, MAX_QUESTIONS};
use serde_json::{json, Value};

use crate::{api, api_err, call, fail, guard, lock, now_ms, opt_string, string, text, LATE};

static WORDS: Mutex<Vec<VocabWord>> = Mutex::new(Vec::new());
static QUIZ: Mutex<Option<Quiz>> = Mutex::new(None);
/// 每登出一次加一：拿到一半登出的不放進來
static ROUND: AtomicU64 = AtomicU64::new(0);
/// 拿題目一次加一：卡住的那次晚回來，不把正在答的換掉
static QUIZ_ASK: AtomicU64 = AtomicU64::new(0);

/// 登出、過期：單字、題目都清掉
pub fn forget() {
    let mut w = lock(&WORDS);
    ROUND.fetch_add(1, Ordering::SeqCst);
    w.clear();
    *lock(&QUIZ) = None;
}

/// 字表現在有的字（字幕小卡先拿來放意思）；還沒拿過是空的
pub(crate) fn with_words<T>(f: impl FnOnce(&[VocabWord]) -> T) -> T {
    f(&lock(&WORDS))
}

/// 連網拿單字庫：`{"words":[[字,詞性,等級,來源,中文|null]],"sources":[[來源,給人看的名字]]}`，搜尋用 [`vocab_pick`]
pub fn vocab() -> Value {
    match api() {
        Ok(a) => vocab_of(&a),
        Err(e) => api_err(e),
    }
}

pub(crate) fn vocab_of(a: &Client) -> Value {
    let round = ROUND.load(Ordering::SeqCst);
    let got = match a.vocab_words() {
        Ok(w) => w,
        Err(e) => return api_err(e),
    };
    let mut g = lock(&WORDS);
    if ROUND.load(Ordering::SeqCst) != round {
        return fail("拿到一半登出了");
    }
    let v = json!({
        "words": got.iter().map(|w| json!([w.word, quiz::pos_name(&w.part_of_speech), w.cefr_level.to_uppercase(), quiz::source_name(&w.source), w.zh])).collect::<Vec<_>>(),
        "sources": quiz::vocab_sources(&got).iter().map(|s| json!([s, quiz::source_name(s)])).collect::<Vec<_>>(),
    });
    *g = got;
    v
}

/// 照搜尋字、來源篩：留下的是第幾個字（不連網）
pub fn vocab_pick(q: &str, source: Option<&str>) -> Vec<i32> {
    quiz::vocab_filter(&lock(&WORDS), q, source)
        .into_iter()
        .map(|i| i as i32)
        .collect()
}

/// 連網拿聽力題目，回 [`quiz_view`] 那份；拿不到 `{"error"}`
pub fn quiz_load() -> Value {
    let ask = QUIZ_ASK.fetch_add(1, Ordering::SeqCst) + 1;
    let round = ROUND.load(Ordering::SeqCst);
    let items = match api().and_then(|a| a.listening_quiz()) {
        Ok(l) => l,
        Err(e) => return api_err(e),
    };
    let _w = lock(&WORDS); // forget 在這把鎖裡加輪數
    if ROUND.load(Ordering::SeqCst) != round {
        return fail("拿到一半登出了");
    }
    if QUIZ_ASK.load(Ordering::SeqCst) != ask {
        return fail(LATE);
    }
    let q = Quiz::new(items);
    let v = quiz_view(&q);
    *lock(&QUIZ) = Some(q);
    v
}

/// 測驗的動作：start（開始、再測一次）、answer（選第 i 個）、next、see（只看現在到哪：畫面重建後接回來）。回 [`quiz_view`]，開始不了 `{"error"}`
pub fn quiz_do(what: &str, i: i32) -> Value {
    let mut g = lock(&QUIZ);
    let Some(q) = g.as_mut() else {
        return fail("還沒有題目");
    };
    match what {
        "start" => {
            if let Err(e) = q.start(now_ms() as u64) {
                return fail(e);
            }
        }
        "answer" => {
            if let Ok(i) = usize::try_from(i) {
                q.answer(i);
            }
        }
        "see" => {}
        _ => q.next(),
    }
    quiz_view(q)
}

/// 這題的音檔：`{"rate"}`，接著 wikiAudioRead 讀
pub fn quiz_audio() -> Value {
    let url = lock(&QUIZ)
        .as_ref()
        .and_then(|q| q.current())
        .and_then(|q| q.audio_url.clone());
    match url {
        Some(u) => crate::wiki::keep_clip(|a| a.quiz_audio(&u)),
        None => fail("這題沒有音檔"),
    }
}

/// 畫面要的：`{"stage":"idle|ask|done","has":有沒有題目,"max"}`；
/// ask 多 `{"n":第幾題,"level","streak","question","options","audio","sentence":答完才有,"right","picked":答完才有}`，
/// done 多 `{"levels":[[等級,"end|peak|"]],"end","peak","correct","answered"}`
fn quiz_view(q: &Quiz) -> Value {
    let up = |i: usize| LEVELS[i].to_uppercase();
    let base = json!({ "stage": "idle", "has": !q.items().is_empty(), "max": MAX_QUESTIONS });
    let more = if let Some(end) = q.done.filter(|_| !q.running) {
        let levels: Vec<Value> = (0..LEVELS.len())
            .map(|i| {
                let k = match q.peak {
                    _ if i == end => "end",
                    Some(p) if i <= p => "peak",
                    _ => "",
                };
                json!([up(i), k])
            })
            .collect();
        json!({
            "stage": "done", "levels": levels, "end": up(end), "peak": q.peak.map(up),
            "correct": q.correct, "answered": q.answered,
        })
    } else if let Some(cur) = q.current().filter(|_| q.running) {
        // 還沒答不給正確答案和句子，畫面就不會不小心露出來
        let last = q.last.filter(|_| q.answered_current());
        let question = match cur.question.as_str() {
            "" => "請聽音檔，選擇正確答案",
            s => s,
        };
        json!({
            // 答完那題 answered 已經加一，標題還是這題的號碼
            "stage": "ask", "n": q.answered + usize::from(last.is_none()), "level": up(q.level),
            "streak": q.streak_correct, "question": question, "options": cur.options,
            "audio": cur.audio_url.is_some(), "sentence": last.map(|_| &cur.sentence),
            "right": last.map(|_| cur.correct_option), "picked": last.map(|a| a.selected),
        })
    } else {
        json!({})
    };
    let (Value::Object(mut b), Value::Object(m)) = (base, more) else {
        unreachable!("兩個都是上面寫的物件");
    };
    b.extend(m);
    Value::Object(b)
}

// ---- JNI ----

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_vocab<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(vocab())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_vocabPick<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    q: JString<'l>,
    source: JString<'l>,
) -> jintArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let ids = vocab_pick(&string(env, &q)?, opt_string(env, &source)?.as_deref());
        let a: JIntArray = env.new_int_array(ids.len() as i32)?;
        env.set_int_array_region(&a, 0, &ids)?;
        Ok(a.into_raw())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_quizLoad<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(quiz_load())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_quizDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    i: jint,
) -> jstring {
    call(env, |env| Ok(text(quiz_do(&string(env, &what)?, i))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_quizAudio<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(quiz_audio())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 測驗_沒答不露答案_登出清掉() {
        let _g = crate::test_global();
        forget();
        assert_eq!(quiz_do("start", 0)["error"], "還沒有題目");
        let items = serde_json::from_value(json!([
            {"id": 1, "word": "a", "cefr_level": "a2", "sentence": "S1", "options": ["x", "y"], "correct_option": 1},
            {"id": 2, "word": "b", "cefr_level": "a2", "sentence": "S2", "options": ["x", "y"], "correct_option": 1},
        ]))
        .unwrap();
        *lock(&QUIZ) = Some(Quiz::new(items));
        let v = quiz_do("start", 0);
        assert_eq!(
            (v["stage"].as_str(), v["n"].as_i64()),
            (Some("ask"), Some(1))
        );
        assert!(v["right"].is_null() && v["sentence"].is_null());
        let v = quiz_do("answer", 0);
        assert_eq!((v["n"].as_i64(), v["right"].as_i64()), (Some(1), Some(1)));
        assert_eq!(v["picked"], 0);
        assert!(v["sentence"].as_str().unwrap().starts_with('S'));
        assert_eq!(quiz_do("next", 0)["n"], 2);
        // 題目出完就是結果
        assert_eq!(quiz_do("see", 0)["n"], 2, "只看不會跳題");
        let v = quiz_do("answer", 1);
        assert_eq!(
            (v["stage"].as_str(), v["correct"].as_i64()),
            (Some("done"), Some(1))
        );
        *lock(&WORDS) =
            serde_json::from_value(json!([{"word": "Cat", "source": "oxford"}])).unwrap();
        assert_eq!(vocab_pick("cat", None), [0]);
        assert!(vocab_pick("", Some("x")).is_empty());
        crate::set_token("http://127.0.0.1:9", None).unwrap();
        assert!(vocab_pick("", None).is_empty());
        assert_eq!(quiz_do("next", 0)["error"], "還沒有題目");
    }

    /// 篩選鈕要代號（拿來篩）和名字（給人看）兩樣，少一樣 Kotlin 那邊就對不起來
    #[test]
    fn 單字庫的來源_代號和名字都給() {
        use std::io::{Read, Write};
        let _g = crate::test_global();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let _ = s.read(&mut [0; 4096]).unwrap();
            let body = r#"[{"word":"apple","part_of_speech":"noun","cefr_level":"a1","source":"oxford-5000","zh":"蘋果"}]"#;
            write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        crate::set_token(&site, Some("k".into())).unwrap();
        let v = vocab();
        h.join().unwrap();
        assert_eq!(v["sources"], json!([["oxford-5000", "牛津 5000"]]));
        assert_eq!(
            v["words"],
            json!([["apple", "名詞", "A1", "牛津 5000", "蘋果"]])
        );
        assert_eq!(vocab_pick("", Some("oxford-5000")), [0]);
        crate::set_token("http://127.0.0.1:9", None).unwrap();
    }
}
