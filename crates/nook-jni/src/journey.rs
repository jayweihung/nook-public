//! 一顆晶片的旅程（#1148）：晶片設計十二站，跟電腦版 chip/journey.rs 同一份 core（nook_core::journey）和兩個動手的圖
//! （nook_draw::play）。這裡只留開著哪一站、這次答了什麼、動手的圖擺到哪；進度在後端，不存這台。
//! 範例的動手題（#1147）答了什麼也在這（nook_core::journey::Drill）；波形開在 chip.rs，它的 view 帶著題目。
//! 先鎖 chip.rs 的再鎖這裡的，反過來會互等。
//! 後段流程那塊（nook_core::flow）也在這：跑、讀進度走 journeyFlow，版圖下載後畫成一張圖（手機沒有版圖檢視）。
//! journeyLoad、journeyMark、journeyAnswer、journeyFlow 會連網，journeyPicture 出圖，都不要在 UI 執行緒叫；晚回來的不蓋掉後送的（Study）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use jni::objects::{JClass, JString};
use jni::sys::{jbyteArray, jdouble, jint, jstring};
use jni::JNIEnv;
use nook_core::api::ApiError;
use nook_core::eda::Example;
use nook_core::flow::{Knobs, Shape, Stages};
use nook_core::gds::{Layout, Rect};
use nook_core::journey::{
    maze_line, not_sent, number, place_done, place_how, Answer, Drill, Game, Lab, Look, Study,
    Turn, Verdict, EXAMPLE, MAZE_HOW, NOT_NUMBER,
};
use nook_core::natasha::{ChipAt, Doing, NO_FILE};
use nook_draw::chip_theme;
use nook_draw::flow as draw;
use nook_draw::gds as dg;
use nook_draw::play::{Maze, Placing, PLACE_GOAL};
use nook_draw::wiki_chart::EstMeasurer;
use qt_chart::render::Prim;
use serde_json::{json, Value};

use crate::chip::png;
use crate::{api, api_err, call, fail, guard, lock, opt_string, string, text, LATE};

static STATE: LazyLock<Mutex<Seat>> = LazyLock::new(Mutex::default);
/// 登出一次加 1：連網到一半登出，回來就丟掉
static LOGIN: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Seat {
    /// 十二站沒有內容就是還沒拿到、後端還沒有
    study: Study,
    /// 開著十二站那頁
    open: bool,
    /// 擺元件；None 是還沒動過
    place: Option<Placing>,
    /// 迷宮走到第幾步
    maze: usize,
    /// 範例的動手題做到第幾題；`drill_on` 是開著
    drill: Option<Drill>,
    drill_on: bool,
    /// 答一題加 1：等太久又送了一次，前一次晚回來不算（不然一次答錯算成兩次）
    tries: u64,
    /// 後段流程等著送的旋鈕、等著取消的那次：journeyDo 先記，journeyFlow 才連網
    to_run: Option<Knobs>,
    to_stop: Option<String>,
    /// 送跑、讀一輪各加 1：等太久又送的，前一次晚回來不算
    runs: u64,
    reads: u64,
    /// 拿版圖加 1：連按兩份，只放後按的
    shapes: u64,
    /// 拿好的那份版圖：標題和圖；換站就收掉
    layout: Option<(String, Arc<Layout>)>,
}

impl Seat {
    /// 十二站有內容
    fn study(&self) -> Option<&Study> {
        Some(&self.study).filter(|s| !s.all.stations.is_empty())
    }

    /// 這題是哪個範例的：開著的動手題，或十二站的
    fn lab(&self, id: &str) -> Option<(String, Lab)> {
        let drill = self.drill.as_ref().filter(|_| self.drill_on);
        let of = |ex: &str, l: &Lab| (ex.to_owned(), l.clone());
        (drill.and_then(|d| Some(of(&d.ex, d.labs.iter().find(|l| l.id == id)?)))).or_else(|| {
            let mut all = self.study.all.stations.iter().flat_map(|s| &s.labs);
            Some(of(EXAMPLE, all.find(|l| l.id == id)?))
        })
    }
}

impl Seat {
    /// 第 `me` 次答的回來了：後來又送過就不算
    fn got(&mut self, me: u64, n: u64, lab: &Lab, a: Answer, v: Verdict) {
        if self.tries == me {
            self.study.got(n, lab, a, v);
        }
    }
}

