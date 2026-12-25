//! 跑自己訓練的模型：讀訓練程式存的 safetensors，一次一個 token 往前算（llama2.c 的寫法：f32、
//! 一次一段文字），取樣，邊算邊把裡面拿出來看：機率、每頭注意力、logit lens、關掉某個頭差多少。
//! 純 Rust、不連網、不加套件，電腦手機同一份。
//!
//! # 模型檔：safetensors（訓練程式照這份存）
//!
//! 張量名字照 llama2.c 的 `model.py`（也就是 Meta Llama 的命名）；它沒有的（學的位置、偏移、
//! LayerNorm 的 bias）照同一個樣子補。正規化（[`Config::norm`]）和線性層的偏移（[`Config::bias`]）
//! 是分開的兩個設定：Llama 是 (Rms, 沒偏移)、GPT-2 是 (Layer, 有偏移)，其他組合也收。
//! 形狀照 PyTorch 的 `nn.Linear`：weight 是 [輸出, 輸入]、列優先（GPT-2 原版的 Conv1D 是
//! [輸入, 輸出]，要轉置後再存）。記號：
//! d＝寬度、h＝頭數、k＝KV 頭數、s＝d/h（每頭寬度）、f＝前饋寬度（[`Config::ffn_width`]）、
//! v＝詞表大小、t＝上下文長度、i＝第幾層（從 0 起、十進位、不補零）。
//!
//! | 名字 | 形狀 | 什麼時候有 |
//! |---|---|---|
//! | `tok_embeddings.weight` | [v, d] | 一定有 |
//! | `pos_embeddings.weight` | [t, d] | 位置編碼是「學的」（Learned） |
//! | `layers.{i}.attention_norm.weight` | [d] | 正規化是 Rms 或 Layer |
//! | `layers.{i}.attention_norm.bias` | [d] | 正規化是 Layer |
//! | `layers.{i}.attention.wq.weight` | [h·s, d] | 一定有 |
//! | `layers.{i}.attention.wq.bias` | [h·s] | `bias`（線性層帶偏移） |
//! | `layers.{i}.attention.wk.weight` | [k·s, d] | 一定有 |
//! | `layers.{i}.attention.wk.bias` | [k·s] | `bias`（線性層帶偏移） |
//! | `layers.{i}.attention.wv.weight` | [k·s, d] | 一定有 |
//! | `layers.{i}.attention.wv.bias` | [k·s] | `bias`（線性層帶偏移） |
//! | `layers.{i}.attention.wo.weight` | [d, h·s] | 一定有 |
//! | `layers.{i}.attention.wo.bias` | [d] | `bias`（線性層帶偏移） |
//! | `layers.{i}.ffn_norm.weight` | [d] | 正規化是 Rms 或 Layer |
//! | `layers.{i}.ffn_norm.bias` | [d] | 正規化是 Layer |
//! | `layers.{i}.feed_forward.w1.weight` | [f, d] | 一定有 |
//! | `layers.{i}.feed_forward.w1.bias` | [f] | `bias`（線性層帶偏移） |
//! | `layers.{i}.feed_forward.w3.weight` | [f, d] | 前饋是 SwiGLU |
//! | `layers.{i}.feed_forward.w3.bias` | [f] | SwiGLU 而且 `bias` |
//! | `layers.{i}.feed_forward.w2.weight` | [d, f] | 一定有 |
//! | `layers.{i}.feed_forward.w2.bias` | [d] | `bias`（線性層帶偏移） |
//! | `norm.weight` | [d] | 正規化是 Rms 或 Layer |
//! | `norm.bias` | [d] | 正規化是 Layer |
//! | `output.weight` | [v, d] | 不綁嵌入時；綁的時候**不要存**（只留 `tok_embeddings.weight`） |
//!
//! 多一個、少一個、形狀不對都拒收。dtype 只收 F32、F16、BF16（每個張量可以不一樣），讀進來一律轉 f32；
//! 設定裡的 `bits` 不影響讀檔。`__metadata__` 可以有，值只能是字串，這裡不拿來用。
//! 標頭要小於 1 MB，JSON 裡同一層的鍵不能重複；張量的資料從 0 開始一個接一個放，不重疊、沒有空隙，最後剛好到檔尾。
//! 數字要是有限的（NaN、無限大拒收，說這次練壞了）。
//!
//! # 怎麼算（訓練程式要一樣，否則對不上答案）
//!
//! - 前置正規化（Pre-LN）：`x += attn(norm1(x))`、`x += ffn(norm2(x))`，最後 `logits = out(norm(x))`。沒有 dropout。
//! - 正規化：Rms 是 RMSNorm `x / sqrt(mean(x²) + 1e-5) · w`；Plain 是同一個式子、沒有 w；
//!   Layer 是 LayerNorm `(x − mean) / sqrt(var + 1e-5) · w + b`（var 除以 d）。
//! - 線性層（q、k、v、o、w1、w2、w3）有偏移時是 `W x + b`。
//! - 輸入：`tok_embeddings[token]`，學的位置再加 `pos_embeddings[pos]`（pos 從 0 起）。
//! - 注意力：分數 `q·k / sqrt(s)`，只看自己和前面；GQA 第 j 個查詢頭用第 `j / (h/k)` 個 KV 頭
//!   （跟 llama2.c 的 `repeat_kv`、PyTorch 的 `repeat_interleave` 一樣）。
//! - RoPE：每頭裡兩兩一組 `(2m, 2m+1)` 轉 `pos / 10000^(2m/s)`（llama2.c 的 `view_as_complex` 那種，
//!   不是 Hugging Face 的前半、後半）。只轉 q、k。
//! - ALiBi：第 j 個頭的斜率照 Press 的 `get_slopes`（h 是 2 的次方時是 `2^(−8(j+1)/h)`），
//!   分數加 `−斜率 · (查詢位置 − 鍵的位置)`。
//! - 前饋：GELU 用精確版（erf，就是 `nn.GELU()` 的預設，不是 tanh 近似）`w2(gelu(w1 x))`；
//!   ReLU² 是 `w2(relu(w1 x)²)`；SwiGLU 是 `w2(silu(w1 x) ⊙ w3 x)`。
//! - 輸出層沒有偏移；綁嵌入時 `logits = tok_embeddings · x`。
//!
//! 設計台上還有、這裡還不能跑的：Post-LN、QK-norm、MoE（專家多於一個或有共享專家）、MLA、滑動窗。
//! 用了就在讀檔前拒收（`LoadError::Unsupported`），不會默默照別的算。`bits`、`kv_bits`、
//! 訓練那幾項跟往前算無關，不看。
//!
//! # 字元詞表（`vocab.json`，放在 `model.safetensors` 旁邊）
//!
//! ```json
//! {"kind": "char", "tokens": ["\n", " ", "!", "a", "b"], "unk": 1}
//! ```
//!
//! - `kind` 現在只有 `"char"`（BPE 之後再加別的值）。
//! - `tokens[n]` 是第 n 號 token，每個字串剛好一個 Unicode 字元，不能重複，個數要等於設定的詞表大小。
//! - `unk` 可以不寫：寫了，詞表裡沒有的字編成這一號；沒寫，遇到沒有的字就說是哪個字、不編。
//! - 不能有別的欄位，整個檔小於 1 MB。沒有開頭記號（BOS），所以開頭至少要一個字。

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::Read;
use std::path::Path;

use serde_json::Value;

use super::{Config, Fault, Ffn, Norm, Pos};

/// 標頭（JSON 那段）的上限，不含
pub const MAX_HEADER: u64 = 1 << 20;
/// 設定推出來的張量超過這麼多個就不讀：1 MB 的標頭本來就寫不下
pub const MAX_TENSORS: u128 = 50_000;
/// 正規化分母裡加的那一點
pub const EPS: f32 = 1e-5;
/// RoPE 的底
pub const ROPE_BASE: f32 = 10_000.;
/// 機率列幾個
pub const TOP: usize = 20;
/// logit lens 每層列幾個
pub const LENS: usize = 5;
/// 詞表檔的上限
pub const MAX_VOCAB_FILE: usize = 1 << 20;

/// 模型檔裡的數字格式
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dtype {
    F32,
    F16,
    Bf16,
}

impl Dtype {
    fn parse(s: &str) -> Option<Dtype> {
        match s {
            "F32" => Some(Dtype::F32),
            "F16" => Some(Dtype::F16),
            "BF16" => Some(Dtype::Bf16),
            _ => None,
        }
    }

    pub fn size(self) -> usize {
        match self {
            Dtype::F32 => 4,
            Dtype::F16 | Dtype::Bf16 => 2,
        }
    }
}

/// 讀不進來的原因，都寫是哪個張量
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadError {
    Config(Fault),
    /// 設計台上有、這裡還不能跑的設計（Post-LN、QK-norm、MoE、MLA、滑動窗）
    Unsupported(&'static str),
    /// 設定推出來的張量太多
    TooManyTensors(u128),
    /// 連 8 byte 的長度都沒有
    Short,
    HeaderSize(u64),
    /// 標頭長度超過檔案
    HeaderPastEnd,
    Json(String),
    /// 某個張量的描述長得不對
    Entry {
        name: String,
        why: &'static str,
    },
    Dtype {
        name: String,
        dtype: String,
    },
    Missing(String),
    Extra(String),
    Shape {
        name: String,
        want: Vec<usize>,
        got: Vec<u64>,
    },
    /// 資料位置超出檔案
    OutOfFile(String),
    Overlap {
        first: String,
        second: String,
    },
    /// 這個張量前面有一段沒用到
    Gap(String),
    /// 最後一個張量後面還有東西
    Trailing(u64),
    TooBig {
        size: u64,
        limit: u64,
    },
    Metadata(String),
    NotFinite(String),
    Io(String),
}

/// 檔裡寫的名字可能很長（標頭最多 1 MB），顯示前截到 80 個字
fn cut(s: &str) -> std::borrow::Cow<'_, str> {
    const MOST: usize = 80;
    match s.char_indices().nth(MOST) {
        Some((at, _)) => format!("{}…", &s[..at]).into(),
        None => s.into(),
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Config(why) => write!(f, "模型設定不能用：{why:?}"),
            LoadError::Unsupported(what) => write!(f, "這個設計用了 {what}，現在還不能跑"),
            LoadError::TooManyTensors(n) => write!(f, "設定推出來有 {n} 個張量，太多了"),
            LoadError::Short => write!(f, "檔案太短，連標頭長度都沒有"),
            LoadError::HeaderSize(n) => write!(f, "標頭 {n} byte，要小於 1 MB"),
            LoadError::HeaderPastEnd => write!(f, "標頭長度超過檔案"),
            LoadError::Json(e) => write!(f, "標頭不是合法的 JSON：{}", cut(e)),
            LoadError::Entry { name, why } => write!(f, "{}：{why}", cut(name)),
            LoadError::Dtype { name, dtype } => {
                write!(
                    f,
                    "{} 的 dtype 是 {}，只收 F32、F16、BF16",
                    cut(name),
                    cut(dtype)
                )
            }
            LoadError::Missing(name) => write!(f, "少了 {}", cut(name)),
            LoadError::Extra(name) => write!(f, "多了 {}，設定裡沒有這個", cut(name)),
            LoadError::Shape { name, want, got } => {
                write!(
                    f,
                    "{} 的形狀是 {}，設定要 {want:?}",
                    cut(name),
                    cut(&format!("{got:?}"))
                )
            }
            LoadError::OutOfFile(name) => write!(f, "{} 的資料超出檔案", cut(name)),
            LoadError::Overlap { first, second } => {
                write!(f, "{} 和 {} 的資料重疊", cut(first), cut(second))
            }
            LoadError::Gap(name) => write!(f, "{} 前面有一段空著，資料要一個接一個放", cut(name)),
            LoadError::Trailing(n) => write!(f, "資料後面多了 {n} byte，要剛好到檔尾"),
            LoadError::TooBig { size, limit } => {
                write!(f, "檔案 {size} byte，超過這個設定最多 {limit} byte")
            }
            LoadError::Metadata(key) => write!(f, "__metadata__ 的 {} 不是字串", cut(key)),
            LoadError::NotFinite(name) => write!(f, "{} 裡有 NaN 或無限大：這次練壞了", cut(name)),
            LoadError::Io(e) => write!(f, "讀不到檔案：{}", cut(e)),
        }
    }
}

impl std::error::Error for LoadError {}

/// 跑不下去的原因
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    /// 沒有開頭
    Empty,
    /// token 編號超過詞表
    Token(u32),
    /// 已經寫到這麼長，不能再多
    Full(usize),
    /// 要關的層或頭不存在
    Knockout,
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Empty => write!(f, "至少要給一個 token 當開頭"),
            RunError::Token(t) => write!(f, "token {t} 超過詞表"),
            RunError::Full(n) => write!(f, "已經 {n} 個 token，超過上下文"),
            RunError::Knockout => write!(f, "要關的層或頭不存在"),
        }
    }
}

impl std::error::Error for RunError {}

/// 這個設計的模型檔最大多大：長度、標頭上限，加上每個數最多 4 byte（F32）再多留一成
pub fn most_bytes(cfg: &Config) -> u128 {
    u128::from(8 + MAX_HEADER) + cfg.params().total().saturating_mul(44) / 10
}

