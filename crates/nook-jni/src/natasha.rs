//! Natasha（第 5 步，Android）：跟桌面同一批 /knowledge/agents API、同一份切句（nook_core::natasha）。
//! context 的書（哪本、哪頁、選的字）由這裡照開著的書補上，Kotlin 只說在哪個畫面；錄音、播放、畫面在 Kotlin。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use jni::objects::{JByteArray, JClass, JLongArray, JString};
use jni::sys::{jboolean, jbyteArray, jint, jlong, jstring};
use jni::JNIEnv;
use nook_core::api::{ApiError, Client};
use nook_core::avatar_file;
use nook_core::ear::Ear;
use nook_core::handoff::{Card, Press, DO, NO};
use nook_core::lesson::Figure;
use nook_core::natasha::{
    self, BookAt, Cut, Follow, HearAt, How, Line, Live, MediaAt, MoodAt, Seeing, Speech, TrendAt,
    WikiAt,
};
use nook_core::reader::At;
use nook_core::slot::{self, Slot};
use nook_core::typing;
use nook_core::voices::Pick;
use nook_draw::avatar::file::{self as model_file, Fetch, No};
use serde_json::{json, Value};

use crate::lesson::{fig_key, with_fig};
use crate::{api, api_err, call, fail, guard, lock, open, opt_string, string, text};

/// 切到哪了（新的一輪、插話、登出時重來）
static SPEECH: Mutex<Option<Speech>> = Mutex::new(None);
/// 正在念的那句（Kotlin 的念稿執行緒一次只讀一句）：common 的那份，停掉時不用等後端（#1253）
static TTS: Slot = Slot::new();
/// forget 一次加一：讀網路時不拿著鎖（forget 不用等），讀完看這個決定放不放回去（審查 a25f480）
static TTS_ROUND: AtomicU64 = AtomicU64::new(0);

fn speech() -> MutexGuard<'static, Option<Speech>> {
    SPEECH.lock().unwrap_or_else(|e| e.into_inner())
}

/// 每一串談好的草稿（#1303）；一般那串是空字串
static CARDS: Mutex<Option<HashMap<String, Card>>> = Mutex::new(None);
/// 他按了、還沒送出去的：按完馬上換到別串再按，兩下都要送
static PRESSED: Mutex<Vec<(String, Press)>> = Mutex::new(Vec::new());

fn card<T>(topic: &str, f: impl FnOnce(&mut Card) -> T) -> T {
    let mut g = CARDS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_default().entry(topic.into()).or_default())
}

/// 那一串的卡：`{"view":[`nook_core::handoff::View`]|null,"do","no","again":幾毫秒後再問|null,"go":有一下要送}`。
/// op：空的只看；flip（id 是哪一樣）、more、read、back、to（開關名單）、give（id 是哪一格）；make、no 是他按了（id 是畫面上那份的 seen），
/// go 是 true 就叫 [`card_send`]
pub fn card_do(topic: &str, op: &str, id: &str) -> Value {
    card(topic, |c| {
        match op {
            "flip" => c.flip(id),
            "more" => c.show_all(),
            "to" => c.choose(),
            "give" => c.give(id),
            "read" => c.read(true),
            "back" => c.read(false),
            _ => {}
        }
        let press = match op {
            "make" => c.press(true, id),
            "no" => c.press(false, id),
            _ => None,
        };
        let go = press.is_some();
        if let Some(p) = press {
            (PRESSED.lock().unwrap_or_else(|e| e.into_inner())).push((topic.into(), p));
        }
        json!({ "view": c.view(), "do": DO, "no": NO, "again": c.again().map(|d| d.as_millis() as u64), "go": go })
    })
}

/// 送他剛按的那一下；沒成的原因寫在卡上，金鑰沒了才回錯誤
pub fn card_send() -> Value {
    let (topic, p) = {
        let mut g = PRESSED.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_empty() {
            return json!({});
        }
        g.remove(0)
    };
    let got = api().and_then(|a| Ok((a.press_draft(&p)?, a)));
    match got {
        // 送的時候登出、換人了：不把上一個人的放回去
        Ok((_, a)) if !api().is_ok_and(|b| b.same_login(&a)) => json!({}),
        Ok((d, _)) => {
            card(&topic, |c| c.pressed(Ok(d)));
            json!({})
        }
        Err(e @ ApiError::Unauthorized) => api_err(e),
        Err(e) => {
            card(&topic, |c| c.pressed(Err(e.to_string())));
            json!({})
        }
    }
}

/// 等開任務、等結果時再拿一次那一串；做到哪變了才帶 `lines`（多了結果那一行）
pub fn card_poll(topic: &str) -> Value {
    let turn = card(topic, |c| c.turn());
    let t = Some(topic).filter(|t| !t.is_empty());
    match api().and_then(|a| Ok((a.chat_again(t)?, a))) {
        Ok((_, a)) if !api().is_ok_and(|b| b.same_login(&a)) => json!({}),
        Ok((c, a)) => {
            if card(topic, |k| k.take(c.draft, turn)) {
                json!({ "lines": shown(&a, &c.chat) })
            } else {
                json!({})
            }
        }
        Err(e @ ApiError::Unauthorized) => api_err(e),
        // 不是他按的：拿不到就等下一次
        Err(_) => json!({}),
    }
}

