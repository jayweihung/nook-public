//! 一直聊（Android）：切句、聽寫、等他講完都在 [`nook_core::chat`]，多久暫停、結束在 [`nook_core::chat::stay`]，
//! 這裡轉成 Kotlin 收得到的樣子。

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use nook_core::api::Client;
use nook_core::chat::stay::{self, Move, Place, Stay};
use nook_core::chat::{go_on_only, hold_only, Event, Hers, Live, Said};
use serde_json::{json, Value};

use crate::natasha::samples;
use crate::{api, call, guard, string, text};

/// 按了一次「一直聊」：開始時的金鑰、多久沒講話、改成她講完才聽了沒。暫停時還在，麥克風那份（[`CHAT`]）不在
struct Going {
    api: Arc<Client>,
    stay: Stay,
    deaf: bool,
}

static GOING: Mutex<Option<Going>> = Mutex::new(None);

fn going() -> MutexGuard<'static, Option<Going>> {
    GOING.lock().unwrap_or_else(|e| e.into_inner())
}

/// 第幾次開麥克風、現在這次；關了是 `None`
static CHAT: Mutex<(i64, Option<Arc<Live>>)> = Mutex::new((0, None));

fn chat() -> MutexGuard<'static, (i64, Option<Arc<Live>>)> {
    CHAT.lock().unwrap_or_else(|e| e.into_inner())
}

/// 還是第 `id` 次聊
fn live(id: i64) -> Option<Arc<Live>> {
    let g = chat();
    g.1.clone().filter(|_| g.0 == id)
}

/// 按了一直聊；沒登入是 `false`
pub fn open() -> bool {
    let api = api().ok();
    let ok = api.is_some();
    *going() = api.map(|api| Going {
        api,
        stay: Stay::new(Place::Phone, SystemTime::now()),
        deaf: false,
    });
    ok
}

/// 整個結束（登出也是）
pub fn over() {
    *going() = None;
    end();
}

/// 開麥克風（按下去、暫停回來），回這次的號碼。`barge`：她在念時也聽（有回音消除或戴耳機）；
/// 這次聊天已經改成她講完才聽的照舊
pub fn start(barge: bool) -> i64 {
    end();
    let deaf = going().as_ref().is_some_and(|g| g.deaf);
    let mut g = chat();
    *g = (g.0 + 1, Some(Arc::new(Live::lasting(barge && !deaf))));
    g.0
}

/// 每 0.1 秒看一次。`here`：看得到「在聽」那一列、在最前面、同一串、沒有別的聲音在播。
/// `{"do":"pause"|"resume"|"end"|"deaf","say":畫面寫的那句}`，沒事是 `None`
pub fn tick(here: bool, now: SystemTime) -> Option<Value> {
    let live = chat().1.clone();
    let mut g = going();
    let Some(c) = g.as_mut() else {
        return Some(json!({ "do": "end", "say": stay::AWAY_END }));
    };
    let same = api().is_ok_and(|a| a.same_login(&c.api));
    let (what, say) = match c.stay.tick(now, here, same) {
        Some(Move::Pause) => ("pause", stay::PAUSED),
        Some(Move::Resume) => ("resume", stay::RESUMED),
        Some(Move::End(why)) => ("end", why),
        None => {
            let deaf = !c.deaf && live.is_some_and(|l| l.deafened());
            if !deaf {
                return None;
            }
            c.deaf = true;
            ("deaf", stay::DEAFENED)
        }
    };
    Some(json!({ "do": what, "say": say }))
}

/// 他真的講了一句、打字送出
pub fn said() {
    if let Some(c) = going().as_mut() {
        c.stay.said(SystemTime::now());
    }
}

/// 還要不要撐著螢幕不暗
pub fn bright() -> bool {
    (going().as_ref()).is_some_and(|c| c.stay.bright(SystemTime::now()))
}

/// 關麥克風（暫停、結束）：手上的聲音丟掉，還在聽寫的回來也不算
pub fn end() {
    if let Some(l) = chat().1.take() {
        l.end();
    }
}

/// 收一段：最低 4 位是什麼事（0 沒事、1 開口、2 先小聲、3 還回去、4 插話、5 要聽寫），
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
        // 安靜多久、聊多久結束看 [`tick`]
        None | Some(Event::Idle | Event::Full) => (0, 0),
        Some(Event::Talk) => (1, 0),
        Some(Event::Duck) => (2, 0),
        Some(Event::Back) => (3, 0),
        Some(Event::Cut) => (4, 0),
        Some(Event::Send(n)) => (5, n),
    };
    kind | i64::from(h.talking) << 4 | i64::from(h.barge) << 5 | i64::from(n) << 8
}

