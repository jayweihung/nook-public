//! 自己寫 Verilog 跟標準答案比（#1194）：寫到哪、送出去跑到哪、結果怎麼說在 `nook_core::write`（電腦版同一份）；
//! 這裡交畫面要的字，連網的一步一步由 Kotlin 叫 chipWrite。他打的字只存在這台，不寫進 log；開著這一頁問 Natasha 的那一次會帶上。

use std::time::Duration;

use nook_core::eda::Compare;
use nook_core::write::{self as wr, Tone, Write};

use super::*;

pub(super) struct Panel {
    pub(super) w: Write,
    /// 蓋在哪個檔上面開著；換了檔就收起來，寫的字留著
    on: Option<PathBuf>,
    /// 「看波形」打開的那個檔：標題寫「自己寫：…」
    wave: Option<PathBuf>,
}

impl Panel {
    pub(super) fn off(&mut self) {
        self.on = None;
    }

    /// 蓋在這個檔上面開著
    pub(super) fn over(&self, d: &Doc) -> Option<&Write> {
        (self.on.as_ref() == Some(&d.path) && d.ex.as_ref() == Some(&self.w.ex)).then_some(&self.w)
    }

    /// 開著的是「看波形」打開的那個
    pub(super) fn wave_of(&self, d: &Doc) -> bool {
        self.wave.as_ref() == Some(&d.path)
    }
}

/// 換了檔、關檔：收起來
pub(super) fn settle(g: &mut Chip) {
    let Chip { doc, write, .. } = g;
    let Some(p) = write else { return };
    if !doc.as_ref().is_some_and(|d| p.over(d).is_some()) {
        p.on = None;
    }
}

/// 沒拿過、換了範例就換一份（這台存的字接著用）；這個範例不能寫是 None
fn get<'a>(write: &'a mut Option<Panel>, full: &[Example], id: &str) -> Option<&'a mut Panel> {
    if write.as_ref().is_none_or(|p| p.w.ex != id) {
        let spec = full.iter().find(|e| e.id == id).and_then(|x| x.writable());
        *write = spec.cloned().map(|s| {
            let kept = DIR.get().and_then(|d| wr::saved(d, id));
            Panel {
                w: Write::new(id, s, kept),
                on: None,
                wave: None,
            }
        });
    }
    write.as_mut()
}

fn compare_json(c: &Compare) -> Value {
    json!({
        "head": c.head(),
        "rows": c.rows.iter().map(|r| c.cells(r).into_iter().map(|(t, bad)| json!([t, bad])).collect::<Vec<_>>()).collect::<Vec<_>>(),
        "bad": c.bad,
        "first_bad": c.first_bad,
        "legend": (c.bad > 0).then(|| format!("標紅的：左邊是 {}，右邊是 {}", c.left, c.right)),
    })
}

/// 給 Kotlin 的：這個範例不能寫是 null；能寫但沒開著只有 `{"on":false}`
pub(super) fn json(p: Option<&Panel>, d: &Doc, ex: Option<&Example>) -> Value {
    if ex.and_then(|x| x.writable()).is_none() {
        return Value::Null;
    }
    let Some(w) = p.and_then(|p| p.over(d)) else {
        return json!({ "on": false });
    };
    let s = w.spec();
    let v = w.view();
    json!({
        "on": true,
        "title": if s.title.is_empty() { format!("寫一個 {}", s.module) } else { s.title.clone() },
        "module": s.module,
        "task": s.task,
        "ports_head": format!("模組名字要叫 {}，腳位照這張", s.module),
        "ports": s.port_rows(),
        "tests": s.tests,
        "limits": format!("最多 {} 行、{} KB。寫到一半的存在這台，問 Natasha 時會帶給她看。", wr::MAX_LINES, wr::MAX_BYTES / 1024),
        "code": w.code(),
        "tone": match v.tone {
            Tone::Calm => "calm",
            Tone::Busy => "busy",
            Tone::Good => "good",
            Tone::Bad => "bad",
        },
        "say": v.say,
        "busy": v.busy,
        "stale": v.stale,
        "moved": v.moved,
        "wave": v.wave,
        // 改過的字不再標行：行號可能對不上了
        "errors": v.errors.iter().map(|(l, t)| json!({ "line": l, "text": t })).collect::<Vec<_>>(),
        "marks": if v.stale { vec![] } else { v.errors.iter().map(|e| e.0).filter(|&l| l > 0).collect::<Vec<_>>() },
        "log": v.log,
        "compare": v.compare.as_ref().map(compare_json),
    })
}

