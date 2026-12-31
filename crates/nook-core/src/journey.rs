//! 一顆晶片的旅程（#1148）：同一顆小設計從規格走到送廠，十二站。站的文字、題目、走到哪、答對答錯、隔幾天再考
//! 都在後端（`GET /eda/examples/{id}?panel=journey`），這裡只有型別、送答案和兩邊共用的那幾句字；
//! 電腦和手機畫的是同一份。進度不存在本機。

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use crate::api::{check, lenient, lenient_one, ApiError, Client, Result};
use crate::eda::{web_link, Example};
use crate::flow::{self, Flow};
use crate::links::safe_id;
use crate::llm::map::CHIP;
use crate::natasha::Doing;
use crate::wave::{sig_at, Module, SigId};

/// 走完整條流程的那顆設計（後端範例的代號）
pub const EXAMPLE: &str = "counter-4bit";
/// LLM 頁的學習路（#1195）：同一種站和題，每站多帶一組設計台的設定
pub const LLM: &str = "llm-from-scratch";

/// 這條路叫什麼：上面那塊的小字、跟 Natasha 講的
pub fn name(ex: &str) -> &'static str {
    if ex == LLM {
        "LLM 學習路"
    } else if ex == CHIP {
        "晶片課"
    } else {
        "一顆晶片的旅程"
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Journey {
    /// 今天這一站的 key：接著上次
    #[serde(deserialize_with = "lenient_one")]
    pub now: Option<String>,
    /// 今天該再考一次的題
    #[serde(deserialize_with = "lenient")]
    pub again: Vec<String>,
    #[serde(deserialize_with = "or_default")]
    pub today: Today,
    #[serde(deserialize_with = "lenient")]
    pub stations: Vec<Station>,
    /// 範例附的那次後段流程，和旋鈕能轉到哪；後端還沒有是 None
    #[serde(deserialize_with = "lenient_one")]
    pub layout: Option<flow::Stages>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Today {
    #[serde(deserialize_with = "lenient")]
    pub seen: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    pub wrong: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Station {
    pub key: String,
    pub no: u32,
    pub title: String,
    /// 這一站在做什麼，一句
    pub one: String,
    /// 學完要會什麼
    pub goal: String,
    /// 常見的誤解
    pub myth: String,
    pub note: String,
    /// 這站的題都答對過
    pub done: bool,
    /// App 自己有的互動圖
    #[serde(deserialize_with = "lenient_one")]
    pub game: Option<Game>,
    #[serde(rename = "break", deserialize_with = "lenient_one")]
    pub broken: Option<Break>,
    #[serde(deserialize_with = "lenient")]
    pub labs: Vec<Lab>,
    #[serde(deserialize_with = "lenient")]
    pub read: Vec<Read>,
    /// 還沒有的內容，照實寫
    pub missing: String,
    /// LLM 學習路才有：這站在設計台擺的那組（設計台匯出的 nook-llm JSON）
    #[serde(deserialize_with = "lenient_one")]
    pub design: Option<serde_json::Value>,
    /// 擺好之後看哪一塊：params、flops、kv
    pub look: String,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Game {
    /// 自己擺元件，看總線長
    Place,
    /// 迷宮繞線，一步一步走
    Maze,
}

/// 故意弄壞一次：做什麼、會看到什麼、怎麼修
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Break {
    #[serde(rename = "do")]
    pub act: String,
    pub see: String,
    pub fix: String,
}

/// 一題：有 `options` 是選的，沒有是填數字。答案由後端判，這裡不存
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Lab {
    pub id: String,
    /// predict、debug、calc
    pub kind: String,
    pub q: String,
    #[serde(deserialize_with = "lenient")]
    pub options: Vec<String>,
    pub unit: String,
    pub hint: String,
    /// 範例的動手題（#1147）才有：看哪個波形檔、找錯題的那段程式、答完看哪一刻、複習哪頁 Wiki
    pub wave: String,
    pub code: String,
    #[serde(deserialize_with = "lenient_one")]
    pub look: Option<Look>,
    /// 答完在「改數值」擺到哪一組（每個旋鈕第幾格）
    #[serde(deserialize_with = "lenient_one")]
    pub sweep: Option<Vec<usize>>,
    /// 題目說的「原本」是哪一組：還沒答先擺在這，答完留成淡線
    #[serde(deserialize_with = "lenient_one")]
    pub sweep_from: Option<Vec<usize>>,
    /// 題目在講哪一項量測：先放大到那項、那句也講那項
    pub sweep_row: String,
    pub wiki: String,
    /// 以前答對過（後端記的）；這次答了什麼看 [`Study::told`]
    #[serde(deserialize_with = "or_default")]
    pub done: bool,
    /// 參考資料的網址
    pub source: String,
}

/// 答完要看的那一刻和那幾條訊號
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Look {
    /// 波形檔裡的時間（原始刻度）
    pub t: u64,
    /// 完整路徑，`Top.count`
    #[serde(deserialize_with = "lenient")]
    pub sigs: Vec<String>,
}

impl Look {
    /// 在這個檔裡是哪一刻、哪幾條（檔裡沒有的略過）
    pub fn at(&self, tree: &[Module], range: (u64, u64)) -> (u64, Vec<SigId>) {
        let sigs = self.sigs.iter().filter_map(|s| sig_at(tree, s)).collect();
        (self.t.clamp(range.0, range.1), sigs)
    }
}

impl Lab {
    /// 他答的寫成字：選項的字、數字加單位
    fn text(&self, a: &Answer) -> String {
        match a {
            Answer::Pick(i) => self.options.get(*i).cloned().unwrap_or_default(),
            Answer::Num(n) => format!("{n} {}", self.unit).trim_end().to_owned(),
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "predict" => "先猜猜看",
            "debug" => "找錯",
            "calc" => "算算看",
            _ => "題目",
        }
    }

    /// 旁邊看的是可以撥的曲線，不是波形
    pub fn curve(&self) -> bool {
        self.sweep.is_some() && self.look.is_none()
    }

    /// 參考資料：能給點的網址
    pub fn link(&self) -> Option<String> {
        web_link(&self.source)
    }

    /// 複習那頁的名字：路徑最後一段
    pub fn wiki_title(&self) -> &str {
        self.wiki.rsplit('/').next().unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Read {
    /// wiki；別的這版還不會開，不畫
    pub kind: String,
    pub slug: String,
    pub title: String,
}

/// 答完、看到哪一站之後，後端算好的進度
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Progress {
    #[serde(deserialize_with = "lenient_one")]
    pub now: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub again: Vec<String>,
    #[serde(deserialize_with = "or_default")]
    pub today: Today,
    /// 做完的站
    #[serde(deserialize_with = "lenient")]
    pub done: Vec<String>,
}

/// 一題的結果
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Verdict {
    pub ok: bool,
    pub why: String,
    #[serde(deserialize_with = "lenient_one")]
    pub journey: Option<Progress>,
    /// 第一次答錯：`why` 換成提示，讓他再想（後端的解說會直接講出答案）
    #[serde(skip)]
    pub hint: bool,
}

/// 送出去的答案：選第幾個（0 起），或填的數字
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Answer {
    Pick(usize),
    Num(f64),
}

impl Verdict {
    pub fn head(&self) -> &'static str {
        match (self.ok, self.hint) {
            (true, _) => "答對了",
            (false, true) => "還不對，再想一次",
            (false, false) => "還不對，看一下為什麼",
        }
    }
}

/// 填的不是數字
pub const NOT_NUMBER: &str = "填一個數字，例如 2.5";

/// 答案沒送成
pub fn not_sent(e: &ApiError) -> String {
    format!("沒送成（{}），再答一次", crate::eda::error_text(e))
}

/// 第 8 站自己擺元件：怎麼玩。`goal` 是總線長的目標
pub fn place_how(goal: usize) -> String {
    format!("點一顆元件拿起來，再點一格放下（那格有別的就交換）。把總線長做到 {goal} 以內。接線是簡化過的")
}

/// 擺到目標了說一句
pub fn place_done(len: usize, goal: usize) -> Option<String> {
    (len <= goal).then(|| format!("做到了：總線長 {len}。線短，訊號就早到，也比較好繞"))
}

/// 第 10 站迷宮繞線：怎麼看
pub const MAZE_HOW: &str = "工具這樣找路：從起點一圈一圈往外標走幾步，碰到終點再照數字倒著走回來。灰色格是別的線和元件佔掉的";

/// 走到第 `step` 步時說的那句：先擴散 `waves` 圈，再退回來，一共 `all` 步
pub fn maze_line(step: usize, waves: usize, all: usize) -> Option<String> {
    if step == 0 {
        None
    } else if step <= waves {
        Some(format!("第 {step} 圈：離起點 {step} 步的格子都標上了"))
    } else if step < all {
        Some("碰到終點了：每次往數字少 1 的格子退，就是最短的路".into())
    } else {
        Some(format!("走完了：這條線最短要 {waves} 步"))
    }
}

/// 填的字變成數字：全形、千分位、後面帶單位都收（`250 ps`、`１６`）；不是數字回 None
pub fn number(s: &str) -> Option<f64> {
    let s: String = (s.trim().chars())
        .map(|c| match c {
            '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
            '．' => '.',
            '－' | '−' => '-',
            c => c,
        })
        .filter(|c| !matches!(c, ',' | '，'))
        .collect();
    let end = (s.char_indices())
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (c == '-' && i == 0)))
        .map_or(s.len(), |(i, _)| i);
    let rest = s[end..].trim_start();
    // 後面只能是單位，不能又是數字（`1 2`、`3/4` 不猜）
    if rest.chars().any(|c| c.is_ascii_digit() || c == '/') {
        return None;
    }
    s[..end].parse().ok().filter(|n: &f64| n.is_finite())
}

pub(crate) fn or_default<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    Ok(lenient_one(d)?.unwrap_or_default())
}

impl Journey {
    pub fn find(&self, key: &str) -> Option<usize> {
        self.stations.iter().position(|s| s.key == key)
    }

    /// 今天從第幾站接著走；後端沒說就第一個還沒做完的，全做完回第一站
    pub fn here(&self) -> usize {
        (self.now.as_deref().and_then(|k| self.find(k)))
            .or_else(|| self.stations.iter().position(|s| !s.done))
            .unwrap_or(0)
    }

    /// `做完 3／12 站`
    pub fn progress(&self) -> String {
        let n = self.stations.iter().filter(|s| s.done).count();
        format!("做完 {n}／{} 站", self.stations.len())
    }

    /// 首頁那塊上面的小字；`ex` 是哪一條（[`EXAMPLE`]、[`LLM`]）
    pub fn line(&self, ex: &str) -> String {
        let due = self.due().len() + self.own().len();
        let again = if due > 0 {
            format!(" · 今天再考 {due} 題")
        } else {
            String::new()
        };
        format!("{} · {}{again}", name(ex), self.progress())
    }

    /// 該再考的題在哪一站（後端給的順序；站裡沒有的不算）
    pub fn due(&self) -> Vec<(usize, &Lab)> {
        (self.again.iter())
            .filter_map(|id| {
                (self.stations.iter().enumerate())
                    .find_map(|(i, s)| Some((i, s.labs.iter().find(|l| &l.id == id)?)))
            })
            .collect()
    }

    /// 該再考的題裡，不在任何一站的：[`EXAMPLE`] 那個範例自己的動手題
    pub fn own(&self) -> Vec<&str> {
        let here = |id: &str| {
            (self.stations.iter())
                .flat_map(|s| &s.labs)
                .any(|l| l.id == id)
        };
        (self.again.iter().map(String::as_str))
            .filter(|id| !here(id))
            .collect()
    }

    /// 後端算好的進度換上
    pub fn apply(&mut self, p: Progress) {
        for s in &mut self.stations {
            s.done = p.done.contains(&s.key);
        }
        (self.now, self.again, self.today) = (p.now, p.again, p.today);
    }

    /// 「跟 Natasha 討論今天的」：問的那句，和跟著送的資料（她看得到的字，一條一件事）
    pub fn ask(&self, ex: &str, at: usize) -> Option<(String, Vec<String>)> {
        let s = self.stations.get(at)?;
        let (what, path) = if ex == LLM {
            ("LLM", "LLM 學習路")
        } else {
            ("晶片設計", "晶片十二站")
        };
        let ask = format!(
            "我們來討論今天的{what}：第 {} 站「{}」。先考我兩題，一次問一題，等我答了再補我不懂的；講得好懂一點",
            s.no, s.title
        );
        let mut say = vec![format!("{path}第 {} 站：{}", s.no, s.title)];
        let mut put = |k: &str, v: &str| {
            if !v.is_empty() {
                say.push(format!("{k}：{v}"));
            }
        };
        put("這一站做什麼", &s.one);
        put("學完要會", &s.goal);
        put("常見的誤解（不對的說法）", &s.myth);
        for k in self.today.seen.iter().filter(|k| **k != s.key) {
            if let Some(i) = self.find(k) {
                put("今天也看了", &self.stations[i].title);
            }
        }
        for id in &self.today.wrong {
            if let Some(l) =
                (self.stations.iter()).find_map(|s| s.labs.iter().find(|l| &l.id == id))
            {
                put("今天答錯的題", &l.q);
            }
        }
        Some((ask, say))
    }
}

/// 一次學習的狀態：開著哪一站、這次答了哪些（十二站的題和範例的動手題都在這）。電腦、手機同一份
#[derive(Debug, Clone, Default)]
pub struct Study {
    /// 還沒拿到、後端沒有是空的
    pub all: Journey,
    pub at: usize,
    /// 這次答過的題 → 答了什麼、結果
    pub told: HashMap<String, (Answer, Verdict)>,
    /// 先看過波形的題
    peeked: HashSet<String>,
    /// 送出去第幾次、進度換到第幾次的：先送的晚回來，不蓋掉後送的
    sent: u64,
    seen: u64,
    /// 後段流程跑過的、在跑的
    pub flow: Flow,
}

impl Study {
    /// 開著的這一站裡，後段流程那塊；這一站沒有是 None
    pub fn flow_view(&self) -> Option<flow::View> {
        (self.flow).view(self.all.layout.as_ref()?, &self.station()?.key)
    }

    /// 「跟 Natasha 討論今天的」：[`Journey::ask`] 加上這一站跑出來的數字
    pub fn ask(&self, ex: &str) -> Option<(String, Vec<String>)> {
        let (ask, mut say) = self.all.ask(ex, self.at)?;
        say.extend(self.flow_view().iter().flat_map(flow::View::say));
        Some((ask, say))
    }

    /// 十二站拿到了（`n` 是開始拿時的 [`Study::send`]）；`stay` 留在開著的那一站
    pub fn load(&mut self, n: u64, all: Journey, stay: bool) {
        // 拿的時候又答了題、換了站：這份進度是舊的
        if n < self.seen && !self.all.stations.is_empty() {
            return;
        }
        let key = self.station().filter(|_| stay).map(|s| s.key.clone());
        self.at = key.and_then(|k| all.find(&k)).unwrap_or_else(|| all.here());
        self.all = all;
        if n > self.seen {
            self.seen = n;
            self.renew();
        }
    }

    /// 後端說今天該再考的，之前答的就不算：能再答、先猜的波形蓋回去。
    /// 剛答完的不會在裡面（後端排到之後的日子了）
    fn renew(&mut self) {
        let again = self.all.again.clone();
        self.redo(&again);
    }

    /// 點了「今天再考」：這幾題之前答的不算，重新答
    pub fn redo(&mut self, labs: &[String]) {
        self.told.retain(|id, _| !labs.contains(id));
        self.peeked.retain(|id| !labs.contains(id));
    }

    /// 答完了：答對，或給過提示又答錯、解說已經出來
    pub fn settled(&self, lab: &str) -> bool {
        self.told.get(lab).is_some_and(|(_, v)| !v.hint)
    }

    pub fn station(&self) -> Option<&Station> {
        self.all.stations.get(self.at)
    }

    /// 開著的那一站的 key：跟著問題送，後端照它帶那一站的內容和下一站
    pub fn key(&self) -> Option<String> {
        self.station().map(|s| s.key.clone())
    }

    /// 以前答對過、這次還沒動：重開那課看得出來做過。`again` 是上次答錯今天再考的，不算
    pub fn did(&self, l: &Lab, again: bool) -> bool {
        l.done && !again && !self.told.contains_key(&l.id)
    }

    /// 題目上面那行小字：哪種題、之前做得怎樣
    pub fn label(&self, l: &Lab, again: bool) -> String {
        let kind = l.kind_label();
        if again {
            format!("{kind} · 上次答錯，再考一次")
        } else if self.did(l, again) {
            format!("{kind} · 答對過")
        } else {
            kind.into()
        }
    }

    /// 「給我提示」要給的字；答過的下面就是提示或解說，不用再有
    pub fn hint<'a>(&self, l: &'a Lab) -> Option<&'a str> {
        (!l.hint.is_empty() && !self.told.contains_key(&l.id)).then_some(l.hint.as_str())
    }

    /// 要送一次（答題、換站）：回這次的號碼，回來時交給 [`Study::got`]、[`Study::moved`]
    pub fn send(&mut self) -> u64 {
        self.sent += 1;
        self.sent
    }

    /// 進度回來了
    pub fn moved(&mut self, n: u64, p: Progress) {
        if n > self.seen {
            self.seen = n;
            self.all.apply(p);
            self.renew();
        }
    }

    /// 不猜了，先看波形
    pub fn peek(&mut self, lab: &str) {
        self.peeked.insert(lab.to_owned());
    }

    /// 一題的結果回來了
    pub fn got(&mut self, n: u64, lab: &Lab, a: Answer, mut v: Verdict) {
        if let Some(p) = v.journey.take() {
            self.moved(n, p);
        }
        let first = self.told.get(&lab.id).is_none_or(|(_, old)| old.ok);
        if first && !v.ok && !lab.hint.is_empty() {
            (v.why, v.hint) = (lab.hint.clone(), true);
        }
        self.told.insert(lab.id.clone(), (a, v));
    }
}

