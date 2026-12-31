//! 模型設計台：調旋鈕設計一個語言模型，參數、記憶體、運算、速度都在這裡算，不連網。
//! 式子的出處寫在各自旁邊；公開模型（GPT-2、Llama 2、Llama 3、Mixtral）的參數量要一個都不差。
//! 這裡只管模型本身的數字；FLOPs 拆解、roofline、縮放定律、多卡在 [`deep`]；
//! 旋鈕、寫在畫面上的字在 [`desk`]。電腦、手機同一份。

/// 程式練習（#1210）：自己寫 Python 小題，後端沙箱跑、沙箱外判（電腦、手機同一份）
pub mod code;
mod deep;
mod desk;
/// LLM 全圖和課頁（#1195）：全圖、一課的內容、開著哪課、每課撥過的設計台（電腦、手機同一份）
pub mod map;
/// 跑自己的模型：選檔讀進來、生成、每一步拆開看，畫面要的字和數都在這裡（電腦、手機同一份）
pub mod own;
pub mod parts;
/// 跑自己訓練的模型：讀 safetensors、前向、取樣、拆開看
pub mod run;
/// 送去訓練：設計台的設定送到家裡的訓練機，看進度、取消、練好的拿來寫字
pub mod train;

pub use deep::{Bound, Cards, Fit, Load, Roof, CHINCHILLA};
pub use desk::{
    settings, Bad, Change, CmpRow, Compare, Desk, Fact, FlopRow, Flops, Kind, Knob, Part, Preset,
    Setting, View, EXPORT_KEYS, PRESETS, ROOF,
};

/// 位置編碼
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Pos {
    /// 每個位置學一排數字
    Learned,
    Rope,
    Alibi,
    None,
}

/// 前饋種類
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Ffn {
    Gelu,
    SwiGlu,
    Relu2,
}

impl Ffn {
    /// 每層幾個矩陣：SwiGLU 多一個當閘門
    fn mats(self) -> u128 {
        if self == Ffn::SwiGlu {
            3
        } else {
            2
        }
    }
}

/// 前饋寬度
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Ffw {
    /// 照種類：GELU、ReLU² 是四倍；SwiGLU 是三分之八倍再往上湊整
    Auto,
    /// 寬度的幾個半倍
    Halves(u8),
}

/// 正規化種類
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Norm {
    /// RMSNorm：每格一個縮放
    Rms,
    /// LayerNorm：每格一個縮放、一個偏移
    Layer,
    /// 有做正規化，但沒有要學的數
    Plain,
}

impl Norm {
    /// 每格幾個要學的數
    fn each(self) -> u128 {
        match self {
            Norm::Rms => 1,
            Norm::Layer => 2,
            Norm::Plain => 0,
        }
    }
}

/// 訓練怎麼跑：只影響訓練和多卡那幾個數字，不改模型
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Train {
    /// 訓練幾百萬個 token；0 是照 Chinchilla 的 20 × 參數
    pub mtokens: u32,
    /// 每張卡一次放幾段（micro-batch），每段都是整個上下文
    pub micro: u32,
    pub gpus: u32,
    /// 每張卡幾 GiB
    pub gpu_mem: u32,
    /// 張量平行：一個矩陣切給幾張卡
    pub tp: u32,
    /// 管線平行：層切成幾段
    pub pp: u32,
    /// ZeRO 第幾階段；0 是不切
    pub zero: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Config {
    pub layers: u32,
    pub width: u32,
    pub heads: u32,
    pub kv: u32,
    pub pos: Pos,
    pub ffn: Ffn,
    pub ffw: Ffw,
    pub context: u32,
    pub vocab: u32,
    /// 輸入、輸出共用一張詞表
    pub tie: bool,
    /// 權重一個幾位元
    pub bits: u32,
    /// KV 快取一個數幾位元
    pub kv_bits: u32,
    pub norm: Norm,
    /// Post-LN：正規化放在殘差加完之後；否則是 Pre-LN
    pub post: bool,
    /// 算注意力分數前，Q、K 各自先正規化
    pub qk_norm: bool,
    /// 線性層帶偏移
    pub bias: bool,
    /// MoE 的專家數；1 是一般的前饋（dense）
    pub experts: u32,
    /// 每個 token 用幾個專家
    pub top_k: u32,
    /// 每個 token 都會用到的共享專家
    pub shared: u32,
    /// MLA 的潛在維度是每頭寬度的幾倍；0 是不用 MLA
    pub mla: u32,
    /// 滑動窗長；0 是不用
    pub window: u32,
    /// 每幾層有一層看整個上下文（長窗）；0 是全部短窗
    pub every: u32,
    pub train: Train,
}

/// 為什麼不能用
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// 有一項是 0
    Zero,
    /// 寬度分不平
    Split,
    /// KV 頭數不是頭數的因數
    Kv,
    /// RoPE 要兩兩一組，要轉的那幾格是單數
    Odd,
    /// 每次用的專家比專家還多
    TopK,
}