/// 這裡還不能跑的設計：回它叫什麼，都能跑時回 `None`。
/// `bits`、`kv_bits`、訓練那幾項跟往前算無關，不看。
pub fn unsupported(cfg: &Config) -> Option<&'static str> {
    if cfg.post {
        Some("Post-LN")
    } else if cfg.qk_norm {
        Some("QK-norm")
    } else if cfg.experts > 1 || cfg.shared > 0 {
        Some("MoE")
    } else if cfg.mla > 0 {
        Some("MLA")
    } else if cfg.window > 0 {
        Some("滑動窗")
    } else {
        None
    }
}

/// 照設定推出來、檔案裡要有的張量：名字和形狀，順序跟上面那張表一樣。
/// 設定要先過 [`Config::check`]、[`unsupported`] 要是 `None`；
/// 層數很大時這張表也很大，讀檔前先用 [`tensor_count`] 看。
pub fn layout(cfg: &Config) -> Vec<(String, Vec<usize>)> {
    let [l, d, kv, t, v] =
        [cfg.layers, cfg.width, cfg.kv, cfg.context, cfg.vocab].map(|n| n as usize);
    let (s, f) = (cfg.head() as usize, cfg.ffn_width() as usize);
    let kd = kv * s;
    let mut out = vec![("tok_embeddings.weight".to_string(), vec![v, d])];
    if cfg.pos == Pos::Learned {
        out.push(("pos_embeddings.weight".into(), vec![t, d]));
    }
    let norm = |out: &mut Vec<(String, Vec<usize>)>, name: &str| {
        if cfg.norm != Norm::Plain {
            out.push((format!("{name}.weight"), vec![d]));
        }
        if cfg.norm == Norm::Layer {
            out.push((format!("{name}.bias"), vec![d]));
        }
    };
    let lin = |out: &mut Vec<(String, Vec<usize>)>, name: String, o: usize, i: usize| {
        out.push((format!("{name}.weight"), vec![o, i]));
        if cfg.bias {
            out.push((format!("{name}.bias"), vec![o]));
        }
    };
    for i in 0..l {
        let p = format!("layers.{i}");
        norm(&mut out, &format!("{p}.attention_norm"));
        lin(&mut out, format!("{p}.attention.wq"), d, d);
        lin(&mut out, format!("{p}.attention.wk"), kd, d);
        lin(&mut out, format!("{p}.attention.wv"), kd, d);
        lin(&mut out, format!("{p}.attention.wo"), d, d);
        norm(&mut out, &format!("{p}.ffn_norm"));
        lin(&mut out, format!("{p}.feed_forward.w1"), f, d);
        if cfg.ffn == Ffn::SwiGlu {
            lin(&mut out, format!("{p}.feed_forward.w3"), f, d);
        }
        lin(&mut out, format!("{p}.feed_forward.w2"), d, f);
    }
    norm(&mut out, "norm");
    if !cfg.tie {
        out.push(("output.weight".into(), vec![v, d]));
    }
    out
}

/// [`layout`] 有幾個，不用真的列出來
pub fn tensor_count(cfg: &Config) -> u128 {
    let norm = match cfg.norm {
        Norm::Plain => 0,
        Norm::Rms => 1,
        Norm::Layer => 2,
    };
    let mats = 6 + u128::from(cfg.ffn == Ffn::SwiGlu);
    let lin = 1 + u128::from(cfg.bias);
    1 + u128::from(cfg.pos == Pos::Learned)
        + u128::from(cfg.layers) * (2 * norm + mats * lin)
        + norm
        + u128::from(!cfg.tie)
}

/// 半精度轉 f32（IEEE 754 binary16）
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from(h >> 15) << 31;
    let exp = u32::from((h >> 10) & 0x1f);
    let man = u32::from(h & 0x3ff);
    let mag = match exp {
        // 0 或次正規數：man × 2^-24，f32 剛好放得下
        0 => {
            let v = man as f32 / 16_777_216.;
            return if sign == 0 { v } else { -v };
        }
        31 => 0x7f80_0000 | (man << 13),
        _ => ((exp + 112) << 23) | (man << 13),
    };
    f32::from_bits(sign | mag)
}

/// bfloat16 轉 f32：就是 f32 的前 16 位元
pub fn bf16_to_f32(h: u16) -> f32 {
    f32::from_bits(u32::from(h) << 16)
}

struct Entry {
    name: String,
    dtype: Dtype,
    shape: Vec<u64>,
    begin: usize,
    end: usize,
}

/// 讀成 `Value`，但任何一層的物件有重複的鍵就不收（serde_json 預設留後面那個、不報錯）
struct Strict(Value);

impl<'de> serde::Deserialize<'de> for Strict {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Strict, D::Error> {
        d.deserialize_any(StrictVisitor).map(Strict)
    }
}

struct StrictVisitor;

impl<'de> serde::de::Visitor<'de> for StrictVisitor {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number))
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_string()))
    }
    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut v = Vec::new();
        while let Some(Strict(x)) = seq.next_element()? {
            v.push(x);
        }
        Ok(Value::Array(v))
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut m = serde_json::Map::new();
        while let Some(k) = map.next_key::<String>()? {
            if m.contains_key(&k) {
                return Err(serde::de::Error::custom(format!("鍵 {k} 重複")));
            }
            let Strict(v) = map.next_value()?;
            m.insert(k, v);
        }
        Ok(Value::Object(m))
    }
}

fn entry(name: &str, v: &Value, data_len: usize) -> Result<Entry, LoadError> {
    let bad = |why| LoadError::Entry {
        name: name.to_string(),
        why,
    };
    let Value::Object(m) = v else {
        return Err(bad("描述不是物件"));
    };
    if m.keys()
        .any(|k| !matches!(k.as_str(), "dtype" | "shape" | "data_offsets"))
    {
        return Err(bad("描述只能有 dtype、shape、data_offsets"));
    }
    let dtype = m
        .get("dtype")
        .and_then(Value::as_str)
        .ok_or(bad("缺 dtype"))?;
    let dtype = Dtype::parse(dtype).ok_or_else(|| LoadError::Dtype {
        name: name.to_string(),
        dtype: dtype.to_string(),
    })?;
    let shape = m
        .get("shape")
        .and_then(Value::as_array)
        .ok_or(bad("缺 shape"))?;
    let shape = (shape.iter().map(Value::as_u64).collect::<Option<Vec<_>>>())
        .ok_or(bad("shape 要是整數"))?;
    let offs = m
        .get("data_offsets")
        .and_then(Value::as_array)
        .ok_or(bad("缺 data_offsets"))?;
    let [Some(begin), Some(end)] = [offs.first(), offs.get(1)].map(|o| o.and_then(Value::as_u64))
    else {
        return Err(bad("data_offsets 要是兩個整數"));
    };
    if offs.len() != 2 {
        return Err(bad("data_offsets 要是兩個整數"));
    }
    let n = (shape.iter().try_fold(1u64, |a, &b| a.checked_mul(b)))
        .and_then(|n| n.checked_mul(dtype.size() as u64))
        .ok_or(bad("形狀太大"))?;
    if begin > end || end - begin != n {
        return Err(bad("data_offsets 的長度跟形狀、dtype 對不上"));
    }
    if end > data_len as u64 {
        return Err(LoadError::OutOfFile(name.to_string()));
    }
    Ok(Entry {
        name: name.to_string(),
        dtype,
        shape,
        begin: begin as usize,
        end: end as usize,
    })
}

/// 讀檔、檢查，回每個張量轉好的 f32
/// 照順序讀：先讀長度和標頭、全部核對過，再一個一個張量讀進來轉成 f32。
/// 不先把整個檔放進記憶體，讀大模型時記憶體最多約一份模型，不是兩份（#1195）。
/// `size` 是整個檔幾 byte（不知道給 None：讀完再看後面還有沒有東西）；`most` 是最多收幾 byte
fn parse(
    cfg: &Config,
    r: &mut impl Read,
    size: Option<u64>,
    most: u128,
) -> Result<HashMap<String, Vec<f32>>, LoadError> {
    let io = |e: std::io::Error| LoadError::Io(e.to_string());
    let eof = |e: &std::io::Error| e.kind() == std::io::ErrorKind::UnexpectedEof;
    // 說的大小連標頭長度都裝不下（真的內容可能比較長）：不往下減
    if size.is_some_and(|s| s < 8) {
        return Err(LoadError::Short);
    }
    let mut len = [0u8; 8];
    r.read_exact(&mut len)
        .map_err(|e| if eof(&e) { LoadError::Short } else { io(e) })?;
    let n = u64::from_le_bytes(len);
    if n >= MAX_HEADER {
        return Err(LoadError::HeaderSize(n));
    }
    if size.is_some_and(|s| n > s - 8) {
        return Err(LoadError::HeaderPastEnd);
    }
    let mut head = vec![0u8; n as usize];
    r.read_exact(&mut head).map_err(|e| {
        if eof(&e) {
            LoadError::HeaderPastEnd
        } else {
            io(e)
        }
    })?;
    // 不知道多大：先當成夠大，讀張量時讀不到就是超出檔案
    let data_len = size.map_or(usize::MAX, |s| (s - 8 - n) as usize);
    let head = serde_json::from_slice::<Strict>(&head)
        .map_err(|e| LoadError::Json(e.to_string()))?
        .0;
    let Value::Object(map) = head else {
        return Err(LoadError::Json("最外層不是物件".into()));
    };
    let mut entries = Vec::new();
    for (name, v) in &map {
        if name == "__metadata__" {
            let Value::Object(meta) = v else {
                return Err(LoadError::Metadata(name.clone()));
            };
            if let Some((k, _)) = meta.iter().find(|(_, v)| !v.is_string()) {
                return Err(LoadError::Metadata(k.clone()));
            }
            continue;
        }
        entries.push(entry(name, v, data_len)?);
    }

    let count = tensor_count(cfg);
    if count > MAX_TENSORS {
        return Err(LoadError::TooManyTensors(count));
    }
    let want = layout(cfg);
    let have: HashMap<&str, &Entry> = entries.iter().map(|e| (e.name.as_str(), e)).collect();
    for (name, shape) in &want {
        let e = have
            .get(name.as_str())
            .ok_or_else(|| LoadError::Missing(name.clone()))?;
        if e.shape.len() != shape.len() || e.shape.iter().zip(shape).any(|(&a, &b)| a != b as u64) {
            return Err(LoadError::Shape {
                name: name.clone(),
                want: shape.clone(),
                got: e.shape.clone(),
            });
        }
    }
    if entries.len() != want.len() {
        let known: HashSet<&str> = want.iter().map(|(n, _)| n.as_str()).collect();
        let mut extra: Vec<&str> = (entries.iter().map(|e| e.name.as_str()))
            .filter(|n| !known.contains(n))
            .collect();
        extra.sort_unstable();
        return Err(LoadError::Extra(extra.first().unwrap_or(&"?").to_string()));
    }

    let mut order: Vec<&Entry> = entries.iter().collect();
    order.sort_by_key(|e| (e.begin, e.end));
    let mut at = 0;
    let mut prev: Option<&Entry> = None;
    for e in order {
        if e.begin < at {
            return Err(LoadError::Overlap {
                first: prev.map_or_else(String::new, |p| p.name.clone()),
                second: e.name.clone(),
            });
        }
        if e.begin > at {
            return Err(LoadError::Gap(e.name.clone()));
        }
        at = e.end;
        prev = Some(e);
    }
    if size.is_some() && at != data_len {
        return Err(LoadError::Trailing((data_len - at) as u64));
    }
    let total = 8 + u128::from(n) + at as u128;
    if total > most {
        return Err(LoadError::TooBig {
            size: total.min(u128::from(u64::MAX)) as u64,
            limit: most.min(u128::from(u64::MAX)) as u64,
        });
    }

    // 照位置順序讀（上面核過沒有重疊、沒有空隙），每次讀一小段就轉
    entries.sort_by_key(|e| e.begin);
    let mut buf = vec![0u8; 64 * 1024];
    let mut out = HashMap::with_capacity(entries.len());
    for e in entries {
        let width = e.dtype.size();
        let mut v: Vec<f32> = Vec::with_capacity((e.end - e.begin) / width);
        let mut left = e.end - e.begin;
        while left > 0 {
            let k = left.min(buf.len());
            r.read_exact(&mut buf[..k]).map_err(|err| {
                if eof(&err) {
                    LoadError::OutOfFile(e.name.clone())
                } else {
                    io(err)
                }
            })?;
            let raw = &buf[..k];
            match e.dtype {
                Dtype::F32 => v.extend(
                    raw.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f32::from_le_bytes(*b)),
                ),
                Dtype::F16 => v.extend(
                    (raw.as_chunks::<2>().0.iter()).map(|b| f16_to_f32(u16::from_le_bytes(*b))),
                ),
                Dtype::Bf16 => v.extend(
                    (raw.as_chunks::<2>().0.iter()).map(|b| bf16_to_f32(u16::from_le_bytes(*b))),
                ),
            }
            left -= k;
        }
        if !v.iter().all(|x| x.is_finite()) {
            return Err(LoadError::NotFinite(e.name));
        }
        out.insert(e.name, v);
    }
    // 最後一個張量後面不能還有東西：不知道多大的、或說的大小不準的（最多數到 most 為止）
    let room = (most - total).min(u128::from(u64::MAX - 1)) as u64;
    let extra = std::io::copy(&mut r.take(room + 1), &mut std::io::sink()).map_err(io)?;
    if extra > 0 {
        return Err(LoadError::Trailing(extra));
    }
    Ok(out)
}