/// 登出、換帳號
pub(crate) fn forget() {
    LOGIN.fetch_add(1, Ordering::SeqCst);
    *lock(&STATE) = Seat::default();
}

/// 給 Natasha：十二站開著時她看得到的，和這串是哪顆晶片（同電腦版 chip_where、jr_seen）
pub(crate) fn seen() -> Option<(ChipAt, Vec<String>)> {
    let g = lock(&STATE);
    let s = g.study().filter(|_| g.open)?;
    let (_, say) = s.ask()?;
    let at = ChipAt {
        design: EXAMPLE.into(),
        file: NO_FILE.into(),
        ..Default::default()
    };
    Some((at, say))
}

/// 現在的樣子（欄位見 NativeNook.journeyView）；後端還沒有這塊是 {}
fn view_of(g: &Seat) -> Value {
    let Some(s) = g.study() else { return json!({}) };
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
        // 上次答錯的動手題：開哪個範例、從哪一題
        "own": all.own().first().map(|id| json!({"ex": EXAMPLE, "lab": id, "label": "計數器的動手題"})),
        "next": all.stations.get(s.at + 1).map(|n| format!("下一站：{}", n.title)),
    });
    let Some(st) = s.station() else { return out };
    let read = (st.read.iter()).filter(|r| r.kind == "wiki" && !r.slug.is_empty());
    out["st"] = json!({
        "title": format!("第 {} 站：{}", st.no, st.title), "one": st.one, "goal": st.goal, "myth": st.myth, "note": st.note,
        "break": st.broken.as_ref().map(|b| json!({"do": b.act, "see": b.see, "fix": b.fix})),
        "game": game(g, st.game), "labs": st.labs.iter().map(|l| lab_json(s, l, due.iter().any(|(_, d)| d.id == l.id))).collect::<Vec<_>>(),
        "read": read.map(|r| json!({
            "slug": r.slug, "title": if r.title.is_empty() { &r.slug } else { &r.title },
        })).collect::<Vec<_>>(),
        "missing": st.missing, "flow": flow(g, s),
    });
    out
}

/// 後段流程那塊（nook_core::flow::View）；這一站沒有、後端還沒有是 null。
/// stale 是該去讀一輪，every 是有在跑、隔幾秒再讀；layout 是拿好的那份版圖的標題
fn flow(g: &Seat, s: &Study) -> Value {
    let Some(v) = s.flow_view() else {
        return Value::Null;
    };
    let mut out = json!(v);
    out["stale"] = json!(s.flow.stale());
    out["every"] = json!(s.flow.active().then_some(nook_core::eda::POLL_SECS));
    out["layout"] = json!(g.layout.as_ref().map(|(t, _)| t));
    out
}

/// 一題，十二站和動手題同一種；`again` 是上次答錯、今天再考
fn lab_json(s: &Study, l: &Lab, again: bool) -> Value {
    let told = s.told.get(&l.id);
    let again = if again {
        " · 上次答錯，再考一次"
    } else {
        ""
    };
    let mark = |i| (told.filter(|(a, _)| *a == Answer::Pick(i))).map(|(_, v)| v.ok);
    json!({
        "id": l.id, "kind": format!("{}{again}", l.kind_label()), "q": l.q, "code": l.code, "unit": l.unit, "hint": s.hint(l),
        "options": l.options.iter().enumerate().map(|(i, o)| json!({"text": o, "mark": mark(i)})).collect::<Vec<_>>(),
        "told": told.map(|(_, v)| json!({"ok": v.ok, "head": v.head(), "why": v.why})),
    })
}

/// 開範例 `ex` 的動手題（同一個範例從上次那題接，`lab` 是指定哪一題）：要看哪個波形檔；沒有題是 None
pub(crate) fn drill(ex: &Example, lab: Option<&str>) -> Option<String> {
    let mut g = lock(&STATE);
    if lab.is_some() || g.drill.as_ref().is_none_or(|d| d.ex != ex.id) {
        g.drill = Drill::new(ex, lab);
    }
    g.drill_on = g.drill.is_some();
    Some(g.drill.as_ref()?.lab()?.wave.clone())
}

/// 「今天再考」：這幾題之前答的不算，重新答
pub(crate) fn redo(labs: &[String]) {
    lock(&STATE).study.redo(labs);
}