/// 參數放在哪
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Params {
    pub vocab: u128,
    pub pos: u128,
    pub attn: u128,
    /// 前饋，MoE 時是全部專家加路由
    pub ffn: u128,
    /// 每層的正規化、最後一個、QK-norm、MLA 潛在向量的正規化
    pub norm: u128,
    pub out: u128,
}

impl Params {
    pub fn all(&self) -> [u128; 6] {
        [
            self.vocab, self.pos, self.attn, self.ffn, self.norm, self.out,
        ]
    }

    pub fn total(&self) -> u128 {
        self.all().iter().sum()
    }
}

/// 換到、賠掉下面永遠寫著的那句
pub const HONEST: &str = "這裡只有算得出來的。會不會變聰明，要實際訓練過才知道。";

/// 參數和訓練資料的比：一個參數配幾個 token（Chinchilla，arXiv 2203.15556）
pub const TOKENS_PER_PARAM: u128 = 20;
/// 權重比這小，卡住速度的就不是讀記憶體
pub const TOO_SMALL: u128 = 100_000_000;

/// 拿來估速度的機器：讀記憶體多快、算多快、有多少記憶體。都是假設，畫面上要寫明
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Machine {
    pub name: &'static str,
    /// GB/s，十進位
    pub gbps: f64,
    /// F16 矩陣乘法每秒幾兆次（TFLOP/s）
    pub tflops: f64,
    /// 算力是怎麼來的
    pub tflops_from: &'static str,
    /// GiB
    pub mem: u32,
}

/// 算力：llama.cpp 處理提示（pp）時是算力瓶頸，2 × 參數 × 每秒 token 數 ≈ 42.6 TFLOP/s（F16），
/// 出處 github.com/ggml-org/llama.cpp/discussions/4167
pub const MAC: Machine = Machine {
    name: "M5 Max",
    gbps: 614.,
    tflops: 42.6,
    tflops_from: "llama.cpp 處理提示（F16）推得",
    mem: 128,
};
/// Snapdragon 8 Elite Gen 5 配 LPDDR5X。算力沒量過：借 M4（10 核）llama.cpp pp 推得的 3.1 TFLOP/s
pub const PHONE: Machine = Machine {
    name: "手機",
    gbps: 84.8,
    tflops: 3.1,
    tflops_from: "沒量過，借 M4（10 核）llama.cpp 推得的同一級",
    mem: 12,
};

/// 每秒幾個 token
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Speed {
    AtMost(f64),
    /// 模型太小，這個算法不準
    Small,
    /// 記憶體放不下
    TooBig,
}

impl Config {
    pub fn check(&self) -> Result<(), Fault> {
        let all = [
            self.layers,
            self.width,
            self.heads,
            self.kv,
            self.context,
            self.vocab,
            self.bits,
            self.kv_bits,
            self.experts,
            self.top_k,
        ];
        // 寬度 1 配前饋半倍 1 這種也會算出 0 寬
        if all.contains(&0) || self.ffw == Ffw::Halves(0) || self.ffn_width() == 0 {
            Err(Fault::Zero)
        } else if !self.width.is_multiple_of(self.heads) {
            Err(Fault::Split)
        } else if self.pos == Pos::Rope && !self.rope_ok() {
            Err(Fault::Odd)
        } else if !self.heads.is_multiple_of(self.kv) {
            Err(Fault::Kv)
        } else if self.top_k > self.experts {
            Err(Fault::TopK)
        } else {
            Ok(())
        }
    }

    /// 每個頭分到的寬度 d_h
    pub fn head(&self) -> u128 {
        u128::from(self.width) / u128::from(self.heads.max(1))
    }

    /// RoPE 轉的那幾格：一般是整頭；MLA 另外拉出一半來轉（DeepSeek-V2 的 d_h^R）
    pub fn rope_dim(&self) -> u128 {
        if self.mla > 0 {
            self.head() / 2
        } else {
            self.head()
        }
    }

    fn rope_ok(&self) -> bool {
        let r = self.rope_dim();
        r > 0 && r.is_multiple_of(2)
    }

