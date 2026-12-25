//! 送去訓練（#1195）：設計台旋鈕選的這份設定送到家裡的訓練機（後端 `/api/v1/eda/runs`，`flow` 是 train），
//! 看排隊、練到第幾步、loss，練好下載模型檔交給 [`super::own`] 寫字。電腦、手機同一份：
//! 送之前先擋（[`ready`]）、送出去和看進度（[`Trainer::ask`]、[`Trainer::got`]，連網在 [`Client::eda_train`]）、
//! 畫面要的字（[`Trainer::view`]）都在這裡，畫面只畫。
//!
//! 資安的條件：只送旋鈕選的設定（[`super::Config::export_value`] 那幾個鍵），不收打的字、不載入檔案、不取名；
//! 送太多次（429）說還要等多久；有一筆在送、排隊、在練、在停的時候，取消一定按得到。
//! 在跑的那筆 id 記在這台（[`keep`]），關掉 App 再開接著看；登出時跟晶片的下載一起刪。
//! 送出去卻沒收到回覆（連不上、逾時、5xx、回覆讀不懂）不直接說沒送成：先查自己的訓練清單
//! （`GET /eda/runs?design=llm`），有在跑的就接上，取消才按得到、也不會再送一筆。
//! 打開頁面手上沒有在跑的、一筆練完之後，也各查一次（換了裝置、清了快取、兩筆以上都接得回來）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};
use ureq::http::Response;
use ureq::Body;

use super::desk::{bytes, comma, secs};
use super::run::{most_bytes, unsupported};
use super::{Config, Desk};
use crate::api::{check, ApiError, Client};
use crate::eda::{error_text, log_text, Run, POLL_SECS};
use crate::links::safe_id;

pub const FLOW: &str = "train";
pub const DESIGN: &str = "llm";
/// 訓練資料（後端現在只有 shakespeare_char 一份）有幾種字：詞表要一樣，不一樣後端會退回。後端多了別的資料要跟著改
pub const DATA_VOCAB: u32 = 65;
/// 訓練機的顯示卡記憶體上限（後端照這個擋）
pub const GPU_BYTES: u128 = 7 << 30;
/// 按了取消到真的停下，最多大約這麼久：訓練機下一次回報才收得到
pub const STOP_SECS: u64 = 22;
/// 拿來寫字要的三個檔：設定、模型、詞表（[`super::own::Own::open`] 吃這三個）
pub const FILES: [&str; 3] = ["config.json", "model.safetensors", "vocab.json"];
/// 設定、詞表、metrics.json 最多多大
const SMALL: u64 = 1 << 20;
/// 模型檔最多多大（照設計算的上限再大也不收）
const MODEL_MAX: u64 = 4 << 30;
/// 在停的時候隔多久看一次
const STOP_LOOK_MS: u64 = 2000;
static TURN: AtomicU64 = AtomicU64::new(1);

/// 送之前先擋：設定不能用、這版還不能練的、一定放不進訓練機的。可以送就交出要放進 body 的設定
pub fn ready(desk: &Desk) -> Result<Value, String> {
    let c = desk
        .current()
        .ok_or("現在的設定不能用：先按上面的「改成…」，再送去訓練")?;
    if let Some(what) = unsupported(&c) {
        return Err(format!(
            "這個設計還不能訓練：{what}。這一版只練 Pre-LN、沒有 QK-norm、一般前饋（不是 MoE）、不用 MLA、不用滑動窗"
        ));
    }
    let least = 16 * c.params().total();
    if least > GPU_BYTES {
        return Err(format!(
            "模型太大：光是權重和優化器就要 {}，訓練機的顯示卡只有 {}。把層數、寬度或詞表調小再送",
            bytes(least),
            bytes(GPU_BYTES)
        ));
    }
    if c.vocab != DATA_VOCAB {
        return Err(format!(
            "詞表要是 {DATA_VOCAB}：訓練資料是莎士比亞的字元，只有 {DATA_VOCAB} 種字。把 vocab_size 撥到 {DATA_VOCAB}，或從「小字母模型」開始"
        ));
    }
    Ok(c.export_value())
}

/// 送得出去、但可能放不下：照設計台的 micro-batch 估的訓練記憶體超過上限（後端照它實際的批次再算，太大會退回並說原因）
pub fn hint(desk: &Desk) -> Option<String> {
    let c = desk.current()?;
    let all: u128 = c.train_memory().iter().sum();
    (all > GPU_BYTES && 16 * c.params().total() <= GPU_BYTES).then(|| {
        format!(
            "照設計台的批次估，訓練要 {}，可能超過訓練機的 {}；送出去後端會照它的批次再算一次，放不下會退回並說原因",
            bytes(all),
            bytes(GPU_BYTES)
        )
    })
}

/// 後端回的一筆：晶片那套 [`Run`]，加上訓練才有的進度、結果、模型網址
#[derive(Clone, Debug, Default)]
pub struct Got {
    pub run: Run,
    /// 在練的時候：step、loss（可能沒有）
    pub progress: Value,
    /// 練完（或停下）：status、reason、steps、tokens、train_s、params…
    pub result: Value,
    /// null 是沒存下模型
    pub model_url: Option<String>,
    /// 結果沒寫 loss 時，下載的 metrics.json（見 [`Client::eda_train`]）
    pub metrics: Value,
}

impl<'de> Deserialize<'de> for Got {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Got, D::Error> {
        let v = Value::deserialize(d)?;
        // 後端沒有的欄位可能給 null（artifacts、log_tail…）：當作沒給
        let mut bare = v.clone();
        if let Some(o) = bare.as_object_mut() {
            o.retain(|_, x| !x.is_null());
        }
        let run: Run = serde_json::from_value(bare).map_err(serde::de::Error::custom)?;
        let model_url = (v.get("model_url").and_then(Value::as_str))
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        Ok(Got {
            run,
            progress: v.get("progress").cloned().unwrap_or(Value::Null),
            result: v.get("result").cloned().unwrap_or(Value::Null),
            model_url,
            metrics: Value::Null,
        })
    }
}

/// 數字或寫成字的數字
fn num(v: &Value, k: &str) -> Option<f64> {
    let x = v.get(k)?;
    let n = x.as_f64().or_else(|| x.as_str()?.trim().parse().ok())?;
    n.is_finite().then_some(n)
}

fn int(v: &Value, k: &str) -> Option<u64> {
    num(v, k).filter(|n| *n >= 0.).map(|n| n as u64)
}

/// 最後的 loss：數字；一串數字取最後一個；一串 {step, loss} 取最後一個有 loss 的
fn last_loss(v: &Value) -> Option<f64> {
    const KEYS: [&str; 4] = ["final_loss", "loss", "train_loss", "val_loss"];
    match v {
        Value::Number(n) => n.as_f64().filter(|n| n.is_finite()),
        Value::Array(a) => a.iter().rev().find_map(last_loss),
        Value::Object(o) => {
            if let Some(n) = KEYS.iter().find_map(|k| o.get(*k).and_then(last_loss)) {
                return Some(n);
            }
            ["history", "steps", "log", "metrics"]
                .iter()
                .find_map(|k| o.get(*k).and_then(last_loss))
        }
        _ => None,
    }
}

impl Got {
    /// 練到第幾步：結果寫的，沒有就看最後一次的進度
    pub fn steps(&self) -> u64 {
        int(&self.result, "steps")
            .or_else(|| int(&self.progress, "step"))
            .unwrap_or(0)
    }

    /// 最後的 loss：結果、metrics.json、最後一次的進度
    pub fn loss(&self) -> Option<f64> {
        let r = ["loss", "final_loss", "train_loss"]
            .iter()
            .find_map(|k| num(&self.result, k));
        r.or_else(|| last_loss(&self.metrics))
            .or_else(|| num(&self.progress, "loss"))
    }

