//! 影音（第 3 步，Android）：清單、開一集、存播放位置、循環。規則都在 nook_core::media（跟桌面同一份），
//! Kotlin 的 PlayerService（Media3）播聲音、每秒報一次位置，NookActivity 畫清單和逐字稿。
//! 正在播的那集放在 Rust（PLAY），服務和畫面共用；Activity 被收掉再開也拿得回來（mediaNow）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use jni::objects::{JClass, JIntArray, JString};
use jni::sys::{jboolean, jbyteArray, jdouble, jint, jlong, jstring};
use jni::JNIEnv;
use nook_core::api::{ApiError, Client};
use nook_core::asked;
use nook_core::items::{Item, Pick};
use nook_core::media::{
    self, Asset, ClozeLevel, Cue, Illustration, Lesson, Loop, Playback, Saver, Sentence, Shadow,
    Term,
};
use nook_draw::stats::{CalendarHeat, Colors, DailyBars};
use qt_chart::render::svg::{svg, Layer};
use qt_chart::render::Prim;
use serde_json::{json, Value};

use crate::{api, api_err, call, fail, guard, now_ms, raster, string, text};

static PLAY: Mutex<Option<Playing>> = Mutex::new(None);

/// 跟讀開著（畫面的「跟讀」鈕；聽寫時畫面會關掉）。換集留著，所以不放在 Playing
static SHADOW: AtomicBool = AtomicBool::new(false);

/// 正在播的那集
struct Playing {
    vid: String,
    /// mediaOpen 回給畫面的那份（Activity 重開時 mediaNow 再給一次）
    view: Value,
    cues: Vec<Cue>,
    saver: Saver,
    playing: bool,
    lp: Loop,
    /// 跟讀記的上次位置（念過句尾才停）
    shadow: Shadow,
    /// 聽力教材每個詞的單字圖（過了 safe_svg 的 svg），[`figure`] 畫成 PNG
    figs: Vec<Option<Illustration>>,
    /// 聽力教材的單字和重點句（[`Lesson::seen`]），教材開著時給 Natasha 看；沒有教材是空的
    seen: Vec<String>,
    /// 存進單字庫要的（#1276）：聲音網址照後端給的，聽力教材的詞
    audio: Option<String>,
    terms: Vec<Term>,
}

fn play() -> MutexGuard<'static, Option<Playing>> {
    PLAY.lock().unwrap_or_else(|e| e.into_inner())
}

fn secs(ms: i64) -> f64 {
    ms as f64 / 1000.
}

fn dur(ms: i64) -> Option<f64> {
    (ms > 0).then(|| secs(ms))
}

/// 清單：`{"items":[{"id","title","sub","frac","source","category","date",
/// "badge":wiki 徽章|null,"step":排隊、整理中做到哪那句|null,"page":整理好的 wiki 頁|null,"web":原網頁|null,"can":能不能排進 wiki,
/// "label":來源名,"dur":長度 m:ss|null,"thumb":封面網址|null（交給 [`thumb`] 拿；同一張出現 3 次以上的預設圖不給，同網頁）}],"resume":第幾筆|null,
/// "busy":有集在整理中（畫面隔一陣子重拿）,"suggest":[{"id","name"}] 選集員挑的,"picks":[{"i":第幾筆,"reason","page":wiki 頁|null}] 選集員推薦的,"sources":[{"key","label","n"}],"heard":[聽過的是第幾筆，最近的在前],"cats":{來源:[分類]}}`（sub 是「來源 · 長度 · 聽到 x%」，date 是 MM/DD；
/// sources、cats 是 nook_core::media::sources／categories，畫面照 media::pick 篩；key 是 media::HEARD 時看 heard）
pub fn list() -> Value {
    match api() {
        Ok(a) => list_of(&a),
        Err(e) => api_err(e),
    }
}

pub(crate) fn list_of(api: &Client) -> Value {
    // 四支同時拿：連線慢的時候才不會等四倍
    let (all, played, suggest, picks) = std::thread::scope(|s| {
        let played = s.spawn(|| api.media_playbacks());
        let suggest = s.spawn(|| api.media_suggestions());
        let picks = s.spawn(|| api.picks());
        (
            api.media_list(),
            played.join().unwrap(),
            suggest.join().unwrap(),
            picks.join().unwrap(),
        )
    });
    let all = match all {
        Ok(l) => l,
        Err(e) => return api_err(e),
    };
    // 其他三支拿不到不擋清單
    let played = played.unwrap_or_default();
    let suggest = suggest.unwrap_or_default();
    let picks = picks.unwrap_or_default();
    let resume = media::last_played(&all, &played).map(|a| a.video_id.clone());
    let resume = resume.and_then(|v| all.iter().position(|a| a.video_id == v));
    let sources = media::sources(&all, &played);
    let heard: Vec<usize> = (media::heard(&all, &played).iter())
        .filter_map(|h| all.iter().position(|a| a.video_id == h.video_id))
        .collect();
    let cats: serde_json::Map<String, Value> = sources
        .iter()
        .map(|(k, _, _)| (k.clone(), json!(media::categories(&all, Some(k)))))
        .collect();
    json!({
        "items": items(&all, &played),
        "resume": resume,
        "busy": media::wiki_busy(&all),
        "suggest": suggest.iter().map(|s| json!({ "id": s.id, "name": s.name })).collect::<Vec<_>>(),
        "picks": picked(&all, &picks),
        "sources": sources.iter().map(|(k, l, n)| json!({ "key": k, "label": l, "n": n })).collect::<Vec<_>>(),
        "heard": heard,
        "cats": cats,
    })
}

/// 選集員推薦的前 4 集；清單裡已經沒有的那集開不了，不放
fn picked(all: &[Asset], picks: &[Item<Pick>]) -> Vec<Value> {
    (picks.iter())
        .filter_map(|p| {
            let i = all.iter().position(|a| a.video_id == p.data.video_id)?;
            let page = Some(&p.data.page).filter(|s| !s.is_empty());
            Some(json!({ "i": i, "reason": p.data.reason, "page": page }))
        })
        .take(4)
        .collect()
}

