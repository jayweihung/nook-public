//! 自己寫 Verilog、跟標準答案比（#1194）：範例帶 `write` 才有，給題目、接腳和起頭（stub）。他寫好按送出，
//! 後端在沙箱編、跑同一組測試，跟標準答案的波形一段一段比。電腦、手機同一份：送之前先擋（[`check`]）、
//! 送出去和看進度（[`Write::ask`]、[`Write::got`]、連網在 [`Client::eda_write`]）、結果整理成畫面要的（[`Write::view`]）。
//!
//! 他寫的字存在這台（[`save`]、[`saved`]），不寫進 log。[`Write::tell`] 只講題目和結果；
//! 他開著這一頁問 Natasha 的那一次，才另外帶上框裡的字（[`crate::natasha::ChipAt::writing`]）。老師看不到。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;

use crate::api::{check_detail, lenient, ApiError, Client, Result};
use crate::eda::{error_text, log_text, safe_name, Compare, Run, Worker};

pub const FLOW: &str = "write";
/// 後端的上限：最多幾行、幾個位元組（送之前先擋，訊息白話）
pub const MAX_LINES: usize = 300;
pub const MAX_BYTES: usize = 8 * 1024;
/// 送出去之後隔多久看一次；看了 [`QUICK`] 次還沒好就放慢（後端最長 30 秒就停掉）
const LOOK_MS: (u64, u64) = (800, 3000);
const QUICK: u32 = 45;
/// 看了這麼多次還沒好（約 5 秒，平常 3 秒）：說比平常久
const SLOW: u32 = 6;
/// 沒編過、沒跑成時列最後幾行 log
const LOG_LINES: usize = 8;
/// 存在這台的那份最多多大（貼了一大堆也不會塞爆快取）
const KEEP_MAX: usize = 256 * 1024;
static TURN: AtomicU64 = AtomicU64::new(1);

/// 範例的 `write`：題目、模組名、接腳、起頭、測哪些情況
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Spec {
    pub design: String,
    pub module: String,
    pub title: String,
    pub task: String,
    #[serde(deserialize_with = "lenient")]
    pub ports: Vec<Port>,
    pub stub: String,
    /// 測哪些情況：後端給一段字或一串字都收
    #[serde(deserialize_with = "texts")]
    pub tests: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Port {
    pub name: String,
    /// in、out
    pub dir: String,
    pub width: u32,
}

impl Port {
    pub fn dir_text(&self) -> &'static str {
        match self.dir.as_str() {
            "in" | "input" => "輸入",
            "out" | "output" => "輸出",
            "inout" => "雙向",
            _ => "",
        }
    }

    /// `1 位元`、`4 位元 [3:0]`
    pub fn width_text(&self) -> String {
        match self.width {
            0 | 1 => "1 位元".into(),
            w => format!("{w} 位元 [{}:0]", w - 1),
        }
    }
}

/// 一段字照行拆，或一串字；空的不要
fn texts<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let all: Vec<String> = match v {
        serde_json::Value::String(s) => s.lines().map(str::to_owned).collect(),
        serde_json::Value::Array(a) => (a.into_iter())
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect(),
        _ => vec![],
    };
    Ok((all.into_iter())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect())
}

impl Spec {
    /// 讀得懂才出「自己寫」：要有模組名和起頭
    pub fn ok(&self) -> bool {
        !self.module.trim().is_empty() && !self.stub.trim().is_empty()
    }

    /// 接腳表一列：名字、輸入或輸出、幾位元
    pub fn port_rows(&self) -> Vec<[String; 3]> {
        (self.ports.iter())
            .map(|p| [p.name.clone(), p.dir_text().into(), p.width_text()])
            .collect()
    }
}

/// 編不過時後端標的一行（從 1 起；0 是沒說哪一行）
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CodeError {
    pub line: usize,
    pub text: String,
}

/// 送之前先擋：空的、太長的不送（後端也會擋，這裡先說白話）
pub fn check(code: &str) -> std::result::Result<(), String> {
    if code.trim().is_empty() {
        return Err("框裡還沒有東西，寫好再送".into());
    }
    let lines = code.lines().count();
    if lines > MAX_LINES {
        return Err(format!(
            "最多 {MAX_LINES} 行，現在有 {lines} 行：刪掉一些再送"
        ));
    }
    if code.len() > MAX_BYTES {
        let kb = code.len() as f64 / 1024.;
        return Err(format!(
            "最多 {} KB，現在有 {kb:.1} KB：刪掉一些再送",
            MAX_BYTES / 1024
        ));
    }
    Ok(())
}