/// 草稿和按了還沒送的是上一個帳號的：不留
pub fn drop_cards() {
    *CARDS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    PRESSED.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// 登出、換人：切句和念到一半的都丟掉，一直聊也結束，草稿清掉
pub fn forget() {
    stop_board_sync();
    drop_cards();
    crate::thread::forget();
    crate::chat::over();
    nook_core::chat::forget();
    common_pad_jni::forget();
    hush();
}

/// 只有按鈕能開始。畫面定時呼叫只讀現有連線，登出後晚到的呼叫不能把它再打開。
static BOARD_SYNC: Mutex<Option<(String, nook_core::ink_sync::Sharing)>> = Mutex::new(None);

// 畫面先清板並停止傳送，背景 sign_out 取走連線，撤銷完成或失敗才關。
static LOGOUT_LINE: Mutex<Option<nook_core::ink_sync::Line>> = Mutex::new(None);

fn begin_board_logout() {
    let sync = lock(&BOARD_SYNC).take();
    if let Some((_, share)) = sync {
        *lock(&LOGOUT_LINE) = share.into_logout();
    }
    common_pad_jni::forget();
}

pub(crate) fn logout_line() -> Option<nook_core::ink_sync::Line> {
    begin_board_logout();
    lock(&LOGOUT_LINE).take()
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_beginBoardLogout(
    mut env: JNIEnv,
    _: JClass,
) {
    guard(&mut env, (), |_| {
        begin_board_logout();
        Ok(())
    })
}

pub(crate) fn stop_board_sync() {
    *lock(&BOARD_SYNC) = None;
}

fn board_sync(key: Option<String>, start: bool) -> Option<String> {
    let mut current = lock(&BOARD_SYNC);
    if key.is_none() || start {
        if let Some((old, share)) = current.take() {
            if let Err(scope) = share.stop() {
                return board_revoked(&old, scope);
            }
        }
    }
    let key = key?;
    if start {
        let tutor = if key.is_empty() {
            ""
        } else {
            key.strip_prefix("tutor:").filter(|s| !s.is_empty())?
        };
        let share = nook_core::ink_sync::Sharing::new(api().ok()?, tutor)?;
        *current = Some((key.clone(), share));
    }
    let (_, share) = current.as_mut().filter(|(k, _)| *k == key)?;
    match common_pad_jni::pad(&key, |p| share.tick(p)) {
        Some(Ok(changed)) => text(
            json!({"label":share.label(), "changed":changed, "ms":nook_core::ink_sync::BEAT.as_millis()}),
        ),
        Some(Err(scope)) => {
            *current = None;
            board_revoked(&key, scope)
        }
        None => {
            let (old, share) = current.take()?;
            board_revoked(&old, share.stop().err()?)
        }
    }
}

fn board_revoked(key: &str, scope: nook_core::ink_sync::Revoked) -> Option<String> {
    use nook_core::ink_sync::Revoked;
    match scope {
        Revoked::Board => {
            common_pad_jni::forget_board(key);
            if let Some(tutor) = key.strip_prefix("tutor:") {
                crate::lesson::forget_pending_ink(Some(tutor));
            }
            text(json!({"peerRevoked":true,"key":key}))
        }
        Revoked::Account => {
            common_pad_jni::forget();
            crate::lesson::forget_pending_ink(None);
            text(json!({"revoked":true}))
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_boardSync<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    key: JString<'l>,
    start: jboolean,
) -> jstring {
    call(env, |env| {
        Ok(board_sync(opt_string(env, &key)?, start != 0))
    })
}

/// 切句和念到一半的都丟掉
fn hush() {
    let _sp = next_round();
    tts_stop();
}

/// 換一輪（送出新的一句、停下來）：切句重來。拿著切句的鎖加：上一輪還在等進度、等收尾的那條回來看得到已經換了，
/// 不把舊的那則接進來。不然同樣的字會算念過了，新的那則只出字不出聲（#1474）
fn next_round() -> MutexGuard<'static, Option<Speech>> {
    let mut sp = speech();
    *sp = None;
    TTS_ROUND.fetch_add(1, Ordering::SeqCst);
    sp
}

/// 第 `round` 輪新寫完、可以念的句子；已經換一輪了就沒有。done：寫完了，切句收起來
fn say_in(round: u64, text: &str, moods: &[MoodAt], done: bool) -> Value {
    let mut sp = speech();
    if TTS_ROUND.load(Ordering::SeqCst) != round {
        return json!([]);
    }
    let say = said_json(sp.get_or_insert_with(Speech::default), text, moods, done);
    if done {
        *sp = None;
    }
    say
}

/// 這句不念了：在等聲音的馬上放開，後端卡住也不擋下一句
pub fn tts_stop() {
    TTS.stop();
}

/// 她回答裡的圖（#778）：給過畫面的那幾張、拿過的原圖（網址 → 檔，新的在後）。
/// 捲回來、點開放大都不用再抓。哪個帳號拿的就只給那個帳號
struct Figures {
    api: Arc<Client>,
    figs: HashMap<i64, Figure>,
    got: Vec<(String, Vec<u8>)>,
}
static FIGURES: Mutex<Option<Figures>> = Mutex::new(None);
/// 原圖最多留這麼多（一張書頁可以到 8 MB）
const FIGURES_MAX: usize = 32 * 1024 * 1024;

/// 現在登入的還是 `api` 才看得到那份；不是（登出、換帳號）是 None，晚回來的就不寫進別人的
fn figures(api: &Client) -> Option<MutexGuard<'static, Option<Figures>>> {
    // 先拿這把再看帳號：[`drop_figures`] 是換完帳號才清，怎麼交錯都不會留下上一個的
    let g = lock(&FIGURES);
    self::api().ok()?.same_login(api).then_some(g)
}

/// 登出、換帳號：圖都丟掉（API 換好之後才叫）
pub(crate) fn drop_figures() {
    *lock(&FIGURES) = None;
}

/// 給畫面的圖先記著，畫面照 key 來拿（[`figure`]）
pub(crate) fn keep<'a>(api: &Arc<Client>, new: impl Iterator<Item = &'a Figure>) {
    let Some(mut g) = figures(api) else { return };
    let f = match g.take() {
        Some(f) if f.api.same_login(api) => f,
        _ => Figures {
            api: api.clone(),
            figs: HashMap::new(),
            got: vec![],
        },
    };
    let f = g.insert(f);
    f.figs.extend(new.map(|f| (fig_key(f), f.clone())));
}

/// 對話串給畫面，圖先記著
fn shown(api: &Arc<Client>, chat: &[Line]) -> Value {
    keep(api, chat.iter().filter_map(|l| l.figure.as_ref()));
    lines(chat)
}

/// 她回答裡 key（[`fig_key`]）那張圖，同 [`crate::lesson::answer_pic`]
pub fn figure(key: i64, w: u32, h: u32) -> Option<Vec<u8>> {
    let api = api().ok()?;
    let f = figures(&api)?.as_ref()?.figs.get(&key)?.clone();
    crate::lesson::answer_pic(&f, w, h, |url| {
        if let Some((_, b)) = (figures(&api)?.as_ref()?.got.iter()).find(|(u, _)| u == url) {
            return Some(b.clone());
        }
        let b = crate::lesson::original(&api, url)?;
        let mut g = figures(&api)?;
        let got = &mut g.as_mut()?.got;
        got.retain(|(u, _)| u != url);
        got.push((url.into(), b.clone()));
        while got.len() > 1 && got.iter().map(|(_, b)| b.len()).sum::<usize>() > FIGURES_MAX {
            got.remove(0);
        }
        Some(b)
    })
}

fn lines(chat: &[Line]) -> Value {
    chat.iter()
        .map(|l| {
            let x = json!({ "id": l.id, "ids": l.ids, "mine": !l.hers() && !l.result(), "result": l.result().then(|| l.result_head()), "body": l.body, "sources": l.sources, "moods": l.moods,
            "pictures": l.pictures.iter().map(|p| p.id).collect::<Vec<_>>() });
            with_fig(x, l.figure.as_ref())
        })
        .collect()
}

/// 新寫完的句子（`done` 時連最後沒句號的）：`[[句子, 原文從哪, 到哪, 語氣|null]]`，位置是 byte，
/// Kotlin 原樣交給 natashaRich 標出正在念的那句（#917），語氣念到那句時交給人物（#1043）
fn said_json(sp: &mut Speech, text: &str, moods: &[MoodAt], done: bool) -> Value {
    sp.feed_at(text, done)
        .into_iter()
        .map(|(s, r)| json!([s, r.start, r.end, natasha::mood_at(moods, text, r.start)]))
        .collect()
}

/// Kotlin 說的畫面（`{"screen","media":{"id","ms","lesson":聽力教材開著},"wiki","scroll","height"（頁在畫面上才給）,"selection","list":"tree"（分類樹在畫面上）,"tab","report","video","notes","visible","seen"（畫面上的字，別的都沒說到才用）}`）加上開著的書、開著的課 → 送後端的 context
pub fn seeing(here: &Value) -> Seeing {
    seeing_of(here, true)
}

/// `full` false：只算是哪一串用（晶片不讀檔案內容、不列畫面上的清單）
pub(crate) fn seeing_of(here: &Value, full: bool) -> Seeing {
    let s = |k: &str| here.get(k).and_then(Value::as_str).map(str::to_string);
    let screen = match here.get("screen").and_then(Value::as_str) {
        Some("library") => "library",
        Some("reader") => "reader",
        Some("media") => "media",
        Some("wiki") => "wiki",
        Some("trend") => "trend",
        Some("classroom") => "classroom",
        Some("chip") => "chip",
        _ => "natasha",
    };
    let mut out = Seeing {
        screen,
        ..Default::default()
    };
    match screen {
        "reader" => {
            out.book = open().as_ref().map(|b| {
                let (page, cfi) = match &b.at {
                    Some(At::Page(p)) => (Some(*p), None),
                    Some(At::Cfi(c)) => (None, Some(c.clone())),
                    None => (None, None),
                };
                BookAt {
                    id: b.id as i64,
                    page,
                    cfi,
                    selection: b.selection.clone(),
                }
            });
            if out.book.is_none() {
                out.screen = "library";
            }
        }
        "media" => {
            out.media = here.get("media").and_then(|m| {
                let id = m.get("id")?.as_str()?.to_string();
                let ms = m.get("ms").and_then(Value::as_i64);
                Some(MediaAt {
                    // 正在播的那句；前後的字幕後端照位置自己讀
                    selection: ms.and_then(|ms| crate::media::line(&id, ms)),
                    id,
                    position_ms: ms,
                    transcript: None,
                })
            });
            // 聽力教材開著：單字、重點句
            let lesson = here.pointer("/media/lesson").and_then(Value::as_bool);
            if let Some(m) = (out.media.as_ref()).filter(|_| full && lesson == Some(true)) {
                out.visible = crate::media::lesson_seen(&m.id);
            }
        }
        "wiki" => {
            // 捲到哪（頁的 CSS px）換成小節的名字
            let n = |k: &str| here.get(k).and_then(Value::as_f64).map(|n| n as f32);
            let at = n("scroll").zip(n("height")).filter(|_| full);
            // selection：頁上選著的字，或「請 Natasha 講解」那段（wikiExplain 給的 text）
            // 首頁的路徑是空的，後端認 index
            out.wiki = s("wiki").map(|w| WikiAt {
                anchor: at.and_then(|(y, h)| crate::wiki::place_at(&w, y, h)),
                slug: if w.is_empty() { "index".into() } else { w },
                selection: s("selection").filter(|x| !x.trim().is_empty()),
            });
            if full && here.get("list").and_then(Value::as_str) == Some("tree") {
                out.visible = crate::wiki::tree_titles();
            }
        }
        "trend" => {
            out.trend = Some(TrendAt {
                tab: s("tab").unwrap_or_else(|| "hot".into()),
                report: s("report"),
            });
            // 影片開著：播到哪、那一段字幕（整理重點時是整份）由 Rust 補
            let on = |k: &str| here.get(k).and_then(Value::as_bool).unwrap_or(false);
            if let Some((m, about)) = crate::trend::video_at(on("notes")).filter(|_| on("video")) {
                out.media = Some(m);
                out.visible = about;
            }
        }
        // 晶片頁開著哪個範例的哪個檔、內容、波形游標由 Rust 照開著的檔補；Kotlin 只給原始碼看得到哪幾行、選了哪些字
        "chip" => {
            let n = |k: &str| here.get(k).and_then(Value::as_u64).map(|n| n as usize);
            let lines = n("from").zip(n("to")).map(|(a, b)| a..b);
            out.chip = if full {
                crate::chip::seen(lines, n("pick_from").zip(n("pick_to")).map(|(a, b)| a..b))
            } else {
                crate::chip::place().map(|(design, file)| natasha::ChipAt {
                    design,
                    file,
                    ..Default::default()
                })
            };
            if full && out.chip.is_some() {
                out.visible = crate::chip::doing().map(|d| d.1).unwrap_or_default();
            }
            // 沒開檔、開著十二站（#1148）：那一串和看得到的都是旅程的
            if out.chip.is_none() {
                if let Some((at, say)) = crate::journey::seen(nook_core::journey::EXAMPLE) {
                    out.chip = Some(at);
                    out.visible = if full { say } else { vec![] };
                }
            }
            // 課的實驗桌：算那一課的（我的晶片蓋在上面時不算）
            if out.chip.is_none() && crate::mychip::seen().is_none() {
                if let Some(at) = crate::lab::at() {
                    out.chip = Some(at);
                    if full {
                        out.visible = crate::lab::seen().unwrap_or_default();
                    }
                }
            }
            if out.chip.is_none() {
                out.screen = "natasha";
                // 開著我的晶片（只說跑到哪，不帶他寫的字）、實驗桌是那一頁的，不然是晶片全圖（同電腦版）；
                // 還沒有這張就照下面送畫面上的字
                if full {
                    out.visible = (crate::mychip::seen().or_else(crate::lab::seen))
                        .unwrap_or_else(crate::chip_map::seen);
                }
            }
        }
        "classroom" => {
            out.lesson = crate::lesson::seen();
            if out.lesson.is_none() {
                out.screen = "natasha";
            }
        }
        // LLM 頁：後端的 screen 沒有這一頁，照一般聊天，設計用文字帶。
        // 開著 LLM 學習路的一站：算晶片頁那條的 llm-from-scratch，後端照它帶題目和進度（#1195，同電腦版）
        _ if here.get("screen").and_then(Value::as_str) == Some("llm") => {
            // 開著程式練習的一題、全圖、全圖開著一課：也算那條（同電腦版 map_seen）
            // 從全圖切到設計台那頁（畫面帶 desk）：看的是設計台，全圖不算
            let desk = here.get("desk") == Some(&Value::Bool(true));
            let code = crate::llm_code::seen(full);
            let station = crate::journey::seen(nook_core::journey::LLM).filter(|_| code.is_none());
            let on_desk =
                station.is_some() || (code.is_none() && (desk || crate::llm_map::on_desk()));
            let seen = (code.or(station)).or_else(|| crate::llm_map::seen().filter(|_| !desk));
            if let Some((at, say)) = seen {
                out.screen = "chip";
                out.chip = Some(at);
                if full {
                    out.visible = say;
                }
            }
            // 畫面上沒有設計台（全圖、寫程式）：那一大串數字不帶（同電腦版）
            if full && on_desk {
                out.visible.extend(crate::llm::seen());
            }
        }
        _ => {}
    }
    if let Some(v) = here.get("visible").and_then(Value::as_array) {
        out.visible = v
            .iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect();
    }
    // 上面都沒說到的頁（我的劃線、測驗、熱門清單、教室首頁、範例清單…）：畫面上的字。
    // 開著書、影片、範例、課、報告、Wiki 頁的，後端照編號自己讀，不用
    let known = out.book.is_some()
        || out.media.is_some()
        || out.chip.is_some()
        || out.lesson.is_some()
        || out.trend.as_ref().is_some_and(|t| t.report.is_some())
        || out.wiki.as_ref().is_some_and(|w| w.anchor.is_some());
    if full && out.visible.is_empty() && !known {
        out.visible = (here
            .get("seen")
            .and_then(Value::as_array)
            .into_iter()
            .flatten())
        .filter_map(|x| x.as_str().map(str::to_owned))
        .collect();
    }
    out
}

/// 這一頁歸哪一串（不連網）：`{"topic":鍵|null,"label":"在聊：…" 的那個名字,"hint":問她時會不會帶上他正在寫的程式|null}`
pub fn topic(here: &str) -> Value {
    let here: Value = serde_json::from_str(here).unwrap_or(Value::Null);
    let t = seeing_of(&here, false).fit().topic();
    let hint = match here.get("screen").and_then(Value::as_str) {
        Some("chip") => crate::chip::hint(),
        Some("llm") => crate::llm_code::hint(),
        _ => None,
    };
    json!({ "label": label(t.as_deref()), "topic": t, "hint": hint })
}

fn label(t: Option<&str>) -> String {
    natasha::topic_label(t, |kind, key| match kind {
        "chip" => crate::chip::title_of(key).or_else(|| {
            use nook_core::journey::{name, EXAMPLE, LLM};
            use nook_core::llm::map::CHIP;
            [EXAMPLE, LLM, CHIP]
                .contains(&key)
                .then(|| name(key).into())
        }),
        "wiki" => crate::wiki::title_of(key),
        "book" => crate::book_title_of(key),
        "media" => crate::media::title_of(key).or_else(|| crate::trend::title_of(key)),
        "class" => crate::lesson::title_of(key),
        _ => None,
    })
}

/// 打開、換頁時：`topic` 那一串（#870，空的是一般）`{"lines":[{"mine","body","fig":有圖,"key","what","link","paint"}],"job":還在寫的那輪|null}`
pub fn chat(topic: &str) -> Value {
    let turn = card(topic, |c| c.turn());
    let t = Some(topic).filter(|t| !t.is_empty());
    match api().and_then(|a| Ok((a.chat(t)?, a))) {
        Ok((c, a)) => {
            card(topic, |k| k.take(c.draft, turn));
            json!({
                "lines": shown(&a, &c.chat),
                "job": c.live.and_then(|l| l.job),
            })
        }
        Err(e) => api_err(e),
    }
}

/// 字幕框要找的那則不在拿回來的對話裡（#1211）：`topic`（空的是一般那串）那一串 `id` 前後那段，
/// 舊的在前：`{"lines"}`；那則不在這一串 lines 是空的。Kotlin 照 id 排進對話（已經有的不再放）
pub fn around(topic: &str, id: i64) -> Value {
    let topic = Some(topic).filter(|t| !t.is_empty());
    match api().and_then(|a| Ok((a.chat_around(topic, id)?, a))) {
        Ok((rows, a)) => json!({ "lines": shown(&a, &rows) }),
        Err(e) => api_err(e),
    }
}

/// 這句怎麼接上一輪（#1474）：`{"merge":她還沒開口的那句一起回,"cut":{"job":被打斷的那輪,"text":他在聽的那份字,"end":聽到第幾個 byte}}`；
/// 收起來的那輪沒有 text（一個字都還沒聽到）
fn follow_of(v: &Value) -> Follow {
    let c = &v["cut"];
    Follow {
        merge: v["merge"] == true,
        cut: c["job"].as_i64().map(|job| {
            let end = c["end"].as_u64().unwrap_or(0) as usize;
            Cut::at(job, c["text"].as_str().unwrap_or(""), end)
        }),
    }
}

/// 說一句：`{"job":…|null}`（null：她現在排不進去，下次醒來才回）。pictures 是 [`send_picture`] 拿到的 id；
/// spoken：用講的、等著聽，她先回一句短的。ink 是待送的手寫板編號，沒帶是 0。follow 見 [`follow_of`]。
pub fn say(
    text: &str,
    here: &str,
    pictures: &[i64],
    spoken: bool,
    ink: i64,
    follow: &str,
) -> Value {
    let text = text.trim();
    if text.is_empty() {
        return fail("沒有字");
    }
    let here: Value = serde_json::from_str(here).unwrap_or(Value::Null);
    drop(next_round());
    let follow = follow_of(&serde_json::from_str(follow).unwrap_or(Value::Null));
    let seen = seeing(&here);
    // 選的字只跟著下一句送一次（審查 1d2dd8c）
    if let Some(b) = open().as_mut() {
        b.selection = None;
    }
    let sent = api().and_then(|a| {
        let current = upload_ink(&a, ink)?;
        let said = a.say(text, seen, pictures, How { spoken, follow }, &current)?;
        Ok(json!({"job":said.job, "inkId":current().map(|(id,_)| id)}))
    });
    common_pad_jni::told(ink, sent.is_ok());
    match sent {
        Ok(reply) => reply,
        Err(e) => {
            if nook_core::picture::board_lost(&e) {
                common_pad_jni::lost(ink);
            }
            api_err(e)
        }
    }
}

/// 上傳要附的一張（畫面已經縮小、重新編過）：`{"id"}` 或 `{"error"}`
pub fn send_picture(bytes: &[u8]) -> Value {
    match api().and_then(|a| a.send_picture(bytes)) {
        Ok(id) => json!({ "id": id }),
        Err(e) => api_err(e),
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static BEFORE_INK_UPLOAD: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) };
}

