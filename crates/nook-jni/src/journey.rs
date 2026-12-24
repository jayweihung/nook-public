//! 一顆晶片的旅程（#1148）：晶片設計十二站，跟電腦版 chip/journey.rs 同一份 core（nook_core::journey）和兩個動手的圖
//! （nook_draw::play）。這裡只留開著哪一站、這次答了什麼、動手的圖擺到哪；進度在後端，不存這台。
//! journeyLoad、journeyMark、journeyAnswer 會連網，journeyPicture 出圖，都不要在 UI 執行緒叫；晚回來的不蓋掉後送的（Study）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use jni::objects::{JClass, JString};
use jni::sys::{jbyteArray, jdouble, jint, jstring};
use jni::JNIEnv;
use nook_core::api::ApiError;
use nook_core::journey::{
    maze_line, not_sent, number, place_done, place_how, Answer, Game, Lab, Study, MAZE_HOW,
    NOT_NUMBER,
};
use nook_core::natasha::{ChipAt, NO_FILE};
use nook_draw::chip_theme;
use nook_draw::play::{Maze, Placing, PLACE_GOAL};
use nook_draw::wiki_chart::EstMeasurer;
use serde_json::{json, Value};

use crate::chip::png;
use crate::{api, api_err, call, fail, guard, lock, opt_string, string, text, LATE};

static STATE: Mutex<Seat> = Mutex::new(Seat {
    study: None,
    open: false,
    place: None,
    maze: 0,
});
/// 登出一次加 1：連網到一半登出，回來就丟掉
static LOGIN: AtomicU64 = AtomicU64::new(0);

struct Seat {
    study: Option<Study>,
    /// 開著十二站那頁
    open: bool,
    /// 擺元件；None 是還沒動過
    place: Option<Placing>,
    /// 迷宮走到第幾步
    maze: usize,
}

/// 登出、換帳號
pub(crate) fn forget() {
    LOGIN.fetch_add(1, Ordering::SeqCst);
    let mut g = lock(&STATE);
    (g.study, g.open, g.place, g.maze) = (None, false, None, 0);
}

/// 給 Natasha：十二站開著時她看得到的，和這串是哪顆晶片（同電腦版 chip_where、jr_seen）
pub(crate) fn seen() -> Option<(ChipAt, Vec<String>)> {
    let g = lock(&STATE);
    let s = g.study.as_ref().filter(|_| g.open)?;
    let (_, say) = s.all.ask(s.at)?;
    let at = ChipAt {
        design: nook_core::journey::EXAMPLE.into(),
        file: NO_FILE.into(),
        ..Default::default()
    };
    Some((at, say))
}

/// 現在的樣子（欄位見 NativeNook.journeyView）；後端還沒有這塊是 {}
fn view_of(g: &Seat) -> Value {
    let Some(s) = &g.study else { return json!({}) };
    let (all, here) = (&s.all, s.all.here());
    let due = all.due();
    let mut out = json!({
        "open": g.open, "at": s.at, "progress": all.progress(),
        "today": all.stations.get(here).map(|n| json!({
            "line": all.line(), "title": format!("第 {} 站：{}", n.no, n.title), "one": n.one,
        })),
        "stations": all.stations.iter().map(|x| json!({
            "label": format!("{} {}", x.no, x.title), "done": x.done,
        })).collect::<Vec<_>>(),
        "due": due.iter().map(|(i, _)| json!({
            "at": i, "label": format!("第 {} 站的題", all.stations[*i].no),
        })).collect::<Vec<_>>(),
        "next": all.stations.get(s.at + 1).map(|n| format!("下一站：{}", n.title)),
    });
    let Some(st) = s.station() else { return out };
    let lab = |l: &Lab| {
        let told = s.told.get(&l.id);
        let again = due.iter().any(|(_, d)| d.id == l.id);
        let again = if again {
            " · 上次答錯，再考一次"
        } else {
            ""
        };
        let mark = |i| {
            told.filter(|(a, _)| *a == Answer::Pick(i))
                .map(|(_, v)| v.ok)
        };
        json!({
            "id": l.id, "kind": format!("{}{again}", l.kind_label()), "q": l.q, "unit": l.unit, "hint": s.hint(l),
            "options": l.options.iter().enumerate().map(|(i, o)| json!({"text": o, "mark": mark(i)})).collect::<Vec<_>>(),
            "told": told.map(|(_, v)| json!({"ok": v.ok, "head": v.head(), "why": v.why})),
        })
    };
    let read = (st.read.iter()).filter(|r| r.kind == "wiki" && !r.slug.is_empty());
    out["st"] = json!({
        "title": format!("第 {} 站：{}", st.no, st.title), "one": st.one, "goal": st.goal, "myth": st.myth, "note": st.note,
        "break": st.broken.as_ref().map(|b| json!({"do": b.act, "see": b.see, "fix": b.fix})),
        "game": game(g, st.game), "labs": st.labs.iter().map(lab).collect::<Vec<_>>(),
        "read": read.map(|r| json!({
            "slug": r.slug, "title": if r.title.is_empty() { &r.slug } else { &r.title },
        })).collect::<Vec<_>>(),
        "missing": st.missing,
    });
    out
}