    /// 為什麼不能拿來寫字；可以是 None
    pub fn unusable(&self) -> Option<String> {
        if self.run.active() {
            return Some("還在練".into());
        }
        if self.steps() == 0 {
            return Some("一步都還沒練到，沒有模型可以拿來寫字".into());
        }
        if self.model_url.is_none() {
            return Some("這次沒有存下模型檔，不能拿來寫字".into());
        }
        let miss: Vec<&str> = (FILES.iter().copied())
            .filter(|n| !self.run.artifacts.iter().any(|a| a.name == *n))
            .collect();
        (!miss.is_empty()).then(|| format!("少了 {}，不能拿來寫字", miss.join("、")))
    }

    fn reason(&self) -> Option<String> {
        let r = self.result.get("reason").and_then(Value::as_str)?;
        let r = log_text(r).trim().to_owned();
        (!r.is_empty()).then_some(r)
    }
}

/// 要做的一步（連網，交給 [`Client::eda_train`]）
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    turn: u64,
    what: What,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    /// 送出去：nook-llm 那份設定
    Send(Value),
    Look(String),
    /// 取消，再讀一次
    Cancel(String),
    /// 查自己的訓練清單，接最新一筆在排隊、在練的（[`Client::eda_train`] 沒有的回空的 [`Got`]）
    Find,
}

/// 沒拿到的原因
#[derive(Debug)]
pub struct Fail {
    pub err: ApiError,
    /// 送太多次（429）：後端說的還要等幾秒
    pub wait: Option<u64>,
    /// 取消已經送到了（只是之後沒讀到）
    pub cancelled: bool,
}

impl From<ApiError> for Fail {
    fn from(err: ApiError) -> Fail {
        Fail {
            err,
            wait: None,
            cancelled: false,
        }
    }
}

#[derive(Clone, Debug)]
struct Live {
    /// 還沒送到是 None
    id: Option<String>,
    config: Value,
    /// 最後一次讀到的
    got: Option<Box<Got>>,
    /// 按取消的時候
    stop: Option<Instant>,
    /// 這次按的取消送出去了（送不到也算，再按一次重送）
    cancel_sent: bool,
    /// 讀不到進度、取消沒送到：說一句，還是會再試
    lost: Option<String>,
    /// 送出去沒收到回覆，正在查清單有沒有這筆：送出時的錯（查過沒有才說沒送成）
    find: Option<String>,
}

/// 畫面上那句是哪種
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Calm,
    Busy,
    Good,
    Bad,
}

/// 畫面要的
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub tone: Tone,
    pub say: String,
    /// 有一筆在送、排隊、在練、在停：取消鈕一定畫出來
    pub busy: bool,
    pub stopping: bool,
    /// 取消鈕上的字
    pub cancel: &'static str,
    /// 「送去訓練」能不能按
    pub send: bool,
    /// 不能送的原因（送之前就擋下、等太多次）
    pub why_not: Option<String>,
    /// 送得出去、但先提醒一句
    pub hint: Option<String>,
    /// 練完的：(名字, 數字)
    pub facts: Vec<(&'static str, String)>,
    /// 練好的可以拿來寫字
    pub usable: bool,
    /// 練完了但不能拿來寫字的原因
    pub unusable: Option<String>,
}

/// 送去訓練的那一筆跑到哪
#[derive(Default)]
pub struct Trainer {
    /// 記在跑的 id 的資料夾（eda 資料夾）；None 是不記
    dir: Option<PathBuf>,
    live: Option<Live>,
    done: Option<Box<Got>>,
    bad: Option<String>,
    /// 送太多次：這之前不能再送；後端沒說等多久是 Some(None)
    wait: Option<Option<Instant>>,
    /// 停掉、重送就換一個號碼：晚回來的丟掉
    turn: u64,
    asking: bool,
    /// 手上沒有在跑的時候查一次清單（打開頁面、一筆練完）：有在跑的就接上，沒有不說話
    seek: bool,
}

/// 記 id 的檔：`<eda 資料夾>/train/last.json`
fn keep_path(dir: &Path) -> PathBuf {
    dir.join("train").join("last.json")
}

/// 上次送去訓練的那筆（關掉 App 前在跑的、或最後練完的）
pub fn kept(dir: &Path) -> Option<String> {
    let v: Value = serde_json::from_slice(&std::fs::read(keep_path(dir)).ok()?).ok()?;
    let id = v.get("id")?.as_str()?.to_owned();
    safe_id(&id).ok().map(|()| id)
}

/// 記下這筆；存不了就算了（下次打開不接著看）
pub fn keep(dir: &Path, id: &str) {
    let p = keep_path(dir);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, json!({ "id": id }).to_string());
}

fn unkeep(dir: &Path) {
    let _ = std::fs::remove_file(keep_path(dir));
}

fn mmss(s: u64) -> String {
    match (s / 60, s % 60) {
        (0, s) => format!("{s} 秒"),
        (m, 0) => format!("{m} 分"),
        (m, s) => format!("{m} 分 {s} 秒"),
    }
}

impl Trainer {
    /// `dir` 是 eda 資料夾（在跑的 id 記在裡面）；之前記了一筆就接著看
    pub fn new(dir: Option<PathBuf>) -> Trainer {
        let mut t = Trainer {
            dir,
            live: None,
            done: None,
            bad: None,
            wait: None,
            turn: TURN.fetch_add(1, Ordering::Relaxed),
            asking: false,
            seek: false,
        };
        match t.dir.as_deref().and_then(kept) {
            Some(id) => t.live = Some(Live::of(id)),
            // 沒記（換了裝置、清了快取、上次沒收到回覆）：查一次有沒有在跑的
            None => t.seek = true,
        }
        t
    }

    /// 要接著連網：有一筆在跑，或要查一次清單
    pub fn wants(&self) -> bool {
        self.live.is_some() || self.seek
    }

    /// 在送、排隊、在練、在停
    pub fn busy(&self) -> bool {
        self.live.is_some()
    }

    /// 畫面上有在數秒的字（正在停幾秒、還要等幾秒才能送）：每秒重畫一次
    pub fn ticking(&self, now: Instant) -> bool {
        self.live.as_ref().is_some_and(|l| l.stop.is_some())
            || matches!(self.waiting(now), Some(Some(_)))
    }

    fn waiting(&self, now: Instant) -> Option<Option<Duration>> {
        match self.wait? {
            None => Some(None),
            Some(t) if t > now => Some(Some(t - now)),
            Some(_) => None,
        }
    }

    /// 送出去；在跑、送之前就擋下的回 false（原因在 [`Self::view`]）
    pub fn send(&mut self, desk: &Desk, now: Instant) -> bool {
        if self.live.is_some() || matches!(self.waiting(now), Some(Some(_))) {
            return false;
        }
        let config = match ready(desk) {
            Ok(c) => c,
            Err(e) => {
                self.bad = Some(e);
                return false;
            }
        };
        // 上一筆的數字和「拿來寫字」收起來：畫面上的都是這一筆的
        (self.bad, self.wait, self.done) = (None, None, None);
        self.turn = TURN.fetch_add(1, Ordering::Relaxed);
        (self.asking, self.seek) = (false, false);
        self.live = Some(Live {
            id: None,
            config,
            ..Live::of(String::new())
        });
        true
    }

    /// 按取消：還沒送到的等送到了再取消（後端已經收下的不能放著不管）。
    /// 回 true 是現在就要送取消（畫面接著叫 [`Self::ask`]）
    pub fn stop(&mut self, now: Instant) -> bool {
        let Some(l) = &mut self.live else {
            return false;
        };
        l.stop.get_or_insert(now);
        (l.cancel_sent, l.lost) = (false, None);
        if l.id.is_none() {
            return false;
        }
        // 正在等的那次讀進度不等了，馬上送取消
        self.turn = TURN.fetch_add(1, Ordering::Relaxed);
        self.asking = false;
        true
    }