/// Natasha 和老師共用。出圖後和上傳後都只認原編號，清板後即使同名重開也不沿用舊圖號。
pub(crate) fn upload_ink(
    a: &Client,
    no: i64,
) -> nook_core::api::Result<impl Fn() -> Option<(i64, Value)>> {
    let p = (no > 0).then(|| common_pad_jni::pack(no)).flatten();
    #[cfg(test)]
    if let Some(f) = BEFORE_INK_UPLOAD.take() {
        f();
    }
    let id = if let Some(p) = p.filter(|_| common_pad_jni::board(no).is_some()) {
        let id = a.send_board(&p)?;
        common_pad_jni::went(no, p.revision, id);
        Some(id)
    } else {
        None
    };
    if !api().is_ok_and(|current| current.same_login(a)) {
        return Err(ApiError::Unauthorized);
    }
    Ok(move || Some((id?, common_pad_jni::board(no)?)))
}

fn live_view(l: &Live, say: Value) -> Value {
    let (doing, held) = l.busy();
    json!({
        "rev": l.rev,
        "doing": doing,
        "held": held,
        "writing": l.writing(),
        "merged": l.merged(),
        "partial": l.partial,
        "mood": l.moods.last().and_then(|m| m.mood.as_deref()),
        "looking": l.looking(),
        "say": say,
        "figure": l.figure.as_ref().filter(|f| f.shown()).map(|f| with_fig(json!({}), Some(f))),
    })
}

