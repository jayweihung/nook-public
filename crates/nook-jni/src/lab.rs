//! 實驗桌（#1452，同電腦版 chip/lab.rs）：放零件、接線、撥開關，看電流和電壓。
//! 桌上的事在 `nook_core::lab`、畫在 `nook_draw::lab`、算在後端（`/eda/bench`）；這裡只留桌子、轉 JSON 和 PNG。
//! labLoad、labRun 會連網，不要在 UI 執行緒叫；晚回來的舊答案由 [`Lab::got`] 丟掉。鎖只有自己這把，鎖著時不叫別人。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use jni::objects::{JClass, JString};
use jni::sys::{jbyteArray, jdouble, jstring};
use jni::JNIEnv;
use nook_core::api::ApiError;
use nook_core::lab::{si, Knob, Lab, Part, Pick, Place, Shelf, Tool};
use nook_core::llm::map::Fetch;
use nook_core::natasha::ChipAt;
use nook_draw::chip_theme;
use nook_draw::lab as dl;
use nook_draw::parts::Look;
use nook_draw::wiki_chart::EstMeasurer;
use serde_json::{json, Value};

use crate::{api, api_err, call, guard, lock, string, text};

static DESK: LazyLock<Mutex<Desk>> = LazyLock::new(Mutex::default);
/// 登出一次加 1：連網到一半登出，回來就丟掉
static LOGIN: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Desk {
    /// 開著這一頁
    on: bool,
    lab: Option<Lab>,
    /// 課的桌子和他自己的換著放
    shelf: Shelf,
    /// 零件表；後端還沒有就不出現入口
    table: Fetch,
    /// 沒連上（接法算不成的原因在 `Lab::fault`）
    note: Option<String>,
}

/// 登出、換帳號
pub(crate) fn forget() {
    LOGIN.fetch_add(1, Ordering::SeqCst);
    *lock(&DESK) = Desk::default();
    crate::prop::part_close();
}

/// 選著的零件長什麼樣；沒選、還沒有立體圖是 None
pub(crate) fn look() -> Option<Look> {
    let d = lock(&DESK);
    let b = d.lab.as_ref().filter(|_| d.on)?;
    Look::of(b, b.picked()?)
}

/// 從課來的：問 Natasha 算那一課的（同電腦版 lab_at）
pub(crate) fn at() -> Option<ChipAt> {
    let d = lock(&DESK);
    d.shelf.at().filter(|_| d.on)
}

/// 給 Natasha：開著這頁時桌上有什麼、量到多少
pub(crate) fn seen() -> Option<Vec<String>> {
    let d = lock(&DESK);
    let lab = d.lab.as_ref().filter(|_| d.on)?;
    let mut v: Vec<_> = d.shelf.seen().into_iter().chain(lab.seen()).collect();
    let why = (lab.fault.as_ref().map(|f| &f.message)).or(d.note.as_ref());
    v.extend(why.map(|s| format!("算不成：{s}")));
    Some(v)
}

/// 旋鈕的樣子跟數學課同一種（llm_math.rs 的 part），畫面共用；開關是兩個選一個
fn knob(k: &Knob, p: &Part) -> Value {
    let v = p.set.get(&k.key).copied().unwrap_or(k.init);
    if k.key == "on" {
        return json!({"t": "pick", "key": k.key, "label": "", "options": ["斷開", "接通"], "at": usize::from(v > 0.5)});
    }
    json!({"t": "slide", "key": k.key, "label": k.name(), "lo": 0, "step": 1, "fine": true,
        "last": k.stops().len().saturating_sub(1), "at": k.stop(v), "text": k.say(v)})
}

fn row(label: &str, value: String) -> Value {
    json!({"label": label, "value": value, "tone": "plain"})
}

