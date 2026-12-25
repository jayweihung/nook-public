//! 一直聊（Android）：切句、聽寫、等他講完都在 [`nook_core::chat`]，這裡轉成 Kotlin 收得到的樣子。

use std::sync::{Arc, Mutex, MutexGuard};

use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use nook_core::chat::{hold_only, Event, Hers, Live, Said};
use serde_json::{json, Value};

use crate::natasha::samples;
use crate::{api, call, guard, string, text};

/// 第幾次聊、現在這次；結束是 `None`
static CHAT: Mutex<(i64, Option<Arc<Live>>)> = Mutex::new((0, None));

fn chat() -> MutexGuard<'static, (i64, Option<Arc<Live>>)> {
    CHAT.lock().unwrap_or_else(|e| e.into_inner())
}

/// 還是第 `id` 次聊
fn live(id: i64) -> Option<Arc<Live>> {
    let g = chat();
    g.1.clone().filter(|_| g.0 == id)
}

/// 開始聊，回這次的號碼。`barge`：她在念時也聽（有回音消除或戴耳機）
pub fn start(barge: bool) -> i64 {
    end();
    let mut g = chat();
    *g = (g.0 + 1, Some(Arc::new(Live::new(barge))));
    g.0
}

/// 結束（登出也是）：手上的聲音丟掉，還在聽寫的回來也不算
pub fn end() {
    if let Some(l) = chat().1.take() {
        l.end();
    }
}

/// 收一段：最低 4 位是什麼事（0 沒事、1 開口、2 先小聲、3 還回去、4 插話、5 要聽寫、6 太久沒人、7 滿 30 分鐘），
/// 第 5 位他正在講，第 6 位她在念時也聽得到，8 位以上是第幾次聽寫；結束了是 -1
pub fn hear(id: i64, pcm: &[u8], hers: i32) -> i64 {
    let hers = match hers {
        2 => Hers::Speaking,
        1 => Hers::Thinking,
        _ => Hers::Quiet,
    };
    let Some(h) = live(id).and_then(|l| l.hear(&samples(pcm), hers)) else {
        return -1;
    };
    let (kind, n) = match h.event {
        None => (0, 0),
        Some(Event::Talk) => (1, 0),
        Some(Event::Duck) => (2, 0),
        Some(Event::Back) => (3, 0),
        Some(Event::Cut) => (4, 0),
        Some(Event::Send(n)) => (5, n),
        Some(Event::Idle) => (6, 0),
        Some(Event::Full) => (7, 0),
    };
    kind | i64::from(h.talking) << 4 | i64::from(h.barge) << 5 | i64::from(n) << 8
}