/// 動手題的操作：lab-go（a＝第幾題）、lab-peek（先看波形）、lab-off（回一般的波形）
pub(crate) fn drill_do(what: &str, a: f64) {
    let mut g = lock(&STATE);
    let g = &mut *g;
    match (what, g.drill.as_mut()) {
        ("lab-go", Some(d)) => d.go(a.max(0.) as usize),
        ("lab-peek", Some(d)) => {
            if let Some(l) = d.lab() {
                g.study.peek(&l.id);
            }
        }
        ("lab-off", _) => g.drill_on = false,
        _ => {}
    }
}

/// 動手題看的是曲線：要擺成什麼樣
pub(crate) fn drill_curve() -> Option<Turn> {
    let g = lock(&STATE);
    (g.drill.as_ref().filter(|_| g.drill_on))?.turn(&g.study)
}

/// 答完了要看的那一刻
pub(crate) fn drill_look() -> Option<Look> {
    let g = lock(&STATE);
    (g.drill.as_ref().filter(|_| g.drill_on))?
        .look(&g.study)
        .cloned()
}

/// 開著範例 `ex` 的波形檔 `file` 時的動手題（欄位見 NativeNook.chipView）；沒在做、不是要看的那個檔是 null
pub(crate) fn drill_view(ex: &str, file: &str) -> Value {
    let g = lock(&STATE);
    let s = &g.study;
    let d = (g.drill.as_ref()).filter(|d| g.drill_on && d.ex == ex);
    let Some((d, l)) = d.and_then(|d| Some((d, d.lab().filter(|l| l.wave == file)?))) else {
        return Value::Null;
    };
    // 別題要看的可能是另一個波形檔：here 是不用另外打開
    let to = |i: Option<usize>| {
        let (i, l) = i.and_then(|i| Some((i, d.labs.get(i)?)))?;
        Some(json!({"at": i, "lab": l.id, "here": l.wave == file}))
    };
    let (w, settled) = (d.words(), s.settled(&l.id));
    json!({
        "ex": ex, "place": d.place(), "covered": d.covered(s), "curve": l.curve(),
        "words": {"cover": w.cover, "peek": w.peek, "open": w.open, "look": w.look, "ask": w.ask},
        "lab": lab_json(s, l, s.all.own().contains(&l.id.as_str())),
        "settled": settled, "look": d.look(s).is_some() || (l.curve() && settled), "ask": d.ask(s),
        "source": l.link().filter(|_| settled),
        "wiki": (!l.wiki.is_empty()).then(|| json!({"slug": l.wiki, "title": l.wiki_title()})),
        "prev": to(d.at.checked_sub(1)), "next": to(Some(d.at + 1)),
    })
}

/// 同一題給 Natasha 看的那幾行，和答完了沒
pub(crate) fn drill_say(ex: &str, file: &str) -> Option<(Doing, Vec<String>)> {
    let g = lock(&STATE);
    let d = (g.drill.as_ref()).filter(|d| g.drill_on && d.ex == ex)?;
    d.lab().filter(|l| l.wave == file)?;
    Some((d.doing(&g.study), d.say(&g.study)))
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
    let n = lock(&STATE).study.send();
    let got = match api().and_then(|a| a.eda_journey()) {
        Ok(j) => j,
        Err(e) => return api_err(e),
    };
    let mut g = lock(&STATE);
    if LOGIN.load(Ordering::SeqCst) != login {
        return fail(LATE);
    }
    let open = g.open;
    g.study.load(n, got.unwrap_or_default(), open);
    view_of(&g)
}

