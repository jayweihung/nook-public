//! 一直聊（Android）：切句、聽寫、等他講完都在 [`nook_core::chat`]，多久暫停、結束在 [`nook_core::chat::stay`]，
//! 她什麼時候停、接著念、這句算不算打斷在 [`nook_core::chat::turns`]（同電腦版、QuarkTech），
//! 這裡轉成 Kotlin 收得到的樣子。

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use nook_core::api::Client;
use nook_core::chat::stay::{self, Move, Place, Stay};
use nook_core::chat::turns::{self, Act, Turns};
use nook_core::chat::{go_on_only, hold_only, Hers, Live, Said, Slips};
use nook_core::open_mic::{self, By, Now, Start, BUSY};
use serde_json::{json, Value};

use crate::natasha::samples;
use crate::{api, call, guard, opt_string, string, text};

/// 按了一次「一直聊」：開始時的金鑰、多久沒講話、她停錯幾次（暫停、重開麥克風不歸零）。暫停時還在，麥克風那份（[`CHAT`]）不在
struct Going {
    api: Arc<Client>,
    stay: Stay,
    slips: Slips,
    /// 這支手機減不掉喇叭的聲音，還沒告訴他（[`NO_ECHO`]）
    echo: bool,
    turns: Turns,
    /// 聽寫好、還沒交給畫面的：哪次開的麥克風、第幾次聽寫
    heard: Vec<(i64, u32, Said)>,
}

/// 沒有回音消除、開不了、中途壞了：整次都講完才聽
const NO_ECHO: &str = "這支手機減不掉喇叭的聲音，講完才聽你說，戴耳機就能插話";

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
        slips: Slips::default(),
        echo: false,
        turns: Turns::default(),
        heard: Vec::new(),
    });
    ok
}

/// 整個結束（登出也是）
pub fn over() {
    *going() = None;
    end();
}

/// 開麥克風（按下去、暫停回來），回這次的號碼。`barge`：她在念時也聽（有回音消除或戴耳機）；
/// 這次聊天裡有一次消不掉回音，之後就都等她講完
pub fn start(barge: bool) -> i64 {
    end();
    let slips = (going().as_ref()).map_or_else(Slips::default, |c| c.slips.clone());
    if !barge {
        if let Some(c) = going().as_mut() {
            c.echo |= !slips.for_good();
        }
        slips.broke();
    }
    let mut g = chat();
    *g = (g.0 + 1, Some(Arc::new(Live::open(barge, &slips))));
    g.0
}