/// 第 `n` 次的聲音拿去聽寫，等到他真的講完才回：`{"text"}`；只說了「等一下」這類 `{"hold"}`；作廢、結束了 `{"drop"}`；沒聽到字、聽到的是她自己
/// （`hers`：她正在念的那兩句）`{"again"}`；失敗 `{"error","login","end"}`，`end` 是連續失敗、不聊了
pub fn say(id: i64, n: u32, hers: &str) -> Value {
    let said = live(id).map_or(Said::Drop, |l| {
        l.say(n, hers, |wav| api().and_then(|a| a.listen_live(wav)))
    });
    match said {
        Said::Drop => json!({ "drop": true }),
        Said::Text(t) => json!({ "text": t }),
        Said::Hold => json!({ "hold": true }),
        Said::Again => json!({ "again": true }),
        Said::Error { why, login, end } => json!({ "error": why, "login": login, "end": end }),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatStart<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    barge: jboolean,
) -> jlong {
    guard(&mut env, 0, |_| Ok(start(barge != 0)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatHear<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    pcm: JByteArray<'l>,
    len: jint,
    hers: jint,
) -> jlong {
    guard(&mut env, -1, |env| {
        let b = env.convert_byte_array(&pcm)?;
        Ok(hear(id, &b[..b.len().min(len.max(0) as usize)], hers))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatSay<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    n: jint,
    hers: JString<'l>,
) -> jstring {
    call(env, |env| {
        let hers = string(env, &hers)?;
        Ok(text(say(id, n.max(0) as u32, &hers)))
    })
}

/// 說的、打的這句只是叫她等（「等一下」「wait」「ちょっと待って」「잠깐만」）：她停著安靜等，不送、不回
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_holdOnly<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    said: JString<'l>,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |env| {
        Ok(if hold_only(&string(env, &said)?) {
            JNI_TRUE
        } else {
            JNI_FALSE
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatEnd<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
) {
    guard(&mut env, (), |_| {
        end();
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{set_token, test_global};
    use std::io::{Read, Write};
    use std::time::Duration;

    /// 依序回這幾個（狀態、內容）
    fn server(out: &'static [(u16, &'static str)]) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for (s, (code, body)) in l.incoming().zip(out) {
                let mut s = s.unwrap();
                let (mut req, mut buf) = (Vec::new(), [0; 65536]);
                while !req.ends_with(b"a9c--\r\n") {
                    let n = s.read(&mut buf).unwrap();
                    req.extend_from_slice(&buf[..n]);
                }
                let _ = write!(
                    s,
                    "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        set_token(&site, Some("k".into())).unwrap();
    }

    /// 講 `loud` 秒、安靜 `quiet` 秒，回有要聽寫的是第幾次
    fn speak(id: i64, loud: f32, quiet: f32) -> Option<u32> {
        speak_when(id, loud, quiet, 0)
    }

    /// `hers`：開口的時候她在做什麼
    fn speak_when(id: i64, loud: f32, quiet: f32, hers: i32) -> Option<u32> {
        let pcm = |secs: f32, v: i16| -> Vec<u8> {
            (0..(secs * 16_000.0) as usize)
                .flat_map(|i| (if i % 40 < 20 { v } else { -v }).to_le_bytes())
                .collect()
        };
        let mut n = None;
        let all = [pcm(0.5, 0), pcm(loud, 8000), pcm(quiet, 0)].concat();
        let end = ((0.5 + loud) * 32_000.0) as usize;
        for (i, b) in all.chunks(1920).enumerate() {
            let r = hear(id, b, if i * 1920 < end { hers } else { 0 });
            if r & 15 == 5 {
                n = Some((r >> 8) as u32);
            }
        }
        n
    }

    #[test]
    fn 講完才交出字_兩句在聽就再送一次_聽到她自己不交出去() {
        let _g = test_global();
        server(&[
            (
                429,
                r#"{"detail":{"reason":"busy","message":"上一句還在聽"}}"#,
            ),
            (200, r#"{"text":" 這是什麼 "}"#),
            (200, r#"{"text":"計數器把 q 加一"}"#),
            (200, r#"{"text":""}"#),
        ]);
        let id = start(true);
        let n = speak(id, 1.0, 1.0).unwrap();
        assert_eq!(say(id, n, ""), json!({ "text": "這是什麼" }));
        let n = speak_when(id, 1.0, 1.0, 2).unwrap();
        let v = say(id, n, "上升邊來，計數器把 q 加一。");
        assert_eq!(v, json!({ "again": true }));
        assert_eq!(hear(id, &[0; 640], 2) & 32, 32, "聽到她自己也接著聽");
        let n = speak(id, 1.0, 1.0).unwrap();
        assert_eq!(say(id, n, ""), json!({ "again": true }));
        end();
        set_token("https://x.org", None).unwrap();
    }

    #[test]
    fn 結束登出後回來的不交出去_連續失敗就不聊了() {
        let _g = test_global();
        server(&[
            (503, "{}"),
            (429, r#"{"detail":"太常講"}"#),
            (200, r#"{"text":"晚到的"}"#),
        ]);
        let id = start(false);
        let n = speak(id, 1.0, 1.0).unwrap();
        let v = say(id, n, "");
        assert!(v["error"].is_string() && v["end"] == false, "{v}");
        assert_eq!(crate::natasha::interrupt(None), None);
        assert!(
            hear(id, &[0; 640], 0) >= 0,
            "問新的一句會先打斷上一輪，聊天要接著"
        );
        let n = speak(id, 1.0, 1.0).unwrap();
        assert_eq!(say(id, n, "")["end"], true);
        // 還不知道講完沒就結束：聽寫回來了也不交
        let n = speak(id, 1.0, 0.45).unwrap();
        let late = std::thread::spawn(move || say(id, n, ""));
        std::thread::sleep(Duration::from_millis(200));
        crate::natasha::forget();
        assert_eq!(late.join().unwrap(), json!({ "drop": true }));
        assert_eq!(hear(id, &[0; 640], 0), -1);
        // 舊的那次不會收進新的
        let new = start(false);
        assert_eq!(hear(id, &[0; 640], 0), -1);
        assert_eq!(hear(new, &[0; 640], 0), 0);
        end();
        set_token("https://x.org", None).unwrap();
    }
}
