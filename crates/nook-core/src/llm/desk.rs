//! 設計台：起點、旋鈕、寫在畫面上的字。兩邊的畫面照 [`View`] 畫，不自己算、不自己湊字。

use serde::Serialize;

use super::{
    factors, Config, Fault, Ffn, Ffw, Machine, Params, Pos, Speed, Style, BATCH, MAC, PHONE,
    TOKENS_PER_PARAM,
};

const LAYERS: [u32; 19] = [
    1, 2, 3, 4, 5, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 40, 48, 64, 80,
];
const WIDTHS: [u32; 22] = [
    16, 32, 48, 64, 96, 128, 192, 256, 288, 384, 512, 640, 768, 1024, 1280, 1536, 2048, 3072, 4096,
    5120, 6144, 8192,
];
pub(super) const HEADS: [u32; 12] = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64];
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

/// 一個起點
pub struct Preset {
    pub key: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    pub config: Config,
}

/// 小的到大的
pub const PRESETS: [Preset; 6] = [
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
            ffw: Ffw::Auto,
            context: 128,
            vocab: 65,
            tie: true,
            bits: 16,
            style: Style::Bare,
        },
    },
    Preset {
        key: "teller",
        name: "迷你說書人",
        note: "26 萬個參數，只讀過小朋友的故事，已經寫得出短句",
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
        note: "2019 年的 GPT-2 裡最小的一個",
        config: Config {
            layers: 12,
            width: 768,
            heads: 12,
            kv: 12,
            pos: Pos::Learned,
            ffn: Ffn::Gelu,
            ffw: Ffw::Auto,
            context: 1024,
            vocab: 50257,
            tie: true,
            bits: 16,
            style: Style::Gpt,
        },
    },
    Preset {
        key: "llama2",
        name: "Llama 2 7B",
        note: "每個頭自己一份 KV，上下文一長就很吃記憶體",
        config: LLAMA2,
    },
    Preset {
        key: "llama3",
        name: "Llama 3 8B",
        note: "4 個頭共用一份 KV，詞表是 Llama 2 的四倍",
        config: Config {
            kv: 8,
            ffw: Ffw::Halves(7),
            context: 8192,
            vocab: 128_256,
            ..LLAMA2
        },
    },
];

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
    style: Style::Llama,
};
const LLAMA2: Config = Config {
    layers: 32,
    width: 4096,
    heads: 32,
    kv: 32,
    context: 4096,
    vocab: 32000,
    tie: false,
    ..BASE
};

/// 一開始停在比較的基準
const START: usize = 2;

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
}

const DIALS: [Dial; 11] = [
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
];