/// 不連網的操作：open（a＝第幾站，-1 是今天接著的那站）、close、tap（a、b＝棋盤寬 w 的座標，dp）、place-new、maze（a＝第幾步）；
/// 後段流程：clock、util（a＝轉到多少）、run、stop（接著叫 journeyFlow）、again（再讀一次）
fn act(what: &str, a: f64, b: f64, w: f64) -> Value {
    let mut g = lock(&STATE);
    match what {
        "open" => {
            if g.study().is_some() {
                if !g.open {
                    g.study.flow.reopen();
                }
                let s = &mut g.study;
                s.at = if a < 0. {
                    s.all.here()
                } else {
                    (a as usize).min(s.all.stations.len().saturating_sub(1))
                };
                (g.open, g.place, g.maze, g.layout) = (true, None, 0, None);
            }
        }
        "close" => g.open = false,
        "tap" if w > 0. => g.place.get_or_insert_with(Placing::lesson).tap(w, a, b),
        "place-new" => g.place = None,
        "clock" | "util" => {
            let s = &mut g.study;
            if let Some(all) = &s.all.layout {
                let of = |k| (what == k).then_some(a);
                s.flow.turn(all, of("clock"), of("util"));
            }
        }
        "run" => {
            let s = &mut g.study;
            g.to_run = (s.all.layout.as_ref()).and_then(|all| s.flow.start(all));
        }
        "stop" => g.to_stop = g.study.flow.stop(),
        "again" => {
            // 送的那次等太久也不等了：再讀一輪就看得到它有沒有送到
            g.runs += 1;
            g.study.flow.give_up();
            g.study.flow.retry();
        }
        "maze" => g.maze = (a.max(0.) as usize).min(Maze::lesson().route().steps()),
        _ => {}
    }
    view_of(&g)
}

/// 送一次，回來時同一個帳號才算；回的是現在的樣子
fn send<T>(
    ask: impl FnOnce(&nook_core::api::Client) -> Result<T, ApiError>,
    back: impl FnOnce(&mut Seat, u64, T),
    bad: impl FnOnce(ApiError) -> Value,
) -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let n = lock(&STATE).study.send();
    let got = api().and_then(|a| ask(&a));
    let mut g = lock(&STATE);
    if LOGIN.load(Ordering::SeqCst) != login {
        return fail(LATE);
    }
    match got {
        Ok(v) => {
            back(&mut g, n, v);
            view_of(&g)
        }
        Err(e) => bad(e),
    }
}

/// 後段流程的連網（欄位見 NativeNook.journeyFlow）：read 讀一輪、run 送跑、stop 取消、shape 拿第 `i` 份版圖。
/// run、stop 要先 [`act`] 同一個字；沒讀到、沒送成寫在 flow 裡，登入過期和版圖打不開才是 {"error","login"}
pub fn flow_do(what: &str, i: usize) -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    // 問完再鎖一次：同一個帳號才記；登入過期不記
    let back = |e: Option<ApiError>, put: &mut dyn FnMut(&mut Seat)| {
        let mut g = lock(&STATE);
        if LOGIN.load(Ordering::SeqCst) != login {
            return fail(LATE);
        }
        put(&mut g);
        match e {
            Some(e) => api_err(e),
            None => view_of(&g),
        }
    };
    let out = |e: &ApiError| matches!(e, ApiError::Unauthorized).then_some(ApiError::Unauthorized);
    match what {
        "read" => {
            let (n, want) = {
                let mut g = lock(&STATE);
                g.reads += 1;
                (g.reads, g.study.flow.want())
            };
            let got = api.eda_flow(&want);
            let e = got.as_ref().err().and_then(out);
            let mut got = Some(got);
            back(e, &mut |g| {
                if let Some(x) = got.take().filter(|_| g.reads == n) {
                    g.study.flow.got(&want, x);
                }
            })
        }
        "run" => {
            let (n, k) = {
                let mut g = lock(&STATE);
                g.runs += 1;
                (g.runs, g.to_run.take())
            };
            let Some(k) = k else { return view() };
            let got = api.eda_layout(k);
            let e = got.as_ref().err().and_then(out);
            let mut got = Some(got);
            back(e, &mut |g| {
                match got.take() {
                    Some(x) if g.runs == n => g.study.flow.started(x),
                    // 不等了才到：真的在跑，照樣看得到
                    Some(Ok(r)) => g.study.flow.arrived(r),
                    _ => {}
                }
            })
        }
        "stop" => {
            let Some(id) = lock(&STATE).to_stop.take() else {
                return view();
            };
            let got = api.eda_cancel(&id);
            let e = got.as_ref().err().and_then(out);
            let mut got = Some(got.map(|_| ()));
            back(e, &mut |g| {
                if let Some(x) = got.take() {
                    g.study.flow.stopped(x);
                }
            })
        }
        "shape" => {
            let (at, n, s) = {
                let mut g = lock(&STATE);
                g.shapes += 1;
                let s: Option<Shape> =
                    (g.study.flow_view()).and_then(|v| v.shapes.into_iter().nth(i));
                (g.study.at, g.shapes, s)
            };
            let Some(s) = s else { return fail(LATE) };
            let Some(dir) = crate::chip::dir() else {
                return fail("找不到放版圖的資料夾");
            };
            let got = api.eda_shape(&s, dir).and_then(|p| {
                std::panic::catch_unwind(|| Layout::open(&p)).unwrap_or(Err("看不懂這個檔".into()))
            });
            match got {
                Ok(l) => {
                    let l = Arc::new(l);
                    back(None, &mut |g| {
                        // 拿的時候換了站、又按了別份就不放
                        if g.study.at == at && g.shapes == n {
                            g.layout = Some((s.title.clone(), l.clone()));
                        }
                    })
                }
                Err(e) => fail(format!("版圖打不開：{e}")),
            }
        }
        _ => view(),
    }
}

