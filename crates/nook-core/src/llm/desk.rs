//! 設計台：起點、旋鈕、寫在畫面上的字。兩邊的畫面照 [`View`] 畫，不自己算、不自己湊字。
//! 名詞直接寫技術的（d_model、n_kv_heads、FLOPs/token…），旁邊一句短白話。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::deep::{Bound, Cards, Roof, CHINCHILLA};
use super::{
    factors, Config, Fault, Ffn, Ffw, Machine, Norm, Params, Pos, Speed, Train, MAC, PHONE,
    TOKENS_PER_PARAM,
};

const LAYERS: [u32; 19] = [
    1, 2, 3, 4, 5, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 40, 48, 64, 80,
];
const WIDTHS: [u32; 22] = [
    16, 32, 48, 64, 96, 128, 192, 256, 288, 384, 512, 640, 768, 1024, 1280, 1536, 2048, 3072, 4096,
    5120, 6144, 8192,
];
pub(super) const HEADS: [u32; 13] = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 128];
const CONTEXTS: [u32; 12] = [
    64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536, 131_072,
];
const VOCABS: [(u32, &str); 8] = [
    (65, "英文字母"),
    (256, "位元組"),
    (512, "迷你"),
    (4096, ""),
    (8192, ""),
    (32000, "Llama 2"),
    (50257, "GPT-2"),
    (128_256, "Llama 3"),
];
const POSES: [Pos; 4] = [Pos::Rope, Pos::Learned, Pos::Alibi, Pos::None];
const FFNS: [Ffn; 3] = [Ffn::SwiGlu, Ffn::Gelu, Ffn::Relu2];
/// 前饋寬度：自動，再來是寬度的 1 到 8 倍
const FFWS: [Ffw; 10] = [
    Ffw::Auto,
    Ffw::Halves(2),
    Ffw::Halves(3),
    Ffw::Halves(4),
    Ffw::Halves(5),
    Ffw::Halves(6),
    Ffw::Halves(7),
    Ffw::Halves(8),
    Ffw::Halves(12),
    Ffw::Halves(16),
];
const BITS: [u32; 4] = [32, 16, 8, 4];
const KV_BITS: [u32; 3] = [16, 8, 4];
const EXPERTS: [u32; 10] = [1, 2, 4, 8, 16, 32, 64, 128, 160, 256];
/// 讀檔時專家數、共享專家數最多多少（比旋鈕寬，再大參數乘起來會溢位）
const EXPERTS_MAX: u32 = 4096;
const SHARED_MAX: u32 = 64;
/// 錯誤訊息裡不認得的鍵名最多寫幾個字
const KEY_SHOWN: usize = 32;
const TOP_KS: [u32; 6] = [1, 2, 3, 4, 6, 8];
const SHARED: [u32; 3] = [0, 1, 2];
/// MLA 潛在維度是 d_h 的幾倍；DeepSeek-V2 是 4
const MLAS: [u32; 5] = [0, 1, 2, 4, 8];
const WINDOWS: [u32; 8] = [0, 128, 256, 512, 1024, 2048, 4096, 8192];
const EVERY: [u32; 4] = [0, 2, 4, 6];
const NORMS: [Norm; 3] = [Norm::Rms, Norm::Layer, Norm::Plain];
/// 訓練幾百萬個 token；0 是照 Chinchilla
const MTOKENS: [u32; 9] = [
    0, 100, 1000, 10_000, 100_000, 300_000, 1_000_000, 2_000_000, 15_000_000,
];
const MICROS: [u32; 6] = [1, 2, 4, 8, 16, 32];
const GPUS: [u32; 11] = [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024];
const GPU_MEMS: [u32; 9] = [16, 24, 32, 40, 48, 80, 96, 141, 192];
const TPS: [u32; 4] = [1, 2, 4, 8];
const PPS: [u32; 7] = [1, 2, 4, 8, 16, 32, 64];
const ZEROS: [u32; 4] = [0, 1, 2, 3];

/// 一個起點
pub struct Preset {
    pub key: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    pub config: Config,
}

/// 小的到大的
pub const PRESETS: [Preset; 7] = [
    Preset {
        key: "letters",
        name: "小字母模型",
        note: "只認得 65 個字元，小到放得進一顆教學晶片。原本的前饋用 ReLU，參數一樣多",
        config: Config {
            layers: 4,
            width: 16,
            heads: 2,
            kv: 2,
            pos: Pos::Alibi,
            ffn: Ffn::Gelu,
            context: 128,
            vocab: 65,
            norm: Norm::Plain,
            ..BASE
        },
    },
    Preset {
        key: "teller",
        name: "迷你說書人",
        note: "只讀過小朋友的故事，已經寫得出短句",
        config: Config {
            layers: 5,
            width: 64,
            heads: 8,
            kv: 4,
            vocab: 512,
            ..BASE
        },
    },
    Preset {
        key: "base",
        name: "Llama 風小模型",
        note: "跟 Llama 同一種零件，縮到自己的電腦訓練得動；拿它當比較的基準",
        config: BASE,
    },
    Preset {
        key: "gpt2",
        name: "GPT-2 small",
        note: "2019 年的 GPT-2 裡最小的一個：LayerNorm、每個矩陣都帶偏移",
        config: Config {
            layers: 12,
            width: 768,
            heads: 12,
            kv: 12,
            pos: Pos::Learned,
            ffn: Ffn::Gelu,
            context: 1024,
            vocab: 50257,
            norm: Norm::Layer,
            bias: true,
            ..BASE
        },
    },
    Preset {
        key: "llama2",
        name: "Llama 2 7B",
        note: "MHA：每個頭自己一份 KV，上下文一長就很吃記憶體",
        config: LLAMA2,
    },
    Preset {
        key: "llama3",
        name: "Llama 3 8B",
        note: "GQA：4 個頭共用一份 KV，詞表是 Llama 2 的四倍",
        config: Config {
            kv: 8,
            ffw: Ffw::Halves(7),
            context: 8192,
            vocab: 128_256,
            ..LLAMA2
        },
    },
    Preset {
        key: "mixtral",
        name: "Mixtral 8x7B",
        note: "MoE：8 個專家每個 token 選 2 個，總參數大，每個 token 只算其中一部分",
        config: Config {
            kv: 8,
            ffw: Ffw::Halves(7),
            context: 32768,
            experts: 8,
            top_k: 2,
            train: Train {
                gpus: 64,
                tp: 8,
                zero: 3,
                ..BIG
            },
            ..LLAMA2
        },
    },
];

/// 小模型：一張 16 GB 的卡
const SMALL: Train = Train {
    mtokens: 0,
    micro: 8,
    gpus: 1,
    gpu_mem: 16,
    tp: 1,
    pp: 1,
    zero: 0,
};
/// 70 億以上：8 張 80 GB，張量平行 2、ZeRO-1
const BIG: Train = Train {
    micro: 1,
    gpus: 8,
    gpu_mem: 80,
    tp: 2,
    zero: 1,
    ..SMALL
};

const BASE: Config = Config {
    layers: 6,
    width: 288,
    heads: 6,
    kv: 6,
    pos: Pos::Rope,
    ffn: Ffn::SwiGlu,
    ffw: Ffw::Auto,
    context: 512,
    vocab: 4096,
    tie: true,
    bits: 16,
    kv_bits: 16,
    norm: Norm::Rms,
    post: false,
    qk_norm: false,
    bias: false,
    experts: 1,
    top_k: 1,
    shared: 0,
    mla: 0,
    window: 0,
    every: 0,
    train: SMALL,
};
const LLAMA2: Config = Config {
    layers: 32,
    width: 4096,
    heads: 32,
    kv: 32,
    context: 4096,
    vocab: 32000,
    tie: false,
    train: BIG,
    ..BASE
};

/// 一開始停在比較的基準
const START: usize = 2;

/// 預設收起來的幾組旋鈕
pub const FOLDED: [&str; 2] = ["進階架構", "訓練和多卡"];

/// 旋鈕怎麼畫
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// 拉桿：選項有大小順序
    Slide,
    /// 一排按鈕，只有幾個
    Pick,
    /// 下拉選單
    Menu,
    /// 開關：選項是關、開
    Switch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dial {
    Layers,
    Width,
    Heads,
    Kv,
    Pos,
    Ffn,
    Ffw,
    Context,
    Vocab,
    Tie,
    Bits,
    KvBits,
    Experts,
    TopK,
    Shared,
    Mla,
    Window,
    Every,
    Norm,
    Post,
    QkNorm,
    Bias,
    Tokens,
    Micro,
    Gpus,
    GpuMem,
    Tp,
    Pp,
    Zero,
}

const DIALS: [Dial; 29] = [
    Dial::Layers,
    Dial::Width,
    Dial::Heads,
    Dial::Kv,
    Dial::Pos,
    Dial::Ffn,
    Dial::Ffw,
    Dial::Context,
    Dial::Vocab,
    Dial::Tie,
    Dial::Bits,
    Dial::KvBits,
    Dial::Experts,
    Dial::TopK,
    Dial::Shared,
    Dial::Mla,
    Dial::Window,
    Dial::Every,
    Dial::Norm,
    Dial::Post,
    Dial::QkNorm,
    Dial::Bias,
    Dial::Tokens,
    Dial::Micro,
    Dial::Gpus,
    Dial::GpuMem,
    Dial::Tp,
    Dial::Pp,
    Dial::Zero,
];

