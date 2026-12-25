//! 模型設計台：調旋鈕設計一個語言模型，參數、記憶體、運算、速度都在這裡算，不連網。
//! 式子的出處寫在各自旁邊；公開模型（GPT-2、Llama 2、Llama 3）的參數量要一個都不差。
//! 這裡只管數字；旋鈕、寫在畫面上的字在 [`desk`]。電腦、手機同一份。

mod desk;

pub use desk::{Bad, Change, Desk, Fact, Kind, Knob, Part, Preset, View, PRESETS};

/// 位置編碼
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pos {
    /// 每個位置學一排數字
    Learned,
    Rope,
    Alibi,
    None,
}

/// 前饋種類
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ffw {
    /// 照種類：GELU、ReLU² 是四倍；SwiGLU 是三分之八倍再往上湊整
    Auto,
    /// 寬度的幾個半倍
    Halves(u8),
}

/// 正規化和偏移：跟著起點走，不是旋鈕
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// 都沒有要學的
    Bare,
    /// LayerNorm，每個矩陣都帶偏移
    Gpt,
    /// RMSNorm，沒有偏移
    Llama,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    pub style: Style,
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
    /// RoPE 要兩兩一組，每頭的寬度是單數
    Odd,
}

/// 參數放在哪
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Params {
    pub vocab: u128,
    pub pos: u128,
    pub attn: u128,
    pub ffn: u128,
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

/// 訓練一次放幾段文字（每段都是整個上下文）
pub const BATCH: u128 = 8;
/// 參數和訓練資料的比：一個參數配幾個 token（Chinchilla，arXiv 2203.15556）
pub const TOKENS_PER_PARAM: u128 = 20;
/// 權重比這小，卡住速度的就不是讀記憶體
pub const TOO_SMALL: u128 = 100_000_000;

/// 拿來估速度的機器：讀記憶體多快、有多少記憶體。都是假設，畫面上要寫明
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Machine {
    pub name: &'static str,
    /// GB/s，十進位
    pub gbps: f64,
    /// GiB
    pub mem: u32,
}

pub const MAC: Machine = Machine {
    name: "M5 Max",
    gbps: 614.,
    mem: 128,
};
/// Snapdragon 8 Elite Gen 5 配 LPDDR5X
pub const PHONE: Machine = Machine {
    name: "手機",
    gbps: 84.8,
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
        ];
        if all.contains(&0) || self.ffw == Ffw::Halves(0) {
            Err(Fault::Zero)
        } else if !self.width.is_multiple_of(self.heads) {
            Err(Fault::Split)
        } else if self.pos == Pos::Rope && !(self.width / self.heads).is_multiple_of(2) {
            Err(Fault::Odd)
        } else if !self.heads.is_multiple_of(self.kv) {
            Err(Fault::Kv)
        } else {
            Ok(())
        }
    }

    /// 每個頭分到的寬度
    pub fn head(&self) -> u128 {
        u128::from(self.width) / u128::from(self.heads.max(1))
    }

    /// 前饋中間那層多寬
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

    pub fn params(&self) -> Params {
        let [l, d, kv, t, v] =
            [self.layers, self.width, self.kv, self.context, self.vocab].map(u128::from);
        let (f, shared, gpt) = (self.ffn_width(), kv * self.head(), self.style == Style::Gpt);
        let (attn_bias, ffn_bias) = if gpt {
            (2 * d + 2 * shared, (self.ffn.mats() - 1) * f + d)
        } else {
            (0, 0)
        };
        Params {
            vocab: v * d,
            pos: if self.pos == Pos::Learned { t * d } else { 0 },
            attn: l * (2 * d * d + 2 * d * shared + attn_bias),
            ffn: l * (self.ffn.mats() * d * f + ffn_bias),
            norm: (2 * l + 1) * d * self.norm_each(),
            out: if self.tie { 0 } else { v * d },
        }
    }

    /// 一次正規化，每格幾個要學的數
    fn norm_each(&self) -> u128 {
        match self.style {
            Style::Bare => 0,
            Style::Gpt => 2,
            Style::Llama => 1,
        }
    }

    /// 每個 token 真的會乘到的參數：只拿來查表的不算
    pub fn active(&self) -> u128 {
        let p = self.params();
        p.total() - p.pos - if self.tie { 0 } else { p.vocab }
    }

    /// 權重檔幾 byte
    pub fn weights(&self) -> u128 {
        (self.params().total() * u128::from(self.bits)).div_ceil(8)
    }

    /// KV 一個數幾 byte：權重壓到 8、4 位元時 KV 還是用 16 位元
    pub fn kv_bytes(&self) -> u128 {
        if self.bits >= 32 {
            4
        } else {
            2
        }
    }

    /// 每多記一個 token，KV 多幾 byte
    pub fn kv_token(&self) -> u128 {
        2 * u128::from(self.layers) * u128::from(self.kv) * self.head() * self.kv_bytes()
    }

    /// 上下文寫滿時的 KV
    pub fn kv_full(&self) -> u128 {
        self.kv_token() * u128::from(self.context)
    }

    /// 訓練記憶體三塊：權重和優化器、中間結果、每個字的分數
    /// - 每個參數 16 byte：ZeRO 3.1 節（arXiv 1910.02054）
    /// - 每層每格 34 byte：Korthikanti 式 1（arXiv 2205.05198），不存注意力表的那半
    /// - 分數和它的梯度各 4 byte
    pub fn train_memory(&self) -> [u128; 3] {
        let [l, d, t, v] = [self.layers, self.width, self.context, self.vocab].map(u128::from);
        [
            16 * self.params().total(),
            34 * l * t * BATCH * d,
            8 * BATCH * t * v,
        ]
    }

    /// 訓練時每個 token 幾次運算：PaLM 附錄 B（arXiv 2204.02311）的 6N + 12LHQT，H × Q 就是寬度
    pub fn train_ops(&self) -> u128 {
        3 * self.write_ops()
    }

    /// 寫一個 token 幾次運算，上下文寫滿時：只有往前算，是訓練的三分之一
    pub fn write_ops(&self) -> u128 {
        2 * self.active()
            + 4 * u128::from(self.layers) * u128::from(self.width) * u128::from(self.context)
    }

    /// 要多少 token 的資料
    pub fn data(&self) -> u128 {
        TOKENS_PER_PARAM * self.params().total()
    }

    /// 讀記憶體的速度上限：每寫一個 token 要把權重和 KV 讀一遍
    pub fn speed(&self, m: Machine) -> Speed {
        let read = self.weights() + self.kv_full();
        if read > u128::from(m.mem) << 30 {
            Speed::TooBig
        } else if self.weights() < TOO_SMALL {
            Speed::Small
        } else {
            Speed::AtMost(m.gbps * 1e9 / read as f64)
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
        ] {
            *n = (*n).max(1);
        }
        c.bits = if c.bits == 0 { 16 } else { c.bits };
        if c.ffw == Ffw::Halves(0) {
            c.ffw = Ffw::Auto;
        }
        if matches!(c.check(), Err(Fault::Split | Fault::Odd)) {
            let ok = |h: &u32| {
                c.width.is_multiple_of(*h)
                    && (c.pos != Pos::Rope || (c.width / h).is_multiple_of(2))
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

    #[test]
    fn llama3_kv_is_exactly_one_gib() {
        let c = preset("llama3");
        assert_eq!((c.context, c.bits), (8192, 16));
        assert_eq!(c.kv_token(), 128 << 10);
        assert_eq!(c.kv_full(), 1 << 30);
        // 每頭自己一份的 Llama 2 是四倍
        assert_eq!(preset("llama2").kv_token(), 512 << 10);
        // 權重壓小，KV 不會跟著變
        assert_eq!(Config { bits: 4, ..c }.kv_full(), 1 << 30);
        assert_eq!(Config { bits: 32, ..c }.kv_full(), 2 << 30);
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
    }

    #[test]
    fn speed_only_where_it_means_something() {
        let Speed::AtMost(v) = preset("llama3").speed(MAC) else {
            panic!("放得下")
        };
        assert!((v - 35.84).abs() < 0.05, "{v}");
        assert_eq!(preset("llama3").speed(PHONE), Speed::TooBig);
        assert_eq!(preset("base").speed(MAC), Speed::Small);
        let four = Config {
            bits: 4,
            ..preset("llama3")
        };
        assert!(matches!(four.speed(PHONE), Speed::AtMost(_)));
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
            (Config { heads: 0, ..c }, Fault::Zero),
        ];
        for (c, why) in cases {
            assert_eq!(c.check(), Err(why));
            assert_eq!(c.fixed().check(), Ok(()), "{c:?}");
        }
    }

    /// 什麼數字都不溢位、不除以零
    #[test]
    fn extremes_do_not_panic() {
        let edge = [0, 1, 3, 4096, u32::MAX];
        for n in edge {
            for heads in edge {
                for (pos, ffn, style) in [
                    (Pos::Learned, Ffn::SwiGlu, Style::Gpt),
                    (Pos::Rope, Ffn::Gelu, Style::Llama),
                ] {
                    let c = Config {
                        layers: n,
                        width: n,
                        heads,
                        kv: heads,
                        pos,
                        ffn,
                        ffw: Ffw::Halves(255),
                        context: n,
                        vocab: n,
                        tie: false,
                        bits: 32,
                        style,
                    };
                    let _ = (c.params().total(), c.train_memory(), c.train_ops());
                    let _ = (c.kv_full(), c.data(), c.speed(PHONE), c.weights());
                    assert_eq!(c.fixed().check(), Ok(()), "{c:?}");
                }
            }
        }
    }
}
