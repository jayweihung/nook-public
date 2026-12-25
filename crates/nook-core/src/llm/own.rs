//! 跑自己的模型：從選的檔讀進設定、模型、詞表，生成時一步一步記下來，畫面要的字和數都在這裡排好。
//! 電腦、手機同一份：手機的 JNI 只把這裡的 JSON 轉給 Kotlin，數字一樣。
//!
//! 選檔：訓練程式存的三個檔一起選，不看檔名，看內容認：
//! - 設定（設計台「複製 JSON」那份，format nook-llm）：JSON 物件，沒有 `tokens`
//! - 詞表（`vocab.json`）：JSON 物件，有 `tokens`
//! - 模型（safetensors）：不是 JSON 的那個

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::desk::{bytes, comma, percent, secs, short};
use super::run::{Chars, LoadError, Look, Model, Pick, Run, Sampler};
use super::{settings, Config};

/// 設定檔、詞表都小於 1 MB；先讀這麼多看是不是 JSON
const SMALL: u64 = 1 << 20;
/// 一次最多寫幾個
pub const MOST: usize = 1000;
/// 展開一步時列幾個候選
const SHOWN: usize = 10;
/// 收起來的那列列幾個候選
const BRIEF: usize = 3;
/// 注意力列最常看的幾個
const LOOKED: usize = 3;

/// 選的一個檔
pub struct Picked<R> {
    /// 檔名，只拿來寫在畫面上
    pub name: String,
    /// 整個檔多大；不知道寫 0
    pub size: u64,
    pub file: R,
}

/// 讀進來、可以跑的模型
pub struct Own {
    model: Model,
    chars: Chars,
    /// 選的檔名：設定、模型、詞表
    names: [String; 3],
    /// 模型檔多大
    file: u64,
}

/// 生成的要求
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub prompt: String,
    /// 寫幾個
    pub n: usize,
    /// 溫度；0 是每次選最高的
    pub temp: f32,
    pub top_p: f32,
    pub seed: u64,
}

impl Default for Ask {
    fn default() -> Self {
        Ask {
            prompt: String::new(),
            n: 0,
            temp: 0.8,
            top_p: 0.9,
            seed: 1,
        }
    }
}

/// 為什麼停
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum End {
    /// 還在寫，或還沒開始
    #[default]
    No,
    /// 寫到要的數量
    Done,
    /// 寫滿上下文
    Full,
    /// 按了停
    Stopped,
}

/// 寫出來的一個字
#[derive(Clone, Debug)]
struct Kept {
    /// 吃進去的那個 token 在第幾個位置
    pos: usize,
    /// 吃進去的那個 token
    from: u32,
    pick: Pick,
    /// 選到的字原本的機率（溫度 1、不截）
    p: f32,
    /// [層 × 頭數 + 頭]，對 0..=pos 每個位置的權重
    attn: Vec<Vec<f32>>,
    took: Duration,
}

/// 一次生成的紀錄：生成中一步一步加，畫面隨時拿去畫
#[derive(Clone, Debug, Default)]
pub struct Talk {
    pub running: bool,
    ask: Ask,
    /// 開頭幾個 token
    prompt: usize,
    /// 開頭加上寫出來的
    tokens: Vec<u32>,
    turns: Vec<Kept>,
    /// 讀開頭（最後一個字之前那些）花的時間
    read: Duration,
    end: End,
    error: Option<String>,
}

impl Talk {
    /// 寫了幾個
    pub fn len(&self) -> usize {
        self.turns.len()
    }

    pub fn is_empty(&self) -> bool {
        self.turns.is_empty()
    }