    /// MLA 另外帶位置的那幾格；不用 MLA 或不用 RoPE 時是 0
    pub fn mla_rope(&self) -> u128 {
        if self.mla > 0 && self.pos == Pos::Rope {
            self.head() / 2
        } else {
            0
        }
    }

    /// MLA 的潛在維度 d_c
    pub fn latent(&self) -> u128 {
        u128::from(self.mla) * self.head()
    }

    /// 前饋中間那層多寬（MoE 時是每個專家的）
    pub fn ffn_width(&self) -> u128 {
        let d = u128::from(self.width);
        match (self.ffw, self.ffn) {
            (Ffw::Halves(n), _) => d * u128::from(n) / 2,
            // Llama 的做法：三個矩陣，取 8/3 倍參數才跟四倍的兩個矩陣差不多，再湊成整數倍（llama2.c 的 model.py）
            (Ffw::Auto, Ffn::SwiGlu) => {
                let round = match self.width {
                    0..=127 => 4,
                    128..=1023 => 32,
                    _ => 256,
                };
                (8 * d / 3).div_ceil(round) * round
            }
            (Ffw::Auto, _) => 4 * d,
        }
    }

    /// 一層注意力裡，算出 Q、K、V 的矩陣（含偏移）
    pub fn attn_in(&self) -> u128 {
        let [d, h, kv] = [self.width, self.heads, self.kv].map(u128::from);
        let hd = self.head();
        let b = u128::from(self.bias);
        if self.mla == 0 {
            return 2 * d * kv * hd + d * d + b * (d + 2 * kv * hd);
        }
        // MLA（DeepSeek-V2，arXiv 2405.04434 第 2.1 節），Q 不壓縮（同 V2-Lite）：
        // W_Q：d → H × (d_h + d_r)；W_DKV：d → d_c + d_r；W_UK、W_UV：d_c → H × d_h 各一個
        let (dc, dr) = (self.latent(), self.mla_rope());
        d * h * (hd + dr)
            + d * (dc + dr)
            + 2 * dc * h * hd
            + b * (h * (hd + dr) + dc + dr + 2 * h * hd)
    }

    /// 一層注意力的輸出投影 W_O（含偏移）
    pub fn attn_out(&self) -> u128 {
        let d = u128::from(self.width);
        d * d + u128::from(self.bias) * d
    }

    /// 一個專家（dense 時就是整個前饋）幾個參數
    pub fn expert(&self) -> u128 {
        let (d, f) = (u128::from(self.width), self.ffn_width());
        self.ffn.mats() * d * f + u128::from(self.bias) * ((self.ffn.mats() - 1) * f + d)
    }

    /// 路由：每層一個 d × E 的矩陣，算每個專家的分數；dense 沒有
    pub fn router(&self) -> u128 {
        if self.experts > 1 {
            u128::from(self.width) * u128::from(self.experts)
        } else {
            0
        }
    }

    /// 每層幾個正規化：Pre-LN 最後還有一個，Post-LN 沒有
    pub fn norms(&self) -> u128 {
        2 * u128::from(self.layers) + u128::from(!self.post)
    }

    pub fn params(&self) -> Params {
        let [l, d, t, v] = [self.layers, self.width, self.context, self.vocab].map(u128::from);
        let each = self.norm.each();
        let routed = u128::from(self.experts) + u128::from(self.shared);
        let qk = if self.qk_norm {
            2 * (self.head() + self.mla_rope()) * each
        } else {
            0
        };
        Params {
            vocab: v * d,
            pos: if self.pos == Pos::Learned { t * d } else { 0 },
            attn: l * (self.attn_in() + self.attn_out()),
            ffn: l * (routed * self.expert() + self.router()),
            norm: self.norms() * d * each + l * (qk + self.latent() * each),
            out: if self.tie { 0 } else { v * d },
        }
    }

    /// 沒被選到的專家：每層 n_experts − top_k 個
    fn idle(&self) -> u128 {
        let idle = u128::from(self.experts.saturating_sub(self.top_k));
        u128::from(self.layers) * idle * self.expert()
    }

    /// 每個 token 碰得到的參數（含查表的詞表）：MoE 只算選到的專家
    pub fn per_token(&self) -> u128 {
        self.params().total() - self.idle()
    }

    /// 每個 token 真的會乘到的參數：只拿來查表的不算
    pub fn active(&self) -> u128 {
        self.per_token() - self.lookup()
    }

    /// 只拿來查表的參數：每個 token 讀一列，不用整張讀。詞表跟輸出層綁在一起時，輸出要整張乘，不算
    fn lookup(&self) -> u128 {
        let p = self.params();
        p.pos + if self.tie { 0 } else { p.vocab }
    }