/// 後端記下看到這一站（連網），下次從這站接
pub fn mark() -> Value {
    let key = lock(&STATE).study.station().map(|s| s.key.clone());
    let Some(key) = key else { return fail(LATE) };
    send(
        |a| a.eda_station(&key),
        |g, n, p| g.study.moved(n, p),
        api_err,
    )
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
    let (ex, lab, me) = {
        let mut g = lock(&STATE);
        let Some((ex, l)) = g.lab(lab) else {
            return fail(LATE);
        };
        g.tries += 1;
        (ex, l, g.tries)
    };
    send(
        |c| c.eda_answer(&ex, &lab.id, a),
        |g, n, v| g.got(me, n, &lab, a, v),
        |e| json!({ "error": not_sent(&e), "login": matches!(e, ApiError::Unauthorized) }),
    )
}

/// 後段流程的圖：最慢的路、時脈樹、擁擠圖（畫法在 nook_draw::flow），回多高和圖元
fn plot(s: &Stages, kind: &str, w: f64) -> Option<(f64, Vec<Prim>)> {
    let c = &chip_theme::WAVE;
    Some(match kind {
        "path" => {
            let p = s.slowest()?;
            let t = draw::TimingPath {
                stages: (p.steps.iter())
                    .map(|x| draw::PathStage {
                        name: x.name(),
                        ns: x.delay_ns,
                    })
                    .collect(),
                period_ns: s.knobs?.clock_ns,
                required_ns: p.need_ns,
                slack_ns: p.slack_ns,
            };
            (t.height(), t.prims(w, c, &EstMeasurer))
        }
        "clock" => {
            let t = draw::ClockTree {
                nodes: (s.clock_tree.iter())
                    .map(|n| draw::ClockNode {
                        parent: n.parent,
                        name: n.text(),
                        ns: n.at_ns,
                    })
                    .collect(),
                skew_ns: s.skew_ns.unwrap_or_default(),
            };
            (t.height(), t.prims(w, c, &EstMeasurer))
        }
        _ => {
            let j = s.congestion.as_ref()?;
            let t = draw::Congestion {
                cols: j.cols,
                rows: j.rows,
                ratio: j.ratio.clone(),
            };
            (t.height(w), t.prims(w, c))
        }
    })
}

/// 整份版圖放進 w 寬（dp），高照晶片的長寬，最高是寬的 1.3 倍
fn layout_png(l: &Layout, w: f64, dpr: f64) -> Option<Vec<u8>> {
    let b = l.bounds()?;
    let h = (w * b.height() / b.width().max(1.)).clamp(w * 0.4, w * 1.3);
    let visible = vec![true; l.layers().len()];
    let layers: Vec<_> = l.layers().iter().map(|x| (x.layer, x.datatype)).collect();
    let (pw, ph) = (w * dpr, h * dpr);
    let v = l.view(
        Rect::fit(b, pw as u32, ph as u32),
        pw as u32,
        ph as u32,
        &visible,
    );
    let polygons: Vec<_> = (v.polygons.iter())
        .map(|p| dg::Poly {
            layer: p.layer,
            start: p.start,
            len: p.len,
        })
        .collect();
    let dots: Vec<_> = (v.dots.iter())
        .map(|d| dg::Dot {
            layer: d.layer,
            at: d.at,
        })
        .collect();
    let i = dg::Frame {
        x0: v.window.x0,
        y0: v.window.y0,
        db_per_px: v.db_per_px,
        db_in_user: v.db_in_user,
        unit: "",
        layers: &layers,
        visible: &visible,
        points: &v.points,
        polygons: &polygons,
        dots: &dots,
        texts: &[],
        truncated: false,
        crowded: v.crowded,
    }
    .image(pw, ph, 1., chip_theme::COLORS.bg)?;
    let mut rgba = i.bgra;
    for p in rgba.chunks_mut(4) {
        p.swap(0, 2);
    }
    let size = resvg::tiny_skia::IntSize::from_wh(i.w, i.h)?;
    resvg::tiny_skia::Pixmap::from_vec(rgba, size)?
        .encode_png()
        .ok()
}

