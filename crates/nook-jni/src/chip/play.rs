//! 自己撥開關再跑（#1147）：撥了什麼、跑到哪在 `nook_core::play`（電腦版同一份）；這裡接開著的波形，
//! 連網的一步一步由 Kotlin 叫 chipPlay。

use std::time::Duration;

use nook_core::eda::{ViewTime, WaveSave};
use nook_core::play::{Play, Tone};

use super::*;

pub(super) struct Playing {
    pub(super) p: Play,
    /// 從哪個波形開始的（範例原來的那個）
    from: PathBuf,
}

impl Playing {
    /// 開著的就是自己撥的那個波形
    pub(super) fn on(&self, path: &Path) -> Option<&Play> {
        (self.p.wave() == Some(path)).then_some(&self.p)
    }

    pub(super) fn first_file(&self) -> String {
        let n = self.from.file_name().unwrap_or_default();
        n.to_string_lossy().into_owned()
    }
}

/// 照零件在板子上的順序：輸入照撥的畫成開關
pub(super) fn switches(p: &Play, o: &Opened, t: u64, parts: &mut [db::Part]) {
    for (s, d) in o.slots.iter().zip(parts) {
        if let Some(i) = p.input(&o.tree, s) {
            (d.kind, d.bits) = (db::Kind::Switch, p.bits(i, t));
        }
    }
}

/// 在做動手題：波形留給題目，不撥
fn drilling(d: &Doc) -> bool {
    let name = d.path.file_name().unwrap_or_default().to_string_lossy();
    (d.ex.as_deref()).is_some_and(|id| !journey::drill_view(id, &name).is_null())
}

/// 給 Kotlin 的：這個範例不能撥、在做動手題是 null
/// 在撥的時候畫面上那句（輸出是 x 會補一句，所以要讀游標那一刻的值）
pub(super) fn say_now(g: &mut Chip) -> Option<String> {
    let x = g.play.as_ref()?;
    let d = g.doc.as_mut()?;
    let p = x.on(&d.path)?;
    let Body::Wave(o) = &mut d.body else {
        return None;
    };
    let t = o.now();
    let lit = cb::values(&mut o.wave, &o.slots, t).ok()?;
    Some(p.view_at(&o.tree, &o.slots, &lit).say)
}

pub(super) fn json(
    play: Option<&Playing>,
    d: &Doc,
    ex: Option<&Example>,
    o: &Opened,
    say: Option<&str>,
) -> Value {
    if ex.and_then(|x| x.playable()).is_none() || drilling(d) {
        return Value::Null;
    }
    let mine = play.filter(|x| Some(&x.p.ex) == d.ex.as_ref());
    let on = mine.and_then(|x| x.on(&d.path));
    let t = o.now();
    let v = mine.map(|x| x.p.view());
    json!({
        "on": on.is_some(),
        "beat": on.map(|p| format!("第 {} 拍（{}）", p.beat(t), cw::fmt_time(o.scale, t))),
        "tone": v.as_ref().map(|v| match v.tone {
            Tone::Calm => "calm",
            Tone::Stale => "stale",
            Tone::Busy => "busy",
            Tone::Bad => "bad",
        }),
        "say": say.or(v.as_ref().map(|v| v.say.as_str())),
        "pokes": v.as_ref().map(|v| v.pokes.as_slice()),
        "busy": v.as_ref().is_some_and(|v| v.busy),
        "more": v.as_ref().is_some_and(|v| v.can_more),
    })
}

/// 換成同一個範例的另一個波形；`keep` 是照原本勾的訊號、時間
fn show(g: &mut Chip, path: &Path, keep: Option<WaveSave>) -> Result<(), String> {
    let Some(ex) = (g.doc.as_ref())
        .and_then(|d| d.ex.as_deref())
        .and_then(|id| g.full.iter().find(|e| e.id == id))
    else {
        return Ok(());
    };
    let mut body = load(path, Some(ex))?;
    if let (Body::Wave(o), Some(k)) = (&mut body, keep) {
        let v = k.apply(&o.tree, o.scale, o.range);
        if !v.signals.is_empty() {
            o.picked = v.signals.iter().map(|s| s.0).collect();
            o.radix = v.signals.into_iter().collect();
        }
        if let Some(t) = v.time {
            (o.win, o.cursor) = (t.win, t.cursor);
        }
    }
    if let Some(d) = &mut g.doc {
        (d.path, d.body) = (path.to_owned(), body);
    }
    Ok(())
}