/// 動手題旁邊那塊的字：看波形的、看曲線的各一套
#[derive(Debug, PartialEq, Eq)]
pub struct Words {
    /// 先猜的題蓋住時說的
    pub cover: &'static str,
    /// 先看、看（還沒答完）
    pub peek: &'static str,
    pub open: &'static str,
    /// 答完了：對給他看、請她講
    pub look: &'static str,
    pub ask: &'static str,
}

const WAVE: Words = Words {
    cover: "先猜猜看。答完就打開波形，停在那一刻",
    peek: "先看波形",
    open: "看波形",
    look: "看那一刻",
    ask: "請 Natasha 講那一刻",
};

const CURVE: Words = Words {
    cover: "先猜猜看。答完就打開曲線，撥到那一組",
    peek: "先看曲線",
    open: "看曲線",
    look: "看那一組",
    ask: "請 Natasha 講那一組",
};

/// 看曲線的動手題要擺成什麼樣
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub ex: String,
    /// 要他先猜，蓋著
    pub covered: bool,
    /// 題目說的原本那組
    pub from: Option<Vec<usize>>,
    /// 答完了要擺到哪一組
    pub to: Option<Vec<usize>>,
    /// 題目在講哪一項量測，沒說是空的
    pub row: String,
}

/// 範例的動手題（#1147）：波形旁邊一次一題，答完跳到那一刻對給他看。答了什麼在 [`Study`]
#[derive(Debug, Clone, Default)]
pub struct Drill {
    /// 哪個範例
    pub ex: String,
    pub labs: Vec<Lab>,
    pub at: usize,
}