impl Dial {
    fn name(self) -> &'static str {
        match self {
            Dial::Layers => "層數",
            Dial::Width => "寬度",
            Dial::Heads => "頭數",
            Dial::Kv => "KV 頭數",
            Dial::Pos => "位置編碼",
            Dial::Ffn => "前饋種類",
            Dial::Ffw => "前饋寬度",
            Dial::Context => "上下文",
            Dial::Vocab => "詞表",
            Dial::Tie => "輸入輸出共用詞表",
            Dial::Bits => "精度",
        }
    }

    fn group(self) -> &'static str {
        match self {
            Dial::Layers | Dial::Width | Dial::Heads | Dial::Kv => "大小",
            Dial::Pos | Dial::Ffn | Dial::Ffw => "零件",
            _ => "讀和存",
        }
    }

    fn kind(self) -> Kind {
        match self {
            Dial::Layers | Dial::Width | Dial::Heads | Dial::Kv | Dial::Context => Kind::Slide,
            Dial::Pos | Dial::Ffn | Dial::Bits => Kind::Pick,
            Dial::Ffw | Dial::Vocab => Kind::Menu,
            Dial::Tie => Kind::Switch,
        }
    }

    /// 這個旋鈕是什麼
    fn why(self) -> &'static str {
        match self {
            Dial::Layers => "同一種方塊疊幾次。每多一層，參數和 KV 都多一份",
            Dial::Width => "每個 token 用幾個數字表示。注意力和前饋的參數跟它的平方一起長",
            Dial::Heads => "注意力分成幾組，各看各的。總參數不變，每組分到的寬度變窄",
            Dial::Kv => "讀過的字要留幾份筆記。幾個頭共用一份，記憶體就省幾倍",
            Dial::Pos => "怎麼讓模型知道字的順序。只有「學的」要另外存參數",
            Dial::Ffn => "每層後半段怎麼算。SwiGLU 用三個矩陣，GELU 和 ReLU² 用兩個",
            Dial::Ffw => "前饋中間那層多寬。自動：GELU、ReLU² 是四倍，SwiGLU 約 2.7 倍",
            Dial::Context => "一次最多看幾個 token。越長，KV 和訓練記憶體越大",
            Dial::Vocab => "認得幾種 token。每一種都要存一整排數字",
            Dial::Tie => "開著就只存一張詞表，讀進來和猜下一個都用它",
            Dial::Bits => "權重檔裡每個數字用幾個位元存",
        }
    }

    /// 數字類的旋鈕：能選的值（現在的不在裡面就插進去）和現在的值
    fn numbers(self, c: &Config) -> Option<(Vec<u32>, u32)> {
        let (mut all, now) = match self {
            Dial::Layers => (LAYERS.to_vec(), c.layers),
            Dial::Width => (WIDTHS.to_vec(), c.width),
            Dial::Heads => (HEADS.to_vec(), c.heads),
            Dial::Kv => (factors(c.heads).collect(), c.kv),
            Dial::Context => (CONTEXTS.to_vec(), c.context),
            Dial::Vocab => (VOCABS.map(|v| v.0).to_vec(), c.vocab),
            Dial::Bits => (BITS.to_vec(), c.bits),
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
            return (all.into_iter().map(|n| self.number(n)).collect(), at);
        }
        fn pick<T: PartialEq + Copy>(
            all: &[T],
            now: T,
            say: impl Fn(T) -> String,
        ) -> (Vec<String>, usize) {
            let at = all.iter().position(|x| *x == now).unwrap_or(0);
            (all.iter().map(|x| say(*x)).collect(), at)
        }
        match self {
            Dial::Pos => pick(&POSES, c.pos, |p| pos_name(p).into()),
            Dial::Ffn => pick(&FFNS, c.ffn, |f| ffn_name(f).into()),
            Dial::Ffw => pick(&FFWS, c.ffw, |w| {
                let f = Config { ffw: w, ..*c }.ffn_width();
                format!("{} · {}", ffw_name(w), comma(f))
            }),
            _ => pick(&[false, true], c.tie, |t| on_off(t).into()),
        }
    }

    fn number(self, n: u32) -> String {
        match self {
            Dial::Vocab => match VOCABS.iter().find(|v| v.0 == n) {
                Some((_, name)) if !name.is_empty() => format!("{} · {name}", comma(n.into())),
                _ => comma(n.into()),
            },
            Dial::Bits => format!("{n} 位元"),
            _ => comma(n.into()),
        }
    }

    /// 改了哪幾個那一行用的短字
    fn short(self, c: &Config) -> String {
        match self {
            Dial::Ffw => ffw_name(c.ffw),
            Dial::Vocab => comma(c.vocab.into()),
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
            match self {
                Dial::Layers => c.layers = n,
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
                _ => c.bits = n,
            }
            return;
        }
        match self {
            Dial::Pos => c.pos = POSES.get(i).copied().unwrap_or(c.pos),
            Dial::Ffn => c.ffn = FFNS.get(i).copied().unwrap_or(c.ffn),
            Dial::Ffw => c.ffw = FFWS.get(i).copied().unwrap_or(c.ffw),
            _ => c.tie = i == 1,
        }
    }

    /// 現在這樣是什麼意思，跟在旋鈕下面
    fn hint(self, c: &Config) -> String {
        match self {
            Dial::Heads => format!(
                "每頭分到 {} 格寬",
                short(f64::from(c.width) / f64::from(c.heads.max(1)))
            ),
            Dial::Kv if c.heads.is_multiple_of(c.kv.max(1)) => share(c),
            Dial::Kv => format!("{} 個頭分不成 {} 份", c.heads, c.kv),
            Dial::Pos => match c.pos {
                Pos::Rope => "照位置把數字轉一個角度".into(),
                Pos::Learned => "每個位置學一排數字".into(),
                Pos::Alibi => "離得越遠，注意力扣越多".into(),
                Pos::None => "不另外告訴它順序".into(),
            },
            _ => String::new(),
        }
    }
}