/// 桌子底下那塊：選著的零件或線；沒選就把每個零件的電壓、電流排在一起
fn info(b: &Lab) -> Value {
    if let Some(p) = b.picked() {
        let k = b.kind(&p.kind);
        let knobs: Vec<_> = (k.map_or(&[][..], |k| &k.set).iter())
            .map(|k| knob(k, p))
            .collect();
        let lines: Vec<_> = b.facts(p).into_iter().map(|(k, v)| row(k, v)).collect();
        return json!({"id": p.id, "title": b.title(p), "knobs": knobs, "lines": lines,
            "warns": b.warn(&p.id).map(|w| w.say()).into_iter().collect::<Vec<_>>(),
            "part": Look::of(b, p).map(|l| json!({"look": l.key(), "say": l.say()})),
            "about": k.map(|k| k.about.as_str()).filter(|s| !s.is_empty()),
            "swap": matches!(p.place, Place::Board(_)), "remove": true});
    }
    if let Some(Pick::Wire(i)) = b.pick {
        let volt = b.wires.get(i).and_then(|w| b.volt(&w.a));
        return json!({"id": format!("wire{i}"), "title": "這條線", "knobs": [], "warns": [],
            "lines": volt.map(|v| row("電壓", si(v, "V"))).into_iter().collect::<Vec<_>>(), "remove": true});
    }
    let warns = b.reply.iter().flat_map(|r| &r.warnings).map(|w| {
        let who = b.part(&w.part).map_or(String::new(), |p| b.title(p) + "：");
        who + &w.say()
    });
    let lines = b.parts.iter().filter_map(|p| {
        let f = b.facts(p);
        Some(row(
            &b.title(p),
            format!("{} · {}", f.first()?.1, f.get(1)?.1),
        ))
    });
    json!({"id": "", "title": null, "knobs": [], "remove": false, "about": b.moment(),
        "warns": warns.collect::<Vec<_>>(), "lines": lines.collect::<Vec<_>>()})
}

/// 課頁上的任務做到了哪幾件
pub(crate) fn done(key: &str) -> Vec<bool> {
    let d = lock(&DESK);
    d.shelf.done(d.lab.as_ref(), key)
}

/// `{at,error,on,course,desk}`；`rev` 變了才要再送去算
fn view() -> Value {
    let d = lock(&DESK);
    let (at, error) = crate::llm_map::fetch(&d.table);
    let desk = d.lab.as_ref().map(|b| {
        // 算不成、沒連上比「接著點哪裡」重要，但手上拿著東西時先說怎麼放
        let bad = (b.fault.as_ref().map(|f| &f.message)).or(d.note.as_ref());
        let bad = bad.filter(|_| b.tool == Tool::Idle && b.oops.is_none());
        let tray = b.tray().map(|k| {
            let held = matches!(&b.tool, Tool::Place(x, _) if *x == k.kind);
            json!({"kind": k.kind, "title": k.title, "held": held})
        });
        json!({"rev": b.rev(), "hint": bad.cloned().unwrap_or_else(|| b.hint()),
            "warn": bad.is_some() || b.loud(), "retry": bad.is_some() && d.note.is_some(),
            "tasks": b.tasks.iter().map(|t| json!({"say": t.say, "done": t.done})).collect::<Vec<_>>(),
            "undo": b.can_undo(), "clear": !b.parts.is_empty(),
            "tray": tray.collect::<Vec<_>>(), "info": info(b), "scope": b.screen().is_some()})
    });
    // 從課來的：返回要回哪課；`bad` 是這課的零件這版還不認得
    let course = (d.shelf.course.as_ref())
        .map(|c| json!({"key": c.key, "title": c.title, "bad": d.shelf.bad}));
    json!({"at": at, "error": error, "on": d.on, "course": course, "desk": desk})
}

fn load() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let got = api().and_then(|a| a.lab_table());
    if let Err(ApiError::Unauthorized) = got {
        return api_err(ApiError::Unauthorized);
    }
    {
        let mut d = lock(&DESK);
        if LOGIN.load(Ordering::SeqCst) != login {
            return crate::fail(crate::LATE);
        }
        d.table = match got {
            Ok(t) => {
                let d = &mut *d;
                d.shelf.loaded(&mut d.lab, t);
                Fetch::Done
            }
            Err(ApiError::Http(404)) => Fetch::Gone,
            Err(e) => Fetch::Fail(e.to_string()),
        };
    }
    view()
}

/// 把桌上的送去算。`{"busy":true}` 是後端說太多次了，等一下再叫
fn run() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let ask = lock(&DESK).lab.as_mut().and_then(Lab::ask);
    let got = ask.map(|(rev, ask)| (rev, api().and_then(|a| a.lab_run(&ask))));
    match &got {
        Some((_, Err(ApiError::Unauthorized))) => return api_err(ApiError::Unauthorized),
        Some((_, Err(ApiError::Http(429)))) => return json!({"busy": true}),
        _ => {}
    }
    let mut again = false;
    {
        let mut d = lock(&DESK);
        if LOGIN.load(Ordering::SeqCst) != login {
            return crate::fail(crate::LATE);
        }
        d.note = None;
        match got {
            Some((rev, Ok(x))) => again = d.lab.as_mut().is_some_and(|b| b.got(rev, x)),
            Some((_, Err(e))) => d.note = Some(e.to_string()),
            None => {}
        }
    }
    // 縮短的次數有上限（Lab::got），不會一直繞
    if again {
        return run();
    }
    view()
}