fn items(all: &[Asset], played: &HashMap<String, Playback>) -> Vec<Value> {
    let dup = media::dup_thumbs(all);
    all.iter()
        .map(|a| {
            let frac = media::fraction(a, played.get(&a.video_id));
            let dur = a.duration.map(|d| media::clock(d * 1000));
            let mut sub = vec![a.source_label().to_owned()];
            sub.extend(dur.clone());
            sub.extend(
                frac.filter(|f| *f > 0.)
                    .map(|f| format!("聽到 {:.0}%", f * 100.)),
            );
            json!({
                "id": a.video_id, "title": a.title, "sub": sub.join(" · "), "frac": frac,
                "source": a.source, "category": a.category,
                "date": a.upload_date.as_deref().and_then(media::date_short),
                "badge": media::wiki_badge(a), "step": media::wiki_step(a), "routed": media::wiki_routed(a), "page": a.wiki_page(), "web": a.webpage(), "can": a.can_ingest(),
                "label": a.source_label(), "dur": dur,
                "thumb": a.thumbnail_url.as_deref().filter(|u| !dup.contains(u)),
            })
        })
        .collect()
}

/// 封面（外站，只拿 https、不帶金鑰、有大小上限，見 nook-core 的 media_thumb）；只回點陣圖，其他是 None
pub fn thumb(url: &str) -> Option<Vec<u8>> {
    api().ok()?.media_thumb(url).ok().filter(|b| raster(b))
}

/// 整理進 Wiki 的名單（video 是影音那份，不然是書那份）：[`nook_core::wiki_queue::Queue`] 的
/// `{"line","running","waiting","finished"}`，加 `"poll"`：開著時幾毫秒後再拿一次
fn queue(video: bool) -> Value {
    match api().and_then(|a| a.wiki_queue(video)) {
        Ok(q) => {
            let mut v = json!(q);
            v["poll"] = json!(q.poll_ms());
            v
        }
        Err(e) => api_err(e),
    }
}

/// wiki 的四個動作：start／cancel（id 是建議的編號）、unqueue（名單上取消還沒開始的，id 是佇列編號）、ingest（id 是 video_id）。
/// None 或 `{"error","login"}`
pub fn wiki(what: &str, id: &str) -> Option<Value> {
    let api = match api() {
        Ok(a) => a,
        Err(e) => return Some(api_err(e)),
    };
    let r = match (what, id.parse()) {
        ("ingest", _) => api.ingest_video(id),
        ("start" | "cancel", Ok(n)) => api.answer_suggestion(n, what == "start"),
        ("unqueue", Ok(n)) => api.wiki_cancel(n),
        _ => return Some(fail("不認得的動作")),
    };
    let say = if what == "unqueue" {
        nook_core::wiki_queue::cancel_error
    } else {
        media::act_error
    };
    r.err().map(|e| {
        json!({
            "error": say(&e), "login": matches!(e, ApiError::Unauthorized),
        })
    })
}

/// 開一集（前一集先存）：`{"id","title","source","url","web","start","dur","subs":後端說有字幕,"explain":「講解這句」送的話,
/// "cues":[[開始 ms,長度 ms,文字,廣告,中譯|null,[[字從哪,到哪,幾時念 ms,第幾個重點詞|-1]]]],
/// "terms":[[重點詞,詞性,中文]]|null（拿不到就什麼都不說）,"paged":整理進 wiki 了,"page":這集自己的 wiki 頁|null,"study":聽力教材（[`study`]）|null}`
/// （位置是 Kotlin 字串的，UTF-16）；
/// start 是要從哪裡播（ms，上次的位置，離結尾 5 秒內從頭）
pub fn open(vid: &str) -> Value {
    let _ = stop(None);
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    // 中譯、重點詞另外要（同桌面），三個一起拿；拿不到就當沒有
    let (one, zh, lesson) = std::thread::scope(|s| {
        let zh = s.spawn(|| api.media_zh(vid).unwrap_or_default());
        let lesson = s.spawn(|| api.lesson_page(vid).ok());
        (
            api.media_one(vid),
            zh.join().unwrap_or_default(),
            lesson.join().unwrap_or_default(),
        )
    });
    let a = match one {
        Ok(Some(a)) => a,
        Ok(None) => return fail("這集已經不在了"),
        Err(e) => return api_err(e),
    };
    let Some(url) = a.audio_url.as_deref().and_then(|u| api.media_url(u)) else {
        return fail("這集沒有能播的音檔");
    };
    let total = a.duration.map(|d| d as f64);
    // 拿不到上次的位置就從頭播（不擋）
    let start = api
        .playback(vid)
        .map_or(0., |p| media::resume_at(&p, total));
    let cues = a.cues.clone().unwrap_or_default();
    let view = json!({
        "id": a.video_id, "title": a.title, "source": a.source_label(), "url": url,
        "start": (start * 1000.) as i64, "dur": a.duration.map(|d| d * 1000),
        "web": a.webpage(), "subs": a.has_subtitle, "explain": media::EXPLAIN_ASK,
        "cues": cues.iter().enumerate().map(|(i, c)| json!([c.start_ms, c.dur_ms, c.text, c.is_ad, zh.get(i).map(|z| &z.text), words(c, lesson.as_ref())])).collect::<Vec<_>>(),
        "terms": lesson.as_ref().map(|l| l.vocab.iter().map(|t| json!([t.word, t.pos, t.zh])).collect::<Vec<_>>()),
        "paged": lesson.as_ref().is_some_and(|l| l.path.is_some()),
        "page": lesson.as_ref().and_then(|l| l.path.as_deref()),
        "study": lesson.as_ref().filter(|l| l.path.is_some()).map(study),
    });
    *play() = Some(Playing {
        vid: vid.to_owned(),
        view: view.clone(),
        cues,
        saver: Saver::new(now_ms(), start),
        playing: false,
        lp: Loop::Off,
        shadow: Shadow::default(),
        seen: (lesson.as_ref().filter(|l| l.path.is_some())).map_or_else(Vec::new, Lesson::seen),
        figs: lesson.as_ref().map_or_else(Vec::new, |l| {
            l.vocab.iter().map(|t| t.illustration.clone()).collect()
        }),
        audio: a.audio_url,
        terms: lesson.map_or_else(Vec::new, |l| l.vocab),
    });
    view
}

