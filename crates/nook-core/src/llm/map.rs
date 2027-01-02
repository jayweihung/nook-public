//! LLM 全圖（#1195）：LLM 頁打開先看整條路。學的人自己的模型一版一版長大，五個主題各一條軌，
//! 每條軌分幾步、每步幾課；點一課進課頁，四步由上往下：問題 → 自己做 → 真的工具 → 留下的。
//! 全圖和課都在後端（`GET /eda/examples/llm-from-scratch?panel=map`、`?panel=lesson&lesson=<key>`），
//! 判題、錯題再考、記到哪課沿用學習路那套（[`crate::journey`]）。這裡只有型別、狀態和兩邊共用的字；
//! 電腦和手機畫的是同一份。後端還沒有全圖（404、沒有 map 欄位）是 None：照舊畫六站學習路。
//!
//! 欄位都寫寬鬆：少了用預設、多的略過、壞的一格略過，後端加欄位不用改 App。

use std::collections::HashMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::Desk;
use crate::api::{lenient, lenient_one, ApiError, Client, Result};
use crate::eda::{web_link, Derive};
use crate::journey::{Lab, Progress, Read, LLM};
use crate::links::safe_id;

/// 全圖：我的模型到哪、五個主題的軌、下一課、今天再考
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Map {
    #[serde(deserialize_with = "text")]
    pub title: String,
    #[serde(deserialize_with = "text")]
    pub one: String,
    /// 我的模型現在第幾版（草案還沒有這欄；有就用，沒有照做到哪一步說）
    #[serde(deserialize_with = "lenient_one")]
    pub model: Option<Model>,
    /// 主線以外的主題：數學、程式設計、兩個網站的課、其他方向……一個主題一條軌
    #[serde(deserialize_with = "lenient")]
    pub pre: Vec<Track>,
    /// 主線分段，一段一條軌，段裡分步
    #[serde(deserialize_with = "lenient")]
    pub stages: Vec<Stage>,
    #[serde(deserialize_with = "lenient_one")]
    pub next: Option<Next>,
    /// 上次答錯、今天再考的題
    #[serde(deserialize_with = "lenient")]
    pub again: Vec<Again>,
    /// 課的出處和授權
    #[serde(deserialize_with = "lenient")]
    pub credits: Vec<Credit>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Model {
    /// `v1`
    #[serde(deserialize_with = "text")]
    pub v: String,
    #[serde(deserialize_with = "text")]
    pub title: String,
    #[serde(deserialize_with = "text")]
    pub loss: String,
}

/// 主線以外的一個主題：直接是幾課
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Track {
    pub key: String,
    #[serde(default, deserialize_with = "text")]
    pub title: String,
    #[serde(default, deserialize_with = "text")]
    pub one: String,
    #[serde(default, deserialize_with = "lenient")]
    pub lessons: Vec<Brief>,
    #[serde(default = "yes", deserialize_with = "flag")]
    pub ready: bool,
    #[serde(default, deserialize_with = "count")]
    pub done: Option<u32>,
    #[serde(default, deserialize_with = "count")]
    pub total: Option<u32>,
}

/// 主線的一段
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Stage {
    pub key: String,
    #[serde(default, deserialize_with = "text")]
    pub no: String,
    #[serde(default, deserialize_with = "text")]
    pub title: String,
    #[serde(default, deserialize_with = "text")]
    pub one: String,
    #[serde(default, deserialize_with = "lenient")]
    pub steps: Vec<Step>,
    /// 選一條走就好的段（晶片的 AI、無線、網路）
    #[serde(default, deserialize_with = "flag")]
    pub branch: bool,
}

/// 一段裡的一步：幾課做完，模型往前一點
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Step {
    pub key: String,
    #[serde(default, deserialize_with = "text")]
    pub no: String,
    #[serde(default, deserialize_with = "text")]
    pub title: String,
    #[serde(default, deserialize_with = "text")]
    pub one: String,
    /// 要先學過的主題或步（key）
    #[serde(default, deserialize_with = "lenient")]
    pub needs: Vec<String>,
    /// 別張全圖的（`llm:gpt`）在這張找不到，名字後端給
    #[serde(default, deserialize_with = "crate::journey::or_default")]
    pub needs_name: HashMap<String, String>,
    #[serde(default, deserialize_with = "lenient")]
    pub unlocks: Vec<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub lessons: Vec<Brief>,
    /// 這一步準備好沒（還在寫的課畫成淡的、點不進去）
    #[serde(default = "yes", deserialize_with = "flag")]
    pub ready: bool,
    #[serde(default, deserialize_with = "count")]
    pub done: Option<u32>,
    #[serde(default, deserialize_with = "count")]
    pub total: Option<u32>,
    /// 過關作品：自己做、有測試判定
    #[serde(default, deserialize_with = "lenient_one")]
    pub gate: Option<Brief>,
}

/// 全圖上的一課：點了才拿內容
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Brief {
    pub key: String,
    #[serde(default, deserialize_with = "text")]
    pub title: String,
    #[serde(default, deserialize_with = "flag")]
    pub done: bool,
    /// 學完會什麼
    #[serde(default, deserialize_with = "text")]
    pub one: String,
    /// 晶片那張：點了開哪裡，見 [`Go`]
    #[serde(default, deserialize_with = "text")]
    pub kind: String,
    #[serde(default = "yes", deserialize_with = "flag")]
    pub ready: bool,
}

/// 晶片全圖（#1452）的一課點了開哪裡；LLM 那張每課都是課頁，不看這個
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Go {
    /// 晶片範例（key 是範例 id）
    Example,
    /// 十二站的一站
    Station,
    /// LLM 全圖的一課
    Llm,
    /// Wiki 頁（key 是 slug）
    Wiki,
}

/// 晶片全圖在後端的範例 id
pub const CHIP: &str = "chip";

/// 這課在哪個範例底下：課文、題目、記到哪都從那裡拿。晶片課的 key 一定是 `chip-` 開頭（後端存課時擋別的）
pub fn home(key: &str) -> &'static str {
    if key.starts_with("chip-") {
        CHIP
    } else {
        LLM
    }
}

