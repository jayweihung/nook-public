//! 上課（黑板，#553）：規則在 nook_core::seat（跟桌面同一份），這裡留著現在這一堂、組成 Kotlin 直接畫的樣子。
//! 狀態放在 Rust：轉向、摺開摺合時 Activity 重建也接得上。翻頁、作答（[`act`]、[`view`]）不連網；
//! 要送的先記在這裡，由 Kotlin 的上課執行緒叫 [`sync`]、[`finish`] 送。
//!
//! 換帳號：開課那刻的連線跟著這一堂走（寫入只用它），登出、換金鑰就整堂丟掉，所以還沒送的不會寫到新帳號。

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jbyteArray, jint, jlong, jstring};
use jni::JNIEnv;
use nook_core::api::{ApiError, Client, Result};
use nook_core::cache::BookKind;
use nook_core::hand::{self, Hand};
use nook_core::lesson::{
    end_words, lecture_lines, lecture_marks, line_ms, seg_of, segments, skill_words, streak_parts,
    tpe_day, with_today, Answer, Figure, Prop, SelfGrade, Slide,
};
use nook_core::seat::{self, Seat};
use nook_core::spot;
use resvg::{tiny_skia, usvg};
use serde_json::{json, Value};

use crate::rich::{script, script_said};
use crate::{api, api_err, call, fail, guard, lock, now_ms, string, text};

static SEAT: Mutex<Option<Sitting>> = Mutex::new(None);
/// 開課、登出、換金鑰都加一：連網回來對不上就不寫回
static NO: AtomicU64 = AtomicU64::new(0);
/// 第幾次拿課：按了「再試一次」，先前那次不管先到後到都不寫
static LOADS: AtomicU64 = AtomicU64::new(0);

/// 還沒傳好的手寫板在畫面上的圖的 id 是 [`INK`] 減號碼（Pictures.kt 的 INK 同一個）：跟附圖的暫時編號、後端的都不會撞
const INK: i64 = -(1 << 40);

struct Sitting {
    no: u64,
    /// 開課那刻的帳號
    api: Arc<Client>,
    seat: Seat,
    /// 進度還沒送
    unsaved: bool,
    /// 還沒送的作答
    answers: Vec<Answer>,
    /// 翻到最後一張，還沒送完成
    due: bool,
    tries: u32,
    /// 這張板書的舉手（#643）
    hand: Hand,
    /// 送不出去的那一題（「再送一次」）
    hand_retry: Option<String>,
    /// 那一題帶的手寫板（[`common_pad_jni::frozen`] 的號碼，沒帶是 0）：再送一次是同一張
    retry_ink: i64,
    /// 還沒讀這張問過的就先問了：[`hand`] 要補讀
    hand_unread: bool,
    /// 打斷、問新的加一：之前寫好、晚到的句子就不念
    hand_no: u32,
    /// 上次給要念的句子時是哪一輪：換了一輪，下一批就從頭念
    hand_said: u32,
    /// 這堂拿過的點陣圖、立體模型（網址 → 內容）：翻回來不用再等
    paints: HashMap<String, Vec<u8>>,
    /// 課為了一句問話停著：什麼時候自己接著講
    go_on: seat::GoOn,
}

/// 登出、換金鑰：這一堂和還沒送的都丟掉（API 換好之後才叫）
pub(crate) fn forget() {
    let mut g = lock(&SEAT);
    NO.fetch_add(1, Ordering::SeqCst);
    *g = None;
    crate::deep::close();
    crate::prop::close();
}

/// 給 Natasha：開著的課在哪一張、講到第幾句（沒在上課是 None）
pub(crate) fn seen() -> Option<nook_core::natasha::LessonAt> {
    lock(&SEAT).as_ref()?.seat.seen(None)
}

/// 「在聊：」的課名；不是現在這堂是 None
pub(crate) fn title_of(id: &str) -> Option<String> {
    lock(&SEAT).as_ref()?.seat.title_of(id)
}

/// 現在這一堂（連網回來時用 no 認是不是同一次）
fn sitting(no: u64) -> Option<MutexGuard<'static, Option<Sitting>>> {
    let g = lock(&SEAT);
    g.as_ref().is_some_and(|s| s.no == no).then_some(g)
}

impl Sitting {
    fn go(&mut self, n: usize) {
        if self.seat.go(n) {
            self.unsaved = true;
            self.due = self.seat.wants_finish();
        }
    }

    fn view(&self) -> Value {
        let s = &self.seat;
        let study = s.study.as_ref().and_then(|x| {
            let x = with_today(x, s.did.as_deref());
            let (head, tail) = streak_parts(&x)?;
            Some(json!({ "head": head, "tail": tail, "days": x.days }))
        });
        let title = (s.resp.as_ref())
            .and_then(|r| r.lesson.as_ref())
            .map(|l| &l.title);
        let mut v =
            json!({ "tutor": s.tutor, "title": title, "study": study, "writeNote": s.write_note });
        let Some(slide) = s.slide() else {
            v["say"] = json!(seat::empty_words(s));
            v["poll"] = json!(if s.waiting() { seat::PREP_POLL_MS } else { 0 });
            return v;
        };
        let picked = s.state.picked.get(&s.at).copied();
        let lines = lecture_lines(slide);
        let labels: Vec<&str> = s.slides.iter().map(|x| seg_of(x.kind)).collect();
        let segs: Vec<Value> = segments(&labels)
            .iter()
            .map(|g| json!([g.label, g.from, (g.from..g.to).contains(&s.at)]))
            .collect();
        let more = json!({
            "at": s.at, "n": s.slides.len(), "segs": segs,
            "place": slide.place, "tag": slide.tag, "seg": slide.seg, "head": script(&slide.head),
            "items": [], "explain": explain(slide, picked, s.line),
            "fig": slide.figure.as_ref().is_some_and(|f| f.svg.is_some() || f.url.is_some()),
            // 畫好的點陣圖：不墊黑板色，what 寫在下面當圖說
            "paint": slide.figure.as_ref().is_some_and(|f| f.svg.is_none() && f.url.is_some()),
            // 有深度圖：跟著手機傾斜偏一點（[`depth`] 拿）
            "deep": slide.figure.as_ref().is_some_and(|f| f.svg.is_none() && f.url.is_some() && f.depth.is_some()),
            "what": slide.figure.as_ref().and_then(|f| f.what.as_ref()),
            // 可以轉的立體模型：這句寫在旁邊（[`prop`] 拿）
            "prop": slide.prop.as_ref().map(Prop::told),
            // 老師的動畫：按「播動畫」才開
            "anim": slide.anim.as_ref().and_then(|a| {
                Some(json!({ "url": crate::api().ok()?.media_url(&a.src)?, "caption": a.caption }))
            }),
            "line": lines.get(s.line),
            // 剛念的兩句（一直聊：聽到的是老師自己就不要）
            "lineSaid": lines.iter().skip(s.line.saturating_sub(1)).take(2.min(s.line + 1)).map(String::as_str).collect::<String>(),
            // 講解控制列（#618）：第幾句、共幾句、暫停中（暫停時不念、不換句）
            "lineAt": s.line, "lines": lines.len(), "paused": s.paused,
            // 最後一句念完了：那顆鍵換成「從頭再講」
            "told": s.told,
            // 念稿一次最多 TTS_MAX 字：切好給手機一段一段念（#603）
            "lineSay": lines.get(s.line).filter(|_| s.lecturing()).map(|l| nook_core::natasha::chunks(l)),
            // 人物：這句的語氣、沒出聲時嘴動多久
            "lineMood": nook_core::lesson::lecture_marks(slide).into_iter().nth(s.line).and_then(|m| m.mood),
            "lineLen": lines.get(s.line).map(|l| line_ms(l)),
            "lineMs": lines.get(s.line).filter(|_| s.lecturing()).map_or(0, |l| line_ms(l)),
            "end": s.end_here().map(|e| {
                let (head, next, ready) = end_words(e);
                let skills: Vec<String> = skill_words(e).into_iter().map(|(w, _)| w).collect();
                let skills = (!skills.is_empty())
                    .then(|| format!("這一堂每一塊對幾題：{}", skills.join(" · ")));
                json!({ "head": head, "next": next, "ready": ready, "skills": skills })
            }),
            "save": self.unsaved, "send": !self.answers.is_empty(), "finish": self.due,
            "again": if s.end.as_ref().is_some_and(|e| e.pending) && self.tries < seat::FINISH_TRIES {
                seat::FINISH_RETRY_MS
            } else { 0 },
        });
        for (k, x) in more.as_object().into_iter().flatten() {
            v[k] = x.clone();
        }
        self.hand_view(slide, &mut v);
        if let Some(q) = &slide.quiz {
            let choices: Vec<Value> = (q.choices.iter().enumerate())
                .map(|(i, c)| {
                    let mut c = script(c);
                    c["is"] = json!(match picked {
                        Some(_) if i == q.answer => "ok",
                        Some(p) if p == i => "bad",
                        Some(_) => "off",
                        None => "open",
                    });
                    c
                })
                .collect();
            v["quiz"] = json!({ "choices": choices, "sure": s.sure, "done": picked.is_some() });
        } else if let Some(ask) = &slide.ask {
            let graded = s.state.answered.get(&s.at);
            let open = s.opened();
            let body = slide.body.as_ref().filter(|b| open && !b.is_empty());
            let labels = slide.labels.filter(|_| open);
            let graded = graded.and_then(|g| GRADES.iter().position(|x| x == g));
            v["think"] = json!({
                "ask": script(ask), "open": open, "body": body.map(|b| script(b)),
                "labels": labels, "graded": graded,
            });
        } else {
            // 延伸閱讀的書：點那條開
            v["items"] = (seat::board_lines(slide).iter().enumerate())
                .map(|(i, l)| {
                    let mut x = script(l);
                    if let Some(b) = slide.books.get(i).and_then(Option::as_ref) {
                        let kind = b.file_type.as_deref().and_then(BookKind::from_ext);
                        x["open"] = json!({ "id": b.doc_id, "title": b.title, "kind": kind.map(BookKind::ext) });
                    }
                    x
                })
                .collect();
        }
        v
    }
}

