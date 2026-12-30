//! 改數值馬上看（#1147）：每一格的曲線後端都先算好了，撥到哪、差多少在 `nook_core::sweep`（電腦版同一份）；
//! 這裡交畫面要的字和曲線圖，不連網。

use nook_core::sweep::Sweep;
use nook_draw::anim as da;
use nook_draw::scope as ds;

use super::*;

pub(super) struct Panel {
    ex: String,
    s: Sweep,
    /// 放大到哪一項量測，None 看整段
    pick: Option<&'static str>,
    /// 從哪個檔打開的；換了檔、去做別的動手題就收起來，撥到哪留著
    on: Option<PathBuf>,
    /// 上次畫多大（CSS 像素）：手指在圖上畫，要照這個換成時間和電壓
    size: (f64, f64),
    /// 會動的電路圖：第一次要畫才讀
    circuit: Option<da::Circuit>,
}

impl Panel {
    pub(super) fn off(&mut self) {
        self.on = None;
    }

    /// 蓋在這個檔上面開著
    pub(super) fn over(&self, d: &Doc) -> Option<&Sweep> {
        (self.on.as_ref() == Some(&d.path) && d.ex.as_ref() == Some(&self.ex)).then_some(&self.s)
    }
}

/// 沒拿過就從一開始那組來；這個範例沒有曲線是 None
fn get<'a>(sweep: &'a mut Option<Panel>, full: &[Example], id: &str) -> Option<&'a mut Panel> {
    if sweep.as_ref().is_none_or(|p| p.ex != id) {
        let ex = full.iter().find(|e| e.id == id);
        *sweep = ex
            .and_then(|x| Sweep::new(x.sweepable()?.clone()))
            .map(|s| Panel {
                ex: id.to_owned(),
                pick: s.first(),
                s,
                on: None,
                size: (0., 0.),
                circuit: None,
            });
    }
    sweep.as_mut()
}

/// 動手題看的是曲線：沒蓋著就蓋在檔上面，答完了擺到那一組；還沒答又是剛換過來的（`fresh`）擺在題目說的原本那組，不留別題的答案
pub(super) fn lab(g: &mut Chip, fresh: bool) {
    let Chip {
        doc, sweep, full, ..
    } = g;
    let Some(c) = journey::drill_curve() else {
        return;
    };
    let Some(d) = doc.as_ref().filter(|d| d.ex.as_ref() == Some(&c.ex)) else {
        return;
    };
    let Some(p) = get(sweep, full, &c.ex) else {
        return;
    };
    p.on = (!c.covered).then(|| d.path.clone());
    if fresh || c.to.is_some() {
        p.s.show(c.from.as_deref(), c.to.as_deref());
        p.pick = p.s.pick(&c.row);
    }
}

/// 換了檔、關檔、在做看波形的動手題：收起來
pub(super) fn settle(g: &mut Chip) {
    let Chip { doc, sweep, .. } = g;
    let Some(p) = sweep else { return };
    let over = doc.as_ref().is_some_and(|d| {
        let name = d.path.file_name().unwrap_or_default().to_string_lossy();
        let drill = journey::drill_view(&p.ex, &name);
        p.over(d).is_some() && (drill.is_null() || drill["curve"] == true)
    });
    if !over {
        p.on = None;
    }
}