/// 存在這台的哪裡：`<eda 資料夾>/write/<範例 id>.v`；id 不是安全的檔名就不存
fn keep_path(dir: &Path, ex: &str) -> Option<PathBuf> {
    let name = format!("{ex}.v");
    safe_name(&name).then(|| dir.join("write").join(name))
}

/// 他上次在這個範例寫到哪；沒寫過是 None
pub fn saved(dir: &Path, ex: &str) -> Option<String> {
    let s = std::fs::read_to_string(keep_path(dir, ex)?).ok()?;
    (s.len() <= KEEP_MAX).then_some(s)
}

/// 記下他寫的（只在這台）；存不了就算了，下次從起頭開始
pub fn save(dir: &Path, ex: &str, code: &str) {
    let Some(p) = keep_path(dir, ex).filter(|_| code.len() <= KEEP_MAX) else {
        return;
    };
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, code);
}

/// 要做的一步（連網，交給 [`Client::eda_write`]）
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    turn: u64,
    what: What,
}

#[derive(Clone, PartialEq)]
enum What {
    Send(String, String),
    Look(String),
}

/// 不印他寫的字
impl std::fmt::Debug for What {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            What::Send(ex, code) => write!(f, "Send({ex}, {} 字)", code.chars().count()),
            What::Look(id) => write!(f, "Look({id})"),
        }
    }
}

#[derive(Clone)]
struct Live {
    /// 還沒送到是 None
    id: Option<String>,
    /// 送出去的那份
    code: String,
    status: String,
    worker: Worker,
    looks: u32,
}

/// 畫面上那句是哪種
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Calm,
    Busy,
    /// 全對
    Good,
    Bad,
}

/// 畫面要的：一句結論、在不在跑、哪幾行編不過、log 最後幾行、比對表
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub tone: Tone,
    pub say: String,
    /// 在送、在跑：「送出」換成「不等了」
    pub busy: bool,
    /// 結果是照改之前那份跑的
    pub stale: bool,
    /// 編不過的（第幾行從 1 起、說什麼）
    pub errors: Vec<(usize, String)>,
    /// 沒跑成又沒標哪一行：log 最後幾行（純文字）
    pub log: Vec<String>,
    /// 跟標準答案比的表（跑完才有）
    pub compare: Option<Compare>,
    /// 有疊著看的波形可以打開
    pub wave: bool,
    /// 跟起頭不一樣（「重來」才有用）
    pub moved: bool,
}

/// 一個範例寫到哪、送出去的那次跑到哪
#[derive(Clone)]
pub struct Write {
    pub ex: String,
    spec: Spec,
    code: String,
    /// 上一次跑完的：照哪份字跑的、結果
    done: Option<(String, Box<Run>)>,
    live: Option<Live>,
    bad: Option<String>,
    /// 停掉、重送就換一個號碼（整個 App 不重複）：晚回來的丟掉
    turn: u64,
    asking: bool,
}

impl Write {
    /// `kept` 是這台存的那份；沒有就放起頭
    pub fn new(ex: &str, spec: Spec, kept: Option<String>) -> Write {
        let code = kept.unwrap_or_else(|| spec.stub.clone());
        Write {
            ex: ex.into(),
            spec,
            code,
            done: None,
            live: None,
            bad: None,
            turn: 0,
            asking: false,
        }
    }

    pub fn spec(&self) -> &Spec {
        &self.spec
    }

    /// 框裡現在的字
    pub fn code(&self) -> &str {
        &self.code
    }

    /// 打了字：換成新的；送不出去的那句是講舊的，收掉
    pub fn edit(&mut self, code: &str) {
        if code != self.code {
            self.code = code.to_owned();
            self.bad = None;
        }
    }

    /// 「重來」：放回起頭
    pub fn reset(&mut self) {
        let stub = self.spec.stub.clone();
        self.edit(&stub);
    }

