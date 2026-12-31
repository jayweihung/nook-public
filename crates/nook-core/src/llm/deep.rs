//! 研發用的幾個算法：FLOPs 拆解、算術強度和 roofline、縮放定律、多卡切法。
//! 數字大（整段的 FLOPs、總運算量）的用 f64，只拿來看大小；參數、KV 這種要一個不差的在上一層用整數。

use super::{Config, Machine};

/// 一個 token 往前算一次：QKV 投影、QKᵀ、AV、輸出投影、前饋、正規化、輸出層
pub type Split = [f64; 7];

impl Config {
    /// 每一塊每個 token 幾次運算（乘、加各算一次），算到第 t 個 token 時
    fn flops_at(&self, reach: f64) -> Split {
        let l = f64::from(self.layers);
        let h = f64::from(self.heads);
        let (qk, v) = self.qk_dims();
        let p = self.params();
        let k = u128::from(self.top_k.min(self.experts)) + u128::from(self.shared);
        let ffn = k * self.expert() + self.router();
        [
            2. * l * self.attn_in() as f64,
            2. * h * qk as f64 * reach,
            2. * h * v as f64 * reach,
            2. * l * self.attn_out() as f64,
            2. * l * ffn as f64,
            2. * p.norm as f64,
            2. * f64::from(self.vocab) * f64::from(self.width),
        ]
    }

    /// 上下文寫滿時寫下一個 token（decode）：加起來就是 [`Config::write_ops`]
    pub fn flops_token(&self) -> Split {
        self.flops_at(self.reach(self.context.into()) as f64)
    }

    /// 一次讀進 n 個 token（prefill）：矩陣乘 n 次；注意力有因果遮罩，第 i 個只看前 i 個
    pub fn flops_prompt(&self, n: u128) -> Split {
        let mut s = self.flops_at(self.reach_sum(n));
        let n = n as f64;
        for (i, x) in s.iter_mut().enumerate() {
            if i != 1 && i != 2 {
                *x *= n;
            }
        }
        s
    }

    /// 讀到第 1、2、…、n 個 token 時，所有層看得到幾個加起來
    fn reach_sum(&self, n: u128) -> f64 {
        let (n, w) = (n as f64, f64::from(self.window));
        let g = self.globals() as f64;
        let local = f64::from(self.layers) - g;
        let tri = |x: f64| x * (x + 1.) / 2.;
        let short = if n <= w { tri(n) } else { tri(w) + (n - w) * w };
        g * tri(n) + local * short
    }

    /// 讀提示、寫字各卡在哪
    pub fn roof(&self, m: Machine) -> Roof {
        let peak = m.tflops * 1e12;
        let bw = m.gbps * 1e9;
        let ridge = peak / bw;
        let t = u128::from(self.context);
        let prompt = |n: u128| {
            let f: f64 = self.flops_prompt(n).iter().sum();
            (f, self.read_weights(n as f64) + self.kv_at(n) as f64)
        };
        let (pf, pb) = prompt(t);
        let prefill_flip = if pf / pb < ridge {
            None
        } else {
            Some(first(1, t.max(1), |n| {
                let (f, b) = prompt(n);
                f / b >= ridge
            }))
        };
        let token: f64 = self.flops_token().iter().sum();
        let kv = self.kv_full() as f64;
        let at = |b: f64| (b * token, self.read_weights(b) + b * kv);
        let (df, db) = at(1.);
        let ceiling = if kv > 0. { token / kv } else { f64::INFINITY };
        let flip = (ceiling > ridge).then(|| {
            first(1, 1 << 40, |b| {
                let (f, by) = at(b as f64);
                f / by >= ridge
            })
        });
        Roof {
            ridge,
            prefill: Load::new(pf, pb, peak, bw),
            prefill_flip,
            decode: Load::new(df, db, peak, bw),
            flip: flip.filter(|b| *b < 1 << 40),
            ceiling,
        }
    }