    /// 下一步要做什麼、先等多久（毫秒）；沒有在跑、上一步還沒回來是 None
    pub fn ask(&mut self) -> Option<(Want, u64)> {
        if self.asking {
            return None;
        }
        let Some(l) = &self.live else {
            if !self.seek {
                return None;
            }
            self.asking = true;
            let what = What::Find;
            return Some((
                Want {
                    turn: self.turn,
                    what,
                },
                0,
            ));
        };
        let (what, ms) = match &l.id {
            None if l.find.is_some() && l.lost.is_some() => (What::Find, POLL_SECS * 2000),
            None if l.find.is_some() => (What::Find, 0),
            None => (What::Send(l.config.clone()), 0),
            Some(id) if l.stop.is_some() && !l.cancel_sent => (What::Cancel(id.clone()), 0),
            Some(id) if l.stop.is_some() => (What::Look(id.clone()), STOP_LOOK_MS),
            // 剛接回來（還沒讀過）馬上讀
            Some(id) if l.got.is_none() => (What::Look(id.clone()), 0),
            Some(id) if l.lost.is_some() => (What::Look(id.clone()), POLL_SECS * 2000),
            Some(id) => (What::Look(id.clone()), POLL_SECS * 1000),
        };
        self.asking = true;
        Some((
            Want {
                turn: self.turn,
                what,
            },
            ms,
        ))
    }

    /// 一步回來了；練完、停下、失敗（結束了）是 true
    pub fn got(&mut self, want: &Want, got: Result<Got, Fail>, now: Instant) -> bool {
        if want.turn != self.turn {
            return false;
        }
        self.asking = false;
        if want.what == What::Find {
            self.found(got);
            return false;
        }
        let Some(l) = &mut self.live else {
            return false;
        };
        let cancel = matches!(want.what, What::Cancel(_));
        match got {
            Ok(r) => {
                if cancel {
                    l.cancel_sent = true;
                }
                l.lost = None;
                if l.id.is_none() {
                    if let Some(d) = &self.dir {
                        keep(d, &r.run.id);
                    }
                    l.id = Some(r.run.id.clone());
                }
                if r.run.active() || r.run.status.is_empty() {
                    l.got = Some(Box::new(r));
                    return false;
                }
                self.live = None;
                self.done = Some(Box::new(r));
                // 同時送了兩筆以上（別台、上次沒收到回覆的）：再查一次，還有在跑的就接著看
                self.seek = true;
                true
            }
            Err(f) if l.id.is_none() && unsure(&f.err) => {
                // 可能已經收下了：先查清單，確定沒有才說沒送成
                l.find = Some(err_text(&f.err));
                l.lost = None;
                false
            }
            Err(f) if l.id.is_none() => {
                self.live = None;
                if matches!(f.err, ApiError::Http(429) | ApiError::Refused(429, _)) {
                    self.wait = Some(f.wait.map(|s| now + Duration::from_secs(s)));
                    self.bad = None;
                    return false;
                }
                self.bad = Some(match f.err {
                    // 後端說哪裡不行（太大、這版還不能練）：照原話
                    ApiError::Refused(_, d) => d,
                    e => format!("沒送成：{}", err_text(&e)),
                });
                false
            }
            Err(f) if f.err.gone() && !matches!(f.err, ApiError::Http(403)) => {
                // 那筆不在了（被清掉）：不再接著看
                if let Some(d) = &self.dir {
                    unkeep(d);
                }
                self.live = None;
                self.bad = Some("找不到這筆訓練了（可能已經被清掉）".into());
                true
            }
            Err(f) if cancel && !f.cancelled => {
                l.cancel_sent = true;
                l.lost = Some(format!("取消沒送到（{}），再按一次取消", err_text(&f.err)));
                false
            }
            Err(f) => {
                if cancel {
                    l.cancel_sent = true;
                }
                l.lost = Some(format!(
                    "讀不到進度（{}），過幾秒自己再試",
                    err_text(&f.err)
                ));
                false
            }
        }
    }

    /// 查清單回來了：有在跑的就接上（按過取消的接著送取消）；送出時沒收到回覆、清單又沒有，才說沒送成
    fn found(&mut self, got: Result<Got, Fail>) {
        let sure = |r: &Got| !r.run.id.is_empty() && safe_id(&r.run.id).is_ok();
        match (&mut self.live, got) {
            (None, Ok(r)) => {
                self.seek = false;
                if sure(&r) {
                    if let Some(d) = &self.dir {
                        keep(d, &r.run.id);
                    }
                    self.live = Some(Live::of(r.run.id));
                }
            }
            // 沒在等送出的回覆：查不到就算了，不說話
            (None, Err(_)) => self.seek = false,
            (Some(l), Ok(r)) if sure(&r) => {
                if let Some(d) = &self.dir {
                    keep(d, &r.run.id);
                }
                (l.id, l.find, l.lost) = (Some(r.run.id), None, None);
                // 接上就馬上讀一次（按過取消的先送取消）
                (l.got, l.cancel_sent) = (None, false);
            }
            (Some(l), Err(f)) if unsure(&f.err) => {
                let first = l.find.clone().unwrap_or_default();
                l.lost = Some(format!(
                    "不確定送到了沒（{first}），也查不到訓練機的清單（{}），過幾秒再查",
                    err_text(&f.err)
                ));
            }
            (Some(l), _) => {
                let first = l.find.take().unwrap_or_default();
                self.live = None;
                self.bad = Some(format!("沒送成：{first}"));
            }
        }
    }

    /// 練好、可以拿來寫字的那筆
    pub fn usable(&self) -> Option<&Got> {
        let d = self.done.as_deref()?;
        d.unusable().is_none().then_some(d)
    }

    fn live_say(l: &Live, now: Instant) -> String {
        if let Some(t) = l.stop {
            let n = now.saturating_duration_since(t).as_secs();
            if n > STOP_SECS + 10 {
                return format!(
                    "停得比平常久（按了 {}）：還在等訓練機回報，可以再按一次取消",
                    mmss(n)
                );
            }
            return format!(
                "正在停…（按了 {n} 秒；訓練機下一次回報才停得下來，最多約 {STOP_SECS} 秒）"
            );
        }
        let Some(r) = &l.got else {
            return match (&l.id, &l.find) {
                (None, Some(e)) => format!("不確定送到了沒（{e}）：查訓練機有沒有收到…"),
                (None, None) => "送出去了…".into(),
                (Some(_), _) => "接回上次送去訓練的那筆，讀進度中…".into(),
            };
        };
        let w = r.run.worker.clone().unwrap_or_default();
        let reason = log_text(&w.reason).trim().to_owned();
        match r.run.status.as_str() {
            "queued" if !w.online => "排隊中：訓練機離線，等它上線才開始".into(),
            // 訓練機說的原因照原話（例如尖峰時段幾點後才開始）
            "queued" if !reason.is_empty() => format!("排隊中：{reason}"),
            "queued" if w.busy => "排隊中：訓練機在忙前面的，輪到就開始".into(),
            "queued" => "排隊中，馬上就輪到".into(),
            _ => {
                let mut s = match int(&r.progress, "step") {
                    Some(n) => format!("訓練中：第 {} 步", comma(n.into())),
                    None => "訓練中：剛開始".into(),
                };
                if let Some(all) = int(&r.progress, "steps").or_else(|| int(&r.progress, "total")) {
                    s += &format!(" / 共 {} 步", comma(all.into()));
                }
                if let Some(x) = num(&r.progress, "loss") {
                    s += &format!("，loss {x:.3}");
                }
                s
            }
        }
    }

    /// 練完的那筆：一句結論
    fn verdict(r: &Got) -> (Tone, String) {
        let n = comma(r.steps().into());
        let loss = r
            .loss()
            .map(|x| format!("，loss {x:.3}"))
            .unwrap_or_default();
        let took = num(&r.result, "train_s")
            .filter(|s| *s > 0.)
            .map(|s| format!("，花了 {}", secs(s)))
            .unwrap_or_default();
        match r.run.status.as_str() {
            "done" => (Tone::Good, format!("練好了：{n} 步{loss}{took}")),
            "cancelled" => (Tone::Calm, format!("取消，練到第 {n} 步{loss}")),
            "timeout" => (
                Tone::Bad,
                format!("練太久，時間到先停掉了：練到第 {n} 步{loss}"),
            ),
            "failed" => match r.reason() {
                Some(why) => (Tone::Bad, format!("沒練成：{why}")),
                None => (Tone::Bad, "沒練成（訓練機沒說原因）".into()),
            },
            s => (Tone::Bad, format!("沒練成（{s}）")),
        }
    }