    /// 送出；在跑、送之前就擋下的回 false（擋下的原因在 [`Self::view`]）
    pub fn send(&mut self) -> bool {
        if self.live.is_some() {
            return false;
        }
        if let Err(e) = check(&self.code) {
            self.bad = Some(e);
            return false;
        }
        self.bad = None;
        self.turn = TURN.fetch_add(1, Ordering::Relaxed);
        self.asking = false;
        self.live = Some(Live {
            id: None,
            code: self.code.clone(),
            status: String::new(),
            worker: Worker::default(),
            looks: 0,
        });
        true
    }

    /// 不等了；回要取消哪一筆（還沒送到的是 None）
    pub fn stop(&mut self) -> Option<String> {
        self.turn = TURN.fetch_add(1, Ordering::Relaxed);
        self.asking = false;
        self.live.take()?.id
    }

    /// 下一步要做什麼、先等多久（毫秒）；沒有在跑、上一步還沒回來是 None
    pub fn ask(&mut self) -> Option<(Want, u64)> {
        let l = self.live.as_ref().filter(|_| !self.asking)?;
        self.asking = true;
        let (what, ms) = match &l.id {
            None => (What::Send(self.ex.clone(), l.code.clone()), 0),
            Some(id) => {
                let ms = if l.looks < QUICK {
                    LOOK_MS.0
                } else {
                    LOOK_MS.1
                };
                (What::Look(id.clone()), ms)
            }
        };
        let turn = self.turn;
        Some((Want { turn, what }, ms))
    }

    /// 一步回來了；跑完（不管對錯）是 true
    pub fn got(&mut self, want: &Want, got: Result<Run>) -> bool {
        if want.turn != self.turn {
            return false;
        }
        self.asking = false;
        let Some(l) = &mut self.live else {
            return false;
        };
        l.looks += 1;
        self.bad = None;
        match got {
            Ok(r) if r.active() => {
                l.id = Some(r.id);
                l.status = r.status;
                if let Some(w) = r.worker {
                    l.worker = w;
                }
                false
            }
            Ok(r) => {
                let code = std::mem::take(&mut l.code);
                self.live = None;
                self.done = Some((code, Box::new(r)));
                true
            }
            Err(e) if l.id.is_none() => {
                self.live = None;
                self.bad = Some(match e {
                    // 後端說哪裡不行（例如用了不能用的 $system）：照原話
                    ApiError::Refused(_, d) => d,
                    ApiError::Http(429) => "剛剛送太多次了，等前面的跑完再送".into(),
                    e => format!("沒送成：{}", error_text(&e)),
                });
                false
            }
            Err(e) => {
                l.looks = l.looks.max(QUICK);
                self.bad = Some(format!("讀不到結果（{}），過幾秒自己再試", error_text(&e)));
                false
            }
        }
    }

    /// 上一次跑完、有波形的那筆（「看波形」下載它）
    pub fn wave_run(&self) -> Option<&Run> {
        let (_, r) = self.done.as_ref()?;
        r.wave().is_some().then_some(&**r)
    }

    /// 在送、在跑
    pub fn busy(&self) -> bool {
        self.live.is_some()
    }

    fn live_say(l: &Live) -> String {
        match l.status.as_str() {
            "queued" if !l.worker.online || l.worker.busy => format!("排隊中。{}", l.worker.text()),
            "queued" => "排隊中，馬上就輪到".into(),
            _ if l.looks >= SLOW => "比平常久，還在跑：最多 30 秒，停不下來會自己停掉".into(),
            "running" => "在編譯、跑測試…通常 3 秒".into(),
            _ => "送出去了…".into(),
        }
    }

    pub fn view(&self) -> View {
        let mut v = View {
            tone: Tone::Calm,
            say: "寫好按「送出」：會用同一組測試跟標準答案比".into(),
            busy: self.live.is_some(),
            stale: false,
            errors: vec![],
            log: vec![],
            compare: None,
            wave: self.wave_run().is_some(),
            moved: self.code != self.spec.stub,
        };
        if let Some((code, r)) = &self.done {
            v.stale = *code != self.code;
            (v.tone, v.say) = verdict(r);
            v.compare = r.compare.clone().filter(|_| r.status == "done");
            if r.status == "failed" {
                v.errors = (r.errors.iter())
                    .map(|e| (e.line, log_text(&e.text).trim().to_owned()))
                    .filter(|e| !e.1.is_empty())
                    .collect();
            }
            if v.errors.is_empty() && matches!(r.status.as_str(), "failed" | "done") {
                v.log = tail(r.log_tail.as_deref().unwrap_or_default());
                // 跑完了就不用列 log（除非沒有比對結果）
                if r.status == "done" && r.compare.is_some() {
                    v.log.clear();
                }
            }
        }
        if let Some(l) = &self.live {
            (v.tone, v.say) = (Tone::Busy, Self::live_say(l));
        }
        if let Some(b) = &self.bad {
            (v.tone, v.say) = (Tone::Bad, b.clone());
        }
        v
    }