/// 不連網的那幾個（說明在 [`super::act`]）
pub(super) fn act(g: &mut Chip, what: &str, a: f64) {
    let Some(d) = g.doc.as_ref().filter(|d| !drilling(d)) else {
        return;
    };
    let to = match what {
        "play-on" => {
            let Some(id) = d.ex.clone() else { return };
            let ex = g.full.iter().find(|e| e.id == id);
            let Some(spec) = ex.and_then(|x| x.playable()).cloned() else {
                return;
            };
            match g.play.as_mut().filter(|x| x.p.ex == id) {
                Some(x) if x.p.wave().is_some() => x.p.wave().map(Path::to_owned),
                _ => {
                    // 先照沒撥過的跑一次，燈才對得上開關
                    let mut p = Play::new(&id, spec);
                    p.run();
                    let from = d.path.clone();
                    g.play = Some(Playing { p, from });
                    None
                }
            }
        }
        "play-off" => (g.play.as_ref())
            .filter(|x| x.on(&d.path).is_some())
            .map(|x| x.from.clone()),
        _ => {
            let Some(p) = g.play.as_mut().map(|x| &mut x.p) else {
                return;
            };
            match what {
                "play-run" => _ = p.run(),
                "play-more" => _ = p.more(),
                "play-clear" => p.clear(),
                "play-remove" => p.remove(a as usize),
                "play-stop" => {
                    if let (Some(id), Ok(api)) = (p.stop(), api()) {
                        std::thread::spawn(move || {
                            if let Err(e) = api.eda_cancel(&id) {
                                eprintln!("nook: {e}");
                            }
                        });
                    }
                }
                _ => {}
            }
            None
        }
    };
    if let Some(Err(e)) = to.map(|p| show(g, &p, None)) {
        g.note = Some(e);
    }
}

/// 送出去、看跑到哪的一步（連網，會先等一下）；沒有要做的是 {"stale":true}。跑完、還在看板子就換成新的波形
pub(super) fn step() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let stale = || json!({ "stale": true });
    let (Some(dir), api) = (DIR.get(), api()) else {
        return stale();
    };
    let api = match api {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let ask = (lock(&STATE).play.as_mut()).and_then(|x| x.p.ask());
    let Some((want, ms)) = ask else {
        return stale();
    };
    std::thread::sleep(Duration::from_millis(ms));
    let got = api.eda_play(&want, dir);
    let mut g = lock(&STATE);
    if LOGIN.load(Ordering::SeqCst) != login {
        return stale();
    }
    let Some(x) = &mut g.play else {
        return stale();
    };
    let was = x.p.wave().map(Path::to_owned);
    if x.p.got(&want, got) {
        arrived(&mut g, was);
    }
    view_of(&mut g)
}

/// 跑完了：去看別的、回原來的波形了就不拉回來
pub(super) fn arrived(g: &mut Chip, was: Option<PathBuf>) {
    let (Some(x), Some(d)) = (&g.play, &g.doc) else {
        return;
    };
    let Some(new) = x.p.wave().map(Path::to_owned) else {
        return;
    };
    let again = was.as_ref() == Some(&d.path);
    if !again && (was.is_some() || d.path != x.from)
        || d.ex.as_ref() != Some(&x.p.ex)
        || drilling(d)
        || g.sweep.as_ref().is_some_and(|s| s.over(d).is_some())
    {
        return;
    }
    let keep = match &d.body {
        Body::Wave(o) if again => {
            let picked: Vec<_> = o.picked.iter().map(|&i| (i, o.rx(i))).collect();
            // 看整段的，換了長度照樣看整段
            let win = if o.win == cw::full_window(o.range) {
                (0, u64::MAX)
            } else {
                o.win
            };
            let t = ViewTime {
                win,
                cursor: o.cursor,
                cursor2: None,
                marks: vec![],
            };
            Some(WaveSave::new(&o.tree, o.scale, &picked, t))
        }
        _ => None,
    };
    if let Err(e) = show(g, &new, keep) {
        g.note = Some(e);
    }
}