fn share(c: &Config) -> String {
    match c.heads / c.kv.max(1) {
        0 | 1 => "每個頭自己一份".into(),
        n if c.kv == 1 => format!("{n} 個頭全部共用一份"),
        n => format!("每 {n} 個頭共用一份"),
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

/// 畫面上的一個旋鈕
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Knob {
    pub name: &'static str,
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
    pub name: &'static str,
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
    pub norm: &'static str,
    pub bad: Option<Bad>,
    pub total: Fact,
    pub parts: Vec<Part>,
    pub groups: Vec<Group>,
    pub changes: Vec<Change>,
    /// 起點下面那句：它是什麼，改過就寫改了哪些
    pub line: String,
    /// 換到什麼、賠掉什麼；沒改過兩個都空
    pub gain: Vec<String>,
    pub cost: Vec<String>,
}

/// 現在設計到哪
#[derive(Clone, Debug, PartialEq)]
pub struct Desk {
    start: usize,
    now: Config,
    /// 上一份合理的：設定不行時照它畫，數字不會跳走
    good: Config,
}

impl Default for Desk {
    fn default() -> Self {
        let c = PRESETS[START].config;
        Self {
            start: START,
            now: c,
            good: c,
        }
    }
}

impl Desk {
    /// 換一個起點，旋鈕全部照它
    pub fn begin(&mut self, i: usize) {
        if let Some(p) = PRESETS.get(i) {
            (self.start, self.now, self.good) = (i, p.config, p.config);
        }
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

    fn bad(&self) -> Option<Bad> {
        let c = &self.now;
        let why = match c.check().err()? {
            Fault::Zero => "每一項都要大於 0".to_string(),
            Fault::Split => format!(
                "寬度 {} 不能被 {} 個頭整除，每頭分不到一樣多",
                comma(c.width.into()),
                c.heads
            ),
            Fault::Kv => format!(
                "KV 頭數 {} 不是頭數 {} 的因數，{} 個頭沒辦法平分",
                c.kv, c.heads, c.heads
            ),
            Fault::Odd => format!(
                "RoPE 把每頭的數字兩個兩個一組轉，每頭 {} 格是單數，湊不成對",
                c.head()
            ),
        };
        let good = c.fixed();
        let to: Vec<String> = (DIALS.iter())
            .filter(|d| d.short(c) != d.short(&good))
            .map(|d| format!("{} {}", d.name(), d.short(&good)))
            .collect();
        Some(Bad {
            why: why + "。數字先留在上一份可以用的",
            fix: format!("改成{}", to.join("、")),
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
            norm: match c.style {
                Style::Bare => "正規化照起點：沒有要學的參數，也沒有偏移",
                Style::Gpt => "正規化照起點：LayerNorm，每個矩陣都帶偏移",
                Style::Llama => "正規化照起點：RMSNorm，沒有偏移",
            },
            bad: self.bad(),
            total,
            parts: parts(c),
            groups,
            changes,
            line,
            gain,
            cost,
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
        out.extend((v.changes.iter()).map(|c| format!("改了{}：{} → {}", c.name, c.from, c.to)));
        out.extend((DIALS.iter()).map(|d| format!("{}：{}", d.name(), d.short(&self.now))));
        out.push(v.norm.into());
        if let Some(b) = &v.bad {
            out.push(format!("現在的設定不行：{}", b.why));
        }
        out.push(format!("總參數：{}", v.total.value));
        out.extend((v.parts.iter()).map(|p| format!("{}：{}（{}）", p.name, p.value, p.percent)));
        for f in v.groups.iter().flat_map(|g| &g.facts) {
            let vs = match f.versus.as_str() {
                "" => String::new(),
                s => format!("，跟起點比{s}"),
            };
            out.push(format!("{}：{}{vs}", f.name, f.value));
        }
        out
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
        .map(|(name, _)| *name)
        .collect();
    Fact {
        key: "total",
        name: "總參數",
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

const PARTS: [&str; 6] = ["詞表", "位置", "注意力", "前饋", "正規化", "輸出層"];

fn parts(c: &Config) -> Vec<Part> {
    let p: Params = c.params();
    let all = p.total().max(1) as f64;
    let n = |n: u32| comma(n.into());
    let (l, d, f) = (n(c.layers), n(c.width), comma(c.ffn_width()));
    let gpt = c.style == Style::Gpt;
    let mats = c.ffn.mats();
    let (kv, head) = (n(c.kv), comma(c.head()));
    let shared = u128::from(c.kv) * c.head();
    let lines = [
        ("詞表 × 寬度".into(), format!("{} × {d}", n(c.vocab))),
        match c.pos {
            Pos::Learned => ("上下文 × 寬度".into(), format!("{} × {d}", n(c.context))),
            Pos::None => ("不加位置，沒有參數".into(), String::new()),
            p => (
                format!("{} 直接用算的，沒有參數", pos_name(p)),
                String::new(),
            ),
        },
        if gpt {
            (
                "層數 × (2 × 寬度² + 2 × 寬度 × KV 頭數 × 每頭寬度 + 偏移)".into(),
                format!(
                    "{l} × (2 × {d}² + 2 × {d} × {kv} × {head} + {})",
                    comma(2 * u128::from(c.width) + 2 * shared)
                ),
            )
        } else {
            (
                "層數 × (2 × 寬度² + 2 × 寬度 × KV 頭數 × 每頭寬度)".into(),
                format!("{l} × (2 × {d}² + 2 × {d} × {kv} × {head})"),
            )
        },
        if gpt {
            (
                format!("層數 × ({mats} × 寬度 × 前饋寬度 + 偏移)"),
                format!(
                    "{l} × ({mats} × {d} × {f} + {})",
                    comma((mats - 1) * c.ffn_width() + u128::from(c.width))
                ),
            )
        } else {
            (
                format!("層數 × {mats} × 寬度 × 前饋寬度"),
                format!("{l} × {mats} × {d} × {f}"),
            )
        },
        match c.style {
            Style::Bare => ("這個起點的正規化沒有參數".into(), String::new()),
            Style::Gpt => (
                "(層數 × 2 + 1)× 寬度 × 2".into(),
                format!("({l} × 2 + 1)× {d} × 2"),
            ),
            Style::Llama => ("(層數 × 2 + 1)× 寬度".into(), format!("({l} × 2 + 1)× {d}")),
        },
        if c.tie {
            ("跟詞表共用同一張，不另外算".into(), String::new())
        } else {
            ("詞表 × 寬度".into(), format!("{} × {d}", n(c.vocab)))
        },
    ];
    (PARTS.into_iter().zip(p.all()).zip(lines))
        .map(|((name, n), (formula, sub))| Part {
            name,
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

/// 用的時候、訓練的時候各幾個數字；`base` 有給才跟它比
fn groups(c: &Config, base: Option<&Config>) -> Vec<Group> {
    let vs =
        |f: fn(&Config) -> u128| base.map_or(String::new(), |b| ratio(f(c) as f64, f(b) as f64));
    let n = |n: u32| comma(n.into());
    let p = c.params().total();
    let (l, d, t, v) = (n(c.layers), n(c.width), n(c.context), n(c.vocab));
    let kb = c.kv_bytes();
    let [fixed, middle, scores] = c.train_memory();
    let train = fixed + middle + scores;
    let using = vec![
        Fact {
            key: "weights",
            name: "權重檔",
            value: bytes(c.weights()),
            note: match c.bits {
                0..=8 => format!("{} 位元。真的檔案會再大一點，還要存縮放用的數字", c.bits),
                b => format!("{b} 位元"),
            },
            formula: "總參數 × 位元 ÷ 8".into(),
            sub: format!(
                "{} × {} ÷ 8 = {} bytes",
                comma(p),
                c.bits,
                comma(c.weights())
            ),
            versus: vs(Config::weights),
        },
        Fact {
            key: "kv_token",
            name: "每個 token 的 KV",
            value: bytes(c.kv_token()),
            note: if c.bits < 16 {
                "讀過的每個 token 都要留著；權重壓小，KV 還是用 16 位元".into()
            } else {
                "讀過的每個 token 都要留著，不用每次重算".into()
            },
            formula: "2 × 層數 × KV 頭數 × 每頭寬度 × 每個數幾 byte".into(),
            sub: format!(
                "2 × {l} × {} × {} × {kb} = {} bytes",
                n(c.kv),
                comma(c.head()),
                comma(c.kv_token())
            ),
            versus: vs(Config::kv_token),
        },
        Fact {
            key: "kv_full",
            name: "寫滿上下文的 KV",
            value: bytes(c.kv_full()),
            note: format!("記滿 {t} 個 token 的時候"),
            formula: "每個 token 的 KV × 上下文".into(),
            sub: format!(
                "{} × {t} = {} bytes",
                comma(c.kv_token()),
                comma(c.kv_full())
            ),
            versus: vs(Config::kv_full),
        },
        Fact {
            key: "write_ops",
            name: "寫一個 token",
            value: format!("{}次運算", big_unit(c.write_ops())),
            note: "上下文寫滿時，加和乘各算一次".into(),
            formula: "2 × 會乘到的參數 + 4 × 層數 × 寬度 × 上下文".into(),
            sub: format!(
                "2 × {} + 4 × {l} × {d} × {t} = {}",
                comma(c.active()),
                comma(c.write_ops())
            ),
            versus: vs(Config::write_ops),
        },
        speed(c, base, MAC, "speed_mac", "M5 Max 上最快"),
        speed(c, base, PHONE, "speed_phone", "手機上最快"),
    ];
    let training = vec![
        Fact {
            key: "train_memory",
            name: "訓練記憶體",
            value: bytes(train),
            note: format!(
                "粗估：一次放 {BATCH} 段、每段 {t} 個 token，用 AdamW，中間結果照四倍寬的前饋算"
            ),
            formula: "16 × 總參數 + 34 × 層數 × 上下文 × 段數 × 寬度 + 8 × 段數 × 上下文 × 詞表"
                .into(),
            sub: format!(
                "16 × {} + 34 × {l} × {t} × {BATCH} × {d} + 8 × {BATCH} × {t} × {v} = {} bytes",
                comma(p),
                comma(train)
            ),
            versus: vs(|c| c.train_memory().iter().sum()),
        },
        Fact {
            key: "train_ops",
            name: "訓練每個 token",
            value: format!("{}次運算", big_unit(c.train_ops())),
            note: "往前算一次、往回算兩倍，是寫的時候的三倍".into(),
            formula: "6 × 會乘到的參數 + 12 × 層數 × 寬度 × 上下文".into(),
            sub: format!(
                "6 × {} + 12 × {l} × {d} × {t} = {}",
                comma(c.active()),
                comma(c.train_ops())
            ),
            versus: vs(Config::train_ops),
        },
        Fact {
            key: "data",
            name: "訓練資料",
            value: format!("約 {}個 token", big_unit(c.data())),
            note: "算力最省的比例；小模型常常會練得比這多".into(),
            formula: format!("{TOKENS_PER_PARAM} × 總參數"),
            sub: format!("{TOKENS_PER_PARAM} × {} = {}", comma(p), comma(c.data())),
            versus: vs(Config::data),
        },
    ];
    vec![
        Group {
            name: "用的時候",
            facts: using,
        },
        Group {
            name: "訓練的時候",
            facts: training,
        },
    ]
}

fn speed(
    c: &Config,
    base: Option<&Config>,
    m: Machine,
    key: &'static str,
    name: &'static str,
) -> Fact {
    let read = c.weights() + c.kv_full();
    let sum = format!("{} + {}", comma(c.weights()), comma(c.kv_full()));
    let limit = format!("讀記憶體每秒 {} GB", m.gbps);
    let (value, note, formula, sub) = match c.speed(m) {
        Speed::AtMost(v) => (
            format!("每秒 {} 個 token", short(v)),
            format!("假設{limit}，實際大約是這個的 75% 到 85%"),
            "讀記憶體的速度 ÷ (權重 + 寫滿的 KV)",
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
            format!("假設記憶體 {} GB，權重加 KV 要 {}", m.mem, bytes(read)),
            "權重 + 寫滿的 KV 要小於記憶體",
            format!("{sum} = {} bytes", comma(read)),
        ),
    };
    let versus = match (c.speed(m), base.map(|b| b.speed(m))) {
        (Speed::AtMost(a), Some(Speed::AtMost(b))) => ratio(a, b),
        _ => String::new(),
    };
    Fact {
        key,
        name,
        value,
        note,
        formula: formula.into(),
        sub,
        versus,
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
    // 共用的頭越少，每個頭的筆記越獨立
    let apart = |c: &Config| u128::from(c.kv) * 1000 / u128::from(c.heads.max(1));
    more(apart(c), apart(base), format!("{} KV", share(c)));
    more(
        c.heads.into(),
        base.heads.into(),
        format!("注意力分成 {} 組看", c.heads),
    );
    more(
        c.bits.into(),
        base.bits.into(),
        match c.bits {
            b @ 0..=8 => format!("每個權重只有 {} 種值可以選", 1u32 << b),
            b => format!("每個權重用 {b} 位元存"),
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
    (gain, cost)
}

/// 1,234,567
fn comma(n: u128) -> String {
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
fn short(v: f64) -> String {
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

fn bytes(n: u128) -> String {
    const UNITS: [&str; 6] = ["bytes", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let (mut v, mut u) = (n as f64, 0);
    while v >= 999.5 && u + 1 < UNITS.len() {
        v /= 1024.;
        u += 1;
    }
    format!("{} {}", short(v), UNITS[u])
}

fn percent(share: f64) -> String {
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

#[cfg(test)]
mod tests {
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

    /// 六個起點打開都是可以用的，旋鈕也都指到它的值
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
            }
            let sum: f64 = v.parts.iter().map(|p| p.share).sum();
            assert!((sum - 1.).abs() < 1e-9);
        }
        let sizes: Vec<String> = Desk::default()
            .view()
            .starts
            .into_iter()
            .map(|s| s.size)
            .collect();
        assert_eq!(
            sizes,
            ["13,328", "26 萬", "716 萬", "1.24 億", "67.4 億", "80.3 億"]
        );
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
                    assert!(d.seen().len() <= crate::natasha::VISIBLE_MAX);
                    assert!(d.seen().iter().all(|s| s.chars().count() <= 100));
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
        assert_eq!(fact(&v, "speed_mac").value, "每秒 35.8 個 token");
        assert_eq!(fact(&v, "speed_phone").value, "記憶體放不下");
    }

    /// KV 頭變少：記憶體剩幾成、參數少幾 %，不說會變聰明
    #[test]
    fn says_what_you_get_and_what_you_give() {
        let mut d = Desk::default();
        put(&mut d, "KV 頭數", "1");
        let v = d.view();
        assert_eq!(v.gain[..2], ["參數少 12%", "KV 記憶體剩 17%"]);
        assert_eq!(v.cost, ["6 個頭全部共用一份 KV"]);
        assert_eq!(v.changes.len(), 1);
        assert_eq!(v.total.versus, "比起點少 12%");
        assert!(v.total.note.ends_with("萬，比起點少 12%"));
        assert_eq!(v.knobs[3].was.as_deref(), Some("6"));
        assert_eq!(fact(&v, "kv_token").versus, "剩 17%");
        d.reset();
        assert!(!d.changed());
    }

    /// 不合理時數字留在上一份，按一下就改好
    #[test]
    fn a_bad_setting_keeps_the_last_good_numbers() {
        let mut d = Desk::default();
        let good = d.view().total;
        put(&mut d, "頭數", "64");
        let v = d.view();
        assert_eq!(v.total.value, good.value);
        let bad = v.bad.unwrap();
        assert_eq!(
            bad.why,
            "寬度 288 不能被 64 個頭整除，每頭分不到一樣多。數字先留在上一份可以用的"
        );
        assert_eq!(bad.fix, "改成頭數 48、KV 頭數 48");
        d.fix();
        assert!(d.view().bad.is_none());
        // 本來就共用的，頭數改了不跟著動
        d.begin(5);
        put(&mut d, "頭數", "4");
        assert!(d
            .view()
            .bad
            .unwrap()
            .why
            .starts_with("KV 頭數 8 不是頭數 4"));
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
        assert_eq!(percent(0.0004), "不到 0.1%");
    }
}