    /// 給 Natasha 看的：在寫哪一題、結果怎樣。這裡不帶他寫的字
    pub fn tell(&self) -> Vec<String> {
        let s = &self.spec;
        let title = if s.title.is_empty() {
            &s.module
        } else {
            &s.title
        };
        let mut out = vec![format!("他在「自己寫」：{title}（模組 {}）", s.module)];
        if !s.task.is_empty() {
            out.push(format!("題目：{}", s.task));
        }
        let v = self.view();
        out.push(format!("現在：{}", v.say));
        crate::natasha::fold(out)
    }
}

/// 跑完的那筆：一句結論
fn verdict(r: &Run) -> (Tone, String) {
    match r.status.as_str() {
        "done" => match &r.compare {
            Some(c) if c.total == 0 => (Tone::Bad, "跑完了，可是沒有比到任何一段".into()),
            Some(c) if c.ok && c.bad == 0 => {
                let mut s = format!("全對：{} 段都跟標準答案一樣", c.total);
                if c.unknown > 0 {
                    s += &format!("（{} 段還沒有值，不算）", c.unknown);
                }
                (Tone::Good, s)
            }
            Some(c) => {
                let mut s = format!("有 {} 段跟標準答案不一樣（共 {} 段）", c.bad, c.total);
                if let Some(t) = c.first_bad {
                    s += &format!("：從 {t} {} 的 {} 開始", c.unit, c.bad_names(t));
                }
                (Tone::Bad, s)
            }
            None => (Tone::Bad, "跑完了，可是沒拿到比對結果".into()),
        },
        "failed" if !r.errors.is_empty() => {
            let mut lines: Vec<usize> = (r.errors.iter())
                .filter(|e| e.line > 0 && !log_text(&e.text).trim().is_empty())
                .map(|e| e.line)
                .collect();
            lines.sort_unstable();
            lines.dedup();
            let at = lines.iter().map(usize::to_string).collect::<Vec<_>>();
            match at.len() {
                0 => (Tone::Bad, "編不過：看下面的說明".into()),
                _ => (Tone::Bad, format!("編不過：第 {} 行要改", at.join("、"))),
            }
        }
        "failed" => {
            let log = r.log_tail.as_deref().unwrap_or_default();
            // 後端自己的話（被擋、記憶體用太多）寫在 [worker] 那行
            let worker = (log.lines().rev()).find_map(|l| l.trim().strip_prefix("[worker]"));
            match worker {
                Some(w) => (Tone::Bad, format!("沒跑成：{}", log_text(w).trim())),
                None => (Tone::Bad, "沒跑成：下面是最後幾行訊息".into()),
            }
        }
        "timeout" => (
            Tone::Bad,
            "程式停不下來，30 秒到了先停掉：看看有沒有停不下來的迴圈，或輸出又接回自己".into(),
        ),
        "cancelled" => (Tone::Calm, "這次停掉了，改好再送".into()),
        s => (Tone::Bad, format!("沒跑成（{s}）")),
    }
}

/// log 最後幾行（拿掉看不見的字、[worker] 前綴、空行）
pub(crate) fn tail(log: &str) -> Vec<String> {
    let t = log_text(log);
    let v: Vec<String> = (t.lines())
        .map(|l| l.trim_end())
        .map(|l| l.strip_prefix("[worker] ").unwrap_or(l).to_owned())
        .filter(|l| !l.trim().is_empty())
        .collect();
    v[v.len().saturating_sub(LOG_LINES)..].to_vec()
}