    fn facts(r: &Got) -> Vec<(&'static str, String)> {
        let mut v = vec![("步數", comma(r.steps().into()))];
        if let Some(x) = r.loss() {
            v.push(("loss", format!("{x:.3}")));
        }
        if let Some(x) = num(&r.result, "val_loss") {
            v.push(("val loss", format!("{x:.3}")));
        }
        // 沒開始練就停的是 0：不寫「花了 0 微秒」
        if let Some(s) = num(&r.result, "train_s").filter(|s| *s > 0.) {
            v.push(("花了", secs(s)));
        }
        if let Some(n) = int(&r.result, "tokens") {
            v.push(("練了幾個 token", comma(n.into())));
        }
        if let Some(n) = int(&r.result, "params") {
            v.push(("參數", comma(n.into())));
        }
        v
    }

    pub fn view(&self, desk: &Desk, now: Instant) -> View {
        let ready = ready(desk);
        let wait = self.waiting(now);
        let mut v = View {
            tone: Tone::Calm,
            say: "按「送去訓練」：把旋鈕選的這份設定送到家裡的訓練機，練好可以拿來寫字".into(),
            busy: self.live.is_some(),
            stopping: false,
            cancel: "取消訓練",
            send: self.live.is_none() && ready.is_ok() && !matches!(wait, Some(Some(_))),
            why_not: ready.as_ref().err().cloned(),
            hint: hint(desk),
            facts: vec![],
            usable: false,
            unusable: None,
        };
        if let Some(d) = &self.done {
            (v.tone, v.say) = Self::verdict(d);
            v.facts = Self::facts(d);
            v.unusable = d.unusable();
            v.usable = v.unusable.is_none();
        }
        if let Some(w) = wait {
            let say = match w {
                Some(d) => format!(
                    "剛剛送太多次了：再等 {}才能送",
                    mmss(d.as_secs() + u64::from(d.subsec_nanos() > 0))
                ),
                None => "剛剛送太多次了，後端沒說要等多久：等前面那筆練完，或過幾分鐘再送".into(),
            };
            if w.is_some() {
                v.why_not = Some(say.clone());
            }
            (v.tone, v.say) = (Tone::Bad, say);
        }
        if let Some(b) = &self.bad {
            (v.tone, v.say) = (Tone::Bad, b.clone());
        }
        if let Some(l) = &self.live {
            (v.tone, v.say) = (Tone::Busy, Self::live_say(l, now));
            v.stopping = l.stop.is_some();
            if v.stopping {
                v.cancel = "再按一次取消";
            }
            if let Some(lost) = &l.lost {
                (v.tone, v.say) = (Tone::Bad, lost.clone());
            }
        }
        v
    }

    /// 給 Natasha 看的：送去訓練的那筆到哪了
    pub fn tell(&self, desk: &Desk) -> Option<String> {
        if self.live.is_none() && self.done.is_none() && self.bad.is_none() {
            return None;
        }
        Some(format!("送去訓練：{}", self.view(desk, Instant::now()).say))
    }
}

impl Live {
    /// 知道 id 的一筆（接回來的、查到的）：還沒讀過進度
    fn of(id: String) -> Live {
        Live {
            id: Some(id),
            config: Value::Null,
            got: None,
            stop: None,
            cancel_sent: false,
            lost: None,
            find: None,
        }
    }
}

/// 送出去沒拿到確定的答案：沒收到回覆、回覆讀不懂、5xx，後端可能已經收下了。
/// 4xx、要重新登入是確定沒收
fn unsure(e: &ApiError) -> bool {
    match e {
        ApiError::Network(_) | ApiError::Parse(_) | ApiError::TooLarge(_) => true,
        ApiError::Http(s) | ApiError::Refused(s, _) => *s >= 500,
        ApiError::Unauthorized | ApiError::Insecure => false,
    }
}

/// 給畫面的錯誤：登入不能用時不說「模擬」（eda 的字是晶片頁的），其他照 eda
fn err_text(e: &ApiError) -> String {
    match e {
        ApiError::Unauthorized | ApiError::Http(401 | 403) => {
            "要用 Nook 登入（這次的登入不能用），登出再登入一次".into()
        }
        e => error_text(e),
    }
}

/// 讀 4xx 的 detail（字串，或帶 words、message 的物件）和要等多久（Retry-After 或 body 的 retry_after）
fn refused(mut resp: Response<Body>) -> Result<Response<Body>, Fail> {
    let s = resp.status().as_u16();
    // 403 照讀 detail：後端會寫為什麼不收（例如測試帳號只能送哪一份），不是每次都是登入不能用
    if !(400..500).contains(&s) || s == 401 {
        return Ok(check(resp)?);
    }
    let after = (resp.headers().get("retry-after"))
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.trim().parse::<u64>().ok());
    let body = (resp.body_mut().with_config().limit(64 * 1024))
        .read_json::<Value>()
        .unwrap_or(Value::Null);
    let d = body.get("detail").unwrap_or(&Value::Null);
    let text = (d.as_str())
        .or_else(|| d.get("words")?.as_str())
        .or_else(|| d.get("message")?.as_str())
        .or_else(|| d.get("reason")?.as_str())
        .map(|t| log_text(t).trim().to_owned())
        .filter(|t| !t.is_empty());
    let wait = after
        .or_else(|| int(&body, "retry_after"))
        .or_else(|| int(d, "retry_after"));
    let err = match text {
        Some(t) => ApiError::Refused(s, t),
        None => ApiError::Http(s),
    };
    Err(Fail {
        err,
        wait,
        cancelled: false,
    })
}

impl Client {
    /// 送出去、看跑到哪、取消（取消完再讀一次）。練完沒寫 loss 時順便拿 metrics.json
    pub fn eda_train(&self, want: &Want) -> Result<Got, Fail> {
        match &want.what {
            What::Send(model) => {
                let body = json!({ "flow": FLOW, "design": DESIGN, "config": { "model": model } });
                let mut resp = refused(self.post("/api/v1/eda/runs", &body)?)?;
                Ok(resp.body_mut().read_json().map_err(ApiError::from)?)
            }
            What::Look(id) => Ok(self.train_look(id)?),
            What::Find => {
                #[derive(Deserialize)]
                struct List {
                    #[serde(default)]
                    runs: Vec<Value>,
                }
                let l: List = self.get_json("/api/v1/eda/runs", &[("design", DESIGN.into())])?;
                // 讀不懂的那筆略過；兩筆以上接最新的，它結束後會再查
                let newest = (l.runs.into_iter())
                    .filter_map(|v| serde_json::from_value::<Got>(v).ok())
                    .filter(|g| g.run.flow == FLOW && g.run.active())
                    .max_by(|a, b| a.run.created_at.cmp(&b.run.created_at));
                Ok(newest.unwrap_or_default())
            }
            What::Cancel(id) => {
                match self.eda_cancel(id) {
                    // 已經結束了：讀結果就好
                    Ok(()) | Err(ApiError::Http(409) | ApiError::Refused(409, _)) => {}
                    Err(e) => return Err(e.into()),
                }
                self.train_look(id).map_err(|err| Fail {
                    err,
                    wait: None,
                    cancelled: true,
                })
            }
        }
    }

    fn train_look(&self, id: &str) -> crate::api::Result<Got> {
        safe_id(id)?;
        let mut g: Got = self.get_json(&format!("/api/v1/eda/runs/{id}"), &[])?;
        let has = g.run.artifacts.iter().any(|a| a.name == "metrics.json");
        if !g.run.active() && g.loss().is_none() && has {
            // 拿不到不算錯：只是少一個數字
            g.metrics = (self.get_json(
                &format!("/api/v1/eda/runs/{id}/artifacts/metrics.json"),
                &[],
            ))
            .unwrap_or(Value::Null);
        }
        Ok(g)
    }