/// 關掉這頁：桌上換回他自己的
fn leave(d: &mut Desk) {
    (d.on, d.note) = (false, None);
    d.shelf.leave(&mut d.lab);
}

/// open、lesson（開著的課擺好的那張）、again（回到這課的起點）、close、back（先放下手上的、再取消選取；都沒有才關）、take（拿 `key` 那種零件）、tap（點在寬 `w` 的圖上）、
/// set（撥 `key` 到第 `x` 格）、swap、remove、undo、clear
fn act(mut what: &str, key: &str, w: f64, x: f64, y: f64) -> Value {
    let course = (what == "lesson").then(crate::llm_map::bench).flatten();
    {
        let mut d = lock(&DESK);
        let d = &mut *d;
        let idle = (d.lab.as_ref()).is_none_or(|b| b.tool == Tool::Idle && b.pick.is_none());
        match what {
            // 換螢幕接回來的還開著：不動
            "open" if !d.on => {
                d.shelf.leave(&mut d.lab);
                d.on = true;
            }
            "lesson" => {
                if let Some(c) = course {
                    d.shelf.open(&mut d.lab, c);
                    (d.on, d.note) = (true, None);
                }
            }
            "again" => d.shelf.again(&mut d.lab),
            "close" => leave(d),
            "back" if idle => leave(d),
            _ => {}
        }
        if let Some(b) = &mut d.lab {
            match what {
                "back" if !idle => b.cancel(),
                "take" => b.take(key),
                "tap" if w >= 1. => {
                    let cam = dl::Camera::fit(b.bounds(), w);
                    // 手指比滑鼠粗：12 dp 內算點到
                    b.tap(cam.x + x / cam.k, cam.y + y / cam.k, (12. / cam.k).max(0.6));
                }
                "set" => b.turn_to(key, x.max(0.) as usize),
                "swap" => b.swap(),
                "remove" => b.remove(),
                "undo" => b.undo(),
                "clear" => b.clear(),
                _ => {}
            }
        }
        if d.on {
            what = "";
        }
    }
    if what.is_empty() {
        return view();
    }
    // 這一頁關了：立體圖的顯示記憶體還回去
    crate::prop::part_close();
    view()
}

/// 整張桌子：w 寬（dp）、dpr 倍的 PNG，多高照桌上擺了多少
fn png(w: f64, dpr: f64) -> Option<Vec<u8>> {
    if !(w >= 1.0 && dpr > 0.0) {
        return None;
    }
    let lab = lock(&DESK).lab.clone()?;
    let box_ = lab.bounds();
    let cam = dl::Camera::fit(box_, w);
    let h = (box_[3] - box_[1]) * cam.k;
    let prims = dl::prims(&lab, &cam, w, h, &chip_theme::WAVE, &EstMeasurer);
    crate::chip::png_on(w, h, dpr, chip_theme::COLORS.bg, &prims)
}

/// 示波器的大波形圖多高（dp）
const SCOPE_H: f64 = 260.;

/// 示波器的大波形圖；桌上沒有示波器、還沒算好是 None
fn scope_png(w: f64, dpr: f64) -> Option<Vec<u8>> {
    if !(w >= 1.0 && dpr > 0.0) {
        return None;
    }
    let s = lock(&DESK).lab.as_ref()?.screen()?.clone();
    let c = &chip_theme::COLORS;
    let prims = dl::scope_chart(&s, w, SCOPE_H, c, &EstMeasurer);
    crate::chip::png_on(w, SCOPE_H, dpr, c.bg, &prims)
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_labScopePng<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    w: jdouble,
    dpr: jdouble,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        match scope_png(w, dpr) {
            Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
            None => Ok(std::ptr::null_mut()),
        }
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_labLoad<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(load())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_labRun<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(run())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_labView<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
) -> jstring {
    call(env, |_| Ok(text(view())))
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_labDo<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    what: JString<'l>,
    key: JString<'l>,
    w: jdouble,
    x: jdouble,
    y: jdouble,
) -> jstring {
    call(env, |env| {
        let (what, key) = (string(env, &what)?, string(env, &key)?);
        Ok(text(act(&what, &key, w, x, y)))
    })
}