/// 開著的那集第 `i` 句（字幕小卡用）：哪一集、那句、中譯；廣告句不給
pub(crate) fn cue_of(i: usize) -> Option<(String, Cue, Option<String>)> {
    let g = play();
    let p = g.as_ref()?;
    let c = p.cues.get(i).filter(|c| !c.is_ad)?;
    let zh = p.view["cues"][i][4].as_str().map(str::to_owned);
    Some((p.vid.clone(), c.clone(), zh))
}

/// 開著的那集裡有哪些存過的字：（單字的編號，這集出現在幾句，現在第 `cur` 句的話下一次在第幾毫秒）
pub(crate) fn saved_in(
    words: &nook_core::words::text::Known,
    cur: Option<usize>,
) -> Vec<(i64, usize, i64)> {
    let g = play();
    let Some(p) = g.as_ref() else {
        return Vec::new();
    };
    (words.lines(&p.cues).into_iter())
        .map(|(id, at)| {
            let next = nook_core::words::text::next_line(&at, cur);
            (id, at.len(), p.cues[next].start_ms)
        })
        .collect()
}

/// 開著的那集的名字、聲音（存單字時一起記，後端回的之前先用）；開著的不是 vid 是 None
pub(crate) fn from_of(vid: &str) -> (Option<String>, Option<String>) {
    let g = play();
    (g.as_ref().filter(|p| p.vid == vid)).map_or((None, None), |p| {
        (p.view["title"].as_str().map(str::to_owned), p.audio.clone())
    })
}

/// 聽力教材的第 `i` 個詞
pub(crate) fn term_of(i: usize) -> Option<(String, Term)> {
    let g = play();
    let p = g.as_ref()?;
    Some((p.vid.clone(), p.terms.get(i)?.clone()))
}

/// 一句：`{"en","zh"|null,"at":點了跳到哪 ms|null,"to":念到哪 ms|null（播到 at..to 之間標亮）,"notes":[條列]}`
fn sentence(s: &Sentence) -> Value {
    json!({ "en": s.en, "zh": s.zh.as_deref().filter(|z| !z.is_empty()), "at": s.start_ms(), "to": s.end_ms(), "notes": s.notes })
}

/// 聽力教材（順序照聽力頁，Kotlin 照著畫）：`{"summary","vocab":[{"word","pos","zh","ex":句|null,"say":聽發音連結（wikiAudio 播）|null,
/// "fig":有單字圖（mediaFigure 拿）,"ai":那張是方的 AI 貼圖,"cap":圖說|null}],"keys":[句],"grammar":[{"title","body":純文字}],
/// "talk":[討論引子，「問你」那句在最前],"ask":有「問你」}`
fn study(l: &Lesson) -> Value {
    let ask = l.discussion_ask.as_deref().filter(|a| !a.trim().is_empty());
    json!({
        "summary": l.summary.as_deref().unwrap_or("").trim(),
        "vocab": l.vocab.iter().map(|t| {
            let ill = t.illustration.as_ref();
            json!({
                "word": t.word, "pos": t.pos, "zh": t.zh, "ex": t.example.as_ref().map(sentence), "say": t.sound(),
                "fig": ill.is_some_and(|i| i.svg.is_some() || i.image.is_some()),
                "ai": ill.is_some_and(|i| i.svg.is_none() && i.image.is_some()),
                "cap": ill.and_then(|i| i.cap()),
            })
        }).collect::<Vec<_>>(),
        "keys": l.key_sentences.iter().map(sentence).collect::<Vec<_>>(),
        "grammar": l.grammar.iter().map(|g| json!({ "title": g.title, "body": nook_core::wiki::plain(&g.body) })).collect::<Vec<_>>(),
        "talk": ask.into_iter().chain(l.discussion.iter().map(String::as_str)).collect::<Vec<_>>(),
        "ask": ask.is_some(),
    })
}

/// 正在播的那集第 i 個詞的單字圖：svg 等比放進 w×h 像素的 PNG，貼圖拿後端那張原樣給（會連網、畫圖要時間，不要在 UI 執行緒叫）
fn figure(i: usize, w: u32, h: u32) -> Option<Vec<u8>> {
    let ill = play().as_ref()?.figs.get(i)?.clone()?;
    let Some(svg) = ill.svg else {
        return api()
            .ok()?
            .lesson_paint(&ill.image?)
            .ok()
            .filter(|b| raster(b));
    };
    // 壞的圖讓 resvg panic 時當成畫不出來（同黑板的圖）
    std::panic::catch_unwind(|| crate::lesson::raster(&svg, w, h))
        .ok()
        .flatten()
}

/// 第 b 個 byte 在 Kotlin 字串（UTF-16）的第幾個
pub(crate) fn u16_at(s: &str, b: usize) -> usize {
    s[..b].encode_utf16().count()
}

/// 一句拆成字（逐字變色、重點詞標色用）；廣告句不標重點詞（同桌面）
fn words(c: &Cue, lesson: Option<&Lesson>) -> Vec<Value> {
    let terms = lesson
        .filter(|_| !c.is_ad)
        .map_or(&[][..], |l| l.vocab.as_slice());
    media::split_cue(c, terms)
        .iter()
        .map(|w| {
            json!([
                u16_at(&c.text, w.range.start),
                u16_at(&c.text, w.range.end),
                w.start_ms.ceil() as i64,
                w.term.map_or(-1, |t| t as i64),
            ])
        })
        .collect()
}

/// 聽寫的第 i 句（-1 是從頭：第一句不是廣告的）：`{"i","hint":簡單模式的提示,"next":下一句|null}`
pub fn dict(i: i32) -> Value {
    let g = play();
    let cues = g.as_ref().map_or(&[][..], |p| p.cues.as_slice());
    let i = usize::try_from(i).unwrap_or_else(|_| media::first_playable(cues));
    match cues.get(i) {
        Some(c) => {
            json!({ "i": i, "hint": media::hint(&c.text), "next": media::next_playable(cues, i) })
        }
        None => fail("沒有這一句"),
    }
}