/// 點積：八格一起加，編譯器才會用上向量指令；加的順序固定，同一台機器結果固定
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let (ac, ar) = a.as_chunks::<8>();
    let (bc, br) = b.as_chunks::<8>();
    let mut acc = [0f32; 8];
    for (x, y) in ac.iter().zip(bc) {
        for ((s, x), y) in acc.iter_mut().zip(x).zip(y) {
            *s += x * y;
        }
    }
    let mut s = ((acc[0] + acc[4]) + (acc[1] + acc[5])) + ((acc[2] + acc[6]) + (acc[3] + acc[7]));
    for (x, y) in ar.iter().zip(br) {
        s += x * y;
    }
    s
}

/// 一個線性層：w 是 [輸出, 輸入]
#[derive(Clone, Debug)]
struct Lin {
    w: Vec<f32>,
    b: Option<Vec<f32>>,
    inp: usize,
}

impl Lin {
    fn out(&self) -> usize {
        self.w.len() / self.inp
    }

    fn bias(&self, r: usize) -> f32 {
        self.b.as_ref().map_or(0., |b| b[r])
    }

    /// y = W x + b
    fn apply(&self, x: &[f32], y: &mut [f32]) {
        for (r, (row, y)) in self.w.chunks_exact(self.inp).zip(y.iter_mut()).enumerate() {
            *y = dot(row, x) + self.bias(r);
        }
    }

    /// 好幾列一起：W 的一列讀進來，跟每一列輸入都乘完再換下一列
    fn rows(&self, xs: &[f32], n: usize) -> Vec<f32> {
        let o = self.out();
        let mut y = vec![0.; n * o];
        for (r, row) in self.w.chunks_exact(self.inp).enumerate() {
            let b = self.bias(r);
            for (t, x) in xs.chunks_exact(self.inp).enumerate() {
                y[t * o + r] = dot(row, x) + b;
            }
        }
        y
    }
}

#[derive(Clone, Debug)]
struct Normalizer {
    w: Option<Vec<f32>>,
    b: Option<Vec<f32>>,
    /// LayerNorm；不是就是 RMSNorm
    layer: bool,
}

impl Normalizer {
    fn apply(&self, x: &[f32], y: &mut [f32]) {
        let d = x.len() as f64;
        let mean = if self.layer {
            x.iter().map(|&v| f64::from(v)).sum::<f64>() / d
        } else {
            0.
        };
        let var = x
            .iter()
            .map(|&v| (f64::from(v) - mean).powi(2))
            .sum::<f64>()
            / d;
        let inv = 1. / (var + f64::from(EPS)).sqrt();
        for (i, (y, &x)) in y.iter_mut().zip(x).enumerate() {
            let mut v = ((f64::from(x) - mean) * inv) as f32;
            if let Some(w) = &self.w {
                v *= w[i];
            }
            if let Some(b) = &self.b {
                v += b[i];
            }
            *y = v;
        }
    }

    fn rows(&self, xs: &[f32], d: usize) -> Vec<f32> {
        let mut y = vec![0.; xs.len()];
        for (x, y) in xs.chunks_exact(d).zip(y.chunks_exact_mut(d)) {
            self.apply(x, y);
        }
        y
    }
}

#[derive(Clone, Debug)]
struct Layer {
    attn_norm: Normalizer,
    wq: Lin,
    wk: Lin,
    wv: Lin,
    wo: Lin,
    ffn_norm: Normalizer,
    w1: Lin,
    w3: Option<Lin>,
    w2: Lin,
}

/// erf，Abramowitz & Stegun 7.1.26，誤差 1.5e-7 以內
fn erf(x: f64) -> f64 {
    let t = 1. / (1. + 0.327_591_1 * x.abs());
    let y = 1.
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-x * x).exp();
    y.copysign(x)
}

/// 前饋中間那層的啟動：h1 是 w1 x，h3 是 SwiGLU 的 w3 x
fn act(ffn: Ffn, h1: &mut [f32], h3: &[f32]) {
    match ffn {
        Ffn::Gelu => {
            for v in h1 {
                let x = f64::from(*v);
                *v = (0.5 * x * (1. + erf(x / std::f64::consts::SQRT_2))) as f32;
            }
        }
        Ffn::Relu2 => {
            for v in h1 {
                *v = v.max(0.).powi(2);
            }
        }
        Ffn::SwiGlu => {
            for (v, g) in h1.iter_mut().zip(h3) {
                *v = *v / (1. + (-*v).exp()) * g;
            }
        }
    }
}

/// ALiBi 每頭的斜率（Press 等人的 get_slopes）
pub fn alibi_slopes(h: usize) -> Vec<f32> {
    let pow2 = |n: usize| -> Vec<f32> {
        (1..=n)
            .map(|i| 2f64.powf(-8. * i as f64 / n as f64) as f32)
            .collect()
    };
    if h == 0 {
        return Vec::new();
    }
    let c = 1usize << (usize::BITS - 1 - h.leading_zeros());
    let mut s = pow2(c);
    if c < h {
        s.extend(pow2(2 * c).into_iter().step_by(2).take(h - c));
    }
    s
}

/// 一個頭在位置 p：對 0..=p 打分數、softmax（寫進 att）、加權 V（寫進 out）。
/// keys、vals 每列 kd 個數，這個頭用每列 [g, g+s)。
#[allow(clippy::too_many_arguments)]
fn attend(
    q: &[f32],
    keys: &[f32],
    vals: &[f32],
    kd: usize,
    g: usize,
    p: usize,
    slope: Option<f32>,
    att: &mut [f32],
    out: &mut [f32],
) {
    let s = q.len();
    let scale = 1. / (s as f32).sqrt();
    for (j, a) in att.iter_mut().enumerate().take(p + 1) {
        let k = &keys[j * kd + g..j * kd + g + s];
        *a = dot(q, k) * scale;
        if let Some(m) = slope {
            *a -= m * (p - j) as f32;
        }
    }
    softmax(&mut att[..=p]);
    out.fill(0.);
    for (j, &a) in att.iter().enumerate().take(p + 1) {
        let v = &vals[j * kd + g..j * kd + g + s];
        for (o, v) in out.iter_mut().zip(v) {
            *o += a * v;
        }
    }
}

fn softmax(x: &mut [f32]) {
    let max = x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut sum = 0f32;
    for v in x.iter_mut() {
        *v = (*v - max).exp();
        sum += *v;
    }
    for v in x.iter_mut() {
        *v /= sum;
    }
}

/// 機率最高的 k 個（token, 機率），高到低；一樣高時編號小的先
pub fn top(p: &[f32], k: usize) -> Vec<(u32, f32)> {
    let mut idx: Vec<u32> = (0..p.len() as u32).collect();
    let cmp = |a: &u32, b: &u32| p[*b as usize].total_cmp(&p[*a as usize]).then(a.cmp(b));
    if k == 0 {
        return Vec::new();
    }
    if k < idx.len() {
        idx.select_nth_unstable_by(k - 1, cmp);
        idx.truncate(k);
    }
    idx.sort_unstable_by(cmp);
    idx.into_iter().map(|i| (i, p[i as usize])).collect()
}

fn argmax(x: &[f32]) -> u32 {
    let mut best = 0;
    for (i, v) in x.iter().enumerate() {
        if *v > x[best] {
            best = i;
        }
    }
    best as u32
}

/// 讀檔時把張量一個一個拿出來組模型；parse 已經核過每個名字都在
struct Tensors {
    map: HashMap<String, Vec<f32>>,
    norm: Norm,
    bias: bool,
}

impl Tensors {
    fn take(&mut self, name: &str) -> Vec<f32> {
        self.map.remove(name).unwrap_or_default()
    }

    fn lin(&mut self, name: &str, inp: usize) -> Lin {
        Lin {
            w: self.take(&format!("{name}.weight")),
            b: self.bias.then(|| self.take(&format!("{name}.bias"))),
            inp,
        }
    }

    fn norm(&mut self, name: &str) -> Normalizer {
        let layer = self.norm == Norm::Layer;
        Normalizer {
            w: (self.norm != Norm::Plain).then(|| self.take(&format!("{name}.weight"))),
            b: layer.then(|| self.take(&format!("{name}.bias"))),
            layer,
        }
    }
}

/// 讀進來、可以跑的模型
#[derive(Clone, Debug)]
pub struct Model {
    cfg: Config,
    d: usize,
    h: usize,
    kv: usize,
    s: usize,
    /// 輸入詞表 [v, d]；綁嵌入時也是輸出層
    emb: Lin,
    pos: Option<Vec<f32>>,
    layers: Vec<Layer>,
    norm: Normalizer,
    out: Option<Lin>,
    /// RoPE 每組轉多快，s/2 個；不用 RoPE 時是空的
    freqs: Vec<f32>,
    /// ALiBi 每頭斜率；不用時是空的
    slopes: Vec<f32>,
}

impl Model {
    /// 從 safetensors 的內容讀，檢查見檔頭
    pub fn load(cfg: &Config, bytes: &[u8]) -> Result<Model, LoadError> {
        Model::build(cfg, &mut &bytes[..], Some(bytes.len() as u64), u128::MAX)
    }

    /// 核對設定、照順序讀張量、組成模型（[`parse`]）
    fn build(
        cfg: &Config,
        r: &mut impl Read,
        size: Option<u64>,
        most: u128,
    ) -> Result<Model, LoadError> {
        if let Some(what) = unsupported(cfg) {
            return Err(LoadError::Unsupported(what));
        }
        cfg.check().map_err(LoadError::Config)?;
        let mut t = Tensors {
            map: parse(cfg, r, size, most)?,
            norm: cfg.norm,
            bias: cfg.bias,
        };
        let (d, f) = (cfg.width as usize, cfg.ffn_width() as usize);
        let layers = (0..cfg.layers)
            .map(|i| {
                let p = format!("layers.{i}");
                Layer {
                    attn_norm: t.norm(&format!("{p}.attention_norm")),
                    wq: t.lin(&format!("{p}.attention.wq"), d),
                    wk: t.lin(&format!("{p}.attention.wk"), d),
                    wv: t.lin(&format!("{p}.attention.wv"), d),
                    wo: t.lin(&format!("{p}.attention.wo"), d),
                    ffn_norm: t.norm(&format!("{p}.ffn_norm")),
                    w1: t.lin(&format!("{p}.feed_forward.w1"), d),
                    w3: (cfg.ffn == Ffn::SwiGlu).then(|| t.lin(&format!("{p}.feed_forward.w3"), d)),
                    w2: t.lin(&format!("{p}.feed_forward.w2"), f),
                }
            })
            .collect();
        let (h, s) = (cfg.heads as usize, cfg.head() as usize);
        Ok(Model {
            cfg: *cfg,
            d,
            h,
            kv: cfg.kv as usize,
            s,
            emb: Lin {
                w: t.take("tok_embeddings.weight"),
                b: None,
                inp: d,
            },
            pos: (cfg.pos == Pos::Learned).then(|| t.take("pos_embeddings.weight")),
            layers,
            norm: t.norm("norm"),
            out: (!cfg.tie).then(|| Lin {
                w: t.take("output.weight"),
                b: None,
                inp: d,
            }),
            freqs: if cfg.pos == Pos::Rope {
                (0..s / 2)
                    .map(|m| 1. / ROPE_BASE.powf((2 * m) as f32 / s as f32))
                    .collect()
            } else {
                Vec::new()
            },
            slopes: if cfg.pos == Pos::Alibi {
                alibi_slopes(h)
            } else {
                Vec::new()
            },
        })
    }

    /// 讀檔：先看設計能不能跑、檔案大小合不合理再讀進來
    pub fn open(cfg: &Config, path: &Path) -> Result<Model, LoadError> {
        if let Some(what) = unsupported(cfg) {
            return Err(LoadError::Unsupported(what));
        }
        let io = |e: std::io::Error| LoadError::Io(e.to_string());
        let mut f = std::fs::File::open(path).map_err(io)?;
        let size = f.metadata().map_err(io)?.len();
        Model::read(cfg, Vec::new(), size, &mut f)
    }