    /// 拿來寫字：設定、模型、詞表下載到 `dir/train/<id>/`，sha256 核過才交出（順序同 [`FILES`]）。
    /// 模型檔的上限照下載的設定算（[`most_bytes`]）
    pub fn train_files(&self, got: &Got, dir: &Path) -> Result<[PathBuf; 3], String> {
        if let Some(why) = got.unusable() {
            return Err(why);
        }
        let id = &got.run.id;
        safe_id(id).map_err(|e| error_text(&e))?;
        let to = dir.join("train").join(id);
        let fetch = |name: &str, max: u64| {
            let a = (got.run.artifacts.iter())
                .find(|a| a.name == name)
                .ok_or_else(|| format!("這筆沒有 {name}"))?;
            if a.size > max {
                return Err(format!("{name} 有 {}，太大了", bytes(a.size.into())));
            }
            self.eda_fetch_max(
                &format!("/api/v1/eda/runs/{id}/artifacts/{name}"),
                &to,
                name,
                &a.sha256,
                max,
            )
        };
        let config = fetch(FILES[0], SMALL)?;
        let cfg = std::fs::read(&config)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .ok_or("下載的 config.json 讀不懂")
            .and_then(|v| Config::import(&v).map_err(|_| "下載的 config.json 不是設計台的格式"))?;
        let max = u64::try_from(most_bytes(&cfg))
            .unwrap_or(u64::MAX)
            .min(MODEL_MAX);
        let model = fetch(FILES[1], max)?;
        let vocab = fetch(FILES[2], SMALL)?;
        Ok([config, model, vocab])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};
    use crate::llm::PRESETS;

    fn got(v: Value) -> Got {
        serde_json::from_value(v).unwrap()
    }