/// 聽寫對答案：`[[正確句子的字,對不對]]`
pub fn dict_diff(i: i32, input: &str) -> Value {
    let g = play();
    let c = g
        .as_ref()
        .zip(usize::try_from(i).ok())
        .and_then(|(p, i)| p.cues.get(i));
    json!(c.map_or_else(Vec::new, |c| media::diff_words(input, &c.text)))
}

/// 填空：每句挖掉哪幾段 `[[[從哪,到哪]]]`（UTF-16）；level 是 easy／medium／hard，廣告句不挖
pub fn cloze(level: &str) -> Value {
    let level = match level {
        "easy" => ClozeLevel::Easy,
        "hard" => ClozeLevel::Hard,
        _ => ClozeLevel::Medium,
    };
    let g = play();
    let cues = g.as_ref().map_or(&[][..], |p| p.cues.as_slice());
    json!(cues
        .iter()
        .map(|c| match c.is_ad {
            true => Vec::new(),
            false => blanks(&c.text, level),
        })
        .collect::<Vec<_>>())
}

fn blanks(text: &str, level: ClozeLevel) -> Vec<[usize; 2]> {
    let words: Vec<&str> = text.split_whitespace().collect();
    media::cloze_blanks(text, level)
        .into_iter()
        .map(|k| {
            let from = words[k].as_ptr() as usize - text.as_ptr() as usize;
            [u16_at(text, from), u16_at(text, from + words[k].len())]
        })
        .collect()
}

/// 正在播的那集（mediaOpen 回的那份），沒有是 None
pub fn now() -> Option<Value> {
    play().as_ref().map(|p| p.view.clone())
}

/// 簽好的音檔網址過期、斷線時重拿：`{"url"}`
pub fn url() -> Value {
    let Some(vid) = play().as_ref().map(|p| p.vid.clone()) else {
        return fail("沒有在播");
    };
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    match api.media_one(&vid) {
        Ok(Some(a)) => match a.audio_url.as_deref().and_then(|u| api.media_url(u)) {
            Some(u) => json!({ "url": u }),
            None => fail("這集沒有能播的音檔"),
        },
        Ok(None) => fail("這集已經不在了"),
        Err(e) => api_err(e),
    }
}

/// 播放器報一次位置（服務每秒、開始和停下時）：到時間了、或剛停下就存。錯誤或 None
pub fn tick(ms: i64, dur_ms: i64, playing: bool) -> Option<Value> {
    let (vid, save) = {
        let mut g = play();
        let p = g.as_mut()?;
        let (now, pos, d) = (now_ms(), secs(ms), dur(dur_ms));
        let save = if p.playing && !playing {
            p.saver.flush(now, pos, d)
        } else {
            p.saver.tick(now, pos, d, playing)
        };
        p.playing = playing;
        (p.vid.clone(), save?)
    };
    let r = api().and_then(|a| a.save_playback(&vid, &save));
    r.err().map(api_err)
}

/// 不播了（回清單、換集、登出）：`at` 有給（位置 ms、長度 ms）就先存。錯誤或 None
pub fn stop(at: Option<(i64, i64)>) -> Option<Value> {
    let mut p = play().take()?;
    let (ms, dur_ms) = at?;
    let save = p.saver.flush(now_ms(), secs(ms), dur(dur_ms))?;
    let r = api().and_then(|a| a.save_playback(&p.vid, &save));
    r.err().map(api_err)
}

/// 給 Natasha 的「這句」：vid 那集在 ms 正在念（或剛念完）的字幕
pub(crate) fn line(vid: &str, ms: i64) -> Option<String> {
    let g = play();
    let p = g.as_ref().filter(|p| p.vid == vid)?;
    media::line_at(&p.cues, ms).map(str::to_owned)
}

/// 開著的那集的標題（「在聊：…」用）；開著的不是 vid 是 None
pub(crate) fn title_of(vid: &str) -> Option<String> {
    let g = play();
    let p = g.as_ref().filter(|p| p.vid == vid)?;
    p.view["title"].as_str().map(str::to_owned)
}

/// 給 Natasha 的 visible：vid 那集的聽力教材
pub(crate) fn lesson_seen(vid: &str) -> Vec<String> {
    let g = play();
    g.as_ref()
        .filter(|p| p.vid == vid)
        .map_or_else(Vec::new, |p| p.seen.clone())
}

/// 正在念第幾句（-1 是沒人講話）
pub fn cue(ms: i64) -> i32 {
    play()
        .as_ref()
        .and_then(|p| media::cue_at(&p.cues, ms))
        .map_or(-1, |i| i as i32)
}

/// 上一句／下一句（forward）的開頭 ms，同桌面 ←→；沒有逐字稿是 -1（畫面改跳 5 秒）
pub fn step(ms: i64, forward: bool) -> i64 {
    play()
        .as_mut()
        .and_then(|p| {
            p.shadow.seeked();
            media::cue_step(&p.cues, ms, forward)
        })
        .unwrap_or(-1)
}

/// 重聽：正在念（或剛念完）那句的開頭 ms，同桌面 R；沒有是 -1
pub fn replay(ms: i64) -> i64 {
    play()
        .as_mut()
        .and_then(|p| {
            p.shadow.seeked();
            media::cue_replay(&p.cues, ms)
        })
        .unwrap_or(-1)
}

/// 循環到尾巴要跳回哪（ms），-1 是不用跳
pub fn back(ms: i64) -> i64 {
    play()
        .as_ref()
        .and_then(|p| p.lp.back(&p.cues, ms))
        .unwrap_or(-1)
}

/// 跟讀開關（每句念完自動停，同桌面 P）；畫面在聽寫時傳 false
pub fn set_shadow(on: bool) {
    SHADOW.store(on, Ordering::Relaxed);
    if let Some(p) = play().as_mut() {
        p.shadow.seeked();
    }
}

/// 播放器跳了位置（服務的 onPositionDiscontinuity，所有 seek 都經過）：跟讀下一次回報重新算
pub fn seeked() {
    if let Some(p) = play().as_mut() {
        p.shadow.seeked();
    }
}