impl Go {
    /// 這版還不會開的是 None：畫成淡的、點不進去
    pub fn of(kind: &str) -> Option<Go> {
        match kind {
            "example" => Some(Go::Example),
            "station" => Some(Go::Station),
            "llm" => Some(Go::Llm),
            "wiki" => Some(Go::Wiki),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Next {
    #[serde(deserialize_with = "text")]
    pub lesson: String,
    #[serde(deserialize_with = "text")]
    pub title: String,
}

/// 今天再考的一題：哪課的
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Again {
    pub lab: String,
    /// 只放得下一行，公式換成一般字
    #[serde(default, deserialize_with = "flat")]
    pub q: String,
    #[serde(default, deserialize_with = "text")]
    pub lesson: String,
}

/// 出處和授權：一句字，或 {title,url,license}
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Credit {
    pub title: String,
    /// 能點的網址；不是 https 的不給
    pub url: Option<String>,
    pub license: String,
}

impl<'de> Deserialize<'de> for Credit {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let s = |k: &str| v.get(k).map(plain).unwrap_or_default();
        let c = match &v {
            Value::String(t) => Credit {
                title: t.trim().to_owned(),
                ..Default::default()
            },
            Value::Object(_) => Credit {
                title: [s("title"), s("name")]
                    .into_iter()
                    .find(|x| !x.is_empty())
                    .unwrap_or_default(),
                url: [s("url"), s("source")].iter().find_map(|u| web_link(u)),
                license: s("license"),
            },
            _ => Credit::default(),
        };
        if c.title.is_empty() && c.url.is_none() {
            return Err(serde::de::Error::custom("沒有出處"));
        }
        Ok(c)
    }
}

/// 一課的內容
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Lesson {
    pub key: String,
    /// 在哪一步（[`Step::key`]）
    #[serde(default, deserialize_with = "text")]
    pub step: String,
    /// `1.2`
    #[serde(default, deserialize_with = "text")]
    pub no: String,
    #[serde(default, deserialize_with = "text")]
    pub title: String,
    #[serde(default, deserialize_with = "lenient")]
    pub needs: Vec<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub unlocks: Vec<String>,
    /// 上一課、下一課（後端已跳過準備中的）
    #[serde(default, deserialize_with = "lenient_one")]
    pub prev: Option<String>,
    #[serde(default, deserialize_with = "lenient_one")]
    pub next: Option<String>,
    /// 學完會什麼
    #[serde(default, deserialize_with = "text")]
    pub goal: String,
    /// 主要的說明，一大段（[`Lesson::notes`]）
    #[serde(default, deserialize_with = "text")]
    pub note: String,
    /// 常見的誤會：會先講出猜題的答案，收著、按了才看
    #[serde(default, deserialize_with = "text")]
    pub myth: String,
    /// 第一步：做 LLM 時真的會卡住的一件事
    #[serde(default, deserialize_with = "text")]
    pub problem: String,
    /// 第二步：自己做
    #[serde(default, deserialize_with = "or_default")]
    pub build: Build,
    /// 晶片課的「從原理推」：跟範例的同一種（[`Derive`]）
    #[serde(default, deserialize_with = "lenient_one")]
    pub derive: Option<Derive>,
    /// 第三步：同一件事在真模型上的數字
    #[serde(default, deserialize_with = "lenient_one")]
    pub real: Option<Real>,
    /// 第四步：留下的
    #[serde(default, deserialize_with = "text")]
    pub keep: String,
    #[serde(default, deserialize_with = "lenient")]
    pub labs: Vec<Lab>,
    #[serde(default, deserialize_with = "lenient")]
    pub terms: Vec<Term>,
    #[serde(default, deserialize_with = "lenient")]
    pub read: Vec<Read>,
    #[serde(default, deserialize_with = "lenient")]
    pub credits: Vec<Credit>,
    /// 課裡的數字和說法從哪來
    #[serde(default, deserialize_with = "lenient")]
    pub sources: Vec<Credit>,
    #[serde(default = "yes", deserialize_with = "flag")]
    pub ready: bool,
}

/// 說明那段的名字；常見的誤會收著時那顆按鈕
pub const NOTE: &str = "說明";
pub const MYTH: &str = "常見的誤會";
pub const MYTH_OPEN: &str = "做完題目再打開";
/// 沒分段的說明，一段滿這麼多字就在下一個句號分開
const PARA: usize = 110;

impl Lesson {
    /// 說明一段一段：寫的人空行分好的照分；一整坨沒分的，在句號的地方分成好讀的長度
    pub fn notes(&self) -> Vec<String> {
        let cut = |p: &str| {
            let mut out = vec![String::new()];
            for s in p.split_inclusive(['。', '？', '！']) {
                let last = out.last_mut().unwrap();
                match last.chars().count() >= PARA && s.chars().count() > 1 {
                    true => out.push(s.to_owned()),
                    false => last.push_str(s),
                }
            }
            // 最後剩一小句的併回去，不要孤零零一行
            if out.len() > 1 && out.last().unwrap().chars().count() < PARA / 4 {
                let tail = out.pop().unwrap();
                out.last_mut().unwrap().push_str(&tail);
            }
            out
        };
        let said: Vec<&str> = (self.note.split('\n').map(str::trim))
            .filter(|p| !p.is_empty())
            .collect();
        match said[..] {
            [one] => cut(one),
            _ => said.into_iter().map(str::to_owned).collect(),
        }
    }

    /// 出處和授權：抄來的和引用的一起列，同一個網址只列一次
    pub fn cited(&self) -> Vec<Credit> {
        let mut out: Vec<Credit> = vec![];
        for c in self.credits.iter().chain(&self.sources) {
            if c.url.is_none() || out.iter().all(|x| x.url != c.url) {
                out.push(c.clone());
            }
        }
        out
    }

    /// 「第 1.2 課：BPE」；先修的數學課沒有課號（空的或 `math.1` 這種代號），只有課名
    pub fn name(&self) -> String {
        if self.no.starts_with(|c: char| c.is_ascii_digit()) {
            format!("第 {} 課：{}", self.no, self.title)
        } else {
            self.title.clone()
        }
    }

    /// 第三步的名字：LLM 是真的工具上的數字，晶片課是買得到的零件、量得到的數字
    pub fn real_name(&self) -> &'static str {
        match home(&self.key) == CHIP {
            true => "真的零件",
            false => "真的工具",
        }
    }

    /// 「從原理推」的標題和整頁的字；沒寫是 None
    pub fn derivation(&self) -> Option<(String, String)> {
        self.derive.as_ref()?.sheet()
    }
}

/// `Yᵢⱼ` → `Y`、下標 `ij`：下標的 Unicode 字各家字型高低不一（有的還沒有 ⱼ），畫面拿普通字自己縮小往下放
fn subs(s: &str) -> Vec<(String, bool)> {
    const SUB: &str = "₀₁₂₃₄₅₆₇₈₉ₐₑₕᵢⱼₖₗₘₙₒₚₛₜₓ₊₋";
    const PLAIN: &str = "0123456789aehijklmnopstx+−";
    let mut out: Vec<(String, bool)> = vec![];
    for c in s.chars() {
        let sub = SUB.chars().position(|x| x == c);
        let c = sub.and_then(|i| PLAIN.chars().nth(i)).unwrap_or(c);
        match out.last_mut().filter(|l| l.1 == sub.is_some()) {
            Some(l) => l.0.push(c),
            None => out.push((c.into(), sub.is_some())),
        }
    }
    out
}

/// 自己做的那塊畫什麼
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Make {
    /// 只有文字和題；App 不認得的種類也是這個
    #[default]
    None,
    /// 設計台擺到 params 那組
    Desk,
    /// BPE 一步一步合併
    Bpe,
    /// 注意力：先畫說明，接設計台推論那組
    Attn,
    /// 擺好的實驗桌和要量到的讀數（#1452，[`crate::lab::Shelf`]）
    Bench,
    /// 「我的晶片」的一顆：`params.from` 是哪個範例起頭（#1452）
    Chip,
    /// 數學課拉的、按的（#1210）：哪一種。圖和算式在 `nook_draw::math`
    Math(&'static str),
}

/// 數學課的互動種類
const MATH: [&str; 68] = [
    "vector",
    "matmul",
    "tile",
    "systolic",
    "line",
    "xbar",
    "transform",
    "shape",
    "deriv",
    "softmax",
    "xent",
    "bigram",
    "grad",
    "descent",
    "graph",
    "sample",
    "gelu",
    "load",
    "losses",
    "batch",
    "entropy",
    "sched",
    "adam",
    "confuse",
    "lora",
    "mask",
    "winrate",
    "lowrank",
    "passrate",
    "dpo",
    "latency",
    "kvcache",
    "quant",
    "roof",
    "norm",
    "rope",
    "glu",
    "gqa",
    "ablate",
    "budget",
    "bits",
    "loglog",
    "scale",
    "sweep",
    "splitdoc",
    "maskmean",
    "strideeval",
    "noise",
    "process",
    "expo",
    "loops",
    "pll",
    "dram",
    "eye",
    "ring",
    "chain",
    "crc",
    "system",
    "ofdm",
    "cache",
    "mixdown",
    "incast",
    "faults",
    "shmoo",
    "clos",
    "wafer",
    "energy",
    "inflight",
];

impl<'de> Deserialize<'de> for Make {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(match Value::deserialize(d)?.as_str().unwrap_or_default() {
            "desk" => Make::Desk,
            "bpe" => Make::Bpe,
            "attn" => Make::Attn,
            "bench" => Make::Bench,
            "chip" => Make::Chip,
            k => (MATH.iter().find(|m| **m == k)).map_or(Make::None, |m| Make::Math(m)),
        })
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Build {
    pub kind: Make,
    #[serde(deserialize_with = "text")]
    pub say: String,
    /// desk：{design：設計台匯出的 nook-llm 設定, look}（見 `design`）；bpe：{text, merges}；bench：桌上擺什麼、任務
    pub params: Value,
    /// 擺好之後看設計台哪一塊：params、flops、kv、roof（沒寫：desk 看 params、attn 看 kv）
    #[serde(deserialize_with = "text")]
    pub look: String,
}

impl Build {
    /// 要看設計台哪一塊
    pub fn look(&self) -> &str {
        // 後端的課放在 params 裡
        let inner = self.params.get("look").and_then(Value::as_str);
        match (inner.unwrap_or(&self.look), self.kind) {
            ("", Make::Desk) => "params",
            ("", Make::Attn) => "kv",
            (l, _) => l,
        }
    }

    /// 設計台要擺成什麼：後端給 `{design, look}`；設定直接放 params 的也認
    pub fn design(&self) -> &Value {
        self.params.get("design").unwrap_or(&self.params)
    }

    /// 在「我的晶片」開哪個範例起頭的那顆
    pub fn chip(&self) -> Option<&str> {
        let from = self.params.get("from")?.as_str()?;
        (self.kind == Make::Chip && !from.is_empty()).then_some(from)
    }

    /// 數學課：先猜的那句、每一段怎麼玩、式子
    pub fn guess(&self) -> Option<&str> {
        (self.params.get("guess")?.as_str()).filter(|s| !s.trim().is_empty())
    }

    pub fn steps(&self) -> Vec<&str> {
        self.lines("steps")
    }

    /// 實驗桌的課要做到的幾件事
    pub fn tasks(&self) -> Vec<&str> {
        (self.params.get("tasks").and_then(Value::as_array)).map_or(vec![], |a| {
            a.iter().filter_map(|t| t.get("say")?.as_str()).collect()
        })
    }

    /// 每行式子切成一段一段的（字、是不是下標）
    pub fn formula(&self) -> Vec<Vec<(String, bool)>> {
        let line = |s| match crate::math::bits(s) {
            // 寫成 `$…$` 的整行排成公式，底線是 LaTeX 的下標
            Some(_) => vec![(s.to_owned(), false)],
            None => subs(s),
        };
        self.lines("formula").into_iter().map(line).collect()
    }

    fn lines(&self, k: &str) -> Vec<&str> {
        (self.params.get(k).and_then(Value::as_array))
            .map_or(vec![], |a| a.iter().filter_map(Value::as_str).collect())
    }

    /// bpe 的那段字和合併幾次
    pub fn bpe(&self) -> Option<Bpe> {
        let text = self.params.get("text")?.as_str()?.trim();
        let merges = (self.params.get("merges").and_then(Value::as_u64)).unwrap_or(10);
        (!text.is_empty()).then(|| Bpe::new(text, merges.min(200) as usize))
    }
}

/// 真的工具：一張表，標出處
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Real {
    #[serde(deserialize_with = "text")]
    pub title: String,
    #[serde(deserialize_with = "lenient")]
    pub cols: Vec<String>,
    /// 一列一列；數字也收成字，壞的一列略過
    #[serde(deserialize_with = "rows")]
    pub rows: Vec<Vec<String>>,
    #[serde(deserialize_with = "text")]
    pub source: String,
    #[serde(deserialize_with = "text")]
    pub note: String,
}

impl Real {
    pub fn link(&self) -> Option<String> {
        web_link(&self.source)
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Serialize)]
pub struct Term {
    pub term: String,
    #[serde(default, deserialize_with = "text")]
    pub one: String,
}

fn yes() -> bool {
    true
}

/// 字、數字都收成字；別的當空的
fn plain(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn text<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    Ok(plain(&Value::deserialize(d)?))
}

fn flat<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    text(d).map(|s| crate::math::flat(&s))
}

/// 是不是：寫了不是 true 就當不是（ready 沒寫才算準備好，見 [`yes`]）
fn flag<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<bool, D::Error> {
    Ok(Value::deserialize(d)? == Value::Bool(true))
}

fn count<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<u32>, D::Error> {
    Ok(Value::deserialize(d)?
        .as_u64()
        .and_then(|n| u32::try_from(n).ok()))
}

fn or_default<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    Ok(lenient_one(d)?.unwrap_or_default())
}

fn rows<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Vec<Vec<String>>, D::Error> {
    let Value::Array(all) = Value::deserialize(d)? else {
        return Ok(vec![]);
    };
    Ok((all.into_iter())
        .filter_map(|r| match r {
            Value::Array(c) => Some(c.iter().map(plain).collect()),
            _ => None,
        })
        .collect())
}

/// 一條軌：主題或主線的一段。畫全圖用（電腦、手機同一份）
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rail {
    pub key: String,
    /// `LLM 主線` 或 `第 1 段：做出來`
    pub title: String,
    pub one: String,
    /// `做完 2／5 課`；一課都還沒有是 `準備中`
    pub progress: String,
    pub steps: Vec<Stop>,
    /// 現在在學這條：下一課在這裡（全部上完是第一條）。收得起來的全圖先打開它
    pub here: bool,
    /// 選一條走就好
    pub branch: bool,
}

/// 軌上的一步；主題沒有分步的整條是一步，`title` 是空的
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stop {
    pub key: String,
    /// `1 文字變數字`；主題的是空的
    pub title: String,
    pub one: String,
    pub ready: bool,
    /// `2／3`；還沒有課是空的
    pub count: String,
    /// 要先學過的，寫成名字
    pub needs: Vec<String>,
    pub lessons: Vec<Dot>,
    /// 過關作品
    pub gate: Option<Dot>,
}

/// 全圖上的一課：做完、現在、沒準備好三種樣子
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Dot {
    pub key: String,
    pub title: String,
    pub done: bool,
    pub ready: bool,
    /// 下一課就是這課
    pub now: bool,
    /// 學完會什麼；沒有是空的
    pub one: String,
}

/// 上一課、下一課
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Near {
    pub key: String,
    pub title: String,
}

/// 一條軌：key、名字、一句、每一步（主題沒有分步）和它的課
type Line<'a> = (&'a str, String, &'a str, Vec<Part<'a>>, bool);
/// 軌上的一步：主題是 None；課；後端給的做完幾課、一共幾課
type Part<'a> = (Option<&'a Step>, &'a [Brief], Option<u32>, Option<u32>);
/// 全圖上的一段：主題，或主線的一段
enum Leg<'a> {
    Topic(&'a Track),
    Stage(&'a Stage),
}

impl Map {
    /// 從別張全圖借來的主題（代號有冒號，例如 `llm:grad`）：第一段要用到它的，排在那段前面
    fn borrowed_for(&self, t: &Track) -> Option<usize> {
        let wants = |s: &Stage| s.steps.iter().any(|x| x.needs.contains(&t.key));
        (t.key.contains(':'))
            .then(|| self.stages.iter().position(wants))
            .flatten()
    }

    /// 全圖的順序：主題、主線的段照後端的順序，「其他方向」排最後
    fn legs(&self) -> Vec<Leg<'_>> {
        let topics = |at: Option<usize>| {
            (self.pre.iter())
                .filter(move |t| t.key != "other" && self.borrowed_for(t) == at)
                .map(Leg::Topic)
        };
        let mut out: Vec<_> = topics(None).collect();
        for (i, s) in self.stages.iter().enumerate() {
            out.extend(topics(Some(i)));
            out.push(Leg::Stage(s));
        }
        out.extend(
            (self.pre.iter())
                .filter(|t| t.key == "other")
                .map(Leg::Topic),
        );
        out
    }

    /// 所有軌，照 [`Map::legs`]
    fn tracks(&self) -> Vec<Line<'_>> {
        fn pre(t: &Track) -> Line<'_> {
            let one = vec![(None, &t.lessons[..], t.done, t.total)];
            (t.key.as_str(), t.title.clone(), t.one.as_str(), one, false)
        }
        fn stage(s: &Stage) -> Line<'_> {
            let title = match (s.no.as_str(), s.title.as_str()) {
                ("", t) => t.to_owned(),
                (n, "") => format!("第 {n} 段"),
                (n, t) => format!("第 {n} 段：{t}"),
            };
            let steps = (s.steps.iter())
                .map(|x| (Some(x), &x.lessons[..], x.done, x.total))
                .collect();
            (s.key.as_str(), title, s.one.as_str(), steps, s.branch)
        }
        (self.legs().into_iter())
            .map(|l| match l {
                Leg::Topic(t) => pre(t),
                Leg::Stage(s) => stage(s),
            })
            .collect()
    }

    /// 全部的課，照軌的順序
    pub fn lessons(&self) -> impl Iterator<Item = &Brief> {
        self.legs().into_iter().flat_map(|l| match l {
            Leg::Topic(t) => t.lessons.iter().collect::<Vec<_>>(),
            Leg::Stage(s) => s.steps.iter().flat_map(|x| &x.lessons).collect(),
        })
    }

    /// 這課在全圖上（還沒準備好的步裡的課也算沒準備好）
    pub fn find(&self, key: &str) -> Option<Brief> {
        let mut out = self.lessons().find(|l| l.key == key)?.clone();
        let step = (self.stages.iter().flat_map(|s| &s.steps))
            .find(|x| x.lessons.iter().any(|l| l.key == key));
        let track = (self.pre.iter()).find(|t| t.lessons.iter().any(|l| l.key == key));
        out.ready &= step.is_none_or(|s| s.ready) && track.is_none_or(|t| t.ready);
        Some(out)
    }

    /// 「先學過」「要先會」寫給人看的名字：代號可能是一課、一步或一條軌；都找不到才寫代號
    pub fn name(&self, k: &str) -> String {
        let lesson = self.lessons().find(|l| l.key == k).map(|l| &l.title);
        let step = (self.stages.iter().flat_map(|s| &s.steps)).find(|x| x.key == k);
        let track = self.pre.iter().find(|t| t.key == k);
        (lesson.into_iter())
            .chain(step.map(|x| &x.title))
            .chain(track.map(|t| &t.title))
            .find(|s| !s.is_empty())
            .map_or_else(|| k.to_owned(), String::clone)
    }

    /// 課頁的「先學過：…」。全圖還沒拿到就先不寫：那時只有代號，看不懂
    pub fn needs_line(map: Option<&Map>, l: &Lesson) -> Option<String> {
        let map = map.filter(|_| !l.needs.is_empty())?;
        let names: Vec<_> = l.needs.iter().map(|k| map.name(k)).collect();
        Some(format!("先學過：{}", names.join("、")))
    }

    /// 這課那條軌的課，照順序（換軌不跳過去）
    fn rail_of(&self, key: &str) -> Vec<Brief> {
        let has = |ls: &[Brief]| ls.iter().any(|l| l.key == key);
        let keys: Vec<&str> = match self.pre.iter().find(|t| has(&t.lessons)) {
            Some(t) => t.lessons.iter().map(|l| l.key.as_str()).collect(),
            None => (self.stages.iter())
                .find(|s| s.steps.iter().any(|x| has(&x.lessons)))
                .into_iter()
                .flat_map(|s| &s.steps)
                .flat_map(|x| &x.lessons)
                .map(|l| l.key.as_str())
                .collect(),
        };
        keys.into_iter().filter_map(|k| self.find(k)).collect()
    }

    /// 現在該上哪課：後端說的下一課（準備好的），沒有就第一個準備好、還沒做完的
    pub fn now(&self) -> Option<String> {
        let ready = |k: &str| self.find(k).is_some_and(|l| l.ready);
        (self.next.as_ref().map(|n| n.lesson.clone()))
            .filter(|k| ready(k))
            .or_else(|| {
                (self.lessons())
                    .find(|l| !l.done && ready(&l.key))
                    .map(|l| l.key.clone())
            })
    }

    /// 下一課的名字：後端給的，沒有就全圖上的
    pub fn now_title(&self) -> Option<String> {
        let k = self.now()?;
        let from_next = (self.next.as_ref())
            .filter(|n| n.lesson == k && !n.title.is_empty())
            .map(|n| n.title.clone());
        from_next.or_else(|| self.find(&k).map(|l| l.title))
    }

    /// 最上面那行：我的模型現在第幾版
    pub fn head(&self) -> String {
        if let Some(m) = self.model.as_ref().filter(|m| !m.v.is_empty()) {
            let mut s = format!("我的模型：{}", m.v);
            if !m.title.is_empty() {
                s += &format!(" {}", m.title);
            }
            if !m.loss.is_empty() {
                s += &format!("（loss {}）", m.loss);
            }
            return s;
        }
        // 後端沒說第幾版：照做到哪一步說
        match self.reached() {
            Some(x) => format!("我的模型做到：{}", x.title),
            None => "我的模型還沒開始：做完第一課就有 v0".into(),
        }
    }

    /// 做到哪一步：最後面那個有課做完的
    fn reached(&self) -> Option<&Step> {
        (self.stages.iter().flat_map(|s| &s.steps)).rfind(|x| x.lessons.iter().any(|l| l.done))
    }

    /// 晶片那張最上面那行：下一課在哪一段的哪一步（好幾條路可以走，不說「做到哪」）
    pub fn chip_head(&self) -> String {
        let at = self.now().and_then(|k| {
            (self.stages.iter())
                .flat_map(|s| s.steps.iter().map(move |x| (s, x)))
                .find(|(_, x)| x.lessons.iter().any(|l| l.key == k))
        });
        match at {
            Some((s, x)) if s.title.is_empty() || s.title == x.title => {
                format!("現在學：{}", x.title)
            }
            Some((s, x)) => format!("現在學：{} · {}", s.title, x.title),
            None => self.title.clone(),
        }
    }

    /// 一課或過關作品點了開哪裡（晶片那張）
    pub fn go(&self, key: &str) -> Option<Go> {
        let gates = (self.stages.iter().flat_map(|s| &s.steps)).filter_map(|x| x.gate.as_ref());
        let l = self.lessons().chain(gates).find(|l| l.key == key)?;
        Go::of(&l.kind)
    }

    /// `下一課：BPE…`；全做完是 None
    pub fn next_line(&self) -> Option<String> {
        Some(format!("下一課：{}", self.now_title()?))
    }

    /// 給 Natasha 看的：做到哪、下一課、今天再考幾題，每條軌做完幾課、哪幾步（課）還沒準備好
    pub fn seen(&self) -> Vec<String> {
        self.seen_as("LLM 全圖", self.head())
    }

    pub fn chip_seen(&self) -> Vec<String> {
        self.seen_as("晶片全圖", self.chip_head())
    }

    fn seen_as(&self, name: &str, head: String) -> Vec<String> {
        let mut out = vec![format!("{name}：{}", self.progress()), head];
        out.extend(self.next_line());
        out.extend(self.again_line());
        for r in self.rails() {
            // 主題沒有分步，整條是一步
            if r.steps.iter().all(|s| !s.ready) {
                out.push(format!("{}：{}；整條還沒準備好", r.title, r.progress));
                continue;
            }
            let wait: Vec<&str> = (r.steps.iter())
                .flat_map(|s| match s.title.is_empty() || s.ready {
                    true => (s.lessons.iter().filter(|l| !l.ready))
                        .map(|l| l.title.as_str())
                        .collect(),
                    false => vec![s.title.as_str()],
                })
                .collect();
            let mut line = format!("{}：{}", r.title, r.progress);
            if !wait.is_empty() {
                line += &format!("；還沒準備好 {} 個：{}", wait.len(), wait.join("、"));
            }
            out.push(line);
        }
        crate::natasha::fold(out)
    }

    /// 再考的題：在全圖上的課才算
    pub fn due(&self) -> Vec<&Again> {
        (self.again.iter())
            .filter(|a| self.find(&a.lesson).is_some_and(|l| l.ready))
            .collect()
    }

    /// `今天再考 2 題`；沒有是 None
    pub fn again_line(&self) -> Option<String> {
        let n = self.due().len();
        (n > 0).then(|| format!("今天再考 {n} 題"))
    }

    /// `做完 3／27 課`
    pub fn progress(&self) -> String {
        let (d, t) = (self.tracks().iter()).flat_map(|x| &x.3).fold(
            (0, 0),
            |(d, t), (_, ls, done, total)| {
                let (sd, st) = tally(ls, *done, *total);
                (d + sd, t + st)
            },
        );
        format!("做完 {d}／{t} 課")
    }

    /// 開著這課時的「下一課」：照全圖的順序，往後第一個準備好的（過關作品排在那步最後）；不在全圖上是 None
    pub fn after(&self, key: &str) -> Option<Dot> {
        let all: Vec<Dot> = (self.rails().into_iter())
            .flat_map(|r| r.steps)
            .flat_map(|s| s.lessons.into_iter().chain(s.gate))
            .collect();
        let at = all.iter().position(|d| d.key == key)?;
        all.into_iter().skip(at + 1).find(|d| d.ready)
    }

    /// 這課（過關作品）在哪條軌：晶片頁左欄列同一段的課
    pub fn rail_at(&self, key: &str) -> Option<Rail> {
        (self.rails().into_iter()).find(|r| {
            (r.steps.iter()).any(|s| s.lessons.iter().chain(&s.gate).any(|d| d.key == key))
        })
    }

    /// 畫全圖要的：一條軌一條
    pub fn rails(&self) -> Vec<Rail> {
        let now = self.now();
        let dot = |l: &Brief, ready: bool| Dot {
            key: l.key.clone(),
            title: l.title.clone(),
            done: l.done,
            ready: l.ready && ready,
            now: now.as_deref() == Some(&l.key),
            one: l.one.clone(),
        };
        // 名字還沒定的作品，後端先給「過關作品」四個字
        let gate = |g: &Brief, ready: bool| Dot {
            title: match g.title.as_str() {
                "" | GATE => GATE.into(),
                t => format!("{GATE}：{t}"),
            },
            ..dot(g, ready)
        };
        let ready_track = |k: &str| self.pre.iter().find(|t| t.key == k).is_none_or(|t| t.ready);
        let mut rails: Vec<Rail> = (self.tracks().into_iter())
            .map(|(key, title, one, steps, branch)| {
                let (mut d, mut t) = (0, 0);
                let stops: Vec<Stop> = (steps.into_iter())
                    .map(|(step, ls, done, total)| {
                        let (sd, st) = tally(ls, done, total);
                        (d, t) = (d + sd, t + st);
                        let ready = step.map_or(ready_track(key), |s| s.ready);
                        Stop {
                            key: step.map_or(key, |s| &s.key).to_owned(),
                            title: step.map_or(String::new(), |s| {
                                format!("{} {}", s.no, s.title).trim().to_owned()
                            }),
                            one: step.map_or(String::new(), |s| s.one.clone()),
                            ready,
                            count: if st > 0 {
                                format!("{sd}／{st}")
                            } else {
                                String::new()
                            },
                            needs: step.map_or(vec![], |s| {
                                (s.needs.iter())
                                    .map(|k| match s.needs_name.get(k) {
                                        Some(n) if !n.is_empty() => n.clone(),
                                        _ => self.name(k),
                                    })
                                    .collect()
                            }),
                            lessons: ls.iter().map(|l| dot(l, ready)).collect(),
                            gate: (step.and_then(|s| s.gate.as_ref())).map(|g| gate(g, ready)),
                        }
                    })
                    .collect();
                Rail {
                    key: key.to_owned(),
                    title,
                    one: one.to_owned(),
                    progress: if t > 0 {
                        format!("做完 {d}／{t} 課")
                    } else {
                        "準備中".into()
                    },
                    here: (stops.iter()).any(|s| s.lessons.iter().any(|d| d.now)),
                    steps: stops,
                    branch,
                }
            })
            .collect();
        if !rails.iter().any(|r| r.here) {
            if let Some(r) = rails.first_mut() {
                r.here = true;
            }
        }
        rails
    }
}