/// 動手的那塊
fn game(g: &Seat, kind: Option<Game>) -> Value {
    match kind {
        Some(Game::Place) => {
            let len =
                (g.place.as_ref()).map_or_else(|| Placing::lesson().start, |p| p.now.wirelength());
            json!({
                "kind": "place", "head": "動手：把元件擺好", "how": place_how(PLACE_GOAL),
                "now": place_done(len, PLACE_GOAL), "moved": g.place.is_some(), "length": len,
            })
        }
        Some(Game::Maze) => {
            let r = Maze::lesson().route();
            let (step, all) = (g.maze, r.steps());
            json!({
                "kind": "maze", "head": "動手：找一條路", "how": MAZE_HOW,
                "now": maze_line(step, r.waves, all), "step": step, "all": all,
            })
        }
        None => Value::Null,
    }
}

pub fn view() -> Value {
    view_of(&lock(&STATE))
}

/// 拿十二站（連網）。重拿時開著的那站、答過的留著
pub fn load() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let got = match api().and_then(|a| a.eda_journey()) {
        Ok(j) => j,
        Err(e) => return api_err(e),
    };
    let mut g = lock(&STATE);
    if LOGIN.load(Ordering::SeqCst) != login {
        return fail(LATE);
    }
    if g.study.is_none() || !g.open {
        g.study = got.map(Study::new);
    }
    view_of(&g)
}

/// 不連網的操作：open（a＝第幾站，-1 是今天接著的那站）、close、tap（a、b＝棋盤寬 w 的座標，dp）、place-new、maze（a＝第幾步）
fn act(what: &str, a: f64, b: f64, w: f64) -> Value {
    let mut g = lock(&STATE);
    match what {
        "open" => {
            if let Some(s) = g.study.as_mut() {
                s.at = if a < 0. {
                    s.all.here()
                } else {
                    (a as usize).min(s.all.stations.len().saturating_sub(1))
                };
                (g.open, g.place, g.maze) = (true, None, 0);
            }
        }
        "close" => g.open = false,
        "tap" if w > 0. => g.place.get_or_insert_with(Placing::lesson).tap(w, a, b),
        "place-new" => g.place = None,
        "maze" => g.maze = (a.max(0.) as usize).min(Maze::lesson().route().steps()),
        _ => {}
    }
    view_of(&g)
}

/// 送一次，回來時同一個帳號才算；回的是現在的樣子
fn send<T>(
    ask: impl FnOnce(&nook_core::api::Client) -> Result<T, ApiError>,
    back: impl FnOnce(&mut Study, u64, T),
    bad: impl FnOnce(ApiError) -> Value,
) -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let Some(n) = lock(&STATE).study.as_mut().map(Study::send) else {
        return fail(LATE);
    };
    let got = api().and_then(|a| ask(&a));
    let mut g = lock(&STATE);
    if LOGIN.load(Ordering::SeqCst) != login {
        return fail(LATE);
    }
    match got {
        Ok(v) => {
            if let Some(s) = g.study.as_mut() {
                back(s, n, v);
            }
            view_of(&g)
        }
        Err(e) => bad(e),
    }
}

/// 後端記下看到這一站（連網），下次從這站接
pub fn mark() -> Value {
    let key = (lock(&STATE).study.as_ref())
        .and_then(Study::station)
        .map(|s| s.key.clone());
    let Some(key) = key else { return fail(LATE) };
    send(|a| a.eda_station(&key), |s, n, p| s.moved(n, p), api_err)
}

/// 答一題（連網）：`fill` 是填的字，沒有就是選第 `pick` 個。沒送成、填的不是數字是 {"error","login"}
pub fn answer(lab: &str, pick: i32, fill: Option<&str>) -> Value {
    let a = match fill {
        Some(s) => match number(s) {
            Some(n) => Answer::Num(n),
            None => return fail(NOT_NUMBER),
        },
        None => Answer::Pick(pick.max(0) as usize),
    };
    send(
        |c| c.eda_answer(lab, a),
        |s, n, v| s.got(n, lab, a, v),
        |e| json!({ "error": not_sent(&e), "login": matches!(e, ApiError::Unauthorized) }),
    )
}