    pub fn end(&self) -> End {
        self.end
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// 寫的字花的時間加起來
    fn wrote(&self) -> Duration {
        self.turns.iter().map(|t| t.took).sum()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 看得到的樣子：換行、空白、tab 換成記號，其他控制字寫編號
pub fn show(c: char) -> String {
    match c {
        '\n' => "↵".into(),
        ' ' => "␣".into(),
        '\t' => "⇥".into(),
        c if c.is_control() => format!("U+{:04X}", c as u32),
        c => c.into(),
    }
}

/// 讀檔錯了，設定和模型對不上的多說一句
fn model_error(name: &str, e: LoadError) -> String {
    let hint = match e {
        LoadError::Missing(_)
        | LoadError::Extra(_)
        | LoadError::Shape { .. }
        | LoadError::TooBig { .. } => "。設定檔和模型檔要是同一次訓練存的",
        _ => "",
    };
    format!("模型檔 {name} 讀不進來：{e}{hint}")
}

/// 檢查過、還沒讀模型的那三個檔：設定和詞表已經讀好，模型檔只讀了開頭
pub struct Opening<R> {
    cname: String,
    cfg: Config,
    model: Picked<R>,
    head: Vec<u8>,
    vname: String,
    chars: Chars,
}

impl<R: Read> Opening<R> {
    /// 讀模型檔（大的那段）
    pub fn read(self) -> Result<Own, String> {
        let Opening {
            cname,
            cfg,
            model: mut m,
            head,
            vname,
            chars,
        } = self;
        let file = m.size.max(head.len() as u64);
        let model =
            Model::read(&cfg, head, m.size, &mut m.file).map_err(|e| model_error(&m.name, e))?;
        Ok(Own {
            model,
            chars,
            names: [cname, m.name, vname],
            file,
        })
    }
}

impl Own {
    /// 讀選的檔（三個一起選，順序不拘）；讀不進來回白話的原因
    pub fn open<R: Read>(files: Vec<Picked<R>>) -> Result<Own, String> {
        Self::check(files)?.read()
    }

    /// 先做便宜的檢查：三個檔齊不齊、設定和詞表能不能用。
    /// 過了才讀模型（[`Opening::read`]），換模型的人可以在這之間先放掉舊的
    pub fn check<R: Read>(files: Vec<Picked<R>>) -> Result<Opening<R>, String> {
        let mut config: Option<(String, Config)> = None;
        let mut vocab: Option<(String, Vec<u8>)> = None;
        let mut model: Option<(Picked<R>, Vec<u8>)> = None;
        for mut f in files {
            let mut head = Vec::new();
            (&mut f.file)
                .take(SMALL)
                .read_to_end(&mut head)
                .map_err(|e| format!("{} 讀不到：{e}", f.name))?;
            let json = (head.len() < SMALL as usize)
                .then(|| serde_json::from_slice::<Value>(&head).ok())
                .flatten();
            match json {
                Some(Value::Object(o)) if o.contains_key("tokens") => {
                    if let Some((was, _)) = &vocab {
                        return Err(format!("選了兩個詞表（{was}、{}），只要一個", f.name));
                    }
                    vocab = Some((f.name, head));
                }
                Some(Value::Object(o)) => {
                    if let Some((was, _)) = &config {
                        return Err(format!("選了兩個設定檔（{was}、{}），只要一個", f.name));
                    }
                    let c = Config::import(&Value::Object(o))
                        .map_err(|e| format!("設定檔 {} 不能用：{e}", f.name))?;
                    config = Some((f.name, c));
                }
                Some(_) => {
                    return Err(format!("{} 是 JSON，但不是設定檔也不是詞表", f.name));
                }
                None => {
                    if let Some((was, _)) = &model {
                        return Err(format!(
                            "選了兩個模型檔（{}、{}），只要一個",
                            was.name, f.name
                        ));
                    }
                    model = Some((f, head));
                }
            }
        }
        let (cname, cfg) = config.ok_or(
            "還少設定檔：訓練程式存的 config.json（設計台「複製 JSON」那份）。三個檔要一起選",
        )?;
        let (m, head) =
            model.ok_or("還少模型檔：訓練程式存的 model.safetensors。三個檔要一起選")?;
        let (vname, vbytes) = vocab.ok_or("還少詞表：模型旁邊的 vocab.json。三個檔要一起選")?;
        let chars =
            Chars::parse(&vbytes, cfg.vocab).map_err(|e| format!("詞表 {vname} 不能用：{e}"))?;
        Ok(Opening {
            cname,
            cfg,
            model: m,
            head,
            vname,
            chars,
        })
    }

    pub fn config(&self) -> &Config {
        self.model.config()
    }

    /// 上下文長度：最多寫到第幾個 token
    pub fn context(&self) -> usize {
        self.config().context as usize
    }

    /// 這次最多能寫幾個（開頭只有一個字時，寫滿上下文剛好這麼多）
    pub fn most(&self) -> usize {
        MOST.min(self.context())
    }

    fn kv_bytes(&self, tokens: usize) -> u128 {
        (self.model.kv_floats() * tokens * 4) as u128
    }

    /// 讀進來的模型：選的檔、設定（設計台的名詞）、參數、佔多少記憶體
    pub fn info(&self) -> Value {
        let c = self.config();
        let floats = self.model.floats();
        let ctx = self.context();
        // 開頭先給一個字當例子：先找字母或漢字，沒有才用數字
        let toks = || (0..self.chars.len() as u32).filter_map(|i| self.chars.token(i));
        let start = toks()
            .find(|c| c.is_alphabetic())
            .or_else(|| toks().find(|c| c.is_alphanumeric()))
            .map(String::from)
            .unwrap_or_default();
        json!({
            "files": self.names.join("、"),
            "settings": settings(c),
            "params": comma(floats as u128),
            "vocab": format!("字元詞表 {} 個", comma(self.chars.len() as u128)),
            "memory": [
                {
                    "name": "權重",
                    "plain": format!("{} 個數，讀進來一律轉成 f32（4 byte）", comma(floats as u128)),
                    "value": bytes(floats as u128 * 4),
                },
                {
                    "name": "KV 快取",
                    "plain": format!("寫滿 n_ctx {} 個 token 時", comma(ctx as u128)),
                    "value": bytes(self.kv_bytes(ctx)),
                },
                {
                    "name": "模型檔",
                    "plain": "讀完就放掉，不佔著",
                    "value": bytes(self.file.into()),
                },
            ],
            "most": self.most(),
            "start": start,
        })
    }

    /// 寫字：開頭先吃進去，再一個一個寫，每寫一個記進 `talk`（畫面可以邊寫邊看）。
    /// `stop` 變成 true 就在下一個字之前停；吃開頭時也一個字看一次，開頭長也能馬上停
    pub fn generate(&self, ask: Ask, stop: &AtomicBool, talk: &Mutex<Talk>) {
        let n = ask.n.min(self.most());
        *lock(talk) = Talk {
            running: true,
            ask: ask.clone(),
            ..Talk::default()
        };
        let fail = |why: String| {
            let mut t = lock(talk);
            t.error = Some(why);
            t.running = false;
        };
        let prompt = match self.chars.encode(&ask.prompt) {
            Ok(p) if p.is_empty() => return fail("先打開頭，至少一個字".into()),
            Ok(p) => p,
            Err(c) => return fail(format!("「{}」不在詞表裡，換掉它再試", show(c))),
        };
        if prompt.len() > self.context() {
            return fail(format!(
                "開頭 {} 個字，超過 n_ctx {}，放不下",
                prompt.len(),
                self.context()
            ));
        }
        let mut run = Run::new(&self.model);
        let (&last, head) = prompt.split_last().unwrap_or((&0, &[]));
        let t0 = Instant::now();
        for &t in head {
            if stop.load(Ordering::Relaxed) {
                let mut t = lock(talk);
                t.end = End::Stopped;
                t.running = false;
                return;
            }
            if let Err(e) = run.step(t, Look::default()) {
                return fail(e.to_string());
            }
        }
        {
            let mut t = lock(talk);
            t.read = t0.elapsed();
            t.prompt = prompt.len();
            t.tokens = prompt.clone();
        }
        let mut sampler = Sampler::new(ask.temp, ask.top_p, ask.seed);
        let look = Look {
            attn: true,
            lens: false,
        };
        let mut next = last;
        let mut made = 0;
        let end = loop {
            if made >= n {
                break End::Done;
            }
            if run.len() >= self.context() {
                break End::Full;
            }
            if stop.load(Ordering::Relaxed) {
                break End::Stopped;
            }
            let t = Instant::now();
            let step = match run.step(next, look) {
                Ok(s) => s,
                Err(e) => return fail(e.to_string()),
            };
            let pick = sampler.pick(&step.logits);
            let took = t.elapsed();
            let p = chance(&step.logits, pick.token);
            next = pick.token;
            made += 1;
            let mut t = lock(talk);
            t.turns.push(Kept {
                pos: step.pos,
                from: step.token,
                pick,
                p,
                attn: step.attn,
                took,
            });
            t.tokens.push(next);
        };
        let mut t = lock(talk);
        t.end = end;
        t.running = false;
    }

    fn token(&self, id: u32) -> String {
        self.chars.token(id).map_or_else(|| format!("#{id}"), show)
    }

    fn text(&self, ids: &[u32]) -> String {
        self.chars.decode(ids)
    }

    fn cands(&self, list: &[(u32, f32)], picked: u32, n: usize) -> Value {
        let top = list.first().map_or(1., |x| x.1).max(f32::MIN_POSITIVE);
        Value::Array(
            list.iter()
                .take(n)
                .map(|&(id, p)| {
                    json!({
                        "token": self.token(id),
                        "p": percent(f64::from(p)),
                        "share": p,
                        "bar": p / top,
                        "picked": id == picked,
                    })
                })
                .collect(),
        )
    }

    /// 收起來的那列：寫了什麼、原本機率多少、前幾名
    fn brief(&self, i: usize, k: &Kept) -> Value {
        json!({
            "i": i,
            "pos": k.pos,
            "token": self.token(k.pick.token),
            "p": percent(f64::from(k.p)),
            "share": k.p,
            "top": self.cands(&k.pick.before, k.pick.token, BRIEF),
            "took": secs(k.took.as_secs_f64()),
        })
    }

    /// 生成到哪：開頭、寫出來的、多快、為什麼停；不在寫的時候附每一步
    pub fn view(&self, t: &Talk) -> Value {
        let n = t.turns.len();
        let wrote = t.wrote().as_secs_f64();
        let speed = (n > 0 && wrote > 0.).then(|| {
            json!({
                "rate": format!("每秒 {} 個 token", short(n as f64 / wrote)),
                "each": format!("一個 {}", secs(wrote / n as f64)),
            })
        });
        let read = (t.prompt > 1).then(|| {
            format!(
                "開頭先讀 {} 個 token，{}",
                t.prompt - 1,
                secs(t.read.as_secs_f64())
            )
        });
        let end = match t.end {
            End::No => None,
            End::Done => Some(format!("寫完 {n} 個")),
            End::Full => Some(format!("寫滿 n_ctx {} 個 token，停了", self.context())),
            End::Stopped => Some(format!("按了停，寫到第 {n} 個")),
        };
        let a = &t.ask;
        let how = if a.temp <= 0. {
            "溫度 0：每次選機率最高的".to_string()
        } else {
            format!(
                "溫度 {} · top-p {} · 種子 {}",
                short(a.temp.into()),
                short(a.top_p.into()),
                a.seed
            )
        };
        let split = t.prompt.min(t.tokens.len());
        // 快取裡的：開頭最後一個字之前那些，加上寫的時候每步吃進去的
        let fed = (t.prompt + n).saturating_sub(1);
        json!({
            "running": t.running,
            "count": n,
            "want": a.n.min(self.most()),
            "prompt": self.text(&t.tokens[..split]),
            "made": self.text(&t.tokens[split..]),
            "how": how,
            "speed": speed,
            "read": read,
            "kv": (fed > 0).then(|| format!(
                "KV 快取現在 {}（{} 個 token）",
                bytes(self.kv_bytes(fed)),
                comma(fed as u128),
            )),
            "end": end,
            "error": t.error,
            "last": t.turns.last().map(|k| self.brief(n - 1, k)),
            "steps": if t.running {
                Value::Null
            } else {
                t.turns.iter().enumerate().map(|(i, k)| self.brief(i, k)).collect()
            },
        })
    }

    /// 展開一步：前 10 名原本的機率、真的拿來抽的機率、有幾層幾頭可以看注意力
    pub fn step(&self, t: &Talk, i: usize) -> Value {
        let Some(k) = t.turns.get(i) else {
            return Value::Null;
        };
        let sampled = t.ask.temp > 0.;
        // top-p 截掉的機率是 0，列出來只是一排 0%
        let kept: Vec<(u32, f32)> = k.pick.after.iter().copied().filter(|x| x.1 > 0.).collect();
        json!({
            "i": i,
            "pos": k.pos,
            "from": self.token(k.from),
            "token": self.token(k.pick.token),
            "p": percent(f64::from(k.p)),
            "before": self.cands(&k.pick.before, k.pick.token, SHOWN),
            "after": if sampled { self.cands(&kept, k.pick.token, SHOWN) } else { Value::Null },
            "how": if sampled {
                format!(
                    "溫度 {}、top-p {} 調過再抽：機率會變，前面截掉的抽不到",
                    short(t.ask.temp.into()),
                    short(t.ask.top_p.into())
                )
            } else {
                "溫度 0：直接選機率最高的".to_string()
            },
            "layers": self.config().layers,
            "heads": self.config().heads,
            "took": secs(k.took.as_secs_f64()),
        })
    }

    /// 第 i 步、第 layer 層、第 head 頭（沒給是這層每頭平均）的注意力：
    /// 前面每個字被看了多少（bar 是跟看最多的比）、看最多的幾個
    pub fn look(&self, t: &Talk, i: usize, layer: usize, head: Option<usize>) -> Value {
        let Some(k) = t.turns.get(i) else {
            return Value::Null;
        };
        let h = self.config().heads as usize;
        if layer >= self.config().layers as usize || head.is_some_and(|x| x >= h) {
            return Value::Null;
        }
        let rows = &k.attn[layer * h..(layer + 1) * h];
        let w: Vec<f32> = match head {
            Some(x) => rows[x].clone(),
            None => (0..=k.pos)
                .map(|p| rows.iter().map(|r| r[p]).sum::<f32>() / h as f32)
                .collect(),
        };
        let most = w
            .iter()
            .copied()
            .fold(0f32, f32::max)
            .max(f32::MIN_POSITIVE);
        let ctx = &t.tokens[..=k.pos];
        let cells: Vec<Value> = ctx
            .iter()
            .zip(&w)
            .map(|(&id, &x)| json!({"t": self.token(id), "w": x, "bar": x / most}))
            .collect();
        let top: Vec<Value> = super::run::top(&w, LOOKED)
            .into_iter()
            .map(|(p, x)| {
                json!({
                    "t": self.token(ctx[p as usize]),
                    "at": p + 1,
                    "p": percent(f64::from(x)),
                })
            })
            .collect();
        let who = match head {
            Some(x) => format!("第 {} 層第 {} 頭", layer + 1, x + 1),
            None => format!("第 {} 層 {h} 個頭平均", layer + 1),
        };
        let say = super::run::top(&w, 1)
            .first()
            .map_or(String::new(), |&(p, x)| {
                format!(
                    "{who}：吃進「{}」時，看最多的是第 {} 個字「{}」，{}",
                    self.token(k.from),
                    p + 1,
                    self.token(ctx[p as usize]),
                    percent(f64::from(x))
                )
            });
        json!({"cells": cells, "top": top, "say": say})
    }
}

/// 某個 token 原本的機率（溫度 1、不截）
fn chance(logits: &[f32], id: u32) -> f32 {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum: f32 = logits.iter().map(|l| (l - max).exp()).sum();
    logits
        .get(id as usize)
        .map_or(0., |l| (l - max).exp() / sum)
}

#[cfg(test)]
mod tests {
    use super::super::run::sample;
    use super::super::{Ffw, Pos, PRESETS};
    use super::*;

    fn tiny() -> Config {
        Config {
            layers: 2,
            width: 16,
            heads: 4,
            kv: 2,
            pos: Pos::Rope,
            ffw: Ffw::Auto,
            context: 12,
            vocab: 6,
            bits: 32,
            ..PRESETS.iter().find(|p| p.key == "base").unwrap().config
        }
    }

    const VOCAB: &str = r#"{"kind":"char","tokens":["\n"," ","a","b","c","好"]}"#;

    fn files(cfg: &Config, vocab: &str) -> Vec<Picked<std::io::Cursor<Vec<u8>>>> {
        let f = |name: &str, b: Vec<u8>| Picked {
            name: name.into(),
            size: b.len() as u64,
            file: std::io::Cursor::new(b),
        };
        vec![
            f("vocab.json", vocab.as_bytes().to_vec()),
            f("model.safetensors", sample::file(cfg, 7)),
            f("config.json", cfg.export().into_bytes()),
        ]
    }

    fn ask(prompt: &str, n: usize, temp: f32) -> Ask {
        Ask {
            prompt: prompt.into(),
            n,
            temp,
            ..Ask::default()
        }
    }

    #[test]
    fn reads_three_files_in_any_order() {
        let c = tiny();
        let own = Own::open(files(&c, VOCAB)).unwrap();
        let v = own.info();
        assert_eq!(v["files"], "config.json、model.safetensors、vocab.json");
        assert_eq!(v["params"], comma(c.params().total()));
        assert_eq!(v["settings"][0]["name"], "n_layers");
        assert_eq!(v["settings"][0]["value"], "2");
        assert_eq!(v["most"], 12);
        assert_eq!(v["start"], "a");
        assert_eq!(
            v["memory"][0]["value"],
            bytes(c.params().total() * 4),
            "權重照讀進來的 f32 算"
        );
    }

    #[test]
    fn says_why_it_cannot_read() {
        let c = tiny();
        let mut fs = files(&c, VOCAB);
        fs.remove(2);
        let e = Own::open(fs).err().unwrap();
        assert!(e.starts_with("還少設定檔"), "{e}");
        // 設定跟模型不是同一次存的
        let mut fs = files(&c, VOCAB);
        fs[2].file = std::io::Cursor::new(Config { width: 32, ..c }.export().into_bytes());
        let e = Own::open(fs).err().unwrap();
        assert!(e.starts_with("模型檔 model.safetensors 讀不進來："), "{e}");
        assert!(e.ends_with("同一次訓練存的"), "{e}");
        // 詞表個數不對
        let e = Own::open(files(&c, r#"{"kind":"char","tokens":["a"]}"#))
            .err()
            .unwrap();
        assert_eq!(e, "詞表 vocab.json 不能用：詞表有 1 個，設定要 6 個");
        // 選了兩個模型
        let mut fs = files(&c, VOCAB);
        fs.push(Picked {
            name: "b.bin".into(),
            size: 3,
            file: std::io::Cursor::new(vec![1, 2, 3]),
        });
        assert_eq!(
            Own::open(fs).err().unwrap(),
            "選了兩個模型檔（model.safetensors、b.bin），只要一個"
        );
        // 跑不了的設計
        let moe = Config {
            experts: 4,
            top_k: 2,
            ..c
        };
        let mut fs = files(&c, VOCAB);
        fs[2].file = std::io::Cursor::new(moe.export().into_bytes());
        assert_eq!(
            Own::open(fs).err().unwrap(),
            "模型檔 model.safetensors 讀不進來：這個設計用了 MoE，現在還不能跑"
        );
    }

    #[test]
    fn writes_and_shows_each_step() {
        let own = Own::open(files(&tiny(), VOCAB)).unwrap();
        let talk = Mutex::new(Talk::default());
        let stop = AtomicBool::new(false);
        own.generate(ask("ab", 5, 0.), &stop, &talk);
        let t = lock(&talk);
        assert!(!t.running);
        assert_eq!(t.end(), End::Done);
        let v = own.view(&t);
        assert_eq!(v["count"], 5);
        assert_eq!(v["prompt"], "ab");
        assert_eq!(v["made"].as_str().unwrap().chars().count(), 5);
        assert!(v["speed"]["rate"].as_str().unwrap().starts_with("每秒 "));
        assert_eq!(
            v["read"].as_str().unwrap().split('，').next(),
            Some("開頭先讀 1 個 token")
        );
        assert_eq!(v["end"], "寫完 5 個");
        let steps = v["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 5);
        // 溫度 0：選的就是第一名
        for s in steps {
            assert_eq!(s["top"][0]["picked"], true);
            assert_eq!(s["top"][0]["token"], s["token"]);
        }
        let s = own.step(&t, 4);
        assert_eq!(s["pos"], 5);
        assert_eq!(s["before"].as_array().unwrap().len(), 6);
        assert!(s["after"].is_null());
        // 每頭、平均的注意力：前面每個字一格，加起來是 1
        for head in [None, Some(0), Some(3)] {
            let l = own.look(&t, 4, 1, head);
            let cells = l["cells"].as_array().unwrap();
            assert_eq!(cells.len(), 6);
            let sum: f64 = cells.iter().map(|c| c["w"].as_f64().unwrap()).sum();
            assert!((sum - 1.).abs() < 1e-4, "{sum}");
            assert!(l["say"].as_str().unwrap().contains("看最多的是第 "));
        }
        assert!(own.look(&t, 4, 2, None).is_null(), "沒有第 3 層");
        assert!(own.look(&t, 4, 0, Some(4)).is_null(), "沒有第 5 頭");
        assert!(own.step(&t, 5).is_null());
    }

    #[test]
    fn stops_at_the_context_and_when_asked() {
        let own = Own::open(files(&tiny(), VOCAB)).unwrap();
        let talk = Mutex::new(Talk::default());
        let stop = AtomicBool::new(false);
        // 上下文 12：開頭 3 個，最多再寫 10 個（最後寫的那個不用再吃進去）
        own.generate(ask("abc", 100, 0.8), &stop, &talk);
        {
            let t = lock(&talk);
            assert_eq!(t.len(), 10);
            assert_eq!(t.end(), End::Full);
            let after = own.step(&t, 0)["after"].clone();
            let after = after.as_array().expect("有溫度就列抽的機率");
            assert!(!after.is_empty());
            assert!(
                after.iter().all(|c| c["share"].as_f64().unwrap() > 0.),
                "截掉的不列"
            );
        }
        stop.store(true, Ordering::Relaxed);
        own.generate(ask("a", 5, 0.8), &stop, &talk);
        {
            let t = lock(&talk);
            assert_eq!((t.len(), t.end()), (0, End::Stopped));
            assert_eq!(own.view(&t)["end"], "按了停，寫到第 0 個");
        }
        // 吃開頭的時候按停：不用等開頭吃完
        own.generate(ask("abcabcabc", 5, 0.8), &stop, &talk);
        let t = lock(&talk);
        assert_eq!((t.len(), t.end(), t.running), (0, End::Stopped, false));
        assert!(t.tokens.is_empty(), "開頭沒吃完就停了");
    }

    #[test]
    fn bad_prompts_are_explained() {
        let own = Own::open(files(&tiny(), VOCAB)).unwrap();
        let talk = Mutex::new(Talk::default());
        let stop = AtomicBool::new(false);
        for (p, why) in [
            ("", "先打開頭，至少一個字"),
            ("aZ", "「Z」不在詞表裡，換掉它再試"),
            ("a\tb", "「⇥」不在詞表裡，換掉它再試"),
            ("abcabcabcabca", "開頭 13 個字，超過 n_ctx 12，放不下"),
        ] {
            own.generate(ask(p, 3, 0.), &stop, &talk);
            let t = lock(&talk);
            assert_eq!(t.error(), Some(why));
            assert!(!t.running);
        }
    }

    #[test]
    fn same_seed_same_words() {
        let own = Own::open(files(&tiny(), VOCAB)).unwrap();
        let stop = AtomicBool::new(false);
        let made = |seed| {
            let talk = Mutex::new(Talk::default());
            own.generate(
                Ask {
                    seed,
                    ..ask("a", 8, 1.)
                },
                &stop,
                &talk,
            );
            let made = own.view(&lock(&talk))["made"].clone();
            made
        };
        assert_eq!(made(3), made(3));
    }
}