const GATE: &str = "過關作品";

/// 幾課做完、一共幾課：後端有給就照後端（可能還有沒列出來的課）
fn tally(ls: &[Brief], done: Option<u32>, total: Option<u32>) -> (u32, u32) {
    let listed = ls.len() as u32;
    let d = done.unwrap_or_else(|| ls.iter().filter(|l| l.done).count() as u32);
    let t = total.unwrap_or(listed).max(listed);
    (d.min(t), t)
}

/// BPE 一步一步合併（自己做那塊）：每一步把最常一起出現的兩塊合成一塊
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Bpe {
    pub text: String,
    /// 第 0 步是一個字一塊；之後每一步合了哪兩塊、出現幾次、切成什麼樣
    pub steps: Vec<BpeStep>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BpeStep {
    /// 合了哪兩塊；第 0 步是空的
    pub pair: (String, String),
    pub seen: usize,
    /// 每個詞切成幾塊（詞跟詞中間的空白不算）
    pub words: Vec<Vec<String>>,
    pub count: usize,
}

impl Bpe {
    /// 合到 `merges` 次，或沒有再出現兩次以上的組合就停
    pub fn new(text: &str, merges: usize) -> Bpe {
        let mut words: Vec<Vec<String>> = (text.split_whitespace())
            .map(|w| w.chars().map(String::from).collect())
            .collect();
        let snap = |w: &Vec<Vec<String>>, pair, seen| BpeStep {
            pair,
            seen,
            count: w.iter().map(Vec::len).sum(),
            words: w.clone(),
        };
        let mut steps = vec![snap(&words, Default::default(), 0)];
        for _ in 0..merges {
            // 數每一對；一樣多的取先出現的，每次結果都一樣
            let mut seen: HashMap<(String, String), (usize, usize)> = HashMap::new();
            let mut order = 0;
            for w in &words {
                for p in w.windows(2) {
                    let e = seen
                        .entry((p[0].clone(), p[1].clone()))
                        .or_insert((0, order));
                    e.0 += 1;
                    order += 1;
                }
            }
            let Some((pair, (n, _))) = (seen.into_iter())
                .filter(|(_, (n, _))| *n >= 2)
                .max_by(|a, b| a.1 .0.cmp(&b.1 .0).then(b.1 .1.cmp(&a.1 .1)))
            else {
                break;
            };
            for w in &mut words {
                let mut out = Vec::with_capacity(w.len());
                let mut i = 0;
                while i < w.len() {
                    if i + 1 < w.len() && w[i] == pair.0 && w[i + 1] == pair.1 {
                        out.push(format!("{}{}", pair.0, pair.1));
                        i += 2;
                    } else {
                        out.push(w[i].clone());
                        i += 1;
                    }
                }
                *w = out;
            }
            steps.push(snap(&words, pair, n));
        }
        Bpe {
            text: text.to_owned(),
            steps,
        }
    }

    /// 第 `at` 步那句：`第 3 步：「l」+「o」→「lo」（出現 4 次），切成 18 塊`
    pub fn line(&self, at: usize) -> String {
        let Some(s) = self.steps.get(at) else {
            return String::new();
        };
        if at == 0 {
            return format!("一開始一個字母一塊，切成 {} 塊", s.count);
        }
        format!(
            "第 {at} 步：「{}」+「{}」→「{}{}」（出現 {} 次），切成 {} 塊",
            s.pair.0, s.pair.1, s.pair.0, s.pair.1, s.seen, s.count
        )
    }
}

/// 數學課撥過的樣子，一課一份，記在這台：關掉 App 再開還在（`<eda 資料夾>/llm/math.json`，登出一起刪）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Toys(serde_json::Map<String, Value>);

impl Toys {
    /// 上次記的；沒記過、讀不懂是空的
    pub fn stored(dir: &std::path::Path) -> Toys {
        let v = (std::fs::read(toys_path(dir)).ok())
            .and_then(|b| serde_json::from_slice::<serde_json::Map<String, Value>>(&b).ok());
        Toys(v.unwrap_or_default())
    }

    /// 這課撥過的樣子
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    /// 記下這課（None 是回到一開始：不記）。存不了就算了
    pub fn put(&mut self, key: &str, v: Option<Value>, dir: Option<&std::path::Path>) {
        match v {
            Some(v) => _ = self.0.insert(key.to_owned(), v),
            None => _ = self.0.remove(key),
        }
        let Some(p) = dir.map(toys_path) else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(p, Value::Object(self.0.clone()).to_string());
    }
}

fn toys_path(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("llm").join("math.json")
}

fn atlas_name(key: &str) -> &'static str {
    match home(key) {
        CHIP => "晶片全圖",
        _ => " LLM 全圖",
    }
}