/// 播放服務每 50ms 報一次位置（播放中）：跟讀開著、剛念完一句回 true，服務就暫停
pub fn shadow(ms: i64) -> bool {
    let mut g = play();
    let Some(p) = g.as_mut() else {
        return false;
    };
    p.shadow.tick(&p.cues, p.lp, ms) && SHADOW.load(Ordering::Relaxed)
}

/// 按循環鈕：key 是 l（單句）、a、b、off。回 `{"cue","a","ab","text"}`：哪幾顆鈕亮、說明（沒在循環是 null）
pub fn set_loop(key: &str, ms: i64) -> Value {
    let mut g = play();
    let Some(p) = g.as_mut() else {
        return fail("沒有在播");
    };
    p.lp = match key {
        "l" => match media::cue_at(&p.cues, ms) {
            Some(i) if p.lp != Loop::Cue(i) => Loop::Cue(i),
            _ => Loop::Off,
        },
        "a" => Loop::A(ms),
        "b" => p.lp.mark_b(ms),
        _ => Loop::Off,
    };
    loop_view(p.lp)
}

/// 點了一句：單句循環中就改循環這句
pub fn pick(i: i32) {
    if let Some(p) = play().as_mut().filter(|p| matches!(p.lp, Loop::Cue(_))) {
        if let Some(i) = usize::try_from(i).ok().filter(|i| *i < p.cues.len()) {
            p.lp = Loop::Cue(i);
        }
    }
}

fn loop_view(lp: Loop) -> Value {
    let text = match lp {
        Loop::Off => None,
        Loop::Cue(_) => Some("單句循環中".to_owned()),
        Loop::A(a) => Some(format!("A {}，按 B 定終點", media::clock(a))),
        Loop::Ab(a, b) => Some(format!("A-B 循環 {}–{}", media::clock(a), media::clock(b))),
    };
    json!({
        "cue": matches!(lp, Loop::Cue(_)),
        "a": matches!(lp, Loop::A(_) | Loop::Ab(..)),
        "ab": matches!(lp, Loop::Ab(..)),
        "text": text,
    })
}

/// 開著的這集問過 Natasha 的句子（規則同桌面，nook_core::asked）：
/// `{"vid","on":[[第幾句,[{"id","when":"12/26 00:19","head":框裡那則的標題（含時間，asked::head）,"said","answer":她的回答|null,"replied":有回,
/// 有圖的多 "fig"、"key"…（同對話串，照 key 跟 natashaFigure 拿）}]]]}`，
/// 每句的問答舊的在前；沒開著一集或拿不到回 `{"vid":null,"on":[]}`（畫面就不畫記號，不擋播放）
pub fn asked() -> Value {
    let none = json!({ "vid": null, "on": [] });
    let Some(vid) = play().as_ref().map(|p| p.vid.clone()) else {
        return none;
    };
    // 網路在鎖外面拿：跟每秒的 mediaTick 不搶
    let Ok((marks, api)) = api().and_then(|a| Ok((a.asked_media(&vid)?, a))) else {
        return none;
    };
    crate::natasha::keep(&api, marks.iter().filter_map(|m| m.figure.as_ref()));
    let g = play();
    let Some(p) = g.as_ref().filter(|p| p.vid == vid) else {
        return none;
    };
    let on = asked::on_cues(&p.cues, &marks).into_iter().map(|(i, ms)| {
        let line = p.cues.get(i).map_or("", |c| c.text.as_str());
        let rows = ms.iter().map(|&k| {
            let m = &marks[k];
            let row = json!({ "id": m.id, "when": m.when(), "head": asked::head(m, line), "said": m.said,
                    "answer": m.answer, "replied": m.reply.is_some() });
            crate::lesson::with_fig(row, m.figure.as_ref())
        });
        json!([i, rows.collect::<Vec<_>>()])
    });
    json!({ "vid": vid, "on": on.collect::<Vec<_>>() })
}

/// 測試用：開著一集
#[cfg(test)]
pub(crate) fn test_play(vid: &str, view: Value, cues: Vec<Cue>) {
    *play() = Some(Playing {
        vid: vid.into(),
        view,
        cues,
        saver: Saver::new(0, 0.),
        playing: false,
        lp: Loop::Off,
        shadow: Shadow::default(),
        seen: Vec::new(),
        figs: Vec::new(),
        audio: None,
        terms: Vec::new(),
    });
}

/// 登出、金鑰失效：忘掉正在播的（不存）
pub fn forget() {
    *play() = None;
}

// ---- JNI ----

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaAsked<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(asked())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaList<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(list())))
}