/// 框裡的字換了：記下來、存在這台。回 Kotlin 要的那幾個（「重來」能不能按、結果是不是舊的）
pub fn code(text: &str) -> Value {
    let mut g = lock(&STATE);
    let Some(p) = &mut g.write else {
        return json!({});
    };
    if p.w.code() != text {
        p.w.edit(text);
        if let Some(d) = DIR.get() {
            wr::save(d, &p.w.ex, text);
        }
    }
    let v = p.w.view();
    json!({ "moved": v.moved, "stale": v.stale, "tone": v.tone == Tone::Bad, "say": v.say })
}

/// `write-on`、`write-off`、`write-send`、`write-stop`（不等了）、`write-reset`（放回起頭）
pub(super) fn act(g: &mut Chip, what: &str) {
    let Some(d) = &g.doc else { return };
    if what == "write-on" {
        let Some(id) = d.ex.clone() else { return };
        let path = d.path.clone();
        journey::drill_do("lab-off", 0.);
        if let Some(s) = &mut g.sweep {
            s.off();
        }
        if let Some(p) = get(&mut g.write, &g.full, &id) {
            p.on = Some(path);
        }
        return;
    }
    let Some(p) = &mut g.write else { return };
    match what {
        "write-off" => p.on = None,
        "write-send" => _ = p.w.send(),
        "write-reset" => {
            p.w.reset();
            if let Some(d) = DIR.get() {
                wr::save(d, &p.w.ex, p.w.code());
            }
        }
        "write-stop" => {
            if let (Some(id), Ok(api)) = (p.w.stop(), api()) {
                std::thread::spawn(move || {
                    if let Err(e) = api.eda_cancel(&id) {
                        eprintln!("nook: {e}");
                    }
                });
            }
        }
        _ => {}
    }
}

/// 送出去、看跑到哪的一步（連網，會先等一下）；沒有要做的是 {"stale":true}
pub(super) fn step() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let stale = || json!({ "stale": true });
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let ask = (lock(&STATE).write.as_mut()).and_then(|p| p.w.ask());
    let Some((want, ms)) = ask else {
        return stale();
    };
    std::thread::sleep(Duration::from_millis(ms));
    let got = api.eda_write(&want);
    let mut g = lock(&STATE);
    if LOGIN.load(Ordering::SeqCst) != login {
        return stale();
    }
    let Some(p) = &mut g.write else {
        return stale();
    };
    p.w.got(&want, got);
    view_of(&mut g)
}

/// 「看波形」（連網、下載）：標準答案、你的、比對疊在一起的那個波形，換成開著的檔
pub(super) fn wave() -> Value {
    let login = LOGIN.load(Ordering::SeqCst);
    let api = match api() {
        Ok(a) => a,
        Err(e) => return api_err(e),
    };
    let Some(dir) = DIR.get() else {
        return json!({ "error": "找不到快取資料夾，存不了波形" });
    };
    let run = (lock(&STATE).write.as_ref()).and_then(|p| p.w.wave_run().cloned());
    let Some((run, name)) = run.and_then(|r| Some((r.clone(), r.wave()?))) else {
        return json!({ "stale": true });
    };
    let got = api.eda_artifact(&run, name, dir);
    let mut g = lock(&STATE);
    if LOGIN.load(Ordering::SeqCst) != login {
        return json!({ "stale": true });
    }
    let path = match got {
        Ok(p) => p,
        Err(e) => return json!({ "error": e }),
    };
    let Some(ex) = (g.write.as_ref()).and_then(|p| g.full.iter().find(|e| e.id == p.w.ex)) else {
        return json!({ "stale": true });
    };
    let id = ex.id.clone();
    let body = match load(&path, Some(ex)) {
        Ok(b) => b,
        Err(e) => return json!({ "error": e }),
    };
    ROUND.fetch_add(1, Ordering::SeqCst);
    g.doc = Some(Doc {
        ex: Some(id),
        path: path.clone(),
        body,
    });
    if let Some(p) = &mut g.write {
        (p.on, p.wave) = (None, Some(path));
    }
    view_of(&mut g)
}

/// 開著的檔上面在寫：給 Natasha 的只有題目和結果
pub(super) fn tell(g: &Chip, d: &Doc) -> Option<Vec<String>> {
    g.write.as_ref()?.over(d).map(Write::tell)
}