/// 拿的狀態：還沒問、在拿、後端沒有、拿不到、拿到了
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Fetch {
    #[default]
    Idle,
    Wait,
    /// 後端沒有（全圖：照舊畫學習路；課：這課還沒準備好）
    Gone,
    Fail(String),
    Done,
}

/// 一次學習：全圖、開著哪課、每課撥過的設計台。電腦、手機同一份
#[derive(Debug, Clone, Default)]
pub struct Tour {
    pub map: Option<Map>,
    pub map_at: Fetch,
    /// 開著的課（還在拿也算開著）
    pub open: Option<String>,
    pub lesson: Option<Lesson>,
    pub lesson_at: Fetch,
    /// 開著的課是從「今天再考」進來、或關掉 App 再開接回來的：不記成看到這課（「下一課」留在原來的地方）
    pub review: bool,
    /// 每課撥過的設計台（#107）：再進同一課照撥過的擺，不回到起點
    desks: HashMap<String, Desk>,
    /// 每課設計台剛擺好的樣子：跟它不一樣就是他撥過
    fresh: HashMap<String, Desk>,
    /// 設計台現在是哪一課擺的
    desk_at: Option<String>,
    /// 問了第幾次：晚回來的那次不管
    maps: u64,
    lessons: u64,
}

impl Tour {
    /// 後端沒有全圖：照舊畫學習路
    pub fn gone(&self) -> bool {
        self.map_at == Fetch::Gone
    }

    /// 要拿全圖：回這次的號碼。拿過的先留著畫
    pub fn ask_map(&mut self) -> u64 {
        self.maps += 1;
        if self.map.is_none() {
            self.map_at = Fetch::Wait;
        }
        self.maps
    }

    /// 全圖回來了。拿不到但有舊的：照舊的畫，下面寫一句
    pub fn got_map(&mut self, n: u64, got: Result<Option<Map>>) {
        if n != self.maps {
            return;
        }
        match got {
            Ok(Some(m)) => (self.map, self.map_at) = (Some(m), Fetch::Done),
            Ok(None) => (self.map, self.map_at) = (None, Fetch::Gone),
            Err(e) => self.map_at = Fetch::Fail(crate::eda::error_text(&e)),
        }
    }

    /// 開一課：回這次的號碼，拿回來交給 [`Tour::got_lesson`]。同一課拿過的先留著畫
    pub fn ask_lesson(&mut self, key: &str) -> u64 {
        self.lessons += 1;
        if self.lesson.as_ref().is_none_or(|l| l.key != key) {
            self.lesson = None;
        }
        // 同一課再試一次還是照原來怎麼進來的
        self.review &= self.open.as_deref() == Some(key);
        self.open = Some(key.to_owned());
        self.lesson_at = Fetch::Wait;
        self.lessons
    }

    /// 課回來了；換了課、又拿了一次的不算。回 true 是這次算數
    pub fn got_lesson(&mut self, n: u64, key: &str, got: Result<Option<Lesson>>) -> bool {
        if n != self.lessons || self.open.as_deref() != Some(key) {
            return false;
        }
        match got {
            Ok(Some(l)) if l.key == key => (self.lesson, self.lesson_at) = (Some(l), Fetch::Done),
            Ok(_) => (self.lesson, self.lesson_at) = (None, Fetch::Gone),
            Err(e) => self.lesson_at = Fetch::Fail(crate::eda::error_text(&e)),
        }
        true
    }

    /// 回全圖：設計台這課撥過的留著
    pub fn close(&mut self, desk: &Desk) {
        self.hold(desk);
        self.open = None;
        self.lessons += 1;
    }

    /// 開著的課拿到了：自己做是設計台的，照這課擺。這課撥過就照撥過的，第一次才照 params；
    /// 設計台已經是這課的不動。回 true 是設計台換了
    pub fn place(&mut self, desk: &mut Desk) -> bool {
        let Some(l) = self.lesson.as_ref().filter(|l| l.build.kind == Make::Desk) else {
            return false;
        };
        if self.desk_at.as_deref() == Some(l.key.as_str()) {
            return false;
        }
        let key = l.key.clone();
        let mut next = match self.desks.get(&key) {
            Some(d) => d.clone(),
            None => desk.clone(),
        };
        // 讀不懂的設定不動設計台：課頁照樣開，看的是原本的數字
        if !self.desks.contains_key(&key) && next.open(l.build.design()).is_err() {
            return false;
        }
        self.hold(desk);
        if !self.desks.contains_key(&key) {
            self.fresh.insert(key.clone(), next.clone());
        }
        *desk = next;
        self.desk_at = Some(key);
        true
    }