/// 動手的圖：place、maze 畫成 w 寬（dp）、dpr 倍的 PNG，多高照格子
pub fn picture(kind: &str, w: f64, dpr: f64) -> Option<Vec<u8>> {
    if !(w >= 1.0 && dpr > 0.0) {
        return None;
    }
    let (place, step) = {
        let g = lock(&STATE);
        (g.place.clone(), g.maze)
    };
    let c = &chip_theme::WAVE;
    let (h, prims) = match kind {
        "place" => {
            let p = place.unwrap_or_else(Placing::lesson);
            let prims = p.now.prims(w, c, &EstMeasurer, p.picked, Some(p.start));
            (p.now.height(w), prims)
        }
        "maze" => {
            let m = Maze::lesson();
            (m.height(w), m.prims(w, c, step))
        }
        _ => return None,
    };
    png(w, h, dpr, &prims)
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_journeyLoad<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(load())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_journeyView<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(view())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_journeyDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    a: jdouble,
    b: jdouble,
    w: jdouble,
) -> jstring {
    call(env, |env| {
        let what = string(env, &what)?;
        Ok(text(act(&what, a, b, w)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_journeyMark<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(mark())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_journeyAnswer<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    lab: JString<'l>,
    pick: jint,
    fill: JString<'l>,
) -> jstring {
    call(env, |env| {
        let (lab, fill) = (string(env, &lab)?, opt_string(env, &fill)?);
        Ok(text(answer(&lab, pick, fill.as_deref())))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_journeyAsk<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| {
        let g = lock(&STATE);
        let s = g.study.as_ref();
        Ok(s.and_then(|s| s.all.ask(s.at)).map(|(ask, _)| ask))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_journeyPicture<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    kind: JString<'l>,
    w: jdouble,
    dpr: jdouble,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let kind = string(env, &kind)?;
        // 畫的時候 panic 當成畫不出來，不要丟到 Kotlin 的背景執行緒
        match std::panic::catch_unwind(|| picture(&kind, w, dpr))
            .ok()
            .flatten()
        {
            Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
            None => Ok(std::ptr::null_mut()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sit() {
        let all = serde_json::from_value(json!({
            "now": "place", "again": ["t"],
            "stations": [
                {"key": "synth", "no": 5, "title": "合成", "done": true, "labs": [
                    {"id": "s", "kind": "predict", "q": "會嗎？", "options": ["會", "不會"], "hint": "想想看"}]},
                {"key": "place", "no": 8, "title": "擺位", "game": "place",
                 "labs": [{"id": "t", "kind": "calc", "q": "幾格？"}],
                 "read": [{"kind": "wiki", "slug": "a/b"}, {"kind": "video", "slug": "x"}]},
                {"key": "route", "no": 10, "title": "繞線", "game": "maze"}
            ]
        }))
        .unwrap();
        lock(&STATE).study = Some(Study::new(all));
    }

    #[test]
    fn 開一站_動手_答題_給她看的() {
        let _g = crate::test_global();
        forget();
        assert_eq!(view(), json!({}), "後端還沒有這塊");
        assert!(answer("s", 0, None)["error"].is_string());
        sit();
        let v = view();
        assert_eq!(
            (v["open"].as_bool(), v["at"].as_u64()),
            (Some(false), Some(1))
        );
        assert_eq!(
            v["today"]["line"],
            "一顆晶片的旅程 · 做完 1／3 站 · 今天再考 1 題"
        );
        assert_eq!(seen(), None, "沒開著不給她");

        let v = act("open", -1., 0., 0.);
        assert_eq!(v["at"], 1);
        assert_eq!(v["st"]["read"], json!([{"slug": "a/b", "title": "a/b"}]));
        assert_eq!(v["st"]["labs"][0]["kind"], "算算看 · 上次答錯，再考一次");
        assert_eq!(seen().unwrap().0.design, nook_core::journey::EXAMPLE);
        assert_eq!(v["st"]["game"]["moved"], false);
        // 填的不是數字：不送
        assert_eq!(answer("t", 0, Some("很多"))["error"], NOT_NUMBER);

        // 點棋盤：點得到格子就算動過；換站重新開始
        let before = picture("place", 360., 1.).unwrap();
        let p = Placing::lesson().now;
        let (x, y) = (0..60)
            .flat_map(|x| (0..60).map(move |y| (x as f64 * 6., y as f64 * 6.)))
            .find(|&(x, y)| {
                p.cell_at(360., x, y)
                    .is_some_and(|(c, r)| p.block_at(c, r).is_some())
            })
            .unwrap();
        assert_eq!(act("tap", x, y, 360.)["st"]["game"]["moved"], true);
        assert_ne!(
            picture("place", 360., 1.).unwrap(),
            before,
            "拿著的那顆畫得不一樣"
        );
        assert_eq!(act("open", 1., 0., 0.)["st"]["game"]["moved"], false);

        let v = act("open", 99., 0., 0.);
        assert_eq!(v["at"], 2, "沒有那一站停在最後");
        assert!(v["next"].is_null());
        let v = act("maze", 999., 0., 0.);
        assert_eq!(v["st"]["game"]["step"], v["st"]["game"]["all"]);
        assert!(picture("maze", 360., 1.).is_some() && picture("x", 360., 1.).is_none());

        // 答完：選的那個有記號
        let mut g = lock(&STATE);
        let s = g.study.as_mut().unwrap();
        s.at = 0;
        let n = s.send();
        let ok = serde_json::from_value(json!({"ok": false, "why": "因為"})).unwrap();
        s.got(n, "s", Answer::Pick(1), ok);
        let v = view_of(&g);
        drop(g);
        let l = &v["st"]["labs"][0];
        assert_eq!(l["options"][1]["mark"], false);
        assert!(l["options"][0]["mark"].is_null());
        assert_eq!(l["told"]["head"], "還不對，再想一次");
        assert_eq!(l["told"]["why"], "想想看", "第一次答錯先給提示");
        assert!(l["hint"].is_null());
        forget();
        assert_eq!(view(), json!({}));
    }
}