#[no_mangle]
pub extern "system" fn Java_org_quarktech_nook_NativeNook_labPng<'l>(
    mut env: JNIEnv<'l>,
    _: JClass<'l>,
    w: jdouble,
    dpr: jdouble,
) -> jbyteArray {
    guard(&mut env, std::ptr::null_mut(), |env| match png(w, dpr) {
        Some(b) => Ok(env.byte_array_from_slice(&b)?.into_raw()),
        None => Ok(std::ptr::null_mut()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 桌子_開著才給她看_返回先放下手上的_登出就清() {
        let _one = crate::test_global();
        assert_eq!(
            (&view()["at"], &view()["desk"]),
            (&json!("idle"), &Value::Null)
        );
        *lock(&DESK) = Desk {
            lab: Some(Lab::first(nook_core::lab::sample_table())),
            table: Fetch::Done,
            ..Desk::default()
        };
        assert!(seen().is_none(), "沒開著不帶");
        let v = act("open", "", 0., 0., 0.);
        assert_eq!(
            (&v["on"], &v["desk"]["clear"]),
            (&json!(true), &json!(true))
        );
        assert!(seen().unwrap()[0].starts_with("實驗桌"));
        // 點電阻：滑桿跟數學課同一種；撥一格就有得復原、號碼往前
        let (x, y) = {
            let d = lock(&DESK);
            let b = d.lab.as_ref().unwrap();
            let r = b.parts.iter().find(|p| p.kind == "resistor").unwrap();
            let (p, q, cam) = (r.pin_at(0), r.pin_at(1), dl::Camera::fit(b.bounds(), 640.));
            let mid = ((p.0 + q.0) / 2., (p.1 + q.1) / 2.);
            ((mid.0 - cam.x) * cam.k, (mid.1 - cam.y) * cam.k)
        };
        let v = act("tap", "", 640., x, y);
        let k = v["desk"]["info"]["knobs"][0].clone();
        assert_eq!((&k["t"], &k["text"]), (&json!("slide"), &json!("330 Ω")));
        let key = k["key"].as_str().unwrap();
        let v2 = act("set", key, 0., k["at"].as_f64().unwrap() + 1., 0.);
        assert_eq!(v2["desk"]["info"]["knobs"][0]["text"], "390 Ω");
        assert_eq!(v2["desk"]["undo"], true);
        assert_ne!(v["desk"]["rev"], v2["desk"]["rev"]);
        assert!(png(640., 1.).unwrap().starts_with(b"\x89PNG"));
        // 返回：選著的先放開，再按一次才關
        let v = act("back", "", 0., 0., 0.);
        assert_eq!(
            (&v["on"], &v["desk"]["info"]["id"]),
            (&json!(true), &json!(""))
        );
        assert_eq!(act("back", "", 0., 0., 0.)["on"], false);
        // 課的桌子：任務看得到、點「從頭」擺回來；返回換回他自己的，課頁記得做到了
        let c = nook_core::lab::Course {
            key: "chip-x-01".into(),
            title: "課".into(),
            params: json!({"parts": [{"id": "B1", "kind": "battery"}],
                "tasks": [{"say": "量到 9 V", "part": "B1", "read": "v", "min": 8, "max": 10}]}),
        };
        {
            let d = &mut *lock(&DESK);
            d.shelf.open(&mut d.lab, c);
            d.on = true;
            let b = d.lab.as_mut().unwrap();
            let now = json!({"now": {"B1": {"v": 9., "i": 0.}}});
            b.got(b.rev(), Ok(serde_json::from_value(now).unwrap()));
        }
        let v = act("open", "", 0., 0., 0.);
        assert_eq!(v["course"]["key"], "chip-x-01", "還開著就不換");
        assert_eq!(
            v["desk"]["tasks"],
            json!([{"say": "量到 9 V", "done": true}])
        );
        assert!(seen().unwrap()[0].contains("課"));
        let a = at().unwrap();
        assert_eq!(
            (a.design.as_str(), a.lesson.as_deref()),
            ("chip", Some("chip-x-01"))
        );
        let v = act("close", "", 0., 0., 0.);
        assert!(v["course"].is_null() && v["desk"]["tasks"] == json!([]));
        assert!(at().is_none());
        assert_eq!(done("chip-x-01"), [true]);
        forget();
        assert!(view()["desk"].is_null() && png(640., 1.).is_none());
    }
}