impl Dial {
    /// 技術名詞
    fn name(self) -> &'static str {
        match self {
            Dial::Layers => "n_layers",
            Dial::Width => "d_model",
            Dial::Heads => "n_heads",
            Dial::Kv => "n_kv_heads",
            Dial::Pos => "位置編碼",
            Dial::Ffn => "FFN 激活",
            Dial::Ffw => "d_ff",
            Dial::Context => "n_ctx",
            Dial::Vocab => "vocab_size",
            Dial::Tie => "tie_embeddings",
            Dial::Bits => "weight_bits",
            Dial::KvBits => "kv_bits",
            Dial::Experts => "n_experts",
            Dial::TopK => "top_k",
            Dial::Shared => "n_shared",
            Dial::Mla => "MLA d_c",
            Dial::Window => "window",
            Dial::Every => "global_every",
            Dial::Norm => "norm",
            Dial::Post => "Pre／Post-LN",
            Dial::QkNorm => "qk_norm",
            Dial::Bias => "bias",
            Dial::Tokens => "D",
            Dial::Micro => "micro_batch",
            Dial::Gpus => "n_gpus",
            Dial::GpuMem => "gpu_mem",
            Dial::Tp => "TP",
            Dial::Pp => "PP",
            Dial::Zero => "ZeRO",
        }
    }

    /// 旁邊那句白話
    fn plain(self) -> &'static str {
        match self {
            Dial::Layers => "層數",
            Dial::Width => "寬度",
            Dial::Heads => "注意力頭數",
            Dial::Kv => "KV 頭數",
            Dial::Pos => "字的順序",
            Dial::Ffn => "前饋種類",
            Dial::Ffw => "前饋寬度",
            Dial::Context => "上下文長度",
            Dial::Vocab => "詞表",
            Dial::Tie => "輸入輸出共用詞表",
            Dial::Bits => "權重精度",
            Dial::KvBits => "KV 快取精度",
            Dial::Experts => "MoE 專家數",
            Dial::TopK => "每 token 用幾個",
            Dial::Shared => "共享專家",
            Dial::Mla => "潛在注意力",
            Dial::Window => "滑動窗長",
            Dial::Every => "幾層一層長窗",
            Dial::Norm => "正規化",
            Dial::Post => "正規化放哪",
            Dial::QkNorm => "Q、K 先正規化",
            Dial::Bias => "線性層偏移",
            Dial::Tokens => "訓練 token 數",
            Dial::Micro => "每卡一次幾段",
            Dial::Gpus => "卡數",
            Dial::GpuMem => "每卡記憶體",
            Dial::Tp => "張量平行",
            Dial::Pp => "管線平行",
            Dial::Zero => "切優化器狀態",
        }
    }

    fn group(self) -> &'static str {
        use Dial::*;
        match self {
            Layers | Width | Heads | Kv => "大小",
            Pos | Ffn | Ffw => "零件",
            Context | Vocab | Tie | Bits | KvBits => "讀和存",
            Tokens | Micro | Gpus | GpuMem | Tp | Pp | Zero => FOLDED[1],
            _ => FOLDED[0],
        }
    }

    fn kind(self) -> Kind {
        use Dial::*;
        match self {
            Layers | Width | Heads | Kv | Context | Experts | TopK | Micro | Gpus | Pp => {
                Kind::Slide
            }
            Pos | Ffn | Bits | KvBits | Shared | Norm | Post | Tp | Zero => Kind::Pick,
            Ffw | Vocab | Mla | Window | Every | Tokens | GpuMem => Kind::Menu,
            Tie | QkNorm | Bias => Kind::Switch,
        }
    }

    /// 這個旋鈕是什麼
    fn why(self) -> &'static str {
        match self {
            Dial::Layers => "同一種 Transformer 方塊疊幾次。每多一層，參數、KV、FLOPs 都多一份",
            Dial::Width => "每個 token 用幾個數表示。不算詞表，參數約是 12 × n_layers × d_model²",
            Dial::Heads => "注意力分成幾個頭，各看各的。每頭寬 d_h = d_model ÷ n_heads，總參數不變",
            Dial::Kv => "K、V 幾個頭一份：等於 n_heads 是 MHA，1 是 MQA，中間是 GQA。KV 快取跟它成正比",
            Dial::Pos => "怎麼讓模型知道字的順序。只有「學的」要另外存 n_ctx × d_model 個參數",
            Dial::Ffn => "前饋的激活函數。SwiGLU 多一個閘門，三個矩陣；GELU、ReLU² 兩個",
            Dial::Ffw => "前饋中間那層多寬（MoE 時是每個專家）。自動：GELU、ReLU² 4 倍，SwiGLU 約 8/3 倍再湊整",
            Dial::Context => "一次最多看幾個 token。KV、注意力運算、訓練的中間結果都跟它成正比",
            Dial::Vocab => "認得幾種 token。嵌入和輸出層各是 vocab_size × d_model",
            Dial::Tie => "輸入的嵌入和輸出層共用一張表，省 vocab_size × d_model 個參數",
            Dial::Bits => "權重每個數用幾位元存。只影響檔案大小和讀記憶體，參數量不變",
            Dial::KvBits => "KV 快取每個數幾位元。8、4 位元還要存縮放用的數，這裡沒算",
            Dial::Experts => "MoE：前饋換成好幾個專家，路由替每個 token 挑幾個。1 就是一般的 dense",
            Dial::TopK => "每個 token 送去幾個專家。FLOPs 和讀記憶體只算選到的",
            Dial::Shared => "每個 token 一定會用到、不經過路由的專家（DeepSeek 的做法）",
            Dial::Mla => "MLA（DeepSeek-V2）：K、V 壓成 d_c 維的潛在向量來存，用的時候再展開。KV 只存 d_c + d_r",
            Dial::Window => "滑動窗：短窗層只看最近 window 個 token，KV 和注意力運算都封頂（Mistral、Gemma）",
            Dial::Every => "每幾層留一層看整個上下文，最後一層一定是長窗。全部短窗是 Mistral 7B 的做法",
            Dial::Norm => "RMSNorm 每格一個縮放；LayerNorm 多一個偏移，參數兩倍；無參數是只正規化不學",
            Dial::Post => "Pre-LN 放在每塊前面、最後再一個；Post-LN 放在殘差加完後，深的時候要暖身，否則容易發散",
            Dial::QkNorm => "算 QKᵀ 前，Q、K 先各自正規化（Qwen3、OLMo 2），分數不會爆大。每層多 2 × d_h",
            Dial::Bias => "每個線性層都帶偏移（GPT-2 那種）。現在的模型多半拿掉",
            Dial::Tokens => "這次訓練幾個 token。只影響總運算和縮放定律估的 loss",
            Dial::Micro => "每張卡一次放幾段，每段 n_ctx 個 token。中間結果跟它成正比",
            Dial::Gpus => "總共幾張卡。資料平行的份數 DP = n_gpus ÷ (TP × PP)",
            Dial::GpuMem => "每張卡有多少記憶體",
            Dial::Tp => "張量平行（Megatron）：每個矩陣切給幾張卡，權重和中間結果都除以 TP，每層都要通訊",
            Dial::Pp => "管線平行：層切成幾段給不同卡，權重除以 PP；1F1B 排法下第一段的中間結果還是 L 層那麼多",
            Dial::Zero => "ZeRO：資料平行的卡之間切開存。1 切優化器，2 再切梯度，3 連權重都切",
        }
    }

    /// 數字類的旋鈕：能選的值（現在的不在裡面就插進去）和現在的值
    fn numbers(self, c: &Config) -> Option<(Vec<u32>, u32)> {
        let t = &c.train;
        let (mut all, now) = match self {
            Dial::Layers => (LAYERS.to_vec(), c.layers),
            Dial::Width => (WIDTHS.to_vec(), c.width),
            Dial::Heads => (HEADS.to_vec(), c.heads),
            Dial::Kv => (factors(c.heads).collect(), c.kv),
            Dial::Context => (CONTEXTS.to_vec(), c.context),
            Dial::Vocab => (VOCABS.map(|v| v.0).to_vec(), c.vocab),
            Dial::Bits => (BITS.to_vec(), c.bits),
            Dial::KvBits => (KV_BITS.to_vec(), c.kv_bits),
            Dial::Experts => (EXPERTS.to_vec(), c.experts),
            Dial::TopK => (keep(&TOP_KS, |k| k <= c.experts), c.top_k),
            Dial::Shared => (SHARED.to_vec(), c.shared),
            Dial::Mla => (MLAS.to_vec(), c.mla),
            Dial::Window => (WINDOWS.to_vec(), c.window),
            Dial::Every => (EVERY.to_vec(), c.every),
            Dial::Tokens => (MTOKENS.to_vec(), t.mtokens),
            Dial::Micro => (MICROS.to_vec(), t.micro),
            Dial::Gpus => (GPUS.to_vec(), t.gpus),
            Dial::GpuMem => (GPU_MEMS.to_vec(), t.gpu_mem),
            Dial::Tp => (keep(&TPS, |n| n * t.pp.max(1) <= t.gpus), t.tp),
            Dial::Pp => (
                keep(&PPS, |n| n * t.tp.max(1) <= t.gpus && n <= c.layers),
                t.pp,
            ),
            Dial::Zero => (ZEROS.to_vec(), t.zero),
            _ => return None,
        };
        if !all.contains(&now) {
            all.push(now);
            all.sort_unstable();
        }
        Some((all, now))
    }

    /// 選項和現在選到第幾個
    fn options(self, c: &Config) -> (Vec<String>, usize) {
        if let Some((all, now)) = self.numbers(c) {
            let at = all.iter().position(|n| *n == now).unwrap_or(0);
            return (all.into_iter().map(|n| self.number(n, c)).collect(), at);
        }
        fn pick<T: PartialEq + Copy>(
            all: &[T],
            now: T,
            say: impl Fn(T) -> String,
        ) -> (Vec<String>, usize) {
            let at = all.iter().position(|x| *x == now).unwrap_or(0);
            (all.iter().map(|x| say(*x)).collect(), at)
        }
        let off_on = |on: bool| if on { "開" } else { "關" }.to_string();
        match self {
            Dial::Pos => pick(&POSES, c.pos, |p| pos_name(p).into()),
            Dial::Ffn => pick(&FFNS, c.ffn, |f| ffn_name(f).into()),
            Dial::Ffw => pick(&FFWS, c.ffw, |w| {
                let f = Config { ffw: w, ..*c }.ffn_width();
                format!("{} · {}", ffw_name(w), comma(f))
            }),
            Dial::Norm => pick(&NORMS, c.norm, |n| norm_name(n).into()),
            Dial::Post => pick(&[false, true], c.post, |p| {
                if p { "Post-LN" } else { "Pre-LN" }.into()
            }),
            Dial::QkNorm => pick(&[false, true], c.qk_norm, off_on),
            Dial::Bias => pick(&[false, true], c.bias, off_on),
            _ => pick(&[false, true], c.tie, |t| on_off(t).into()),
        }
    }

    fn number(self, n: u32, c: &Config) -> String {
        match self {
            Dial::Vocab => match VOCABS.iter().find(|v| v.0 == n) {
                Some((_, name)) if !name.is_empty() => format!("{} · {name}", comma(n.into())),
                _ => comma(n.into()),
            },
            Dial::Bits | Dial::KvBits => format!("{n} 位元"),
            Dial::Mla if n == 0 => "關".into(),
            Dial::Mla => format!("{n} × d_h · {}", comma(u128::from(n) * c.head())),
            Dial::Window if n == 0 => "關".into(),
            Dial::Every if n == 0 => "全部短窗".into(),
            Dial::Every => format!("每 {n} 層"),
            Dial::Tokens if n == 0 => "20 × N（Chinchilla）".into(),
            Dial::Tokens => count(u128::from(n) * 1_000_000),
            Dial::GpuMem => format!("{n} GB"),
            Dial::Zero if n == 0 => "不用".into(),
            _ => comma(n.into()),
        }
    }

    /// 改了哪幾個那一行用的短字
    fn short(self, c: &Config) -> String {
        match self {
            Dial::Ffw => ffw_name(c.ffw),
            Dial::Vocab => comma(c.vocab.into()),
            Dial::Mla if c.mla > 0 => format!("{} × d_h", c.mla),
            Dial::Tokens if c.train.mtokens == 0 => "20 × N".into(),
            _ => {
                let (all, at) = self.options(c);
                all[at].clone()
            }
        }
    }

    /// 選第 i 個；超出範圍的不動
    fn set(self, c: &mut Config, i: usize) {
        if let Some((all, _)) = self.numbers(c) {
            let Some(n) = all.get(i).copied() else { return };
            let t = &mut c.train;
            match self {
                Dial::Layers => {
                    c.layers = n;
                    while t.pp > n.max(1) {
                        t.pp /= 2;
                    }
                }
                Dial::Width => c.width = n,
                Dial::Heads => {
                    // 本來每頭自己一份的，跟著一起變；有共用的照原本的份數
                    if c.kv == c.heads {
                        c.kv = n;
                    }
                    c.heads = n;
                }
                Dial::Kv => c.kv = n,
                Dial::Context => c.context = n,
                Dial::Vocab => c.vocab = n,
                Dial::Bits => c.bits = n,
                Dial::KvBits => c.kv_bits = n,
                Dial::Experts => {
                    c.experts = n;
                    c.top_k = c.top_k.min(n);
                }
                Dial::TopK => c.top_k = n,
                Dial::Shared => c.shared = n,
                Dial::Mla => c.mla = n,
                Dial::Window => c.window = n,
                Dial::Every => c.every = n,
                Dial::Tokens => t.mtokens = n,
                Dial::Micro => t.micro = n,
                Dial::Gpus => {
                    t.gpus = n;
                    // TP × PP 不能比卡多：先少切管線，再少切張量
                    while t.tp * t.pp > n.max(1) {
                        if t.pp > 1 {
                            t.pp /= 2;
                        } else {
                            t.tp /= 2;
                        }
                    }
                }
                Dial::GpuMem => t.gpu_mem = n,
                Dial::Tp => t.tp = n,
                Dial::Pp => t.pp = n,
                _ => t.zero = n,
            }
            return;
        }
        match self {
            Dial::Pos => c.pos = POSES.get(i).copied().unwrap_or(c.pos),
            Dial::Ffn => c.ffn = FFNS.get(i).copied().unwrap_or(c.ffn),
            Dial::Ffw => c.ffw = FFWS.get(i).copied().unwrap_or(c.ffw),
            Dial::Norm => c.norm = NORMS.get(i).copied().unwrap_or(c.norm),
            Dial::Post if i < 2 => c.post = i == 1,
            Dial::QkNorm if i < 2 => c.qk_norm = i == 1,
            Dial::Bias if i < 2 => c.bias = i == 1,
            Dial::Tie if i < 2 => c.tie = i == 1,
            _ => {}
        }
    }

    /// 現在這樣是什麼意思，跟在旋鈕下面
    fn hint(self, c: &Config) -> String {
        let n = |n: u128| comma(n);
        let t = &c.train;
        match self {
            Dial::Heads => format!(
                "d_h = {}",
                short(f64::from(c.width) / f64::from(c.heads.max(1)))
            ),
            Dial::Kv if c.mla > 0 => "MLA 開著：K、V 改存潛在向量，這格用不到".into(),
            Dial::Kv if c.heads.is_multiple_of(c.kv.max(1)) => share(c),
            Dial::Kv => format!("{} 個頭分不成 {} 份", c.heads, c.kv),
            Dial::Pos => match c.pos {
                Pos::Rope => "照位置把數字轉一個角度".into(),
                Pos::Learned => "每個位置學一排數字".into(),
                Pos::Alibi => "離得越遠，注意力分數扣越多".into(),
                Pos::None => "NoPE：不另外告訴它順序".into(),
            },
            Dial::Experts if c.experts <= 1 => "dense：沒有 MoE".into(),
            Dial::Experts => format!(
                "總參數 {}，每 token 用 {}",
                big(c.params().total()),
                big(c.per_token())
            ),
            Dial::TopK if c.experts <= 1 => "dense 只有一個".into(),
            Dial::Shared if c.experts <= 1 && c.shared > 0 => {
                "dense 時共享專家等於把前饋加寬".into()
            }
            Dial::Mla if c.mla > 0 => format!(
                "每層每 token 存 d_c + d_r = {} 個數（MHA 是 {}）",
                n(c.kv_elems()),
                n(2 * u128::from(c.heads) * c.head())
            ),
            Dial::Window if c.window > 0 => {
                format!("短窗層只記最近 {} 個 token", n(c.window.into()))
            }
            Dial::Every if c.window == 0 => "滑動窗關著，用不到".into(),
            Dial::Every => {
                let g = c.globals();
                format!("{g} 層長窗、{} 層短窗", u128::from(c.layers) - g)
            }
            Dial::Tokens => format!(
                "D ÷ N = {}",
                short(c.tokens() as f64 / c.params().total().max(1) as f64)
            ),
            Dial::Tp if !c.heads.is_multiple_of(t.tp.max(1)) => {
                format!("n_heads {} 分不平給 {} 張卡", c.heads, t.tp)
            }
            Dial::Tp => format!("DP = {}", c.cards().dp),
            Dial::Pp if !c.layers.is_multiple_of(t.pp.max(1)) => "每段的層數不一樣多".into(),
            Dial::Zero if c.cards().dp <= 1 => "資料平行只有一份，ZeRO 切不了".into(),
            _ => String::new(),
        }
    }
}

/// 照條件留下來；一個都沒有時留第一個
fn keep(all: &[u32], ok: impl Fn(u32) -> bool) -> Vec<u32> {
    let out: Vec<u32> = all.iter().copied().filter(|n| ok(*n)).collect();
    if out.is_empty() {
        all[..1].to_vec()
    } else {
        out
    }
}

fn share(c: &Config) -> String {
    match c.heads / c.kv.max(1) {
        0 | 1 => "MHA：每個頭自己一份".into(),
        n if c.kv == 1 => format!("MQA：{n} 個頭共用一份"),
        n => format!("GQA：每 {n} 個頭共用一份"),
    }
}

fn pos_name(p: Pos) -> &'static str {
    match p {
        Pos::Learned => "學的",
        Pos::Rope => "RoPE",
        Pos::Alibi => "ALiBi",
        Pos::None => "不加",
    }
}

fn ffn_name(f: Ffn) -> &'static str {
    match f {
        Ffn::Gelu => "GELU",
        Ffn::SwiGlu => "SwiGLU",
        Ffn::Relu2 => "ReLU²",
    }
}

fn norm_name(n: Norm) -> &'static str {
    match n {
        Norm::Rms => "RMSNorm",
        Norm::Layer => "LayerNorm",
        Norm::Plain => "無參數",
    }
}

fn ffw_name(w: Ffw) -> String {
    match w {
        Ffw::Auto => "自動".into(),
        Ffw::Halves(n) => format!("{} 倍", f64::from(n) / 2.),
    }
}

fn on_off(on: bool) -> &'static str {
    if on {
        "共用"
    } else {
        "各一張"
    }
}

/// 讀進來的模型的一項設定，名詞跟設計台的旋鈕一樣
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Setting {
    pub name: &'static str,
    pub plain: &'static str,
    pub value: String,
}

/// 跑自己的模型時列的設定：跑得動的那幾項。MoE、MLA、滑動窗這些跑不了的讀檔時就擋了，一定是關的；
/// 權重精度、KV 精度、訓練那幾項跟往前算無關，不列
pub fn settings(c: &Config) -> Vec<Setting> {
    use Dial::*;
    [
        Layers, Width, Heads, Kv, Pos, Ffn, Ffw, Context, Vocab, Tie, Norm, Bias,
    ]
    .into_iter()
    .map(|d| Setting {
        name: d.name(),
        plain: d.plain(),
        value: if d == Vocab {
            comma(c.vocab.into())
        } else {
            let (all, at) = d.options(c);
            all[at].clone()
        },
    })
    .collect()
}