/// 給 Kotlin 的：這個範例沒有是 null；有但沒開著只有 `{"on":false}`
pub(super) fn json(p: Option<&Panel>, d: &Doc, ex: Option<&Example>) -> Value {
    if ex.and_then(|x| x.sweepable()).is_none() {
        return Value::Null;
    }
    let Some((p, s)) = p.and_then(|p| Some((p, p.over(d)?))) else {
        return json!({ "on": false });
    };
    json!({
        "on": true,
        // 電路課：曲線上面有會動的電路圖
        "circuit": s.anim().is_some() && ex.and_then(|x| x.circuit()).is_some(),
        "say": s.say(p.pick),
        "ask": s.ask(p.pick),
        "setup": format!("{}。{}。", s.setup(), s.from()),
        "moved": s.moved(),
        "near": p.pick.is_some() && !s.is_guessing(),
        "smooth": s.smooth(),
        // 先猜再看：給不給開、開著嗎、答案蓋著嗎、畫了沒、可以看答案了嗎
        "guess": { "can": s.can_guess(), "on": s.is_guessing(), "covered": s.covered(),
                   "drawn": !s.drawn().is_empty(), "open": s.can_open() },
        "knobs": (s.spec().knobs.iter().enumerate()).map(|(i, k)| json!({
            "name": k.name,
            "why": k.why,
            // 停在兩格中間：哪一格都不亮
            "at": if s.on(i, s.at(i)) { json!(s.at(i)) } else { json!(-1) },
            "text": s.text(i),
            "slide": if s.smooth() { s.slide(i) } else { 0. },
            "cells": (0..k.values.len()).map(|v| k.text(v)).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "zooms": s.zooms(),
        "rows": s.rows().iter().map(|r| json!({
            "name": r.name,
            "how": r.how,
            "now": r.now,
            "before": r.before,
            // 手算的對照：一行字；選到的那列再列公式、代進去的數字、出處
            "hand": r.hand.as_ref().map(|h| &h.say),
            "work": r.hand.as_ref().map(|h| h.how.join("\n")),
            "on": p.pick == Some(r.key) && !s.is_guessing(),
        })).collect::<Vec<_>>(),
    })
}

/// 剛點開範例 `id`，先開的是電路圖、或手機還不畫的檔：有曲線可以看就先看曲線
pub(super) fn instead(g: &mut Chip, id: &str) -> bool {
    let blank =
        |d: &Doc| d.ex.as_deref() == Some(id) && matches!(d.body, Body::Later(_) | Body::Sch(_));
    if !g.doc.as_ref().is_some_and(blank) {
        return false;
    }
    act(g, "sweep-on", 0., 0.);
    g.sweep.as_ref().is_some_and(|p| p.on.is_some())
}

/// `sweep-on`、`sweep-off`、`sweep-set`（第 a 個旋鈕撥到第 b 格）、`sweep-pick`（量測表第 a 列）、
/// `sweep-all`（看整段）、`sweep-reset`；`sweep-drag`（第 a 個旋鈕拖到 b，0–1）、`sweep-drop`（放開）；
/// 先猜再看：`sweep-guess`（a 是 1 開、0 關）、`sweep-draw`（手指在圖上 a、b）、`sweep-wipe`、`sweep-open`
pub(super) fn act(g: &mut Chip, what: &str, a: f64, b: f64) {
    let Some(d) = &g.doc else { return };
    if what == "sweep-on" {
        let Some(id) = d.ex.clone() else { return };
        journey::drill_do("lab-off", 0.);
        if let Some(p) = get(&mut g.sweep, &g.full, &id) {
            p.on = Some(d.path.clone());
        }
        return;
    }
    let Some(p) = &mut g.sweep else { return };
    match what {
        "sweep-off" => p.on = None,
        "sweep-set" => _ = p.s.set(a as usize, b as usize),
        "sweep-pick" => {
            let key = p.s.rows().get(a as usize).map(|r| r.key);
            p.pick = key.filter(|_| p.pick != key);
        }
        "sweep-all" => p.pick = None,
        "sweep-reset" => p.s.reset(),
        "sweep-drag" => _ = p.s.drag(a as usize, b),
        "sweep-drop" => p.s.drop_knob(),
        "sweep-guess" => p.s.guessing(a > 0.),
        "sweep-draw" => {
            let (w, h) = p.size;
            let to = scope(p).and_then(|(v, look)| v.point_at(look.win, w, h, a, b));
            if let Some((t, v)) = to {
                p.s.draw(t, v);
            }
        }
        "sweep-wipe" => p.s.wipe(),
        "sweep-open" => p.s.open(),
        _ => {}
    }
}

/// 要畫的曲線和看哪一段；這個組合沒有算是 None
fn scope(p: &Panel) -> Option<(ds::Scope, ds::Look)> {
    ds::of_sweep(&p.s, p.pick)
}

/// 曲線畫進 w×h（CSS 像素），dpr 倍出 PNG；沒開著、這個組合沒有算是 None
pub fn png(w: f64, h: f64, dpr: f64) -> Option<Vec<u8>> {
    if !(w >= 1.0 && h >= 1.0 && dpr > 0.0) {
        return None;
    }
    let mut g = lock(&STATE);
    let Chip { doc, sweep, .. } = &mut *g;
    let p = sweep.as_mut()?;
    p.over(doc.as_ref()?)?;
    p.size = (w, h);
    let (view, look) = scope(p)?;
    drop(g);
    super::png(
        w,
        h,
        dpr,
        &view.prims(&look, w, h, &chip_theme::COLORS, &EstMeasurer),
    )
}

type Lit<'a> = (
    &'a mut da::Circuit,
    &'a Sweep,
    Option<&'static str>,
    (f64, f64),
);

/// 開著的、有動畫資料的那張電路圖（圖在打開範例時就抓好了，這裡只讀本機檔），和曲線現在看哪、畫多大
fn circuit(g: &mut Chip) -> Option<Lit<'_>> {
    let Chip {
        doc, sweep, full, ..
    } = g;
    let p = sweep.as_mut()?;
    let d = doc.as_ref()?;
    p.over(d)?;
    let anim = p.s.anim()?;
    match &mut p.circuit {
        Some(c) => _ = c.player.load(anim),
        None => {
            let x = full.iter().find(|x| x.id == p.ex)?.circuit()?;
            p.circuit = da::Circuit::open(&d.path.parent()?.join(&x.open), anim);
        }
    }
    Some((p.circuit.as_mut()?, &p.s, p.pick, p.size))
}

/// 電路圖本身（不動的部分）畫進 w×h
pub fn circuit_png(w: f64, h: f64, dpr: f64) -> Option<Vec<u8>> {
    if !(w >= 1.0 && h >= 1.0 && dpr > 0.0) {
        return None;
    }
    let mut g = lock(&STATE);
    let (c, ..) = circuit(&mut g)?;
    let cam = da::Circuit::fit(c.player.bounds(), w, h);
    let shapes = c.shapes.clone();
    drop(g);
    let prims = nook_draw::sch::prims(&shapes, &cam, w, h, &chip_theme::SCH, None);
    super::png_on(w, h, dpr, chip_theme::SCH.bg, &prims)
}

/// 疊在電路圖上的這一刻（圖的像素座標，w×h 跟 [`circuit_png`] 一樣）。先過 `dt` 秒；`seek`（0–1）有給就跳過去。
/// `cursor` 是曲線圖上同一刻的 x
pub fn circuit_frame(dt: f64, seek: f64, w: f64, h: f64) -> Value {
    let mut g = lock(&STATE);
    let Some((c, s, pick, size)) = circuit(&mut g) else {
        return Value::Null;
    };
    let (a, b) = c.player.range();
    if (0.0..=1.0).contains(&seek) {
        c.player.seek(a + seek * (b - a));
    } else if dt > 0.0 {
        c.player.step(dt);
    }
    let cam = da::Circuit::fit(c.player.bounds(), w, h);
    let at = |x: f64, y: f64| (cam.ox + x * cam.scale, cam.oy + y * cam.scale);
    let f = c.player.frame();
    let cursor = ds::of_sweep(s, pick).and_then(|(_, l)| ds::x_at(l.win, size.0, c.player.t));
    json!({
        "lines": f.wires.iter().map(|(l, color)| {
            let ((x1, y1), (x2, y2)) = (at(l[0], l[1]), at(l[2], l[3]));
            json!([x1, y1, x2, y2, color])
        }).collect::<Vec<_>>(),
        "dots": f.dots.iter().map(|d| json!(at(d.0, d.1))).collect::<Vec<_>>(),
        // 第四個：0 寫在上面、1 下面、2 右邊
        "labels": f.labels.iter().map(|l| {
            let (x, y) = at(l.x, l.y);
            json!([x, y, l.text, l.side as u8])
        }).collect::<Vec<_>>(),
        "fg": chip_theme::SCH.fg,
        "at": (c.player.t - a) / (b - a),
        "ms": c.player.t / 1e6,
        "cursor": cursor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(name: &str) {
        let mut g = lock(&STATE);
        g.doc = Some(Doc {
            ex: Some("inv".into()),
            path: Path::new("/x/eda/1").join(name),
            body: Body::Src(colored("module inv;\nendmodule")),
        });
    }

    fn inv() {
        let run = |i: u32, d: f64| {
            json!({"at": [i], "t": [0, 0.1, 1],
                   "signals": [{"name": "A", "input": true, "v": [0, 1.8, 1.8]},
                               {"name": "Y", "v": [1.8, 1.8, 0]}],
                   "measure": {"delay_fall_ps": d, "fall_ps": d},
                   "marks": [{"kind": "delay_fall", "t0": 0.1, "t1": 0.1 + d / 1000.}]})
        };
        let ex: Example = serde_json::from_value(json!({
            "id": "inv", "title": "反相器", "files": [{"name": "inv.v"}, {"name": "inv.sch"}],
            "sweep": {"cell": "inv", "vdd": 1.8, "corner": "tt", "temp_c": 27,
                "knobs": [{"key": "load", "name": "負載", "unit": "fF", "values": [5, 20, 50], "start": 0}],
                "runs": [run(0, 30.), run(1, 90.)]}
        }))
        .unwrap();
        lock(&STATE).full = vec![ex];
        open("inv.v");
    }

    /// 上面蓋著曲線：看的不是「自己寫」，問 Natasha 不帶框裡的字
    #[test]
    fn 蓋著改數值_不帶他寫的字() {
        let _g = crate::test_global();
        crate::chip::forget();
        journey::forget();
        inv();
        lock(&STATE).full[0].write = serde_json::from_value(json!({
            "design": "inv", "module": "inv", "title": "寫一個反相器", "task": "反過來",
            "stub": "module inv;\nendmodule\n", "tests": "0 和 1"}))
        .unwrap();
        crate::chip::act("write-on", 0., 0.);
        let mine = || write::mine(&lock(&STATE));
        assert!(mine().is_some());
        {
            let mut g = lock(&STATE);
            let Chip {
                sweep, full, doc, ..
            } = &mut *g;
            get(sweep, full, "inv").unwrap().on = doc.as_ref().map(|d| d.path.clone());
        }
        assert!(mine().is_none());
        crate::chip::forget();
    }

    // mutation：答完不擺過去 → at 還在一開始；蓋著的時候曲線先出來 → 答案先看到；離開動手題不收 → 還蓋在原始碼上
    #[test]
    fn 動手題看曲線的_先蓋著_答完撥到那一組() {
        let _g = crate::test_global();
        crate::chip::forget();
        journey::forget();
        inv();
        {
            let labs = json!([
                {"id": "more", "kind": "predict", "q": "會怎樣？", "options": ["快", "慢"], "sweep": [1], "source": "https://a.b/c"},
                {"id": "why", "kind": "debug", "q": "？", "options": ["1"], "sweep": [1]}
            ]);
            let mut g = lock(&STATE);
            g.full[0].labs = serde_json::from_value(labs).unwrap();
        }
        let v = open_labs("inv", None);
        assert_eq!(
            (&v["labs"], &v["drill"]["curve"]),
            (&json!(true), &json!(true))
        );
        assert_eq!(
            (&v["drill"]["covered"], &v["sweep"]["on"]),
            (&json!(true), &json!(false))
        );
        assert!(v["drill"]["source"].is_null(), "還沒答不給看");
        let v = crate::chip::act("lab-peek", 0., 0.);
        assert_eq!(
            (&v["sweep"]["on"], &v["sweep"]["knobs"][0]["at"]),
            (&json!(true), &json!(0))
        );
        journey::tests::judged("more", 1, true);
        let v = crate::chip::act("lab-look", 0., 0.);
        assert_eq!(v["sweep"]["knobs"][0]["at"], 1);
        assert_eq!(
            (&v["drill"]["look"], &v["drill"]["source"]),
            (&json!(true), &json!("https://a.b/c"))
        );
        assert!(png(300., 200., 1.).is_some());
        let v = crate::chip::act("lab-go", 1., 0.);
        assert_eq!(
            (&v["sweep"]["on"], &v["sweep"]["knobs"][0]["at"]),
            (&json!(true), &json!(0)),
            "下一題回一開始"
        );
        let v = crate::chip::act("lab-off", 0., 0.);
        assert!(v["drill"].is_null() && v["sweep"]["on"] == false);
        crate::chip::forget();
        journey::forget();
    }

    // mutation：不看開的是哪種檔 → 看得到原始碼的也被曲線蓋住；別的範例也開 → 蓋錯
    #[test]
    fn 先開的是電路圖_有曲線就先看曲線() {
        let _g = crate::test_global();
        crate::chip::forget();
        inv();
        assert!(!instead(&mut lock(&STATE), "inv"), "原始碼看得到，不蓋");
        open("inv.sch");
        // 真的打開一張電路圖：硬塞別種內容的話，認錯種類也照樣綠
        let dir = std::env::temp_dir().join(format!("nook-sweep-sch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("inv.sch");
        std::fs::write(&file, "v {xschem version=3.4.5}\nN 0 0 100 0 {lab=A}\n").unwrap();
        let real = crate::chip::sch::open(&file).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        lock(&STATE).doc.as_mut().unwrap().body = Body::Sch(Box::new(real));
        assert_eq!(view()["kind"], "sch");
        assert!(!instead(&mut lock(&STATE), "other"));
        assert!(instead(&mut lock(&STATE), "inv"));
        assert_eq!(view()["sweep"]["on"], true);
        // 關掉曲線看得到電路圖
        let v = crate::chip::act("sweep-off", 0., 0.);
        assert_eq!(
            (&v["kind"], &v["sweep"]["on"]),
            (&json!("sch"), &json!(false))
        );
        lock(&STATE).full[0].sweep = None;
        lock(&STATE).sweep = None;
        assert!(!instead(&mut lock(&STATE), "inv"), "沒有曲線的照舊");
        crate::chip::forget();
    }

    // mutation：蓋著時畫的是新的曲線、量測照寫 → 還沒猜就看到答案；手指的位置沒換算 → 畫不上去；拖著每一步都算一次 → 上一格變成剛剛那一點
    #[test]
    fn 先猜再看_和拖拉桿() {
        let _g = crate::test_global();
        crate::chip::forget();
        let sweep: Value =
            serde_json::from_str(include_str!("../../../nook-core/tests/data/rc-charge.json"))
                .unwrap();
        let ex =
            json!({"id": "inv", "title": "電阻電容", "files": [{"name": "inv.v"}], "sweep": sweep});
        lock(&STATE).full = vec![serde_json::from_value(ex).unwrap()];
        open("inv.v");
        let v = &act2("sweep-on", 0., 0.)["sweep"];
        assert_eq!(
            (&v["smooth"], &v["guess"]["can"], &v["guess"]["on"]),
            (&json!(true), &json!(true), &json!(false))
        );
        let first = v["knobs"][0]["text"].as_str().unwrap().to_owned();
        act2("sweep-guess", 1., 0.);
        for x in [0.6, 0.4, 0.2] {
            act2("sweep-drag", 0., x);
        }
        let v = &act2("sweep-drop", 0., 0.)["sweep"];
        assert_eq!(v["guess"]["covered"], true);
        assert_eq!(v["rows"][0]["now"], "？");
        assert_eq!(v["knobs"][0]["at"], -1, "停在中間，哪一格都不亮");
        let say = v["say"].as_str().unwrap();
        assert!(say.contains(&format!("{first} → ")), "從拖之前算：{say}");
        // 沒畫過圖不知道多大：點了不算
        assert_eq!(
            act2("sweep-draw", 150., 60.)["sweep"]["guess"]["drawn"],
            false
        );
        assert!(png(400., 240., 1.).is_some(), "蓋著也有圖可以畫");
        act2("sweep-draw", 120., 180.);
        assert_eq!(
            act2("sweep-open", 0., 0.)["sweep"]["guess"]["covered"],
            true,
            "一點不夠"
        );
        act2("sweep-draw", 200., 60.);
        let v = &act2("sweep-open", 0., 0.)["sweep"];
        assert_eq!(v["guess"]["covered"], false);
        assert_ne!(v["rows"][0]["now"], "？");
        assert!(
            v["say"].as_str().unwrap().starts_with("到一半："),
            "{}",
            v["say"]
        );
        crate::chip::forget();
    }

    // mutation：doing 不看 why → 她以為他還在看曲線；收掉不清 → 回到曲線還說在看推導
    #[test]
    fn 從原理推_她知道他停在哪_收掉就回到曲線() {
        let _g = crate::test_global();
        crate::chip::forget();
        inv();
        assert!(
            crate::chip::leaf("derive").is_null(),
            "沒寫推導的課沒有這一頁"
        );
        crate::chip::leaf_on("derive");
        assert_eq!(crate::chip::doing().unwrap().0, Doing::Look);
        lock(&STATE).full[0].derive =
            serde_json::from_value(json!({"title": "漣波從哪裡來", "md": "### 一\n\n$Q=CV$"}))
                .unwrap();
        assert_eq!(
            view()["leaves"],
            json!([{"key": "derive", "name": "從原理推"}])
        );
        assert!(crate::chip::leaf("derive")["html"]
            .as_str()
            .unwrap()
            .contains("漣波從哪裡來"));
        act2("sweep-on", 0., 0.);
        let say = vec!["正在看「從原理推」：漣波從哪裡來".to_owned()];
        assert_eq!(crate::chip::doing(), Some((Doing::Leaf(Leaf::Derive), say)));
        crate::chip::leaf_on("");
        assert_eq!(crate::chip::doing().unwrap().0, Doing::Sweep);
        crate::chip::forget();
    }

    // mutation：撥了不換 → say、at 不對；換檔不收 → 打開電路圖還蓋著曲線；給 Natasha 的還是原始碼 → 她講錯東西
    #[test]
    fn 改數值_撥了馬上變_換檔就收起來_撥到哪留著() {
        let _g = crate::test_global();
        forget();
        assert!(act2("sweep-on", 0., 0.)["sweep"].is_null());
        inv();
        assert_eq!(view()["sweep"], json!({ "on": false }));
        assert!(png(300., 200., 1.).is_none());

        let v = &act2("sweep-on", 0., 0.)["sweep"];
        assert_eq!((&v["on"], &v["moved"]), (&json!(true), &json!(false)));
        // 剛打開就放大到量的那段
        assert_eq!(
            (&v["near"], &v["rows"][0]["on"]),
            (&json!(true), &json!(true))
        );
        assert_eq!(v["knobs"][0]["cells"], json!(["5 fF", "20 fF", "50 fF"]));
        assert!(png(300., 200., 2.).unwrap().starts_with(b"\x89PNG"));

        let v = &act2("sweep-set", 0., 1.)["sweep"];
        assert_eq!(
            (&v["knobs"][0]["at"], &v["moved"]),
            (&json!(1), &json!(true))
        );
        assert!(v["say"].as_str().unwrap().contains("負載 5 fF → 20 fF"));
        assert!(!v["rows"][0]["before"].is_null());
        let told = seen(None, None).unwrap().text.unwrap();
        assert!(told.contains("他現在撥到：負載 20 fF"), "{told}");

        // 再點同一列看整段；沒有的列、旋鈕、格不動也不當
        assert_eq!(act2("sweep-pick", 0., 0.)["sweep"]["near"], false);
        assert_eq!(act2("sweep-pick", 9., 0.)["sweep"]["near"], false);
        assert_eq!(act2("sweep-set", 9., 9.)["sweep"]["knobs"][0]["at"], 1);

        // 沒算的組合：說一聲、沒有圖
        let v = &act2("sweep-set", 0., 2.)["sweep"];
        assert_eq!(v["say"], "這個組合沒有算，換一格看看");
        assert!(png(300., 200., 1.).is_none());
        act2("sweep-set", 0., 1.);

        open("inv.sch");
        assert_eq!(view()["sweep"], json!({ "on": false }));
        // 換回來不會自己跳出來；再打開還在剛才那格
        open("inv.v");
        assert_eq!(view()["sweep"]["on"], false);
        assert_eq!(act2("sweep-on", 0., 0.)["sweep"]["knobs"][0]["at"], 1);
        assert_eq!(act2("sweep-reset", 0., 0.)["sweep"]["moved"], false);
        assert_eq!(act2("sweep-off", 0., 0.)["sweep"]["on"], false);
        let src = seen(None, None).unwrap().text.unwrap();
        assert!(src.contains("module inv"), "{src}");

        // 在做動手題時打開：題目收起來，不然關掉曲線又冒出來
        let labs: Example = serde_json::from_value(json!({
            "id": "inv", "title": "反相器", "files": [{"name": "inv.v"}],
            "labs": [{"id": "a", "kind": "predict", "wave": "inv.v", "q": "？", "options": ["會", "不會"]}]
        }))
        .unwrap();
        journey::drill(&labs, None).unwrap();
        assert!(journey::drill_view("inv", "inv.v").is_object());
        act2("sweep-on", 0., 0.);
        assert!(journey::drill_view("inv", "inv.v").is_null());
        forget();
        assert!(lock(&STATE).sweep.is_none());
    }

    fn act2(what: &str, a: f64, b: f64) -> Value {
        super::super::act(what, a, b)
    }
}