    /// 權重檔幾 byte
    pub fn weights(&self) -> u128 {
        (self.params().total() * u128::from(self.bits)).div_ceil(8)
    }

    /// 每層每個 token 存幾個數：一般是 K、V 各 n_kv_heads × d_h；MLA 只存 d_c + d_r
    pub fn kv_elems(&self) -> u128 {
        if self.mla > 0 {
            self.latent() + self.mla_rope()
        } else {
            2 * u128::from(self.kv) * self.head()
        }
    }

    /// 幾層看整個上下文：不用滑動窗就是全部；有的話每 `every` 層一層，最後一層一定是長窗
    pub fn globals(&self) -> u128 {
        let l = u128::from(self.layers);
        match (self.window, self.every) {
            (0, _) => l,
            (_, 0) => 0,
            (_, n) => l.div_ceil(u128::from(n)),
        }
    }

    /// 讀到第 t 個 token 時，所有層加起來看得到幾個 token
    pub fn reach(&self, t: u128) -> u128 {
        let g = self.globals();
        g * t + (u128::from(self.layers) - g) * t.min(u128::from(self.window))
    }

    /// 每多記一個 token，KV 多幾 byte（還沒碰到窗長時）
    pub fn kv_token(&self) -> u128 {
        (u128::from(self.layers) * self.kv_elems() * u128::from(self.kv_bits)).div_ceil(8)
    }

    /// 記了 t 個 token 時的 KV：短窗層只留最近窗長那麼多
    pub fn kv_at(&self, t: u128) -> u128 {
        (self.kv_elems() * u128::from(self.kv_bits) * self.reach(t)).div_ceil(8)
    }

    /// 上下文寫滿時的 KV
    pub fn kv_full(&self) -> u128 {
        self.kv_at(self.context.into())
    }

    /// 訓練記憶體三塊：權重和優化器、中間結果、每個字的分數
    /// - 每個參數 16 byte：ZeRO 3.1 節（arXiv 1910.02054）
    /// - 每層每格 34 byte：Korthikanti 式 1（arXiv 2205.05198），不存注意力表的那半
    /// - 分數和它的梯度各 4 byte
    pub fn train_memory(&self) -> [u128; 3] {
        let [l, d, t, v, b] = [
            self.layers,
            self.width,
            self.context,
            self.vocab,
            self.train.micro,
        ]
        .map(u128::from);
        [
            16 * self.params().total(),
            34 * l * t * b * d,
            8 * b * t * v,
        ]
    }

    /// 注意力分數那一維 Q·K 有幾格、乘到 V 那一維有幾格（MLA 的 Q、K 多帶 d_r）
    pub fn qk_dims(&self) -> (u128, u128) {
        (self.head() + self.mla_rope(), self.head())
    }

    /// 讀到第 t 個 token 時，QKᵀ 和 AV 加起來幾次運算
    fn mix(&self, t: u128) -> u128 {
        let (qk, v) = self.qk_dims();
        2 * u128::from(self.heads) * (qk + v) * self.reach(t)
    }

    /// 訓練時每個 token 幾次運算：PaLM 附錄 B（arXiv 2204.02311）的 6N + 12LHQT，H × Q 就是寬度
    pub fn train_ops(&self) -> u128 {
        3 * self.write_ops()
    }

    /// 寫一個 token 幾次運算，上下文寫滿時：只有往前算，是訓練的三分之一
    pub fn write_ops(&self) -> u128 {
        2 * self.active() + self.mix(self.context.into())
    }

    /// 算力最省要多少 token 的資料
    pub fn data(&self) -> u128 {
        TOKENS_PER_PARAM * self.params().total()
    }

    /// 這次要訓練幾個 token：沒指定就照算力最省的
    pub fn tokens(&self) -> u128 {
        match self.train.mtokens {
            0 => self.data(),
            m => u128::from(m) * 1_000_000,
        }
    }

    /// 一次寫 b 段時，平均要讀幾 byte 的權重：查表的那幾張只讀一列，小到不計；MoE 只讀選到的專家，
    /// 路由平均分配時 b 段一起選到的專家是 E × (1 − (1 − k/E)^b) 個
    pub fn read_weights(&self, b: f64) -> f64 {
        let all = self.params().total() - self.lookup();
        if self.experts <= 1 {
            return all as f64 * f64::from(self.bits) / 8.;
        }
        let e = f64::from(self.experts);
        let hit = e * (1. - (1. - f64::from(self.top_k) / e).powf(b));
        let routed = u128::from(self.layers) * u128::from(self.experts) * self.expert();
        let rest = (all - routed) as f64;
        let n = rest + f64::from(self.layers) * hit * self.expert() as f64;
        n * f64::from(self.bits) / 8.
    }