    /// 從開著的檔讀：`head` 是已經讀出來的開頭，`size` 是整個檔多大（不知道寫 0）。
    /// 先看設計能不能跑、大小合不合理；不知道多大的，讀到超過這個設計最大的檔就停
    pub fn read(
        cfg: &Config,
        head: Vec<u8>,
        size: u64,
        rest: &mut impl Read,
    ) -> Result<Model, LoadError> {
        if let Some(what) = unsupported(cfg) {
            return Err(LoadError::Unsupported(what));
        }
        let most = most_bytes(cfg);
        let too_big = |size: u64| LoadError::TooBig {
            size,
            limit: most.min(u128::from(u64::MAX)) as u64,
        };
        if u128::from(size) > most {
            return Err(too_big(size));
        }
        // 一邊讀一邊轉，不先把整個檔放進記憶體
        let mut r = head.as_slice().chain(rest);
        Model::build(cfg, &mut r, (size > 0).then_some(size), most)
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    pub fn vocab(&self) -> usize {
        self.emb.out()
    }

    /// 讀進來的權重一共幾個數（都是 f32），照真的放在記憶體裡的數
    pub fn floats(&self) -> usize {
        let lin = |l: &Lin| l.w.len() + l.b.as_ref().map_or(0, Vec::len);
        let norm =
            |n: &Normalizer| n.w.as_ref().map_or(0, Vec::len) + n.b.as_ref().map_or(0, Vec::len);
        let layers: usize = (self.layers.iter())
            .map(|l| {
                norm(&l.attn_norm)
                    + [&l.wq, &l.wk, &l.wv, &l.wo, &l.w1, &l.w2]
                        .into_iter()
                        .map(lin)
                        .sum::<usize>()
                    + l.w3.as_ref().map_or(0, lin)
                    + norm(&l.ffn_norm)
            })
            .sum();
        lin(&self.emb)
            + self.pos.as_ref().map_or(0, Vec::len)
            + layers
            + norm(&self.norm)
            + self.out.as_ref().map_or(0, lin)
    }

    /// KV 快取每個 token 佔幾個數（每層 K、V 各一份）
    pub fn kv_floats(&self) -> usize {
        self.layers.len() * 2 * self.kv * self.s
    }

    /// 最多寫幾個 token：學的位置只有上下文那麼長，其他的可以給長一點（量外推用）
    fn cap(&self, want: usize) -> usize {
        if self.pos.is_some() {
            want.min(self.cfg.context as usize)
        } else {
            want
        }
    }

    fn head(&self) -> &Lin {
        self.out.as_ref().unwrap_or(&self.emb)
    }

    fn embed(&self, token: u32, p: usize, x: &mut [f32]) {
        let d = self.d;
        x.copy_from_slice(&self.emb.w[token as usize * d..(token as usize + 1) * d]);
        if let Some(pe) = &self.pos {
            for (x, e) in x.iter_mut().zip(&pe[p * d..(p + 1) * d]) {
                *x += e;
            }
        }
    }

    /// 在位置 p 轉一列（好幾個頭接在一起）
    fn rope(&self, v: &mut [f32], p: usize) {
        if self.freqs.is_empty() {
            return;
        }
        for head in v.chunks_exact_mut(self.s) {
            for (pair, &f) in head.as_chunks_mut::<2>().0.iter_mut().zip(&self.freqs) {
                let (sin, cos) = (p as f32 * f).sin_cos();
                let [a, b] = *pair;
                *pair = [a * cos - b * sin, a * sin + b * cos];
            }
        }
    }

    fn slope(&self, head: usize) -> Option<f32> {
        self.slopes.get(head).copied()
    }

    fn check_tokens(&self, tokens: &[u32]) -> Result<(), RunError> {
        if tokens.is_empty() {
            return Err(RunError::Empty);
        }
        if let Some(&t) = tokens.iter().find(|&&t| t as usize >= self.vocab()) {
            return Err(RunError::Token(t));
        }
        Ok(())
    }

    /// 整段一次算（不用 KV 快取）：每個位置的 logits。拿來量整段的 loss、對答案
    pub fn logits_all(&self, tokens: &[u32]) -> Result<Vec<Vec<f32>>, RunError> {
        self.check_tokens(tokens)?;
        let n = tokens.len();
        if self.cap(n) < n {
            return Err(RunError::Full(self.cap(n)));
        }
        let (d, s, kd) = (self.d, self.s, self.kv * self.s);
        let mut x = vec![0.; n * d];
        for (p, (&t, x)) in tokens.iter().zip(x.chunks_exact_mut(d)).enumerate() {
            self.embed(t, p, x);
        }
        let mut att = vec![0.; n];
        for layer in &self.layers {
            let xb = layer.attn_norm.rows(&x, d);
            let (mut q, mut k, v) = (
                layer.wq.rows(&xb, n),
                layer.wk.rows(&xb, n),
                layer.wv.rows(&xb, n),
            );
            for p in 0..n {
                self.rope(&mut q[p * d..(p + 1) * d], p);
                self.rope(&mut k[p * kd..(p + 1) * kd], p);
            }
            let mut o = vec![0.; n * d];
            for p in 0..n {
                for hh in 0..self.h {
                    let g = hh / (self.h / self.kv) * s;
                    let r = p * d + hh * s..p * d + (hh + 1) * s;
                    attend(
                        &q[r.clone()],
                        &k,
                        &v,
                        kd,
                        g,
                        p,
                        self.slope(hh),
                        &mut att,
                        &mut o[r],
                    );
                }
            }
            for (x, a) in x.iter_mut().zip(layer.wo.rows(&o, n)) {
                *x += a;
            }
            let xb = layer.ffn_norm.rows(&x, d);
            let mut h1 = layer.w1.rows(&xb, n);
            let h3 = layer
                .w3
                .as_ref()
                .map(|w| w.rows(&xb, n))
                .unwrap_or_default();
            act(self.cfg.ffn, &mut h1, &h3);
            for (x, f) in x.iter_mut().zip(layer.w2.rows(&h1, n)) {
                *x += f;
            }
        }
        let xf = self.norm.rows(&x, d);
        let logits = self.head().rows(&xf, n);
        Ok(logits
            .chunks_exact(self.vocab())
            .map(<[f32]>::to_vec)
            .collect())
    }

    /// 關掉一些頭或層，看最後一個位置下一個字的機率差多少（溫度 1、不截 top-p）
    pub fn knockout(&self, tokens: &[u32], off: &Knockout) -> Result<Diff, RunError> {
        let last = |run: &mut Run| -> Result<Vec<f32>, RunError> {
            let mut step = None;
            for &t in tokens {
                step = Some(run.step(t, Look::default())?);
            }
            let mut p = step.ok_or(RunError::Empty)?.logits;
            softmax(&mut p);
            Ok(p)
        };
        Ok(Diff {
            base: last(&mut Run::new(self))?,
            off: last(&mut Run::off(self, off)?)?,
        })
    }
}

/// 要關掉的：某層某頭（那個頭的輸出歸零，還是會算它的注意力讓你看），或整層（那層整個跳過，殘差直接過去）
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Knockout {
    /// (層, 頭)，都從 0 起
    pub heads: Vec<(usize, usize)>,
    pub layers: Vec<usize>,
}

/// 關掉前後，下一個字每個 token 的機率
#[derive(Clone, Debug, PartialEq)]
pub struct Diff {
    pub base: Vec<f32>,
    pub off: Vec<f32>,
}

impl Diff {
    /// 變最多的 n 個：(token, 關掉前, 關掉後)
    pub fn biggest(&self, n: usize) -> Vec<(u32, f32, f32)> {
        let change: Vec<f32> = self
            .base
            .iter()
            .zip(&self.off)
            .map(|(a, b)| (a - b).abs())
            .collect();
        top(&change, n)
            .into_iter()
            .map(|(t, _)| (t, self.base[t as usize], self.off[t as usize]))
            .collect()
    }
}

/// 這一步要多拿什麼（logits 一定有）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// 每層每頭的注意力權重
    pub attn: bool,
    /// 每層的 logit lens：多算一次輸出層，大約多一倍時間
    pub lens: bool,
}

impl Look {
    pub const ALL: Look = Look {
        attn: true,
        lens: true,
    };
}

/// 往前算一步拿到的
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// 這一步吃進去的 token 和它的位置
    pub token: u32,
    pub pos: usize,
    /// 下一個字每個 token 的分數
    pub logits: Vec<f32>,
    /// [層 × 頭數 + 頭]，每列長 pos + 1，是對 0..=pos 每個位置的權重；沒要就是空的。
    /// 整層關掉的那層全是 0
    pub attn: Vec<Vec<f32>>,
    /// [層]，那層的殘差直接過最後的正規化和輸出層，機率前 5；沒要就是空的。最後一層就是真的輸出
    pub lens: Vec<Vec<(u32, f32)>>,
}

/// 一段文字的 KV 快取和要關的頭
#[derive(Clone, Debug)]
pub struct Run<'m> {
    m: &'m Model,
    /// [層]，每列 KV 頭數 × 每頭寬
    k: Vec<Vec<f32>>,
    v: Vec<Vec<f32>>,
    pos: usize,
    limit: usize,
    off_head: Vec<bool>,
    off_layer: Vec<bool>,
    x: Vec<f32>,
    xb: Vec<f32>,
    q: Vec<f32>,
    o: Vec<f32>,
    h1: Vec<f32>,
    h3: Vec<f32>,
    att: Vec<f32>,
    lg: Vec<f32>,
}

impl<'m> Run<'m> {
    pub fn new(m: &'m Model) -> Run<'m> {
        let (l, d, f) = (m.layers.len(), m.d, m.cfg.ffn_width() as usize);
        Run {
            m,
            k: vec![Vec::new(); l],
            v: vec![Vec::new(); l],
            pos: 0,
            limit: m.cfg.context as usize,
            off_head: vec![false; l * m.h],
            off_layer: vec![false; l],
            x: vec![0.; d],
            xb: vec![0.; d],
            q: vec![0.; d],
            o: vec![0.; d],
            h1: vec![0.; f],
            h3: vec![0.; if m.cfg.ffn == Ffn::SwiGlu { f } else { 0 }],
            att: Vec::new(),
            lg: vec![0.; m.vocab()],
        }
    }

    /// 關掉一些頭或層再跑
    pub fn off(m: &'m Model, off: &Knockout) -> Result<Run<'m>, RunError> {
        let mut r = Run::new(m);
        for &(l, h) in &off.heads {
            if l >= m.layers.len() || h >= m.h {
                return Err(RunError::Knockout);
            }
            r.off_head[l * m.h + h] = true;
        }
        for &l in &off.layers {
            *r.off_layer.get_mut(l).ok_or(RunError::Knockout)? = true;
        }
        Ok(r)
    }

    /// 最多寫幾個 token，預設是上下文長度。學的位置不能超過上下文；其他的可以拉長量外推
    pub fn set_limit(&mut self, n: usize) {
        self.limit = self.m.cap(n);
    }

    /// 已經吃了幾個 token
    pub fn len(&self) -> usize {
        self.pos
    }

    pub fn is_empty(&self) -> bool {
        self.pos == 0
    }

    /// 吃一個 token，往前算一步
    pub fn step(&mut self, token: u32, look: Look) -> Result<Step, RunError> {
        let m = self.m;
        m.check_tokens(&[token])?;
        if self.pos >= self.limit {
            return Err(RunError::Full(self.pos));
        }
        let (p, h, s, kd) = (self.pos, m.h, m.s, m.kv * m.s);
        m.embed(token, p, &mut self.x);
        self.att.resize(p + 1, 0.);
        let mut attn = Vec::new();
        let mut lens = Vec::new();
        for (l, layer) in m.layers.iter().enumerate() {
            if self.off_layer[l] {
                if look.attn {
                    attn.extend((0..h).map(|_| vec![0.; p + 1]));
                }
            } else {
                layer.attn_norm.apply(&self.x, &mut self.xb);
                layer.wq.apply(&self.xb, &mut self.q);
                m.rope(&mut self.q, p);
                for (cache, w) in [(&mut self.k[l], &layer.wk), (&mut self.v[l], &layer.wv)] {
                    cache.resize((p + 1) * kd, 0.);
                    w.apply(&self.xb, &mut cache[p * kd..]);
                }
                m.rope(&mut self.k[l][p * kd..], p);
                for hh in 0..h {
                    let g = hh / (h / m.kv) * s;
                    let r = hh * s..(hh + 1) * s;
                    let (q, o) = (&self.q[r.clone()], &mut self.o[r]);
                    attend(
                        q,
                        &self.k[l],
                        &self.v[l],
                        kd,
                        g,
                        p,
                        m.slope(hh),
                        &mut self.att,
                        o,
                    );
                    if self.off_head[l * h + hh] {
                        o.fill(0.);
                    }
                    if look.attn {
                        attn.push(self.att.clone());
                    }
                }
                layer.wo.apply(&self.o, &mut self.xb);
                for (x, a) in self.x.iter_mut().zip(&self.xb) {
                    *x += a;
                }
                layer.ffn_norm.apply(&self.x, &mut self.xb);
                layer.w1.apply(&self.xb, &mut self.h1);
                if let Some(w3) = &layer.w3 {
                    w3.apply(&self.xb, &mut self.h3);
                }
                act(m.cfg.ffn, &mut self.h1, &self.h3);
                layer.w2.apply(&self.h1, &mut self.xb);
                for (x, f) in self.x.iter_mut().zip(&self.xb) {
                    *x += f;
                }
            }
            if look.lens {
                m.norm.apply(&self.x, &mut self.xb);
                m.head().apply(&self.xb, &mut self.lg);
                softmax(&mut self.lg);
                lens.push(top(&self.lg, LENS));
            }
        }
        m.norm.apply(&self.x, &mut self.xb);
        m.head().apply(&self.xb, &mut self.lg);
        self.pos += 1;
        Ok(Step {
            token,
            pos: p,
            logits: self.lg.clone(),
            attn,
            lens,
        })
    }

    /// 吃開頭、再寫 n 個字。每寫一個字回一筆：算出它的那一步、怎麼選的。寫滿上下文就停
    pub fn generate(
        &mut self,
        prompt: &[u32],
        n: usize,
        sampler: &mut Sampler,
        look: Look,
    ) -> Result<Vec<Turn>, RunError> {
        let Some((&last, head)) = prompt.split_last() else {
            return Err(RunError::Empty);
        };
        for &t in head {
            self.step(t, Look::default())?;
        }
        let mut out = Vec::with_capacity(n);
        let mut next = last;
        while out.len() < n && self.pos < self.limit {
            let step = self.step(next, look)?;
            let pick = sampler.pick(&step.logits);
            next = pick.token;
            out.push(Turn { step, pick });
        }
        Ok(out)
    }
}

/// 寫一個字
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub step: Step,
    pub pick: Pick,
}

/// 選了哪個字、選之前的機率
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub token: u32,
    /// 原本的機率（溫度 1、不截），前 20
    pub before: Vec<(u32, f32)>,
    /// 套了溫度和 top-p、重新加總成 1 之後，真的拿來抽的機率，前 20
    pub after: Vec<(u32, f32)>,
}