impl Client {
    /// 送出去，或看跑到哪；POST 的 4xx 帶 detail 時是 [`ApiError::Refused`]（字照後端的寫）
    pub fn eda_write(&self, want: &Want) -> Result<Run> {
        match &want.what {
            What::Send(ex, code) => {
                let body = serde_json::json!({ "design": ex, "flow": FLOW, "code": code });
                (check_detail(self.post("/api/v1/eda/runs", &body)?)?.body_mut())
                    .read_json()
                    .map_err(Into::into)
            }
            What::Look(id) => self.eda_run(id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};

    const STUB: &str =
        "module mux4(input [1:0] s, input [3:0] d, output y);\n  // 在這裡寫\nendmodule\n";
    const MINE: &str = "module mux4(input [1:0] s, input [3:0] d, output y);\n  assign y = d[s];  // 祕密的寫法\nendmodule\n";

    fn spec() -> Spec {
        serde_json::from_value(serde_json::json!({
            "design": "mux4", "module": "mux4", "title": "四選一", "task": "照 s 選 d 的一位送到 y",
            "ports": [{"name": "s", "dir": "in", "width": 2}, {"name": "d", "dir": "in", "width": 4},
                      {"name": "y", "dir": "out", "width": 1}, "壞的"],
            "stub": STUB, "tests": "s 從 0 到 3\n\nd 換幾種"
        }))
        .unwrap()
    }

    fn run(json: serde_json::Value) -> Run {
        serde_json::from_value(json).unwrap()
    }

    /// 送出去、排隊，再回 `last`
    fn ran(w: &mut Write, last: serde_json::Value) {
        assert!(w.send());
        let (a, ms) = w.ask().unwrap();
        assert_eq!(ms, 0);
        assert!(matches!(&a.what, What::Send(ex, c) if ex == "mux4" && c == w.code()));
        assert!(!w.got(
            &a,
            Ok(run(
                serde_json::json!({"id": "r1", "status": "queued", "worker": {"online": true}})
            ))
        ));
        assert_eq!(w.view().say, "排隊中，馬上就輪到");
        let (a, ms) = w.ask().unwrap();
        assert_eq!((&a.what, ms), (&What::Look("r1".into()), LOOK_MS.0));
        assert!(w.got(&a, Ok(run(last))));
    }

    #[test]
    fn 題目讀得懂_測什麼一段字或一串都收() {
        let s = spec();
        assert!(s.ok());
        assert_eq!(s.ports.len(), 3, "壞的那個略過");
        assert_eq!(s.tests, ["s 從 0 到 3", "d 換幾種"]);
        assert_eq!(
            s.port_rows()[1],
            ["d".to_string(), "輸入".into(), "4 位元 [3:0]".into()]
        );
        assert_eq!(s.port_rows()[2][1..], ["輸出".to_string(), "1 位元".into()]);
        let t: Spec =
            serde_json::from_str(r#"{"module":"m","stub":"x","tests":["a"," ",3]}"#).unwrap();
        assert_eq!(t.tests, ["a"]);
        assert!(!serde_json::from_str::<Spec>(r#"{"module":"m"}"#)
            .unwrap()
            .ok());
        assert!(!serde_json::from_str::<Spec>(r#"{"stub":"x"}"#)
            .unwrap()
            .ok());
    }

    #[test]
    fn 送之前先擋_空的太長的() {
        assert_eq!(check("  \n").unwrap_err(), "框裡還沒有東西，寫好再送");
        let long = "wire a;\n".repeat(301);
        assert_eq!(
            check(&long).unwrap_err(),
            "最多 300 行，現在有 301 行：刪掉一些再送"
        );
        let big = format!("// {}\n", "x".repeat(9000));
        assert_eq!(
            check(&big).unwrap_err(),
            "最多 8 KB，現在有 8.8 KB：刪掉一些再送"
        );
        assert!(check(&"wire a;\n".repeat(300)).is_ok());
        let mut w = Write::new("mux4", spec(), None);
        w.edit("");
        assert!(!w.send() && !w.busy());
        assert_eq!(
            (w.view().tone, w.view().say.as_str()),
            (Tone::Bad, "框裡還沒有東西，寫好再送")
        );
        w.edit("x");
        assert_eq!(w.view().tone, Tone::Calm, "打了字就收掉");
    }

    #[test]
    fn 全對() {
        let mut w = Write::new("mux4", spec(), Some(MINE.into()));
        assert_eq!(w.code(), MINE);
        assert!(w.view().moved);
        ran(
            &mut w,
            serde_json::json!({"id": "r1", "status": "done", "log_tail": "[比對] 8 段，兩邊全部一樣\n",
            "artifacts": [{"name": "wave.fst", "size": 1, "sha256": "a"}],
            "compare": {"ok": true, "left": "標準答案", "right": "你的", "unit": "ns", "total": 8, "bad": 0,
                        "signals": [{"name": "y", "width": 1}], "rows": []}}),
        );
        let v = w.view();
        assert_eq!(
            (v.tone, v.say.as_str()),
            (Tone::Good, "全對：8 段都跟標準答案一樣")
        );
        assert!(v.wave && !v.busy && !v.stale && v.log.is_empty());
        assert_eq!(v.compare.unwrap().right, "你的");
        w.edit("module x;endmodule");
        assert!(w.view().stale);
        w.reset();
        assert_eq!((w.code(), w.view().moved), (STUB, false));
    }

    #[test]
    fn 錯了說從哪個時間點開始() {
        let mut w = Write::new("mux4", spec(), None);
        ran(
            &mut w,
            serde_json::json!({"id": "r1", "status": "done",
            "compare": {"ok": false, "left": "標準答案", "right": "你的", "unit": "ns", "total": 8, "bad": 4,
                        "first_bad": 5.0, "signals": [{"name": "s", "input": true}, {"name": "y"}],
                        "rows": [{"t": 5.0, "left": ["1", "1"], "right": ["1", "0"], "bad": [1]}]}}),
        );
        let v = w.view();
        assert_eq!(v.tone, Tone::Bad);
        assert_eq!(
            v.say,
            "有 4 段跟標準答案不一樣（共 8 段）：從 5 ns 的 y 開始"
        );
        assert!(!v.wave, "沒有波形檔就不給看");
    }

    #[test]
    fn 編不過標在那一行() {
        let mut w = Write::new("mux4", spec(), None);
        ran(
            &mut w,
            serde_json::json!({"id": "r1", "status": "failed",
            "log_tail": "你的程式 第 2 行： syntax error\n",
            "errors": [{"line": 2, "text": "syntax error"}, {"line": 2, "text": "Syntax error in continuous assignment"},
                       {"line": 0, "text": "\u{202e}1 error(s)"}, {"line": 4, "text": "  "}]}),
        );
        let v = w.view();
        assert_eq!(v.say, "編不過：第 2 行要改");
        assert_eq!(
            v.errors,
            [
                (2, "syntax error".to_string()),
                (2, "Syntax error in continuous assignment".into()),
                (0, "1 error(s)".into())
            ]
        );
        assert!(v.log.is_empty() && v.compare.is_none());
    }

    #[test]
    fn 沒標哪一行就列_log_最後幾行() {
        let mut w = Write::new("mux4", spec(), None);
        let log = format!(
            "{}Killed\n[worker] 記憶體用太多，停掉了：陣列或 generate 的數量改小\n",
            "x\n".repeat(20)
        );
        ran(
            &mut w,
            serde_json::json!({"id": "r1", "status": "failed", "log_tail": log, "errors": []}),
        );
        let v = w.view();
        assert_eq!(
            v.say,
            "沒跑成：記憶體用太多，停掉了：陣列或 generate 的數量改小"
        );
        assert_eq!(v.log.len(), LOG_LINES);
        assert_eq!(
            v.log[LOG_LINES - 2..],
            [
                "Killed".to_string(),
                "記憶體用太多，停掉了：陣列或 generate 的數量改小".into()
            ]
        );
        let mut w = Write::new("mux4", spec(), None);
        ran(
            &mut w,
            serde_json::json!({"id": "r1", "status": "failed", "log_tail": "/etc/hostname:1: syntax error\nI give up.\n"}),
        );
        assert_eq!(w.view().say, "沒跑成：下面是最後幾行訊息");
        assert_eq!(
            w.view().log,
            ["/etc/hostname:1: syntax error", "I give up."]
        );
    }

    #[test]
    fn 停不下來() {
        let mut w = Write::new("mux4", spec(), None);
        ran(
            &mut w,
            serde_json::json!({"id": "r1", "status": "timeout", "log_tail": "spam\n"}),
        );
        let v = w.view();
        assert!(
            v.say.starts_with("程式停不下來，30 秒到了先停掉"),
            "{}",
            v.say
        );
        assert!(v.compare.is_none() && v.log.is_empty() && !v.wave);
    }

    #[test]
    fn 後端擋下照原話_送太多_讀不到會再試() {
        let mut w = Write::new("mux4", spec(), None);
        w.send();
        let (a, _) = w.ask().unwrap();
        let why = "第 2 行有 $system，這裡只能用 $signed、$unsigned、$clog2、$bits、$display";
        w.got(&a, Err(ApiError::Refused(422, why.into())));
        assert_eq!(
            (w.view().tone, w.view().say.as_str(), w.busy()),
            (Tone::Bad, why, false)
        );
        w.send();
        let (a, _) = w.ask().unwrap();
        w.got(&a, Err(ApiError::Http(429)));
        assert_eq!(w.view().say, "剛剛送太多次了，等前面的跑完再送");
        w.send();
        let (a, _) = w.ask().unwrap();
        assert!(w.ask().is_none(), "一次只問一件");
        w.got(
            &a,
            Ok(run(serde_json::json!({"id": "r9", "status": "running"}))),
        );
        assert_eq!(w.view().say, "在編譯、跑測試…通常 3 秒");
        let (a, _) = w.ask().unwrap();
        w.got(&a, Err(ApiError::Http(502)));
        assert!(w.busy() && w.view().say.starts_with("讀不到結果"));
        let (a, ms) = w.ask().unwrap();
        assert_eq!(ms, LOOK_MS.1, "讀不到就放慢");
        w.got(
            &a,
            Ok(run(serde_json::json!({"id": "r9", "status": "running"}))),
        );
        assert!(w.view().say.starts_with("比平常久"), "{}", w.view().say);
        // 停掉之後晚回來的不算
        let (a, _) = w.ask().unwrap();
        assert_eq!(w.stop().as_deref(), Some("r9"));
        assert!(!w.got(
            &a,
            Ok(run(serde_json::json!({"id": "r9", "status": "done"})))
        ));
        assert!(!w.busy() && w.view().compare.is_none());
    }

    #[test]
    fn 給_natasha_的不帶他寫的字() {
        let mut w = Write::new("mux4", spec(), Some(MINE.into()));
        ran(
            &mut w,
            serde_json::json!({"id": "r1", "status": "failed", "errors": [{"line": 2, "text": "syntax error"}]}),
        );
        let t = w.tell().join("\n");
        assert!(t.contains("四選一") && t.contains("第 2 行要改"), "{t}");
        assert!(!t.contains("assign") && !t.contains("祕密"), "{t}");
        w.send();
        let (a, _) = w.ask().unwrap();
        assert!(!format!("{a:?}").contains("祕密"), "Debug 不印他寫的");
    }

    #[test]
    fn 存在這台_下次接著寫() {
        let dir = std::env::temp_dir().join(format!("nook-write-{}", std::process::id()));
        assert_eq!(saved(&dir, "mux4"), None);
        save(&dir, "mux4", MINE);
        assert_eq!(saved(&dir, "mux4").as_deref(), Some(MINE));
        save(&dir, "../x", MINE);
        assert!(!dir.parent().unwrap().join("x.v").exists());
        assert_eq!(saved(&dir, "../x"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 送的是範例和字_422_照後端的話() {
        let mut w = Write::new("mux4", spec(), Some(MINE.into()));
        w.send();
        let (a, _) = w.ask().unwrap();
        let detail = r#"{"detail":"第 1 行有 ` ，這裡不能用（include、define 都不用寫）"}"#;
        let ok = r#"{"id":"r1","status":"queued"}"#;
        let (base, asked) = serve_many(vec![
            reply(
                "422 Unprocessable Entity",
                "Content-Type: application/json\r\n",
                detail.as_bytes(),
            ),
            reply("200 OK", "", ok.as_bytes()),
        ]);
        let c = client(&base);
        let Err(ApiError::Refused(422, why)) = c.eda_write(&a) else {
            panic!("422 要帶 detail")
        };
        assert_eq!(why, "第 1 行有 ` ，這裡不能用（include、define 都不用寫）");
        assert_eq!(c.eda_write(&a).unwrap().id, "r1");
        let sent = asked.join().unwrap().remove(0);
        assert!(sent.starts_with("post /api/v1/eda/runs "), "{sent}");
        let body: serde_json::Value =
            serde_json::from_str(&sent[sent.find('{').unwrap()..]).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"design": "mux4", "flow": "write", "code": MINE})
        );
    }
}