    /// 讀記憶體的速度上限：每寫一個 token 要把會乘到的權重（MoE 只讀選到的）和 KV 讀一遍
    pub fn speed(&self, m: Machine) -> Speed {
        let need = self.weights() + self.kv_full();
        if need > u128::from(m.mem) << 30 {
            Speed::TooBig
        } else if self.weights() < TOO_SMALL {
            Speed::Small
        } else {
            Speed::AtMost(m.gbps * 1e9 / (self.read_weights(1.) + self.kv_full() as f64))
        }
    }

    /// 最接近、可以用的一份：先換頭數，再換 KV 頭數
    pub fn fixed(&self) -> Config {
        let mut c = *self;
        for n in [
            &mut c.layers,
            &mut c.width,
            &mut c.heads,
            &mut c.kv,
            &mut c.context,
            &mut c.vocab,
            &mut c.experts,
            &mut c.top_k,
        ] {
            *n = (*n).max(1);
        }
        for n in [&mut c.bits, &mut c.kv_bits] {
            if *n == 0 {
                *n = 16;
            }
        }
        // 寬度 1 配前饋半倍 1 也算出 0 寬：改回照種類的寬度
        if c.ffw == Ffw::Halves(0) || c.ffn_width() == 0 {
            c.ffw = Ffw::Auto;
        }
        if matches!(c.check(), Err(Fault::Split | Fault::Odd)) {
            let ok = |h: &u32| {
                let t = Config { heads: *h, ..c };
                c.width.is_multiple_of(*h) && (c.pos != Pos::Rope || t.rope_ok())
            };
            let near = (desk::HEADS.into_iter().filter(ok)).min_by_key(|h| h.abs_diff(c.heads));
            match near {
                Some(h) => c.heads = h,
                // 寬度本身是單數，RoPE 怎麼分都不行
                None => c.pos = Pos::None,
            }
            if !c.width.is_multiple_of(c.heads) {
                c.heads = 1;
            }
        }
        if !c.heads.is_multiple_of(c.kv) {
            let near = factors(c.heads).min_by_key(|k| k.abs_diff(c.kv));
            c.kv = near.unwrap_or(1);
        }
        c.top_k = c.top_k.min(c.experts);
        c
    }
}