    /// 送得出去的那個起點：詞表跟訓練資料一樣（[`DATA_VOCAB`]）
    fn desk() -> Desk {
        let mut d = Desk::default();
        d.begin(PRESETS.iter().position(|p| p.key == "letters").unwrap());
        d
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nook-train-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// 送出去，後端收下（排隊）
    fn sent(t: &mut Trainer, now: Instant) {
        assert!(t.send(&desk(), now));
        let (a, ms) = t.ask().unwrap();
        assert_eq!(ms, 0);
        assert!(matches!(&a.what, What::Send(c) if c["format"] == "nook-llm"));
        assert!(t.ask().is_none(), "一次只問一件");
        let q = json!({"id": "run1", "status": "queued", "worker": {"online": true, "busy": false, "reason": ""}});
        assert!(!t.got(&a, Ok(got(q)), now));
    }

    fn look(t: &mut Trainer, back: Value, now: Instant) -> bool {
        let (a, _) = t.ask().unwrap();
        assert_eq!(a.what, What::Look("run1".into()));
        t.got(&a, Ok(got(back)), now)
    }

    #[test]
    fn 送出_排隊_訓練中帶進度_練好() {
        let d = dir("ok");
        let now = Instant::now();
        let mut t = Trainer::new(Some(d.clone()));
        assert!(!t.busy());
        let v = t.view(&desk(), now);
        assert!(v.send && !v.busy && v.why_not.is_none());
        sent(&mut t, now);
        assert_eq!(kept(&d).as_deref(), Some("run1"), "送到了就記下 id");
        let v = t.view(&desk(), now);
        assert_eq!((v.tone, v.say.as_str()), (Tone::Busy, "排隊中，馬上就輪到"));
        assert!(v.busy && !v.send, "在跑的時候取消鈕在、送出不能按");
        let (a, ms) = t.ask().unwrap();
        assert_eq!(ms, POLL_SECS * 1000);
        t.got(
            &a,
            Ok(got(json!({"id": "run1", "status": "running", "progress": {"step": 1200, "loss": 2.3104}}))),
            now,
        );
        assert_eq!(t.view(&desk(), now).say, "訓練中：第 1,200 步，loss 2.310");
        look(
            &mut t,
            json!({"id": "run1", "status": "running", "progress": {"step": 1500, "steps": 5000, "loss": null}}),
            now,
        );
        assert_eq!(
            t.view(&desk(), now).say,
            "訓練中：第 1,500 步 / 共 5,000 步"
        );
        let done = json!({"id": "run1", "status": "done", "model_url": "/api/v1/eda/runs/run1/artifacts/model.safetensors",
            "result": {"status": "done", "steps": 5000, "tokens": 2560000, "train_s": 312.5, "params": 7155360, "loss": 1.4321},
            "artifacts": [{"name": "model.safetensors", "size": 9, "sha256": "a"}, {"name": "config.json", "size": 9, "sha256": "b"},
                          {"name": "vocab.json", "size": 9, "sha256": "c"}, {"name": "metrics.json", "size": 9, "sha256": "d"}]});
        assert!(look(&mut t, done, now));
        assert!(!t.busy());
        // 練完再查一次有沒有別筆在跑：沒有就不說話，練好的數字留著
        let (a, _) = t.ask().unwrap();
        assert_eq!(a.what, What::Find);
        assert!(!t.got(&a, Ok(Got::default()), now));
        assert!(t.ask().is_none() && !t.busy() && !t.wants());
        let v = t.view(&desk(), now);
        assert_eq!(
            (v.tone, v.say.as_str()),
            (Tone::Good, "練好了：5,000 步，loss 1.432，花了 5.21 分")
        );
        assert_eq!(
            v.facts,
            [
                ("步數", "5,000".to_string()),
                ("loss", "1.432".into()),
                ("花了", "5.21 分".into()),
                ("練了幾個 token", "2,560,000".into()),
                ("參數", "7,155,360".into())
            ]
        );
        assert!(v.usable && v.send && v.unusable.is_none());
        assert_eq!(t.usable().unwrap().run.id, "run1");
        // 再送一筆：上一筆的數字收起來，不會跟「排隊中」擺在一起
        assert!(t.send(&desk(), now));
        let v = t.view(&desk(), now);
        assert!(v.facts.is_empty() && !v.usable && t.usable().is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn 訓練機的原因照原話_離線_忙() {
        let now = Instant::now();
        let mut t = Trainer::new(None);
        sent(&mut t, now);
        let q = |w: Value| json!({"id": "run1", "status": "queued", "worker": w});
        look(
            &mut t,
            q(json!({"online": true, "busy": false, "reason": "轉錄尖峰時段，09:30 後才開始"})),
            now,
        );
        assert_eq!(
            t.view(&desk(), now).say,
            "排隊中：轉錄尖峰時段，09:30 後才開始"
        );
        // 沒有原因、沒有的欄位給 null 也讀得懂
        look(
            &mut t,
            json!({"id": "run1", "status": "queued", "artifacts": null, "result": null, "model_url": null,
                "worker": {"online": true, "busy": false, "reason": null}}),
            now,
        );
        assert_eq!(t.view(&desk(), now).say, "排隊中，馬上就輪到");
        look(&mut t, q(json!({"online": false})), now);
        assert_eq!(
            t.view(&desk(), now).say,
            "排隊中：訓練機離線，等它上線才開始"
        );
        look(&mut t, q(json!({"online": true, "busy": true})), now);
        assert_eq!(
            t.view(&desk(), now).say,
            "排隊中：訓練機在忙前面的，輪到就開始"
        );
    }

    #[test]
    fn 取消_正在停_取消的寫練到第幾步_0_步不給載入() {
        let now = Instant::now();
        let mut t = Trainer::new(None);
        sent(&mut t, now);
        look(
            &mut t,
            json!({"id": "run1", "status": "running", "progress": {"step": 0}}),
            now,
        );
        // 正在等下一次讀進度時按取消：那次不等了，馬上送取消
        let (slow, _) = t.ask().unwrap();
        assert!(t.stop(now));
        let (a, ms) = t.ask().unwrap();
        assert_eq!((a.what.clone(), ms), (What::Cancel("run1".into()), 0));
        assert!(
            !t.got(&slow, Ok(got(json!({"id": "run1", "status": "done"}))), now),
            "晚回來的不算"
        );
        t.got(
            &a,
            Ok(got(
                json!({"id": "run1", "status": "running", "progress": {"step": 0}}),
            )),
            now,
        );
        let v = t.view(&desk(), now + Duration::from_secs(5));
        assert!(v.busy && v.stopping && !v.send);
        assert_eq!(v.cancel, "再按一次取消");
        assert_eq!(
            v.say,
            "正在停…（按了 5 秒；訓練機下一次回報才停得下來，最多約 22 秒）"
        );
        assert!(t
            .view(&desk(), now + Duration::from_secs(40))
            .say
            .starts_with("停得比平常久（按了 40 秒）"));
        let (a, ms) = t.ask().unwrap();
        assert_eq!(
            (a.what.clone(), ms),
            (What::Look("run1".into()), STOP_LOOK_MS)
        );
        assert!(t.got(
            &a,
            Ok(got(json!({"id": "run1", "status": "cancelled", "result": {"status": "cancelled", "steps": 0, "train_s": 0}, "model_url": null}))),
            now
        ));
        let v = t.view(&desk(), now);
        assert_eq!((v.tone, v.say.as_str()), (Tone::Calm, "取消，練到第 0 步"));
        assert!(!v.usable && !v.busy);
        assert!(!v.facts.iter().any(|f| f.0 == "花了"), "{:?}", v.facts);
        assert_eq!(
            v.unusable.as_deref(),
            Some("一步都還沒練到，沒有模型可以拿來寫字")
        );
        assert!(t.usable().is_none());
    }

    #[test]
    fn 取消時有練到幾步_沒存模型也不給載入() {
        let r = got(
            json!({"id": "run1", "status": "cancelled", "progress": {"step": 830, "loss": 3.5},
            "result": {"status": "cancelled", "reason": "使用者取消"}, "model_url": null,
            "artifacts": [{"name": "model.safetensors"}, {"name": "config.json"}, {"name": "vocab.json"}]}),
        );
        assert_eq!(
            Trainer::verdict(&r),
            (Tone::Calm, "取消，練到第 830 步，loss 3.500".into())
        );
        assert_eq!(
            r.unusable().as_deref(),
            Some("這次沒有存下模型檔，不能拿來寫字")
        );
        let r = got(
            json!({"id": "run1", "status": "cancelled", "result": {"steps": 830}, "model_url": "/m",
            "artifacts": [{"name": "model.safetensors"}, {"name": "config.json"}, {"name": "vocab.json"}]}),
        );
        assert_eq!(r.unusable(), None, "停下時存了模型，練到的那些可以拿來寫字");
        let r = got(
            json!({"id": "run1", "status": "done", "result": {"steps": 9}, "model_url": "/m",
            "artifacts": [{"name": "model.safetensors"}]}),
        );
        assert_eq!(
            r.unusable().as_deref(),
            Some("少了 config.json、vocab.json，不能拿來寫字")
        );
    }

    #[test]
    fn 還沒送到就按取消_送到了馬上取消() {
        let now = Instant::now();
        let mut t = Trainer::new(None);
        assert!(t.send(&desk(), now));
        let (a, _) = t.ask().unwrap();
        assert!(!t.stop(now), "還不知道 id：等送到");
        assert!(t.view(&desk(), now).stopping);
        t.got(&a, Ok(got(json!({"id": "run1", "status": "queued"}))), now);
        let (a, ms) = t.ask().unwrap();
        assert_eq!((a.what, ms), (What::Cancel("run1".into()), 0));
    }

    #[test]
    fn 取消沒送到再按一次_讀不到進度會再試() {
        let now = Instant::now();
        let mut t = Trainer::new(None);
        sent(&mut t, now);
        assert!(t.stop(now));
        let (a, _) = t.ask().unwrap();
        t.got(&a, Err(ApiError::Network("斷線".into()).into()), now);
        let v = t.view(&desk(), now);
        assert!(v.busy && v.say.starts_with("取消沒送到（"), "{}", v.say);
        assert_eq!(v.cancel, "再按一次取消");
        let (a, _) = t.ask().unwrap();
        assert!(matches!(a.what, What::Look(_)), "沒再按就不重送取消");
        t.got(&a, Err(ApiError::Http(502).into()), now);
        assert!(t.view(&desk(), now).say.starts_with("讀不到進度"));
        assert!(t.stop(now));
        let (a, _) = t.ask().unwrap();
        assert!(matches!(a.what, What::Cancel(_)), "再按一次就再送");
        // 不在了：不再接著看
        t.got(&a, Err(ApiError::Http(404).into()), now);
        assert!(!t.busy());
        assert_eq!(
            t.view(&desk(), now).say,
            "找不到這筆訓練了（可能已經被清掉）"
        );
    }

    /// 送出去，回覆沒收到（逾時）：不說沒送成，接著查清單
    fn timed_out(t: &mut Trainer, now: Instant) {
        assert!(t.send(&desk(), now));
        let (a, _) = t.ask().unwrap();
        assert!(matches!(a.what, What::Send(_)));
        assert!(!t.got(&a, Err(ApiError::Network("timeout".into()).into()), now));
        let v = t.view(&desk(), now);
        assert!(v.busy && !v.send, "查的時候不能再送、取消按得到");
        assert_eq!(
            v.say,
            "不確定送到了沒（連線失敗：timeout）：查訓練機有沒有收到…"
        );
    }

    fn queued(id: &str, at: &str) -> Value {
        json!({"id": id, "flow": "train", "design": "llm", "status": "queued", "created_at": at})
    }

    #[test]
    fn 逾時但後端有收到_接上_取消按得到() {
        let d = dir("lost-sent");
        let now = Instant::now();
        let mut t = Trainer::new(Some(d.clone()));
        timed_out(&mut t, now);
        let (a, ms) = t.ask().unwrap();
        assert_eq!((a.what.clone(), ms), (What::Find, 0));
        // 清單查不到（又斷線）：說一句，過幾秒再查，還是不能送
        assert!(!t.got(&a, Err(ApiError::Http(502).into()), now));
        let v = t.view(&desk(), now);
        assert!(
            v.busy
                && !v.send
                && v.say
                    .starts_with("不確定送到了沒（連線失敗：timeout），也查不到"),
            "{}",
            v.say
        );
        let (a, ms) = t.ask().unwrap();
        assert_eq!((a.what.clone(), ms), (What::Find, POLL_SECS * 2000));
        assert!(!t.got(&a, Ok(got(queued("run1", "2026-12-26T01:00:00Z"))), now));
        assert_eq!(
            kept(&d).as_deref(),
            Some("run1"),
            "接上了就記下，關掉再開也接得回"
        );
        let (a, ms) = t.ask().unwrap();
        assert_eq!(
            (a.what.clone(), ms),
            (What::Look("run1".into()), 0),
            "接上馬上讀一次"
        );
        let mut q = queued("run1", "2026-12-26T01:00:00Z");
        q["worker"] = json!({"online": true, "busy": false, "reason": ""});
        t.got(&a, Ok(got(q)), now);
        let v = t.view(&desk(), now);
        assert_eq!(v.say, "排隊中，馬上就輪到");
        assert!(v.busy && !v.send);
        assert!(t.stop(now));
        assert_eq!(t.ask().unwrap().0.what, What::Cancel("run1".into()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn 逾時前按過取消_查到了送取消() {
        let now = Instant::now();
        let mut t = Trainer::new(None);
        assert!(t.send(&desk(), now));
        let (a, _) = t.ask().unwrap();
        assert!(!t.stop(now), "還不知道 id：等送到");
        t.got(&a, Err(ApiError::Network("timeout".into()).into()), now);
        let v = t.view(&desk(), now);
        assert!(v.busy && v.stopping, "按過的取消不能丟掉");
        let (a, _) = t.ask().unwrap();
        assert_eq!(a.what, What::Find);
        t.got(&a, Ok(got(queued("run1", "2026-12-26T01:00:00Z"))), now);
        let (a, ms) = t.ask().unwrap();
        assert_eq!((a.what, ms), (What::Cancel("run1".into()), 0));
    }

    #[test]
    fn 逾時真的沒收到_說沒送成_可以再送() {
        let now = Instant::now();
        let mut t = Trainer::new(None);
        timed_out(&mut t, now);
        let (a, _) = t.ask().unwrap();
        // 清單只有練完的、別種的：都不算
        t.got(&a, Ok(Got::default()), now);
        let v = t.view(&desk(), now);
        assert!(!v.busy && v.send);
        assert_eq!(
            (v.tone, v.say.as_str()),
            (Tone::Bad, "沒送成：連線失敗：timeout")
        );
        assert!(t.ask().is_none());
        // 4xx 是確定沒收：不查，照原話
        assert!(t.send(&desk(), now));
        let (a, _) = t.ask().unwrap();
        t.got(
            &a,
            Err(ApiError::Refused(400, "設定不對".into()).into()),
            now,
        );
        assert!(!t.busy() && t.ask().is_none());
        assert_eq!(t.view(&desk(), now).say, "設定不對");
    }

    #[test]
    fn 沒記但後端有一筆在跑_打開就接上_兩筆接最新的_練完再查() {
        let d = dir("seek");
        let now = Instant::now();
        let mut t = Trainer::new(Some(d.clone()));
        assert!(!t.busy() && t.wants(), "沒記：查一次");
        assert!(t.view(&desk(), now).send, "查的時候不擋送出");
        let (a, _) = t.ask().unwrap();
        assert_eq!(a.what, What::Find);
        assert!(t.ask().is_none(), "一次只問一件");
        t.got(&a, Ok(got(queued("run2", "2026-12-26T02:00:00Z"))), now);
        assert!(t.busy());
        assert_eq!(kept(&d).as_deref(), Some("run2"));
        let (a, _) = t.ask().unwrap();
        assert_eq!(a.what, What::Look("run2".into()));
        assert!(t.got(&a, Ok(got(json!({"id": "run2", "status": "done"}))), now));
        // 練完再查：還有一筆就接著看
        let (a, _) = t.ask().unwrap();
        assert_eq!(a.what, What::Find);
        t.got(&a, Ok(got(queued("run1", "2026-12-26T01:00:00Z"))), now);
        assert_eq!(t.ask().unwrap().0.what, What::Look("run1".into()));
        // 查不到不說話
        let mut t = Trainer::new(None);
        let (a, _) = t.ask().unwrap();
        t.got(&a, Err(ApiError::Unauthorized.into()), now);
        assert!(!t.wants() && t.bad.is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn 查清單只接最新一筆在跑的訓練() {
        let body = json!({"worker": {"online": true}, "runs": [
                {"id": "old", "flow": "train", "status": "running", "created_at": "2026-12-26T01:00:00Z"},
                {"id": "new", "flow": "train", "status": "queued", "created_at": "2026-12-26T02:00:00Z"},
                {"id": "done", "flow": "train", "status": "done", "created_at": "2026-12-26T03:00:00Z"},
                {"id": "chip", "flow": "verilator", "status": "running", "created_at": "2026-12-26T04:00:00Z"},
                {"id": 5}
            ]})
        .to_string();
        let (base, asked) = serve_many(vec![reply("200 OK", "", body.as_bytes())]);
        let w = Want {
            turn: 1,
            what: What::Find,
        };
        assert_eq!(client(&base).eda_train(&w).unwrap().run.id, "new");
        let req = asked.join().unwrap().remove(0);
        assert!(req.starts_with("get /api/v1/eda/runs?design=llm "), "{req}");
    }

    #[test]
    fn 送太多次說還要等多久() {
        let now = Instant::now();
        let mut t = Trainer::new(None);
        assert!(t.send(&desk(), now));
        let (a, _) = t.ask().unwrap();
        let f = Fail {
            err: ApiError::Refused(429, "一小時最多 3 次".into()),
            wait: Some(125),
            cancelled: false,
        };
        t.got(&a, Err(f), now);
        let v = t.view(&desk(), now);
        assert_eq!(
            (v.tone, v.say.as_str()),
            (Tone::Bad, "剛剛送太多次了：再等 2 分 5 秒才能送")
        );
        assert!(!v.send && !v.busy);
        assert!(!t.send(&desk(), now), "時間沒到不送");
        let later = now + Duration::from_millis(124_500);
        assert_eq!(
            t.view(&desk(), later).say,
            "剛剛送太多次了：再等 1 秒才能送"
        );
        let after = now + Duration::from_secs(126);
        assert!(t.view(&desk(), after).send, "時間到了就能再送");
        assert!(t.send(&desk(), after));
        // 後端沒說等多久
        let (a, _) = t.ask().unwrap();
        t.got(&a, Err(ApiError::Http(429).into()), now);
        let v = t.view(&desk(), now);
        assert!(v.send && v.say.contains("後端沒說要等多久"), "{}", v.say);
    }

    #[test]
    fn 後端退回照原話_沒練成照原因() {
        let now = Instant::now();
        let mut t = Trainer::new(None);
        assert!(t.send(&desk(), now));
        let (a, _) = t.ask().unwrap();
        let why = "模型太大：訓練要 9.1 GB，訓練機最多 7 GB";
        t.got(&a, Err(ApiError::Refused(422, why.into()).into()), now);
        assert_eq!(t.view(&desk(), now).say, why);
        let r = got(
            json!({"id": "run1", "status": "failed", "result": {"status": "failed", "reason": "這個設計還不能訓練：MoE"}}),
        );
        assert_eq!(
            Trainer::verdict(&r),
            (Tone::Bad, "沒練成：這個設計還不能訓練：MoE".into())
        );
    }

    #[test]
    fn 送之前先擋_不能用_還不能練_太大() {
        let mut d = desk();
        assert!(ready(&d).is_ok());
        let b = PRESETS.iter().position(|p| p.config.experts > 1).unwrap();
        d.begin(b);
        let e = ready(&d).unwrap_err();
        assert!(e.starts_with("這個設計還不能訓練：MoE"), "{e}");
        let big = PRESETS
            .iter()
            .position(|p| {
                p.config.params().total() > 1_000_000_000 && unsupported(&p.config).is_none()
            })
            .unwrap();
        d.begin(big);
        let e = ready(&d).unwrap_err();
        assert!(e.starts_with("模型太大：光是權重和優化器就要"), "{e}");
        let mut t = Trainer::new(None);
        assert!(!t.send(&d, Instant::now()));
        let v = t.view(&d, Instant::now());
        assert!(!v.send && v.why_not.is_some() && v.tone == Tone::Bad);
        // 設定不能用：288 寬分不成 64 頭
        let mut d = desk();
        let v = d.view();
        let k = v.knobs.iter().position(|k| k.name == "n_heads").unwrap();
        let i = v.knobs[k]
            .options
            .iter()
            .position(|o| o.split(" · ").next() == Some("64"))
            .unwrap();
        d.set(k, i);
        assert!(d.current().is_none());
        assert!(ready(&d).unwrap_err().starts_with("現在的設定不能用"));
        // 詞表跟訓練資料不一樣：按之前就說，不用送了才被後端退
        let d = Desk::default();
        assert_ne!(d.current().unwrap().vocab, DATA_VOCAB);
        let e = ready(&d).unwrap_err();
        assert!(e.starts_with("詞表要是 65"), "{e}");
        let v = Trainer::new(None).view(&d, Instant::now());
        assert_eq!((v.send, v.why_not.as_deref()), (false, Some(e.as_str())));
    }

    #[test]
    fn 關掉再開接著看() {
        let d = dir("keep");
        keep(&d, "run9");
        let mut t = Trainer::new(Some(d.clone()));
        assert!(t.busy());
        assert_eq!(
            t.view(&desk(), Instant::now()).say,
            "接回上次送去訓練的那筆，讀進度中…"
        );
        let (a, ms) = t.ask().unwrap();
        assert_eq!((a.what, ms), (What::Look("run9".into()), 0));
        keep(&d, "../x");
        assert_eq!(kept(&d), None, "壞的 id 不收");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn loss_從結果_metrics_進度找() {
        let mut r = got(json!({"id": "run1", "status": "done", "progress": {"loss": 9.0}}));
        assert_eq!(r.loss(), Some(9.0));
        for (m, want) in [
            (json!({"final_loss": 1.25}), 1.25),
            (json!({"loss": [3.0, 2.0, 1.5]}), 1.5),
            (
                json!([{"step": 1, "loss": 3.0}, {"step": 2, "loss": 2.5}, {"step": 3}]),
                2.5,
            ),
            (json!({"history": [{"step": 1, "train_loss": 4.0}]}), 4.0),
        ] {
            r.metrics = m;
            assert_eq!(r.loss(), Some(want));
        }
        r.result = json!({"loss": "1.1"});
        assert_eq!(r.loss(), Some(1.1));
    }

    #[test]
    fn 送的只有旋鈕的設定_429_帶_retry_after() {
        let ok =
            br#"{"id":"run1","status":"queued","worker":{"online":true,"busy":false,"reason":""}}"#;
        let (base, asked) = serve_many(vec![
            reply("202 Accepted", "", ok),
            reply(
                "429 Too Many Requests",
                "Retry-After: 90\r\n",
                r#"{"detail":"一小時最多 3 次"}"#.as_bytes(),
            ),
            reply(
                "429 Too Many Requests",
                "",
                br#"{"detail":{"message":"x","retry_after":30}}"#,
            ),
            reply(
                "422 Unprocessable Entity",
                "",
                r#"{"detail":"這個設計還不能訓練：MLA"}"#.as_bytes(),
            ),
            reply(
                "403 Forbidden",
                "",
                r#"{"detail":"測試帳號只能送最小的範例設定"}"#.as_bytes(),
            ),
            reply("403 Forbidden", "", b"{}"),
        ]);
        let c = client(&base);
        let mut t = Trainer::new(None);
        t.send(&desk(), Instant::now());
        let (a, _) = t.ask().unwrap();
        assert_eq!(c.eda_train(&a).unwrap().run.id, "run1");
        let f = c.eda_train(&a).unwrap_err();
        assert!(matches!(&f.err, ApiError::Refused(429, d) if d == "一小時最多 3 次"));
        assert_eq!(f.wait, Some(90));
        assert_eq!(c.eda_train(&a).unwrap_err().wait, Some(30));
        let f = c.eda_train(&a).unwrap_err();
        assert!(matches!(&f.err, ApiError::Refused(422, d) if d == "這個設計還不能訓練：MLA"));
        // 403 帶原因照原話（不是每次都是登入不能用）；沒帶原因才叫他重新登入，不寫「模擬」
        let f = c.eda_train(&a).unwrap_err();
        assert!(matches!(&f.err, ApiError::Refused(403, d) if d == "測試帳號只能送最小的範例設定"));
        let f = c.eda_train(&a).unwrap_err();
        assert!(matches!(f.err, ApiError::Http(403)));
        assert_eq!(
            err_text(&f.err),
            "要用 Nook 登入（這次的登入不能用），登出再登入一次"
        );
        let sent = asked.join().unwrap().remove(0);
        assert!(sent.starts_with("post /api/v1/eda/runs "), "{sent}");
        let body: Value = serde_json::from_str(&sent[sent.find('{').unwrap()..]).unwrap();
        assert_eq!(
            body,
            json!({"flow": "train", "design": "llm", "config": {"model": desk().current().unwrap().export_value()}})
        );
        let keys: Vec<&String> = body["config"]["model"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        assert!(keys
            .iter()
            .all(|k| crate::llm::EXPORT_KEYS.contains(&k.as_str())));
    }

    #[test]
    fn 取消是_delete_再讀_已結束_409_也讀() {
        let run = br#"{"id":"run1","status":"cancelled","result":{"steps":3}}"#;
        let (base, asked) = serve_many(vec![
            reply("202 Accepted", "", b"{}"),
            reply("200 OK", "", run),
            reply("409 Conflict", "", br#"{"detail":"x"}"#),
            reply("200 OK", "", run),
        ]);
        let c = client(&base);
        let a = Want {
            turn: 0,
            what: What::Cancel("run1".into()),
        };
        assert_eq!(c.eda_train(&a).unwrap().steps(), 3);
        assert_eq!(c.eda_train(&a).unwrap().run.status, "cancelled");
        let heads = asked.join().unwrap();
        assert!(
            heads[0].starts_with("delete /api/v1/eda/runs/run1 "),
            "{}",
            heads[0]
        );
        assert!(
            heads[1].starts_with("get /api/v1/eda/runs/run1 "),
            "{}",
            heads[1]
        );
    }

    #[test]
    fn 練完沒寫_loss_拿_metrics() {
        let run = br#"{"id":"run1","status":"done","result":{"steps":3},"artifacts":[{"name":"metrics.json","size":30,"sha256":"x"}]}"#;
        let (base, asked) = serve_many(vec![
            reply("200 OK", "", run),
            reply("200 OK", "", br#"{"loss":[3.0,2.0]}"#),
        ]);
        let g = client(&base)
            .eda_train(&Want {
                turn: 0,
                what: What::Look("run1".into()),
            })
            .unwrap();
        assert_eq!(g.loss(), Some(2.0));
        assert!(asked.join().unwrap()[1]
            .starts_with("get /api/v1/eda/runs/run1/artifacts/metrics.json "));
    }

    #[test]
    fn 下載三個檔核_sha_交給跑模型() {
        use crate::llm::own::{Own, Picked};
        use crate::llm::run::sample;
        use sha2::{Digest, Sha256};
        let c = Config {
            layers: 2,
            width: 16,
            heads: 4,
            kv: 2,
            context: 16,
            vocab: 5,
            ..PRESETS.iter().find(|p| p.key == "base").unwrap().config
        };
        let cfg = c.export().into_bytes();
        let model = sample::file(&c, 3);
        let vocab = br#"{"kind":"char","tokens":["\n"," ","a","b","c"]}"#.to_vec();
        let sha = |b: &[u8]| format!("{:x}", Sha256::digest(b));
        let art = |n: &str, b: &[u8]| json!({"name": n, "size": b.len(), "sha256": sha(b)});
        let r = got(
            json!({"id": "run1", "status": "done", "result": {"steps": 5}, "model_url": "/m",
            "artifacts": [art("config.json", &cfg), art("model.safetensors", &model), art("vocab.json", &vocab)]}),
        );
        let (base, asked) = serve_many(vec![
            reply("200 OK", "", &cfg),
            reply("200 OK", "", &model),
            reply("200 OK", "", &vocab),
        ]);
        let d = dir("files");
        let ps = client(&base).train_files(&r, &d).unwrap();
        let heads = asked.join().unwrap();
        for (h, n) in heads.iter().zip(FILES) {
            assert!(
                h.starts_with(&format!("get /api/v1/eda/runs/run1/artifacts/{n} ")),
                "{h}"
            );
        }
        assert!(ps[1].starts_with(d.join("train").join("run1")));
        let files = (ps.iter().zip(FILES))
            .map(|(p, n)| Picked {
                name: n.to_string(),
                size: std::fs::metadata(p).unwrap().len(),
                file: std::fs::File::open(p).unwrap(),
            })
            .collect();
        let own = Own::open(files).unwrap();
        assert_eq!(own.config().layers, 2);
        // 沒練到的不下載
        let zero = got(json!({"id": "run2", "status": "cancelled", "result": {"steps": 0}}));
        assert!(client(&base).train_files(&zero, &d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