    /// 多卡訓練時每張卡要放多少
    pub fn cards(&self) -> Cards {
        let t = self.train;
        let (tp, pp) = (t.tp.max(1), t.pp.max(1));
        let dp = (t.gpus / (tp * pp)).max(1);
        let share = self.params().total() as f64 / f64::from(tp * pp);
        let [l, d, ctx, v, b] =
            [self.layers, self.width, self.context, self.vocab, t.micro].map(f64::from);
        let states = zero_states(share, f64::from(dp));
        // 1F1B 的第一段要留 PP 份 micro-batch、每份 L/PP 層，合起來還是 L 層那麼多
        let act = 34. * l * ctx * b * d / f64::from(tp);
        let logits = 8. * b * ctx * v / f64::from(tp);
        Cards {
            dp,
            share,
            states,
            act,
            logits,
            total: states[t.zero.min(3) as usize] + act + logits,
            mem: f64::from(t.gpu_mem) * f64::from(1u32 << 30),
        }
    }

    /// 縮放定律估的 loss：N 用總參數，D 用這次要訓練的 token
    pub fn loss(&self) -> f64 {
        CHINCHILLA.loss(self.params().total() as f64, self.tokens() as f64)
    }

    /// 訓練總運算 C ≈ 6ND，N 用每個 token 碰得到的參數（dense 就是總參數）
    pub fn compute(&self) -> f64 {
        6. * self.per_token() as f64 * self.tokens() as f64
    }
}

/// ZeRO 0–3 每張卡的權重、梯度、優化器：混合精度 AdamW，權重 2、梯度 2、優化器 12 byte
/// （ZeRO 論文 arXiv 1910.02054 圖 1）。`psi` 是這張卡分到的參數，`dp` 是資料平行幾份
pub fn zero_states(psi: f64, dp: f64) -> [f64; 4] {
    [
        16. * psi,
        4. * psi + 12. * psi / dp,
        2. * psi + 14. * psi / dp,
        16. * psi / dp,
    ]
}

/// 條件從某個數開始一直成立，找第一個成立的；到 `hi` 都不成立就回 `hi`
fn first(lo: u128, hi: u128, ok: impl Fn(u128) -> bool) -> u128 {
    if ok(lo) {
        return lo;
    }
    // 先倍增找到成立的，再對半切；a 一直是不成立的
    let (mut a, mut b) = (lo, lo);
    while !ok(b) {
        if b >= hi {
            return hi;
        }
        a = b;
        b = (b * 2).min(hi);
    }
    while b - a > 1 {
        let mid = a + (b - a) / 2;
        if ok(mid) {
            b = mid;
        } else {
            a = mid;
        }
    }
    b
}

/// 一段工作：幾次運算、讀寫幾 byte，照 roofline 要幾秒
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Load {
    pub flops: f64,
    pub bytes: f64,
    pub secs: f64,
}

impl Load {
    fn new(flops: f64, bytes: f64, peak: f64, bw: f64) -> Self {
        Load {
            flops,
            bytes,
            secs: (flops / peak).max(bytes / bw),
        }
    }

    /// 算術強度：每讀一個 byte 算幾次
    pub fn intensity(&self) -> f64 {
        self.flops / self.bytes
    }

    pub fn bound(&self, ridge: f64) -> Bound {
        if self.intensity() >= ridge {
            Bound::Compute
        } else {
            Bound::Memory
        }
    }
}

/// 卡在哪
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    /// 算力
    Compute,
    /// 讀記憶體的頻寬
    Memory,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Roof {
    /// 平衡點：算力 ÷ 頻寬，強度比這高就卡在算力
    pub ridge: f64,
    /// 讀進整個上下文那麼長的提示
    pub prefill: Load,
    /// 提示多長以上卡在算力；整段都還卡在頻寬是 None
    pub prefill_flip: Option<u128>,
    /// 上下文寫滿時一次寫一個 token（batch 1）
    pub decode: Load,
    /// 一次寫幾段（batch）以上卡在算力；再多都翻不過去是 None
    pub flip: Option<u128>,
    /// batch 再大，強度最多到這裡：每段都要讀自己的 KV
    pub ceiling: f64,
}