impl Drill {
    /// 這個範例的動手題，從 `lab` 那題開始；沒有題、要看的波形或曲線都沒有是 None
    pub fn new(ex: &Example, lab: Option<&str>) -> Option<Drill> {
        let spec = ex.sweepable();
        let labs: Vec<Lab> = (ex.labs.iter().cloned())
            .filter_map(|mut l| {
                l.sweep = l.sweep.filter(|at| spec.is_some_and(|s| s.has(at)));
                if !ex.files.iter().any(|f| f.name == l.wave) {
                    // 沒有波形、只看曲線的題：開著範例第一個檔，曲線蓋在上面
                    l.wave = ex.files.first().filter(|_| l.curve())?.name.clone();
                }
                Some(l)
            })
            .collect();
        let at = lab.and_then(|id| labs.iter().position(|l| l.id == id));
        (!labs.is_empty()).then(|| Drill {
            ex: ex.id.clone(),
            labs,
            at: at.unwrap_or(0),
        })
    }

    pub fn lab(&self) -> Option<&Lab> {
        self.labs.get(self.at)
    }

    /// 換到第幾題
    pub fn go(&mut self, at: usize) {
        self.at = at.min(self.labs.len().saturating_sub(1));
    }

    /// `第 1／3 題`
    pub fn place(&self) -> String {
        format!("第 {}／{} 題", self.at + 1, self.labs.len())
    }