impl Sitting {
    /// 現在這張的舉手 key（沒有板書是空字串）
    fn hand_key(&self) -> String {
        let s = &self.seat;
        s.slide()
            .map(|x| hand::slide_key(s.lesson_id(), x))
            .unwrap_or_default()
    }

    /// 翻到新的一張：舉手換成這張的，問過的等 [`hand`] 讀
    fn hand_open(&mut self) {
        if self.hand.open(self.hand_key()) {
            (self.hand_unread, self.hand_retry, self.retry_ink) = (true, None, 0);
        }
    }

    /// 黑板下面的「舉手問老師」：`hand` 是畫的樣子，`handIn` 是幾毫秒後叫 [`hand`]（換了張是 0、沒在盯是 null）
    fn hand_view(&self, slide: &Slide, v: &mut Value) {
        let h = &self.hand;
        let now = now_ms();
        let asks: Vec<Value> = (h.asks.iter())
            .map(|a| {
                let running = a.running();
                let x = json!({
                    "q": a.question, "quote": a.quote, "words": a.words(now), "sources": a.sources, "running": running, "waiting": a.waiting(), "forward": a.forward_line(),
                    // 沒答上來、不盯了：字淡一點
                    "dim": a.error.is_some() || (!running && a.answer.is_none()),
                    // 老師畫的圖：有就拿 key 叫 [`hand_figure`]；畫不出來寫 figLine
                    "id": a.id, "figLine": a.figure_line(),
                    "pictures": a.pictures.iter().map(|p| p.id).collect::<Vec<_>>(),
                });
                with_fig(x, a.figure.as_ref())
            })
            .collect();
        // 最新答完的那題有延伸問題：點了直接問
        let mut follow = h.asks.last().map(|a| a.follow()).unwrap_or_default();
        // 後面接每張都有的那幾句；老師在答時收起來
        if !h.asking && !h.queued() && !h.asks.last().is_some_and(|a| a.running()) {
            follow.extend(hand::starters(&self.seat).iter().map(|s| s.to_string()));
        }
        let key = hand::slide_key(self.seat.lesson_id(), slide);
        v["hand"] = json!({
            "asks": asks, "follow": follow, // 排著的下一題還沒送出去也算在答
            "asking": h.asking || h.queued(), "writing": h.writing(),
            // 標題旁那行小字：還沒問過、讀取失敗（lost）
            "past": h.past_line().filter(|_| h.key == key), "lost": h.load_failed,
            "note": h.note, "retry": self.hand_retry, "retryInk": self.retry_ink,
        });
        v["handNo"] = json!(self.hand_no);
        v["handIn"] = if h.key != key || self.hand_unread || h.queued() {
            json!(0)
        } else {
            json!(h.wait_ms(now as u64))
        };
    }
}

pub(crate) fn forget_pending_ink(tutor: Option<&str>) {
    if let Some(s) = lock(&SEAT)
        .as_mut()
        .filter(|s| tutor.is_none_or(|t| t == s.seat.tutor))
    {
        s.hand.forget_pending_ink();
        s.retry_ink = 0;
    }
}

/// 只留最近幾份板子，那句要送時已經丟了：照問，但要說
const INK_GONE: &str = "手寫板的圖沒了，這句沒帶到；打開手寫板再問一次就會帶";

/// 問老師一句（不連網，馬上看得到自己問的；接著叫 [`hand`] 送）：回 [`view`]，沒字、沒板書是 None。
/// 老師念到、寫到一半就停下來答這句，`cut` 是要跟後端說打斷的那題（[`interrupt`]）；還沒開口的跟這句一起答（同桌面 hand_send，#1474）。
/// `on`、`end` 見 [`stopped`]。`ink`：帶著哪一份手寫板，沒帶是 0
pub fn ask(raw: &str, spoken: bool, on: i64, end: i32, ink: i64) -> Option<Value> {
    let mut g = lock(&SEAT);
    let s = g.as_mut()?;
    s.hand_open();
    let q = s.hand.can_send(raw)?;
    stopped(&mut s.hand, on, end);
    let cut = s.hand.take_over();
    s.hand_no += 1;
    s.hand.line_up(&q, spoken, now_ms() as u64);
    if let Some(f) = common_pad_jni::frozen(ink) {
        s.hand.attach(f, INK - ink);
    } else if ink > 0 {
        // 只留最近幾份：再送一次時那份可能已經丟了，照問，但要說
        s.hand.note = Some(INK_GONE.into());
    }
    (s.hand_retry, s.retry_ink) = (None, 0);
    let mut v = s.view();
    v["cut"] = json!(cut);
    Some(v)
}

/// 要停下來了，記下他聽到哪：正在念第 `on` 題的第 `end` 個 byte。沒在念 `on` 是負的，`end` 是寫到一半的那題看到哪（開著念稿就是還沒聽到，0）
fn stopped(h: &mut Hand, on: i64, end: i32) {
    let end = end.max(0) as usize;
    if on >= 0 {
        h.hear_to(on, end);
    } else {
        h.seen_to(end);
    }
}

/// 換他說（不連網）：寫到一半的停在那裡，還沒開口的先不動。回的同 [`ask`]
pub fn cut(on: i64, end: i32) -> Option<Value> {
    let mut g = lock(&SEAT);
    let s = g.as_mut()?;
    stopped(&mut s.hand, on, end);
    let id = s.hand.cut();
    s.hand_no += 1;
    let mut v = s.view();
    v["cut"] = json!(id);
    Some(v)
}

/// 跟後端說打斷了 [`ask`]、[`cut`] 回的那一題（會連網）；沒送到就算了，不重送
pub fn interrupt(id: i64) {
    let Some((api, tutor)) = (lock(&SEAT).as_ref()).map(|s| (s.api.clone(), s.seat.tutor.clone()))
    else {
        return;
    };
    let _ = api.ask_interrupt(&tutor, id);
}