/// 因數，小到大；頭數只有幾十，不用快
fn factors(n: u32) -> impl Iterator<Item = u32> {
    (1..=n.min(4096)).filter(move |k| n.is_multiple_of(*k))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(key: &str) -> Config {
        PRESETS.iter().find(|p| p.key == key).unwrap().config
    }

    /// 跟公布的參數量比，一個都不能差
    #[test]
    fn params_match_the_published_models() {
        for (key, n) in [
            ("letters", 13_328),
            ("gpt2", 124_439_808),
            ("llama2", 6_738_415_616),
            ("llama3", 8_030_261_248),
            ("mixtral", 46_702_792_704),
        ] {
            assert_eq!(preset(key).params().total(), n, "{key}");
        }
        // llama2.c 的 stories15M：同一副身材配 32000 的詞表
        let big = Config {
            vocab: 32000,
            ..preset("base")
        };
        assert_eq!(big.params().total(), 15_191_712);
        assert_eq!(preset("base").params().total(), 7_155_360);
        assert_eq!(preset("teller").params().total(), 260_032);
    }

    /// Mixtral 8x7B（mistralai/Mixtral-8x7B-v0.1 的 config.json：d 4096、32 層、32 頭、8 個 KV 頭、
    /// 每個專家 d_ff 14336、8 個專家選 2 個、詞表 32000、不共用）。
    /// - 總參數：Hugging Face 模型 API 的 safetensors 合計 46,702,792,704（全是 BF16）
    /// - 每 token 用到 12.9B：Mistral 官方發表文「12.9B parameters per token」，
    ///   論文（arXiv 2401.04088）寫約 13B active
    #[test]
    fn mixtral_total_and_per_token() {
        let c = preset("mixtral");
        assert_eq!(c.per_token(), 12_879_925_248);
        assert_eq!((c.per_token() as f64 / 1e9 * 10.).round(), 129.);
        // 每層一個 4096 × 8 的路由
        assert_eq!(c.router(), 32_768);
        // 兩個專家等於前饋寬一倍的 dense，多的只有路由那一點點
        let dense = Config {
            experts: 1,
            top_k: 1,
            ffw: Ffw::Halves(14),
            ..c
        };
        assert_eq!(c.active() - dense.active(), 32 * 32_768);
        assert_eq!(dense.kv_token(), c.kv_token());
        // 共享專家每個 token 都算
        let shared = Config { shared: 1, ..c };
        assert_eq!(shared.per_token() - c.per_token(), 32 * c.expert());
    }

    /// MLA 的 KV：DeepSeek-V2（deepseek-ai/DeepSeek-V2 的 config.json：60 層、128 頭、
    /// qk_nope_head_dim 128、qk_rope_head_dim 64、kv_lora_rank 512）
    /// - 每層每 token 存 d_c + d_r = 576 個數，論文表 1 說等於只有 2.25 組的 GQA
    /// - 跟 DeepSeek 67B（95 層、64 頭、8 個 KV 頭、d_h 128）比，論文寫 KV 少 93.3%：
    ///   V2 的 KV 平均壓到每個數 6 位元，67B 是 16 位元
    #[test]
    fn mla_kv_matches_deepseek_v2() {
        let v2 = Config {
            layers: 60,
            width: 16384,
            heads: 128,
            kv: 128,
            mla: 4,
            ..preset("llama2")
        };
        assert_eq!((v2.head(), v2.latent(), v2.mla_rope()), (128, 512, 64));
        assert_eq!(v2.kv_elems(), 576);
        // 576 = 2.25 組 × K、V 兩份 × 128
        assert_eq!(v2.kv_elems() * 4, 9 * 2 * 128);
        let mha = Config { mla: 0, ..v2 };
        assert_eq!(mha.kv_elems() * 10_000 / v2.kv_elems(), 568_888);
        let ds67 = Config {
            layers: 95,
            width: 8192,
            heads: 64,
            kv: 8,
            ..preset("llama2")
        };
        assert_eq!(ds67.head(), 128);
        let (old, new) = (ds67.kv_token() * 8, v2.kv_elems() * 60 * 6);
        assert_eq!((old, new), (3_112_960, 207_360));
        assert_eq!(((1. - new as f64 / old as f64) * 1000.).round(), 933.);
        // 不用 RoPE 就不另外帶那 64 格
        assert_eq!(
            Config {
                pos: Pos::None,
                ..v2
            }
            .kv_elems(),
            512
        );
    }

    /// MLA 每層的參數：照 DeepSeek-V2-Lite 的權重形狀（d 2048、16 頭、d_h 128、d_c 512、d_r 64、
    /// Q 不壓縮）：q_proj 2048×3072、kv_a_proj 2048×576、kv_a_layernorm 512、kv_b_proj 512×4096、o_proj 2048×2048
    #[test]
    fn mla_params_follow_v2_lite_shapes() {
        let c = Config {
            layers: 1,
            width: 2048,
            heads: 16,
            kv: 16,
            mla: 4,
            ..preset("llama2")
        };
        assert_eq!(c.attn_in(), 2048 * 3072 + 2048 * 576 + 512 * 4096);
        assert_eq!(c.attn_out(), 2048 * 2048);
        let p = c.params();
        assert_eq!(p.norm, 3 * 2048 + 512);
    }

    #[test]
    fn llama3_kv_is_exactly_one_gib() {
        let c = preset("llama3");
        assert_eq!((c.context, c.bits, c.kv_bits), (8192, 16, 16));
        assert_eq!(c.kv_token(), 128 << 10);
        assert_eq!(c.kv_full(), 1 << 30);
        // 每頭自己一份的 Llama 2 是四倍
        assert_eq!(preset("llama2").kv_token(), 512 << 10);
        // 權重壓小，KV 不會跟著變；KV 自己壓才會
        assert_eq!(Config { bits: 4, ..c }.kv_full(), 1 << 30);
        assert_eq!(Config { kv_bits: 8, ..c }.kv_full(), 512 << 20);
        assert_eq!(Config { kv_bits: 4, ..c }.kv_full(), 256 << 20);
    }

    /// 滑動窗：短窗層只留窗長那麼多；最後一層一定是長窗
    #[test]
    fn sliding_window_caps_the_kv() {
        let c = Config {
            window: 1024,
            every: 4,
            ..preset("llama3")
        };
        // 32 層、每 4 層一層長窗：8 層記 8192，24 層記 1024
        assert_eq!(c.globals(), 8);
        assert_eq!(c.kv_full(), 4096 * (8 * 8192 + 24 * 1024));
        // 窗還沒滿的時候跟沒開一樣
        assert_eq!(c.kv_at(512), preset("llama3").kv_at(512));
        let all = Config { every: 0, ..c };
        assert_eq!(all.kv_full(), 4096 * 32 * 1024);
        assert_eq!(Config { layers: 6, ..c }.globals(), 2);
        // 窗比上下文長，等於沒開
        let long = Config {
            window: 16384,
            ..all
        };
        assert_eq!(long.kv_full(), preset("llama3").kv_full());
        // 注意力的運算也只算看得到的
        let base = preset("llama3");
        assert!(all.write_ops() < base.write_ops());
        assert_eq!(
            base.write_ops() - all.write_ops(),
            4 * 4096 * 32 * (8192 - 1024)
        );
    }

    /// 正規化：LayerNorm 每格兩個（縮放和偏移），RMSNorm 一個；Post-LN 少最後那個
    #[test]
    fn norm_kinds_count_right() {
        let c = preset("base");
        let (l, d) = (6, 288);
        assert_eq!(c.params().norm, (2 * l + 1) * d);
        assert_eq!(
            Config {
                norm: Norm::Layer,
                ..c
            }
            .params()
            .norm,
            (2 * l + 1) * d * 2
        );
        assert_eq!(Config { post: true, ..c }.params().norm, 2 * l * d);
        assert_eq!(
            Config {
                norm: Norm::Plain,
                ..c
            }
            .params()
            .norm,
            0
        );
        // QK-norm：每層 Q、K 各一個，大小是每頭寬度（同 Qwen3）
        let qk = Config { qk_norm: true, ..c };
        assert_eq!(qk.params().norm - c.params().norm, l * 2 * 48);
        // 偏移：GPT-2 那種每個矩陣都帶
        let b = Config { bias: true, ..c };
        let f = c.ffn_width();
        assert_eq!(
            b.params().total() - c.params().total(),
            l * (2 * d + 2 * d + 2 * f + d)
        );
    }

    #[test]
    fn swiglu_width_rounds_like_llama() {
        for (width, f) in [
            (64, 172),
            (192, 512),
            (288, 768),
            (384, 1024),
            (4096, 11008),
        ] {
            let c = Config {
                width,
                ..preset("llama2")
            };
            assert_eq!(c.ffn_width(), f, "{width}");
        }
        assert_eq!(preset("llama3").ffn_width(), 14336);
        assert_eq!(preset("gpt2").ffn_width(), 3072);
    }

    #[test]
    fn small_file_and_ops() {
        let c = preset("letters");
        assert_eq!(Config { bits: 4, ..c }.weights(), 6664);
        // 不綁的時候，查表那張不算進運算
        let l = preset("llama3");
        assert_eq!(l.active(), 8_030_261_248 - 128_256 * 4096);
        assert_eq!(l.train_ops(), 6 * l.active() + 12 * 32 * 4096 * 8192);
        assert_eq!(l.write_ops(), 2 * l.active() + 4 * 32 * 4096 * 8192);
        assert_eq!(l.train_memory()[0], 16 * 8_030_261_248);
        assert_eq!(l.per_token(), l.params().total());
        // 學的位置表（GPT-2 是 1,024 × 768）也只拿來查表：扣掉；詞表跟輸出層共用，要乘，不扣
        let g = preset("gpt2");
        assert_eq!(g.params().pos, 786_432);
        assert_eq!(g.active(), 123_653_376);
        assert_eq!(g.write_ops(), 2 * 123_653_376 + 4 * 12 * 768 * 1024);
    }

    /// 中間結果每層每格 34 byte（Korthikanti 式 1）：寫死的數字，改了係數就紅
    #[test]
    fn activations_use_34_bytes() {
        // 34 × 32 層 × 8,192 × 1 段 × 4,096
        assert_eq!(preset("llama3").train_memory()[1], 36_507_222_016);
        // 34 × 6 層 × 512 × 8 段 × 288
        assert_eq!(preset("base").train_memory()[1], 240_648_192);
        // 每張卡那份照 TP 切：Llama 3 8B 起點 TP 2
        assert_eq!(preset("llama3").cards().act, 36_507_222_016. / 2.);
    }

    #[test]
    fn speed_only_where_it_means_something() {
        let Speed::AtMost(v) = preset("llama3").speed(MAC) else {
            panic!("放得下")
        };
        assert!((v - 38.18).abs() < 0.05, "{v}");
        assert_eq!(preset("llama3").speed(PHONE), Speed::TooBig);
        assert_eq!(preset("base").speed(MAC), Speed::Small);
        let four = Config {
            bits: 4,
            ..preset("llama3")
        };
        assert!(matches!(four.speed(PHONE), Speed::AtMost(_)));
        // MoE 寫一個 token 只讀選到的兩個專家：比讀全部快很多
        let m = preset("mixtral");
        let Speed::AtMost(moe) = m.speed(MAC) else {
            panic!("放得下")
        };
        let read = m.read_weights(1.) + m.kv_full() as f64;
        assert!((moe - 614e9 / read).abs() < 1e-9);
        assert!((m.read_weights(1.) - 2. * m.active() as f64).abs() < 1.);
        // 一次很多段，全部專家都會被選到
        let all = (m.params().total() - m.params().vocab) as f64;
        assert!((m.read_weights(1e6) - 2. * all).abs() < 1.);
    }

    // mutation：詞表照樣整張讀 → 每個字多搬 1 GB，速度和瓶頸都算錯（#1452，兩位老師抓到的）
    #[test]
    fn 查表的那張不用整張讀() {
        let l = preset("llama3");
        assert_eq!(l.read_weights(1.) as u128, 15_009_849_344);
        assert_eq!(l.weights(), 16_060_522_496, "放不放得下還是整份");
        // 詞表跟輸出層同一張：輸出要整張乘
        let tied = preset("base");
        assert_eq!(tied.read_weights(1.) as u128, tied.weights());
        // 學來的位置表也是查一列
        let g = preset("gpt2");
        assert_eq!(
            g.read_weights(1.) as u128,
            2 * (g.params().total() - 1024 * 768)
        );
    }

    #[test]
    fn odd_settings_say_why_and_have_a_way_out() {
        let c = preset("base");
        let cases = [
            (Config { heads: 7, ..c }, Fault::Split),
            (Config { kv: 4, ..c }, Fault::Kv),
            (
                Config {
                    width: 16,
                    heads: 16,
                    kv: 16,
                    ..c
                },
                Fault::Odd,
            ),
            // MLA 只轉一半：每頭 48 格轉 24 格可以，每頭 6 格轉 3 格不行
            (
                Config {
                    width: 288,
                    heads: 48,
                    kv: 48,
                    mla: 4,
                    ..c
                },
                Fault::Odd,
            ),
            (Config { heads: 0, ..c }, Fault::Zero),
            (
                Config {
                    experts: 2,
                    top_k: 4,
                    ..c
                },
                Fault::TopK,
            ),
        ];
        for (c, why) in cases {
            assert_eq!(c.check(), Err(why), "{c:?}");
            assert_eq!(c.fixed().check(), Ok(()), "{c:?}");
        }
        assert_eq!(Config { mla: 4, ..c }.check(), Ok(()));
        // 寬度 1、前饋半倍 1：算出 0 寬，修完要能用
        let thin = Config {
            width: 1,
            heads: 1,
            kv: 1,
            pos: Pos::None,
            ffw: Ffw::Halves(1),
            ..c
        };
        assert_eq!(thin.check(), Err(Fault::Zero));
        assert_eq!(thin.fixed().check(), Ok(()));
    }

    /// 什麼數字都不溢位、不除以零。專家、窗長這幾個選項最多到幾百，不用試到 u32 的頂
    #[test]
    fn extremes_do_not_panic() {
        let edge = [0, 1, 3, 4096, u32::MAX];
        for n in edge {
            for heads in edge {
                for (pos, ffn, norm, experts, mla) in [
                    (Pos::Learned, Ffn::SwiGlu, Norm::Layer, 1, 0),
                    (Pos::Rope, Ffn::Gelu, Norm::Rms, 256, 8),
                ] {
                    let c = Config {
                        layers: n,
                        width: n,
                        heads,
                        kv: heads,
                        pos,
                        ffn,
                        ffw: Ffw::Halves(16),
                        context: n,
                        vocab: n,
                        tie: false,
                        bits: 32,
                        kv_bits: n.min(16),
                        norm,
                        post: false,
                        qk_norm: true,
                        bias: true,
                        experts,
                        top_k: 8,
                        shared: 2,
                        mla,
                        window: n.min(8192),
                        every: 6,
                        train: Train {
                            mtokens: n,
                            micro: n.min(64),
                            gpus: n.min(1024),
                            gpu_mem: n.min(192),
                            tp: 8,
                            pp: 64,
                            zero: 3,
                        },
                    };
                    let _ = (c.params().total(), c.train_memory(), c.train_ops());
                    let _ = (c.kv_full(), c.data(), c.speed(PHONE), c.weights());
                    let _ = (
                        c.per_token(),
                        c.flops_token(),
                        c.flops_prompt(c.context.into()),
                    );
                    let _ = (c.roof(MAC), c.cards(), c.loss());
                    assert_eq!(c.fixed().check(), Ok(()), "{c:?}");
                }
            }
        }
    }
}