/// 多卡訓練，每張卡
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cards {
    /// 資料平行幾份 = 卡數 ÷ (TP × PP)
    pub dp: u32,
    /// 這張卡分到幾個參數
    pub share: f64,
    /// ZeRO 0–3 的權重、梯度、優化器
    pub states: [f64; 4],
    /// 中間結果（activations）
    pub act: f64,
    /// 每個字的分數和梯度
    pub logits: f64,
    /// 照現在選的 ZeRO
    pub total: f64,
    /// 這張卡有多少
    pub mem: f64,
}

/// 縮放定律 L(N, D) = E + A / N^α + B / D^β
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub e: f64,
    pub a: f64,
    pub b: f64,
    pub alpha: f64,
    pub beta: f64,
}

/// Chinchilla 論文（arXiv 2203.15556）第 3.3 節、式 2 擬合的值。是那份資料（MassiveText）和那套
/// 詞表的擬合，換資料、換詞表就不準
pub const CHINCHILLA: Fit = Fit {
    e: 1.69,
    a: 406.4,
    b: 410.7,
    alpha: 0.34,
    beta: 0.28,
};

impl Fit {
    pub fn loss(&self, n: f64, d: f64) -> f64 {
        self.e + self.a / n.max(1.).powf(self.alpha) + self.b / d.max(1.).powf(self.beta)
    }

    /// 同樣的總運算 C = 6ND，擬合式說 loss 最低的 N、D（論文式 4）
    pub fn best(&self, c: f64) -> (f64, f64) {
        let s = self.alpha + self.beta;
        let g = (self.alpha * self.a / (self.beta * self.b)).powf(1. / s);
        let x = c / 6.;
        (g * x.powf(self.beta / s), x.powf(self.alpha / s) / g)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Config, MAC, PHONE, PRESETS};
    use super::*;

    fn preset(key: &str) -> Config {
        PRESETS.iter().find(|p| p.key == key).unwrap().config
    }

    /// 一次讀進整段的注意力：等於讀到第 1、2、…、n 個時各自看得到的加起來（窗還沒滿、剛好滿、滿了以後）
    #[test]
    fn reach_sum_is_the_sum_of_each_step() {
        for (window, every) in [(0, 0), (8, 0), (8, 3), (8, 1), (1, 2), (100, 4)] {
            let c = Config {
                layers: 7,
                window,
                every,
                ..preset("llama3")
            };
            for n in [1u128, 7, 8, 9, 50] {
                let each: u128 = (1..=n).map(|t| c.reach(t)).sum();
                assert_eq!(
                    c.reach_sum(n),
                    each as f64,
                    "window {window} every {every} n {n}"
                );
            }
        }
    }

    /// 拆開的每一塊加回去，就是寫一個 token 的運算
    #[test]
    fn split_adds_up() {
        for p in PRESETS.iter() {
            let c = p.config;
            let sum: f64 = c.flops_token().iter().sum();
            let want = c.write_ops() as f64;
            assert!((sum - want).abs() <= want * 1e-12, "{}", p.key);
        }
        let c = Config {
            window: 256,
            every: 4,
            mla: 4,
            qk_norm: true,
            bias: true,
            shared: 1,
            ..preset("mixtral")
        };
        let sum: f64 = c.flops_token().iter().sum();
        assert!((sum - c.write_ops() as f64).abs() < 1e3);
        // 只讀一個 token 時，prefill 跟 decode 第一個一樣
        let one = preset("base").flops_prompt(1);
        let base = preset("base");
        assert_eq!(one[0], base.flops_token()[0]);
        assert_eq!(one[1], 2. * 6. * 48. * 6.);
        // 整段：矩陣乘照 token 數倍增，注意力是 1 + 2 + … + n
        let all = base.flops_prompt(512);
        assert_eq!(all[4], base.flops_token()[4] * 512.);
        assert_eq!(all[1], 2. * 6. * 48. * 6. * (512. * 513. / 2.));
    }