/// merged：這輪被收起來，跟他後面那句一起回了，改跟對話串裡那一輪。
/// 寫到哪：`{"writing","partial","mood","looking","doing","held","rev","next","figure":先交的圖（欄位同對話串那則）|null,"say":[新寫完、可以念的句子（[`say_in`]）]}`；
/// 帶上次的 rev 問，後端等到有新的才回，next 毫秒後再問；writing 是 false 就叫 finish 收尾（最後幾個字等 finish 拿存好的那則再念）
pub fn live(job: i64, rev: Option<&str>) -> Value {
    let round = TTS_ROUND.load(Ordering::SeqCst);
    let asked = Instant::now();
    match api().and_then(|a| Ok((a.live(job, rev)?, a))) {
        Ok((l, a)) => {
            let say = say_in(round, &l.partial, &l.moods, false);
            let mut v = live_view(&l, say);
            v["ink"] = json!(l.board.as_ref().is_some_and(common_pad_jni::wrote));
            keep(&a, l.figure.iter());
            let took = asked.elapsed().as_millis() as u64;
            v["next"] = json!(typing::ask_again(rev, l.rev.as_deref(), took));
            v
        }
        Err(e) => api_err(e),
    }
}

/// 收尾：拿問的那一串（`topic`，換了頁也是它）存好的對話，她最後那則沒念完的也交出來：`{"lines","say","reply","note"?}`；reply：這輪回的那段（字接著長要用）；note：她這輪沒寫出字
pub fn finish(job: i64, topic: &str) -> Value {
    let round = TTS_ROUND.load(Ordering::SeqCst);
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let tail = match api.finish(job) {
        Ok(l) => l.partial,
        Err(e) => return api_err(e),
    };
    let turn = card(topic, |c| c.turn());
    match api.chat(Some(topic).filter(|t| !t.is_empty())) {
        Ok(c) => {
            card(topic, |k| k.take(c.draft, turn));
            let last = natasha::last_said(&c.chat).filter(|l| l.hers());
            let (text, moods) = last.map_or((tail.as_str(), &[][..]), |l| (&l.body, &l.moods));
            let say = say_in(round, text, moods, true);
            let note = natasha::no_reply(&c.chat, &tail).then_some(natasha::NO_REPLY);
            let reply = last.map_or("", |l| l.body.as_str());
            let ink = (last.and_then(|l| l.board.as_ref())).is_some_and(common_pad_jni::wrote);
            json!({ "lines": shown(&api, &c.chat), "say": say, "note": note, "reply": reply, "ink": ink })
        }
        Err(e) => api_err(e),
    }
}

/// 插話：停念稿、叫後端停那一輪（打兩次沒關係）；錯誤或 null。一直聊的時候每問一句都會叫，聊天不能跟著結束
pub fn interrupt(job: Option<i64>) -> Option<Value> {
    hush();
    let job = job?;
    api().and_then(|a| a.interrupt(job)).err().map(api_err)
}

/// 按一下說話的那一句：聽到哪了
static EAR: Mutex<Option<Ear>> = Mutex::new(None);

pub(crate) fn samples(pcm: &[u8]) -> Vec<i16> {
    let b = pcm.as_chunks::<2>().0.iter();
    b.map(|b| i16::from_le_bytes(*b)).collect()
}

/// 錄音中，一段一段給（start：新的一句）：0 還沒開口、1 在講、2 講完了、3 一直沒人講話
pub fn hear(pcm: &[u8], start: bool) -> i32 {
    let mut ear = EAR.lock().unwrap_or_else(|e| e.into_inner());
    if start {
        *ear = None;
    }
    ear.get_or_insert_with(Ear::default).hear(&samples(pcm)) as i32
}

/// 整段錄音裡有人講話的那一段是第幾到第幾個 byte；沒人講話兩個一樣
pub fn heard(pcm: &[u8]) -> (usize, usize) {
    let ear = EAR.lock().unwrap_or_else(|e| e.into_inner()).take();
    let r = ear.map_or(0..0, |e| e.span(pcm.len() / 2));
    (r.start * 2, r.end * 2)
}

/// 聽寫時帶他在看哪一頁：`here` 同 [`seeing`]，沒給是問老師（哪一張照開著的課）
pub(crate) fn hear_at(here: Option<&str>) -> HearAt {
    let Some(here) = here else {
        return HearAt::teacher(crate::lesson::seen());
    };
    HearAt::natasha(seeing_of(
        &serde_json::from_str(here).unwrap_or(Value::Null),
        false,
    ))
}

/// 聽寫：16kHz 單聲道 s16le → `{"text"}`；`here` 見 [`hear_at`]
pub fn listen(pcm: &[u8], here: Option<&str>) -> Value {
    let samples = samples(pcm);
    if samples.len() < natasha::LISTEN_RATE as usize * 3 / 10 {
        return fail("沒聽到聲音，再說一次");
    }
    match api().and_then(|a| a.listen(&natasha::wav(&samples), &hear_at(here))) {
        Ok(t) if t.trim().is_empty() => fail("沒聽到字，再說一次"),
        Ok(t) => json!({ "text": t }),
        Err(ApiError::Refused(503, why)) => fail(&why),
        Err(ApiError::Http(503)) => fail("現在聽不到，用打字"),
        Err(ApiError::Network(_)) => fail(natasha::LISTEN_LOST),
        Err(ApiError::Http(413) | ApiError::TooLarge(_)) => fail("太長了，一次說一句"),
        Err(ApiError::Http(429)) => fail("這一分鐘說太多句了，等一下再說"),
        Err(e) => api_err(e),
    }
}

/// 念一句：`{"rate"}`，接著 ttsRead 一路讀 s16le 單聲道；錯誤 `{"error","busy"}`（busy：念稿沒空，後面的也別念）。
/// `tutor` 有給用那位老師的聲音（#603）
pub fn tts(tutor: Option<&str>, text: &str) -> Value {
    let (tutor, text) = (tutor.map(str::to_owned), text.to_owned());
    tts_open(move || api().and_then(|a| a.tts_as(tutor.as_deref(), &text)))
}

fn tts_open(open: impl FnOnce() -> Result<(u32, slot::Sound), ApiError> + Send + 'static) -> Value {
    match TTS.open(open) {
        Ok(Some(rate)) => json!({ "rate": rate }),
        Ok(None) => json!({ "error": "停了", "cut": true }),
        Err(ApiError::Http(503)) => json!({ "error": "現在念不出來，看字就好", "busy": true }),
        Err(ApiError::Refused(503, _)) => {
            json!({ "error": "這個聲音現在念不出來，看字就好", "busy": true })
        }
        Err(ApiError::Http(404 | 422)) => {
            json!({ "error": "這個聲音現在念不出來，看字就好", "busy": true })
        }
        Err(ApiError::Http(429)) => json!({ "error": "念太多句了，等一分鐘", "busy": true }),
        Err(e) => api_err(e),
    }
}

/// 登入的人在用的模型下載；登出就停、換一個新的
static MODELS: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

/// 人物模型（tutor 給老師 id，None＝Natasha）放在 `dir`（App 的 noBackupFilesDir，授權不可再散佈）：
/// 已經有就不等網路，外型換過在背景抓、下次開是新的。`{"path"}` 或錯誤。登出叫 [`forget_models`]
pub fn model(dir: &str, tutor: Option<&str>) -> Value {
    let dir = std::path::Path::new(dir);
    let path = dir.join(avatar_file::file_name(tutor));
    let ok = json!({ "path": path });
    // 先拿 stop 再拿 API：登出是先收 API 再停，怎麼交錯都不會在刪檔之後又寫回來
    let stop = (MODELS.lock().unwrap_or_else(|e| e.into_inner()))
        .get_or_insert_with(Arc::default)
        .clone();
    let api = match api() {
        Ok(a) => a,
        Err(_) if path.is_file() => return ok,
        Err(e) => return api_err(e),
    };
    let who = tutor.map(str::to_owned);
    let fetch: Fetch = Arc::new(move |have| {
        avatar_file::fetch(&api, who.as_deref(), have).map_err(|e| e.map_or(No::Refused, No::Lost))
    });
    match model_file::load(&fetch, dir, &avatar_file::file_name(tutor), &stop) {
        Ok(_) => ok,
        Err(No::Refused) => fail(avatar_file::REFUSED),
        Err(No::Lost(e)) => fail(e),
    }
}

/// 登出、換金鑰：還在下載的不留檔
pub fn stop_models() {
    let old = MODELS.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(stop) = old {
        model_file::halt(&stop);
    }
}

/// 登出、沒登入：先停掉下載再刪檔，一起做；分開叫的話，背景抓新外型的會在刪完之後又寫回來（審查 2b0bef8）
pub fn forget_models(dir: &str) {
    stop_models();
    model_file::forget(std::path::Path::new(dir));
}

// ---- JNI ----

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaChat<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    topic: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(chat(&string(env, &topic)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaAround<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    topic: JString<'l>,
    id: jlong,
) -> jstring {
    call(env, |env| Ok(text(around(&string(env, &topic)?, id))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaTopic<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    here: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(topic(&string(env, &here)?))))
}

/// 談好的草稿那張卡，見 [`card_do`]
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaCard<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    topic: JString<'l>,
    op: JString<'l>,
    id: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (t, op) = (string(env, &topic)?, string(env, &op)?);
        Ok(text(card_do(&t, &op, &string(env, &id)?)))
    })
}

/// 送他剛按的那一下（會連線）
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaCardSend<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(card_send())))
}

/// 再問一次做到哪了（會連線）
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaCardPoll<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    topic: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(card_poll(&string(env, &topic)?))))
}

/// 這一串還沒說過話時列的幾句；`topic` 空的是一般那串，照 `page`（同 `starters` 的頁名）給
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaStarters<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    topic: JString<'l>,
    page: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (t, page) = (string(env, &topic)?, string(env, &page)?);
        let doing = match crate::chip::doing() {
            Some(d) => d.0,
            None if crate::journey::seen(nook_core::journey::EXAMPLE).is_some() => {
                natasha::Doing::Station
            }
            None => natasha::Doing::Look,
        };
        let l = natasha::starters((!t.is_empty()).then_some(t.as_str()), &page, doing);
        Ok(text(json!(l)))
    })
}