/// 固定種子的亂數：SplitMix64 打散種子，xorshift64* 產生（跟 llama2.c 的同一類）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        Rng(if z == 0 { 1 } else { z })
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// [0, 1)
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / 16_777_216.
    }
}

/// 怎麼選下一個字
#[derive(Clone, Debug, PartialEq)]
pub struct Sampler {
    /// 0 就是每次選最高的
    pub temp: f32,
    /// 只從機率加起來剛好到這個數的那幾個裡面抽；1 是不截
    pub top_p: f32,
    rng: Rng,
}

impl Sampler {
    pub fn new(temp: f32, top_p: f32, seed: u64) -> Sampler {
        Sampler {
            temp,
            top_p,
            rng: Rng::new(seed),
        }
    }

    pub fn pick(&mut self, logits: &[f32]) -> Pick {
        let mut raw = logits.to_vec();
        softmax(&mut raw);
        let before = top(&raw, TOP);
        if self.temp.is_nan() || self.temp <= 0. {
            let token = argmax(logits);
            return Pick {
                token,
                before,
                after: vec![(token, 1.)],
            };
        }
        let mut p: Vec<f32> = logits.iter().map(|l| l / self.temp).collect();
        softmax(&mut p);
        if self.top_p < 1. {
            let mut idx: Vec<u32> = (0..p.len() as u32).collect();
            idx.sort_by(|a, b| p[*b as usize].total_cmp(&p[*a as usize]).then(a.cmp(b)));
            let mut sum = 0.;
            let mut keep = idx.len();
            for (n, &i) in idx.iter().enumerate() {
                sum += p[i as usize];
                if sum >= self.top_p {
                    keep = n + 1;
                    break;
                }
            }
            for &i in &idx[keep..] {
                p[i as usize] = 0.;
            }
            let total: f32 = p.iter().sum();
            for v in &mut p {
                *v /= total;
            }
        }
        let after = top(&p, TOP);
        let r = self.rng.f32();
        let mut cum = 0.;
        let mut token = after[0].0;
        for (i, &v) in p.iter().enumerate() {
            cum += v;
            if v > 0. && r < cum {
                token = i as u32;
                break;
            }
        }
        Pick {
            token,
            before,
            after,
        }
    }
}

/// 讀不進詞表的原因
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VocabError {
    TooBig,
    Json(String),
    /// 欄位不對
    Field(&'static str),
    Kind(String),
    /// 第幾號不是剛好一個字
    NotOneChar(usize),
    Repeat(char),
    Count {
        want: u32,
        got: usize,
    },
}

impl fmt::Display for VocabError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VocabError::TooBig => write!(f, "詞表檔超過 1 MB"),
            VocabError::Json(e) => write!(f, "詞表不是合法的 JSON：{e}"),
            VocabError::Field(why) => write!(f, "詞表{why}"),
            VocabError::Kind(k) => write!(f, "詞表種類是 {k}，現在只收 char"),
            VocabError::NotOneChar(n) => write!(f, "詞表第 {n} 號不是剛好一個字"),
            VocabError::Repeat(c) => write!(f, "詞表裡 {c:?} 出現兩次"),
            VocabError::Count { want, got } => write!(f, "詞表有 {got} 個，設定要 {want} 個"),
        }
    }
}

impl std::error::Error for VocabError {}

/// 字元詞表：一個字一個 token，格式見檔頭
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chars {
    tokens: Vec<char>,
    index: HashMap<char, u32>,
    unk: Option<u32>,
}

impl Chars {
    pub fn parse(json: &[u8], vocab: u32) -> Result<Chars, VocabError> {
        if json.len() >= MAX_VOCAB_FILE {
            return Err(VocabError::TooBig);
        }
        let v: Value = serde_json::from_slice(json).map_err(|e| VocabError::Json(e.to_string()))?;
        let Value::Object(m) = v else {
            return Err(VocabError::Field("最外層不是物件"));
        };
        if m.keys()
            .any(|k| !matches!(k.as_str(), "kind" | "tokens" | "unk"))
        {
            return Err(VocabError::Field("只能有 kind、tokens、unk"));
        }
        match m.get("kind").and_then(Value::as_str) {
            Some("char") => {}
            Some(k) => return Err(VocabError::Kind(k.to_string())),
            None => return Err(VocabError::Field("缺 kind")),
        }
        let list = m
            .get("tokens")
            .and_then(Value::as_array)
            .ok_or(VocabError::Field("缺 tokens"))?;
        if list.len() != vocab as usize {
            return Err(VocabError::Count {
                want: vocab,
                got: list.len(),
            });
        }
        let mut tokens = Vec::with_capacity(list.len());
        let mut index = HashMap::with_capacity(list.len());
        for (n, t) in list.iter().enumerate() {
            let mut cs = t
                .as_str()
                .map(str::chars)
                .ok_or(VocabError::NotOneChar(n))?;
            let (Some(c), None) = (cs.next(), cs.next()) else {
                return Err(VocabError::NotOneChar(n));
            };
            if index.insert(c, n as u32).is_some() {
                return Err(VocabError::Repeat(c));
            }
            tokens.push(c);
        }
        let unk = match m.get("unk") {
            None => None,
            Some(u) => Some(
                (u.as_u64())
                    .filter(|&u| u < u64::from(vocab))
                    .ok_or(VocabError::Field("的 unk 要是詞表裡的編號"))? as u32,
            ),
        };
        Ok(Chars { tokens, index, unk })
    }

    /// 編碼；詞表裡沒有、又沒有 unk 時回那個字
    pub fn encode(&self, text: &str) -> Result<Vec<u32>, char> {
        text.chars()
            .map(|c| self.index.get(&c).copied().or(self.unk).ok_or(c))
            .collect()
    }

    pub fn decode(&self, ids: &[u32]) -> String {
        ids.iter().filter_map(|&i| self.token(i)).collect()
    }

    pub fn token(&self, id: u32) -> Option<char> {
        self.tokens.get(id as usize).copied()
    }

    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }
}

/// 造假模型檔：隨機權重存成 safetensors，測試和量速度用（nook-core 自己的測試、`sample` 功能開著時別的 crate 的測試）
#[cfg(any(test, feature = "sample"))]
pub mod sample {
    use super::{layout, Rng};
    use serde_json::Value;

    use crate::llm::Config;

    /// (名字, 形狀, 數字)
    pub type Tensors = Vec<(String, Vec<usize>, Vec<f32>)>;

    /// 隨機權重：正規化的權重在 1 附近（1/128 的倍數），其他在 ±0.4 之內（1/64 的倍數），F16、BF16 都存得剛好
    pub fn random(cfg: &Config, seed: u64) -> Tensors {
        let mut rng = Rng::new(seed);
        layout(cfg)
            .into_iter()
            .map(|(name, shape)| {
                let n = shape.iter().product();
                let norm = name.ends_with("norm.weight");
                let v = (0..n)
                    .map(|_| {
                        let k = (rng.f32() * 51.) as i32 - 25;
                        if norm {
                            1. + k as f32 / 128.
                        } else {
                            k as f32 / 64.
                        }
                    })
                    .collect();
                (name, shape, v)
            })
            .collect()
    }

    /// f32 轉半精度：只給 1/64、1/256 的倍數這種一定存得剛好的數用
    fn to_f16(x: f32) -> u16 {
        if x == 0. {
            return 0;
        }
        let b = x.to_bits();
        let sign = ((b >> 16) & 0x8000) as u16;
        let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
        assert!((1..31).contains(&exp), "{x}");
        sign | ((exp as u16) << 10) | ((b >> 13) & 0x3ff) as u16
    }

    pub fn encode(x: f32, dtype: &str) -> Vec<u8> {
        match dtype {
            "F16" => to_f16(x).to_le_bytes().to_vec(),
            "BF16" => ((x.to_bits() >> 16) as u16).to_le_bytes().to_vec(),
            _ => x.to_le_bytes().to_vec(),
        }
    }

    /// 寫成 safetensors：資料照順序接著放
    pub fn save(ts: &Tensors, dtype: &str) -> Vec<u8> {
        let mut head = serde_json::Map::new();
        head.insert("__metadata__".into(), serde_json::json!({"format": "pt"}));
        let mut data = Vec::new();
        for (name, shape, v) in ts {
            let begin = data.len();
            for &x in v {
                data.extend(encode(x, dtype));
            }
            head.insert(
                name.clone(),
                serde_json::json!({"dtype": dtype, "shape": shape, "data_offsets": [begin, data.len()]}),
            );
        }
        with_header(&serde_json::to_vec(&Value::Object(head)).unwrap(), &data)
    }

    pub fn with_header(head: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = (head.len() as u64).to_le_bytes().to_vec();
        out.extend(head);
        out.extend(data);
        out
    }

    /// 一整份：隨機權重的 F32 模型檔
    pub fn file(cfg: &Config, seed: u64) -> Vec<u8> {
        save(&random(cfg, seed), "F32")
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ffw, Train, PRESETS};
    use super::sample::{encode, random, save, with_header, Tensors};
    use super::*;

    /// 正規化、線性層帶不帶偏移
    type Style = (Norm, bool);
    const LLAMA: Style = (Norm::Rms, false);
    const GPT: Style = (Norm::Layer, true);
    const BARE: Style = (Norm::Plain, false);
    const STYLES: [Style; 6] = [
        LLAMA,
        GPT,
        BARE,
        (Norm::Rms, true),
        (Norm::Layer, false),
        (Norm::Plain, true),
    ];

    fn preset(key: &str) -> Config {
        PRESETS.iter().find(|p| p.key == key).unwrap().config
    }

    fn small(pos: Pos, ffn: Ffn, (norm, bias): Style, heads: u32, kv: u32, tie: bool) -> Config {
        Config {
            layers: 2,
            width: 16,
            heads,
            kv,
            pos,
            ffn,
            ffw: Ffw::Auto,
            context: 12,
            vocab: 11,
            tie,
            bits: 32,
            norm,
            bias,
            ..preset("base")
        }
    }

    /// 每種選項都走一遍
    fn every() -> Vec<Config> {
        let mut out = Vec::new();
        for pos in [Pos::Rope, Pos::Learned, Pos::Alibi, Pos::None] {
            for ffn in [Ffn::SwiGlu, Ffn::Gelu, Ffn::Relu2] {
                for style in STYLES {
                    for (heads, kv, tie) in [(4, 2, true), (4, 4, false), (2, 1, true)] {
                        out.push(small(pos, ffn, style, heads, kv, tie));
                    }
                }
            }
        }
        out
    }

    fn model(cfg: &Config, seed: u64) -> Model {
        Model::load(cfg, &save(&random(cfg, seed), "F32")).unwrap()
    }