    /// M5 Max：42.6 TFLOP/s ÷ 614 GB/s ≈ 69 FLOP/byte 才翻成算力瓶頸
    #[test]
    fn roofline_finds_the_flip() {
        let l3 = preset("llama3");
        let r = l3.roof(MAC);
        assert!((r.ridge - 69.38).abs() < 0.01);
        assert_eq!(r.decode.bound(r.ridge), Bound::Memory);
        assert_eq!(r.prefill.bound(r.ridge), Bound::Compute);
        // 上下文 8192 寫滿時每段要讀 1 GiB 的 KV，batch 再大強度也只到 18：翻不過去
        assert!((r.ceiling - 18.).abs() < 0.5, "{}", r.ceiling);
        assert_eq!(r.flip, None);
        // 上下文短一點就翻得過去，而且找到的是剛好那個
        let short = Config {
            context: 1024,
            ..l3
        };
        let r = short.roof(MAC);
        let b = r.flip.unwrap();
        assert!((150..210).contains(&b), "{b}");
        let at = |b: u128| {
            let f = b as f64 * short.write_ops() as f64;
            f / (short.read_weights(1.) + b as f64 * short.kv_full() as f64)
        };
        assert!(at(b) >= r.ridge && at(b - 1) < r.ridge);
        // 提示短到某個長度以下卡在頻寬
        let n = r.prefill_flip.unwrap();
        assert!((50..100).contains(&n), "{n}");
        // 手機算力小很多，平衡點比較低，翻得比較早
        let p = Config { bits: 4, ..short }.roof(PHONE);
        assert!(p.ridge < r.ridge);
        assert!(p.flip.unwrap() < b);
    }

    #[test]
    fn first_finds_the_edge() {
        for edge in [1, 2, 3, 7, 64, 65, 1000] {
            assert_eq!(first(1, 1 << 20, |n| n >= edge), edge);
        }
    }

    /// ZeRO 論文圖 1：7.5B 參數、資料平行 64 份，每張卡 120、31.4、16.6、1.9 GB
    #[test]
    fn zero_matches_the_paper() {
        let s = zero_states(7.5e9, 64.);
        let gb: Vec<f64> = s.iter().map(|x| (x / 1e8).round() / 10.).collect();
        assert_eq!(gb, [120., 31.4, 16.6, 1.9]);
        let mut c = preset("llama3");
        c.train.gpus = 8;
        c.train.tp = 2;
        let k = c.cards();
        assert_eq!(k.dp, 4);
        assert_eq!(k.share, 8_030_261_248. / 2.);
        assert_eq!(
            k.act,
            34. * 32. * 8192. * f64::from(c.train.micro) * 4096. / 2.
        );
    }

    /// Chinchilla 70B、1.4T token：C ≈ 5.88 × 10²³；擬合式估的 loss 約 1.94
    #[test]
    fn chinchilla_numbers() {
        let mut c = preset("llama2");
        c.train.mtokens = 1_400_000;
        assert_eq!(c.tokens(), 1_400_000_000_000);
        let l = CHINCHILLA.loss(70e9, 1.4e12);
        assert!((l - 1.937).abs() < 0.001, "{l}");
        assert!((6_f64 * 70e9 * 1.4e12 / 1e23 - 5.88).abs() < 1e-9);
        // 最省的分法：N × D × 6 = C，往兩邊挪都比較差
        let cc = 5.88e23;
        let (n, d) = CHINCHILLA.best(cc);
        assert!((6. * n * d / cc - 1.).abs() < 1e-9);
        let best = CHINCHILLA.loss(n, d);
        assert!(best < CHINCHILLA.loss(n * 2., d / 2.));
        assert!(best < CHINCHILLA.loss(n / 2., d * 2.));
        // 沒指定就照 20 × 參數
        assert_eq!(preset("base").tokens(), 20 * 7_155_360);
    }
}