    /// 課頁上設計台那句：沒擺進去就老實說，不要讓他拿別的模型的數字去對課文
    pub fn desk_says(&self) -> &'static str {
        let on = |l: &Lesson| self.desk_at.as_deref() == Some(l.key.as_str());
        if self.lesson.as_ref().is_some_and(on) {
            "設計台已經照這課擺好。撥過的會留著，下次進這課還是你撥的樣子"
        } else {
            "這課的設定讀不懂，設計台沒有換：下面是你原本那個模型，數字跟課文對不上"
        }
    }

    /// 有哪課的設計台他撥過。只在記憶體裡：App 重開後再進那課是起點
    pub fn touched(&self, desk: &Desk) -> bool {
        let now = self.desk_at.iter().map(|k| (k, desk));
        (self.desks.iter().chain(now)).any(|(k, d)| self.fresh.get(k) != Some(d))
    }

    /// 離開擺過設計台的那課（回全圖、換課、學習路的站要擺設計台）：記下這課撥到哪
    pub fn hold(&mut self, desk: &Desk) {
        if let Some(k) = self.desk_at.take() {
            self.desks.insert(k, desk.clone());
        }
    }

    /// 開著的課在哪張全圖上：晶片課看晶片那張（`chip`），其他看這張
    pub fn atlas<'a>(&'a self, chip: Option<&'a Map>) -> Option<&'a Map> {
        match self.open.as_deref().map(home) {
            Some(CHIP) => chip,
            _ => self.map.as_ref(),
        }
    }

    /// 這題是開著的課的：在哪個範例底下（送答案用）
    pub fn lab_home(&self, lab: &str) -> Option<&'static str> {
        let l = self.lesson.as_ref()?;
        l.labs.iter().any(|x| x.id == lab).then(|| home(&l.key))
    }

    /// 上一課、下一課：後端給的；那課在全圖上還沒準備好就往前（往後）找準備好的。後端沒給照全圖那條軌
    /// `map` 是 [`Tour::atlas`]
    pub fn near(&self, map: Option<&Map>) -> (Option<Near>, Option<Near>) {
        let Some(key) = self.open.as_deref() else {
            return (None, None);
        };
        let l = self.lesson.as_ref().filter(|l| l.key == key);
        let pick = |want: Option<&String>, back: bool| -> Option<Near> {
            // 後端說的那課不在全圖上：信後端
            if let Some(w) = want.filter(|w| !w.is_empty()) {
                if map.and_then(|m| m.find(w)).is_none() {
                    return Some(Near {
                        key: w.clone(),
                        title: w.clone(),
                    });
                }
            }
            // 後端給的可以在下一站（6.2 的下一課是「定規格」）：照它那條軌找
            let want = want.filter(|w| !w.is_empty()).map(String::as_str);
            let rail = map.map(|m| m.rail_of(want.unwrap_or(key)))?;
            let at = rail.iter().position(|b| b.key == want.unwrap_or(key))?;
            let from = match want {
                Some(_) => at,
                None if back => at.checked_sub(1)?,
                None => at + 1,
            };
            let ok = |b: &&Brief| b.ready && b.key != key;
            let got = if back {
                rail.get(..=from)?.iter().rev().find(ok)
            } else {
                rail.get(from..)?.iter().find(ok)
            }?;
            Some(Near {
                key: got.key.clone(),
                title: got.title.clone(),
            })
        };
        (
            pick(l.and_then(|l| l.prev.as_ref()), true),
            pick(l.and_then(|l| l.next.as_ref()), false),
        )
    }

    /// 這一頁看得到設計台的數字：課頁只有自己做是設計台、注意力的；全圖沒有；都沒有就是設計台那頁
    pub fn on_desk(&self) -> bool {
        match (&self.open, &self.lesson) {
            (Some(_), Some(l)) => matches!(l.build.kind, Make::Desk | Make::Attn),
            (Some(_), None) => false,
            (None, _) => self.map.is_none() && self.map_at != Fetch::Wait,
        }
    }

    /// 給 Natasha 看的：開著哪課、這課在講什麼；沒開課、課還沒拿到是全圖做到哪
    pub fn seen(&self) -> Option<Vec<String>> {
        let Some(l) = self.lesson.as_ref().filter(|_| self.open.is_some()) else {
            return self.map.as_ref().map(Map::seen);
        };
        let mut say = vec![format!("{}的一課：{}", atlas_name(&l.key).trim(), l.name())];
        let mut put = |k: &str, v: &str| {
            if !v.is_empty() {
                say.push(format!("{k}：{}", v.chars().take(90).collect::<String>()));
            }
        };
        put("問題", &l.problem);
        put("自己做", &l.build.say);
        put("留下的", &l.keep);
        Some(say)
    }

    /// 「請 Natasha 講這課」問的那句
    pub fn ask(&self) -> Option<String> {
        let l = self.lesson.as_ref()?;
        Some(format!(
            "我們來上{}的「{}」。先用一個比方講這課的問題，再考我一題，一次問一題",
            atlas_name(&l.key),
            l.name()
        ))
    }
}

impl Client {
    /// LLM 全圖；後端還沒有這塊（404、沒有 map 欄位、不認得 panel）是 None
    pub fn llm_map(&self) -> Result<Option<Map>> {
        self.eda_map(LLM)
    }

    /// 晶片全圖（#1452）：跟 LLM 那張同一種格式。這版不會開的課算還沒準備好
    pub fn chip_map(&self) -> Result<Option<Map>> {
        let mut m = self.eda_map(CHIP)?;
        for s in m.iter_mut().flat_map(|m| &mut m.stages) {
            for x in &mut s.steps {
                for l in x.lessons.iter_mut().chain(&mut x.gate) {
                    l.ready &= Go::of(&l.kind).is_some();
                }
            }
        }
        for l in m
            .iter_mut()
            .flat_map(|m| &mut m.pre)
            .flat_map(|t| &mut t.lessons)
        {
            l.ready &= Go::of(&l.kind).is_some();
        }
        Ok(m)
    }