/// 動手的圖：place、maze 畫成 w 寬（dp）、dpr 倍的 PNG，多高照格子
pub fn picture(kind: &str, w: f64, dpr: f64) -> Option<Vec<u8>> {
    if !(w >= 1.0 && dpr > 0.0) {
        return None;
    }
    let c = &chip_theme::WAVE;
    let (place, step) = {
        let g = lock(&STATE);
        match kind {
            "layout" => {
                let l = g.layout.as_ref()?.1.clone();
                drop(g);
                return layout_png(&l, w, dpr);
            }
            "path" | "clock" | "jam" => {
                let plot = plot(g.study.flow.result(g.study.all.layout.as_ref()?), kind, w)?;
                drop(g);
                return png(w, plot.0, dpr, &plot.1);
            }
            _ => (g.place.clone(), g.maze),
        }
    };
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
pub extern "system" fn Java_org_quarktech_nook_NativeNook_journeyFlow<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    i: jint,
) -> jstring {
    call(env, |env| {
        let what = string(env, &what)?;
        Ok(text(flow_do(&what, i.max(0) as usize)))
    })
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
        let s = g.study();
        Ok(s.and_then(Study::ask).map(|(ask, _)| ask))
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
pub(crate) mod tests {
    use super::*;

    /// 後端判好了第 `pick` 個
    pub(crate) fn judged(id: &str, pick: usize, ok: bool) {
        let mut g = lock(&STATE);
        let l = g.lab(id).unwrap().1;
        g.tries += 1;
        let (me, n) = (g.tries, g.study.send());
        let v = || serde_json::from_value(json!({"ok": ok, "why": "因為"})).unwrap();
        g.got(me - 1, n, &l, Answer::Pick(pick + 1), v());
        assert_ne!(
            g.study.told.get(id).map(|t| t.0),
            Some(Answer::Pick(pick + 1)),
            "等太久又送一次：前一次晚回來不算"
        );
        g.got(me, n, &l, Answer::Pick(pick), v());
    }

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
        lock(&STATE).study.load(0, all, false);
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
        assert_eq!(seen().unwrap().0.design, EXAMPLE);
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
        act("open", 0., 0., 0.);
        judged("s", 1, false);
        let v = view();
        let l = &v["st"]["labs"][0];
        assert_eq!(l["options"][1]["mark"], false);
        assert!(l["options"][0]["mark"].is_null());
        assert_eq!(l["told"]["head"], "還不對，再想一次");
        assert_eq!(l["told"]["why"], "想想看", "第一次答錯先給提示");
        assert!(l["hint"].is_null());
        forget();
        assert_eq!(view(), json!({}));
    }
    /// 後端要有後段流程那份（真的跑出來的，同 nook-core 的測試）
    fn with_flow(key: &str, game: Value) {
        let mut l: Value =
            serde_json::from_str(include_str!("../../nook-core/tests/flow/2-40.json")).unwrap();
        l["choices"] = json!({"clock_ns": [2, 10], "util": [40, 50]});
        let all =
            json!({"stations": [{"key": key, "no": 9, "title": "站", "game": game}], "layout": l});
        lock(&STATE)
            .study
            .load(0, serde_json::from_value(all).unwrap(), false);
        act("open", 0., 0., 0.);
    }

    #[test]
    fn 後段流程_旋鈕_送跑_三張圖() {
        let _g = crate::test_global();
        forget();
        sit();
        act("open", 0., 0., 0.);
        assert!(view()["st"]["flow"].is_null(), "後端還沒有旋鈕就沒有這塊");
        assert!(picture("path", 360., 1.).is_none());

        for (key, pic) in [("timing", "path"), ("cts", "clock"), ("route", "jam")] {
            with_flow(key, Value::Null);
            let v = view();
            let f = &v["st"]["flow"];
            assert_eq!((&f["pic"], &f["stale"]), (&json!(pic), &json!(true)));
            assert!(f["every"].is_null() && f["layout"].is_null());
            assert!(picture(pic, 360., 1.).is_some(), "{pic}");
            assert!(picture("layout", 360., 1.).is_none(), "還沒拿版圖");
        }
        // 她看得到這一站的數字
        assert!(seen().unwrap().1.iter().any(|l| l.contains("線長")));

        let f = |v: Value| v["st"]["flow"].clone();
        let on = |v: &Value, k: &str| {
            let all = v[k].as_array().unwrap().iter();
            all.filter(|p| p["on"] == true)
                .map(|p| p["value"].as_f64().unwrap())
                .collect::<Vec<_>>()
        };
        act("clock", 10., 0., 0.);
        let v = f(act("util", 50., 0., 0.));
        assert_eq!((on(&v, "clocks"), on(&v, "utils")), (vec![10.], vec![50.]));
        assert_eq!(
            on(&f(act("util", 51., 0., 0.)), "utils"),
            [50.],
            "沒有的選項不轉"
        );

        let v = f(act("run", 0., 0., 0.));
        assert_eq!((&v["sending"], &v["can"]), (&json!(true), &json!(false)));
        let k = lock(&STATE).to_run.unwrap();
        assert_eq!((k.clock_ns, k.util), (10., 50.));
        act("run", 0., 0., 0.);
        assert!(lock(&STATE).to_run.is_none(), "還在送，按第二次不再送一次");
        // 等太久不等了：送的那次晚回來不算
        let was = lock(&STATE).runs;
        assert_eq!(f(act("again", 0., 0., 0.))["sending"], false);
        assert_ne!(lock(&STATE).runs, was);
        forget();
    }

    #[test]
    fn 版圖畫成一張圖_換站就收掉() {
        let _g = crate::test_global();
        forget();
        // 一個結構、一個 100×50 的方塊
        let rec = |kind: u8, dt: u8, d: &[u8]| {
            let mut o = ((d.len() + 4) as u16).to_be_bytes().to_vec();
            o.extend([kind, dt]);
            o.extend(d);
            o
        };
        let xy: Vec<u8> = [0i32, 0, 100, 0, 100, 50, 0, 50, 0, 0]
            .iter()
            .flat_map(|n| n.to_be_bytes())
            .collect();
        let units = [
            0x3e, 0x41, 0x89, 0x37, 0x4b, 0xc6, 0xa7, 0xf0, 0x39, 0x44, 0xb8, 0x2f, 0xa0, 0x9b,
            0x5a, 0x54,
        ];
        let gds = [
            rec(0, 2, &[2, 88]),
            rec(1, 2, &[0; 24]),
            rec(2, 6, b"LIB\0"),
            rec(3, 5, &units),
            rec(5, 2, &[0; 24]),
            rec(6, 6, b"TOP\0"),
            rec(8, 0, &[]),
            rec(13, 2, &[0, 68]),
            rec(14, 2, &[0, 20]),
            rec(16, 3, &xy),
            rec(17, 0, &[]),
            rec(7, 0, &[]),
            rec(4, 0, &[]),
        ]
        .concat();
        let p = std::env::temp_dir().join(format!("nook-layout-{}.gds", std::process::id()));
        std::fs::write(&p, gds).unwrap();
        let l = Layout::open(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        with_flow("cts", Value::Null);
        lock(&STATE).layout = Some(("計數器的版圖".into(), Arc::new(l)));
        assert_eq!(view()["st"]["flow"]["layout"], "計數器的版圖");
        let png = picture("layout", 200., 2.).unwrap();
        let i = resvg::tiny_skia::Pixmap::decode_png(&png).unwrap();
        assert_eq!((i.width(), i.height()), (400, 200), "照晶片的長寬");
        let at = |x, y| i.pixel(x, y).unwrap();
        let bg = chip_theme::COLORS.bg;
        let corner = at(1, 1);
        assert_eq!(
            (corner.red(), corner.blue()),
            ((bg >> 16) as u8, bg as u8),
            "紅藍沒有對調"
        );
        assert_ne!(at(200, 100), corner, "中間有方塊");
        act("open", 0., 0., 0.);
        assert!(picture("layout", 200., 2.).is_none());
        forget();
    }
}