    pub fn words(&self) -> &'static Words {
        if self.lab().is_some_and(Lab::curve) {
            &CURVE
        } else {
            &WAVE
        }
    }

    /// 波形、曲線先蓋著：要他猜的題，答案就在上面
    pub fn covered(&self, s: &Study) -> bool {
        self.lab().is_some_and(|l| {
            let seen = s.settled(&l.id) || s.peeked.contains(&l.id);
            l.kind == "predict" && (l.look.is_some() || l.curve()) && !seen
        })
    }

    /// 答完了要看的那一刻
    pub fn look(&self, s: &Study) -> Option<&Look> {
        self.lab()
            .filter(|l| s.settled(&l.id))
            .and_then(|l| l.look.as_ref())
    }

    /// 看曲線的題要擺成什麼樣；不是看曲線的是 None
    pub fn turn(&self, s: &Study) -> Option<Turn> {
        let l = self.lab().filter(|l| l.curve())?;
        Some(Turn {
            ex: self.ex.clone(),
            covered: self.covered(s),
            from: l.sweep_from.clone(),
            row: l.sweep_row.clone(),
            to: l.sweep.clone().filter(|_| s.settled(&l.id)),
        })
    }

    /// 給 Natasha 看的（畫面上看得到的那幾行）：第幾題、題目、選項、答了沒有。
    /// 還沒答的照實寫還沒答，她才知道先不要說答案
    pub fn say(&self, s: &Study) -> Vec<String> {
        let Some(l) = self.lab() else { return vec![] };
        let mut out = vec![];
        let mut put = |k: String, v: &str| {
            // 後端一行只收 100 字：長的分幾行，不截掉
            let v: Vec<char> = v.trim().chars().collect();
            for (i, x) in v.chunks(80).enumerate() {
                let k = if i == 0 {
                    k.as_str()
                } else {
                    "（接上一行）"
                };
                out.push(format!("{k}{}", x.iter().collect::<String>()));
            }
        };
        put(format!("動手題{}：", self.place()), &l.q);
        for (c, o) in ('A'..).zip(&l.options) {
            put(format!("選項 {c}："), o);
        }
        match s.told.get(&l.id) {
            None => put(String::new(), "他還沒答這一題"),
            Some((a, v)) => {
                let how = match (v.ok, v.hint) {
                    (true, _) => "答對了",
                    (_, true) => "答錯了，看了提示，還可以再答一次",
                    _ => "答錯了",
                };
                put("他答".into(), &format!("「{}」，{how}", l.text(a)));
                put(if v.hint { "提示：" } else { "解說：" }.into(), &v.why);
            }
        }
        out
    }

    pub fn doing(&self, s: &Study) -> Doing {
        match self.lab() {
            Some(l) if s.settled(&l.id) => Doing::Told,
            _ => Doing::Quiz,
        }
    }

    /// 「請 Natasha 講那一刻」問的那句；波形、游標停在哪（曲線是撥到哪）另外跟著送
    pub fn ask(&self, s: &Study) -> Option<String> {
        let l = self.lab()?;
        let (a, v) = s.told.get(&l.id)?;
        let mine = l.text(a);
        let ok = if v.ok { "答對了" } else { "答錯了" };
        let (what, how) = if l.curve() {
            (
                "現在撥到的這一組曲線",
                "照曲線和量到的時間說為什麼會變快、變慢",
            )
        } else {
            (
                "波形上游標停的那一刻",
                "照波形一步一步說每條訊號為什麼是這個值",
            )
        };
        Some(format!(
            "講一下{what}。題目是「{}」，我答「{mine}」，{ok}。先打個比方，再{how}，最後問我一題，看我有沒有真的懂",
            l.q
        ))
    }
}