/// 舉手（會連網，Kotlin 的上課執行緒叫）：翻到新的一張就讀這張問過的；[`ask`] 排著的輪到了就送出；
/// 正在盯的那題到時間就問進度。回 [`view`]（多一個 handSay：這次新寫完、要用老師聲音念的句子；handFirst：這題的頭幾句，不是就接在後面念），金鑰失效是 `{"error","login"}`，其他送不出去寫在 hand.note
pub fn hand() -> Value {
    let (no, api, tutor, key, fresh) = {
        let mut g = lock(&SEAT);
        let Some(s) = g.as_mut() else {
            return json!({});
        };
        s.hand_open();
        let fresh = std::mem::take(&mut s.hand_unread);
        (
            s.no,
            s.api.clone(),
            s.seat.tutor.clone(),
            s.hand.key.clone(),
            fresh,
        )
    };
    if fresh {
        let got = api.slide_asks(&tutor, &key);
        let Some(mut g) = sitting(no) else {
            return json!({});
        };
        let s = g.as_mut().expect("sitting");
        match got {
            Ok(list) => s.hand.loaded(&key, list),
            Err(ApiError::Unauthorized) => return api_err(ApiError::Unauthorized),
            Err(_) => s.hand.load_failed(&key),
        }
    }
    let mut renamed = None;
    let mut wrote = false;
    let ask = sitting(no).and_then(|mut g| {
        let s = g.as_mut().filter(|s| s.hand.key == key)?;
        let now = s.seat.now()?;
        let next = s.hand.send_next()?;
        let ink = s.hand.sending_ink().map_or(0, |(temp, _)| INK - temp);
        Some((next, now, ink))
    });
    if let Some(((q, how), now, ink)) = ask {
        let got = crate::natasha::upload_ink(&api, ink).and_then(|with| {
            Ok((
                api.ask_tutor(&tutor, &key, &now, &q, how, &with)?,
                with().map(|(id, _)| id),
            ))
        });
        let Some(mut g) = sitting(no) else {
            return json!({});
        };
        let s = g.as_mut().expect("sitting");
        common_pad_jni::told(ink, got.is_ok());
        match got {
            Ok(((id, err), picture)) => {
                s.hand.sent(&key, id, q, err);
                // 排著的時候又送了好幾塊，這份被丟掉了
                if ink > 0 && picture.is_none() {
                    s.hand.note = Some(INK_GONE.into());
                }
                renamed = picture.and_then(|p| Some([s.hand.pictured(id, p)?, p]));
            }
            Err(ApiError::Unauthorized) => return api_err(ApiError::Unauthorized),
            Err(e) => {
                if nook_core::picture::board_lost(&e) {
                    common_pad_jni::lost(ink);
                }
                s.hand.send_failed(&key, hand::send_failure(&e));
                if s.hand.key == key {
                    // 排著的兩題都沒送成：兩句都留著
                    s.hand_retry = Some(match s.hand_retry.take() {
                        Some(old) => format!("{old}\n{q}"),
                        None => q,
                    });
                    s.retry_ink = if ink > 0 { ink } else { s.retry_ink };
                }
            }
        }
    }
    let id = sitting(no).and_then(|mut g| g.as_mut()?.hand.due(now_ms() as u64));
    if let Some((id, rev)) = id {
        let got = api.ask_poll(&tutor, id, rev.as_deref());
        let Some(mut g) = sitting(no) else {
            return json!({});
        };
        let s = g.as_mut().expect("sitting");
        match got {
            Ok(st) => {
                s.hand.status(&key, id, st, now_ms() as u64);
                wrote = s
                    .hand
                    .take_board()
                    .is_some_and(|b| common_pad_jni::wrote(&b));
            }
            Err(ApiError::Unauthorized) => return api_err(ApiError::Unauthorized),
            Err(_) => s.hand.status_failed(&key, id, now_ms() as u64),
        }
    }
    let Some(mut g) = sitting(no) else {
        return json!({});
    };
    let s = g.as_mut().expect("sitting");
    let mut v = s.view();
    // handFeels、handSpots：每句的語氣、在第 handAsk 題回答的哪裡（byte），跟 handSay 一一對應
    let say = s.hand.take_say();
    // 又問了一句（Kotlin 清掉念過的）、排著的那題才寫好：那題也是頭幾句，不然後面都不念
    let first = !say.lines.is_empty() && (say.first || s.hand_said != s.hand_no);
    if first {
        s.hand_said = s.hand_no;
    }
    v["handFirst"] = json!(first);
    v["handAsk"] = json!(say.ask);
    // ink：老師在手寫板上寫了，要重畫；renamed：[暫時的, 後端的] 圖的 id
    (v["ink"], v["renamed"]) = (json!(wrote), json!(renamed));
    v["handSpots"] = (say.lines.iter())
        .map(|l| json!([l.at.start, l.at.end]))
        .collect();
    let (say, feels): (Vec<String>, Vec<Option<String>>) =
        (say.lines.into_iter().map(|l| (l.text, l.feel))).unzip();
    (v["handSay"], v["handFeels"]) = (say.into(), feels.into());
    v
}

/// 過了 ms：老師寫到一半的字再長出來一點。`{"hand":同 [`view`] 的,"go":還要再叫}`；不連網，換了張、下課了是 null
fn hand_step(ms: u64) -> Option<Value> {
    let mut g = lock(&SEAT);
    let s = g.as_mut()?;
    if s.hand.key != s.hand_key() {
        return None;
    }
    let go = s.hand.step(ms);
    let mut v = json!({ "go": go });
    s.hand_view(s.seat.slide()?, &mut v);
    Some(v)
}

/// 三格自評，左到右
const GRADES: [SelfGrade; 3] = [SelfGrade::Know, SelfGrade::Hard, SelfGrade::Again];

/// 課為了一句問話停著的時候一直問（不連網）：現在要不要自己接著講。0 還不用、1 正在數那幾秒、2 接著講（只回一次）
pub fn go_on(now: u64, b: seat::Break) -> i32 {
    let mut g = lock(&SEAT);
    let Some(s) = g.as_mut() else { return 0 };
    if s.go_on.due(now, b) {
        2
    } else {
        i32::from(s.go_on.waiting())
    }
}

/// 黑板旁邊的講解（同桌面 explain）：`{"say"|"ok","items":[[小標,字]],"source","wiki"}`（wiki＝出處那頁，點了開），什麼都沒有（目標、小結）是 null。
/// 老師正在講第 `line` 句：那格的字多一段 "said" 標出那句（#762）
fn explain(slide: &Slide, picked: Option<usize>, line: usize) -> Value {
    let mut items: Vec<Value> = Vec::new();
    let mut v = json!({ "source": slide.source.as_ref().map(|s| format!("出處：{s}")), "wiki": slide.source });
    // 選了之後要講的在 blocks 裡（選錯的提示、為什麼），跟重點那張一樣標念到的那句
    if let (Some(q), Some(p)) = (&slide.quiz, picked) {
        v["ok"] = json!(p == q.answer);
    }
    match (&slide.quiz, picked) {
        (Some(_), None) => v["say"] = json!("選了答案才會講"),
        (None, _) if slide.blocks.is_empty() && slide.source.is_none() => return Value::Null,
        _ => {
            let said = lecture_marks(slide).into_iter().nth(line);
            items.extend(slide.blocks.iter().enumerate().map(|(bi, b)| {
                let at = said.as_ref().filter(|m| m.block == bi).map(|m| {
                    // 行內範圍換成整格的位元組位置：前面每行再加一個 \n
                    let base: usize = b.text.split('\n').take(m.line).map(|l| l.len() + 1).sum();
                    base + m.range.start..base + m.range.end
                });
                let words = match at {
                    Some(r) => script_said(&b.text, r),
                    None => script(&b.text),
                };
                json!([b.label, words])
            }))
        }
    }
    v["items"] = json!(items);
    v
}

/// 進教室、備課中重拿、去下一堂（會連網）：回 [`view`]，拿不到是 `{"error","login"}`。還沒送的先送
pub fn load(tutor: &str) -> Value {
    let mine = LOADS.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = sync(true);
    let no = NO.load(Ordering::SeqCst); // 先記輪數再拿金鑰：兩步中間換金鑰也比得出來
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let got = seat::fetch(&api, tutor);
    let mut g = lock(&SEAT);
    if LOADS.load(Ordering::SeqCst) != mine {
        return fail("又拿了一次，這次的不用了"); // 畫面照號碼丟掉，看不到這句
    }
    if NO.load(Ordering::SeqCst) != no {
        return fail("拿課的途中換了帳號，請重新進教室");
    }
    let (resp, saved, study) = match got {
        Ok(x) => x,
        Err(ApiError::Unauthorized) => return api_err(ApiError::Unauthorized),
        Err(e) => return json!({ "error": seat::load_failure(&e), "gone": e.gone() }),
    };
    let same = g.take().filter(|s| s.seat.tutor == tutor);
    let mut s = Sitting {
        no: no + 1,
        api,
        seat: same.map_or_else(
            || Seat {
                tutor: tutor.into(),
                ..Seat::default()
            },
            |s| s.seat,
        ),
        unsaved: false,
        answers: Vec::new(),
        due: false,
        tries: 0,
        hand: Hand::default(),
        hand_retry: None,
        retry_ink: 0,
        hand_unread: false,
        hand_no: 0,
        hand_said: 0,
        paints: HashMap::new(),
        go_on: seat::GoOn::default(),
    };
    NO.store(s.no, Ordering::SeqCst); // 輪數只在 SEAT 的鎖裡改
    s.seat.load(resp, saved, study);
    s.seat.finishing = false;
    s.go(s.seat.at);
    let no = s.no;
    let urls: Vec<String> = (s.seat.slides.iter())
        .filter_map(|x| x.figure.as_ref())
        .flat_map(|f| [f.url.clone(), f.depth.clone()])
        .flatten()
        .collect();
    if !urls.is_empty() {
        // 先拿好，翻到那張就有
        std::thread::spawn(move || urls.iter().for_each(|u| drop(paint(no, u))));
    }
    g.insert(s).view()
}