/// 畫面上的一個旋鈕
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Knob {
    /// 技術名詞
    pub name: &'static str,
    /// 旁邊的白話
    pub plain: &'static str,
    pub group: &'static str,
    pub why: &'static str,
    pub kind: Kind,
    pub options: Vec<String>,
    pub at: usize,
    /// 現在的值代表什麼；沒有就是空的
    pub hint: String,
    /// 改過的才有：起點是多少
    pub was: Option<String>,
}

/// 參數的一部分
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part {
    pub name: &'static str,
    pub plain: &'static str,
    /// 佔總參數的幾分之幾
    pub share: f64,
    pub value: String,
    pub percent: String,
    pub formula: String,
    pub sub: String,
}

/// 一個算出來的數字，點開看得到式子
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Fact {
    pub key: &'static str,
    pub name: String,
    pub plain: String,
    pub value: String,
    /// 假設、前提
    pub note: String,
    pub formula: String,
    /// 代進去的數
    pub sub: String,
    /// 跟起點比；沒改過、比不了的是空的
    pub versus: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Group {
    pub name: &'static str,
    pub facts: Vec<Fact>,
}

/// FLOPs 拆開的一塊
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FlopRow {
    pub key: &'static str,
    pub name: String,
    pub plain: &'static str,
    /// 佔每 token 的幾分之幾
    pub share: f64,
    pub percent: String,
    /// 寫一個 token（上下文寫滿時）
    pub token: String,
    /// 一次讀進整個上下文
    pub whole: String,
    pub formula: String,
    pub sub: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Flops {
    pub rows: Vec<FlopRow>,
    pub token: String,
    pub whole: String,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CmpRow {
    pub name: &'static str,
    pub a: String,
    pub b: String,
    /// B 比 A
    pub versus: String,
}

/// 並排比：釘住的 A 跟現在的 B
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Compare {
    pub a: String,
    pub b: String,
    pub rows: Vec<CmpRow>,
    /// 旋鈕哪裡不一樣
    pub diffs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    pub name: &'static str,
    pub from: String,
    pub to: String,
}

/// 這樣設不行：原因、一鍵改成什麼
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Bad {
    pub why: String,
    pub fix: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Start {
    pub name: &'static str,
    pub note: &'static str,
    pub size: String,
}

/// 整個畫面。設定不合理時，數字是上一份合理的
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    pub starts: Vec<Start>,
    pub start: usize,
    pub knobs: Vec<Knob>,
    /// 預設收起的幾組旋鈕
    pub folded: Vec<&'static str>,
    pub bad: Option<Bad>,
    pub total: Fact,
    pub parts: Vec<Part>,
    pub flops: Flops,
    pub groups: Vec<Group>,
    pub changes: Vec<Change>,
    /// 起點下面那句：它是什麼，改過就寫改了哪些
    pub line: String,
    /// 換到什麼、賠掉什麼；沒改過兩個都空
    pub gain: Vec<String>,
    pub cost: Vec<String>,
    /// 有釘住一份才有
    pub compare: Option<Compare>,
}

/// 現在設計到哪
#[derive(Clone, Debug, PartialEq)]
pub struct Desk {
    start: usize,
    now: Config,
    /// 上一份合理的：設定不行時照它畫，數字不會跳走
    good: Config,
    /// 釘住拿來並排比的：名字、設定。只在記憶體裡
    pin: Option<(String, Config)>,
    /// 學習路上次擺的那一站的起點（[`Desk::enter`]）；換起點、回到起點就清掉
    entered: Option<Config>,
}

fn desk_path(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("llm").join("desk.json")
}

impl Default for Desk {
    fn default() -> Self {
        let c = PRESETS[START].config;
        Self {
            start: START,
            now: c,
            good: c,
            pin: None,
            entered: None,
        }
    }
}

impl Desk {
    /// 換一個起點，旋鈕全部照它
    pub fn begin(&mut self, i: usize) {
        if let Some(p) = PRESETS.get(i) {
            (self.start, self.now, self.good) = (i, p.config, p.config);
            self.entered = None;
        }
    }

    /// 照匯出的 nook-llm 設定擺好（學習路每站的起點，#1195）：就是哪個起點就換到那個起點；
    /// 不是的話起點不動、旋鈕照它，看得出跟起點差在哪。讀不懂的不動，回原因
    pub fn open(&mut self, v: &Value) -> Result<(), String> {
        let c = Config::import(v)?;
        // 多卡那幾項沒匯出，比匯出來的那份
        let same = c.export();
        match PRESETS.iter().position(|p| p.config.export() == same) {
            Some(i) => self.begin(i),
            None => (self.now, self.good) = (c, c),
        }
        Ok(())
    }

    /// 進學習路的一站：擺成那站的起點；再進同一站（中間沒換起點）留著撥過的
    pub fn enter(&mut self, v: &Value) -> Result<(), String> {
        let c = Config::import(v)?;
        if self.entered != Some(c) {
            self.open(v)?;
            self.entered = Some(c);
        }
        Ok(())
    }

    /// 回到現在這個起點
    pub fn reset(&mut self) {
        self.begin(self.start);
    }

    /// 第 k 個旋鈕選第 i 個；有變才回 true
    pub fn set(&mut self, k: usize, i: usize) -> bool {
        let old = self.now;
        if let Some(d) = DIALS.get(k) {
            d.set(&mut self.now, i);
        }
        self.keep();
        self.now != old
    }

    /// 照建議改成可以用的
    pub fn fix(&mut self) {
        self.now = self.now.fixed();
        self.keep();
    }

    /// 把現在這份釘住，之後撥的跟它並排比
    pub fn pin(&mut self) {
        let mut name = PRESETS[self.start].name.to_string();
        if self.good != self.base() {
            name += "（改過）";
        }
        self.pin = Some((name, self.good));
    }

    pub fn unpin(&mut self) {
        self.pin = None;
    }

    pub fn pinned(&self) -> bool {
        self.pin.is_some()
    }

    fn keep(&mut self) {
        if self.now.check().is_ok() {
            self.good = self.now;
        }
    }

    pub fn changed(&self) -> bool {
        self.now != self.base()
    }

    fn base(&self) -> Config {
        PRESETS[self.start].config
    }

    /// 「瓶頸」那張屋頂線圖畫的：M5 Max 上，畫面現在這份設定
    pub fn roof(&self) -> (Machine, Roof) {
        (MAC, self.good.roof(MAC))
    }

    /// 給訓練用的設定，見 [`Config::export`]
    pub fn export(&self) -> String {
        self.good.export()
    }

    /// 旋鈕現在擺的這份；設定不能用（畫面照上一份可以用的畫）是 None
    pub fn current(&self) -> Option<Config> {
        self.now.check().is_ok().then_some(self.now)
    }

    /// 撥到哪記在這台：關掉 App 再開還是同一個起點、同一份旋鈕（`<eda 資料夾>/llm/desk.json`，登出跟晶片的下載一起刪）。
    /// 整份記，不走匯出的格式（那份沒有多卡的幾項）；存不了就算了
    pub fn store(&self, dir: &std::path::Path) {
        let p = desk_path(dir);
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let v = json!({
            "start": PRESETS[self.start].key,
            "now": self.now,
            "good": self.good,
            "entered": self.entered,
        });
        let _ = std::fs::write(p, v.to_string());
    }

    /// 上次記的；沒記過、讀不懂就是一開始那樣
    pub fn stored(dir: &std::path::Path) -> Desk {
        let mut d = Desk::default();
        let Some(v) = std::fs::read(desk_path(dir))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            return d;
        };
        let key = v.get("start").and_then(Value::as_str);
        if let Some(i) = PRESETS.iter().position(|p| Some(p.key) == key) {
            d.begin(i);
        }
        let read = |k: &str| v.get(k).and_then(|c| Config::deserialize(c).ok());
        if let (Some(now), Some(good)) = (read("now"), read("good")) {
            if good.check().is_ok() {
                (d.now, d.good) = (now, good);
                d.entered = read("entered");
            }
        }
        d
    }

    fn bad(&self) -> Option<Bad> {
        let c = &self.now;
        let why = match c.check().err()? {
            Fault::Zero => "每一項都要大於 0".to_string(),
            Fault::Split => format!(
                "d_model {} 不能被 {} 個頭整除，每頭分不到一樣多",
                comma(c.width.into()),
                c.heads
            ),
            Fault::Kv => format!(
                "n_kv_heads {} 不是 n_heads {} 的因數，{} 個頭沒辦法平分",
                c.kv, c.heads, c.heads
            ),
            Fault::Odd if c.mla > 0 => format!(
                "MLA 的 RoPE 轉每頭的一半，{} 格是單數，湊不成對",
                c.rope_dim()
            ),
            Fault::Odd => format!(
                "RoPE 把每頭的數字兩個兩個一組轉，d_h {} 是單數，湊不成對",
                c.head()
            ),
            Fault::TopK => format!("top_k {} 比專家數 {} 還多", c.top_k, c.experts),
        };
        let good = c.fixed();
        let to: Vec<String> = (DIALS.iter())
            .filter(|d| d.short(c) != d.short(&good))
            .map(|d| format!("{} {}", d.name(), d.short(&good)))
            .collect();
        Some(Bad {
            why: why + "。數字先留在上一份可以用的",
            fix: format!("改成 {}", to.join("、")),
        })
    }

    pub fn view(&self) -> View {
        let (c, base) = (&self.good, self.base());
        let changed = self.changed();
        let mut total = total(c);
        if changed {
            let (now, was) = (c.params().total() as f64, base.params().total() as f64);
            total.versus = beside(ratio(now, was));
            total.note = format!("{}，{}", total.note, total.versus);
        }
        let groups = groups(c, changed.then_some(&base));
        let (gain, cost) = trade(c, &base);
        let changes: Vec<Change> = (DIALS.iter())
            .map(|d| (d.name(), d.short(&base), d.short(&self.now)))
            .filter(|(_, a, b)| a != b)
            .map(|(name, from, to)| Change { name, from, to })
            .collect();
        let line = if changes.is_empty() {
            let p = &PRESETS[self.start];
            format!(
                "{}個參數。{}。",
                big_unit(p.config.params().total()),
                p.note
            )
        } else {
            let all: Vec<String> = (changes.iter())
                .map(|c| format!("{} {} → {}", c.name, c.from, c.to))
                .collect();
            format!("改了：{}", all.join("、"))
        };
        View {
            starts: (PRESETS.iter())
                .map(|p| Start {
                    name: p.name,
                    note: p.note,
                    size: big(p.config.params().total()),
                })
                .collect(),
            start: self.start,
            knobs: (DIALS.iter())
                .map(|d| {
                    let (options, at) = d.options(&self.now);
                    let was = d.short(&base);
                    Knob {
                        name: d.name(),
                        plain: d.plain(),
                        group: d.group(),
                        why: d.why(),
                        kind: d.kind(),
                        options,
                        at,
                        hint: d.hint(&self.now),
                        was: (was != d.short(&self.now)).then_some(was),
                    }
                })
                .collect(),
            folded: FOLDED.to_vec(),
            bad: self.bad(),
            total,
            parts: parts(c),
            flops: flops(c),
            groups,
            changes,
            line,
            gain,
            cost,
            compare: self.pin.as_ref().map(|(name, a)| compare(name, a, c)),
        }
    }

    /// 「請 Natasha 講」替使用者問的那句
    pub fn ask(&self) -> &'static str {
        if self.changed() {
            "看我現在設計的這個模型：我改的這幾樣，為什麼會讓這些數字變？換到什麼、賠掉什麼？"
        } else {
            "看我現在選的這個模型：參數和記憶體是怎麼算出來的？動哪個旋鈕影響最大？"
        }
    }

    /// 給 Natasha 看的幾行：起點、旋鈕、算出來的數字
    pub fn seen(&self) -> Vec<String> {
        let v = self.view();
        let mut out = vec![format!("模型設計台，起點是 {}", v.starts[v.start].name)];
        if let Some(b) = &v.bad {
            out.push(format!("現在的設定不行：{}", b.why));
        }
        out.push(format!("總參數：{}", v.total.value));
        out.extend((v.parts.iter()).map(|p| format!("{}：{}（{}）", p.name, p.value, p.percent)));
        // 旋鈕擠成幾行
        let mut line = String::from("旋鈕：");
        for d in DIALS {
            let s = format!("{} {}、", d.name(), d.short(&self.now));
            if line.chars().count() + s.chars().count() > 95 {
                out.push(line.trim_end_matches('、').to_string());
                line = String::from("旋鈕：");
            }
            line += &s;
        }
        out.push(line.trim_end_matches('、').to_string());
        out.extend((v.changes.iter()).map(|c| format!("改了{}：{} → {}", c.name, c.from, c.to)));
        for f in v.groups.iter().flat_map(|g| &g.facts) {
            let vs = match f.versus.as_str() {
                "" => String::new(),
                s => format!("，跟起點比{s}"),
            };
            out.push(format!("{}（{}）：{}{vs}", f.name, f.plain, f.value));
        }
        let top: Vec<String> = (v.flops.rows.iter())
            .map(|r| format!("{} {}", r.name, r.percent))
            .collect();
        out.push(format!("FLOPs/token 拆開：{}", top.join("、")));
        if let Some(cmp) = &v.compare {
            out.push(format!("並排比：A 是{}，B 是現在", cmp.a));
            out.extend((cmp.rows.iter()).map(|r| format!("{}：A {}、B {}", r.name, r.a, r.b)));
        }
        (out.into_iter())
            .map(|s| s.chars().take(100).collect())
            .take(crate::natasha::VISIBLE_MAX)
            .collect()
    }
}

fn total(c: &Config) -> Fact {
    let p = c.params();
    let some: Vec<String> = (p.all().into_iter())
        .filter(|n| *n > 0)
        .map(comma)
        .collect();
    let names: Vec<&str> = (PARTS.iter().zip(p.all()))
        .filter(|(_, n)| *n > 0)
        .map(|(name, _)| name.0)
        .collect();
    Fact {
        key: "total",
        name: "N".into(),
        plain: "總參數".into(),
        value: comma(p.total()),
        // 十萬以下上面那個就看得懂，不用再約
        note: match p.total() {
            0..=99_999 => "個參數".into(),
            n => format!("個參數，約 {}", big(n)),
        },
        formula: names.join(" + "),
        sub: format!("{} = {}", some.join(" + "), comma(p.total())),
        versus: String::new(),
    }
}

const PARTS: [(&str, &str); 6] = [
    ("embed", "詞表"),
    ("pos", "位置"),
    ("attn", "注意力"),
    ("ffn", "前饋"),
    ("norm", "正規化"),
    ("lm_head", "輸出層"),
];

fn parts(c: &Config) -> Vec<Part> {
    let p: Params = c.params();
    let all = p.total().max(1) as f64;
    let n = |n: u32| comma(n.into());
    let (l, d, f) = (n(c.layers), n(c.width), comma(c.ffn_width()));
    let mats = c.ffn.mats();
    let (kv, hd, h) = (n(c.kv), comma(c.head()), n(c.heads));
    let bias = |s: u128| {
        if c.bias {
            format!(" + {}", comma(s))
        } else {
            String::new()
        }
    };
    let attn = if c.mla == 0 {
        let plain =
            2 * u128::from(c.width).pow(2) + 2 * u128::from(c.width) * u128::from(c.kv) * c.head();
        let b = c.attn_in() + c.attn_out() - plain;
        (
            format!(
                "n_layers × (2 × d_model² + 2 × d_model × n_kv_heads × d_h{})",
                if c.bias { " + 偏移" } else { "" }
            ),
            format!("{l} × (2 × {d}² + 2 × {d} × {kv} × {hd}{})", bias(b)),
        )
    } else {
        let (dc, dr) = (comma(c.latent()), c.mla_rope());
        let q = comma(c.head() + dr);
        let kvr = comma(c.latent() + dr);
        let plain = u128::from(c.width) * u128::from(c.heads) * (c.head() + dr)
            + u128::from(c.width) * (c.latent() + dr)
            + 2 * c.latent() * u128::from(c.heads) * c.head()
            + u128::from(c.width).pow(2);
        let b = c.attn_in() + c.attn_out() - plain;
        (
            "n_layers × (W_Q + W_DKV + W_UK + W_UV + W_O)".into(),
            format!(
                "{l} × ({d} × {h} × {q} + {d} × {kvr} + 2 × {dc} × {h} × {hd} + {d}²{})",
                bias(b)
            ),
        )
    };
    let ffn = if c.experts <= 1 && c.shared == 0 {
        let b = c.expert() - mats * u128::from(c.width) * c.ffn_width();
        (
            format!(
                "n_layers × {mats} × d_model × d_ff{}",
                if c.bias { " + 偏移" } else { "" }
            ),
            format!("{l} × ({mats} × {d} × {f}{})", bias(b)),
        )
    } else {
        (
            "n_layers × ((n_experts + n_shared) × 每個專家 + 路由 d_model × n_experts)".into(),
            format!(
                "{l} × (({} + {}) × {} + {})",
                c.experts,
                c.shared,
                comma(c.expert()),
                comma(c.router())
            ),
        )
    };
    let norm = {
        let each = match c.norm {
            Norm::Rms => "",
            Norm::Layer => " × 2",
            Norm::Plain => "",
        };
        let count = if c.post {
            "2 × n_layers"
        } else {
            "(2 × n_layers + 1)"
        };
        let num = if c.post {
            format!("2 × {l}")
        } else {
            format!("(2 × {l} + 1)")
        };
        let mut f = format!("{count} × d_model{each}");
        let mut s = format!("{num} × {d}{each}");
        if c.qk_norm {
            f += &format!(" + n_layers × 2 × d_qk{each}（QK-norm）");
            s += &format!(" + {l} × 2 × {}{each}", comma(c.head() + c.mla_rope()));
        }
        if c.mla > 0 {
            f += &format!(" + n_layers × d_c{each}（MLA）");
            s += &format!(" + {l} × {}{each}", comma(c.latent()));
        }
        if c.norm == Norm::Plain {
            ("這個設定的正規化沒有要學的參數".into(), String::new())
        } else {
            (f, s)
        }
    };
    let lines = [
        (
            "vocab_size × d_model".into(),
            format!("{} × {d}", n(c.vocab)),
        ),
        match c.pos {
            Pos::Learned => ("n_ctx × d_model".into(), format!("{} × {d}", n(c.context))),
            Pos::None => ("不加位置，沒有參數".into(), String::new()),
            p => (
                format!("{} 直接用算的，沒有參數", pos_name(p)),
                String::new(),
            ),
        },
        attn,
        ffn,
        norm,
        if c.tie {
            ("跟詞表共用同一張，不另外算".into(), String::new())
        } else {
            (
                "vocab_size × d_model".into(),
                format!("{} × {d}", n(c.vocab)),
            )
        },
    ];
    (PARTS.into_iter().zip(p.all()).zip(lines))
        .map(|(((name, plain), n), (formula, sub))| Part {
            name,
            plain: if name == "ffn" && c.experts > 1 {
                "前饋（全部專家）"
            } else {
                plain
            },
            share: n as f64 / all,
            value: comma(n),
            percent: percent(n as f64 / all),
            formula,
            sub: if sub.is_empty() {
                sub
            } else {
                format!("{sub} = {}", comma(n))
            },
        })
        .collect()
}

/// FLOPs 拆開：每 token（上下文寫滿時寫下一個）和一次讀進整個上下文
fn flops(c: &Config) -> Flops {
    let tok = c.flops_token();
    let t = u128::from(c.context);
    let whole = c.flops_prompt(t);
    let sum: f64 = tok.iter().sum();
    let wsum: f64 = whole.iter().sum();
    let n = |n: u128| comma(n);
    let (l, h, tt) = (n(c.layers.into()), n(c.heads.into()), n(t));
    let (qk, v) = c.qk_dims();
    let reach = c.reach(t);
    let k = c.top_k.min(c.experts) + c.shared;
    let ffn_name = if c.experts > 1 {
        format!("前饋 MoE（{k} 個專家）")
    } else {
        "前饋 FFN".into()
    };
    let mm = |inner: String, i: usize| {
        format!(
            "每 token：{inner} = {}；整段 × {tt} = {}",
            flop(tok[i]),
            flop(whole[i])
        )
    };
    let at = |dim: u128, i: usize| {
        format!(
            "每 token：2 × {h} × {} × {} = {}；整段把 {} 換成 Σ = {}",
            n(dim),
            n(reach),
            flop(tok[i]),
            n(reach),
            flop(whole[i])
        )
    };
    let rows: [(&'static str, String, &'static str, String, String); 7] = [
        (
            "f_qkv",
            "QKV 投影".into(),
            if c.mla > 0 {
                "算出 Q、K、V；MLA 只算這個 token 展開一次，存著的 KV 不再展開"
            } else {
                "算出 Q、K、V"
            },
            if c.mla > 0 {
                "2 × n_layers × (W_Q + W_DKV + W_UK + W_UV)".into()
            } else {
                "2 × n_layers × (d_model² + 2 × d_model × n_kv_heads × d_h)".into()
            },
            mm(format!("2 × {l} × {}", n(c.attn_in())), 0),
        ),
        (
            "f_qk",
            "QKᵀ".into(),
            "注意力分數",
            "2 × n_heads × d_qk × 各層看得到的 token 加總".into(),
            at(qk, 1),
        ),
        (
            "f_av",
            "AV".into(),
            "照分數加權 V",
            "2 × n_heads × d_v × 各層看得到的 token 加總".into(),
            at(v, 2),
        ),
        (
            "f_out",
            "W_O".into(),
            "頭合回 d_model",
            "2 × n_layers × d_model²".into(),
            mm(format!("2 × {l} × {}", n(c.attn_out())), 3),
        ),
        (
            "f_ffn",
            ffn_name,
            "每層的後半段",
            if c.experts > 1 {
                "2 × n_layers × ((top_k + n_shared) × 每個專家 + 路由)".into()
            } else {
                "2 × n_layers × 每層前饋的參數".into()
            },
            mm(
                format!("2 × {l} × ({k} × {} + {})", n(c.expert()), n(c.router())),
                4,
            ),
        ),
        (
            "f_norm",
            "正規化".into(),
            "很小",
            "2 × 正規化的參數".into(),
            mm(format!("2 × {}", n(c.params().norm)), 5),
        ),
        (
            "f_head",
            "lm_head".into(),
            "猜下一個字",
            "2 × vocab_size × d_model".into(),
            mm(
                format!("2 × {} × {}", n(c.vocab.into()), n(c.width.into())),
                6,
            ),
        ),
    ];
    Flops {
        rows: (rows.into_iter().enumerate())
            .map(|(i, (key, name, plain, formula, sub))| FlopRow {
                key,
                name,
                plain,
                share: tok[i] / sum.max(1.),
                percent: percent(tok[i] / sum.max(1.)),
                token: flop(tok[i]),
                whole: flop(whole[i]),
                formula,
                sub,
            })
            .collect(),
        token: flop(sum),
        whole: flop(wsum),
        note: format!(
            "每 token 是上下文寫滿時寫下一個；整段是一次讀進 {tt} 個 token，因果遮罩下第 i 個只看前 i 個。乘、加各算一次，訓練是三倍"
        ),
    }
}

/// 瓶頸那組的名字：課指定看這一塊時照它找
pub const ROOF: &str = "瓶頸（roofline）";

/// 用的時候、訓練的時候、瓶頸、多卡；`base` 有給才跟它比
fn groups(c: &Config, base: Option<&Config>) -> Vec<Group> {
    vec![
        Group {
            name: "推論",
            facts: using(c, base),
        },
        Group {
            name: "訓練",
            facts: training(c, base),
        },
        Group {
            name: ROOF,
            facts: [MAC, PHONE].into_iter().flat_map(|m| roof(c, m)).collect(),
        },
        Group {
            name: "多卡訓練（每張卡）",
            facts: cards(c, base),
        },
    ]
}

fn fact(key: &'static str, name: &str, plain: &str) -> Fact {
    Fact {
        key,
        name: name.into(),
        plain: plain.into(),
        value: String::new(),
        note: String::new(),
        formula: String::new(),
        sub: String::new(),
        versus: String::new(),
    }
}

fn using(c: &Config, base: Option<&Config>) -> Vec<Fact> {
    let vs =
        |f: fn(&Config) -> u128| base.map_or(String::new(), |b| ratio(f(c) as f64, f(b) as f64));
    let n = |n: u32| comma(n.into());
    let p = c.params().total();
    let (l, d, t) = (n(c.layers), n(c.width), n(c.context));
    let kb = c.kv_bits;
    let active = Fact {
        value: big(c.per_token()),
        note: if c.experts > 1 {
            format!(
                "總參數的 {}；FLOPs、讀記憶體只算這些",
                percent(c.per_token() as f64 / p.max(1) as f64)
            )
        } else {
            "dense：每個參數每 token 都用到".into()
        },
        formula: if c.experts > 1 {
            "N − n_layers × (n_experts − top_k) × 每個專家".into()
        } else {
            "沒有 MoE，等於 N".into()
        },
        sub: if c.experts > 1 {
            format!(
                "{} − {l} × ({} − {}) × {} = {}",
                comma(p),
                c.experts,
                c.top_k,
                comma(c.expert()),
                comma(c.per_token())
            )
        } else {
            comma(p)
        },
        versus: vs(Config::per_token),
        ..fact("active", "N_active", "每 token 用到的參數")
    };
    let weights = Fact {
        value: bytes(c.weights()),
        note: match c.bits {
            0..=8 => format!("{} 位元。真的檔案會再大一點，還要存縮放用的數字", c.bits),
            b => format!("{b} 位元"),
        },
        formula: "N × weight_bits ÷ 8".into(),
        sub: format!(
            "{} × {} ÷ 8 = {} bytes",
            comma(p),
            c.bits,
            comma(c.weights())
        ),
        versus: vs(Config::weights),
        ..fact("weights", "weights", "權重檔")
    };
    let (kv_formula, kv_sub) = if c.mla > 0 {
        (
            "n_layers × (d_c + d_r) × kv_bits ÷ 8",
            format!(
                "{l} × ({} + {}) × {kb} ÷ 8",
                comma(c.latent()),
                comma(c.mla_rope())
            ),
        )
    } else {
        (
            "2 × n_layers × n_kv_heads × d_h × kv_bits ÷ 8",
            format!("2 × {l} × {} × {} × {kb} ÷ 8", n(c.kv), comma(c.head())),
        )
    };
    let kv_token = Fact {
        value: bytes(c.kv_token()),
        note: match (kb < 16, c.window > 0) {
            (true, _) => format!("KV 壓到 {kb} 位元；縮放用的數另外存，沒算"),
            (_, true) => "讀過的每個 token 都要留著；短窗層記滿窗長就不再長".into(),
            _ => "讀過的每個 token 都要留著，不用每次重算".into(),
        },
        formula: kv_formula.into(),
        sub: format!("{kv_sub} = {} bytes", comma(c.kv_token())),
        versus: vs(Config::kv_token),
        ..fact("kv_token", "KV/token", "每 token 的快取")
    };
    let g = c.globals();
    let local = u128::from(c.layers) - g;
    let kv_full = Fact {
        value: bytes(c.kv_full()),
        note: format!("記滿 {t} 個 token 的時候"),
        formula: if local == 0 {
            "KV/token × n_ctx".into()
        } else {
            "每層每 token 的位元 ÷ 8 × (長窗層 × n_ctx + 短窗層 × window)".into()
        },
        sub: if local == 0 {
            format!(
                "{} × {t} = {} bytes",
                comma(c.kv_token()),
                comma(c.kv_full())
            )
        } else {
            format!(
                "{} × {kb} ÷ 8 × ({g} × {t} + {local} × {}) = {} bytes",
                comma(c.kv_elems()),
                n(c.window.min(c.context)),
                comma(c.kv_full())
            )
        },
        versus: vs(Config::kv_full),
        ..fact("kv_full", "KV @ n_ctx", "寫滿上下文")
    };
    let (qk, v) = c.qk_dims();
    let simple = c.mla == 0 && local == 0;
    let write = Fact {
        value: flop(c.write_ops() as f64),
        note: "上下文寫滿時，乘和加各算一次".into(),
        formula: if simple {
            "2 × N_active（不含查表）+ 4 × n_layers × d_model × n_ctx".into()
        } else {
            "2 × N_active（不含查表）+ 2 × n_heads × (d_qk + d_v) × 各層看得到的 token 加總".into()
        },
        sub: if simple {
            format!(
                "2 × {} + 4 × {l} × {d} × {t} = {}",
                comma(c.active()),
                comma(c.write_ops())
            )
        } else {
            format!(
                "2 × {} + 2 × {} × ({} + {}) × {} = {}",
                comma(c.active()),
                c.heads,
                comma(qk),
                comma(v),
                comma(c.reach(c.context.into())),
                comma(c.write_ops())
            )
        },
        versus: vs(Config::write_ops),
        ..fact("write_ops", "FLOPs/token", "寫一個 token")
    };
    vec![
        active,
        weights,
        kv_token,
        kv_full,
        write,
        speed(c, base, MAC, "speed_mac"),
        speed(c, base, PHONE, "speed_phone"),
    ]
}

fn training(c: &Config, base: Option<&Config>) -> Vec<Fact> {
    let vs =
        |f: fn(&Config) -> u128| base.map_or(String::new(), |b| ratio(f(c) as f64, f(b) as f64));
    let n = |n: u32| comma(n.into());
    let p = c.params().total();
    let (l, d, t, v, b) = (
        n(c.layers),
        n(c.width),
        n(c.context),
        n(c.vocab),
        n(c.train.micro),
    );
    let [fixed, middle, scores] = c.train_memory();
    let train = fixed + middle + scores;
    let moe = c.experts > 1;
    let tokens = c.tokens();
    let chosen = if c.train.mtokens == 0 {
        "照 20 × N".to_string()
    } else {
        format!(
            "是 D_opt 的 {}",
            short(tokens as f64 / c.data().max(1) as f64)
        )
    };
    let cc = c.compute();
    let fit = CHINCHILLA;
    let (nf, df) = (p as f64, tokens as f64);
    let (a_term, b_term) = (
        fit.a / nf.max(1.).powf(fit.alpha),
        fit.b / df.max(1.).powf(fit.beta),
    );
    let (bn, bd) = fit.best(cc);
    let fit_note = "Chinchilla 論文那份資料（MassiveText）的擬合值，換資料、換詞表就不準";
    vec![
        Fact {
            value: bytes(train),
            note: format!(
                "一張卡、不切：一次 {b} 段、每段 {t} 個 token，混合精度 AdamW，中間結果不存注意力表"
            ),
            formula: "16 × N + 34 × n_layers × n_ctx × micro × d_model + 8 × micro × n_ctx × vocab"
                .into(),
            sub: format!(
                "16 × {} + 34 × {l} × {t} × {b} × {d} + 8 × {b} × {t} × {v} = {} bytes",
                comma(p),
                comma(train)
            ),
            versus: vs(|c| c.train_memory().iter().sum()),
            ..fact("train_memory", "訓練記憶體", "一張卡、不切")
        },
        Fact {
            value: flop(c.train_ops() as f64),
            note: "往前算一次、往回算兩倍，是寫的時候的三倍（PaLM 附錄 B）".into(),
            formula: "3 × FLOPs/token = 6 × N_active + 12 × n_layers × d_model × n_ctx（dense、不開窗時）"
                .into(),
            sub: format!(
                "3 × {} = {}",
                comma(c.write_ops()),
                comma(c.train_ops())
            ),
            versus: vs(Config::train_ops),
            ..fact("train_ops", "訓練 FLOPs/token", "往前一次、往回兩倍")
        },
        Fact {
            value: format!("約 {}個 token", big_unit(c.data())),
            note: "算力最省的比例；小模型常常練得比這多（Llama 3 8B 練了 15T）".into(),
            formula: format!("{TOKENS_PER_PARAM} × N"),
            sub: format!("{TOKENS_PER_PARAM} × {} = {}", comma(p), comma(c.data())),
            versus: vs(Config::data),
            ..fact("data", "D_opt", "Chinchilla 最省資料量")
        },
        Fact {
            value: format!("{} FLOPs", sci(cc)),
            note: format!(
                "D = {}（{chosen}）。連注意力一起算是 {}{}",
                count(tokens),
                sci(c.train_ops() as f64 * tokens as f64),
                if moe { "；MoE 的 N 用每 token 碰得到的" } else { "" }
            ),
            formula: "6 × N × D".into(),
            sub: format!(
                "6 × {} × {} = {}",
                comma(c.per_token()),
                comma(tokens),
                sci(cc)
            ),
            versus: base.map_or(String::new(), |b| ratio(cc, b.compute())),
            ..fact("compute", "C ≈ 6ND", "訓練總運算")
        },
        Fact {
            value: format!("{:.3}", c.loss()),
            note: if moe {
                format!("{fit_note}。MoE 不適用，照總參數算會太樂觀")
            } else {
                format!("{fit_note}。單位是每個 token 幾 nats")
            },
            formula: "E + A ÷ N^α + B ÷ D^β".into(),
            sub: format!(
                "{} + {} ÷ {}^{} + {} ÷ {}^{} = {} + {:.4} + {:.4} = {:.3}",
                fit.e,
                fit.a,
                comma(p),
                fit.alpha,
                fit.b,
                comma(tokens),
                fit.beta,
                fit.e,
                a_term,
                b_term,
                c.loss()
            ),
            versus: base.map_or(String::new(), |b| {
                let dl = c.loss() - b.loss();
                if dl.abs() < 0.0005 {
                    "一樣".into()
                } else {
                    format!("{dl:+.3}")
                }
            }),
            ..fact("loss", "L(N, D)", "縮放定律估的 loss")
        },
        Fact {
            value: format!("N {}、D {}", count(bn as u128), count(bd as u128)),
            note: format!(
                "同樣的 C，擬合式說這樣分 loss 最低（{:.3}），每個參數配 {} 個 token。{fit_note}",
                fit.loss(bn, bd),
                short(bd / bn.max(1.))
            ),
            formula: "N = G × (C/6)^(β/(α+β))，D = (C/6)^(α/(α+β)) ÷ G，G = (αA ÷ βB)^(1/(α+β))"
                .into(),
            sub: format!(
                "C/6 = {}：N = {}、D = {}",
                sci(cc / 6.),
                sci(bn),
                sci(bd)
            ),
            versus: String::new(),
            ..fact("best", "同算力最省", "擬合式的 N、D")
        },
    ]
}

fn roof(c: &Config, m: Machine) -> Vec<Fact> {
    let r: Roof = c.roof(m);
    let need = c.weights() + c.kv_full();
    let fits = need <= u128::from(m.mem) << 30;
    let t = comma(c.context.into());
    let machine = format!(
        "假設 {} TFLOP/s（{}）、{} GB/s；平衡點 {} FLOP/byte",
        m.tflops,
        m.tflops_from,
        m.gbps,
        short(r.ridge)
    );
    let bound = |b: Bound| match b {
        Bound::Compute => "算力瓶頸",
        Bound::Memory => "頻寬瓶頸",
    };
    let cmp = |x: f64| if x >= r.ridge { "≥" } else { "<" };
    let too_big = format!("記憶體 {} GB 放不下 {}", m.mem, bytes(need));
    let key = |a, b| if m.name == MAC.name { a } else { b };
    let pi = r.prefill.intensity();
    let prefill = Fact {
        value: if fits {
            format!(
                "{} · {}",
                bound(r.prefill.bound(r.ridge)),
                secs(r.prefill.secs)
            )
        } else {
            "記憶體放不下".into()
        },
        note: format!(
            "{machine}。{}",
            match r.prefill_flip {
                Some(n) => format!("提示 {} 個 token 以上就卡在算力", comma(n)),
                None => "整段都還卡在頻寬".into(),
            }
        ),
        formula:
            "強度 = FLOPs ÷ (會乘到的權重 + 寫進的 KV)；時間 = max(FLOPs ÷ 算力, bytes ÷ 頻寬)"
                .into(),
        sub: format!(
            "{} ÷ {} = {} FLOP/byte {} {}{}",
            flop(r.prefill.flops),
            bytes(r.prefill.bytes as u128),
            short(pi),
            cmp(pi),
            short(r.ridge),
            if fits {
                String::new()
            } else {
                format!("；{too_big}")
            }
        ),
        ..fact(
            key("roof_mac_prefill", "roof_phone_prefill"),
            &format!("prefill · {}", m.name),
            &format!("讀 {t} 長的提示"),
        )
    };
    let di = r.decode.intensity();
    let decode = Fact {
        value: if fits {
            format!("{} · 強度 {}", bound(r.decode.bound(r.ridge)), short(di))
        } else {
            "記憶體放不下".into()
        },
        note: format!(
            "{machine}。這樣算一秒最多 {} 個 token",
            short(1. / r.decode.secs.max(1e-12))
        ),
        formula: "強度 = FLOPs/token ÷ (讀的權重 + 寫滿的 KV)".into(),
        sub: format!(
            "{} ÷ {} = {} {} {}",
            flop(r.decode.flops),
            bytes(r.decode.bytes as u128),
            short(di),
            cmp(di),
            short(r.ridge)
        ),
        ..fact(
            key("roof_mac_decode", "roof_phone_decode"),
            &format!("decode · {}", m.name),
            "batch 1 寫一個 token",
        )
    };
    let moe = if c.experts > 1 {
        "；MoE 照路由平均分配算 batch 選到幾個專家"
    } else {
        ""
    };
    let flip = Fact {
        value: match (fits, r.flip) {
            (false, _) => "記憶體放不下".into(),
            (_, Some(b)) => format!("batch {}", comma(b)),
            (_, None) => "翻不過去".into(),
        },
        note: match r.flip {
            Some(_) => format!("一次寫這麼多段，權重讀一次大家共用，才吃得滿算力{moe}"),
            None => format!(
                "每段都要讀自己的 KV：batch 再大，強度最多 {}，低於平衡點 {}{moe}",
                short(r.ceiling),
                short(r.ridge)
            ),
        },
        formula: "強度(b) = b × FLOPs/token ÷ (權重 + b × KV)；找最小的 b 讓強度 ≥ 平衡點".into(),
        sub: match r.flip {
            Some(b) => {
                let f = b as f64 * r.decode.flops;
                let by = c.read_weights(b as f64) + b as f64 * c.kv_full() as f64;
                format!("b = {}：{} ≥ {}", comma(b), short(f / by), short(r.ridge))
            }
            None => format!(
                "b → ∞：FLOPs/token ÷ KV = {} ÷ {} = {}",
                flop(r.decode.flops),
                bytes(c.kv_full()),
                short(r.ceiling)
            ),
        },
        ..fact(
            key("roof_mac_flip", "roof_phone_flip"),
            &format!("翻轉 batch · {}", m.name),
            "一次寫幾段才吃滿算力",
        )
    };
    vec![prefill, decode, flip]
}

fn cards(c: &Config, base: Option<&Config>) -> Vec<Fact> {
    let k: Cards = c.cards();
    let t = c.train;
    let n = |n: u32| comma(n.into());
    let z = t.zero.min(3) as usize;
    let fx = |x: f64| bytes(x as u128);
    let stage = [
        "16 × Ψ'",
        "4 × Ψ' + 12 × Ψ' ÷ DP",
        "2 × Ψ' + 14 × Ψ' ÷ DP",
        "16 × Ψ' ÷ DP",
    ];
    let psi = format!(
        "Ψ' = N ÷ (TP × PP) = {} ÷ ({} × {}) = {}",
        comma(c.params().total()),
        t.tp,
        t.pp,
        comma(k.share as u128)
    );
    let fits = k.total <= k.mem;
    let mut warn = Vec::new();
    if !c.heads.is_multiple_of(t.tp.max(1)) {
        warn.push(format!("n_heads {} 分不平給 TP {}", c.heads, t.tp));
    }
    if c.experts > 1 {
        warn.push("專家平行沒算".to_string());
    }
    let warn = if warn.is_empty() {
        String::new()
    } else {
        format!("。{}", warn.join("；"))
    };
    let (l, d, ctx, v, b) = (
        n(c.layers),
        n(c.width),
        n(c.context),
        n(c.vocab),
        n(t.micro),
    );
    let with = |s: usize| k.states[s] + k.act + k.logits;
    let first = (0..4).find(|s| with(*s) <= k.mem);
    vec![
        Fact {
            value: fx(k.states[z]),
            note: "混合精度 AdamW：權重 2、梯度 2、優化器 12 byte（ZeRO 論文圖 1）".into(),
            formula: format!("ZeRO-{z}：{}", stage[z]),
            sub: format!("{psi}；DP = {}；= {} bytes", k.dp, comma(k.states[z] as u128)),
            versus: base.map_or(String::new(), |b| ratio(k.states[z], b.cards().states[z])),
            ..fact("card_states", "權重＋梯度＋優化器", &format!("ZeRO-{z}"))
        },
        Fact {
            value: fx(k.act + k.logits),
            note: "張量平行配序列平行、不存注意力表（Korthikanti，arXiv 2205.05198）；1F1B 的第一段要留 n_layers 層那麼多".into(),
            formula: "34 × n_layers × n_ctx × micro × d_model ÷ TP + 8 × micro × n_ctx × vocab ÷ TP".into(),
            sub: format!(
                "34 × {l} × {ctx} × {b} × {d} ÷ {} + 8 × {b} × {ctx} × {v} ÷ {} = {} bytes",
                t.tp,
                t.tp,
                comma((k.act + k.logits) as u128)
            ),
            versus: String::new(),
            ..fact("card_act", "activations", "中間結果")
        },
        Fact {
            value: format!(
                "{} · {}",
                fx(k.total),
                if fits { "放得下" } else { "放不下" }
            ),
            note: format!(
                "DP {} × TP {} × PP {} = {} 張；每步 {} 段 × {ctx} 個 token{warn}",
                k.dp,
                t.tp,
                t.pp,
                k.dp * t.tp.max(1) * t.pp.max(1),
                comma(u128::from(k.dp) * u128::from(t.micro))
            ),
            formula: format!("權重＋梯度＋優化器 + 中間結果 ≤ {} GB", t.gpu_mem),
            sub: format!(
                "{} + {} = {} bytes {} {} bytes",
                comma(k.states[z] as u128),
                comma((k.act + k.logits) as u128),
                comma(k.total as u128),
                if fits { "≤" } else { ">" },
                comma(k.mem as u128)
            ),
            versus: String::new(),
            ..fact("card_total", "每張卡合計", &format!("{} GB 的卡", t.gpu_mem))
        },
        Fact {
            value: match first {
                Some(0) => "不用切就放得下".into(),
                Some(s) => format!("ZeRO-{s} 起放得下"),
                None => "都放不下".into(),
            },
            note: if k.dp <= 1 {
                "資料平行只有一份，ZeRO 切不了：多加卡或改用 TP、PP".into()
            } else {
                format!("資料平行 {} 份之間切", k.dp)
            },
            formula: "每張卡合計，只換 ZeRO 階段".into(),
            sub: (0..4)
                .map(|s| format!("ZeRO-{s} {}", fx(with(s))))
                .collect::<Vec<_>>()
                .join("、"),
            versus: String::new(),
            ..fact("card_zero", "ZeRO 0–3", "四種對照")
        },
    ]
}

fn speed(c: &Config, base: Option<&Config>, m: Machine, key: &'static str) -> Fact {
    let sum = format!(
        "{} + {}",
        comma(c.read_weights(1.) as u128),
        comma(c.kv_full())
    );
    let limit = format!("讀記憶體每秒 {} GB", m.gbps);
    let (value, note, formula, sub) = match c.speed(m) {
        Speed::AtMost(v) => (
            format!("每秒 {} 個 token", short(v)),
            format!("假設{limit}，實際大約是這個的 75% 到 85%"),
            if c.experts > 1 {
                "讀記憶體的速度 ÷ (選到的權重 + 寫滿的 KV)"
            } else {
                "讀記憶體的速度 ÷ (會乘到的權重 + 寫滿的 KV)"
            },
            format!("{} ÷ ({sum})= {}", comma((m.gbps * 1e9) as u128), short(v)),
        ),
        Speed::Small => (
            "模型太小，不適用".into(),
            "權重不到 100 MB，卡住速度的是計算，不是讀記憶體".into(),
            "權重 100 MB 以上才用這個算法",
            format!("權重只有 {} bytes", comma(c.weights())),
        ),
        Speed::TooBig => (
            "記憶體放不下".into(),
            format!(
                "假設記憶體 {} GB，權重加 KV 要 {}",
                m.mem,
                bytes(c.weights() + c.kv_full())
            ),
            "權重 + 寫滿的 KV 要小於記憶體",
            format!(
                "{} + {} = {} bytes",
                comma(c.weights()),
                comma(c.kv_full()),
                comma(c.weights() + c.kv_full())
            ),
        ),
    };
    let versus = match (c.speed(m), base.map(|b| b.speed(m))) {
        (Speed::AtMost(a), Some(Speed::AtMost(b))) => ratio(a, b),
        _ => String::new(),
    };
    Fact {
        value,
        note,
        formula: formula.into(),
        sub,
        versus,
        ..fact(key, &format!("decode · {}", m.name), "每秒最多幾個 token")
    }
}

/// 並排比的幾個數字
fn compare(name: &str, a: &Config, b: &Config) -> Compare {
    let speed = |c: &Config| match c.speed(MAC) {
        Speed::AtMost(v) => (format!("{} tok/s", short(v)), v),
        Speed::Small => ("太小".into(), f64::NAN),
        Speed::TooBig => ("放不下".into(), f64::NAN),
    };
    type Row = (&'static str, fn(&Config) -> (String, f64));
    let rows: [Row; 10] = [
        ("N", |c| {
            (big(c.params().total()), c.params().total() as f64)
        }),
        ("N_active", |c| (big(c.per_token()), c.per_token() as f64)),
        ("weights", |c| (bytes(c.weights()), c.weights() as f64)),
        ("KV @ n_ctx", |c| (bytes(c.kv_full()), c.kv_full() as f64)),
        ("FLOPs/token", |c| {
            (flop(c.write_ops() as f64), c.write_ops() as f64)
        }),
        ("decode · M5 Max", |_| (String::new(), f64::NAN)),
        ("訓練記憶體", |c| {
            let m: u128 = c.train_memory().iter().sum();
            (bytes(m), m as f64)
        }),
        ("每張卡合計", |c| {
            let k = c.cards();
            (bytes(k.total as u128), k.total)
        }),
        ("C ≈ 6ND", |c| (sci(c.compute()), c.compute())),
        ("L(N, D)", |c| (format!("{:.3}", c.loss()), f64::NAN)),
    ];
    Compare {
        a: format!("A：{name}"),
        b: "B：現在".into(),
        rows: (rows.into_iter())
            .map(|(name, f)| {
                let ((sa, va), (sb, vb)) = if name == "decode · M5 Max" {
                    (speed(a), speed(b))
                } else {
                    (f(a), f(b))
                };
                let versus = if name == "L(N, D)" {
                    let d = b.loss() - a.loss();
                    if d.abs() < 0.0005 {
                        "一樣".into()
                    } else {
                        format!("{d:+.3}")
                    }
                } else if va.is_nan() || vb.is_nan() {
                    String::new()
                } else {
                    ratio(vb, va)
                };
                CmpRow {
                    name,
                    a: sa,
                    b: sb,
                    versus,
                }
            })
            .collect(),
        diffs: (DIALS.iter())
            .filter(|d| d.short(a) != d.short(b))
            .map(|d| format!("{} {} → {}", d.name(), d.short(a), d.short(b)))
            .collect(),
    }
}

/// 換到什麼、賠掉什麼：只說算得出來的
fn trade(c: &Config, base: &Config) -> (Vec<String>, Vec<String>) {
    let (mut gain, mut cost) = (vec![], vec![]);
    // 越小越省的
    let mut less = |name: &str, f: fn(&Config) -> u128| {
        let (a, b) = (f(c) as f64, f(base) as f64);
        if (a / b - 1.).abs() >= 0.01 {
            let to = if a < b { &mut gain } else { &mut cost };
            to.push(format!("{name}{}", change(a, b)));
        }
    };
    less("參數", |c| c.params().total());
    if c.experts != base.experts || c.top_k != base.top_k || c.shared != base.shared {
        less("每 token 用到的參數", Config::per_token);
    }
    if c.bits != base.bits {
        less("權重檔", Config::weights);
    }
    less("KV 記憶體", Config::kv_full);
    less("寫一個 token 的運算", Config::write_ops);
    // 能力：越大越好的
    let mut more = |now: u128, was: u128, say: String| {
        if now > was {
            gain.push(say);
        } else if now < was {
            cost.push(say);
        }
    };
    let n = |n: u32| comma(n.into());
    let layers = c.layers.abs_diff(base.layers);
    more(
        c.layers.into(),
        base.layers.into(),
        format!(
            "{}疊 {layers} 層",
            if c.layers > base.layers { "多" } else { "少" }
        ),
    );
    more(
        c.width.into(),
        base.width.into(),
        format!("每個 token 用 {} 個數字表示", n(c.width)),
    );
    more(
        c.context.into(),
        base.context.into(),
        format!("一次看得到 {} 個 token", n(c.context)),
    );
    more(
        c.vocab.into(),
        base.vocab.into(),
        format!("認得 {} 種 token", n(c.vocab)),
    );
    // 共用的頭越少，每個頭的筆記越獨立；MLA 另外說
    if c.mla == 0 && base.mla == 0 {
        let apart = |c: &Config| u128::from(c.kv) * 1000 / u128::from(c.heads.max(1));
        more(apart(c), apart(base), format!("{} KV", share(c)));
    }
    more(
        c.heads.into(),
        base.heads.into(),
        format!("注意力分成 {} 個頭看", c.heads),
    );
    more(
        c.bits.into(),
        base.bits.into(),
        match c.bits {
            b @ 0..=8 => format!("每個權重只有 {} 種值可以選", 1u32 << b),
            b => format!("每個權重用 {b} 位元存"),
        },
    );
    more(
        c.kv_bits.into(),
        base.kv_bits.into(),
        match c.kv_bits {
            b @ 0..=8 => format!("KV 每個數只有 {} 種值", 1u32 << b),
            b => format!("KV 每個數用 {b} 位元存"),
        },
    );
    more(
        c.experts.into(),
        base.experts.into(),
        if c.experts > 1 {
            format!("前饋有 {} 個專家可以挑", c.experts)
        } else {
            "前饋只有一個（dense）".into()
        },
    );
    let twice = |c: &Config| u128::from(!c.tie);
    more(
        twice(c),
        twice(base),
        if c.tie {
            "讀進來和猜下一個要共用一張詞表"
        } else {
            "讀進來和猜下一個各有一張詞表"
        }
        .into(),
    );
    let gate = |c: &Config| u128::from(c.ffn == Ffn::SwiGlu);
    more(
        gate(c),
        gate(base),
        if gate(c) > 0 {
            "前饋多一道閘門"
        } else {
            "前饋少一道閘門"
        }
        .into(),
    );
    if c.pos != base.pos {
        if c.pos == Pos::Learned {
            cost.push(format!("只學過 {} 個位置，再長就沒有了", n(c.context)));
        } else if base.pos == Pos::Learned {
            gain.push("位置不用另外存".into());
        }
        if c.pos == Pos::None {
            cost.push("沒有人告訴它字的順序".into());
        }
    }
    if c.mla > 0 && c.mla != base.mla {
        cost.push("每次用都要把潛在向量展開成 K、V".into());
    } else if c.mla == 0 && base.mla > 0 {
        gain.push("K、V 直接存，不用展開".into());
    }
    if c.window > 0 && (c.window != base.window || c.every != base.every) {
        let some = if c.globals() > 0 {
            "短窗層"
        } else {
            "每一層"
        };
        cost.push(format!("{some}只看得到最近 {} 個 token", n(c.window)));
    }
    if c.post && !base.post {
        cost.push("Post-LN 深的時候要暖身，否則容易發散".into());
    }
    (gain, cost)
}

/// 1,234,567
pub(super) fn comma(n: u128) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() * 4 / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// 三位有效數字，後面的 0 不寫；上千的只留整數
pub(super) fn short(v: f64) -> String {
    if !v.is_finite() {
        return "∞".into();
    }
    if v >= 1000. {
        return comma(v.round() as u128);
    }
    let digits = match v {
        v if v >= 100. => 0,
        v if v >= 10. => 1,
        _ => 2,
    };
    let s = format!("{v:.digits$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').into()
    } else {
        s
    }
}

/// 80.3 億、716 萬；十萬以下寫完整
fn big(n: u128) -> String {
    let v = n as f64;
    match n {
        0..=99_999 => comma(n),
        // 四捨五入到一萬萬的，直接進到下一級
        _ if v < 99_995_000. => format!("{} 萬", short(v / 1e4)),
        _ if v < 999_950_000_000. => format!("{} 億", short(v / 1e8)),
        _ => format!("{} 兆", short(v / 1e12)),
    }
}

/// 後面還要接字的：中文單位直接接，數字空一格
fn big_unit(n: u128) -> String {
    let s = big(n);
    if s.ends_with(|c: char| c.is_ascii_digit()) {
        s + " "
    } else {
        s
    }
}

/// token、參數數量用研究的寫法：100M、1.4T
fn count(n: u128) -> String {
    let v = n as f64;
    for (unit, size) in [("T", 1e12), ("B", 1e9), ("M", 1e6), ("K", 1e3)] {
        if v >= size * 0.9995 {
            return format!("{}{unit}", short(v / size));
        }
    }
    comma(n)
}

/// 19.3 GFLOP
fn flop(v: f64) -> String {
    const UNITS: [&str; 9] = ["", "k", "M", "G", "T", "P", "E", "Z", "Y"];
    let (mut v, mut u) = (v, 0);
    while v >= 999.5 && u + 1 < UNITS.len() {
        v /= 1000.;
        u += 1;
    }
    format!("{} {}FLOP", short(v), UNITS[u])
}

/// 5.88 × 10²³
fn sci(v: f64) -> String {
    if !v.is_finite() || v < 1e6 {
        return short(v);
    }
    let e = v.log10().floor() as i32;
    let m = v / 10f64.powi(e);
    // 9.996 進位成 10.0 時往上一級
    let (m, e) = if m >= 9.995 { (m / 10., e + 1) } else { (m, e) };
    let up: String = (e.to_string().chars())
        .map(|c| match c {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            _ => '⁹',
        })
        .collect();
    format!("{m:.2} × 10{up}")
}

/// 0.42 秒、35 毫秒、3.2 分
pub(super) fn secs(s: f64) -> String {
    match s {
        s if s < 1e-3 => format!("{} 微秒", short(s * 1e6)),
        s if s < 1. => format!("{} 毫秒", short(s * 1e3)),
        s if s < 120. => format!("{} 秒", short(s)),
        s if s < 7200. => format!("{} 分", short(s / 60.)),
        s => format!("{} 小時", short(s / 3600.)),
    }
}

pub(super) fn bytes(n: u128) -> String {
    const UNITS: [&str; 6] = ["bytes", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let (mut v, mut u) = (n as f64, 0);
    while v >= 999.5 && u + 1 < UNITS.len() {
        v /= 1024.;
        u += 1;
    }
    format!("{} {}", short(v), UNITS[u])
}

pub(super) fn percent(share: f64) -> String {
    match share * 100. {
        0. => "0%".into(),
        p if p < 0.1 => "不到 0.1%".into(),
        p if p < 10. => format!("{p:.1}%"),
        p => format!("{p:.0}%"),
    }
}

/// 跟起點比：一樣、多 37%、2.5 倍、少 12%、剩 25%
fn ratio(now: f64, base: f64) -> String {
    let r = now / base;
    if now == base || !r.is_finite() {
        "一樣".into()
    } else if (r - 1.).abs() < 0.005 {
        "幾乎一樣".into()
    } else if r >= 99_999.5 {
        // 十萬倍以上用萬、億，不然一長串數字會被截掉
        format!("{}倍", big_unit(r.round() as u128))
    } else if r >= 1.995 {
        format!("{} 倍", short(r))
    } else if r > 1. {
        format!("多 {:.0}%", (r - 1.) * 100.)
    } else if r > 0.5 {
        format!("少 {:.0}%", (1. - r) * 100.)
    } else {
        format!("剩 {}", percent(r))
    }
}

/// 句子裡用的：「變 2.5 倍」「少 12%」
fn change(now: f64, base: f64) -> String {
    let s = ratio(now, base);
    if s.ends_with('倍') {
        format!("變 {s}")
    } else {
        s
    }
}

/// 接在「個參數」後面：比起點少 12%、是起點的 2.5 倍
fn beside(s: String) -> String {
    match s.split_once(' ') {
        _ if s.ends_with("一樣") => format!("跟起點{s}"),
        _ if s.ends_with('倍') => format!("是起點的 {s}"),
        Some(("剩", n)) => format!("剩起點的 {n}"),
        _ => format!("比起點{s}"),
    }
}

/// 匯出的 JSON（format "nook-llm"）有哪些鍵：訓練程式收的白名單，多的不收
pub const EXPORT_KEYS: [&str; 26] = [
    "format",
    "version",
    "n_layers",
    "d_model",
    "n_heads",
    "n_kv_heads",
    "pos_encoding",
    "ffn",
    "d_ff",
    "n_ctx",
    "vocab_size",
    "tie_embeddings",
    "norm",
    "norm_position",
    "qk_norm",
    "bias",
    "n_experts",
    "top_k",
    "n_shared_experts",
    "mla_latent",
    "sliding_window",
    "global_every",
    "weight_bits",
    "kv_bits",
    "train_tokens",
    "expect_params",
];

impl Config {
    /// 給訓練用的設定（format "nook-llm"）：欄位就是 [`EXPORT_KEYS`]。
    /// 多卡那幾項（micro-batch、卡數、切法）不寫，訓練程式自己定。
    pub fn export(&self) -> String {
        serde_json::to_string_pretty(&self.export_value()).unwrap_or_default()
    }

    /// 同 [`Config::export`]，不轉成字（送去訓練時放進 body）
    pub fn export_value(&self) -> Value {
        let c = self;
        let pos = match c.pos {
            Pos::Learned => "learned",
            Pos::Rope => "rope",
            Pos::Alibi => "alibi",
            Pos::None => "none",
        };
        let ffn = match c.ffn {
            Ffn::Gelu => "gelu",
            Ffn::SwiGlu => "swiglu",
            Ffn::Relu2 => "relu2",
        };
        let norm = match c.norm {
            Norm::Rms => "rmsnorm",
            Norm::Layer => "layernorm",
            Norm::Plain => "none",
        };
        json!({
            "format": "nook-llm",
            "version": 1,
            "n_layers": c.layers,
            "d_model": c.width,
            "n_heads": c.heads,
            "n_kv_heads": c.kv,
            "pos_encoding": pos,
            "ffn": ffn,
            "d_ff": c.ffn_width() as u64,
            "n_ctx": c.context,
            "vocab_size": c.vocab,
            "tie_embeddings": c.tie,
            "norm": norm,
            "norm_position": if c.post { "post" } else { "pre" },
            "qk_norm": c.qk_norm,
            "bias": c.bias,
            "n_experts": c.experts,
            "top_k": c.top_k,
            "n_shared_experts": c.shared,
            "mla_latent": c.latent() as u64,
            "sliding_window": c.window,
            "global_every": c.every,
            "weight_bits": c.bits,
            "kv_bits": c.kv_bits,
            "train_tokens": c.tokens() as u64,
            "expect_params": c.params().total() as u64,
        })
    }

    /// 讀回 [`Config::export`] 寫的 JSON。
    ///
    /// 一定要有：n_layers、d_model、n_heads、n_kv_heads、pos_encoding、ffn、d_ff、n_ctx、
    /// vocab_size、tie_embeddings、norm、bias。其他沒寫就照一般的：Pre-LN、沒有 QK-norm、
    /// 一個專家、不用 MLA、不用滑動窗、權重和 KV 都 16 位元、資料量照 Chinchilla。
    /// 白名單以外的鍵、型別不對、d_ff 對不上前饋寬度、expect_params 跟算出來的不一樣、
    /// 設定本身不能用，都拒收。多卡那幾項沒匯出，讀回來是單卡的預設。
    ///
    /// 前饋寬度只存 d_ff：`Ffw::Halves(n)` 剛好等於照種類的寬度時，讀回來是 `Ffw::Auto`。
    ///
    /// 訓練程式存的 config.json 是送去訓練的那份（外面一層 model、data、train…）：取 model 那層。
    pub fn import(v: &Value) -> Result<Config, String> {
        let v = v.get("model").filter(|m| m.is_object()).unwrap_or(v);
        let o = v.as_object().ok_or("最外層不是物件")?;
        if let Some(k) = o.keys().find(|k| !EXPORT_KEYS.contains(&k.as_str())) {
            let k: String = match k.char_indices().nth(KEY_SHOWN) {
                Some((i, _)) => format!("{}…", &k[..i]),
                None => k.clone(),
            };
            return Err(format!("多了 {k}，白名單裡沒有"));
        }
        let int = |k: &str| -> Result<Option<u64>, String> {
            o.get(k)
                .map(|x| x.as_u64().ok_or(format!("{k} 要是不帶負號的整數")))
                .transpose()
        };
        let small = |k: &str, n: u64| u32::try_from(n).map_err(|_| format!("{k} {n} 太大"));
        let need = |k: &str| int(k)?.ok_or(format!("少了 {k}")).and_then(|n| small(k, n));
        let or = |k: &str, d: u32| int(k)?.map_or(Ok(d), |n| small(k, n));
        let text = |k: &str| -> Result<Option<&str>, String> {
            o.get(k)
                .map(|x| x.as_str().ok_or(format!("{k} 要是字串")))
                .transpose()
        };
        let flag = |k: &str| -> Result<Option<bool>, String> {
            o.get(k)
                .map(|x| x.as_bool().ok_or(format!("{k} 要是 true 或 false")))
                .transpose()
        };
        let pick = |k: &str, got: Option<&str>, names: &[&str]| -> Result<usize, String> {
            let got = got.ok_or(format!("少了 {k}"))?;
            (names.iter().position(|n| *n == got))
                .ok_or(format!("{k} 只能是 {}，不是 {got}", names.join("、")))
        };
        if let Some(f) = text("format")? {
            if f != "nook-llm" {
                return Err(format!("format 要是 nook-llm，不是 {f}"));
            }
        }
        if let Some(n) = int("version")? {
            if n != 1 {
                return Err(format!("看不懂第 {n} 版，只認得第 1 版"));
            }
        }
        let pos = [Pos::Learned, Pos::Rope, Pos::Alibi, Pos::None];
        let pos = pos[pick(
            "pos_encoding",
            text("pos_encoding")?,
            &["learned", "rope", "alibi", "none"],
        )?];
        let ffn = [Ffn::Gelu, Ffn::SwiGlu, Ffn::Relu2];
        let ffn = ffn[pick("ffn", text("ffn")?, &["gelu", "swiglu", "relu2"])?];
        let norm = [Norm::Rms, Norm::Layer, Norm::Plain];
        let norm = norm[pick("norm", text("norm")?, &["rmsnorm", "layernorm", "none"])?];
        let post = 1
            == pick(
                "norm_position",
                Some(text("norm_position")?.unwrap_or("pre")),
                &["pre", "post"],
            )?;
        let mut c = Config {
            layers: need("n_layers")?,
            width: need("d_model")?,
            heads: need("n_heads")?,
            kv: need("n_kv_heads")?,
            pos,
            ffn,
            ffw: Ffw::Auto,
            context: need("n_ctx")?,
            vocab: need("vocab_size")?,
            tie: flag("tie_embeddings")?.ok_or("少了 tie_embeddings")?,
            bits: or("weight_bits", 16)?,
            kv_bits: or("kv_bits", 16)?,
            norm,
            post,
            qk_norm: flag("qk_norm")?.unwrap_or(false),
            bias: flag("bias")?.ok_or("少了 bias")?,
            experts: or("n_experts", 1)?,
            top_k: or("top_k", 1)?,
            shared: or("n_shared_experts", 0)?,
            mla: 0,
            window: or("sliding_window", 0)?,
            every: or("global_every", 0)?,
            train: SMALL,
        };
        let d_ff = int("d_ff")?.ok_or("少了 d_ff")?;
        if u128::from(d_ff) != c.ffn_width() {
            let halves = (1..=u8::MAX).find(|&n| {
                u128::from(d_ff)
                    == Config {
                        ffw: Ffw::Halves(n),
                        ..c
                    }
                    .ffn_width()
            });
            c.ffw = Ffw::Halves(halves.ok_or(format!(
                "d_ff {d_ff} 對不上：d_model {} 時要是照種類的 {}，或 d_model 的幾個半倍",
                c.width,
                c.ffn_width()
            ))?);
        }
        let latent = int("mla_latent")?.unwrap_or(0);
        if latent > 0 {
            let h = c.head() as u64;
            if h == 0 || !latent.is_multiple_of(h) {
                return Err(format!("mla_latent {latent} 要是每頭寬度 {h} 的整數倍"));
            }
            c.mla = small("mla_latent", latent / h)?;
        }
        // 再大乘起來會溢位；設計台的旋鈕最多 256 個專家、2 個共享
        for (k, n, max) in [
            ("n_experts", c.experts, EXPERTS_MAX),
            ("n_shared_experts", c.shared, SHARED_MAX),
        ] {
            if n > max {
                return Err(format!("{k} {n} 太大，最多 {max}"));
            }
        }
        c.check().map_err(|f| format!("設定不能用：{f:?}"))?;
        if let Some(t) = int("train_tokens")? {
            if u128::from(t) != c.data() {
                const M: u64 = 1_000_000;
                if t == 0 || !t.is_multiple_of(M) {
                    return Err(format!("train_tokens {t} 要是百萬的整數倍"));
                }
                c.train.mtokens = small("train_tokens", t / M)?;
            }
        }
        if let Some(p) = int("expect_params")? {
            let total = c.params().total();
            if u128::from(p) != total {
                return Err(format!("expect_params 是 {p}，照設定算是 {total}"));
            }
        }
        Ok(c)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn 每個起點每個旋鈕_撥過的關掉再開都在() {
        let dir = std::env::temp_dir().join(format!("nook-desk-dials-{}", std::process::id()));
        let (mut n, mut lost) = (0, vec![]);
        for (start, p) in PRESETS.iter().enumerate() {
            for (k, dial) in DIALS.iter().enumerate() {
                let mut d = Desk::default();
                d.begin(start);
                for i in 0..dial.options(&d.now).0.len() {
                    d.begin(start);
                    d.set(k, i);
                    d.store(&dir);
                    n += 1;
                    if Desk::stored(&dir) != d {
                        lost.push((p.key, dial.name(), i));
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(n > 1000, "{n}");
        assert!(
            lost.is_empty(),
            "掉了 {}：{:?}",
            lost.len(),
            &lost[..lost.len().min(9)]
        );
    }

    #[test]
    fn 再進同一站_撥過的留著() {
        let station = PRESETS[0].config.export_value();
        let layers = DIALS.iter().position(|x| x.name() == "n_layers").unwrap();
        let mut d = Desk::default();
        d.enter(&station).unwrap();
        assert!(d.set(layers, 0));
        let turned = d.now;
        d.enter(&station).unwrap();
        assert_eq!(d.now, turned);
        // 關掉再開也一樣
        let dir = std::env::temp_dir().join(format!("nook-desk-enter-{}", std::process::id()));
        d.store(&dir);
        let mut k = Desk::stored(&dir);
        k.enter(&station).unwrap();
        assert_eq!(k.now, turned);
        let _ = std::fs::remove_dir_all(&dir);
        // 中間換過起點、按過回到起點：重新擺成這站的
        for leave in [|d: &mut Desk| d.begin(1), |d: &mut Desk| d.reset()] {
            let mut d = k.clone();
            leave(&mut d);
            d.enter(&station).unwrap();
            assert_eq!(d.now, PRESETS[0].config);
        }
    }

    #[test]
    fn 撥到哪記下來_關掉再開接回() {
        let dir = std::env::temp_dir().join(format!("nook-desk-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // 沒記過：一開始那樣
        assert_eq!(Desk::stored(&dir).start, START);
        let mut d = Desk::default();
        d.begin(0);
        d.store(&dir);
        let k = Desk::stored(&dir);
        assert_eq!((k.start, k.now, k.changed()), (0, PRESETS[0].config, false));
        // 起點撥過：起點和旋鈕都接回，看得出改過
        let mut d = Desk::default();
        d.begin(1);
        let layers = DIALS.iter().position(|x| x.name() == "n_layers").unwrap();
        assert!(d.set(layers, 0));
        d.store(&dir);
        let k = Desk::stored(&dir);
        assert_eq!((k.start, k.now, k.changed()), (1, d.now, true));
        // 壞掉的檔：一開始那樣
        std::fs::write(desk_path(&dir), "{").unwrap();
        assert_eq!(Desk::stored(&dir).start, START);
        let _ = std::fs::remove_dir_all(&dir);
    }
    use super::*;

    fn at(desk: &Desk, k: usize) -> (Vec<String>, usize) {
        DIALS[k].options(&desk.now)
    }

    fn put(desk: &mut Desk, name: &str, label: &str) {
        let k = DIALS.iter().position(|d| d.name() == name).unwrap();
        let i = (at(desk, k).0.iter())
            .position(|o| o == label || o.split(" · ").next() == Some(label))
            .unwrap_or_else(|| panic!("{name} 沒有 {label}"));
        assert!(desk.set(k, i));
    }

    fn fact<'a>(v: &'a View, key: &str) -> &'a Fact {
        (v.groups.iter().flat_map(|g| &g.facts))
            .find(|f| f.key == key)
            .unwrap()
    }

    /// 每個起點打開都是可以用的，旋鈕也都指到它的值
    #[test]
    fn every_start_opens_clean() {
        for i in 0..PRESETS.len() {
            let mut d = Desk::default();
            d.begin(i);
            let v = d.view();
            assert!(v.bad.is_none() && v.changes.is_empty() && !d.changed());
            assert!(v.gain.is_empty() && v.cost.is_empty() && v.total.versus.is_empty());
            for (k, knob) in v.knobs.iter().enumerate() {
                // 選現在這格等於沒動
                assert!(!d.set(k, knob.at), "{} {}", v.starts[i].name, knob.name);
                assert!(!knob.plain.is_empty());
            }
            let sum: f64 = v.parts.iter().map(|p| p.share).sum();
            assert!((sum - 1.).abs() < 1e-9);
            let flops: f64 = v.flops.rows.iter().map(|r| r.share).sum();
            assert!((flops - 1.).abs() < 1e-9);
        }
        let sizes: Vec<String> = Desk::default()
            .view()
            .starts
            .into_iter()
            .map(|s| s.size)
            .collect();
        assert_eq!(
            sizes,
            ["13,328", "26 萬", "716 萬", "1.24 億", "67.4 億", "80.3 億", "467 億"]
        );
        // 起點的多卡設定都放得下
        for p in PRESETS.iter() {
            let k = p.config.cards();
            assert!(k.total <= k.mem, "{}", p.key);
        }
    }

    /// 每個旋鈕每一格都走一遍：不 panic、不合理的都有原因、照建議改完就能用
    #[test]
    fn every_stop_works() {
        for i in 0..PRESETS.len() {
            for k in 0..DIALS.len() {
                let mut d = Desk::default();
                d.begin(i);
                for stop in 0..at(&d, k).0.len() + 1 {
                    d.begin(i);
                    d.set(k, stop);
                    let v = d.view();
                    assert_eq!(v.bad.is_some(), d.now.check().is_err());
                    let mut fixed = d.clone();
                    fixed.fix();
                    assert!(fixed.view().bad.is_none());
                    let seen = d.seen();
                    assert!(seen.len() <= crate::natasha::VISIBLE_MAX);
                    assert!(seen.iter().all(|s| s.chars().count() <= 100));
                    let t = d.now.train;
                    assert!(t.tp * t.pp <= t.gpus.max(1) || t.gpus == 0, "{t:?}");
                }
            }
        }
    }

    #[test]
    fn numbers_show_their_working() {
        let mut d = Desk::default();
        d.begin(5);
        let v = d.view();
        assert_eq!(v.total.value, "8,030,261,248");
        assert_eq!(v.total.note, "個參數，約 80.3 億");
        assert_eq!(
            v.parts[2].sub,
            "32 × (2 × 4,096² + 2 × 4,096 × 8 × 128) = 1,342,177,280"
        );
        let kv = fact(&v, "kv_full");
        assert_eq!(kv.value, "1 GiB");
        assert_eq!(kv.sub, "131,072 × 8,192 = 1,073,741,824 bytes");
        // 614 GB/s ÷（會乘到的權重 15.01 GB＋KV 1.07 GB）：詞嵌入表只查一列，不算
        assert_eq!(fact(&v, "speed_mac").value, "每秒 38.2 個 token");
        assert_eq!(fact(&v, "speed_phone").value, "記憶體放不下");
        assert_eq!(fact(&v, "roof_mac_flip").value, "翻不過去");
        assert!(fact(&v, "roof_mac_decode").value.starts_with("頻寬瓶頸"));
        assert!(fact(&v, "roof_mac_prefill").value.starts_with("算力瓶頸"));
        assert!(fact(&v, "roof_mac_prefill").note.contains("42.6 TFLOP/s"));
        assert!(fact(&v, "loss").note.contains("換資料"));
        assert_eq!(
            fact(&v, "card_total").value.split(" · ").nth(1),
            Some("放得下")
        );
        // FLOPs 拆開加起來就是 FLOPs/token
        assert_eq!(v.flops.token, fact(&v, "write_ops").value);
        assert_eq!(v.flops.rows.len(), 7);
        // Mixtral：每 token 用到的
        d.begin(6);
        let v = d.view();
        assert_eq!(fact(&v, "active").value, "129 億");
        assert!(v.parts[3]
            .sub
            .starts_with("32 × ((8 + 0) × 176,160,768 + 32,768)"));
    }

    /// KV 頭變少：記憶體剩幾成、參數少幾 %，不說會變聰明
    #[test]
    fn says_what_you_get_and_what_you_give() {
        let mut d = Desk::default();
        put(&mut d, "n_kv_heads", "1");
        let v = d.view();
        assert_eq!(v.gain[..2], ["參數少 12%", "KV 記憶體剩 17%"]);
        assert_eq!(v.cost, ["MQA：6 個頭共用一份 KV"]);
        assert_eq!(v.changes.len(), 1);
        assert_eq!(v.total.versus, "比起點少 12%");
        assert!(v.total.note.ends_with("萬，比起點少 12%"));
        assert_eq!(v.knobs[3].was.as_deref(), Some("6"));
        assert_eq!(fact(&v, "kv_token").versus, "剩 17%");
        d.reset();
        assert!(!d.changed());
        // KV 壓到 8 位元：KV 剩一半
        put(&mut d, "kv_bits", "8 位元");
        let v = d.view();
        assert_eq!(fact(&v, "kv_full").versus, "剩 50%");
        assert!(v.cost.contains(&"KV 每個數只有 256 種值".to_string()));
    }

    /// 不合理時數字留在上一份，按一下就改好
    #[test]
    fn a_bad_setting_keeps_the_last_good_numbers() {
        let mut d = Desk::default();
        let good = d.view().total;
        put(&mut d, "n_heads", "64");
        let v = d.view();
        assert_eq!(v.total.value, good.value);
        let bad = v.bad.unwrap();
        assert_eq!(
            bad.why,
            "d_model 288 不能被 64 個頭整除，每頭分不到一樣多。數字先留在上一份可以用的"
        );
        assert_eq!(bad.fix, "改成 n_heads 48、n_kv_heads 48");
        d.fix();
        assert!(d.view().bad.is_none());
        // 本來就共用的，頭數改了不跟著動
        d.begin(5);
        put(&mut d, "n_heads", "4");
        assert!(d
            .view()
            .bad
            .unwrap()
            .why
            .starts_with("n_kv_heads 8 不是 n_heads 4"));
    }

    /// 專家數調小，top_k 跟著縮；卡數調少，TP、PP 跟著縮
    #[test]
    fn knobs_that_depend_on_each_other() {
        let mut d = Desk::default();
        d.begin(6);
        put(&mut d, "n_experts", "1");
        assert_eq!((d.now.experts, d.now.top_k), (1, 1));
        assert!(d.view().bad.is_none());
        d.begin(6);
        put(&mut d, "n_gpus", "4");
        assert_eq!((d.now.train.tp, d.now.train.pp), (4, 1));
        d.begin(2);
        put(&mut d, "n_gpus", "64");
        put(&mut d, "PP", "4");
        put(&mut d, "n_layers", "2");
        assert_eq!(d.now.train.pp, 2);
    }

    /// 釘住一份，撥別的，並排看差多少；匯出的 JSON 欄位就是白名單
    #[test]
    fn pin_compare_and_export() {
        let mut d = Desk::default();
        assert!(d.view().compare.is_none());
        d.pin();
        put(&mut d, "n_layers", "12");
        let v = d.view();
        let cmp = v.compare.unwrap();
        assert_eq!(cmp.a, "A：Llama 風小模型");
        assert_eq!(cmp.diffs, ["n_layers 6 → 12"]);
        assert_eq!(cmp.rows[0].a, "716 萬");
        assert!(cmp.rows[0].versus.starts_with('多'));
        d.unpin();
        assert!(d.view().compare.is_none());

        let mut d = Desk::default();
        d.begin(6);
        let j: serde_json::Value = serde_json::from_str(&d.export()).unwrap();
        assert_eq!(j["expect_params"], 46_702_792_704u64);
        assert_eq!(j["n_experts"], 8);
        assert_eq!(j["d_ff"], 14336);
        assert_eq!(j["pos_encoding"], "rope");
        assert_eq!(j["train_tokens"], 20 * 46_702_792_704u64);
        let keys: Vec<&String> = j.as_object().unwrap().keys().collect();
        assert_eq!(keys.len(), 26);
        assert!(keys.iter().all(|k| EXPORT_KEYS.contains(&k.as_str())));
    }

    #[test]
    fn open_lands_on_the_preset_or_keeps_the_start() {
        let mut d = Desk::default();
        let v = |c: &Config| serde_json::from_str::<Value>(&c.export()).unwrap();
        d.open(&v(&PRESETS[0].config)).unwrap();
        assert_eq!((d.start, d.changed()), (0, false));
        let mut c = PRESETS[2].config;
        c.layers += 2;
        d.open(&v(&c)).unwrap();
        assert_eq!((d.start, d.changed(), d.now.layers), (0, true, c.layers));
        let was = d.clone();
        assert!(d.open(&json!({"n_layers": 1})).is_err());
        assert_eq!(d, was, "讀不懂的不動");
    }

    fn back(c: &Config) -> Result<Config, String> {
        Config::import(&serde_json::from_str(&c.export()).unwrap())
    }

    /// 匯出再讀回來要是同一份（多卡那幾項沒匯出，不比）
    #[test]
    fn export_reads_back() {
        let mut all: Vec<Config> = PRESETS.iter().map(|p| p.config).collect();
        let base = BASE;
        for norm in [Norm::Rms, Norm::Layer, Norm::Plain] {
            for bias in [false, true] {
                for post in [false, true] {
                    all.push(Config {
                        norm,
                        bias,
                        post,
                        qk_norm: !bias,
                        ..base
                    });
                }
            }
        }
        for (pos, ffn) in [
            (Pos::Learned, Ffn::Gelu),
            (Pos::Alibi, Ffn::Relu2),
            (Pos::None, Ffn::SwiGlu),
        ] {
            for ffw in [Ffw::Auto, Ffw::Halves(3), Ffw::Halves(7), Ffw::Halves(12)] {
                all.push(Config {
                    pos,
                    ffn,
                    ffw,
                    tie: false,
                    ..base
                });
            }
        }
        all.extend([
            Config { mla: 4, ..LLAMA2 },
            Config {
                window: 1024,
                every: 4,
                experts: 16,
                top_k: 4,
                shared: 2,
                ..LLAMA2
            },
            Config {
                bits: 4,
                kv_bits: 8,
                train: Train {
                    mtokens: 300,
                    ..SMALL
                },
                ..base
            },
            Config {
                width: 30,
                heads: 3,
                kv: 1,
                ffw: Ffw::Halves(3),
                pos: Pos::Alibi,
                ..base
            },
        ]);
        for c in all {
            assert_eq!(c.check(), Ok(()), "{c:?}");
            let b = back(&c).unwrap_or_else(|e| panic!("{e}：{c:?}"));
            assert_eq!(
                Config {
                    train: c.train,
                    ..b
                },
                c
            );
            assert_eq!(b.tokens(), c.tokens(), "{c:?}");
            assert_eq!(b.export(), c.export());
        }
        // 剛好等於照種類的寬度：讀回來是 Auto，寬度一樣
        let four = Config {
            ffn: Ffn::Gelu,
            ffw: Ffw::Halves(8),
            ..base
        };
        let b = back(&four).unwrap();
        assert_eq!(b.ffw, Ffw::Auto);
        assert_eq!(b.ffn_width(), four.ffn_width());
    }

    #[test]
    fn import_refuses_what_does_not_fit() {
        let good: Value = serde_json::from_str(&BASE.export()).unwrap();
        assert_eq!(Config::import(&good), Ok(BASE));
        // 訓練存的那份外面多一層：只看 model，裡面多的照樣拒收
        let saved = json!({"model": good, "data": {"name": "shakespeare"}, "train": {"steps": 10}});
        assert_eq!(Config::import(&saved), Ok(BASE));
        let mut bad = saved.clone();
        bad["model"]["dropout"] = json!(0.1);
        assert_eq!(
            Config::import(&bad).unwrap_err(),
            "多了 dropout，白名單裡沒有"
        );
        let with = |k: &str, v: Value| {
            let mut j = good.clone();
            j[k] = v;
            Config::import(&j).unwrap_err()
        };
        let without = |k: &str| {
            let mut j = good.clone();
            j.as_object_mut().unwrap().remove(k);
            Config::import(&j)
        };
        assert!(with("d_ff", json!(769)).starts_with("d_ff 769 對不上"));
        assert_eq!(with("dropout", json!(0.1)), "多了 dropout，白名單裡沒有");
        assert!(with("expect_params", json!(1)).starts_with("expect_params 是 1"));
        assert_eq!(
            with("format", json!("gguf")),
            "format 要是 nook-llm，不是 gguf"
        );
        assert_eq!(with("version", json!(2)), "看不懂第 2 版，只認得第 1 版");
        assert_eq!(with("n_heads", json!(5)), "設定不能用：Split");
        assert_eq!(with("n_layers", json!(-1)), "n_layers 要是不帶負號的整數");
        assert_eq!(
            with("n_layers", json!(1u64 << 33)),
            "n_layers 8589934592 太大"
        );
        assert_eq!(with("bias", json!(1)), "bias 要是 true 或 false");
        assert_eq!(
            with("norm", json!("batchnorm")),
            "norm 只能是 rmsnorm、layernorm、none，不是 batchnorm"
        );
        assert_eq!(
            with("mla_latent", json!(100)),
            "mla_latent 100 要是每頭寬度 48 的整數倍"
        );
        assert_eq!(
            with("train_tokens", json!(1234)),
            "train_tokens 1234 要是百萬的整數倍"
        );
        assert_eq!(without("bias").unwrap_err(), "少了 bias");
        assert_eq!(without("d_ff").unwrap_err(), "少了 d_ff");
        // 選填的拿掉照一般的，不是必填的
        for k in [
            "format",
            "version",
            "qk_norm",
            "n_experts",
            "train_tokens",
            "expect_params",
        ] {
            assert_eq!(without(k), Ok(BASE), "{k}");
        }
        assert_eq!(Config::import(&json!([])).unwrap_err(), "最外層不是物件");
        // 專家數大到參數乘起來會溢位：讀進來就說
        let mut big_moe = good.clone();
        for k in ["train_tokens", "expect_params"] {
            big_moe.as_object_mut().unwrap().remove(k);
        }
        for (k, n, want) in [
            (
                "n_experts",
                u64::from(u32::MAX),
                "n_experts 4294967295 太大，最多 4096",
            ),
            ("n_shared_experts", 65, "n_shared_experts 65 太大，最多 64"),
        ] {
            let mut j = big_moe.clone();
            j[k] = json!(n);
            assert_eq!(Config::import(&j).unwrap_err(), want);
        }
        let mut j = big_moe.clone();
        j["n_experts"] = json!(4096);
        assert!(Config::import(&j).is_ok());
        // 不認得的長鍵名截短
        let long = "x".repeat(80);
        assert_eq!(
            with(&long, json!(1)),
            format!("多了 {}…，白名單裡沒有", "x".repeat(32))
        );
    }

    #[test]
    fn numbers_read_well() {
        for (n, s) in [
            (0, "0"),
            (99_999, "99,999"),
            (7_156_512, "716 萬"),
            (99_999_999, "1 億"),
            (160_605_224_960, "1,606 億"),
            (1_500_000_000_000, "1.5 兆"),
        ] {
            assert_eq!(big(n), s);
        }
        assert_eq!(bytes(6664), "6.51 KiB");
        assert_eq!(bytes(1023 << 20), "1 GiB");
        assert_eq!(bytes(512), "512 bytes");
        assert_eq!(ratio(5., 2.), "2.5 倍");
        assert_eq!(ratio(1.37, 1.), "多 37%");
        assert_eq!(ratio(1., 1.), "一樣");
        assert_eq!(ratio(99_999., 1.), "99,999 倍");
        assert_eq!(ratio(11_748_000., 1.), "1,175 萬倍");
        assert_eq!(ratio(3e9, 1.), "30 億倍");
        assert_eq!(percent(0.0004), "不到 0.1%");
        assert_eq!(flop(19_300_000_000.), "19.3 GFLOP");
        assert_eq!(sci(5.88e23), "5.88 × 10²³");
        assert_eq!(sci(9.999e9), "1.00 × 10¹⁰");
        assert_eq!(count(1_400_000_000_000), "1.4T");
        assert_eq!(count(100_000_000), "100M");
        assert_eq!(secs(0.42), "420 毫秒");
    }
}