/// 影音封面的 byte；拿不到、不是點陣圖回 null
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaThumb<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    url: JString<'l>,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        match thumb(&string(env, &url)?) {
            Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
            None => Ok(std::ptr::null_mut()),
        }
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_wikiQueue<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    video: jboolean,
) -> jstring {
    call(env, |_| Ok(text(queue(video != 0))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaWiki<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    id: JString<'l>,
) -> jstring {
    call(env, |env| {
        Ok(wiki(&string(env, &what)?, &string(env, &id)?).and_then(text))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaOpen<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    vid: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(open(&string(env, &vid)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaFigure<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    i: jint,
    w: jint,
    h: jint,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let u = |x: jint| u32::try_from(x).unwrap_or(0);
        Ok(match figure(u(i) as usize, u(w), u(h)) {
            Some(b) => env.byte_array_from_slice(&b)?.into_raw(),
            None => std::ptr::null_mut(),
        })
    })
}

/// 影音「統計」（欄位見 NativeNook.java）；日期和時間的字跟桌面同一份
fn daily() -> Value {
    let days = match api().and_then(|a| a.media_daily()) {
        Ok(d) => d,
        Err(e) => return api_err(e),
    };
    let rows = days.iter().filter_map(|d| {
        let (label, time) = nook_core::media::listened_line(&days, Some(&d.day))?;
        Some(json!({ "day": d.day, "seconds": d.seconds, "label": label, "time": time }))
    });
    json!({ "days": rows.collect::<Vec<_>>(), "since": nook_core::media::LISTENED_SINCE,
        "seen": nook_core::media::listened_days(&days) })
}

/// 統計的圖（nook-draw 的長條、年曆）：`days` 是 [`daily`] 回的那串；`year` 是年曆，不是就是近 30 天長條
struct Chart {
    bars: DailyBars,
    heat: CalendarHeat,
    year: bool,
}

impl Chart {
    fn read(days: &str, year: bool) -> Option<Self> {
        let rows: Vec<Value> = serde_json::from_str(days).ok()?;
        let all: Vec<(String, f64)> = rows
            .iter()
            .filter_map(|r| Some((r["day"].as_str()?.to_string(), r["seconds"].as_f64()?)))
            .collect();
        let today = all.last()?.0.clone();
        Some(Self {
            bars: DailyBars {
                days: all[all.len().saturating_sub(30)..].to_vec(),
            },
            heat: CalendarHeat {
                days: all,
                today,
                since: Some(nook_core::media::LISTENED_SINCE_DAY.into()),
            },
            year,
        })
    }

    fn prims(&self, w: f64, h: f64, c: &Colors, picked: Option<&str>) -> Vec<Prim> {
        // 沒點過就框今天
        let picked = picked.unwrap_or(&self.heat.today);
        if self.year {
            self.heat.prims(w, h, c, Some(picked))
        } else {
            self.bars
                .prims_since(w, h, c, Some(picked), self.heat.since.as_deref())
        }
    }

    /// w×h（CSS 像素）畫 dpr 倍的 PNG；年曆 53 週很寬，上限放到 4096
    fn png(&self, w: f64, h: f64, dpr: f64, c: &Colors, picked: Option<&str>) -> Option<Vec<u8>> {
        if !(w >= 1.0 && h >= 1.0 && dpr > 0.0) {
            return None;
        }
        let prims = self.prims(w, h, c, picked);
        let s = svg(
            w,
            h,
            1.0,
            &format!("#{:06x}", c.bg),
            &[Layer {
                origin: (0.0, 0.0),
                clip: (0.0, 0.0, w, h),
                prims: &prims,
            }],
        );
        let (pw, ph) = ((w * dpr).round() as u32, (h * dpr).round() as u32);
        crate::lesson::raster_max(&s, pw, ph, 4096)
    }

    fn hit(&self, w: f64, h: f64, x: f64, y: f64) -> Option<String> {
        if self.year {
            self.heat.hit(w, h, x, y)
        } else {
            self.bars.hit(w, h, x, y).map(str::to_string)
        }
    }
}

/// `colors` 是畫面給的 [bg, fg, muted, line, accent]（Android 的 ARGB，只取 RGB）
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_statsPng<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    days: JString<'l>,
    year: jboolean,
    w: jdouble,
    h: jdouble,
    dpr: jdouble,
    picked: JString<'l>,
    colors: JIntArray<'l>,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let days = string(env, &days)?;
        let picked = string(env, &picked)?;
        let mut c = [0; 5];
        env.get_int_array_region(&colors, 0, &mut c)?;
        let [bg, fg, muted, line, accent] = c.map(|v| v as u32 & 0xff_ffff);
        let colors = Colors {
            bg,
            fg,
            muted,
            line,
            accent,
        };
        let picked = Some(picked.as_str()).filter(|p| !p.is_empty());
        Ok(
            match Chart::read(&days, year != 0).and_then(|c| c.png(w, h, dpr, &colors, picked)) {
                Some(b) => env.byte_array_from_slice(&b)?.into_raw(),
                None => std::ptr::null_mut(),
            },
        )
    })
}

/// 點到哪一天（YYYY-MM-DD）；沒點到是空字串
#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_statsHit<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    days: JString<'l>,
    year: jboolean,
    w: jdouble,
    h: jdouble,
    x: jdouble,
    y: jdouble,
) -> jstring {
    call(env, |env| {
        let c = Chart::read(&string(env, &days)?, year != 0);
        Ok(Some(c.and_then(|c| c.hit(w, h, x, y)).unwrap_or_default()))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaDaily<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(daily())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaNow<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(now().and_then(text)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaUrl<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(url())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaTick<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    ms: jlong,
    dur_ms: jlong,
    playing: jni::sys::jboolean,
) -> jstring {
    call(env, |_| Ok(tick(ms, dur_ms, playing != 0).and_then(text)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaStop<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    ms: jlong,
    dur_ms: jlong,
) -> jstring {
    // ms < 0：不存，只忘掉
    call(env, |_| {
        Ok(stop((ms >= 0).then_some((ms, dur_ms))).and_then(text))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaCue<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    ms: jlong,
) -> jint {
    crate::guard(&mut env, -1, |_| Ok(cue(ms)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaBack<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    ms: jlong,
) -> jlong {
    crate::guard(&mut env, -1, |_| Ok(back(ms)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaStep<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    ms: jlong,
    forward: jboolean,
) -> jlong {
    crate::guard(&mut env, -1, |_| Ok(step(ms, forward != 0)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaReplay<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    ms: jlong,
) -> jlong {
    crate::guard(&mut env, -1, |_| Ok(replay(ms)))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaShadow<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    on: jboolean,
) {
    crate::guard(&mut env, (), |_| {
        set_shadow(on != 0);
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaSeeked<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
) {
    crate::guard(&mut env, (), |_| {
        seeked();
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaShadowStop<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    ms: jlong,
) -> jboolean {
    crate::guard(&mut env, 0, |_| Ok(u8::from(shadow(ms))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaLoop<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    key: JString<'l>,
    ms: jlong,
) -> jstring {
    call(env, |env| Ok(text(set_loop(&string(env, &key)?, ms))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaPick<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    i: jint,
) {
    crate::guard(&mut env, (), |_| {
        pick(i);
        Ok(())
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaDict<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    i: jint,
) -> jstring {
    call(env, |_| Ok(text(dict(i))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaDictDiff<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    i: jint,
    input: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(dict_diff(i, &string(env, &input)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaCloze<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    level: JString<'l>,
) -> jstring {
    call(env, |env| Ok(text(cloze(&string(env, &level)?))))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_mediaClozeOk<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    answer: JString<'l>,
    word: JString<'l>,
) -> jboolean {
    crate::guard(&mut env, 0, |env| {
        Ok(media::cloze_ok(&string(env, &answer)?, &string(env, &word)?).into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 統計的圖_年曆整年不縮水_點得到最後一天() {
        let days = r#"[{"day":"2026-12-23","seconds":60},{"day":"2026-12-24","seconds":0}]"#;
        let c = Chart::read(days, true).unwrap();
        let colors = Colors {
            bg: 0xffffff,
            fg: 0,
            muted: 0x666666,
            line: 0xdddddd,
            accent: 0x8a5a2b,
        };
        let png = c.png(1070., 154., 3., &colors, None).unwrap();
        // PNG 檔頭的寬高
        let side = |i| u32::from_be_bytes(png[i..i + 4].try_into().unwrap());
        assert_eq!((side(16), side(20)), (3210, 462));
        // 2026-12-24 是星期四：最右欄第五列
        assert_eq!(
            c.hit(1070., 154., 1045., 14. + 90.).as_deref(),
            Some("2026-12-24")
        );
        assert_eq!(c.hit(1070., 154., 1045., 150.), None);
    }

    fn cues() -> Vec<Cue> {
        vec![
            Cue::from((0, 1000, "a".to_owned(), false)),
            Cue::from((1000, 1000, "b".to_owned(), true)),
        ]
    }

    #[test]
    fn 卡片的封面_重複的預設圖不給() {
        let one = |id: &str, thumb: Option<&str>| -> Asset {
            serde_json::from_value(json!({
                "id": 1, "video_id": id, "title": id, "source": "voa", "source_name": "VOA",
                "duration": 754, "thumbnail_url": thumb,
            }))
            .unwrap()
        };
        let same = Some("https://e.com/default.jpg");
        let all = [
            one("a", Some("https://e.com/a.jpg")),
            one("b", same),
            one("c", same),
            one("d", same),
            one("e", None),
        ];
        let picks: Vec<Item<Pick>> = serde_json::from_value(json!([
            {"id": 2, "data": {"video_id": "沒這集"}},
            {"id": 1, "data": {"video_id": "b", "reason": "講得清楚"}},
        ]))
        .unwrap();
        assert_eq!(
            picked(&all, &picks),
            [json!({"i": 1, "reason": "講得清楚", "page": null})]
        );
        let got = items(&all, &HashMap::new());
        assert_eq!(got[0]["thumb"], "https://e.com/a.jpg");
        assert!(got[1..].iter().all(|v| v["thumb"].is_null()));
        assert_eq!(
            (&got[4]["label"], &got[4]["dur"]),
            (&json!("VOA"), &json!("12:34"))
        );
        assert!(raster(&[0xff, 0xd8, 0xff, 0xe0]) && !raster(b"<svg xmlns=") && !raster(b""));
    }

    #[test]
    fn 循環和正在念的句子() {
        let _g = crate::test_global();
        *play() = Some(Playing {
            vid: "v".into(),
            view: json!({}),
            cues: cues(),
            saver: Saver::new(0, 0.),
            playing: false,
            lp: Loop::Off,
            shadow: Shadow::default(),
            seen: Vec::new(),
            figs: Vec::new(),
            audio: None,
            terms: Vec::new(),
        });
        assert_eq!(cue(1500), 1);
        assert_eq!(cue(2500), -1);
        // 給 Natasha 的那句：換了集就不帶
        assert_eq!(line("v", 2500).as_deref(), Some("b"));
        assert_eq!(line("別集", 1500), None);
        // 跳句、重聽（同桌面 ←→、R）
        assert_eq!(
            (step(1500, true), step(1500, false), step(500, false)),
            (1000, 0, 0)
        );
        assert_eq!((replay(1500), replay(2500)), (1000, 1000));
        assert_eq!(back(1999), -1);
        let v = set_loop("l", 1500);
        assert_eq!(
            (v["cue"].as_bool(), v["a"].as_bool()),
            (Some(true), Some(false))
        );
        assert_eq!(back(2000), 1000);
        pick(0);
        assert_eq!(back(1000), 0);
        pick(9); // 超出範圍不動
        assert_eq!(back(1000), 0);
        assert_eq!(set_loop("l", 500)["cue"], false); // 同一句再按一次是關
        set_loop("a", 200);
        assert_eq!(back(5000), -1); // 只有 A 不循環
        let v = set_loop("b", 1200);
        assert_eq!(v["ab"], true);
        assert_eq!(v["text"], "A-B 循環 0:00–0:01");
        assert_eq!(back(1200), 200);
        set_loop("off", 0);
        assert_eq!(back(5000), -1);
        // 不給位置：只忘掉
        assert!(stop(None).is_none());
        assert!(now().is_none());
        assert_eq!(cue(500), -1);
        assert_eq!((step(500, true), replay(500)), (-1, -1));
        assert!(tick(1, 1, true).is_none());
    }
    // mutation：圖沒記進去（natasha::keep）→ 有 key 卻拿不到圖
    #[test]
    fn 問過的句子帶圖_照_key_拿得到() {
        use std::io::{Read, Write};
        let _g = crate::test_global();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 2"><rect width="4" height="2"/></svg>"#;
        let body = json!({"marks": [
            {"id": 1, "said": "走勢", "reply": 2, "answer": "看圖", "position_ms": 500,
             "figure": {"tool": "kline", "svg": svg, "what": "日 K"}},
            {"id": 3, "said": "沒圖", "reply": 4, "answer": "字", "position_ms": 500},
            {"id": 5, "said": "壞的", "reply": 6, "answer": "字", "position_ms": 1500,
             "figure": {"tool": "grid", "svg": "<svg onload=\"x\"/>"}},
        ]})
        .to_string();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let _ = s.read(&mut [0; 8192]);
            let n = body.len();
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n{body}"
            );
        });
        crate::set_token(&site, Some("a".into())).unwrap();
        *play() = Some(Playing {
            vid: "v".into(),
            view: json!({}),
            cues: cues(),
            saver: Saver::new(0, 0.),
            playing: false,
            lp: Loop::Off,
            shadow: Shadow::default(),
            seen: Vec::new(),
            figs: Vec::new(),
            audio: None,
            terms: Vec::new(),
        });
        let v = asked();
        let (a, b) = (&v["on"][0][1], &v["on"][1][1]);
        assert_eq!(
            [&a[0]["fig"], &a[1]["fig"], &b[0]["fig"]],
            [&json!(true), &json!(false), &json!(false)],
            "{v}"
        );
        assert_eq!(
            (&a[0]["what"], &a[0]["paint"]),
            (&json!("日 K"), &json!(false))
        );
        let png = crate::natasha::figure(a[0]["key"].as_i64().unwrap(), 40, 40).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        forget();
        crate::set_token(&site, None).unwrap();
    }

    #[test]
    fn 練習的位置照_utf16() {
        let _g = crate::test_global();
        let c = |t: &str, ad| Cue::from((0, 1000, t.to_owned(), ad));
        let text = "😀 Ocean chemistry matters";
        let lesson: Lesson = serde_json::from_value(json!({
            "path": "wiki/x.md", "vocab": [{"word": "chemistry", "pos": "n.", "zh": "化學"}],
        }))
        .unwrap();
        // 表情符號是 4 個 byte、2 個 UTF-16
        let w = words(&c(text, false), Some(&lesson));
        let chem = w.iter().find(|w| w[3] == 0).unwrap();
        assert_eq!((chem[0].as_i64(), chem[1].as_i64()), (Some(9), Some(18)));
        assert!(words(&c(text, true), Some(&lesson))
            .iter()
            .all(|w| w[3] == -1));
        assert_eq!(blanks(text, ClozeLevel::Easy), [[9, 18]]);
        *play() = Some(Playing {
            vid: "v".into(),
            view: json!({}),
            cues: vec![c("An ad here", true), c(text, false)],
            saver: Saver::new(0, 0.),
            playing: false,
            lp: Loop::Off,
            shadow: Shadow::default(),
            seen: Vec::new(),
            figs: Vec::new(),
            audio: None,
            terms: Vec::new(),
        });
        let d = dict(-1);
        assert_eq!((d["i"].as_i64(), d["next"].is_null()), (Some(1), true));
        assert_eq!(dict_diff(1, "😀 ocean")[1], json!(["Ocean", true]));
        assert_eq!(dict_diff(-1, "x"), json!([]));
        assert_eq!(cloze("easy"), json!([[], [[9, 18]]]));
        forget();
        assert!(dict(0)["error"].is_string());
    }

    #[test]
    fn 聽力教材給畫面的樣子() {
        let _g = crate::test_global();
        let mut l: Lesson = serde_json::from_value(json!({
            "path": "p", "summary": " 一\n二 ", "discussion": ["Q1"], "discussion_ask": "你呢？",
            "vocab": [
                {"word": "cat", "example": {"sentence": "A cat.", "zh": "", "start": 1.5, "end": 2.25},
                 "illustration": {"title": "cat：貓", "svg": "<svg data-illustration xmlns=\"http://www.w3.org/2000/svg\" width=\"48\" height=\"30\"><rect width=\"48\" height=\"30\"/></svg>"}},
                {"word": "dog", "illustration": {"title": "", "svg": null}},
                {"word": "cup", "illustration": {"title": "cup：杯子", "svg": null, "image": "https://x/c.webp", "ai": true}}],
            "key_sentences": [{"en": "Hi.", "notes": ["n"]}],
            "grammar": [{"title": "G", "body": "**be** + *ing*"}],
        }))
        .unwrap();
        l.drop_unsafe_svg();
        let s = study(&l);
        assert_eq!(s["summary"], "一\n二");
        assert_eq!(s["vocab"][0]["say"], "say:cat");
        assert_eq!(
            s["vocab"][0]["ex"],
            json!({"en": "A cat.", "zh": null, "at": 1500, "to": 2250, "notes": []})
        );
        assert_eq!(
            (&s["vocab"][0]["fig"], &s["vocab"][0]["cap"]),
            (&json!(true), &json!("cat：貓"))
        );
        assert_eq!(
            (&s["vocab"][1]["fig"], &s["vocab"][1]["cap"]),
            (&json!(false), &Value::Null)
        );
        assert_eq!(s["vocab"][0]["ai"], false);
        assert_eq!(
            (
                &s["vocab"][2]["fig"],
                &s["vocab"][2]["ai"],
                &s["vocab"][2]["cap"]
            ),
            (&json!(true), &json!(true), &json!("AI 畫的"))
        );
        assert_eq!(s["keys"][0]["at"], Value::Null);
        assert_eq!(s["grammar"][0]["body"], "be + ing");
        assert_eq!(s["talk"], json!(["你呢？", "Q1"]));
        *play() = Some(Playing {
            vid: "v".into(),
            view: json!({}),
            cues: Vec::new(),
            saver: Saver::new(0, 0.),
            playing: false,
            lp: Loop::Off,
            shadow: Shadow::default(),
            seen: Vec::new(),
            figs: l.vocab.iter().map(|t| t.illustration.clone()).collect(),
            audio: None,
            terms: Vec::new(),
        });
        let png = figure(0, 96, 96).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        assert!(figure(1, 96, 96).is_none() && figure(9, 96, 96).is_none());
        assert!(figure(2, 96, 96).is_none(), "不是自己後端的 /static/ 不拿");
        // 教材開著問 Natasha：帶單字和重點句；沒開、不是這集的不帶
        play().as_mut().unwrap().seen = l.seen();
        let see =
            |m: Value| crate::natasha::seeing(&json!({ "screen": "media", "media": m })).visible;
        assert_eq!(
            see(json!({"id": "v", "ms": 0, "lesson": true})),
            ["單字：cat", "單字：dog", "單字：cup", "重點句：Hi."]
        );
        assert!(see(json!({"id": "v", "ms": 0, "lesson": false})).is_empty());
        assert!(see(json!({"id": "w", "ms": 0, "lesson": true})).is_empty());
        forget();
    }
}