/// 這堂的點陣圖（會連網）；拿不到、不是圖檔、換了課都是 None
fn paint(no: u64, url: &str) -> Option<Vec<u8>> {
    kept(no, url, |api| {
        api.lesson_paint(url).ok().filter(|b| crate::raster(b))
    })
}

/// 第 n 張黑板旁邊的立體模型（GLB，要連網）
pub(crate) fn prop(n: usize) -> Option<Vec<u8>> {
    let (no, url) = {
        let g = lock(&SEAT);
        let s = g.as_ref()?;
        (s.no, s.seat.slides.get(n)?.prop.as_ref()?.url.clone())
    };
    kept(no, &url, |api| api.lesson_prop(&url).ok())
}

/// 這堂拿過的就用留著的
fn kept(no: u64, url: &str, get: impl FnOnce(&Client) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let api = {
        let g = sitting(no)?;
        let s = g.as_ref()?;
        if let Some(b) = s.paints.get(url) {
            return Some(b.clone());
        }
        s.api.clone()
    };
    let got = get(&api)?;
    let mut g = sitting(no)?;
    g.as_mut()?.paints.insert(url.into(), got.clone());
    Some(got)
}

/// 現在的樣子；沒在上課是 None。欄位照畫面用到的取名，Kotlin 的 Lesson.kt 照著畫：
/// save／send／finish／again 是還有東西要送（1 秒後存進度、馬上送作答、馬上送完成、這麼多毫秒後重送完成）
pub fn view() -> Option<Value> {
    lock(&SEAT).as_ref().map(Sitting::view)
}

/// 翻到第 i 張 go、選第 i 個 pick、自評 grade（0–2）、翻開 reveal、有把握 sure（1／0）、下一句 line、
/// 跳到第 i 句 seek、暫停／繼續講解 pause。不連網，回 [`view`]
pub fn act(what: &str, i: usize) -> Option<Value> {
    let mut g = lock(&SEAT);
    let s = g.as_mut()?;
    match what {
        "go" => s.go(i),
        "pick" | "grade" => {
            let a = match GRADES.get(i) {
                _ if what == "pick" => s.seat.pick(i),
                Some(g) => s.seat.grade(*g),
                None => None,
            };
            s.answers.extend(a);
            s.unsaved = true;
        }
        "reveal" => s.seat.reveal = true,
        "sure" => s.seat.toggle_sure(i == 1),
        "line" => _ = s.seat.next_line(),
        "seek" => _ = s.seat.set_line(i),
        "pause" => s.seat.toggle_pause(),
        _ => {}
    }
    Some(s.view())
}

/// 送還沒送的作答，all 時連進度一起（會連網）。沒記到的寫進 [`view`] 的 writeNote，只有金鑰失效才回錯。
/// shortcut: 沒記到的作答不重送（後端每送一次就多記一筆），進度下次翻頁會整份再送；後端認得重複時再補
pub fn sync(all: bool) -> Value {
    loop {
        let (no, api, tutor, job) = {
            let mut g = lock(&SEAT);
            let Some(s) = g.as_mut() else {
                return json!({});
            };
            let job = if !s.answers.is_empty() {
                Ok(s.answers.remove(0))
            } else if all && std::mem::take(&mut s.unsaved) {
                match s.seat.progress() {
                    Some(p) => Err(p),
                    None => return json!({}),
                }
            } else {
                return json!({});
            };
            (s.no, s.api.clone(), s.seat.tutor.clone(), job)
        };
        let saved = job.is_err();
        let got = match &job {
            Ok(a) => api.lesson_answer(&tutor, a),
            Err(p) => api.save_lesson_progress(&tutor, p),
        };
        if let Some(e) = settle(no, got, |s, ()| {
            if saved {
                s.seat.did = Some(tpe_day(now_ms() / 1000));
            }
        }) {
            return e;
        }
    }
}

/// 送完寫回這一堂；已經換課或登出就不管。回 Some 是金鑰失效
fn settle<T>(no: u64, got: Result<T>, ok: impl FnOnce(&mut Sitting, T)) -> Option<Value> {
    let mut g = sitting(no)?;
    let s = g.as_mut()?;
    match got {
        Ok(x) => ok(s, x),
        Err(ApiError::Unauthorized) => return Some(api_err(ApiError::Unauthorized)),
        Err(e) => s.seat.write_note = Some(seat::write_failure(&e)),
    }
    None
}

/// 翻到最後一張：記上完、判過關（會連網）；不用送時不做事。還在批改時 [`view`] 的 again 說多久後再叫
pub fn finish() -> Value {
    let (no, api, tutor, id) = {
        let mut g = lock(&SEAT);
        let Some((s, id)) = g.as_mut().and_then(|s| s.seat.lesson_id().map(|i| (s, i))) else {
            return json!({});
        };
        if !s.due && !s.seat.end.as_ref().is_some_and(|e| e.pending) {
            return json!({});
        }
        s.due = false;
        s.tries += 1;
        s.seat.finishing = true;
        (s.no, s.api.clone(), s.seat.tutor.clone(), id)
    };
    let got = api.finish_lesson(&tutor, id);
    if let Some(mut g) = sitting(no) {
        g.iter_mut().for_each(|s| s.seat.finishing = false);
    }
    settle(no, got, |s, e| s.seat.end = Some(e)).unwrap_or_else(|| json!({}))
}

/// 離開教室（會連網）：還沒送的送完就收掉
pub fn close() -> Value {
    let no = NO.load(Ordering::SeqCst);
    let r = sync(true);
    let mut g = lock(&SEAT);
    // 送很久、期間已經進了別堂（「再試一次」不排隊）：那堂留著
    if NO.load(Ordering::SeqCst) == no {
        NO.fetch_add(1, Ordering::SeqCst);
        *g = None;
        crate::deep::close();
        crate::prop::close();
    }
    r
}

/// 手機的中文字型：svg 裡寫的是 Noto Sans TC 這些，手機上叫 Noto Sans CJK TC
pub(crate) fn fonts() -> Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        if cfg!(target_os = "android") {
            db.load_fonts_dir("/system/fonts"); // fontdb 的 load_system_fonts 不認得 Android
        } else {
            db.load_system_fonts();
        }
        let named = |k: &str| {
            let mut all = db.faces().flat_map(|f| &f.families).map(|(n, _)| n);
            all.find(|n| n.contains(k)).cloned()
        };
        // 編譯機沒有 Noto，中文字型只有文泉驛
        let han = ["Sans CJK TC", "Sans CJK", "WenQuanYi"];
        if let Some(n) = han.into_iter().find_map(named) {
            db.set_sans_serif_family(n.clone());
            db.set_serif_family(n);
        }
        Arc::new(db)
    })
    .clone()
}

/// svg（後端給的，過了 safe_svg）畫成 PNG，等比放進 w×h 像素；不載外面的圖（影音的單字圖也用）
pub(crate) fn raster(svg: &str, w: u32, h: u32) -> Option<Vec<u8>> {
    raster_max(svg, w, h, 2048)
}