    fn max_diff(a: &[f32], b: &[f32]) -> f32 {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0., f32::max)
    }

    fn steps(m: &Model, tokens: &[u32]) -> Vec<Vec<f32>> {
        let mut run = Run::new(m);
        tokens
            .iter()
            .map(|&t| run.step(t, Look::default()).unwrap().logits)
            .collect()
    }

    const TEXT: [u32; 12] = [3, 1, 4, 1, 5, 9, 2, 6, 5, 3, 5, 8];

    /// 張量表加起來要跟設計台算的參數量一樣
    #[test]
    fn layout_adds_up_to_the_desk_count() {
        let mut all = every();
        all.extend(PRESETS.iter().map(|p| p.config));
        for c in all.into_iter().filter(|c| unsupported(c).is_none()) {
            let l = layout(&c);
            let n: usize = l.iter().map(|(_, s)| s.iter().product::<usize>()).sum();
            assert_eq!(n as u128, c.params().total(), "{c:?}");
            assert_eq!(l.len() as u128, tensor_count(&c), "{c:?}");
            let names: HashSet<_> = l.iter().map(|(n, _)| n).collect();
            assert_eq!(names.len(), l.len(), "名字不能重複");
        }
        let base = preset("base");
        let names: Vec<_> = layout(&base).into_iter().map(|(n, _)| n).collect();
        assert_eq!(
            names[..4],
            [
                "tok_embeddings.weight",
                "layers.0.attention_norm.weight",
                "layers.0.attention.wq.weight",
                "layers.0.attention.wk.weight"
            ]
        );
        assert_eq!(names.last().unwrap(), "norm.weight");
        // 正規化和偏移各管各的
        let has = |style: Style, name: &str| {
            let c = small(Pos::Rope, Ffn::SwiGlu, style, 4, 2, true);
            layout(&c).iter().any(|(n, _)| n == name)
        };
        for (style, norm_w, norm_b, lin_b) in [
            (LLAMA, true, false, false),
            (GPT, true, true, true),
            (BARE, false, false, false),
            ((Norm::Rms, true), true, false, true),
            ((Norm::Layer, false), true, true, false),
            ((Norm::Plain, true), false, false, true),
        ] {
            assert_eq!(has(style, "norm.weight"), norm_w, "{style:?}");
            assert_eq!(has(style, "layers.1.ffn_norm.bias"), norm_b, "{style:?}");
            assert_eq!(has(style, "norm.bias"), norm_b, "{style:?}");
            assert_eq!(has(style, "layers.0.attention.wk.bias"), lin_b, "{style:?}");
            assert_eq!(
                has(style, "layers.1.feed_forward.w3.bias"),
                lin_b,
                "{style:?}"
            );
            assert!(!has(style, "output.bias"));
        }
    }

    /// 設計台上有、這裡還不能跑的：讀檔前就說是哪個，不默默照別的算
    #[test]
    fn refuses_designs_it_cannot_run() {
        let c = small(Pos::Rope, Ffn::SwiGlu, LLAMA, 4, 2, true);
        let good = save(&random(&c, 1), "F32");
        for (bad, what) in [
            (Config { post: true, ..c }, "Post-LN"),
            (Config { qk_norm: true, ..c }, "QK-norm"),
            (
                Config {
                    experts: 4,
                    top_k: 2,
                    ..c
                },
                "MoE",
            ),
            (Config { shared: 1, ..c }, "MoE"),
            (Config { mla: 2, ..c }, "MLA"),
            (Config { window: 4, ..c }, "滑動窗"),
            (
                Config {
                    window: 4,
                    every: 2,
                    ..c
                },
                "滑動窗",
            ),
        ] {
            assert_eq!(unsupported(&bad), Some(what));
            let e = Model::load(&bad, &good).unwrap_err();
            assert_eq!(e, LoadError::Unsupported(what));
            assert_eq!(e.to_string(), format!("這個設計用了 {what}，現在還不能跑"));
            let path = std::env::temp_dir().join("nook-llm-no-such-model.safetensors");
            assert_eq!(
                Model::open(&bad, &path).unwrap_err(),
                LoadError::Unsupported(what)
            );
        }
        // 跟往前算無關的不看
        for ok in [
            Config { bits: 4, ..c },
            Config { kv_bits: 8, ..c },
            Config {
                train: Train {
                    mtokens: 5,
                    gpus: 8,
                    ..c.train
                },
                ..c
            },
            Config { every: 3, ..c },
        ] {
            assert_eq!(unsupported(&ok), None);
            Model::load(&ok, &good).unwrap();
        }
        assert_eq!(unsupported(&preset("mixtral")), Some("MoE"));
    }

    #[test]
    fn half_floats_convert() {
        for (h, f) in [
            (0x3c00, 1.),
            (0xc000, -2.),
            (0x3800, 0.5),
            (0x7bff, 65504.),
            (0x0001, 5.960_464_5e-8),
            (0x0400, 6.103_515_6e-5),
            (0x0000, 0.),
        ] {
            assert_eq!(f16_to_f32(h), f, "{h:#x}");
        }
        assert!(f16_to_f32(0x8000).is_sign_negative());
        assert_eq!(f16_to_f32(0x8001), -5.960_464_5e-8);
        assert!(f16_to_f32(0x7c00).is_infinite());
        assert!(f16_to_f32(0x7e00).is_nan());
        assert_eq!(bf16_to_f32(0x3f80), 1.);
        assert_eq!(bf16_to_f32(0xc040), -3.);
    }

    /// 三種 dtype 存同一份（都存得剛好），算出來要一模一樣
    #[test]
    fn every_dtype_gives_the_same_model() {
        let c = small(Pos::Rope, Ffn::SwiGlu, GPT, 4, 2, false);
        let ts = random(&c, 7);
        let want = Model::load(&c, &save(&ts, "F32"))
            .unwrap()
            .logits_all(&TEXT)
            .unwrap();
        for dtype in ["F16", "BF16"] {
            let got = Model::load(&c, &save(&ts, dtype))
                .unwrap()
                .logits_all(&TEXT)
                .unwrap();
            assert_eq!(got, want, "{dtype}");
        }
        // 每個張量可以不一樣
        let mut mixed = Vec::new();
        let mut head = serde_json::Map::new();
        for (i, (name, shape, v)) in ts.iter().enumerate() {
            let dtype = ["F32", "F16", "BF16"][i % 3];
            let begin = mixed.len();
            v.iter().for_each(|&x| mixed.extend(encode(x, dtype)));
            head.insert(name.clone(), serde_json::json!({"dtype": dtype, "shape": shape, "data_offsets": [begin, mixed.len()]}));
        }
        let bytes = with_header(&serde_json::to_vec(&Value::Object(head)).unwrap(), &mixed);
        assert_eq!(
            Model::load(&c, &bytes).unwrap().logits_all(&TEXT).unwrap(),
            want
        );
    }

    fn header_of(bytes: &[u8]) -> (serde_json::Map<String, Value>, Vec<u8>) {
        let n = u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize;
        let Value::Object(m) = serde_json::from_slice(&bytes[8..8 + n]).unwrap() else {
            panic!()
        };
        (m, bytes[8 + n..].to_vec())
    }

    fn rebuild(m: &serde_json::Map<String, Value>, data: &[u8]) -> Vec<u8> {
        with_header(&serde_json::to_vec(m).unwrap(), data)
    }

    #[test]
    fn bad_files_are_refused_with_the_name() {
        let c = small(Pos::Learned, Ffn::Gelu, GPT, 4, 2, false);
        let good = save(&random(&c, 1), "F32");
        assert!(Model::load(&c, &good).is_ok());
        let (head, data) = header_of(&good);
        let wq = "layers.1.attention.wq.weight";
        let edit = |f: &dyn Fn(&mut serde_json::Map<String, Value>)| {
            let mut m = head.clone();
            f(&mut m);
            Model::load(&c, &rebuild(&m, &data)).unwrap_err()
        };

        // 形狀不對（元素一樣多也不行）
        let e = edit(&|m| m[wq]["shape"] = serde_json::json!([8, 32]));
        assert!(
            matches!(&e, LoadError::Shape { name, .. } if name == wq),
            "{e}"
        );
        assert!(e.to_string().contains(wq));
        // dtype 不收
        for dtype in ["F64", "I32", "U8", "F8_E4M3"] {
            let e = edit(&|m| m[wq]["dtype"] = dtype.into());
            assert!(
                matches!(&e, LoadError::Dtype { name, .. } if name == wq),
                "{e}"
            );
        }
        // 少一個
        let e = edit(&|m| {
            m.remove("norm.bias");
        });
        assert_eq!(e, LoadError::Missing("norm.bias".into()));
        // 多一個（借用別人的資料位置也算重疊，但先說多了）
        let e = edit(&|m| {
            let v = m["norm.bias"].clone();
            m.insert("layers.9.extra".into(), v);
        });
        assert_eq!(e, LoadError::Extra("layers.9.extra".into()));
        // 綁嵌入時不該有 output.weight
        let tied = Config { tie: true, ..c };
        assert_eq!(
            Model::load(&tied, &good).unwrap_err(),
            LoadError::Extra("output.weight".into())
        );
        // 超出檔案
        let e = edit(&|m| {
            let end = data.len() as u64;
            m[wq]["data_offsets"] = serde_json::json!([end - 4, end - 4 + 16 * 16 * 4]);
        });
        assert_eq!(e, LoadError::OutOfFile(wq.into()));
        // 長度跟形狀不合
        let e = edit(&|m| m[wq]["data_offsets"] = serde_json::json!([0, 4]));
        assert!(
            matches!(&e, LoadError::Entry { name, .. } if name == wq),
            "{e}"
        );
        // 重疊：拿 wq 的位置去放 wk
        let e = edit(&|m| {
            let o = m[wq]["data_offsets"].clone();
            m["layers.1.attention.wo.weight"]["data_offsets"] = o;
        });
        assert!(matches!(e, LoadError::Overlap { .. }), "{e}");
        // __metadata__ 只能是字串
        let e = edit(&|m| {
            m.insert("__metadata__".into(), serde_json::json!({"n": 3}));
        });
        assert_eq!(e, LoadError::Metadata("n".into()));
        // 描述多了欄位
        let e = edit(&|m| m[wq]["evil"] = 1.into());
        assert!(
            matches!(&e, LoadError::Entry { name, .. } if name == wq),
            "{e}"
        );

        // 標頭過大：長度寫 1 MB
        let mut big = good.clone();
        big[..8].copy_from_slice(&MAX_HEADER.to_le_bytes());
        assert_eq!(
            Model::load(&c, &big).unwrap_err(),
            LoadError::HeaderSize(MAX_HEADER)
        );
        // 標頭真的是 1 MB（後面補空白）
        let mut padded = serde_json::to_vec(&head).unwrap();
        padded.resize(MAX_HEADER as usize, b' ');
        assert_eq!(
            Model::load(&c, &with_header(&padded, &data)).unwrap_err(),
            LoadError::HeaderSize(MAX_HEADER)
        );
        // 標頭長度超過檔案、太短、不是 JSON
        let mut past = good.clone();
        past[..8].copy_from_slice(&(good.len() as u64).to_le_bytes());
        assert_eq!(
            Model::load(&c, &past).unwrap_err(),
            LoadError::HeaderPastEnd
        );
        assert_eq!(Model::load(&c, &good[..5]).unwrap_err(), LoadError::Short);
        // 說的大小比 8 小、內容卻比較長：不減到負的
        for s in [0, 1, 3, 7] {
            assert_eq!(
                parse(&c, &mut &good[..], Some(s), u128::MAX).unwrap_err(),
                LoadError::Short
            );
        }
        assert!(matches!(
            Model::load(&c, &with_header(b"[1,2]", &data)),
            Err(LoadError::Json(_))
        ));
        assert!(matches!(
            Model::load(&c, &with_header(b"{\"a\":", &data)),
            Err(LoadError::Json(_))
        ));
        // 後面多東西：一個 byte 也不收
        let mut fat = good.clone();
        fat.push(0);
        assert_eq!(Model::load(&c, &fat).unwrap_err(), LoadError::Trailing(1));
        // 中間有空隙：資料前面多 4 byte、每個位置都往後挪
        let gap = {
            let mut m = head.clone();
            for (k, v) in m.iter_mut() {
                if k != "__metadata__" {
                    let o = &v["data_offsets"];
                    let (b, e) = (o[0].as_u64().unwrap(), o[1].as_u64().unwrap());
                    v["data_offsets"] = serde_json::json!([b + 4, e + 4]);
                }
            }
            let mut d = vec![0; 4];
            d.extend(&data);
            Model::load(&c, &rebuild(&m, &d)).unwrap_err()
        };
        assert!(matches!(gap, LoadError::Gap(_)), "{gap}");
        // 重複的鍵：外層、描述裡、__metadata__ 裡都不收
        let text = String::from_utf8(serde_json::to_vec(&head).unwrap()).unwrap();
        let entry = serde_json::to_string(&head[wq]).unwrap();
        for dup in [
            text.replacen('{', &format!("{{\"{wq}\":{entry},"), 1),
            text.replacen("\"dtype\":", "\"dtype\":\"F32\",\"dtype\":", 1),
            text.replacen("\"format\":", "\"format\":\"pt\",\"format\":", 1),
        ] {
            assert_ne!(dup, text);
            let e = Model::load(&c, &with_header(dup.as_bytes(), &data)).unwrap_err();
            assert!(
                matches!(&e, LoadError::Json(j) if j.contains("重複")),
                "{e}"
            );
        }
        // NaN
        let mut ts = random(&c, 1);
        ts[3].2[0] = f32::NAN;
        let e = Model::load(&c, &save(&ts, "F32")).unwrap_err();
        assert_eq!(e, LoadError::NotFinite(ts[3].0.clone()));
        assert!(e.to_string().contains("練壞了"));
        // 設定本身不能用
        assert_eq!(
            Model::load(&Config { kv: 3, ..c }, &good).unwrap_err(),
            LoadError::Config(Fault::Kv)
        );
        // 層數大到離譜：不先列表
        let huge = Config {
            layers: u32::MAX,
            ..c
        };
        assert!(matches!(
            Model::load(&huge, &good),
            Err(LoadError::TooManyTensors(_))
        ));
    }

    /// 亂改位元組、亂截：讀檔只能成功或回錯，不能當掉
    #[test]
    fn random_bytes_never_panic() {
        let c = small(Pos::Rope, Ffn::SwiGlu, LLAMA, 4, 2, true);
        let good = save(&random(&c, 5), "F16");
        let head_end = 8 + u64::from_le_bytes(good[..8].try_into().unwrap()) as usize;
        let mut rng = Rng::new(7);
        let mut refused = 0;
        for round in 0..3000 {
            let mut b = good.clone();
            // 一半改在標頭裡（比較會碰到檢查），一半改在任何地方
            let span = if round % 2 == 0 { head_end } else { b.len() };
            for _ in 0..1 + rng.next_u64() % 4 {
                let i = (rng.next_u64() % span as u64) as usize;
                b[i] = rng.next_u64() as u8;
            }
            if round % 7 == 0 {
                b.truncate((rng.next_u64() % b.len() as u64) as usize);
            }
            match Model::load(&c, &b) {
                Ok(m) => {
                    let _ = Run::new(&m).step(1, Look::default());
                }
                Err(_) => refused += 1,
            }
        }
        assert!(refused > 1000, "大多數要被擋下：{refused}");
    }

    #[test]
    fn same_seed_same_text() {
        let c = small(Pos::Rope, Ffn::SwiGlu, LLAMA, 4, 2, true);
        let m = model(&c, 3);
        let write = |seed| {
            let mut s = Sampler::new(1.0, 0.95, seed);
            let turns = Run::new(&m)
                .generate(&[1, 2], 10, &mut s, Look::default())
                .unwrap();
            turns.iter().map(|t| t.pick.token).collect::<Vec<_>>()
        };
        assert_eq!(write(42), write(42));
        assert_eq!(write(42).len(), 10, "開頭 2 個、上下文 12，剛好寫 10 個");
        let others: HashSet<Vec<u32>> = (0..8).map(write).collect();
        assert!(others.len() > 1, "換種子要有不一樣的");
    }

    #[test]
    fn zero_temperature_is_argmax() {
        let c = small(Pos::Alibi, Ffn::Gelu, GPT, 4, 4, false);
        let m = model(&c, 5);
        for temp in [0., 1e-4] {
            let mut s = Sampler::new(temp, 0.9, 9);
            let turns = Run::new(&m)
                .generate(&[4], 11, &mut s, Look::default())
                .unwrap();
            for t in &turns {
                assert_eq!(t.pick.token, argmax(&t.step.logits), "{temp}");
                assert_eq!(t.pick.after[0].0, t.pick.token);
                assert!((t.pick.after[0].1 - 1.).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn temperature_and_top_p_change_the_list() {
        let logits = [2., 1., 0.5, 0., -1.];
        let mut s = Sampler::new(1., 1., 1);
        let p = s.pick(&logits);
        assert_eq!(p.before, p.after, "溫度 1、不截，前後一樣");
        assert_eq!(p.before.len(), 5);
        let sum: f32 = p.before.iter().map(|x| x.1).sum();
        assert!((sum - 1.).abs() < 1e-6);
        // 原本最高的 0.563、第二的 0.207，截在 0.7 只留這兩個
        let mut s = Sampler::new(1., 0.7, 1);
        let p = s.pick(&logits);
        assert_eq!(p.after.iter().filter(|x| x.1 > 0.).count(), 2);
        assert!((p.after[0].1 - 1. / (1. + (-1f32).exp())).abs() < 1e-6);
        assert!(p.token < 2);
        // 溫度高，分得比較平
        let hot = Sampler::new(5., 1., 1).pick(&logits);
        assert!(hot.after[0].1 < hot.before[0].1);
        // 抽出來的比例要跟機率差不多
        let mut s = Sampler::new(1., 1., 2);
        let mut n = [0; 5];
        for _ in 0..20_000 {
            n[s.pick(&logits).token as usize] += 1;
        }
        for (i, &(t, p)) in Sampler::new(1., 1., 0)
            .pick(&logits)
            .before
            .iter()
            .enumerate()
        {
            let got = n[t as usize] as f32 / 20_000.;
            assert!((got - p).abs() < 0.02, "{i} {got} {p}");
        }
    }

    /// KV 頭比較少時，等於把每個 KV 頭複製給它那一組查詢頭的一般多頭
    #[test]
    fn gqa_is_multi_head_with_copied_kv() {
        for pos in [Pos::Rope, Pos::Alibi, Pos::Learned] {
            let gqa = small(pos, Ffn::SwiGlu, GPT, 4, 2, true);
            let mha = Config { kv: 4, ..gqa };
            let ts = random(&gqa, 11);
            let s = gqa.head() as usize;
            let d = gqa.width as usize;
            let copied: Tensors = ts
                .iter()
                .map(|(name, shape, v)| {
                    if !(name.contains(".wk.") || name.contains(".wv.")) {
                        return (name.clone(), shape.clone(), v.clone());
                    }
                    let row = if name.ends_with("weight") { s * d } else { s };
                    // 查詢頭 j 用 KV 頭 j / 2：KV 頭 0、0、1、1
                    let v = [0, 0, 1, 1]
                        .iter()
                        .flat_map(|&g| v[g * row..(g + 1) * row].to_vec())
                        .collect();
                    let mut shape = shape.clone();
                    shape[0] *= 2;
                    (name.clone(), shape, v)
                })
                .collect();
            let a = Model::load(&gqa, &save(&ts, "F32"))
                .unwrap()
                .logits_all(&TEXT)
                .unwrap();
            let b = Model::load(&mha, &save(&copied, "F32"))
                .unwrap()
                .logits_all(&TEXT)
                .unwrap();
            for (a, b) in a.iter().zip(&b) {
                assert!(max_diff(a, b) < 1e-6, "{pos:?}");
            }
        }
    }

    #[test]
    fn all_heads_off_means_no_attention_output() {
        for style in [LLAMA, GPT] {
            let c = small(Pos::Rope, Ffn::Relu2, style, 4, 2, true);
            let ts = random(&c, 13);
            let m = Model::load(&c, &save(&ts, "F32")).unwrap();
            let off = Knockout {
                heads: (0..2).flat_map(|l| (0..4).map(move |h| (l, h))).collect(),
                layers: vec![],
            };
            // 頭的輸出歸零，等於 wo 的權重全是 0（Gpt 的 wo 偏移照加）
            let zeroed: Tensors = ts
                .iter()
                .map(|(n, s, v)| {
                    let z = n.ends_with("wo.weight");
                    (
                        n.clone(),
                        s.clone(),
                        if z { vec![0.; v.len()] } else { v.clone() },
                    )
                })
                .collect();
            let z = Model::load(&c, &save(&zeroed, "F32")).unwrap();
            let mut run = Run::off(&m, &off).unwrap();
            for (&t, want) in TEXT.iter().zip(steps(&z, &TEXT)) {
                let step = run.step(t, Look::ALL).unwrap();
                assert!(max_diff(&step.logits, &want) < 1e-6, "{style:?}");
                // 注意力還是照算給人看
                for row in &step.attn {
                    assert!((row.iter().sum::<f32>() - 1.).abs() < 1e-5);
                }
            }
            let diff = m.knockout(&TEXT, &off).unwrap();
            assert!(diff.biggest(3)[0].1 != diff.biggest(3)[0].2);
            // 什麼都不關，差是 0
            let none = m.knockout(&TEXT, &Knockout::default()).unwrap();
            assert_eq!(none.base, none.off);
        }
        // 整層關掉：那層的注意力全是 0，等於少一層的模型
        let c = small(Pos::None, Ffn::Gelu, LLAMA, 4, 4, true);
        let ts = random(&c, 17);
        let m = Model::load(&c, &save(&ts, "F32")).unwrap();
        let one = Config { layers: 1, ..c };
        let rest: Tensors = (ts
            .iter()
            .filter(|(n, ..)| !n.starts_with("layers.1."))
            .cloned())
        .collect();
        let want = steps(&Model::load(&one, &save(&rest, "F32")).unwrap(), &TEXT);
        let mut run = Run::off(
            &m,
            &Knockout {
                heads: vec![],
                layers: vec![1],
            },
        )
        .unwrap();
        for (&t, want) in TEXT.iter().zip(&want) {
            let step = run.step(t, Look::ALL).unwrap();
            assert_eq!(&step.logits, want);
            assert!(step.attn[4..].iter().flatten().all(|&a| a == 0.));
        }
        assert_eq!(
            Run::off(
                &m,
                &Knockout {
                    heads: vec![(2, 0)],
                    layers: vec![]
                }
            )
            .unwrap_err(),
            RunError::Knockout
        );
        assert_eq!(
            Run::off(
                &m,
                &Knockout {
                    heads: vec![(0, 4)],
                    layers: vec![]
                }
            )
            .unwrap_err(),
            RunError::Knockout
        );
    }

    /// 1 層、寬 4、1 個頭、RMSNorm、ReLU²、前饋寬 4、綁嵌入，手算第一個字的 logits：
    ///
    /// - 詞表三個字：e0 = [1, −1, 1, −1]、e1 = [1, 1, 1, 1]、e2 = [2, 0, 0, 0]；正規化的權重都是 1。
    /// - 吃 token 0：x = e0，平方的平均是 1，正規化後 xb = r·e0，r = 1/√(1 + 1e-5)。
    /// - 只有一個位置，softmax 只有一格是 1，注意力輸出就是 V = wv·xb = xb（wv 是單位矩陣；wq、wk 隨便填都一樣）。
    ///   wo = 0.5·I，x 變成 (1 + 0.5r)·e0 ≈ [1.5, −1.5, 1.5, −1.5]。
    /// - 前饋：正規化回 c·e0（c = a/√(a² + 1e-5)、a = 1 + 0.5r，約 1），w1 = I，ReLU² 得 [c², 0, c², 0]，
    ///   w2 = I，x ≈ [2.5, −1.5, 2.5, −1.5]。
    /// - 最後正規化：平方的平均 (6.25 + 2.25 + 6.25 + 2.25)/4 = 4.25，xf = x/√4.25。
    /// - logits = 每個字的嵌入 · xf：e0 → 8/√4.25 ≈ 3.88057；e1 → 2/√4.25 ≈ 0.97014；e2 → 5/√4.25 ≈ 2.42536。
    #[test]
    fn hand_computed_tiny_model() {
        let c = Config {
            layers: 1,
            width: 4,
            heads: 1,
            kv: 1,
            pos: Pos::None,
            ffn: Ffn::Relu2,
            ffw: Ffw::Halves(2),
            context: 4,
            vocab: 3,
            tie: true,
            bits: 32,
            norm: Norm::Rms,
            bias: false,
            ..preset("base")
        };
        let eye = |k: f32| {
            (0..16)
                .map(|i| if i % 5 == 0 { k } else { 0. })
                .collect::<Vec<f32>>()
        };
        let junk = (0..16).map(|i| i as f32 * 0.37 - 2.).collect::<Vec<f32>>();
        let ones = vec![1.; 4];
        let ts: Tensors = layout(&c)
            .into_iter()
            .map(|(name, shape)| {
                let v = match name.as_str() {
                    "tok_embeddings.weight" => {
                        vec![1., -1., 1., -1., 1., 1., 1., 1., 2., 0., 0., 0.]
                    }
                    "layers.0.attention.wq.weight" | "layers.0.attention.wk.weight" => junk.clone(),
                    "layers.0.attention.wo.weight" => eye(0.5),
                    n if n.ends_with("norm.weight") => ones.clone(),
                    _ => eye(1.),
                };
                (name, shape, v)
            })
            .collect();
        let m = Model::load(&c, &save(&ts, "F32")).unwrap();
        let step = Run::new(&m).step(0, Look::default()).unwrap();
        let r = 1. / (1f64 + 1e-5).sqrt();
        let a = 1. + 0.5 * r;
        let cc = a / (a * a + 1e-5).sqrt();
        let x = [a + cc * cc, -a, a + cc * cc, -a];
        let ms = x.iter().map(|v| v * v).sum::<f64>() / 4.;
        let xf: Vec<f64> = x.iter().map(|v| v / (ms + 1e-5).sqrt()).collect();
        let emb = [[1., -1., 1., -1.], [1., 1., 1., 1.], [2., 0., 0., 0.]];
        for (t, e) in emb.iter().enumerate() {
            let want: f64 = e.iter().zip(&xf).map(|(a, b)| a * b).sum();
            assert!(
                (f64::from(step.logits[t]) - want).abs() < 1e-5,
                "{t}: {} {want}",
                step.logits[t]
            );
        }
        // 跟寫在上面的近似值也對得上
        for (got, want) in step.logits.iter().zip([3.88057, 0.97014, 2.42536]) {
            assert!((got - want).abs() < 1e-4, "{got} {want}");
        }
    }

    /// RoPE 往正方向轉：每頭兩兩一組 (a, b) 在位置 p 變成 (a·cos − b·sin, a·sin + b·cos)，角度 p·10000^(−2m/頭寬)
    #[test]
    fn rope_turns_the_right_way() {
        let c = small(Pos::Rope, Ffn::Relu2, LLAMA, 2, 2, true);
        let m = model(&c, 3);
        let s = (c.width / c.heads) as usize;
        let mut v: Vec<f32> = (0..c.width as usize)
            .map(|i| if i % 2 == 0 { 1. } else { 0. })
            .collect();
        m.rope(&mut v, 3);
        for (i, pair) in v.chunks(2).enumerate() {
            let k = i % (s / 2);
            let angle = 3. * 10000f64.powf(-((2 * k) as f64) / s as f64);
            assert!(
                (f64::from(pair[0]) - angle.cos()).abs() < 1e-6,
                "{i}: {pair:?}"
            );
            assert!(
                (f64::from(pair[1]) - angle.sin()).abs() < 1e-6,
                "{i}: {pair:?}"
            );
        }
        // 第一組角度是 3 弳：sin 3 > 0，轉反了這裡是負的
        assert!(v[1] > 0.1, "{v:?}");
    }

    /// 打開檔案前先看大小：比設定能有的大就不讀
    #[test]
    fn open_refuses_files_bigger_than_the_design() {
        let c = small(Pos::Rope, Ffn::Relu2, LLAMA, 2, 2, true);
        let bytes = save(&random(&c, 5), "F32");
        let dir = std::env::temp_dir().join(format!("nook-llm-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ok = dir.join("ok.safetensors");
        std::fs::write(&ok, &bytes).unwrap();
        assert!(Model::open(&c, &ok).is_ok());
        let most = 8 + MAX_HEADER + (c.params().total() * 44 / 10) as u64;
        let big = dir.join("big.safetensors");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(most + 1)
            .unwrap();
        let got = Model::open(&c, &big).err();
        std::fs::remove_file(&ok).unwrap();
        std::fs::remove_file(&big).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        assert_eq!(
            got,
            Some(LoadError::TooBig {
                size: most + 1,
                limit: most
            })
        );
    }

    /// 一邊讀一邊轉（不先整檔放進記憶體）：不知道大小、說的大小不準、讀到一半斷掉，
    /// 結果都要跟整檔讀進來一樣
    #[test]
    fn read_in_order_matches_load() {
        let c = small(Pos::Rope, Ffn::Relu2, LLAMA, 2, 2, true);
        let good = save(&random(&c, 7), "F32");
        let want = Model::load(&c, &good)
            .unwrap()
            .logits_all(&[1, 2, 3])
            .unwrap();
        let read = |bytes: &[u8], head: usize, size: u64| {
            let (h, rest) = bytes.split_at(head);
            Model::read(&c, h.to_vec(), size, &mut &rest[..])
        };
        for size in [0, good.len() as u64] {
            for head in [0, 5, 100] {
                let m = read(&good, head, size).unwrap();
                assert_eq!(
                    m.logits_all(&[1, 2, 3]).unwrap(),
                    want,
                    "size {size} head {head}"
                );
            }
        }
        // 後面多東西：不知道大小、或說的大小比真的小，都不收
        let mut fat = good.clone();
        fat.push(0);
        assert_eq!(read(&fat, 0, 0).unwrap_err(), LoadError::Trailing(1));
        assert_eq!(
            read(&fat, 0, good.len() as u64).unwrap_err(),
            LoadError::Trailing(1)
        );
        // 讀到一半斷掉：最後一個張量讀不完
        let cut = &good[..good.len() - 4];
        assert!(matches!(
            read(cut, 0, 0).unwrap_err(),
            LoadError::OutOfFile(_)
        ));
    }

    /// 寬度 1 配前饋半倍 1 算出 0 寬：讀檔就回錯，不要跑到一半當掉
    #[test]
    fn zero_width_feed_forward_is_refused() {
        let c = Config {
            width: 1,
            heads: 1,
            kv: 1,
            pos: Pos::None,
            ffw: Ffw::Halves(1),
            ..small(Pos::None, Ffn::Relu2, LLAMA, 1, 1, true)
        };
        assert_eq!(c.ffn_width(), 0);
        assert_eq!(c.check(), Err(Fault::Zero));
        assert!(matches!(
            Model::load(&c, &[0; 16]),
            Err(LoadError::Config(Fault::Zero))
        ));
    }

    /// 錯誤訊息裡檔案給的名字截短
    #[test]
    fn long_names_are_cut_in_messages() {
        let name = "x".repeat(1 << 20);
        let msg = LoadError::Missing(name).to_string();
        assert!(msg.chars().count() < 100, "{}", msg.len());
        assert!(msg.ends_with('…'));
        assert_eq!(LoadError::Missing("wq".into()).to_string(), "少了 wq");
    }

    /// 一步一步用快取，跟整段一次算，每種選項都一樣
    #[test]
    fn cache_matches_whole_sequence() {
        for c in every() {
            let m = model(&c, 21);
            let whole = m.logits_all(&TEXT).unwrap();
            for (a, b) in steps(&m, &TEXT).iter().zip(&whole) {
                assert!(max_diff(a, b) < 1e-5, "{c:?}");
            }
            // 隨機權重的分數要分得開，不然上面比的是一堆 0
            assert!(
                whole[11].iter().copied().fold(f32::MIN, f32::max)
                    - whole[11].iter().copied().fold(f32::MAX, f32::min)
                    > 0.1,
                "{c:?}"
            );
        }
    }

    #[test]
    fn what_each_step_shows() {
        let c = small(Pos::Rope, Ffn::SwiGlu, LLAMA, 4, 2, false);
        let m = model(&c, 23);
        let mut run = Run::new(&m);
        for (p, &t) in TEXT.iter().enumerate() {
            let step = run.step(t, Look::ALL).unwrap();
            assert_eq!((step.token, step.pos), (t, p));
            assert_eq!(step.attn.len(), 2 * 4);
            for row in &step.attn {
                assert_eq!(row.len(), p + 1);
                assert!((row.iter().sum::<f32>() - 1.).abs() < 1e-5);
            }
            assert_eq!(step.lens.len(), 2);
            assert!(step.lens.iter().all(|l| l.len() == LENS));
            // 最後一層的 lens 就是真的輸出
            let mut p = step.logits.clone();
            softmax(&mut p);
            assert_eq!(step.lens[1], top(&p, LENS));
        }
        assert_eq!(run.len(), 12);
        assert_eq!(
            run.step(1, Look::default()).unwrap_err(),
            RunError::Full(12)
        );
        assert_eq!(
            Run::new(&m).step(11, Look::default()).unwrap_err(),
            RunError::Token(11)
        );
        assert_eq!(m.logits_all(&[]).unwrap_err(), RunError::Empty);
        // 學的位置不能超過上下文，RoPE 可以拉長
        let learned = model(&small(Pos::Learned, Ffn::Gelu, GPT, 4, 4, true), 1);
        assert!(learned.logits_all(&[1; 13]).is_err());
        let mut long = Run::new(&m);
        long.set_limit(20);
        for _ in 0..20 {
            long.step(1, Look::default()).unwrap();
        }
        assert!(m.logits_all(&[1; 20]).is_ok());
    }

    #[test]
    fn alibi_slopes_follow_press() {
        assert_eq!(
            alibi_slopes(8),
            (1..=8).map(|i| 0.5f32.powi(i)).collect::<Vec<_>>()
        );
        assert_eq!(alibi_slopes(4), vec![0.25, 0.0625, 0.015625, 0.00390625]);
        // 不是 2 的次方：4 個的那份，再接 8 個那份的第 1、3 個
        assert_eq!(
            alibi_slopes(6),
            vec![0.25, 0.0625, 0.015625, 0.00390625, 0.5, 0.125]
        );
        assert_eq!(alibi_slopes(1), vec![2f32.powi(-8)]);
    }

    #[test]
    fn char_vocab() {
        let json = r#"{"kind": "char", "tokens": ["\n", " ", "a", "好", "😀"], "unk": 1}"#;
        let v = Chars::parse(json.as_bytes(), 5).unwrap();
        assert_eq!(v.encode("a好\n😀").unwrap(), vec![2, 3, 0, 4]);
        assert_eq!(v.encode("ab").unwrap(), vec![2, 1], "沒有的字編成 unk");
        assert_eq!(v.decode(&[3, 2, 9]), "好a");
        let strict = Chars::parse(r#"{"kind":"char","tokens":["a","b"]}"#.as_bytes(), 2).unwrap();
        assert_eq!(strict.encode("abc"), Err('c'));
        for (bad, want) in [
            (
                r#"{"kind":"char","tokens":["a","b"]}"#,
                VocabError::Count { want: 3, got: 2 },
            ),
            (
                r#"{"kind":"char","tokens":["a","b","a"]}"#,
                VocabError::Repeat('a'),
            ),
            (
                r#"{"kind":"char","tokens":["a","bc","d"]}"#,
                VocabError::NotOneChar(1),
            ),
            (
                r#"{"kind":"char","tokens":["a","","d"]}"#,
                VocabError::NotOneChar(1),
            ),
            (
                r#"{"kind":"char","tokens":["a",2,"d"]}"#,
                VocabError::NotOneChar(1),
            ),
            (
                r#"{"kind":"bpe","tokens":["a","b","c"]}"#,
                VocabError::Kind("bpe".into()),
            ),
            (
                r#"{"kind":"char","tokens":["a","b","c"],"unk":3}"#,
                VocabError::Field("的 unk 要是詞表裡的編號"),
            ),
            (
                r#"{"kind":"char","tokens":["a","b","c"],"x":1}"#,
                VocabError::Field("只能有 kind、tokens、unk"),
            ),
        ] {
            assert_eq!(Chars::parse(bad.as_bytes(), 3).unwrap_err(), want, "{bad}");
        }
        assert_eq!(
            Chars::parse(&vec![b' '; MAX_VOCAB_FILE], 3).unwrap_err(),
            VocabError::TooBig
        );
    }

    /// 參考檔的設定：匯出的 nook-llm 格式（[`Config::import`]），或舊的那種
    /// `{layers, width, heads, kv, context, vocab, pos, ffn, ffw, tie, style}`（有 `style` 就是舊的）
    fn config_from_json(v: &Value) -> Config {
        if v.get("style").is_none() {
            return Config::import(v).unwrap_or_else(|e| panic!("config：{e}"));
        }
        let n = |k: &str| v[k].as_u64().unwrap_or_else(|| panic!("缺 {k}")) as u32;
        let s = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("缺 {k}"))
                .to_string()
        };
        let (norm, bias) = match s("style").as_str() {
            "llama" => LLAMA,
            "gpt" => GPT,
            "bare" => BARE,
            st => panic!("style {st}"),
        };
        Config {
            layers: n("layers"),
            width: n("width"),
            heads: n("heads"),
            kv: n("kv"),
            pos: match s("pos").as_str() {
                "rope" => Pos::Rope,
                "learned" => Pos::Learned,
                "alibi" => Pos::Alibi,
                "none" => Pos::None,
                p => panic!("pos {p}"),
            },
            ffn: match s("ffn").as_str() {
                "swiglu" => Ffn::SwiGlu,
                "gelu" => Ffn::Gelu,
                "relu2" => Ffn::Relu2,
                f => panic!("ffn {f}"),
            },
            ffw: match &v["ffw"] {
                Value::Number(h) => Ffw::Halves(h.as_u64().unwrap() as u8),
                _ => Ffw::Auto,
            },
            context: n("context"),
            vocab: n("vocab"),
            tie: v["tie"].as_bool().unwrap(),
            bits: 32,
            norm,
            bias,
            ..preset("base")
        }
    }

    /// 新舊兩種寫法讀出同一份
    #[test]
    fn reference_config_old_and_new() {
        let old = serde_json::json!({
            "layers": 2, "width": 64, "heads": 4, "kv": 2, "context": 64, "vocab": 65,
            "pos": "alibi", "ffn": "swiglu", "ffw": "auto", "tie": false, "style": "gpt",
        });
        let c = config_from_json(&old);
        assert_eq!((c.norm, c.bias), GPT);
        let new: Value = serde_json::from_str(&c.export()).unwrap();
        assert_eq!(new["norm"], "layernorm");
        assert_eq!(new["bias"], true);
        let back = config_from_json(&new);
        assert_eq!(Config { bits: 32, ..back }, c);
    }

    /// 跟訓練程式對答案：同一個檔、同一串 token，每個位置的 logits 差 1e-4 以內。
    ///
    /// 要一個資料夾，路徑放在環境變數 `NOOK_LLM_REF`，裡面兩個檔：
    /// - `model.safetensors`：訓練程式存的模型（照檔頭的命名）。
    /// - `case.json`：`{"config": {...}, "tokens": [3, 1, 4, …], "logits": [[…詞表個數…], …每個位置一列]}`。
    ///   config 照設計台匯出的 nook-llm 格式（[`Config::import`] 讀得回來的那些鍵）。
    ///   舊的寫法也收：`layers`、`width`、`heads`、`kv`、`context`、`vocab`（整數）、
    ///   `pos`（"rope"／"learned"／"alibi"／"none"）、`ffn`（"swiglu"／"gelu"／"relu2"）、
    ///   `ffw`（"auto" 或幾個半倍的整數）、`tie`（true／false）、`style`（"llama"＝RMSNorm 不帶偏移、
    ///   "gpt"＝LayerNorm 帶偏移、"bare"＝沒有要學的正規化、不帶偏移）。
    ///   logits 是 PyTorch 在 eval 模式、f32 下 `model(tokens[None])[0]` 的結果。
    ///
    /// 跑法：`NOOK_LLM_REF=<資料夾> cargo test -p nook-core matches_training_reference -- --ignored`
    #[test]
    #[ignore = "要訓練程式產生的檔，見說明"]
    fn matches_training_reference() {
        let dir = std::path::PathBuf::from(std::env::var("NOOK_LLM_REF").expect("設 NOOK_LLM_REF"));
        let case: Value =
            serde_json::from_slice(&std::fs::read(dir.join("case.json")).unwrap()).unwrap();
        let cfg = config_from_json(&case["config"]);
        let m = Model::open(&cfg, &dir.join("model.safetensors")).unwrap();
        let tokens: Vec<u32> = case["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_u64().unwrap() as u32)
            .collect();
        let want: Vec<Vec<f32>> = (case["logits"].as_array().unwrap().iter())
            .map(|r| {
                r.as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_f64().unwrap() as f32)
                    .collect()
            })
            .collect();
        assert_eq!(want.len(), tokens.len());
        let whole = m.logits_all(&tokens).unwrap();
        let stepped = steps(&m, &tokens);
        for (p, w) in want.iter().enumerate() {
            let (a, b) = (max_diff(&whole[p], w), max_diff(&stepped[p], w));
            assert!(a < 1e-4 && b < 1e-4, "位置 {p}：整段差 {a}、一步一步差 {b}");
        }
    }

    /// 7M 的範例模型（6 層、寬 288、上下文 512、詞表 4096）每秒幾個 token。
    /// 跑法：`cargo test --release -p nook-core seven_million_speed -- --ignored --nocapture`
    #[test]
    #[ignore = "量速度，要 release"]
    fn seven_million_speed() {
        let c = preset("base");
        let m = model(&c, 1);
        for look in [
            Look::default(),
            Look {
                attn: true,
                lens: false,
            },
            Look::ALL,
        ] {
            let t = std::time::Instant::now();
            let mut s = Sampler::new(0.8, 0.9, 1);
            let n = Run::new(&m)
                .generate(&[1], 511, &mut s, look)
                .unwrap()
                .len();
            let per = n as f64 / t.elapsed().as_secs_f64();
            println!("{look:?}：{n} 個 token，每秒 {per:.0} 個");
        }
        let t = std::time::Instant::now();
        m.logits_all(&[1; 512]).unwrap();
        println!(
            "整段 512 一次算：每秒 {:.0} 個",
            512. / t.elapsed().as_secs_f64()
        );
    }
}