/// 口音、語調、快慢的選單（#1259、#1294）；`pick` 是「口音/語調/快慢」就先換，「keep」是不出聲、先記到帳號（會連線，不能在主執行緒叫），`new` 是真的換了。沒得選（後端沒給清單）是 {}
fn voice(pick: &str) -> Value {
    let Ok(a) = api() else { return json!({}) };
    if pick == "keep" {
        a.keep_voice();
    }
    let new = match pick.split('/').collect::<Vec<_>>()[..] {
        [accent, tone, speed] => a.pick_voice(Pick {
            accent: accent.into(),
            tone: tone.into(),
            speed: speed.into(),
        }),
        _ => false,
    };
    let Some(v) = a.voices() else {
        return json!({});
    };
    json!({
        "label": v.label(), "accents": v.accents, "tones": v.tones,
        "accent": v.picked.accent, "tone": v.picked.tone,
        "speeds": v.speeds, "speed": v.picked.speed, "pace": v.pace(),
        "new": new, "fell": a.voice_fell(), "sample": nook_core::voices::SAMPLE,
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaVoice<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    pick: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(voice(&string(env, &pick)?))))
}

/// 以前的一則重念：自己切一份，不動正在跟的那輪（`SPEECH`）；`moods` 是 [`lines`] 給的那則的原樣 JSON
fn sentences(body: &str, moods: &str) -> Value {
    let moods: Vec<MoodAt> = serde_json::from_str(moods).unwrap_or_default();
    said_json(&mut Speech::default(), body, &moods, true)
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaSentences<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    b: JString<'l>,
    moods: JString<'l>,
) -> jstring {
    call(env, |env| {
        Ok(text(sentences(&string(env, &b)?, &string(env, &moods)?)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaSay<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    t: JString<'l>,
    here: JString<'l>,
    pictures: JLongArray<'l>,
    spoken: jboolean,
    ink: jlong,
    follow: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (t, here) = (string(env, &t)?, string(env, &here)?);
        let follow = string(env, &follow)?;
        let mut ids = vec![0; env.get_array_length(&pictures)? as usize];
        env.get_long_array_region(&pictures, 0, &mut ids)?;
        Ok(text(say(&t, &here, &ids, spoken != 0, ink, &follow)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaSendPicture<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    b: JByteArray<'l>,
) -> jstring {
    call(env, |env| {
        Ok(text(send_picture(&env.convert_byte_array(&b)?)))
    })
}

/// 附過的圖：過期清掉的回空的陣列，這次拿不到回 null（下次再拿）
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaPicture<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        match api().and_then(|a| a.picture(id)) {
            Ok(b) => Ok(env
                .byte_array_from_slice(&b.unwrap_or_default())?
                .into_raw()),
            Err(_) => Ok(std::ptr::null_mut()),
        }
    })
}

/// 她回答裡的圖：沒有這張、畫不出來回空的陣列，這次拿不到回 null（下次再拿）
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaFigure<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    key: jlong,
    w: jint,
    h: jint,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let u = |x: jint| u32::try_from(x).unwrap_or(0);
        Ok(match figure(key, u(w), u(h)) {
            Some(b) => env.byte_array_from_slice(&b)?.into_raw(),
            None => std::ptr::null_mut(),
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaLive<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    job: jlong,
    rev: JString<'l>,
) -> jstring {
    call(env, |env| {
        let rev = opt_string(env, &rev)?;
        Ok(text(live(job, rev.as_deref())))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_typingWait<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    doing: JString<'l>,
    secs: jlong,
) -> jstring {
    call(env, |env| {
        let doing = opt_string(env, &doing)?;
        let secs = u64::try_from(secs).unwrap_or(0);
        Ok(Some(match doing {
            Some(d) => typing::waited(&d, secs),
            None => Live::waiting(None, secs),
        }))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_typingStep<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    partial: JString<'l>,
    shown: jint,
    ms: jlong,
) -> jstring {
    call(env, |env| {
        let partial = string(env, &partial)?;
        let n = |x: i64| u64::try_from(x).unwrap_or(0);
        let to = typing::step(&partial, n(shown.into()) as usize, n(ms));
        Ok(text(json!({
            "shown": to, "text": typing::tidy(&partial, to), "end": to == partial.len(),
        })))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaFinish<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    job: jlong,
    topic: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(finish(job, &string(env, &topic)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaInterrupt<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    job: jlong,
) -> jstring {
    call(env, |_| {
        Ok(interrupt((job >= 0).then_some(job)).and_then(text))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_voiceHear<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    pcm: JByteArray<'l>,
    len: jint,
    start: jboolean,
) -> jint {
    guard(&mut env, 0, |env| {
        let b = env.convert_byte_array(&pcm)?;
        Ok(hear(&b[..b.len().min(len.max(0) as usize)], start != 0))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_voiceCut<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    pcm: JByteArray<'l>,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let b = env.convert_byte_array(&pcm)?;
        let (a, z) = heard(&b);
        Ok(env.byte_array_from_slice(&b[a..z])?.into_raw())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaListen<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    pcm: JByteArray<'l>,
    here: JString<'l>,
) -> jstring {
    call(env, |env| {
        let pcm = env.convert_byte_array(&pcm)?;
        let here = opt_string(env, &here)?;
        Ok(text(listen(&pcm, here.as_deref())))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaTts<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    t: JString<'l>,
) -> jstring {
    call(env, |env| {
        let t = string(env, &t)?;
        Ok(text(tts(None, &t)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_tutorTts<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    tutor: JString<'l>,
    t: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (tutor, t) = (string(env, &tutor)?, string(env, &t)?);
        Ok(text(tts(Some(&tutor), &t)))
    })
}

/// 停念稿：畫面執行緒叫，不等網路
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaTtsStop<'l>(
    _: JNIEnv<'l>,
    _: JClass<'l>,
) {
    tts_stop();
}

/// 先叫醒她：打開她、要說話、開始打字時叫，不等結果
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaWake<'l>(
    _: JNIEnv<'l>,
    _: JClass<'l>,
) {
    if let Ok(a) = api() {
        std::thread::spawn(move || a.wake());
    }
}

/// 寫完換成存好的那則，從第幾個 byte 接著長（[`typing::resume`]）
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_typingResume<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    body: JString<'l>,
    reply: JString<'l>,
    partial: JString<'l>,
    shown: jint,
) -> jint {
    guard(&mut env, 0, |env| {
        let (body, reply) = (string(env, &body)?, string(env, &reply)?);
        let partial = string(env, &partial)?;
        let at = typing::resume(&body, &reply, &partial, shown.max(0) as usize);
        Ok(at as jint)
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_natashaTtsRead<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    buf: JByteArray<'l>,
) -> jint {
    guard(&mut env, 0, |env| {
        let len = env.get_array_length(&buf)? as usize;
        let mut b = vec![0u8; len];
        let n = TTS.read(&mut b);
        // jbyte 是 i8
        let s: Vec<i8> = b[..n].iter().map(|&x| x as i8).collect();
        env.set_byte_array_region(&buf, 0, &s)?;
        Ok(n as jint)
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_avatarModel<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    dir: JString<'l>,
    tutor: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (dir, tutor) = (string(env, &dir)?, opt_string(env, &tutor)?);
        Ok(text(model(&dir, tutor.as_deref())))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_avatarForget<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    dir: JString<'l>,
) {
    guard(&mut env, (), |env| {
        forget_models(&string(env, &dir)?);
        Ok(())
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn board_sync_stop_before_tick() {
        let _g = crate::test_global();
        for code in [4401, 4410, 1012] {
            let (site, server) = nook_core::ink_sync::closing_board(code, false);
            crate::set_token(&site, Some("fixture".into())).unwrap();
            let frozen = ["", "tutor:math"].map(|key| {
                common_pad_jni::open(key, "aaaa-0000");
                common_pad_jni::pad(key, |p| {
                    p.down(10., 10., 0, 400., common_pad::Tool::Pen);
                    p.up();
                })
                .unwrap();
                common_pad_jni::freeze(key)
            });
            board_sync(Some("".into()), true).unwrap();
            server.join().unwrap();
            lock(&BOARD_SYNC).as_ref().unwrap().1.wait_for_board_close();
            let reply = board_sync(None, false);
            for ((key, keep), id) in [("", code == 1012), ("tutor:math", code != 4401)]
                .into_iter()
                .zip(frozen)
            {
                assert_eq!(
                    common_pad_jni::pad(key, |p| !p.is_empty()),
                    keep.then_some(true)
                );
                assert_eq!(common_pad_jni::frozen(id).is_some(), keep);
            }
            assert_eq!(reply.is_some(), code != 1012);
            common_pad_jni::open("", "aaaa-0000");
            assert!(board_sync(None, false).is_none());
            assert!(common_pad_jni::pad("", |_| ()).is_some());
            crate::set_token(&site, None).unwrap();
        }
    }

    #[test]
    fn board_sync_disconnect_and_revocation_scope() {
        let _g = crate::test_global();
        for code in [1012, 4410, 4401] {
            let (site, server) = nook_core::ink_sync::closing_board(code, false);
            crate::set_token(&site, Some("fixture".into())).unwrap();
            for key in ["", "tutor:math"] {
                common_pad_jni::open(key, "aaaa-0000");
                common_pad_jni::pad(key, |p| {
                    p.down(10., 10., 0, 400., common_pad::Tool::Pen);
                    p.up();
                })
                .unwrap();
            }
            let start = std::time::Instant::now();
            let mut first = true;
            let reply = loop {
                let reply = board_sync(Some("".into()), first).unwrap();
                first = false;
                if reply.contains("重連") || lock(&BOARD_SYNC).is_none() {
                    break reply;
                }
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            };
            server.join().unwrap();
            let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(v["peerRevoked"] == true, code == 4410);
            assert_eq!(v["revoked"] == true, code == 4401);
            assert_eq!(lock(&BOARD_SYNC).is_some(), code == 1012);
            for (key, kept) in [("", code == 1012), ("tutor:math", code != 4401)] {
                assert_eq!(
                    common_pad_jni::pad(key, |p| !p.is_empty()),
                    kept.then_some(true)
                );
            }
            crate::set_token(&site, None).unwrap();
            assert!(common_pad_jni::pad("tutor:math", |_| ()).is_none());
            assert!(lock(&BOARD_SYNC).is_none());
        }
    }

    #[test]
    fn board_sync_stops_on_account_change_and_late_ticks_cannot_restart() {
        let _g = crate::test_global();
        let site = "http://127.0.0.1:1";
        crate::set_token(site, Some("fixture-a".into())).unwrap();
        common_pad_jni::open("", "aaaa-0000");
        assert!(board_sync(Some("".into()), false).is_none());
        assert!(board_sync(Some("".into()), true).is_some());
        assert!(board_sync(Some("tutor:math".into()), false).is_none());
        crate::set_token(site, Some("fixture-b".into())).unwrap();
        assert!(lock(&BOARD_SYNC).is_none());
        assert!(common_pad_jni::pad("", |_| ()).is_none());
        common_pad_jni::open("", "bbbb-0000");
        assert!(board_sync(Some("".into()), false).is_none());
        assert!(board_sync(Some("".into()), true).is_some());
        forget();
        assert!(lock(&BOARD_SYNC).is_none());
        assert!(common_pad_jni::pad("", |_| ()).is_none());
        crate::set_token(site, None).unwrap();
    }

    #[test]
    fn 以前的回答重念_切成句子_沒句號的最後一段也念() {
        let v = sentences(
            "第一句。第二句？最後沒句號",
            r#"[{"at":4,"mood":"curious"},{"at":8,"mood":null}]"#,
        );
        assert_eq!(
            v,
            json!([
                ["第一句。", 0, 12, null],
                ["第二句？", 12, 24, "curious"],
                ["最後沒句號", 24, 39, null]
            ])
        );
    }

    use super::*;
    use std::io::Read;
    use std::time::Duration;

    /// 登出：草稿卡、按了還沒送出去的那一下都清掉，下一個人看不到也送不出去
    #[test]
    fn 登出時草稿卡清掉() {
        let _g = crate::test_global();
        let d = json!({"id": "d7", "rev": 2, "title": "一件事", "state": "open", "can_press": true, "attach": []});
        card("", |c| c.take(serde_json::from_value(d).unwrap(), 0));
        let v = card_do("", "", "");
        assert_eq!(v["view"]["title"], "一件事");
        let seen = v["view"]["seen"].as_str().unwrap();
        assert_eq!(card_do("", "make", seen)["go"], true);
        assert_eq!(card_do("", "make", seen)["go"], false, "連按兩次只送一次");
        forget();
        assert_eq!(card_do("", "", "")["view"], Value::Null);
        assert_eq!(card_send(), json!({}));
        assert!(PRESSED.lock().unwrap().is_empty());
        forget();
    }

    fn put_card(topic: &str, title: &str) -> String {
        let d = json!({"id": "d7", "rev": 2, "title": title, "state": "open", "can_press": true, "attach": []});
        card(topic, |c| c.take(serde_json::from_value(d).unwrap(), 0));
        let v = card_do(topic, "", "");
        v["view"]["seen"].as_str().unwrap().to_owned()
    }

    /// 按完馬上換到別串再按：兩下都送，不會有一張停在「送出中」
    #[test]
    fn 兩串各按一下都送得出去() {
        let _g = crate::test_global();
        forget();
        for t in ["", "wiki:a"] {
            let seen = put_card(t, "一件事");
            assert_eq!(card_do(t, "make", &seen)["go"], true);
        }
        let sent = PRESSED.lock().unwrap().clone();
        assert_eq!(
            sent.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
            ["", "wiki:a"]
        );
        forget();
    }

    /// 定時重問做到哪：不能帶 live（後端會當成他剛打開對話，叫醒她）
    // mutation：card_poll 改叫 chat() → 紅
    #[test]
    fn 定時重問的那次不帶_live() {
        let _g = crate::test_global();
        forget();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            use std::io::Write;
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0; 8192];
            let n = s.read(&mut buf).unwrap();
            let body = r#"{"chat":[],"draft":null}"#;
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let head = String::from_utf8_lossy(&buf[..n]).into_owned();
            head.lines().next().unwrap_or_default().to_owned()
        });
        crate::set_token(&site, Some("a".into())).unwrap();
        card_poll("");
        let asked = h.join().unwrap();
        assert!(
            asked.contains("draft") && !asked.contains("live"),
            "{asked}"
        );
        crate::set_token("", None).unwrap();
        forget();
    }

    /// 按了還沒回就換帳號：上一個人的草稿、晚回來的結果都不出現在新的人那邊
    #[test]
    fn 按了還沒回就換人_不放回來() {
        let _g = crate::test_global();
        forget();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        let (at, body) = (
            site.clone(),
            json!({"draft": {"id": "d7", "rev": 2, "title": "上一個人的", "state": "pressed", "attach": []}})
                .to_string(),
        );
        let h = std::thread::spawn(move || {
            use std::io::Write;
            let (mut s, _) = l.accept().unwrap();
            let (mut req, mut buf) = (Vec::new(), [0; 8192]);
            while !req.ends_with(b"}") && !req.ends_with(b"}\r\n0\r\n\r\n") {
                let n = s.read(&mut buf).unwrap();
                assert!(n > 0, "{}", String::from_utf8_lossy(&req));
                req.extend_from_slice(&buf[..n]);
            }
            crate::set_token(&at, Some("b".into())).unwrap();
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        });
        crate::set_token(&site, Some("a".into())).unwrap();
        let seen = put_card("", "上一個人的");
        assert_eq!(card_do("", "make", &seen)["go"], true);
        assert_eq!(card_send(), json!({}));
        h.join().unwrap();
        assert_eq!(card_do("", "", "")["view"], Value::Null);
        crate::set_token(&site, None).unwrap();
    }

    /// 給幾段聲音，之後就卡住不動（後端卡住、網路斷在半路）
    struct Stuck(Vec<Vec<u8>>);
    impl Read for Stuck {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some(b) = self.0.pop() else {
                std::thread::sleep(Duration::from_secs(30));
                return Ok(0);
            };
            buf[..b.len()].copy_from_slice(&b);
            Ok(b.len())
        }
    }

    /// #1253：停掉的那句卡在後端，下一句照念，不用等它
    #[test]
    fn 停掉的那句卡住_不擋下一句() {
        let _g = crate::test_global();
        let quick = |t: Instant| assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        let halt = || {
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                tts_stop();
            })
        };
        // 卡在還沒回
        let (t, h) = (Instant::now(), halt());
        let v = tts_open(|| {
            std::thread::sleep(Duration::from_secs(30));
            Err(ApiError::Http(500))
        });
        assert_eq!(v["cut"], true);
        quick(t);
        h.join().unwrap();
        // 卡在聲音到一半
        let mut b = [0; 8];
        assert_eq!(
            tts_open(|| Ok((24000, Box::new(Stuck(vec![vec![1; 4]])))))["rate"],
            24000
        );
        assert_eq!(TTS.read(&mut b), 4);
        let (t, h) = (Instant::now(), halt());
        assert_eq!(TTS.read(&mut b), 0);
        quick(t);
        h.join().unwrap();
        // 下一句照念到完，一段比 buf 長的分幾次給
        let v = tts_open(|| Ok((24000, Box::new(std::io::Cursor::new(vec![7; 11])))));
        assert_eq!(v["rate"], 24000);
        let got: Vec<_> =
            std::iter::from_fn(|| Some(TTS.read(&mut b)).filter(|n| *n > 0)).collect();
        assert_eq!(got, [8, 3]);
    }

    /// 他又說了一句：上一輪晚到的進度、收尾都不算念過，新的那則寫一樣的字照樣從頭念（#1474）
    #[test]
    fn 接著說的那句_上一輪晚到的不算念過() {
        let _g = crate::test_global();
        let now = || TTS_ROUND.load(Ordering::SeqCst);
        let n = |v: Value| v.as_array().unwrap().len();
        let text = "大火讓鍋面瞬間很燙。青菜還脆。";
        let old = now();
        say("第二句", "{}", &[], true, 0, r#"{"merge":true}"#); // 沒登入也一樣換一輪
        assert_eq!(n(say_in(old, text, &[], false)), 0);
        let new = now();
        assert_eq!(n(say_in(new, text, &[], false)), 2);
        assert_eq!(n(say_in(old, text, &[], true)), 0, "舊的收尾也不能清掉新的");
        assert_eq!(n(say_in(new, text, &[], true)), 0, "念過的不再念一次");
        forget();
    }

    /// 念到一半登出：手上那句的聲音也丟掉，換人登入不會接著念
    #[test]
    fn 登出_念到一半的不再出聲() {
        let _g = crate::test_global();
        let mut b = [0; 4];
        tts_open(|| Ok((24000, Box::new(std::io::Cursor::new(vec![7; 40])))));
        assert_eq!(TTS.read(&mut b), 4);
        forget();
        assert_eq!(TTS.read(&mut b), 0);
    }

    /// 字幕框那則不在拿回來的對話裡（#1211）：拿前後那段，照 id 排；不在這串是空的；登入過期照說
    #[test]
    fn 拿某一則前後那段() {
        use std::io::{Read, Write};
        let _g = crate::test_global();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        let out: [(u16, &str); 3] = [
            (
                200,
                r#"{"chat":[{"id":3,"from":"jay","body":"問"},{"id":4,"ids":[5],"from":"manager.chief","body":"答"},{"id":20,"from":"jay","body":"新"}]}"#,
            ),
            (200, r#"{"chat":[]}"#),
            (401, "{}"),
        ];
        let got = std::thread::spawn(move || {
            let mut heads = Vec::new();
            // out 放前面：回完三個就停，不再等第四個連線
            for ((code, body), s) in out.into_iter().zip(l.incoming()) {
                let mut s = s.unwrap();
                let (mut req, mut buf) = (Vec::new(), [0; 8192]);
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = s.read(&mut buf).unwrap();
                    req.extend_from_slice(&buf[..n]);
                }
                heads.push(
                    String::from_utf8_lossy(&req)
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_owned(),
                );
                let _ = write!(
                    s,
                    "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
            heads
        });
        crate::set_token(&site, Some("k".into())).unwrap();
        let v = around("media:v1", 5);
        let ids: Vec<_> = (v["lines"].as_array().unwrap().iter())
            .map(|l| l["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, [3, 4, 20]);
        assert_eq!(v["lines"][1]["ids"], json!([5]));
        assert_eq!(around("", 99)["lines"], json!([]));
        assert_eq!(around("media:v1", 5)["login"], json!(true));
        let heads = got.join().unwrap();
        let h = heads[0].replace("%3a", ":").replace("%3A", ":");
        assert!(h.contains("fields=chat&around=5&topic=media:v1 "), "{h}");
        assert!(!heads[1].contains("topic="), "{}", heads[1]);
        crate::set_token(&site, None).unwrap();
    }

    /// 聽寫帶的跟問她那一句同一串；沒開著東西、沒在上課都不帶
    #[test]
    fn 聽寫帶他在看的那一頁() {
        let _g = crate::test_global();
        let here = r#"{"screen":"wiki","wiki":"latch","selection":"閂鎖"}"#;
        let latch = HearAt::natasha(Seeing {
            wiki: Some(WikiAt {
                slug: "latch".into(),
                ..Default::default()
            }),
            ..Default::default()
        });
        assert_eq!(hear_at(Some(here)), latch);
        assert_ne!(latch, HearAt::default());
        for none in [r#"{"screen":"library"}"#, r#"{"screen":"chip"}"#, "壞的"] {
            assert_eq!(hear_at(Some(none)), HearAt::default(), "{none}");
        }
        crate::lesson::forget();
        assert_eq!(hear_at(None), HearAt::default());
    }

    /// 五種：自己畫的、書的（原檔，拿過就不再抓）、書說沒有那張、svg 沒過檢查、沒有圖；換帳號整份丟
    #[test]
    fn 回答裡的圖_有的才給_壞的只留文字_換帳號清掉() {
        use std::io::{Read, Write};
        let _g = crate::test_global();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        let book = |n: i64| format!("/api/knowledge/document/1/figure?n={n}");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 2"><rect width="4" height="2"/></svg>"#;
        let line = |id: i64, f: Value| json!({"id": id, "from": "manager.chief", "body": "答", "figure": f});
        let chat = json!({ "chat": [
            line(1, json!({"tool": "wave", "svg": svg, "what": "波形", "link": "https://x.example/"})),
            line(2, json!({"tool": "book", "url": book(7), "what": "第 5 頁", "link": "book:1#p=5"})),
            line(3, json!({"tool": "book", "url": book(404)})),
            line(4, json!({"tool": "plot", "svg": "<svg onload=\"x\"/>"})),
            line(5, json!({"tool": "book", "url": "https://x.example/a.png"})),
            line(6, Value::Null),
            line(7, json!({"tool": "book", "url": book(500)})),
            {"id": 8, "from": "manager.chief", "body": "沒帶這欄"},
            line(9, json!({"tool": "wiki", "svg": svg, "link": "wiki:index"})),
            line(10, json!({"tool": "diagram", "src": "flowchart LR\n A --> B"})),
        ]})
        .to_string();
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let (mut req, mut buf) = (Vec::new(), [0; 8192]);
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = s.read(&mut buf).unwrap();
                    req.extend_from_slice(&buf[..n]);
                }
                let req = String::from_utf8_lossy(&req);
                let (code, body) = match req.lines().next().unwrap_or("") {
                    r if r.contains("figure?n=7 ") => (200, "GIF89a"),
                    r if r.contains("figure?n=404") => (404, "{}"),
                    r if r.contains("figure?") => (500, "{}"),
                    _ => (200, chat.as_str()),
                };
                if let Some((_, n)) = req.lines().next().unwrap_or("").split_once("figure?n=") {
                    lock(&seen).push(n.split(' ').next().unwrap_or("").to_owned());
                }
                let _ = write!(
                    s,
                    "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        crate::set_token(&site, Some("a".into())).unwrap();
        let v = super::chat("");
        let l = v["lines"].as_array().unwrap();
        let fig: Vec<bool> = l.iter().map(|l| l["fig"].as_bool().unwrap()).collect();
        assert_eq!(
            fig,
            [true, true, true, false, false, false, true, false, true, true]
        );
        assert_eq!(
            (&l[0]["what"], &l[0]["link"], &l[0]["paint"]),
            (&json!("波形"), &Value::Null, &json!(false)),
            "外面的網址不做成連結"
        );
        assert_eq!(
            (&l[1]["what"], &l[1]["link"], &l[1]["paint"]),
            (&json!("第 5 頁"), &json!("book:1#p=5"), &json!(true))
        );
        assert!(l[3].get("what").is_none(), "畫不出來：只留文字");
        assert_eq!(l[8]["paint"], false, "Wiki 的圖是粉筆色，要墊深色底");
        assert_eq!(l[9]["paint"], true, "結構圖自己有底");
        // 畫面照給它的 key 來拿；沒有圖的那則沒有 key
        let key: Vec<i64> = l.iter().map(|l| l["key"].as_i64().unwrap_or(0)).collect();
        let figure = |id: usize, w, h| super::figure(key[id - 1], w, h);
        assert!(figure(1, 40, 40).unwrap().starts_with(b"\x89PNG"));
        assert_eq!(figure(2, 40, 40).unwrap(), b"GIF89a");
        assert_eq!(figure(2, 90, 90).unwrap(), b"GIF89a");
        assert_eq!(figure(3, 40, 40).unwrap(), b"", "後端說沒有那張");
        assert_eq!(figure(7, 40, 40), None, "這次拿不到，下次再拿");
        assert_eq!(figure(7, 40, 40), None);
        assert_eq!(figure(6, 40, 40), None);
        assert_eq!(*lock(&log), ["7", "404", "500", "500"], "拿過的不再抓");
        // Activity 重建時同一把再設一次：留著；換帳號、登出：丟掉
        crate::set_token(&site, Some("a".into())).unwrap();
        assert!(figure(2, 40, 40).is_some());
        let old = api().unwrap();
        crate::set_token(&site, Some("b".into())).unwrap();
        assert!(lock(&FIGURES).is_none() && figure(1, 40, 40).is_none());
        // 上一個帳號的對話串晚回來：不放
        let chat = old.chat(None).unwrap().chat;
        shown(&old, &chat);
        assert!(lock(&FIGURES).is_none());
        crate::set_token(&site, None).unwrap();
        assert!(figure(1, 40, 40).is_none());
    }

    /// 邊寫邊送：先交的圖和存好的那則是同一把 key（不用重抓），換成第二張 key 就不同；沒有圖、壞的都是 null
    #[test]
    fn 寫到一半先交的圖_跟存好的同一把_換了一張就不同() {
        let svg = |n| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 2"><rect width="{n}" height="2"/></svg>"#
            )
        };
        let live = |x: Value| {
            let mut v = json!({"status": "writing", "partial": "字"});
            v.as_object_mut()
                .unwrap()
                .extend(x.as_object().unwrap().clone());
            live_view(&serde_json::from_value(v).unwrap(), Value::Null)["figure"].take()
        };
        let one = json!({"tool": "wave", "svg": svg(2), "what": "波形"});
        let a = live(json!({ "figure": one }));
        assert_eq!((&a["fig"], &a["what"]), (&json!(true), &json!("波形")));
        let b = live(json!({"figure": {"tool": "wave", "svg": svg(3)}}));
        assert!(a["key"].is_i64() && a["key"] != b["key"]);
        let done: Vec<Line> = serde_json::from_value(
            json!([{"id": 9, "from": "manager.chief", "body": "字", "figure": one}]),
        )
        .unwrap();
        assert_eq!(lines(&done)[0]["key"], a["key"]);
        for none in [
            json!({}),
            json!({"figure": null}),
            json!({"figure": {"tool": "plot"}}),
        ] {
            assert_eq!(live(none), Value::Null);
        }
    }

    #[test]
    fn 語氣交給手機_對話串照原樣_正在寫的是最近那句() {
        let moods = json!([{"at": 0, "mood": "happy"}, {"at": 4, "mood": "serious"}]);
        let chat: Vec<Line> = serde_json::from_value(
            json!([{"id": 1, "from": "manager.chief", "body": "第一句。第二句。", "moods": moods}]),
        )
        .unwrap();
        assert_eq!(lines(&chat)[0]["moods"], moods);
        let l: Live = serde_json::from_value(
            json!({"status": "writing", "partial": "第一句。第二句。", "moods": moods}),
        )
        .unwrap();
        assert_eq!(live_view(&l, Value::Null)["mood"], "serious");
    }

    #[test]
    fn llm_page_goes_as_words() {
        let _g = crate::test_global();
        crate::journey::forget();
        let here = json!({"screen": "llm"});
        let s = seeing(&here);
        assert_eq!(s.screen, "natasha");
        assert!(s.visible[0].starts_with("模型設計台"));
        assert!(s.visible.len() <= 50 && s.visible.iter().all(|x| x.chars().count() <= 100));
        assert!(seeing_of(&here, false).visible.is_empty());
        // 開著 LLM 學習路的一站：算晶片頁的 llm-from-scratch，她看得到那站和設計台（同電腦版）
        crate::journey::tests::llm_open_one();
        let s = seeing(&here);
        assert_eq!(s.screen, "chip");
        let c = s.chip.as_ref().unwrap();
        assert_eq!(
            (c.design.as_str(), c.file.as_str()),
            (nook_core::journey::LLM, nook_core::natasha::NO_FILE)
        );
        assert_eq!(s.visible[0], "LLM 學習路第 1 站：切字");
        assert!(s.visible.iter().any(|x| x.starts_with("模型設計台")));
        let t = topic(&here.to_string());
        assert_eq!(
            (t["topic"].as_str(), t["label"].as_str()),
            (Some("chip:llm-from-scratch"), Some("LLM 學習路"))
        );
        crate::journey::forget();
        assert_eq!(seeing(&here).screen, "natasha");
    }

    #[test]
    fn model_kept_or_needs_login() {
        let _g = crate::test_global();
        let dir = std::env::temp_dir().join(format!("nook-model-{}", std::process::id()));
        let path = dir.join("manager.chief.vrm");
        let p = dir.to_str().unwrap();
        crate::set_token("http://127.0.0.1:9", None).unwrap();
        // 沒登入又沒有檔：要登入，不留半個檔
        let v = model(p, None);
        assert_eq!(v["login"], true, "{v}");
        assert!(!path.exists());
        // 已經有檔：不連網直接用
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, b"vrm").unwrap();
        assert_eq!(model(p, None), json!({ "path": path }));
        assert_eq!(model(p, Some("math"))["login"], true, "老師的是另一個檔");
        // 登出：手上還有下載的先停，檔才刪；再登入是新的一輪
        let stop = MODELS.lock().unwrap().clone().unwrap();
        forget_models(p);
        assert!(stop.load(std::sync::atomic::Ordering::SeqCst) && !dir.exists());
        assert!(MODELS.lock().unwrap().is_none());
    }

    #[test]
    fn context_of_screens() {
        let _g = crate::test_global();
        let c = |v: Value| serde_json::to_value(seeing(&v).fit()).unwrap();
        assert_eq!(c(json!({"screen":"library"})), json!({"screen":"library"}));
        // 沒有自己說法的頁用畫面上的字；開著影片、有清單的不用（#1192）
        let seen = json!(["我的劃線", "《價值投資》第 3 頁"]);
        assert_eq!(
            c(json!({"screen":"library","seen":seen})),
            json!({"screen":"library","visible":seen})
        );
        for (screen, v) in [
            ("library", json!({"visible":["書名"]})),
            ("media", json!({"media":{"id":"abc"}})),
            ("trend", json!({"tab":"hot","report":"r1"})),
        ] {
            let mut here = v;
            here["screen"] = json!(screen);
            let plain = c(here.clone());
            here["seen"] = seen.clone();
            assert_eq!(c(here), plain);
        }
        // 只算哪一串時不帶
        let only = json!({"screen":"library","seen":seen});
        assert!(seeing_of(&only, false).visible.is_empty());
        // 沒有開著的書就算書庫
        assert_eq!(c(json!({"screen":"reader"})), json!({"screen":"library"}));
        assert_eq!(
            c(json!({"screen":"media","media":{"id":"abc","ms":1500}})),
            json!({"screen":"media","media":{"id":"abc","position_ms":1500}})
        );
        assert_eq!(
            c(json!({"screen":"wiki","wiki":"a/b"})),
            json!({"screen":"wiki","wiki":{"slug":"a/b"}})
        );
        assert_eq!(
            c(json!({"screen":"wiki","wiki":""})),
            json!({"screen":"wiki","wiki":{"slug":"index"}})
        );
        // 頁還沒開（或不是那頁）：不亂報停在哪；分類樹還沒到：不列
        assert_eq!(
            c(json!({"screen":"wiki","wiki":"","scroll":900.0,"height":4000,"list":"tree"})),
            json!({"screen":"wiki","wiki":{"slug":"index"}})
        );
        // 書架、影音清單：Kotlin 給畫面上的標題，太長的截短
        assert_eq!(
            c(json!({"screen":"library","visible":["書一","長".repeat(120)]})),
            json!({"screen":"library","visible":["書一","長".repeat(100)]})
        );
        // 位置、選的字、清單都不影響是哪一串
        let topic = |v: Value| seeing(&v).fit().topic();
        assert_eq!(
            topic(
                json!({"screen":"wiki","wiki":"a/b","scroll":9,"height":99,"selection":"字","visible":["x"]})
            ),
            topic(json!({"screen":"wiki","wiki":"a/b"}))
        );
        // 「請 Natasha 講解」：那段的字放 selection；空白的不帶
        assert_eq!(
            c(json!({"screen":"wiki","wiki":"a/b","selection":"均線是…"})),
            json!({"screen":"wiki","wiki":{"slug":"a/b","selection":"均線是…"}})
        );
        assert_eq!(
            c(json!({"screen":"wiki","wiki":"a/b","selection":" "})),
            json!({"screen":"wiki","wiki":{"slug":"a/b"}})
        );
        assert_eq!(
            c(json!({"screen":"trend","tab":"reports","report":"r1"})),
            json!({"screen":"trend","trend":{"tab":"reports","report":"r1"}})
        );
        // 熱門卡的「三句話」帶著那張卡的內容
        assert_eq!(
            c(json!({"screen":"trend","visible":["PTT",3,"https://x.com/1"]})),
            json!({"screen":"trend","trend":{"tab":"hot"},"visible":["PTT","https://x.com/1"]})
        );
        // 不認得的畫面不照抄
        assert_eq!(c(json!({"screen":"<x>"})), json!({"screen":"natasha"}));
        // 開著的書：哪本、在哪、選的字都由這裡補（Kotlin 給的不算）
        *open() = Some(crate::Open {
            id: 7,
            notes: vec![],
            marks: vec![],
            unsent: None,
            keep: Default::default(),
            missing: None,
            kind: nook_core::cache::BookKind::Epub,
            linked: Default::default(),
            at: Some(At::Cfi("epubcfi(/6/4)".into())),
            told: None,
            selection: Some("選的字".into()),
        });
        assert_eq!(
            c(json!({"screen":"reader","book":{"id":99}})),
            json!({"screen":"reader","book":{"id":7,"cfi":"epubcfi(/6/4)","selection":"選的字"}})
        );
        // 送出一句後選字就清掉（沒登入也一樣）
        say(
            "這段在講什麼",
            r#"{"screen":"reader"}"#,
            &[],
            false,
            0,
            "{}",
        );
        assert_eq!(open().as_ref().unwrap().selection, None);
        *open() = None;
    }

    /// 插話帶他聽到第幾個字（照字數，不照 byte）；收起來的那輪一個字都沒聽到；沒帶就是新的一句
    #[test]
    fn 插話帶聽到哪() {
        let f = |v| follow_of(&v);
        let cut = |job, heard| Some(Cut { job, heard });
        assert_eq!(f(json!({})), Follow::default());
        let v = f(json!({"merge":true,"cut":{"job":7,"text":"先看 RC 電路。再看","end":19}}));
        assert_eq!((v.merge, v.cut), (true, cut(7, 9)));
        assert_eq!(f(json!({"merge":true,"cut":{"job":8}})).cut, cut(8, 0));
    }

    /// 一段一段聽：講完回 2，切出來的只有講話那段；下一句重來
    #[test]
    fn hears_the_end() {
        let _g = crate::test_global();
        let loud = |n: usize| (0..n).flat_map(|i| [0, if i / 20 % 2 == 0 { 40 } else { 216 }]);
        let mut pcm = vec![0u8; 32_000];
        pcm.extend(loud(16_000));
        pcm.extend(vec![0u8; 64_000]);
        let mut said = Vec::new();
        for (i, c) in pcm.chunks(3_200).enumerate() {
            said.push(hear(c, i == 0));
        }
        assert_eq!((said[0], *said.last().unwrap()), (0, 2));
        assert!(said.contains(&1));
        let (a, z) = heard(&pcm);
        assert!(
            (18_000..32_000).contains(&a) && (64_000..76_000).contains(&z),
            "{a} {z}"
        );
        assert_eq!(heard(&pcm), (0, 0), "拿過就沒了");
        assert_eq!(hear(&[0; 3_200], true), 0);
        forget();
    }

    #[test]
    fn listen_too_short() {
        assert!(listen(&[0u8; 100], None)["error"]
            .as_str()
            .unwrap()
            .contains("沒聽到"));
    }
}