/// 每 0.1 秒看一次。`here`：看得到「在聽」那一列、在最前面、同一串、沒有別的聲音在播。
/// `{"do":"pause"|"resume"|"end"|"deaf"|"firm","say":畫面寫的那句}`，沒事是 `None`。
/// `deaf` 是她講完才聽；`firm` 還插得了話，要多講幾個字
pub fn tick(here: bool, now: SystemTime) -> Option<Value> {
    let mut g = going();
    let Some(c) = g.as_mut() else {
        return Some(json!({ "do": "end", "say": stay::AWAY_END }));
    };
    let same = api().is_ok_and(|a| a.same_login(&c.api));
    let (what, say) = match c.stay.tick(now, here, same) {
        Some(Move::Pause) => ("pause", stay::PAUSED),
        Some(Move::Resume) => ("resume", stay::RESUMED),
        Some(Move::End(why)) => ("end", why),
        None if std::mem::take(&mut c.echo) => ("deaf", NO_ECHO),
        None => match c.slips.note()? {
            stay::FIRM => ("firm", stay::FIRM),
            say => ("deaf", say),
        },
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
    if let Some(c) = going().as_mut() {
        c.turns.away();
        c.heard.clear();
    }
}

/// 這支麥克風現在用哪組裝置：沒變就用上次量的回音
pub fn device(id: i64, name: &str) {
    if let Some(l) = live(id) {
        l.device(name);
    }
}

/// 收一段，回什麼見 [`turns::code`]；結束了是 -1
pub fn hear(id: i64, pcm: &[u8], hers: i32) -> i64 {
    let hers = match hers {
        2 => Hers::Speaking,
        1 => Hers::Thinking,
        _ => Hers::Quiet,
    };
    turns::code(live(id).and_then(|l| l.hear(&samples(pcm), hers)))
}

/// 第 `n` 次的聲音拿去聽寫，等到他真的講完才回。`hers`：她正在念的那兩句；`here` 見 [`crate::natasha::hear_at`]
fn listen(id: i64, n: u32, hers: &str, here: Option<&str>) -> Said {
    let at = crate::natasha::hear_at(here);
    let said = live(id).map_or(Said::Drop, |l| {
        l.say_heard(n, hers, |wav| {
            Ok(api().and_then(|a| a.listen_live(wav, &at))?)
        })
    });
    if matches!(said, Said::Text(_) | Said::Hold) {
        self::said();
    }
    said
}

/// [`listen`]，結果留著等 [`got`] 來拿：輪到誰只在畫面那條執行緒改
pub fn say(id: i64, n: u32, hers: &str, here: Option<&str>) {
    let said = listen(id, n, hers, here);
    if let Some(c) = going().as_mut() {
        c.heard.push((id, n, said));
    }
}

fn act(a: Act, t: &Turns) -> Value {
    match a {
        Act::Hold => json!({ "k": "hold" }),
        Act::Cut => json!({ "k": "cut" }),
        Act::GoOn => json!({ "k": "go" }),
        Act::Listen(n) => json!({ "k": "listen", "n": n }),
        Act::Say(s) => json!({ "k": "say", "text": s, "over": t.cuts(), "held": t.holds() }),
        Act::Note(s) => json!({ "k": "note", "text": s }),
        Act::End(s) => json!({ "k": "end", "text": s }),
    }
}

/// 麥克風那邊的事（`Talk` 的 `on`）：畫面照著做的 `{"k"}`；裝置壞了這類不是他講話的是 `None`。
/// `wrote`：對方這則已經寫出字了
pub fn on(kind: i32, n: u32, wrote: bool) -> Option<Value> {
    let e = turns::event(kind, n)?;
    let mut g = going();
    let t = &mut g.as_mut()?.turns;
    let a = t.on_while(e, wrote);
    Some(act(a, t))
}

/// 第 `n` 次聽寫回來了：照順序做的 `[{"k"}]`。`hold` 在這裡是他說了「等一下」。`moved`：問的那張翻走了，不送；
/// `stay`：還停著等他（「等一下」也能用打的說、按繼續解掉）；`talking`：他現在正在講
pub fn got(id: i64, n: u32, moved: bool, stay: bool, talking: bool) -> Vec<Value> {
    let mut g = going();
    let Some(c) = g.as_mut() else { return vec![] };
    let Some(i) = c.heard.iter().position(|h| (h.0, h.1) == (id, n)) else {
        return vec![];
    };
    let mut said = c.heard.swap_remove(i).2;
    if matches!(said, Said::Error { login: true, .. }) {
        return vec![json!({ "k": "login" })];
    }
    let mut out = vec![];
    if moved && matches!(said, Said::Text(_)) {
        said = Said::Drop;
        out.push(json!({ "k": "moved" }));
    }
    c.turns.keep(stay);
    let acts = c.turns.got(said, talking);
    out.extend(acts.into_iter().map(|a| act(a, &c.turns)));
    out
}

/// 他按了「換我說」、打字叫她等：前面停著的都不算了
pub fn next() {
    if let Some(c) = going().as_mut() {
        c.turns.next();
    }
}

/// 1 他開口了、她先停著；2 還有在聽寫的；4 要多講幾個字她才停
pub fn turn() -> i32 {
    (going().as_ref()).map_or(0, |c| {
        i32::from(c.turns.holds())
            | i32::from(c.turns.hearing()) << 1
            | i32::from(c.slips.firm()) << 2
    })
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
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatDevice<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    name: JString<'l>,
) {
    guard(&mut env, (), |env| {
        let name = string(env, &name)?;
        device(id, &name);
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatSilenced<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    off: jboolean,
) {
    guard(&mut env, (), |_| {
        if let Some(l) = live(id) {
            l.silenced(off != 0);
        }
        Ok(())
    })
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
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    n: jint,
    hers: JString<'l>,
    here: JString<'l>,
) {
    guard(&mut env, (), |env| {
        let (hers, here) = (string(env, &hers)?, opt_string(env, &here)?);
        say(id, n.max(0) as u32, &hers, here.as_deref());
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatOn<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    kind: jint,
    n: jint,
    wrote: jboolean,
) -> jstring {
    call(env, |_| {
        Ok(on(kind, n.max(0) as u32, wrote != 0).and_then(text))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatGot<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    n: jint,
    moved: jboolean,
    stay: jboolean,
    talking: jboolean,
) -> jstring {
    call(env, |_| {
        let acts = got(id, n.max(0) as u32, moved != 0, stay != 0, talking != 0);
        Ok(text(Value::Array(acts)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatNext<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
) {
    guard(&mut env, (), |_| {
        next();
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_chatTurn<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jint {
    guard(&mut env, 0, |_| Ok(turn()))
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

/// 一直聊要不要自己開始（[`nook_core::open_mic`]）：`by` 是 talk、button、type、open，其他當作不是他按的。
/// 回 "yes" 開；空的不開；其他是不開、要說給他看的那句
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_talkStart<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    by: JString<'l>,
    never: jboolean,
    ended: jboolean,
    voice: jboolean,
    busy: jboolean,
    playing: jboolean,
    other: jboolean,
) -> jstring {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let by = match string(env, &by)?.as_str() {
            "talk" => By::Talk,
            "button" | "say" => By::Button,
            "type" => By::Type,
            "open" => By::Open,
            _ => By::Own,
        };
        let now = Now {
            never: never != 0,
            ended: ended != 0,
            voice: voice != 0,
            busy: busy != 0,
            playing: playing != 0,
            other: other != 0,
        };
        let say = match open_mic::start(by, now) {
            Start::Yes => "yes",
            Start::No => "",
            Start::Busy => BUSY,
        };
        Ok(env.new_string(say)?.into_raw())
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
        let n = speak(id, 1.0, 2.0).unwrap();
        assert_eq!(listen(id, n, "", None), Said::Text("這是什麼".into()));
        let n = speak_when(id, 1.0, 2.0, 2).unwrap();
        let v = listen(id, n, "上升邊來，計數器把 q 加一。", None);
        assert_eq!(v, Said::Again);
        assert_eq!(hear(id, &[0; 640], 2) & 32, 32, "聽到她自己也接著聽");
        let n = speak(id, 1.0, 2.0).unwrap();
        // 講了一秒卻沒聽出字：要說，不能默默不理他
        let v = listen(id, n, "", None);
        assert!(
            matches!(&v, Said::Error { why, .. } if why == nook_core::chat::UNCLEAR),
            "{v:?}"
        );
        end();
        set_token("http://127.0.0.1:9", None).unwrap();
    }

    #[test]
    fn 結束登出後回來的不交出去_聽寫沒接上自己再試_不結束() {
        let _g = test_global();
        server(&[
            (503, "{}"),
            (
                503,
                r#"{"detail":{"reason":"asr_down","message":"聽寫暫時沒開"}}"#,
            ),
            (200, r#"{"text":"這是什麼"}"#),
            (429, r#"{"detail":"太常講"}"#),
            (429, r#"{"detail":"太常講"}"#),
            (200, r#"{"text":"晚到的"}"#),
        ]);
        let id = start(false);
        let n = speak(id, 1.0, 2.0).unwrap();
        assert_eq!(listen(id, n, "", None), Said::Text("這是什麼".into()));
        assert_eq!(crate::natasha::interrupt(None), None);
        assert!(
            hear(id, &[0; 640], 0) >= 0,
            "問新的一句會先打斷上一輪，聊天要接著"
        );
        for _ in 0..2 {
            let n = speak(id, 1.0, 2.0).unwrap();
            let v = listen(id, n, "", None);
            assert!(matches!(v, Said::Error { login: false, .. }), "{v:?}");
            assert!(hear(id, &[0; 640], 0) >= 0, "沒聽成不結束聊天");
        }
        // 還不知道講完沒就結束：聽寫回來了也不交
        let n = speak(id, 1.0, 0.45).unwrap();
        let late = std::thread::spawn(move || listen(id, n, "", None));
        std::thread::sleep(Duration::from_millis(200));
        crate::natasha::forget();
        assert_eq!(late.join().unwrap(), Said::Drop);
        assert_eq!(hear(id, &[0; 640], 0), -1);
        // 舊的那次不會收進新的
        let new = start(false);
        assert_eq!(hear(id, &[0; 640], 0), -1);
        assert_eq!(hear(new, &[0; 640], 0), 0);
        end();
        set_token("http://127.0.0.1:9", None).unwrap();
    }

    /// 每 5 秒看一次、看 `secs` 秒，回第一件事
    fn watch(from: SystemTime, secs: u64, here: bool) -> Option<Value> {
        (1..=secs / 5).find_map(|i| tick(here, from + Duration::from_secs(i * 5)))
    }

    #[test]
    fn 安靜不停_離開只暫停_登出換人才整個結束() {
        let _g = test_global();
        set_token("http://127.0.0.1:9", None).unwrap();
        assert!(!open(), "沒登入不開");
        assert_eq!(tick(true, SystemTime::now()).unwrap()["do"], "end");
        set_token("http://127.0.0.1:9", Some("k".into())).unwrap();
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
        set_token("http://127.0.0.1:9", Some("k".into())).unwrap();
        let t = t0 + Duration::from_secs(61);
        assert_eq!(tick(true, t), None);
        set_token("http://127.0.0.1:9", Some("別人".into())).unwrap();
        assert_eq!(tick(true, t).unwrap()["do"], "end");
        assert!(open());
        set_token("http://127.0.0.1:9", None).unwrap();
        assert_eq!(tick(true, SystemTime::now()).unwrap()["do"], "end");
    }

    #[test]
    fn 一直聽到她自己就改成講完才聽_暫停回來也照舊() {
        let _g = test_global();
        set_token("http://127.0.0.1:9", Some("k".into())).unwrap();
        assert!(open());
        let id = start(true);
        assert_eq!(hear(id, &[0; 1920], 2) & 32, 32);
        let slips = || going().as_ref().unwrap().slips.clone();
        let deaf = |say| Some(json!({ "do": "deaf", "say": say }));
        let wrong = || {
            (0..3).for_each(|_| _ = slips().wrong());
            let firm = json!({ "do": "firm", "say": stay::FIRM });
            assert_eq!(tick(true, SystemTime::now()), Some(firm), "還插得了話");
            assert_eq!(turn(), 4);
            (0..3).for_each(|_| _ = slips().wrong());
        };
        // 停錯 3 次先要多講幾個字，再 3 次：這段先不聽，暫停回來也照舊；他真的講一句就恢復
        wrong();
        assert_eq!(tick(true, SystemTime::now()), deaf(stay::RESTED));
        assert_eq!(tick(true, SystemTime::now()), None, "只說一次");
        let id = start(true);
        assert_eq!(hear(id, &[0; 1920], 2) & 32, 0);
        slips().right(true);
        assert_eq!(turn(), 0);
        assert_eq!(hear(id, &[0; 1920], 2) & 32, 32);
        // 滿 3 回：整次都等她講完
        wrong();
        assert_eq!(tick(true, SystemTime::now()), deaf(stay::RESTED));
        slips().right(true);
        wrong();
        assert_eq!(tick(true, SystemTime::now()), deaf(stay::DEAFENED));
        slips().right(true);
        let id = start(true);
        assert_eq!(hear(id, &[0; 1920], 2) & 32, 0);
        // 有一次消不掉回音，這次聊天之後都等她講完：說一次，重開麥克風不再說
        assert!(open());
        start(false);
        assert_eq!(tick(true, SystemTime::now()), deaf(NO_ECHO));
        start(false);
        let id = start(true);
        assert_eq!(hear(id, &[0; 1920], 2) & 32, 0);
        assert_eq!(tick(true, SystemTime::now()), None);
        assert!(open());
        let id = start(true);
        assert_eq!(hear(id, &[0; 1920], 2) & 32, 32, "重新按一次就照原本的");
        over();
        set_token("http://127.0.0.1:9", None).unwrap();
    }

    /// 聽寫好了，換畫面來拿
    fn put(id: i64, n: u32, said: Said) {
        going().as_mut().unwrap().heard.push((id, n, said));
    }

    #[test]
    fn 他開口她就停_咳嗽接著念_一句話才算打斷() {
        let _g = test_global();
        set_token("http://127.0.0.1:9", Some("k".into())).unwrap();
        assert!(open());
        let id = start(true);
        assert_eq!(on(4, 0, false), Some(json!({ "k": "cut" })));
        assert_eq!(on(5, 1, false), Some(json!({ "k": "listen", "n": 1 })));
        assert_eq!((turn(), on(9, 0, false)), (3, None), "麥克風壞了不是他講話");
        put(id, 1, Said::Again);
        assert_eq!(got(id, 1, false, false, false), [json!({ "k": "go" })]);
        assert_eq!(turn(), 0);
        assert!(got(id, 1, false, false, false).is_empty(), "拿過就沒了");
        // 一句話蓋過她；聽寫回來時他已經在講下一句：先不出聲
        on(4, 0, false);
        on(5, 2, false);
        put(id, 2, Said::Text("為什麼".into()));
        let v = json!({ "k": "say", "text": "為什麼", "over": true, "held": true });
        assert_eq!(got(id, 2, false, false, true), [v]);
        // 她還沒出字：不算打斷。問的那張翻走了：不送
        next();
        on(1, 0, false);
        on(5, 3, false);
        put(id, 3, Said::Text("還有".into()));
        assert_eq!(got(id, 3, false, false, false)[0]["over"], false);
        on(1, 0, true);
        on(5, 4, true);
        put(id, 4, Said::Text("這張".into()));
        let v = [json!({ "k": "moved" }), json!({ "k": "go" })];
        assert_eq!(got(id, 4, true, false, false), v);
        // 他說過「等一下」：咳嗽也不接著念
        on(4, 0, false);
        on(5, 5, false);
        put(id, 5, Said::Drop);
        assert!(got(id, 5, false, true, false).is_empty());
        // 關了麥克風：停著的、還在聽寫的都不算
        on(4, 0, false);
        on(5, 6, false);
        put(id, 6, Said::Text("晚到的".into()));
        end();
        assert_eq!(turn(), 0);
        assert!(got(id, 6, false, false, false).is_empty());
        over();
        set_token("http://127.0.0.1:9", None).unwrap();
    }
}