/// 看著「自己寫」時框裡的字（上面蓋著動手題、改數值就不是在寫，同 [`super::doing`] 的先後）
pub(super) fn mine(g: &Chip) -> Option<String> {
    let d = g.doc.as_ref()?;
    let file = d.path.file_name()?.to_string_lossy();
    let drill = (d.ex.as_deref()).and_then(|ex| crate::journey::drill_say(ex, &file));
    if drill.is_some() || g.sweep.as_ref().and_then(|p| p.over(d)).is_some() {
        return None;
    }
    (g.write.as_ref()?.over(d)).map(|w| w.code().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: &str =
        "module mux4(input [1:0] s, output y);\n  assign y = s[0]; // 我寫的祕密\nendmodule\n";

    fn mux4() {
        let ex: Example = serde_json::from_value(json!({
            "id": "mux4", "title": "四選一", "files": [{"name": "mux4.v"}],
            "write": {"design": "mux4", "module": "mux4", "title": "寫一個四選一", "task": "照 s 選一個輸出",
                "ports": [{"name": "s", "dir": "in", "width": 2}, {"name": "y", "dir": "out", "width": 1}],
                "stub": "module mux4(input [1:0] s, output y);\nendmodule\n",
                "tests": "s 從 0 數到 3"}
        }))
        .unwrap();
        let mut g = lock(&STATE);
        g.full = vec![ex];
        g.doc = Some(Doc {
            ex: Some("mux4".into()),
            path: Path::new("/x/eda/1/mux4.v").into(),
            body: Body::Src(colored("module mux4;\nendmodule")),
        });
    }

    // mutation：沒開著也給題目 → on 不是 false；換檔不收 → 還蓋著；doing／seen 帶了字 → 找得到「祕密」
    #[test]
    fn 自己寫_開著才有題目_問_natasha_那一次才帶他寫的字() {
        let _g = crate::test_global();
        super::super::forget();
        mux4();
        assert_eq!(super::super::view()["write"], json!({ "on": false }));
        let v = super::super::act("write-on", 0., 0.);
        let w = &v["write"];
        assert_eq!(
            (&w["on"], &w["title"]),
            (&json!(true), &json!("寫一個四選一"))
        );
        assert_eq!(w["ports"][0], json!(["s", "輸入", "2 位元 [1:0]"]));
        assert_eq!(w["tests"], json!(["s 從 0 數到 3"]));
        assert_eq!((&w["moved"], &w["busy"]), (&json!(false), &json!(false)));
        let c = code(MINE);
        assert_eq!(c["moved"], true);
        assert_eq!(super::super::view()["write"]["code"], MINE);
        let (doing, say) = super::super::doing().unwrap();
        assert_eq!(doing, Doing::Write);
        assert!(say.iter().any(|s| s.contains("寫一個四選一")));
        assert!(!say.join("\n").contains("祕密"));
        let at = super::super::seen(None, None).unwrap();
        assert_eq!((at.text.as_deref(), at.mine), (Some(MINE), true));
        assert_eq!((&at.line, &at.selection), (&None, &None));
        let t = crate::natasha::topic(&json!({"screen": "chip"}).to_string());
        assert!(t["hint"].as_str().unwrap().contains("會帶上"), "{t}");
        assert!(!format!("{at:?}").contains("祕密"));
        // 只算是哪一串：不帶
        let here = json!({"screen": "chip"});
        let c = crate::natasha::seeing_of(&here, false).chip.unwrap();
        assert_eq!((c.text, c.mine), (None, false));
        let here = here.to_string();
        // 太長的先擋：不送出去
        code(&"wire a;\n".repeat(301));
        let long = super::super::seen(None, None).unwrap();
        assert_eq!((long.text, long.mine), (None, true), "太長不帶");
        let t = crate::natasha::topic(&here);
        assert!(t["hint"].as_str().unwrap().contains("不會帶上"), "{t}");
        let v = super::super::act("write-send", 0., 0.);
        assert_eq!(
            (&v["write"]["busy"], &v["write"]["tone"]),
            (&json!(false), &json!("bad"))
        );
        assert!(v["write"]["say"]
            .as_str()
            .unwrap()
            .starts_with("最多 300 行"));
        // 重來放回起頭
        let v = super::super::act("write-reset", 0., 0.);
        assert_eq!(v["write"]["moved"], false);
        // 去看動手題、換檔：收起來，寫的留著
        super::super::act("write-on", 0., 0.);
        super::super::act("lab-go", 0., 0.);
        assert_eq!(super::super::view()["write"]["on"], false);
        super::super::act("write-on", 0., 0.);
        lock(&STATE).doc.as_mut().unwrap().path = Path::new("/x/eda/1/other.v").into();
        assert_eq!(super::super::view()["write"]["on"], false);
        assert!(lock(&STATE).write.is_some());
        super::super::forget();
        assert!(lock(&STATE).write.is_none());
    }
}