/// 第 `n` 次的聲音拿去聽寫，等到他真的講完才回：`{"text"}`；只說了「等一下」這類 `{"hold"}`；作廢、結束了 `{"drop"}`；沒聽到字、聽到的是她自己
/// （`hers`：她正在念的那兩句）`{"again"}`；失敗 `{"error","login","end"}`，`end` 是連續失敗、不聊了
pub fn say(id: i64, n: u32, hers: &str) -> Value {
    let said = live(id).map_or(Said::Drop, |l| {
        l.say(n, hers, |wav| Ok(api().and_then(|a| a.listen_live(wav))?))
    });
    if matches!(said, Said::Text(_) | Said::Hold) {
        self::said();
    }
    match said {
        Said::Drop => json!({ "drop": true }),
        Said::Text(t) => json!({ "text": t }),
        Said::Hold => json!({ "hold": true }),
        Said::Again => json!({ "again": true }),
        Said::Error { why, login, end } => json!({ "error": why, "login": login, "end": end }),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatOpen<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |_| Ok(open().into()))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatOver<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
) {
    guard(&mut env, (), |_| {
        over();
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatTick<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    here: jboolean,
) -> jstring {
    call(env, |_| {
        Ok(tick(here != 0, SystemTime::now()).and_then(text))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatSaid<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
) {
    guard(&mut env, (), |_| {
        said();
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatBright<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |_| Ok(bright().into()))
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

/// 她停著等的時候，這句只是叫她接著說（「繼續」「go on」）
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_goOnOnly<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    said: JString<'l>,
) -> jboolean {
    guard(&mut env, JNI_FALSE, |env| {
        Ok(go_on_only(&string(env, &said)?).into())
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

    /// 每 5 秒看一次、看 `secs` 秒，回第一件事
    fn watch(from: SystemTime, secs: u64, here: bool) -> Option<Value> {
        (1..=secs / 5).find_map(|i| tick(here, from + Duration::from_secs(i * 5)))
    }

    #[test]
    fn 安靜不停_離開只暫停_登出換人才整個結束() {
        let _g = test_global();
        set_token("https://x.org", None).unwrap();
        assert!(!open(), "沒登入不開");
        assert_eq!(tick(true, SystemTime::now()).unwrap()["do"], "end");
        set_token("https://x.org", Some("k".into())).unwrap();
        assert!(open() && bright());
        let id = start(true);
        let t0 = SystemTime::now();
        // 她一直在念、麥克風聽到的都不是他：29 分鐘不停，滿 30 分鐘就算她還在念也停
        assert_eq!(hear(id, &[0; 1920], 2) & 15, 0);
        assert_eq!(watch(t0, 29 * 60, true), None);
        let v = watch(t0 + Duration::from_secs(29 * 60), 70, true).unwrap();
        assert_eq!(v, json!({ "do": "end", "say": stay::QUIET_END }));
        // 暫停：關麥克風的是 Kotlin（end），回來說接著聽
        assert!(open());
        let (id, t0) = (start(true), SystemTime::now());
        assert_eq!(tick(false, t0).unwrap()["do"], "pause");
        end();
        assert_eq!(hear(id, &[0; 1920], 0), -1);
        assert!(!bright());
        let v = tick(true, t0 + Duration::from_secs(60)).unwrap();
        assert_eq!(v, json!({ "do": "resume", "say": stay::RESUMED }));
        // 畫面重建又設同一把金鑰不算換；換一把、登出就結束
        set_token("https://x.org", Some("k".into())).unwrap();
        let t = t0 + Duration::from_secs(61);
        assert_eq!(tick(true, t), None);
        set_token("https://x.org", Some("別人".into())).unwrap();
        assert_eq!(tick(true, t).unwrap()["do"], "end");
        assert!(open());
        set_token("https://x.org", None).unwrap();
        assert_eq!(tick(true, SystemTime::now()).unwrap()["do"], "end");
    }

    #[test]
    fn 一直聽到她自己就改成講完才聽_暫停回來也照舊() {
        let _g = test_global();
        set_token("https://x.org", Some("k".into())).unwrap();
        assert!(open());
        let id = start(true);
        assert_eq!(hear(id, &[0; 1920], 2) & 32, 32);
        live(id).unwrap().deafen();
        let v = tick(true, SystemTime::now()).unwrap();
        assert_eq!(v, json!({ "do": "deaf", "say": stay::DEAFENED }));
        assert_eq!(tick(true, SystemTime::now()), None, "只說一次");
        let id = start(true);
        assert_eq!(hear(id, &[0; 1920], 2) & 32, 0);
        assert!(open());
        let id = start(true);
        assert_eq!(hear(id, &[0; 1920], 2) & 32, 32, "重新按一次就照原本的");
        over();
        set_token("https://x.org", None).unwrap();
    }
}