    fn eda_map(&self, id: &str) -> Result<Option<Map>> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Got {
            #[serde(deserialize_with = "lenient_one")]
            map: Option<Map>,
        }
        let path = format!("/api/v1/eda/examples/{id}");
        match self.get_json::<Got>(&path, &[("panel", "map".into())]) {
            Ok(g) => Ok(g.map.filter(|m| !m.pre.is_empty() || !m.stages.is_empty())),
            Err(ApiError::Http(404 | 400 | 422)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 記下看到這課，下次從這接。晶片課記在晶片全圖那邊，不是學習路的進度：回 None
    pub fn lesson_seen(&self, key: &str) -> Result<Option<Progress>> {
        let ex = home(key);
        let p = self.eda_station(ex, key)?;
        Ok((ex == LLM).then_some(p))
    }

    /// 一課的內容；後端沒有這課（還沒準備好）是 None
    pub fn llm_lesson(&self, key: &str) -> Result<Option<Lesson>> {
        safe_id(key)?;
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Got {
            #[serde(deserialize_with = "lenient_one")]
            lesson: Option<Lesson>,
        }
        let path = format!("/api/v1/eda/examples/{}", home(key));
        let q = [("panel", "lesson".into()), ("lesson", key.to_owned())];
        match self.get_json::<Got>(&path, &q) {
            Ok(g) => Ok(g.lesson),
            Err(ApiError::Http(404)) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// 照草案的一份全圖：五個主題的軌，幾課還沒準備好（測試、截圖用）
pub fn sample() -> Map {
    serde_json::from_value(sample_json()).expect("sample")
}

/// 同一份，JSON（假後端也用）
pub fn sample_json() -> Value {
    let l = |k: &str, t: &str, done: bool, ready: bool| serde_json::json!({"key": k, "title": t, "done": done, "ready": ready, "kind": "build"});
    serde_json::json!({
        "title": "一個模型的一生", "one": "從一個神經元，到自己設計、訓練、上線一個模型",
        "model": {"v": "v0", "title": "數次數的二字模型", "loss": 2.48},
        "pre": [
            {"key": "math", "title": "數學", "one": "每課最後算出一個真模型的數字", "lessons": [
                l("math-1", "向量和點積", true, true), l("math-2", "矩陣乘", true, true),
                l("math-3", "變換", false, true), l("math-4", "張量形狀", false, true),
                l("math-5", "導數", false, false)]},
            {"key": "code", "title": "程式設計", "one": "自己寫零件，沙箱跑、沙箱外判", "lessons": [
                l("m01", "自己寫點積", true, true), l("m02", "自己寫矩陣乘", false, true),
                l("m03", "形狀檢查", false, false)]},
            {"key": "sites", "title": "兩個網站的課", "one": "收進主線的課，附授權", "ready": false, "total": 133, "lessons": [
                l("site-01-01", "第 01 階段：數學基礎", false, false)]},
            {"key": "other", "title": "其他方向", "one": "主線做完後接著排", "ready": false, "total": 396, "lessons": []}
        ],
        "stages": [
            {"key": "build", "no": 1, "title": "LLM 主線：做出來", "one": "把零件一個一個寫出來", "steps": [
                {"key": "text", "no": 1, "title": "文字變數字", "one": "切字、嵌入、取樣訓練資料",
                 "needs": ["math"], "unlocks": ["attn"], "done": 1, "total": 3, "lessons": [
                    l("tokens", "切字", true, true), l("text-2", "BPE：常一起出現的就合成一塊", false, true),
                    l("next", "猜下一個字", false, true)]},
                {"key": "attn", "no": 2, "title": "注意力", "one": "每個字回頭看前面哪幾個字",
                 "needs": ["text"], "lessons": [
                    l("attention", "注意力：誰看誰", false, true), l("attn-2", "多頭和 KV 快取", false, false)]},
                {"key": "gpt", "no": 3, "title": "組成 GPT", "one": "嵌入、正規化、疊層", "needs": ["attn"], "lessons": [
                    l("gpt-embed", "嵌入和位置", false, false), l("gpt-norm", "正規化放哪", false, false),
                    l("stack", "疊幾層", false, true)]}
            ]},
            {"key": "design", "no": 2, "title": "專業設計", "one": "自己訂規格、算帳、拆真模型", "steps": [
                {"key": "design", "no": 1, "title": "定規格", "one": "先算帳再動手", "lessons": [
                    l("spec", "定規格", false, true)]},
                {"key": "arch", "no": 2, "title": "拆真模型", "one": "從設定檔重算參數量", "lessons": [
                    l("arch", "拆一個真模型", false, true)]}
            ]}
        ],
        "next": {"lesson": "text-2", "title": "BPE：常一起出現的就合成一塊"},
        "again": [
            {"lab": "tok-bpe", "q": "同一段英文，BPE 詞表從 1000 加到 32000，切出來的 token 數會？", "lesson": "tokens"},
            {"lab": "gone-lab", "q": "不在全圖上的課", "lesson": "nowhere"}
        ],
        "credits": [
            {"title": "AI Engineering From Scratch", "url": "https://github.com/rohitg00/ai-engineering-from-scratch", "license": "MIT，Copyright (c) 2026 Rohit Ghumare"},
            {"title": "Sebastian Raschka《Build a Large Language Model (From Scratch)》程式", "url": "https://github.com/rasbt/LLMs-from-scratch", "license": "Apache 2.0（只用程式，書的文字和圖不搬）"}
        ]
    })
}

/// 晶片全圖的一份樣子（測試、截圖用）：跨科的「要先會」、過關作品、選一條的段、還沒寫的課
pub fn chip_sample_json() -> Value {
    let l = |k: &str, kind: &str, t: &str, one: &str, done: bool, ready: bool| serde_json::json!({"key": k, "kind": kind, "title": t, "one": one, "done": done, "ready": ready});
    serde_json::json!({
        "title": "從認電阻到自己的晶片", "one": "共同基礎走完，選 AI、無線或網路晶片",
        "stages": [
            {"key": "l0", "no": 0, "title": "認零件", "one": "拿得出來、認得出來、接得對", "steps": [
                {"key": "parts", "title": "電阻", "lessons": [
                    l("resistor", "example", "電阻怎麼運作", "知道電阻為什麼會擋電流", false, false)],
                 "gate": l("led-on", "example", "接亮一顆 LED", "算對限流電阻", false, false)}]},
            {"key": "l1", "no": 1, "title": "電路", "one": "電壓電流怎麼走", "steps": [
                {"key": "rc", "title": "電阻和電容", "needs": ["parts"], "lessons": [
                    l("rc-charge", "example", "電壓為什麼要慢慢爬", "電阻和電容決定要等多久", true, true),
                    l("bridge-rectifier", "example", "橋式整流", "交流怎麼變直流", false, true)]}]},
            {"key": "l5", "no": 5, "title": "做成晶片", "one": "同一份設計從寫到送廠", "steps": [
                {"key": "flow", "title": "十二站", "needs": ["rc"], "lessons": [
                    l("synth", "station", "合成", "換成真的元件", false, true)]}]},
            {"key": "l6a", "no": "6A", "title": "AI 晶片", "one": "推理和訓練", "branch": true, "steps": [
                {"key": "mac", "title": "乘加陣列", "needs": ["llm:gpt", "flow"], "needs_name": {"llm:gpt": "組成 GPT"}, "lessons": [
                    l("spec", "llm", "一次推理要算多少", "算得出乘加次數", false, true),
                    l("future", "hologram", "這版不會開的", "", false, true)]}]},
            {"key": "l6b", "no": "6B", "title": "無線晶片", "branch": true, "ready": false, "steps": []},
            {"key": "l6c", "no": "6C", "title": "網路晶片", "branch": true, "steps": []}
        ],
        "next": {"lesson": "bridge-rectifier", "title": "橋式整流"},
        "again": [{"lab": "rc-1", "q": "過了一個時間常數，電壓到幾成？", "lesson": "rc-charge"}]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 晶片全圖跟_llm_同一種格式() {
        use crate::api::tests::{client, reply, serve_many};
        let body = json!({"map": chip_sample_json()}).to_string();
        let (base, asked) = serve_many(vec![reply("200 OK", "", body.as_bytes())]);
        let m = client(&base).chip_map().unwrap().unwrap();
        assert!(asked.join().unwrap()[0].contains("/eda/examples/chip?panel=map"));
        let rails = m.rails();
        let mac = &rails[3].steps[0];
        assert!(rails[3].branch && !rails[1].branch);
        assert_eq!(
            mac.needs,
            ["組成 GPT", "十二站"],
            "別張圖的名字後端給，這張的自己找"
        );
        assert!(mac.lessons[0].ready);
        assert!(!mac.lessons[1].ready, "這版不會開的課點不進去");
        assert_eq!(
            rails[0].steps[0].gate.as_ref().unwrap().title,
            "過關作品：接亮一顆 LED"
        );
        assert!(rails[1].here && rails.iter().filter(|r| r.here).count() == 1);
        // 一課都還沒寫的段：不寫 0／0；作品還沒取名就只寫「過關作品」，不重複
        let empty: Map = serde_json::from_value(serde_json::json!({"title": "t", "stages": [{
            "key": "a", "no": 1, "title": "認零件", "steps": [{"key": "b", "no": 1, "title": "電阻", "ready": false,
            "lessons": [], "total": 0, "gate": {"key": "gate-a", "title": "過關作品", "ready": false}}]}]}))
        .unwrap();
        let r = &empty.rails()[0];
        assert!(r.here, "沒有下一課時打開第一段");
        assert_eq!(
            (r.progress.as_str(), r.steps[0].count.as_str()),
            ("準備中", "")
        );
        assert_eq!(r.steps[0].gate.as_ref().unwrap().title, GATE);
        assert_eq!(m.go("led-on"), Some(Go::Example));
        assert_eq!(m.go("synth"), Some(Go::Station));
        assert_eq!(m.go("future"), None);
        assert_eq!(m.now().as_deref(), Some("bridge-rectifier"));
        assert_eq!(m.chip_head(), "現在學：電路 · 電阻和電容");
        assert!(m.chip_seen()[0].starts_with("晶片全圖："));
        assert_eq!(m.due().len(), 1);
        let after = |k: &str| m.after(k).map(|d| d.key);
        assert_eq!(after("rc-charge").as_deref(), Some("bridge-rectifier"));
        assert_eq!(
            after("bridge-rectifier").as_deref(),
            Some("synth"),
            "接到下一段"
        );
        assert_eq!(after("spec"), None, "後面的都還沒準備好");
        assert_eq!(after("cmos-nand"), None, "不在全圖上");
        assert_eq!(m.rail_at("led-on").unwrap().key, "l0", "過關作品也算那一段");
        assert!(m.rail_at("cmos-nand").is_none());
    }

    fn lesson(v: Value) -> Lesson {
        serde_json::from_value(v).unwrap()
    }

    const UNSEEN: [&str; 2] = ["one", "runs"];

    /// 後端送的每一欄都要有人收：45 課的說明、目標、誤會送了好幾天，App 沒收也沒人知道（#1500）。
    /// 這裡是正式站真的一課有的欄位；出版前檢查會另外拿正式站每一課的欄位跟這份比（工具不在這個 repo）
    #[test]
    fn 課的每一欄都收了() {
        let v = json!({
            "key": "arch-1", "step": "arch", "no": "11.2", "title": "t", "one": "全圖那行",
            "needs": ["design"], "unlocks": ["chip"], "prev": "arch", "next": "math-24",
            "goal": "會手算", "myth": "少了減平均就比較差", "note": "一。", "problem": "p",
            "build": {"kind": "norm"}, "derive": {"title": "推", "md": "m"},
            "real": {"title": "r", "rows": [["a"]]}, "keep": "k",
            "labs": [{"id": "a", "q": "?"}], "terms": [{"term": "x", "one": "y"}],
            "read": [{"kind": "wiki", "slug": "s"}], "ready": true,
            "sources": [{"url": "https://arxiv.org/abs/1910.07467", "license": "只引用", "version": "v", "title": "論文"}],
            "credits": [{"url": "https://arxiv.org/abs/1910.07467", "title": "同一篇"}, {"title": "沒網址"}],
            "runs": ["量的紀錄，給審查看，不畫"],
        });
        let l = lesson(v.clone());
        let got = format!("{l:?}");
        // one 在全圖那行、runs 是審查用的：這兩欄課頁不收
        for k in v
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| !UNSEEN.contains(&k.as_str()))
        {
            assert!(got.contains(&format!(" {k}: ")), "{k}");
        }
        assert_eq!((l.goal.as_str(), l.myth.is_empty()), ("會手算", false));
        let cited: Vec<_> = l.cited().into_iter().map(|c| c.title).collect();
        assert_eq!(cited, ["同一篇", "沒網址"], "同一個網址只列一次");
    }

    #[test]
    fn 說明分段() {
        let of = |note: &str| lesson(json!({"key": "a", "note": note})).notes();
        assert!(of("").is_empty());
        assert_eq!(
            of("第一段。\n\n第二段。"),
            ["第一段。", "第二段。"],
            "照寫的人分的"
        );
        let s = |n: usize| format!("{}。", "字".repeat(n - 1));
        let one = format!("{}{}{}{}", s(60), s(60), s(60), s(60));
        let got = of(&one);
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got.concat(), one, "一個字都不少");
        assert_eq!(
            of(&format!("{}{}", s(120), s(10))).len(),
            1,
            "剩一小句的不自己一段"
        );
        assert_eq!(of(&s(500)).len(), 1, "沒有句號就不硬切");
    }

    #[test]
    fn 讀得懂草案_壞的那格略過() {
        let m = sample();
        assert_eq!(m.pre.len(), 4);
        assert_eq!(m.stages[0].steps.len(), 3);
        assert_eq!(m.head(), "我的模型：v0 數次數的二字模型（loss 2.48）");
        assert_eq!(m.now().as_deref(), Some("text-2"));
        assert_eq!(
            m.next_line().unwrap(),
            "下一課：BPE：常一起出現的就合成一塊"
        );
        assert_eq!(m.due().len(), 1, "不在全圖上的課的題不算");
        assert_eq!(m.again_line().unwrap(), "今天再考 1 題");
        assert_eq!(m.credits.len(), 2);
        // 壞的課（沒有 key、不是物件）略過，別的照讀
        let bad: Map = serde_json::from_value(json!({
            "title": 3, "pre": [{"key": "math", "lessons": [{"title": "沒 key"}, 7, {"key": "a", "ready": "怪"}]}, "壞"],
            "stages": "不是陣列", "next": 5, "again": [{"q": "沒 lab"}], "credits": ["MIT", {"x": 1}, 3]
        }))
        .unwrap();
        assert_eq!(bad.title, "3");
        assert_eq!(bad.pre.len(), 1);
        assert_eq!(bad.pre[0].lessons.len(), 1);
        assert!(!bad.pre[0].lessons[0].ready, "ready 壞了當沒準備好");
        assert!(bad.stages.is_empty() && bad.next.is_none() && bad.again.is_empty());
        assert_eq!(bad.credits.len(), 1);
        assert_eq!(bad.head(), "我的模型還沒開始：做完第一課就有 v0");
        // ready 沒寫算準備好
        let m: Map =
            serde_json::from_value(json!({"pre": [{"key": "a", "lessons": [{"key": "x"}]}]}))
                .unwrap();
        assert!(m.pre[0].lessons[0].ready && m.pre[0].ready);
    }

    #[test]
    fn 軌_其他方向排最後_沒準備好的畫淡() {
        let m = sample();
        let rails = m.rails();
        let keys: Vec<_> = rails.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["math", "code", "sites", "build", "design", "other"]);
        let build = &rails[3];
        assert_eq!(build.title, "第 1 段：LLM 主線：做出來");
        assert_eq!(build.steps[0].title, "1 文字變數字");
        assert_eq!(build.steps[0].count, "1／3");
        assert_eq!(build.steps[0].needs, ["數學"]);
        assert_eq!(build.steps[1].needs, ["文字變數字"]);
        // 課頁的「先學過」：課、步、軌的代號都寫成名字，不認得的照寫
        assert_eq!(m.name("text-2"), "BPE：常一起出現的就合成一塊");
        assert_eq!(m.name(&m.stages[0].steps[0].key), "文字變數字");
        assert_eq!(m.name("math"), "數學");
        assert_eq!(m.name("nowhere"), "nowhere");
        let lesson = |needs: &[&str]| -> Lesson {
            serde_json::from_value(
                serde_json::json!({"key": "attn-1", "title": "注意力", "needs": needs}),
            )
            .unwrap()
        };
        let l = lesson(&["math", "text-2"]);
        let line = Map::needs_line(Some(&m), &l).unwrap();
        assert_eq!(line, "先學過：數學、BPE：常一起出現的就合成一塊");
        // 全圖還沒拿到：不把代號寫出來
        assert_eq!(Map::needs_line(None, &l), None);
        assert_eq!(Map::needs_line(Some(&m), &lesson(&[])), None);
        let text = &build.steps[0].lessons;
        assert!(text[0].done && !text[0].now);
        assert!(text[1].now && text[1].ready);
        assert!(!build.steps[1].lessons[1].ready);
        // 主題沒準備好：整條的課都淡
        assert!(!rails[2].steps[0].ready && !rails[2].steps[0].lessons[0].ready);
        assert_eq!(rails[2].progress, "做完 0／133 課");
        assert_eq!(rails[0].steps[0].title, "", "主題沒有分步");
        assert_eq!(m.progress(), "做完 4／547 課");
    }

    /// 晶片全圖借 LLM 的數學：排在第一段要用到的前面，不擋在「認零件」之前；沒人要用的留在最前面
    #[test]
    fn 借來的數學排在要用到的那段前面() {
        let l = |k: &str| json!([{"key": k}]);
        let m: Map = serde_json::from_value(json!({
            "pre": [
                {"key": "llm:math", "lessons": l("m")},
                {"key": "llm:grad", "lessons": l("g")},
                {"key": "llm:x", "lessons": l("x")}
            ],
            "stages": [
                {"key": "parts", "steps": [{"key": "power", "lessons": l("p")}]},
                {"key": "circuit", "steps": [{"key": "laws", "lessons": l("c")}, {"key": "rc", "needs": ["laws", "llm:grad"]}]},
                {"key": "ai", "steps": [{"key": "mac", "needs": ["llm:math", "llm:grad"], "lessons": l("a")}]}
            ]
        }))
        .unwrap();
        let keys: Vec<_> = m.rails().into_iter().map(|r| r.key).collect();
        assert_eq!(
            keys,
            ["llm:x", "parts", "llm:grad", "circuit", "llm:math", "ai"]
        );
        let order: Vec<_> = m.lessons().map(|l| l.key.as_str()).collect();
        assert_eq!(order, ["x", "p", "g", "c", "m", "a"]);
        assert_eq!(m.after("p").unwrap().key, "g", "下一課照同一個順序");
    }

    /// 在全圖上問 Natasha：她知道做到哪、下一課、哪裡還沒準備好；設計台的數字只有看得到的時候帶
    #[test]
    fn natasha_sees_the_map() {
        let mut t = Tour::default();
        assert!(t.seen().is_none() && t.on_desk(), "沒有全圖畫的是設計台");
        t.ask_map();
        assert!(!t.on_desk(), "還在讀");
        t.map = Some(sample());
        t.map_at = Fetch::Done;
        assert!(!t.on_desk());
        let say = t.seen().unwrap();
        assert_eq!(
            say[..5],
            [
                "LLM 全圖：做完 4／547 課",
                "我的模型：v0 數次數的二字模型（loss 2.48）",
                "下一課：BPE：常一起出現的就合成一塊",
                "今天再考 1 題",
                "數學：做完 2／5 課；還沒準備好 1 個：導數",
            ]
        );
        assert!(say.contains(&"兩個網站的課：做完 0／133 課；整條還沒準備好".to_owned()));
        // 開著一課：說那課；自己做是設計台、注意力的才看得到設計台
        for (kind, desk) in [
            ("desk", true),
            ("attn", true),
            ("vector", false),
            ("", false),
        ] {
            t.open = Some("a".into());
            t.lesson = Some(lesson(
                json!({"key": "a", "title": "向量", "build": {"kind": kind}}),
            ));
            assert_eq!(t.on_desk(), desk, "{kind}");
            assert!(t.seen().unwrap()[0].contains("向量"));
        }
        t.lesson = None;
        assert_eq!(t.seen().unwrap(), say, "課還沒拿到：全圖");
        assert!(!t.on_desk());
        // 上一課還留著、已經回全圖：講全圖
        t.lesson = Some(lesson(json!({"key": "a", "title": "向量"})));
        t.open = None;
        assert_eq!(t.seen().unwrap(), say);
        // 還沒準備好的名字太多：拆成幾行，不截掉
        let m = t.map.as_mut().unwrap();
        for l in &mut m.pre[0].lessons {
            (l.title, l.ready) = ("很長的課名".repeat(6), false);
        }
        let say = t.seen().unwrap();
        assert!(say.iter().all(|l| l.chars().count() <= 100));
        assert_eq!(say.concat().matches(&"很長的課名".repeat(6)).count(), 5);
    }

    #[test]
    fn 後端沒說下一課_接第一個準備好沒做完的() {
        let mut m = sample();
        m.next = None;
        assert_eq!(m.now().as_deref(), Some("math-3"));
        // 後端說的下一課還沒準備好：不帶他去
        m.next = Some(Next {
            lesson: "attn-2".into(),
            title: "x".into(),
        });
        assert_eq!(m.now().as_deref(), Some("math-3"));
        assert!(
            m.find("site-01-01").is_some_and(|l| !l.ready),
            "主題沒準備好，課也算沒準備好"
        );
    }

    #[test]
    fn 課_未知的種類當沒有_表格的數字收成字() {
        let l = lesson(json!({
            "key": "text-2", "no": 1.2, "title": "BPE", "prev": "tokens", "next": null,
            "problem": "字元切太長", "build": {"kind": "serve", "say": "拆機器"},
            "real": {"title": "切幾塊", "cols": ["模型", "詞表"], "rows": [["GPT-2", 50257], "壞的", [null, true]], "source": "https://a.b/c"},
            "keep": "切字表", "labs": [{"id": "a", "q": "?"}, 3], "terms": [{"term": "token", "one": "一塊"}, {"one": "沒 term"}],
            "credits": ["MIT"], "extra": {"沒看過": 1}
        }));
        assert_eq!(l.no, "1.2");
        assert_eq!(l.name(), "第 1.2 課：BPE");
        for no in ["", "math.1"] {
            let l = Lesson {
                no: no.into(),
                ..l.clone()
            };
            assert_eq!(l.name(), "BPE");
        }
        assert_eq!(l.build.kind, Make::None);
        let real = l.real.as_ref().unwrap();
        assert_eq!(real.rows, [vec!["GPT-2", "50257"], vec!["", ""]]);
        assert_eq!(real.link().as_deref(), Some("https://a.b/c"));
        assert_eq!((l.labs.len(), l.terms.len()), (1, 1));
        assert_eq!(l.next, None);
        let bpe = lesson(
            json!({"key": "b", "build": {"kind": "bpe", "params": {"text": "low lower lowest", "merges": 3}}}),
        );
        assert_eq!(bpe.build.kind, Make::Bpe);
        let b = bpe.build.bpe().unwrap();
        assert_eq!(b.steps.len(), 4);
        assert_eq!(b.steps[1].pair, ("l".into(), "o".into()));
        assert_eq!(b.steps[2].pair, ("lo".into(), "w".into()));
        assert_eq!(b.steps[0].count, 14);
        assert_eq!(b.steps[2].count, 8);
        assert_eq!(b.line(0), "一開始一個字母一塊，切成 14 塊");
        assert_eq!(
            b.line(2),
            "第 2 步：「lo」+「w」→「low」（出現 3 次），切成 8 塊"
        );
        // build 整個壞了當沒有
        assert_eq!(
            lesson(json!({"key": "c", "build": 5})).build,
            Build::default()
        );
        let d = lesson(json!({"key": "d", "build": {"kind": "desk"}}));
        assert_eq!(d.build.look(), "params");
        assert!(serde_json::from_value::<Lesson>(json!({"title": "沒 key"})).is_err());
    }

    fn tour(open: &str, prev: Option<&str>, next: Option<&str>) -> Tour {
        let mut t = Tour {
            map: Some(sample()),
            ..Default::default()
        };
        let n = t.ask_lesson(open);
        let l = lesson(json!({"key": open, "prev": prev, "next": next}));
        assert!(t.got_lesson(n, open, Ok(Some(l))));
        t
    }

    fn near(t: Tour) -> (Option<Near>, Option<Near>) {
        t.near(t.atlas(None))
    }

    // mutation：晶片課查 LLM 那張、題目送到 llm-from-scratch → 名字變 key、答案送錯地方
    #[test]
    fn 晶片課看晶片那張全圖() {
        assert_eq!((home("chip-power-01"), home("math-02")), (CHIP, LLM));
        let chip: Map = serde_json::from_value(chip_sample_json()).unwrap();
        let mut t = tour("chip-power-01", None, Some("rc-charge"));
        t.lesson.as_mut().unwrap().labs = vec![lab("p1")];
        assert!(t.atlas(None).is_none(), "晶片那張還沒拿到，不拿 LLM 的充數");
        let (_, n) = t.near(t.atlas(Some(&chip)));
        assert_eq!(n.unwrap().title, chip.find("rc-charge").unwrap().title);
        assert_eq!((t.lab_home("p1"), t.lab_home("p2")), (Some(CHIP), None));
        assert!(t.ask().unwrap().starts_with("我們來上晶片全圖的「"));
        assert!(t.seen().unwrap()[0].starts_with("晶片全圖的一課："));
        let t = tour("math-4", None, None);
        assert!(t.atlas(Some(&chip)) == t.map.as_ref());
        assert!(t.ask().unwrap().starts_with("我們來上 LLM 全圖的「"));
    }

    // mutation：不看 md 是不是空的 → 沒寫推導的課多一段空的「從原理推」
    #[test]
    fn 課的從原理推跟範例同一種() {
        let l = |v: Value| -> Lesson { serde_json::from_value(v).unwrap() };
        let x = l(
            json!({"key": "chip-resistor-01", "derive": {"title": " 歐姆定律 ", "from": "電荷守恆",
            "md": "$$I = nqvA$$", "sources": [{"title": "Kuphaldt", "page": "第 2 章", "license": "CC BY 4.0"}]}}),
        );
        let (title, md) = x.derivation().unwrap();
        assert_eq!((title.as_str(), x.real_name()), ("歐姆定律", "真的零件"));
        assert!(
            md.starts_with("$$I = nqvA$$") && md.contains("Kuphaldt，第 2 章，CC BY 4.0"),
            "{md}"
        );
        for d in [
            json!(null),
            json!({"title": "空的", "md": "  "}),
            json!("壞的"),
        ] {
            let x = l(json!({"key": "math-1", "derive": d}));
            assert_eq!((x.derivation(), x.real_name()), (None, "真的工具"));
        }
    }

    fn lab(id: &str) -> Lab {
        serde_json::from_value(json!({"id": id, "q": "?"})).unwrap()
    }

    #[test]
    fn 上一課下一課跳過沒準備好的() {
        // 後端給的就照後端
        let (p, n) = near(tour("text-2", Some("tokens"), Some("next")));
        assert_eq!(
            (p.unwrap().key, n.unwrap().key),
            ("tokens".into(), "next".into())
        );
        // 後端給的下一課在全圖上還沒準備好：往後找準備好的（gpt-embed、gpt-norm 都還沒好）
        let (_, n) = near(tour("attention", None, Some("attn-2")));
        assert_eq!(
            n.unwrap().key,
            "stack",
            "attn-2、gpt-embed、gpt-norm 都還沒好，跨到 stack"
        );
        let (p, _) = near(tour("stack", Some("gpt-norm"), None));
        assert_eq!(p.unwrap().key, "attention");
        // 後端沒給：照全圖那條軌（不跨到別條軌）
        let (p, n) = near(tour("tokens", None, None));
        assert_eq!((p, n.unwrap().key), (None, "text-2".into()));
        let (p, n) = near(tour("math-4", None, None));
        assert_eq!(
            (p.unwrap().key, n),
            ("math-3".into(), None),
            "math-5 還沒好，也不跳到程式設計"
        );
        // 後端給的在下一站：照後端跨過去，回來也一樣
        let (_, n) = near(tour("stack", None, Some("spec")));
        assert_eq!(n.unwrap().title, "定規格");
        let (p, _) = near(tour("spec", Some("stack"), None));
        assert_eq!(p.unwrap().key, "stack");
        // 後端給的不在全圖上：信後端
        let (_, n) = near(tour("math-4", None, Some("math-9")));
        assert_eq!(n.unwrap().key, "math-9");
    }

    #[test]
    fn 晚回來的不算_拿不到留著舊的() {
        let mut t = Tour::default();
        let a = t.ask_map();
        assert_eq!(t.map_at, Fetch::Wait);
        let b = t.ask_map();
        t.got_map(a, Ok(None));
        assert_eq!(t.map_at, Fetch::Wait, "舊的那次不算");
        t.got_map(b, Ok(Some(sample())));
        assert_eq!(t.map_at, Fetch::Done);
        let c = t.ask_map();
        assert_eq!(t.map_at, Fetch::Done, "有舊的照畫");
        t.got_map(c, Err(ApiError::Network("斷了".into())));
        assert!(matches!(t.map_at, Fetch::Fail(_)) && t.map.is_some());
        let d = t.ask_map();
        t.got_map(d, Ok(None));
        assert!(t.gone() && t.map.is_none(), "後端拿掉了：回學習路");
        // 課：換了課，前一課晚回來不算
        let x = t.ask_lesson("tokens");
        let y = t.ask_lesson("text-2");
        assert!(!t.got_lesson(x, "tokens", Ok(Some(lesson(json!({"key": "tokens"}))))));
        assert!(t.got_lesson(y, "text-2", Ok(None)));
        assert_eq!(t.lesson_at, Fetch::Gone);
        // 回全圖後才回來的不算
        let z = t.ask_lesson("text-2");
        t.close(&Desk::default());
        assert!(!t.got_lesson(z, "text-2", Ok(Some(lesson(json!({"key": "text-2"}))))));
        // 同一課開兩次：前一次晚回來（斷線）不能蓋掉這一次的
        let first = t.ask_lesson("text-2");
        let again = t.ask_lesson("text-2");
        assert!(!t.got_lesson(first, "text-2", Err(ApiError::Network("斷了".into()))));
        assert!(t.got_lesson(again, "text-2", Ok(Some(lesson(json!({"key": "text-2"}))))));
        assert_eq!(t.lesson_at, Fetch::Done);
    }

    // 線上真的 8 課（tests/llm-desk-builds.json，2026-12-31 照抄）。mutation：把整個 params 當設定讀 →
    // 每一課都沒擺進去、停在預設的小模型，畫面卻說擺好了（#1452）
    #[test]
    fn 線上的課都擺得進設計台() {
        let all: std::collections::BTreeMap<String, Value> =
            serde_json::from_str(include_str!("../../tests/llm-desk-builds.json")).unwrap();
        assert_eq!(all.len(), 8);
        for (k, b) in all {
            let (mut t, mut desk) = (Tour::default(), Desk::default());
            let n = t.ask_lesson(&k);
            t.got_lesson(n, &k, Ok(Some(lesson(json!({"key": k, "build": b})))));
            assert!(t.place(&mut desk), "{k}");
            let total: u64 = desk.view().total.value.replace(',', "").parse().unwrap();
            assert_eq!(json!(total), b["params"]["design"]["expect_params"], "{k}");
            assert!(t.desk_says().contains("擺好"), "{k}");
            let look = t.lesson.as_ref().unwrap().build.look().to_owned();
            assert_eq!(json!(look), b["params"]["look"], "{k}");
        }
        // 讀不懂：設計台不動，而且說出來
        let (mut t, mut desk) = (Tour::default(), Desk::default());
        let n = t.ask_lesson("x");
        let l =
            lesson(json!({"key": "x", "build": {"kind": "desk", "params": {"design": {"n": 1}}}}));
        t.got_lesson(n, "x", Ok(Some(l)));
        assert!(!t.place(&mut desk));
        assert_eq!(desk, Desk::default());
        assert!(t.desk_says().contains("讀不懂"));
    }

    // #107：再進同一課，設計台照撥過的擺，不回起點；換一課照那課的起點
    #[test]
    fn 再進同一課留著撥過的設計台() {
        let cfg = |i: usize| -> Value {
            serde_json::from_str(&super::super::PRESETS[i].config.export()).unwrap()
        };
        let (gpt2, small) = (cfg(3), cfg(0));
        let desk_lesson =
            |k: &str, p: &Value| lesson(json!({"key": k, "build": {"kind": "desk", "params": p}}));
        let mut t = Tour::default();
        let mut desk = Desk::default();
        let open = |t: &mut Tour, desk: &mut Desk, l: Lesson| {
            let n = t.ask_lesson(&l.key.clone());
            let k = l.key.clone();
            t.got_lesson(n, &k, Ok(Some(l)));
            t.place(desk)
        };
        assert!(open(&mut t, &mut desk, desk_lesson("spec", &gpt2)));
        let first = desk.clone();
        assert!(!t.touched(&desk), "剛擺好");
        let k0 = desk.view().knobs[0].at;
        desk.set(0, usize::from(k0 == 0));
        assert_ne!(desk, first);
        assert!(t.touched(&desk));
        let mine = desk.clone();
        // 同一課又拿了一次（重整）：設計台不動
        assert!(!open(&mut t, &mut desk, desk_lesson("spec", &gpt2)));
        assert_eq!(desk, mine);
        // 回全圖再進來：還是撥過的
        t.close(&desk);
        desk = Desk::default();
        assert!(t.touched(&desk), "回全圖了，撥過的還留著");
        assert!(open(&mut t, &mut desk, desk_lesson("spec", &gpt2)));
        assert_eq!(desk, mine, "不回到起點");
        // 換到另一課：照那課的起點；再回來還是撥過的
        assert!(open(&mut t, &mut desk, desk_lesson("tokens", &small)));
        assert_ne!(desk, mine);
        let tokens = desk.clone();
        assert!(open(&mut t, &mut desk, desk_lesson("spec", &gpt2)));
        assert_eq!(desk, mine);
        assert!(open(&mut t, &mut desk, desk_lesson("tokens", &small)));
        assert_eq!(desk, tokens);
        // 不是設計台的課不動設計台
        assert!(!open(
            &mut t,
            &mut desk,
            lesson(json!({"key": "x", "build": {"kind": "bpe"}}))
        ));
        assert_eq!(desk, tokens);
        // 讀不懂的設定不動
        t.close(&desk);
        assert!(!open(
            &mut t,
            &mut desk,
            desk_lesson("y", &json!({"n_layers": "壞"}))
        ));
        assert_eq!(desk, tokens);
    }

    #[test]
    fn 連網_沒有全圖回_none() {
        use crate::api::tests::{client, reply, serve_many};
        let body = serde_json::to_vec(&json!({"map": sample_json()})).unwrap();
        let (base, asked) = serve_many(vec![
            reply("200 OK", "", &body),
            reply("404 Not Found", "", b"{}"),
            reply("200 OK", "", b"{\"id\": \"llm-from-scratch\"}"),
            reply(
                "200 OK",
                "",
                b"{\"lesson\": {\"key\": \"text-2\", \"title\": \"BPE\"}}",
            ),
            reply("404 Not Found", "", b"{}"),
        ]);
        let c = client(&base);
        assert_eq!(c.llm_map().unwrap().unwrap().stages.len(), 2);
        assert_eq!(c.llm_map().unwrap(), None);
        assert_eq!(c.llm_map().unwrap(), None, "舊後端不認得 panel，回整個範例");
        assert_eq!(c.llm_lesson("text-2").unwrap().unwrap().title, "BPE");
        assert_eq!(c.llm_lesson("attn-2").unwrap(), None);
        let heads = asked.join().unwrap();
        assert!(heads[0].starts_with("get /api/v1/eda/examples/llm-from-scratch?panel=map "));
        assert!(heads[3].contains("panel=lesson&lesson=text-2"));
        assert!(c.llm_lesson("../x").is_err());
    }

    #[test]
    fn 數學課_認得五種_字照課給的() {
        let b = lesson(
            json!({"key": "m", "build": {"kind": "matmul", "say": "點格子",
            "params": {"guess": "幾成？", "steps": ["一", "二"], "formula": "壞的"}}}),
        )
        .build;
        assert_eq!(b.kind, Make::Math("matmul"));
        assert_eq!((b.guess(), b.steps()), (Some("幾成？"), vec!["一", "二"]));
        assert!(b.formula().is_empty());
        for k in MATH {
            let b = lesson(json!({"key": "m", "build": {"kind": k}})).build;
            assert_eq!(b.kind, Make::Math(k));
        }
        let b = lesson(json!({"key": "m", "build": {"kind": "matrix"}})).build;
        assert_eq!(b.kind, Make::None);
    }

    #[test]
    fn 評估課載入各自的互動和進度() {
        let mut toys = Toys::default();
        for (key, kind, params, state) in [
            ("eval-2", "splitdoc", json!({"docs": 2}), json!({"mode": 1})),
            (
                "math-27",
                "maskmean",
                json!({"lengths": [2, 6]}),
                json!({"a": 3}),
            ),
            (
                "eval-3",
                "strideeval",
                json!({"strides": [1, 2, 4]}),
                json!({"win": 2}),
            ),
        ] {
            let b: Build = serde_json::from_value(json!({"kind": kind, "params": params})).unwrap();
            assert_eq!(b.kind, Make::Math(kind));
            assert_eq!(b.params, params);
            toys.put(key, Some(state), None);
        }
        toys.put("math-27", None, None);
        assert_eq!(toys.get("eval-2"), Some(&json!({"mode": 1})));
        assert_eq!(toys.get("math-27"), None);
        assert_eq!(toys.get("eval-3"), Some(&json!({"win": 2})));
    }

    #[test]
    fn 式子的下標切出來() {
        let f = |s: &str| {
            let v = subs(s);
            (v.iter())
                .map(|(t, sub)| if *sub { format!("[{t}]") } else { t.clone() })
                .collect::<String>()
        };
        assert_eq!(f("Yᵢⱼ = Σₖ XᵢₖWₖⱼ"), "Y[ij] = Σ[k] X[ik]W[kj]");
        assert_eq!(f("誤差和 h² 同級"), "誤差和 h² 同級");
        assert_eq!(f("xₙ₋₁"), "x[n−1]");
        assert!(subs("").is_empty());
    }

    #[test]
    fn 數學課撥過的_關掉再開還在_回到一開始就不記() {
        let d = std::env::temp_dir().join(format!("nook-toys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Toys::stored(&d);
        t.put("math-01", Some(json!({"a": [3, 4]})), Some(&d));
        t.put("math-02", Some(json!(1)), Some(&d));
        t.put("math-02", None, Some(&d));
        let back = Toys::stored(&d);
        assert_eq!(back.get("math-01"), Some(&json!({"a": [3, 4]})));
        assert_eq!(back.get("math-02"), None);
        std::fs::write(d.join("llm/math.json"), "壞的").unwrap();
        assert_eq!(Toys::stored(&d), Toys::default());
        let _ = std::fs::remove_dir_all(&d);
    }
}