impl Client {
    /// 一條學習路（[`EXAMPLE`] 十二站、[`LLM`] 六站）；後端還沒有這塊、或這個範例沒有就是 None
    pub fn eda_journey(&self, ex: &str) -> Result<Option<Journey>> {
        safe_id(ex)?;
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Got {
            #[serde(deserialize_with = "lenient_one")]
            journey: Option<Journey>,
        }
        let path = format!("/api/v1/eda/examples/{ex}");
        match self.get_json::<Got>(&path, &[("panel", "journey".into())]) {
            Ok(g) => Ok(g.journey.filter(|j| !j.stations.is_empty())),
            Err(ApiError::Http(404)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 答一題：對錯、進度都由後端算。`ex` 是哪個範例，十二站的題是 [`EXAMPLE`]
    pub fn eda_answer(&self, ex: &str, lab: &str, a: Answer) -> Result<Verdict> {
        safe_id(ex)?;
        safe_id(lab)?;
        let body = match a {
            Answer::Pick(i) => serde_json::json!({ "answer": i }),
            Answer::Num(n) => serde_json::json!({ "answer": n }),
        };
        let path = format!("/api/v1/eda/examples/{ex}/labs/{lab}");
        let mut v: Verdict = check(self.post(&path, &body)?)?.body_mut().read_json()?;
        // 晶片課的進度在晶片全圖那邊，不能蓋掉學習路的
        if ex == CHIP {
            v.journey = None;
        }
        Ok(v)
    }

    /// 看到哪一站了
    pub fn eda_station(&self, ex: &str, key: &str) -> Result<Progress> {
        safe_id(ex)?;
        safe_id(key)?;
        let path = format!("/api/v1/eda/examples/{ex}/journey");
        let body = serde_json::json!({ "at": key });
        Ok(check(self.post(&path, &body)?)?.body_mut().read_json()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn study() -> Study {
        let mut s = Study::default();
        s.load(0, sample(), false);
        s
    }

    fn lab_of(s: &Study, id: &str) -> Lab {
        let mut labs = s.all.stations.iter().flat_map(|s| &s.labs);
        labs.find(|l| l.id == id).unwrap().clone()
    }

    fn sample() -> Journey {
        serde_json::from_value(serde_json::json!({
            "now": "synth", "again": ["t-hold", "counter-hold"],
            "today": {"seen": ["synth", "timing"], "wrong": ["s-tool"]},
            "stations": [
                {"key": "synth", "no": 5, "title": "合成", "one": "換成真的元件", "goal": "說得出三步", "myth": "只有一種答案",
                 "break": {"do": "拿掉 else", "see": "栓鎖", "fix": "補上"}, "game": null,
                 "labs": [{"id": "s-tool", "kind": "predict", "q": "會一樣嗎？", "options": ["會", "不一定"], "answer": 1, "why": "不該帶", "hint": "想想它認得什麼"}, 7],
                 "read": [{"kind": "wiki", "slug": "a/b", "title": "b"}]},
                {"key": "timing", "no": 6, "title": "時序", "look": "kv", "design": {"name": "gpt2", "layers": 12}, "labs": [{"id": "t-hold", "kind": "calc", "q": "幾 ps？", "unit": "ps"}]},
                {"key": "place", "no": 8, "title": "擺位", "game": "place", "done": true},
                {"key": "x", "no": 9, "title": "新的", "game": "沒看過的"}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn 讀得懂_壞的那格略過_不認得的互動當沒有() {
        let j = sample();
        assert_eq!(j.stations.len(), 4);
        assert_eq!(j.stations[0].labs.len(), 1, "不是題的那個丟掉");
        assert_eq!(j.stations[0].broken.as_ref().unwrap().act, "拿掉 else");
        assert_eq!(j.stations[2].game, Some(Game::Place));
        assert_eq!(j.stations[3].game, None);
        // LLM 那條的站帶設計台起點和「看這裡」（#1195）
        assert_eq!(j.stations[1].look, "kv");
        assert_eq!(j.stations[1].design.as_ref().unwrap()["layers"], 12);
        assert!(j.stations[0].design.is_none() && j.stations[0].look.is_empty());
        assert_eq!(j.here(), 0);
        assert_eq!(j.progress(), "做完 1／4 站");
        let due = j.due();
        assert_eq!(
            (due.len(), due[0].0, due[0].1.id.as_str()),
            (1, 1, "t-hold")
        );
        assert_eq!(j.own(), ["counter-hold"], "範例自己的題");
        let bad: Journey =
            serde_json::from_value(serde_json::json!({"now": 3, "today": null, "again": null}))
                .unwrap();
        assert_eq!(bad, Journey::default());
    }

    #[test]
    fn 後端沒說今天哪一站_接第一個沒做完的() {
        let mut j = sample();
        j.now = None;
        j.stations[0].done = true;
        assert_eq!(j.here(), 1);
        j.stations.iter_mut().for_each(|s| s.done = true);
        assert_eq!(j.here(), 0);
        j.now = Some("place".into());
        assert_eq!(j.here(), 2);
    }

    #[test]
    fn 答完換上後端算的進度() {
        let mut s = study();
        let tool = lab_of(&s, "s-tool");
        let v: Verdict = serde_json::from_value(serde_json::json!({
            "ok": true, "why": "因為",
            "journey": {"now": "timing", "again": [], "today": {"seen": ["synth"], "wrong": []}, "done": ["synth"]}
        }))
        .unwrap();
        let (old, n) = (s.send(), s.send());
        s.got(n, &tool, Answer::Pick(1), v);
        assert!(s.all.stations[0].done);
        assert!(!s.all.stations[2].done, "後端沒列的就不是做完");
        assert!(s.all.due().is_empty());
        assert_eq!(s.at, 0, "答完留在這一站");
        assert_eq!(s.told["s-tool"].1.why, "因為");
        // 沒帶進度的（舊後端）不動原本的
        let n = s.send();
        s.got(n, &tool, Answer::Pick(0), Verdict::default());
        assert!(s.all.stations[0].done);
        // 先送的晚回來：不把做完的改回去
        s.moved(old, Progress::default());
        assert!(s.all.stations[0].done);
    }

    // mutation：拿掉 renew → 隔天該再考的題還寫著答對了，點不了；連剛答的也清 → 答完看不到結果
    #[test]
    fn 隔天該再考的_之前答的不算() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let due = |v: &[&str]| Progress {
            again: ids(v),
            ..Default::default()
        };
        let day = |v: &[&str]| Journey {
            again: ids(v),
            ..sample()
        };
        let mut s = study();
        let hold = lab_of(&s, "t-hold");
        let done = |s: &mut Study| {
            let n = s.send();
            let v = Verdict {
                ok: true,
                journey: Some(due(&["s-tool"])),
                ..Default::default()
            };
            s.got(n, &hold, Answer::Num(1.), v);
            assert!(s.settled("t-hold"), "剛答完的留著");
        };
        // 答別題、換站帶回來的進度
        done(&mut s);
        let n = s.send();
        s.moved(n, due(&["t-hold"]));
        assert!(!s.told.contains_key("t-hold"));
        // 重新整理；開著的那一站留著
        done(&mut s);
        s.at = 1;
        let n = s.send();
        s.load(n, day(&["t-hold"]), true);
        assert!(!s.told.contains_key("t-hold"));
        assert_eq!(s.at, 1);
        // 重新整理的時候答完了：晚回來的那份是舊的，不清
        let n = s.send();
        done(&mut s);
        s.load(n, day(&["t-hold"]), false);
        assert!(s.settled("t-hold"));
        assert_eq!(s.at, 1);
    }

    // mutation：不換成提示 → 第一次答錯就把答案講出來
    #[test]
    fn 第一次答錯給提示_第二次才給解說() {
        let mut s = study();
        let no = || Verdict {
            why: "答案是不一定，因為…".into(),
            ..Verdict::default()
        };
        let say = |s: &mut Study, lab: &str, v: Verdict| {
            let n = s.send();
            s.got(n, &lab_of(s, lab), Answer::Pick(0), v);
            let v = &s.told[lab].1;
            (v.head(), v.why.clone())
        };
        assert_eq!(
            say(&mut s, "s-tool", no()),
            ("還不對，再想一次", "想想它認得什麼".into())
        );
        assert_eq!(s.hint(&s.all.stations[0].labs[0]), None, "已經給了");
        assert_eq!(
            say(&mut s, "s-tool", no()),
            ("還不對，看一下為什麼", no().why),
            "第二次"
        );
        assert_eq!(
            say(&mut s, "t-hold", no()).1,
            no().why,
            "這題沒有提示就給解說"
        );
        let yes = Verdict { ok: true, ..no() };
        assert_eq!(say(&mut s, "s-tool", yes), ("答對了", no().why));
    }

    // mutation：進度當成包在 journey 裡讀 → 換一站，做完的勾全不見
    #[test]
    fn 換站回的進度不多包一層_答題的包在_journey() {
        use crate::api::tests::{client, reply, serve_many};
        let flat = r#"{"now":"timing","again":["t"],"today":{"seen":["timing"],"wrong":[]},"done":["synth"]}"#;
        let ans = format!(r#"{{"ok":true,"why":"因為","journey":{flat}}}"#);
        let (base, h) = serve_many(vec![
            reply("200 OK", "", flat.as_bytes()),
            reply("200 OK", "", ans.as_bytes()),
            reply("200 OK", "", flat.as_bytes()),
            reply("200 OK", "", ans.as_bytes()),
            reply("200 OK", "", flat.as_bytes()),
        ]);
        let c = client(&base);
        let p = c.eda_station(EXAMPLE, "timing").unwrap();
        assert_eq!(
            (p.now.as_deref(), &p.done[..]),
            (Some("timing"), &["synth".to_owned()][..])
        );
        let v = c.eda_answer("adder", "t", Answer::Num(2.5)).unwrap();
        assert_eq!(v.journey, Some(p));
        // LLM 學習路記看到哪一站，記在它自己那條（#1195）
        c.eda_station(LLM, "tokens").unwrap();
        // 晶片課（#1452）：送到晶片全圖那邊，回來的進度不混進學習路
        let v = c.eda_answer(CHIP, "p1", Answer::Pick(0)).unwrap();
        assert!(v.ok && v.journey.is_none());
        assert!(c.lesson_seen("chip-power-01").unwrap().is_none());
        let sent = h.join().unwrap();
        assert!(sent[0].starts_with("post /api/v1/eda/examples/counter-4bit/journey "));
        assert!(sent[0].contains(r#""at": "timing""#));
        assert!(sent[1].starts_with("post /api/v1/eda/examples/adder/labs/t "));
        assert!(sent[1].contains(r#""answer": 2.5"#));
        assert!(sent[2].starts_with("post /api/v1/eda/examples/llm-from-scratch/journey "));
        assert!(sent[3].starts_with("post /api/v1/eda/examples/chip/labs/p1 "));
        assert!(sent[4].starts_with("post /api/v1/eda/examples/chip/journey "));
    }

    #[test]
    fn 首頁那句_迷宮和擺元件那句() {
        let j = sample();
        assert_eq!(
            j.line(EXAMPLE),
            "一顆晶片的旅程 · 做完 1／4 站 · 今天再考 2 題"
        );
        assert_eq!(maze_line(0, 9, 19), None);
        assert!(maze_line(9, 9, 19).unwrap().starts_with("第 9 圈"));
        assert!(maze_line(10, 9, 19).unwrap().starts_with("碰到終點"));
        assert_eq!(maze_line(19, 9, 19).unwrap(), "走完了：這條線最短要 9 步");
        assert!(place_done(15, 14).is_none() && place_done(14, 14).is_some());
    }

    fn example() -> Example {
        serde_json::from_value(serde_json::json!({
            "id": "counter-4bit", "files": [{"name": "c.v"}, {"name": "c_tb.vcd"}],
            "board": {"wave": "c_tb.vcd", "clock": "Top.clk", "parts": [{"kind": "switch", "sig": "Top.en", "name": "允許"}]},
            "labs": [
                {"id": "hold", "kind": "predict", "wave": "c_tb.vcd", "q": "是多少？", "options": ["5", "6"], "answer": 0,
                 "look": {"t": 26, "sigs": ["Top.count", "沒有"]}, "hint": "看條件", "wiki": "a/b/計數器"},
                {"id": "gone", "kind": "predict", "wave": "別的.vcd", "q": "？"},
                {"id": "bug", "kind": "debug", "wave": "c_tb.vcd", "q": "哪一行？", "code": "a\nb", "options": ["1"], "look": "壞的"}
            ]
        }))
        .unwrap()
    }

    // mutation：沒答完就不蓋 → 答案直接看得到；第一次答錯就打開 → 提示白給了
    #[test]
    fn 動手題_先猜的蓋著波形_答完才看那一刻() {
        let ex = example();
        assert_eq!(ex.board.as_ref().unwrap().parts[0].sig, "Top.en");
        assert!(Drill::new(&Example::default(), None).is_none());
        let mut d = Drill::new(&ex, Some("bug")).unwrap();
        assert_eq!((d.labs.len(), d.place()), (2, "第 2／2 題".to_owned()));
        let mut s = Study::default();
        assert!(!d.covered(&s), "找錯題看得到波形");
        d.go(0);
        assert!(d.covered(&s) && d.look(&s).is_none() && d.ask(&s).is_none());
        // 沒寫還沒答 → 她直接把答案說出來
        assert_eq!(
            d.say(&s),
            [
                "動手題第 1／2 題：是多少？",
                "選項 A：5",
                "選項 B：6",
                "他還沒答這一題"
            ]
        );
        let mut long = d.clone();
        long.labs[0].q = "長".repeat(170);
        let say = long.say(&s);
        assert_eq!(say.len(), 6);
        assert!(say.iter().all(|l| l.chars().count() <= 100));
        assert_eq!(say.concat().matches('長').count(), 170, "不截掉");
        assert_eq!(d.lab().unwrap().wiki_title(), "計數器");
        let answer = |s: &mut Study, d: &Drill, i, ok| {
            let n = s.send();
            let v = Verdict {
                ok,
                ..Verdict::default()
            };
            s.got(n, d.lab().unwrap(), Answer::Pick(i), v);
        };
        answer(&mut s, &d, 1, false);
        assert!(d.covered(&s) && d.look(&s).is_none(), "還在想");
        assert_eq!(s.told["hold"].1.why, "看條件");
        assert_eq!(d.doing(&s), Doing::Quiz, "還能再答一次");
        assert_eq!(
            d.say(&s)[3..],
            [
                "他答「6」，答錯了，看了提示，還可以再答一次",
                "提示：看條件"
            ]
        );
        let mut peek = s.clone();
        peek.peek(&d.lab().unwrap().id);
        assert!(!d.covered(&peek));
        answer(&mut s, &d, 0, true);
        assert!(!d.covered(&s));
        assert_eq!(d.look(&s).unwrap().t, 26);
        assert!(d.ask(&s).unwrap().contains("我答「5」，答對了"));
        assert_eq!(d.doing(&s), Doing::Told);
        assert_eq!(d.say(&s)[3], "他答「5」，答對了");
        d.go(9);
        assert_eq!(d.at, 1);
        assert_eq!(d.lab().unwrap().look, None, "讀不懂的那刻當沒有");
    }

    // mutation：沒波形的題丟掉 → 清單說 3 題卻做不完；沒答就擺過去 → 答案先看到
    #[test]
    fn 動手題_只看曲線的_答完才撥到那一組() {
        let run = |at: [u32; 1]| serde_json::json!({"at": at, "t": [0, 1], "signals": [{"name": "Y", "v": [0, 1]}]});
        let mut ex: Example = serde_json::from_value(serde_json::json!({
            "id": "rc", "files": [{"name": "rc.sch"}, {"name": "rc_tb.vcd"}],
            "sweep": {"vdd": 1.8, "knobs": [{"key": "r", "name": "電阻", "unit": "Ω", "values": [1, 2], "start": 0}],
                      "runs": [run([0]), run([1])]},
            "labs": [
                {"id": "swap", "kind": "predict", "q": "會怎樣？", "options": ["快", "慢"], "sweep": [1], "sweep_from": [0], "sweep_row": "rise_ps", "source": "https://a.b/c"},
                {"id": "gone", "kind": "predict", "q": "？", "sweep": [7]},
                {"id": "both", "kind": "debug", "wave": "rc_tb.vcd", "q": "？", "options": ["1"], "sweep": [1], "source": "http://a.b"},
                {"id": "old", "kind": "debug", "wave": "rc_tb.vcd", "q": "？", "options": ["1"], "sweep": "壞的"}
            ]
        }))
        .unwrap();
        let mut d = Drill::new(&ex, None).unwrap();
        let ids: Vec<&str> = d.labs.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, ["swap", "both", "old"], "沒算過那組、又沒波形的不出");
        let l = d.lab().unwrap().clone();
        assert_eq!(
            (l.wave.as_str(), l.link().as_deref()),
            ("rc.sch", Some("https://a.b/c"))
        );
        let mut s = Study::default();
        assert!(d.covered(&s));
        let turn = d.turn(&s).unwrap();
        assert_eq!((turn.from, turn.to), (Some(vec![0]), None));
        assert_eq!(turn.row, "rise_ps");
        assert_eq!(d.words().look, "看那一組");
        let n = s.send();
        s.got(
            n,
            &l,
            Answer::Pick(1),
            Verdict {
                ok: true,
                ..Verdict::default()
            },
        );
        assert!(!d.covered(&s) && d.look(&s).is_none());
        assert_eq!(d.turn(&s).unwrap().to, Some(vec![1]));
        assert!(d.ask(&s).unwrap().starts_with("講一下現在撥到的這一組曲線"));
        d.go(1);
        let l = d.lab().unwrap();
        assert!(l.curve() && l.wave == "rc_tb.vcd" && l.link().is_none());
        d.go(2);
        assert!(!d.lab().unwrap().curve() && d.words().look == "看那一刻");
        ex.sweep = None;
        assert_eq!(Drill::new(&ex, None).unwrap().labs.len(), 2);
    }

    #[test]
    fn 那一刻_檔裡沒有的訊號略過_時間不超出檔() {
        let look = |t| Look {
            t,
            sigs: vec!["Top.c.count".into(), "Top.沒有".into(), "en".into()],
        };
        let sig = |id, name: &str| crate::wave::SigInfo {
            id,
            name: name.into(),
            width: 1,
        };
        let m = |path: &str, signals| Module {
            path: path.into(),
            signals,
        };
        let tree = [
            m("Top", vec![sig(0, "count"), sig(1, "en")]),
            m("Top.c", vec![sig(2, "count"), sig(3, "en")]),
        ];
        assert_eq!(look(26).at(&tree, (0, 90)), (26, vec![2, 1]));
        assert_eq!(look(99).at(&tree, (0, 90)).0, 90);
    }

    #[test]
    fn 給她的話_帶今天看的和答錯的() {
        let (ask, say) = sample().ask(EXAMPLE, 0).unwrap();
        assert!(ask.contains("今天的晶片設計：第 5 站「合成」") && ask.contains("先考我兩題"));
        assert_eq!(say[0], "晶片十二站第 5 站：合成");
        assert!(say.iter().any(|s| s == "今天也看了：時序"));
        assert!(say.iter().any(|s| s == "今天答錯的題：會一樣嗎？"));
        assert!(!say.iter().any(|s| s.contains("今天也看了：合成")));
        assert!(sample().ask(EXAMPLE, 9).is_none());
        // LLM 那條講成 LLM，不說晶片（#1195）
        let (ask, say) = sample().ask(LLM, 0).unwrap();
        assert!(ask.contains("今天的LLM：第 5 站") && !ask.contains("晶片"));
        assert_eq!(say[0], "LLM 學習路第 5 站：合成");
        assert!(sample().line(LLM).starts_with("LLM 學習路 · 做完 1／4 站"));
    }

    #[test]
    fn 以前答對過的題_重開看得出來() {
        let lab = |v| serde_json::from_value::<Lab>(v).unwrap();
        let l = lab(serde_json::json!({"id": "a", "kind": "calc", "q": "?", "done": true}));
        let mut s = Study::default();
        assert!(s.did(&l, false));
        assert_eq!(s.label(&l, false), "算算看 · 答對過");
        assert_eq!(s.label(&l, true), "算算看 · 上次答錯，再考一次");
        assert!(!s.did(&l, true));
        // 這次又答了：下面寫這次的結果
        s.got(1, &l, Answer::Num(1.), Verdict::default());
        assert_eq!(s.label(&l, false), "算算看");
        for v in [
            serde_json::json!({"id": "a", "kind": "calc"}),
            serde_json::json!({"id": "a", "kind": "calc", "done": null}),
        ] {
            assert_eq!(Study::default().label(&lab(v), false), "算算看");
        }
    }

    #[test]
    fn 填的數字() {
        for (s, n) in [
            ("250", 250.),
            (" 250 ps ", 250.),
            ("１６", 16.),
            ("1,024", 1024.),
            ("4.6ns", 4.6),
            ("−0.5", -0.5),
        ] {
            assert_eq!(number(s), Some(n), "{s}");
        }
        for s in ["", "ps", "1 2", "3/4", "1.2.3", "-", "inf", "NaN"] {
            assert_eq!(number(s), None, "{s}");
        }
    }
}