/// 同 [`raster`]，最長邊自己給（自己畫的寬圖用，例如一年的年曆；後端給的 svg 一律走 [`raster`]）
pub(crate) fn raster_max(svg: &str, w: u32, h: u32, max: u32) -> Option<Vec<u8>> {
    let opt = usvg::Options {
        fontdb: fonts(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(svg, &opt).ok()?;
    let (w, h) = (w.clamp(1, max) as f32, h.clamp(1, max) as f32);
    let k = (w / tree.size().width()).min(h / tree.size().height());
    let px = |x: f32| ((x * k).round() as u32).clamp(1, max);
    let mut map = tiny_skia::Pixmap::new(px(tree.size().width()), px(tree.size().height()))?;
    let to = tiny_skia::Transform::from_scale(k, k);
    resvg::render(&tree, to, &mut map.as_mut());
    map.encode_png().ok()
}

/// 第 n 張黑板的圖：svg 畫進 w×h 像素、畫好的點陣圖原檔（要畫、要連網，不要在 UI 執行緒叫）
pub fn figure(n: usize, w: u32, h: u32) -> Option<Vec<u8>> {
    let (no, f) = {
        let g = lock(&SEAT);
        let s = g.as_ref()?;
        (s.no, s.seat.slides.get(n)?.figure.clone()?)
    };
    match f.svg {
        Some(svg) => draw(&svg, w, h),
        None => paint(no, &f.url?),
    }
}

/// 第 n 張黑板那張圖的深度圖（原檔，要連網）
fn depth(n: usize) -> Option<Vec<u8>> {
    let (no, url) = {
        let g = lock(&SEAT);
        let s = g.as_ref()?;
        (s.no, s.seat.slides.get(n)?.figure.as_ref()?.depth.clone()?)
    };
    paint(no, &url)
}

/// 舉手那幾題的回答裡 key（[`fig_key`]）那張圖，同 [`answer_pic`]
pub fn hand_figure(key: i64, w: u32, h: u32) -> Option<Vec<u8>> {
    let (no, f) = {
        let g = lock(&SEAT);
        let s = g.as_ref()?;
        let mut figs = s.hand.asks.iter().filter_map(|a| a.figure.as_ref());
        (s.no, figs.find(|f| fig_key(f) == key)?.clone())
    };
    answer_pic(&f, w, h, |url| kept(no, url, |api| original(api, url)))
}

/// 哪一張圖：邊寫邊送時同一則會換成第二張，寫完存好又換一個 id，所以照圖的內容認
pub(crate) fn fig_key(f: &Figure) -> i64 {
    let mut h = std::hash::DefaultHasher::new();
    (&f.svg, &f.url).hash(&mut h);
    h.finish() as i64
}

/// 回答裡的圖給畫面的那幾欄，老師和 Natasha 同一份：`"fig"`，有圖才有 `"key"` 拿圖用的、`"what"` 圖說、`"link"` 點圖說去哪（App 認得的才給）、
/// `"paint"` 是自己有淺色底的（書的原圖、結構圖）；其他的是粉筆色、底透明，要墊黑板色
pub(crate) fn with_fig(mut x: Value, f: Option<&Figure>) -> Value {
    let f = f.filter(|f| f.shown());
    x["fig"] = json!(f.is_some());
    if let Some(f) = f {
        x["key"] = json!(fig_key(f));
        x["what"] = json!(f.what);
        x["link"] = json!(f.link.as_ref().filter(|l| spot::parse(l).is_some()));
        x["paint"] = json!(match f.svg {
            Some(_) => f.tool == "diagram",
            None => f.tool != "wiki",
        });
        // 可以轉的零件（#1497），符號圖上面那排；同電腦版 shapes.rs
        let shapes = nook_draw::parts::Shape::all(&f.parts);
        if !shapes.is_empty() {
            let one = |s: &nook_draw::parts::Shape| json!({"name": s.name(), "piece": s.piece().to_string()});
            x["shapes"] = shapes.iter().map(one).collect();
        }
    }
    x
}

/// 回答裡的一張圖（要畫、要連網，不要在 UI 執行緒叫），老師和 Natasha 同一支：svg 畫進 w×h 像素；
/// 只有網址的用 `get` 拿原檔。空的是沒有這張、畫不出來，None 是這次拿不到（再拿也許就有）
pub(crate) fn answer_pic(
    f: &Figure,
    w: u32,
    h: u32,
    get: impl FnOnce(&str) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    match (&f.svg, &f.url) {
        (Some(svg), _) => Some(draw(svg, w, h).unwrap_or_default()),
        (None, Some(url)) => get(url),
        (None, None) => Some(vec![]),
    }
}

/// [`answer_pic`] 的原檔：後端說沒有那張是空的，連不上、還在切是 None
pub(crate) fn original(api: &Client, url: &str) -> Option<Vec<u8>> {
    api.answer_figure(url).ok().map(Option::unwrap_or_default)
}

fn draw(svg: &str, w: u32, h: u32) -> Option<Vec<u8>> {
    // 回的是 bytes、沒地方放錯誤：壞的圖讓 resvg panic 時當成畫不出來，不要丟到 Kotlin 的背景執行緒
    std::panic::catch_unwind(|| raster(svg, w, h))
        .ok()
        .flatten()
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonLoad<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    tutor: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(load(&string(env, &tutor)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonView<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(view().and_then(text)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    i: jint,
) -> jstring {
    call(env, |env| {
        let what = string(env, &what)?;
        Ok(act(&what, usize::try_from(i).unwrap_or(usize::MAX)).and_then(text))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonSync<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    all: jboolean,
) -> jstring {
    call(env, |_| Ok(text(sync(all != 0))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonFinish<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(finish())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonClose<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(close())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonHand<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(hand())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonAsk<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    question: JString<'l>,
    spoken: jboolean,
    on: jlong,
    end: jint,
    ink: jlong,
) -> jstring {
    call(env, |env| {
        let q = string(env, &question)?;
        Ok(ask(&q, spoken != 0, on, end, ink).and_then(text))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonCut<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    on: jlong,
    end: jint,
) -> jstring {
    call(env, |_| Ok(cut(on, end).and_then(text)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonGoOn<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    now: jlong,
    held: jboolean,
    told: jboolean,
    quiet: jboolean,
) -> jint {
    guard(&mut env, 0, |_| {
        let b = seat::Break {
            held: held != 0,
            told: told != 0,
            quiet: quiet != 0,
        };
        Ok(go_on(u64::try_from(now).unwrap_or(0), b))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonInterrupt<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
) {
    guard(&mut env, (), |_| {
        interrupt(id);
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonHandStep<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    ms: jlong,
) -> jstring {
    call(env, |_| {
        Ok(hand_step(u64::try_from(ms).unwrap_or(0)).and_then(text))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonFigure<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    n: jint,
    w: jint,
    h: jint,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let u = |x: jint| u32::try_from(x).unwrap_or(0);
        Ok(match figure(u(n) as usize, u(w), u(h)) {
            Some(b) => env.byte_array_from_slice(&b)?.into_raw(),
            None => std::ptr::null_mut(),
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonDepth<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    n: jint,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        Ok(match usize::try_from(n).ok().and_then(depth) {
            Some(b) => env.byte_array_from_slice(&b)?.into_raw(),
            None => std::ptr::null_mut(),
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_lessonHandFigure<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    key: jlong,
    w: jint,
    h: jint,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let u = |x: jint| u32::try_from(x).unwrap_or(0);
        Ok(match hand_figure(key, u(w), u(h)) {
            Some(b) => env.byte_array_from_slice(&b)?.into_raw(),
            None => std::ptr::null_mut(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{set_token, test_global};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// 沒帶手寫板、沒在念的
    fn ask(q: &str) -> Option<Value> {
        super::ask(q, false, -1, 0, 0)
    }

    const LESSON: &str = r##"{"lesson":{"id":7,"title":"損益表","content":{"v":2,"goal":{"objective":"讀損益表"},
        "recap":[{"ask":"三張表？","answer":"損益","from":"k0"}],
        "points":[{"id":1,"no":1,"seg":1,"text":"營收 T_c","cells":[{"label":"是什麼","body":"一。二。","moods":[{"at":0,"mood":"curious"}]}],
          "anim":{"id":2,"caption":"營收怎麼加","src":"/static/tutor_anim/a.mp4?sig=1"},
          "figure":{"tool":"plot","svg":"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 40 20\"><rect width=\"40\" height=\"20\" fill=\"#fff\"/><text x=\"2\" y=\"15\">價</text></svg>"}}],
        "quiz":[{"id":9,"q":"哪個是營收","choices":["甲","乙"],"answer":1,"after":1,"why":"因為","hints":["不是",null]}],
        "next":{"reading":[{"book":"證券分析","key":"sa"},{"book":"刪了的","key":"x"}]},"books":{"sa":{"doc_id":31,"title":"證券分析","file_type":"epub"},"x":{"doc_id":null}}}}}"##;

    const DONE: &str = r#"{"phase":"done","answer":"因為熱","moods":[{"at":0,"mood":"happy"}],"more":false,"questions":["那冷呢"],"figure":{"tool":"sketch","svg":"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 4 2\"><rect width=\"4\" height=\"2\"/></svg>"},"forwarded":{"to":"ko","name":"韓文","reason":"問的是助詞","at":"x"}}"#;

    /// 假後端：讀都給，寫入一律回 write 那個狀態；收到的寫入記下來（金鑰＋第一行）
    fn server(write: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let (seen, here) = (log.clone(), site.clone());
        std::thread::spawn(move || {
            let mut asked = 4; // 每問一題給下一個編號，第一題是 5
            for s in l.incoming() {
                let mut s = s.unwrap();
                let (mut req, mut buf) = (Vec::new(), [0; 4096]);
                let body_at = loop {
                    let n = s.read(&mut buf).unwrap();
                    req.extend_from_slice(&buf[..n]);
                    if let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&req[..body_at]).to_string();
                let len = (head.lines())
                    .find_map(|l| {
                        l.to_lowercase()
                            .strip_prefix("content-length: ")?
                            .parse()
                            .ok()
                    })
                    .unwrap_or(0);
                while req.len() < body_at + len {
                    let n = s.read(&mut buf).unwrap();
                    req.extend_from_slice(&buf[..n]);
                }
                let line = head.lines().next().unwrap().to_owned();
                let (status, out): (_, String) = if !line.starts_with("GET") {
                    let key = head.split("Bearer ").nth(1).unwrap_or("");
                    let key = key.lines().next().unwrap_or("");
                    lock(&seen).push(format!("{key} {line}"));
                    if key.starts_with("ink-") && (line.contains("/ask ") || line.contains("/say "))
                    {
                        let v: Value = serde_json::from_slice(&req[body_at..]).unwrap();
                        let board = v["board"].is_object() || v["context"]["board"].is_object();
                        let ids = &v["attachment_ids"];
                        let words = v["text"] == "文字" || v["question"] == "文字";
                        lock(&seen).push(format!("ink {words} {board} {ids}"));
                        if key == "ink-retry" && board {
                            common_pad_jni::forget_board("t");
                            common_pad_jni::open("t", "reopened");
                            write!(s, "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                            continue;
                        }
                    }
                    let out = if line.contains("/say ") {
                        r#"{"id":8,"job":null}"#.into()
                    } else if line.contains("/ask ") {
                        asked += 1;
                        format!(r#"{{"id":{asked},"error":null}}"#)
                    } else if line.contains("/chat/attachments ") {
                        // 金鑰叫 leaving 的：圖傳到一半按了登出
                        if key == "leaving" {
                            set_token(&here, None).unwrap();
                        } else if key == "ink-late" {
                            common_pad_jni::forget_board("t");
                        }
                        r#"{"id":70}"#.into()
                    } else if line.contains("/asks/5/settle") {
                        DONE.into()
                    } else {
                        r#"{"pending":true}"#.into()
                    };
                    (write, out)
                } else if line.contains(&format!("/asks/{asked} ")) {
                    (
                        "200 OK",
                        r#"{"phase":"writing","partial":"因為","rev":"r1"}"#.into(),
                    )
                } else if line.contains(&format!("/asks/{asked}?rev=r1&wait=")) {
                    ("200 OK", DONE.into())
                } else if line.contains("/asks?") {
                    (
                        "200 OK",
                        r#"{"asks":[{"id":3,"question":"舊的","answer":"舊答","figure":{"tool":"book","url":"/api/knowledge/document/1/figure?n=7","what":"正反器｜《書》第 5 頁","link":"book:1#p=5"}}]}"#.into(),
                    )
                } else if line.contains("/figure?n=7") {
                    ("200 OK", "GIF89a".into())
                } else if line.contains("/lesson") {
                    ("200 OK", LESSON.into())
                } else {
                    ("200 OK", "{}".into())
                };
                write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len()).unwrap();
            }
        });
        (site, log)
    }

    /// 按「再試一次」：先前那次先到、後到都不算，進得去、翻到的那張不動
    #[test]
    fn 拿課卡著再試一次_先前那次先到後到都不寫() {
        let _g = test_global();
        for (first, second) in [(300, 900), (900, 100)] {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let site = format!("http://{}", l.local_addr().unwrap());
            std::thread::spawn(move || {
                let mut waits = [first, second].into_iter();
                for s in l.incoming() {
                    let (mut s, mut buf) = (s.unwrap(), [0; 4096]);
                    let n = s.read(&mut buf).unwrap();
                    let lesson = String::from_utf8_lossy(&buf[..n]).contains("/lesson HTTP");
                    let wait = if lesson { waits.next().unwrap_or(0) } else { 0 };
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(wait));
                        let out = if lesson { LESSON } else { "{}" };
                        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
                    });
                }
            });
            set_token(&site, Some("k".into())).unwrap();
            let old = std::thread::spawn(|| load("fin"));
            std::thread::sleep(std::time::Duration::from_millis(150));
            let v = load("fin");
            assert!(v.get("error").is_none(), "{v}");
            act("go", 2).unwrap();
            assert!(old.join().unwrap()["error"].is_string());
            assert_eq!(view().unwrap()["at"], json!(2));
            set_token(&site, None).unwrap();
        }
    }

    #[test]
    fn 上一堂課_寫入被擋照樣上_只提示不登出() {
        let _g = test_global();
        let (site, log) = server("403 Forbidden");
        set_token(&site, Some("a".into())).unwrap();
        let v = load("fin");
        assert_eq!(
            (&v["title"], &v["n"], &v["save"]),
            (&json!("損益表"), &json!(6), &json!(true))
        );
        assert_eq!(v["explain"], Value::Null);
        assert_eq!(act("go", 1).unwrap()["think"]["labels"], Value::Null);
        assert_eq!(act("reveal", 0).unwrap()["think"]["body"]["text"], "損益");
        let v = act("grade", 1).unwrap();
        assert_eq!(
            (&v["think"]["graded"], &v["send"]),
            (&json!(1), &json!(true))
        );
        let v = act("go", 2).unwrap();
        assert_eq!((&v["fig"], &v["items"]), (&json!(true), &json!([])));
        assert_eq!(
            v["anim"],
            json!({"url": format!("{site}/static/tutor_anim/a.mp4?sig=1"), "caption": "營收怎麼加"})
        );
        assert_eq!(
            v["head"],
            json!({"text": "營收 Tc", "spans": [[4, 5, "sub"]]})
        );
        assert_eq!(v["explain"]["items"][0][0], "是什麼");
        // 老師講第一句：講解那格標出同一句（#762）
        let w = &v["explain"]["items"][0][1];
        let said = w["spans"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x[2] == "said")
            .unwrap();
        let u: Vec<u16> = w["text"].as_str().unwrap().encode_utf16().collect();
        let (a, z) = (
            said[0].as_u64().unwrap() as usize,
            said[1].as_u64().unwrap() as usize,
        );
        assert_eq!(
            String::from_utf16(&u[a..z]).unwrap(),
            v["line"].as_str().unwrap()
        );
        assert!(v["lineMs"].as_u64().unwrap() > 0);
        assert_eq!(v["lineSay"][0], v["line"], "短句不切，整句一段");
        assert!(v["lineSaid"]
            .as_str()
            .unwrap()
            .ends_with(v["line"].as_str().unwrap()));
        assert_eq!(v["lineMood"], "curious");
        let first = v["line"].as_str().unwrap().to_owned();
        // 暫停：不念、不換句；跳句、再按一次繼續
        let v = act("pause", 0).unwrap();
        assert_eq!(
            (&v["paused"], &v["lineSay"], &v["lineMs"]),
            (&json!(true), &Value::Null, &json!(0))
        );
        let v = act("seek", 9).unwrap();
        assert_eq!((&v["lineAt"], &v["lines"]), (&json!(1), &json!(2)));
        // 剛念的兩句：上一句的尾巴還在喇叭裡，也要認得
        assert_eq!(v["lineSaid"], first.clone() + v["line"].as_str().unwrap());
        let v = act("pause", 0).unwrap();
        assert!(v["paused"] == false && v["lineSay"][0] == v["line"]);
        // 最後一句也看著，念完就是講完：不再念、那顆鍵變從頭再講
        assert!(v["lineMs"].as_u64().unwrap() > 0 && v["told"] == false);
        let v = act("line", 0).unwrap();
        assert_eq!(
            (&v["told"], &v["paused"], &v["lineSay"], &v["lineMs"]),
            (&json!(true), &json!(false), &Value::Null, &json!(0))
        );
        let v = act("pause", 0).unwrap();
        assert_eq!(
            (&v["told"], &v["lineAt"], &v["lineSay"][0]),
            (&json!(false), &json!(0), &json!(first))
        );
        assert!(figure(2, 400, 400).unwrap().starts_with(b"\x89PNG") && figure(1, 9, 9).is_none());
        assert_eq!(act("go", 3).unwrap()["explain"]["say"], "選了答案才會講");
        let v = act("pick", 0).unwrap();
        assert_eq!(v["quiz"]["choices"][0]["is"], "bad");
        assert_eq!(v["explain"]["items"][0][1]["text"], "不是");
        // 選完就從講解第一句念起，也標出那句
        assert_eq!(
            (&v["line"], &v["lineSay"][0], &v["explain"]["ok"]),
            (&json!("不是"), &json!("不是"), &json!(false))
        );
        assert_eq!(v["explain"]["items"][0][1]["spans"][0][2], "said");

        assert_eq!(sync(true), json!({})); // 403 不是登出
        let v = view().unwrap();
        assert!(v["writeNote"].as_str().unwrap().contains("還不能記上課"));
        assert_eq!((&v["save"], &v["send"]), (&json!(false), &json!(false))); // 不會一直重送
        let v = act("go", 5).unwrap();
        assert_eq!(v["finish"], true);
        assert_eq!(
            (&v["items"][0]["open"], &v["items"][1]["open"]),
            (
                &json!({"id": 31, "title": "證券分析", "kind": "epub"}),
                &Value::Null
            )
        );
        assert_eq!(finish(), json!({}));
        let v = view().unwrap();
        assert_eq!((&v["finish"], &v["again"]), (&json!(false), &json!(0)));
        // 這堂上完那段只在最後一張
        lock(&SEAT).as_mut().unwrap().seat.end =
            serde_json::from_value(json!({"advanced": true, "pending": false, "skills": []})).ok();
        let v = view().unwrap();
        assert!(v["end"]["head"].is_string());
        assert_eq!(act("go", 2).unwrap()["end"], Value::Null);
        // 問完接著講：安靜滿四秒回一次 2
        let b = seat::Break {
            held: true,
            told: true,
            quiet: true,
        };
        assert_eq!(
            [10, 4009, 4010].map(|t| go_on(t, b)),
            [1, 1, 2],
            "四秒到了才接"
        );
        assert_eq!(go_on(4011, seat::Break { held: false, ..b }), 0);
        let log = lock(&log).clone();
        assert_eq!(log.len(), 4, "{log:?}"); // 兩筆作答、一次進度、一次完成
        set_token(&site, None).unwrap();
    }

    #[test]
    fn 舉手_讀這張問過的_送出盯到答完_翻張重讀() {
        let _g = test_global();
        let (site, log) = server("200 OK");
        set_token(&site, Some("a".into())).unwrap();
        let v = load("fin");
        assert_eq!(
            (&v["handIn"], &v["hand"]["past"]),
            (&json!(0), &Value::Null)
        );
        let v = hand();
        let key = |v: &Value, i: usize| v["hand"]["asks"][i]["key"].as_i64().unwrap();
        assert_eq!(v["handSay"], json!([]), "以前答過的不念");
        assert_eq!(
            v["hand"]["asks"],
            json!([{"q": "舊的", "quote": null, "words": "舊答", "sources": [], "running": false, "waiting": false, "dim": false, "forward": null,
                "id": 3, "fig": true, "key": key(&v, 0), "figLine": null, "what": "正反器｜《書》第 5 頁", "link": "book:1#p=5", "paint": true, "pictures": []}])
        );
        assert_eq!(
            hand_figure(key(&v, 0), 40, 40).unwrap(),
            b"GIF89a",
            "書的圖拿原檔"
        );
        assert_eq!(
            (&v["hand"]["lost"], &v["handIn"]),
            (&json!(false), &Value::Null)
        );
        assert_eq!((ask("  "), ask("")), (None, None), "空白不送");
        // 送出：排進去就盯，先拿到寫到一半的，字一點一點長出來
        let v = ask(" 為什麼要大火 ").unwrap();
        assert_eq!(
            (&v["hand"]["asks"][1]["q"], &v["handIn"], &v["cut"]),
            (&json!("為什麼要大火"), &json!(0), &Value::Null),
            "還沒連網就看得到"
        );
        let v = hand();
        assert_eq!(v["hand"]["asks"][1]["q"], "為什麼要大火");
        assert_eq!(
            (&v["handSay"], &v["hand"]["asking"]),
            (&json!([]), &json!(true))
        );
        let v = hand_step(50).unwrap();
        assert_eq!(v["go"], true);
        assert_eq!(v["hand"]["asks"][1]["words"], "因為");
        assert_eq!(v["hand"]["asks"][1]["waiting"], false);
        // 帶著 rev 再問：答完
        std::thread::sleep(std::time::Duration::from_millis(100));
        let v = hand();
        // 寫完了字還是接著長（最久 1.2 秒），不一次跳出來
        assert_eq!(v["hand"]["asks"][1]["words"], "因為");
        let grown = hand_step(1200).unwrap();
        assert_eq!(grown["hand"]["asks"][1]["words"], "因為熱");
        assert_eq!(v["hand"]["asks"][1]["forward"], "轉給韓文老師：問的是助詞");
        assert_eq!(v["hand"]["asks"][1]["fig"], true);
        assert!(hand_figure(key(&v, 1), 40, 40)
            .unwrap()
            .starts_with(b"\x89PNG"));
        assert!(hand_figure(9, 40, 40).is_none(), "沒有那張");
        // 延伸問題後面接每張都有的那幾句
        let more = v["hand"]["follow"].as_array().unwrap();
        assert_eq!((more.len(), &more[0]), (4, &json!("那冷呢")));
        assert_eq!(v["handSay"], json!(["因為熱"]), "剛答完的念");
        assert_eq!(v["handFeels"], json!(["happy"]));
        assert_eq!(v["handFirst"], true);
        assert_eq!(hand_step(50).unwrap()["go"], false, "寫完了，不用再叫");
        assert_eq!(
            (&v["hand"]["asking"], &v["handIn"]),
            (&json!(false), &Value::Null)
        );
        assert_eq!(hand()["handSay"], json!([]), "只念一次");
        // 翻到下一張：馬上要讀那張的
        assert_eq!(act("go", 1).unwrap()["handIn"], 0);
        assert_eq!(hand()["hand"]["asks"][0]["q"], "舊的");
        let log = lock(&log).clone();
        let asks: Vec<_> = log
            .iter()
            .filter(|l| l.contains("/tutor/fin/ask"))
            .collect();
        assert_eq!(asks.len(), 4, "{log:?}"); // 兩張各收尾一次、送一題、收那一題
        assert!(
            log.iter()
                .any(|l| l.starts_with("a POST /knowledge/agents/tutor/fin/ask ")),
            "{log:?}"
        );
        set_token(&site, None).unwrap();
    }

    /// 再送一次時那份板子已經丟了（只留最近幾份）：照問，但要說這句沒帶到
    #[test]
    fn 舉手_板子丟了要說() {
        let _g = test_global();
        let (site, _log) = server("200 OK");
        set_token(&site, Some("a".into())).unwrap();
        load("fin");
        let v = super::ask("一", false, -1, 0, 99_999).unwrap();
        assert!(v["hand"]["note"].as_str().unwrap().contains("沒帶到"));
        assert_eq!(v["hand"]["asks"][0]["q"], "一", "照問");
        set_token(&site, None).unwrap();
    }

    /// 開一塊板、寫一筆、凍結
    fn ink() -> i64 {
        common_pad_jni::open("t", "b1");
        common_pad_jni::pad("t", |p| {
            p.down(10., 10., 0, 400., common_pad::Tool::Pen);
            p.drag(80., 60., 16, 400.);
            p.up();
        });
        common_pad_jni::freeze("t")
    }

    #[test]
    fn board_sync_revoke_between_http_attempts() {
        let _g = test_global();
        let (site, log) = server("200 OK");
        set_token(&site, Some("ink-retry".into())).unwrap();
        load("fin");
        let reply = crate::natasha::say("文字", "{}", &[23], false, ink(), "{}");
        assert!(!reply["error"].is_string() && reply["inkId"].is_null());
        super::ask("文字", false, -1, 0, ink()).unwrap();
        hand();
        let posts: Vec<_> = lock(&log)
            .iter()
            .filter(|l| l.starts_with("ink "))
            .cloned()
            .collect();
        assert_eq!(
            posts,
            [
                "ink true true [23,70]",
                "ink true false [23]",
                "ink true true [70]",
                "ink true false null"
            ]
        );
        set_token(&site, None).unwrap();
    }

    #[test]
    fn board_sync_revoked_before_upload_and_during_upload() {
        use crate::natasha::{say, BEFORE_INK_UPLOAD};
        let _g = test_global();
        for key in ["ink-before", "ink-late"] {
            let (site, log) = server("200 OK");
            set_token(&site, Some(key.into())).unwrap();
            load("fin");
            for teacher in [false, true] {
                let no = ink();
                if key == "ink-before" {
                    BEFORE_INK_UPLOAD.set(Some(|| {
                        common_pad_jni::forget_board("t");
                        common_pad_jni::open("t", "reopened");
                    }));
                }
                if teacher {
                    super::ask("文字", false, -1, 0, no).unwrap();
                    hand();
                } else {
                    let reply = say("文字", "{}", &[23], false, no, "{}");
                    assert!(!reply["error"].is_string() && reply["inkId"].is_null());
                }
                assert!(common_pad_jni::board(no).is_none());
            }
            let count = || {
                lock(&log)
                    .iter()
                    .filter(|l| l.contains("/chat/attachments "))
                    .count()
            };
            assert_eq!(count(), if key == "ink-before" { 0 } else { 2 });
            assert!(lock(&log).iter().any(|l| l == "ink true false [23]"));
            assert!(lock(&log).iter().any(|l| l == "ink true false null"));
            if key == "ink-before" {
                let no = ink();
                assert_eq!(say("文字", "{}", &[23], false, no, "{}")["inkId"], 70);
                assert!(lock(&log).iter().any(|l| l == "ink true true [23,70]"));
                // 已有圖號也必須重新核對。撤另一塊板不能影響這一塊。
                BEFORE_INK_UPLOAD.set(Some(|| common_pad_jni::forget_board("other")));
                assert_eq!(say("文字", "{}", &[], false, no, "{}")["inkId"], 70);
                BEFORE_INK_UPLOAD.set(Some(common_pad_jni::forget));
                assert!(say("文字", "{}", &[23], false, no, "{}")["inkId"].is_null());
                assert_eq!(count(), 1);
                assert_eq!(lock(&log).last().unwrap(), "ink true false [23]");
            }
            set_token(&site, None).unwrap();
        }
    }

    /// 「送給誰」按下去就擋住，連按不會多送；送到了等他再寫，沒送成就放開
    #[test]
    fn a_sent_board_waits_for_new_ink_and_a_failed_one_does_not() {
        use common_pad_jni::{fresh, told};
        let _g = test_global();
        for (status, again) in [("200 OK", false), ("422 Unprocessable Entity", true)] {
            let (site, _) = server(status);
            set_token(&site, Some("ink-once".into())).unwrap();
            load("fin");
            for teacher in [false, true] {
                common_pad_jni::forget();
                let no = ink();
                assert!(fresh("t"));
                told(no, true);
                assert!(!fresh("t"), "按下去那一刻就擋");
                if teacher {
                    super::ask("看一下我寫的", false, -1, 0, no).unwrap();
                    hand();
                } else {
                    crate::natasha::say("看一下我寫的", "{}", &[], false, no, "{}");
                }
                assert_eq!(fresh("t"), again, "{status} 老師 {teacher}");
            }
            common_pad_jni::forget();
            set_token(&site, None).unwrap();
        }
    }

    /// 排著的時候板子丟了：照問，要說這句沒帶到；沒丟就不說
    #[test]
    fn 舉手_排著的板子丟了要說() {
        let _g = test_global();
        let (site, log) = server("200 OK");
        set_token(&site, Some("a".into())).unwrap();
        for lost in [false, true] {
            load("fin");
            super::ask("一", false, -1, 0, ink()).unwrap();
            if lost {
                common_pad_jni::forget();
            }
            let v = hand();
            let note = v["hand"]["note"].as_str().unwrap_or("");
            assert_eq!(note.contains("沒帶到"), lost, "{note}");
        }
        let log = lock(&log).clone();
        let count = |w: &str| log.iter().filter(|l| l.contains(w)).count();
        assert_eq!((count("/chat/attachments "), count("/fin/ask ")), (1, 2));
        common_pad_jni::forget();
        set_token(&site, None).unwrap();
    }

    /// 板子的圖傳到一半登出：那句不問
    #[test]
    fn 舉手_傳圖時登出就不問() {
        let _g = test_global();
        let (site, log) = server("200 OK");
        set_token(&site, Some("leaving".into())).unwrap();
        load("fin");
        super::ask("一", false, -1, 0, ink()).unwrap();
        assert_eq!(hand(), json!({}));
        let log = lock(&log).clone();
        assert!(log.iter().any(|l| l.contains("/chat/attachments ")));
        assert!(!log.iter().any(|l| l.contains("/fin/ask ")), "{log:?}");
    }

    /// 跟老師一直聊（#1251、#1474）：還沒讀過這張就問，舊的照樣讀回來；老師還在想又問一句就一起答；
    /// 寫出字、念到一半才算打斷，停在那裡、跟後端說一聲，晚到的不算這次的
    #[test]
    fn 舉手_還在想又問就一起答_寫出字才打斷() {
        let _g = test_global();
        let (site, log) = server("200 OK");
        set_token(&site, Some("a".into())).unwrap();
        load("fin");
        let asks = |v: &Value, k: &str| -> Vec<Value> {
            (v["hand"]["asks"].as_array().unwrap().iter())
                .map(|a| a[k].clone())
                .collect()
        };
        let v = ask("一").unwrap();
        assert_eq!(
            (asks(&v, "q"), &v["cut"]),
            (vec![json!("一")], &Value::Null)
        );
        // 第一句還沒送出去又接著說：兩句都送，只盯後面那句
        let v = ask("二").unwrap();
        assert_eq!((&v["cut"], &v["handIn"]), (&Value::Null, &json!(0)));
        hand();
        let v = hand();
        assert_eq!(asks(&v, "q"), ["舊的", "一", "二"]);
        assert_eq!(asks(&v, "words")[1], "跟下一句一起回");
        assert_eq!(v["hand"]["writing"], true);
        // 老師寫出字了，他插話：停在那裡
        let no = v["handNo"].clone();
        let v = ask("三").unwrap();
        assert_ne!(v["handNo"], no);
        let id = v["cut"].as_i64().unwrap();
        assert_eq!(asks(&v, "words")[2], "因為（被你打斷）");
        interrupt(id);
        assert!(lock(&log).iter().any(|l| l.contains("interrupt")));
        // 換他說，老師還沒寫字：沒有要打斷的，在念的不念了
        let c = cut(-1, 0).unwrap();
        assert!(c["cut"].is_null() && c["handNo"] != v["handNo"]);
        close();
        assert!(ask("沒在上課").is_none() && cut(-1, 0).is_none());
        set_token(&site, None).unwrap();
    }

    /// 排著的兩題都沒送成：兩句都留著給「再送一次」；念的每一句對得到回答的哪裡
    #[test]
    fn 舉手_沒送成兩句都留著_念的對得到回答() {
        let _g = test_global();
        let (site, _) = server("500 Oops");
        set_token(&site, Some("a".into())).unwrap();
        load("fin");
        ask("一").unwrap();
        ask("二").unwrap();
        hand();
        let v = hand();
        assert_eq!(v["hand"]["retry"], "一\n二");
        assert_eq!(v["hand"]["asking"], false);
        assert!(v["handIn"].is_null(), "沒有一直重送");
        close();
        set_token(&site, None).unwrap();

        let (site, _) = server("200 OK");
        set_token(&site, Some("a".into())).unwrap();
        load("fin");
        ask("一").unwrap();
        hand();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let v = hand();
        assert_eq!(
            (&v["handAsk"], &v["handSpots"]),
            (&json!(5), &json!([[0, 9]]))
        );
        close();
        set_token(&site, None).unwrap();
    }

    #[test]
    fn 登出換帳號_還沒送的不寫到新帳號_同一把金鑰重設不清() {
        let _g = test_global();
        let (site, log) = server("200 OK");
        set_token(&site, Some("a".into())).unwrap();
        load("fin");
        act("go", 3);
        act("pick", 1);
        set_token(&site, Some("a".into())).unwrap(); // Activity 重建
        assert_eq!(view().unwrap()["at"], 3);
        set_token(&site, Some("b".into())).unwrap();
        assert!(view().is_none() && act("go", 1).is_none());
        assert_eq!(
            (sync(true), finish(), close()),
            (json!({}), json!({}), json!({}))
        );
        assert!(lock(&log).is_empty());

        load("fin");
        act("go", 5);
        let no = lock(&SEAT).as_ref().unwrap().no;
        crate::sign_out();
        // 送到一半登出：回來時對不上，什麼都不寫回，也不再登出一次
        assert!(settle(no, Err::<(), _>(ApiError::Unauthorized), |_, ()| ()).is_none());
        assert!(view().is_none());
        assert!(!lock(&log).iter().any(|l| l.contains("/tutor/")));

        set_token(&site, Some("c".into())).unwrap();
        load("fin");
        act("go", 5);
        finish();
        assert_eq!(view().unwrap()["again"], seat::FINISH_RETRY_MS); // 還在批改
        close();
        let log = lock(&log).clone();
        assert!(
            view().is_none() && log.iter().any(|l| l.starts_with("c PUT")),
            "{log:?}"
        );
        set_token(&site, None).unwrap();
    }
}
