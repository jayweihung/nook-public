//! 後段流程（#1148）：同一顆計數器從合成跑到簽核，每一站的數字、停在哪、為什麼都是後端跑出來的
//! （`flow=layout` 的 run，跑完帶 `stages`；十二站的 `journey.layout` 是範例附的那份）。
//! 這裡只把它分到十二站的哪一站、跟上一次的比、寫成字；電腦和手機畫的是同一份 [`View`]。
//! 跑過什麼問後端，不存這台：每次打開十二站再問一次，換一台看到的是同一次。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::api::{check, lenient, lenient_one, ApiError, Client, Result};
use crate::eda::{self, error_text, Run, Runs, Worker};
use crate::journey::EXAMPLE;
use crate::links::tpe_md_hm;

/// 後端的 flow 名字，和目前唯一能跑的設計
pub const FLOW: &str = "layout";
pub const DESIGN: &str = "counter";
/// 跑的時候後端最多收這麼多字的 log，之後的看不到（繞線印完就滿了）
const LOG_FULL: usize = 200_000;
/// 一次讀幾筆：別的模擬也算在裡面，太少會擠掉後段流程的
const RUNS: &str = "50";

/// 流程的七站：後端的代號、畫面上的名字、這一站最後一步在 log 裡叫什麼
const STEPS: [(&str, &str, &str); 7] = [
    ("synth", "合成", "Yosys.Synthesis"),
    ("floorplan", "版面", "OpenROAD.Floorplan"),
    ("power", "電源網", "OpenROAD.GeneratePDN"),
    ("place", "擺位", "OpenROAD.DetailedPlacement"),
    ("cts", "時脈樹", "OpenROAD.CTS"),
    ("route", "繞線", "OpenROAD.DetailedRouting"),
    ("signoff", "簽核", "Misc.ReportManufacturability"),
];
const ROUTE: usize = 5;

/// `stage-route.gds` 是流程的第幾站、那站的名字；不是這種檔就沒有
pub(crate) fn stage_of(file: &str) -> Option<(usize, &'static str)> {
    let id = file.strip_prefix("stage-")?.strip_suffix(".gds")?;
    let i = STEPS.iter().position(|s| s.0 == id)?;
    Some((i, STEPS[i].1))
}

fn step_name(id: &str) -> &str {
    (STEPS.iter().find(|s| s.0 == id)).map_or(id, |s| s.1)
}

// ───────── 後端給的 ─────────

/// 兩個旋鈕：時脈週期、核心要塞多滿
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct Knobs {
    pub clock_ns: f64,
    pub util: f64,
}

impl Knobs {
    /// `2 ns、50%`
    pub fn text(&self) -> String {
        format!("{} ns、{}%", self.clock_ns, self.util)
    }
}

/// 旋鈕能轉到哪幾格：只給後端列的
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Choices {
    #[serde(deserialize_with = "lenient")]
    pub clock_ns: Vec<f64>,
    #[serde(deserialize_with = "lenient")]
    pub util: Vec<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Stages {
    #[serde(deserialize_with = "lenient_one")]
    pub knobs: Option<Knobs>,
    /// 停在哪一站；走完是 None
    pub stopped_at: Option<String>,
    /// 工具說的原因，和後端翻好的那句（不認得的錯沒有）
    pub reason: Option<String>,
    pub say: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub stages: Vec<Stage>,
    /// 左、下、右、上
    #[serde(deserialize_with = "lenient")]
    pub die_um: Vec<f64>,
    #[serde(deserialize_with = "lenient")]
    pub core_um: Vec<f64>,
    #[serde(deserialize_with = "lenient")]
    pub used_cells: Vec<UsedCell>,
    /// 最慢的幾條路，最慢的在前
    #[serde(deserialize_with = "lenient")]
    pub paths: Vec<TimedPath>,
    #[serde(deserialize_with = "lenient")]
    pub clock_tree: Vec<ClockNode>,
    pub skew_ns: Option<f64>,
    #[serde(deserialize_with = "lenient_one")]
    pub congestion: Option<Congestion>,
    #[serde(deserialize_with = "lenient_one")]
    pub signoff: Option<Signoff>,
    /// 只有十二站帶的那份才有
    #[serde(deserialize_with = "lenient_one")]
    pub choices: Option<Choices>,
}

/// 一站的結果；沒跑到的只有 id 和 state
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Stage {
    pub id: String,
    /// ok、stopped、skipped
    pub state: String,
    pub cells: Option<f64>,
    pub area_um2: Option<f64>,
    /// 0–1，塞不下時大於 1
    pub util: Option<f64>,
    pub wire_um: Option<f64>,
    pub slack_ns: Option<f64>,
    pub seconds: Option<f64>,
    pub gds: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct UsedCell {
    pub cell: String,
    pub n: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TimedPath {
    pub from: String,
    pub to: String,
    pub slack_ns: f64,
    pub arrive_ns: f64,
    pub need_ns: f64,
    #[serde(deserialize_with = "lenient")]
    pub steps: Vec<PathStep>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PathStep {
    pub inst: String,
    pub cell: String,
    /// external、in、out、cell、wire
    pub kind: String,
    /// 還在時脈那一段
    pub clock: bool,
    pub delay_ns: f64,
}

impl PathStep {
    pub fn name(&self) -> String {
        let clock = if self.clock { "時脈 " } else { "" };
        match self.kind.as_str() {
            "external" => "晶片外面".into(),
            "in" => format!("{clock}{} 進來", self.inst),
            "out" => format!("到 {} 出去", self.inst),
            "wire" => format!("{clock}走線到 {}", self.inst),
            _ => format!("{clock}{} {}", self.inst, self.cell),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ClockNode {
    pub name: String,
    pub cell: String,
    pub parent: Option<usize>,
    pub at_ns: f64,
}

impl ClockNode {
    /// `clkbuf_0_clk clkbuf_16`；根只有名字
    pub fn text(&self) -> String {
        format!("{} {}", self.name, self.cell).trim_end().to_owned()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Congestion {
    pub cols: usize,
    pub rows: usize,
    /// 一列一列，第一格是左下角；1 是剛好滿
    #[serde(deserialize_with = "lenient")]
    pub ratio: Vec<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Signoff {
    pub drc: Option<f64>,
    pub lvs: Option<f64>,
    pub antenna: Option<f64>,
    pub ir_drop_mv: Option<f64>,
    pub power_uw: Option<f64>,
    #[serde(deserialize_with = "lenient")]
    pub corners: Vec<Corner>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Corner {
    pub id: String,
    pub setup_ns: Option<f64>,
    pub hold_ns: Option<f64>,
}

impl Corner {
    /// `max_ss_100C_1v60` → `慢的晶片、100°C、1.60 V`；不認得就照原樣
    fn text(&self) -> String {
        let p: Vec<&str> = self.id.split('_').collect();
        let [_, speed, temp, volt] = p[..] else {
            return self.id.clone();
        };
        let speed = match speed {
            "ss" => "慢的晶片",
            "ff" => "快的晶片",
            "tt" => "一般的晶片",
            s => s,
        };
        let temp = temp.trim_end_matches('C').replace('n', "−");
        format!("{speed}、{temp}°C、{} V", volt.replace('v', "."))
    }
}

impl Signoff {
    /// 每一種溫度、電壓、快慢裡最差的那個：(餘裕, 哪一種)
    fn worst(&self, of: impl Fn(&Corner) -> Option<f64>) -> Option<(f64, String)> {
        (self.corners.iter())
            .filter_map(|c| Some((of(c)?, c)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(v, c)| (v, c.text()))
    }

    /// 還不能送的地方；空的是都過
    fn wrong(&self) -> Vec<String> {
        let mut out = vec![];
        for (n, what) in [
            (self.drc, "設計規則違規"),
            (self.lvs, "跟電路圖對不上"),
            (self.antenna, "天線違規"),
        ] {
            match n {
                Some(0.) => {}
                Some(n) => out.push(format!("{what} {n} 處")),
                None => out.push(format!("沒有{what}的檢查結果")),
            }
        }
        let late = [
            ("setup", self.worst(|c| c.setup_ns)),
            ("hold", self.worst(|c| c.hold_ns)),
        ];
        for (what, w) in late {
            match w {
                Some((v, _)) if v >= 0. => {}
                Some((v, at)) => out.push(format!("{what} 差 {:.2} ns（{at}）", -v)),
                None => out.push(format!("沒有 {what} 的結果")),
            }
        }
        out
    }
}

impl Stages {
    fn stage(&self, id: &str) -> Option<&Stage> {
        self.stages.iter().find(|s| s.id == id)
    }

    /// 停在哪、為什麼；走完是 None
    pub(crate) fn stopped(&self) -> Option<String> {
        let at = step_name(self.stopped_at.as_deref()?);
        let full = |s: &Option<String>| {
            let s = eda::src_text(s.as_deref()?.trim());
            (!s.is_empty()).then_some(s)
        };
        let why = full(&self.say)
            .or_else(|| full(&self.reason).map(|r| format!("工具說：{r}")))
            .unwrap_or_else(|| "工具沒有說原因".into());
        Some(format!("停在「{at}」。{why}"))
    }

    /// 這幾站用到的版圖：檔名
    fn gds(&self, ids: &[&str]) -> Option<&str> {
        ids.iter().find_map(|i| self.stage(i)?.gds.as_deref())
    }

    /// 最慢那條路
    pub fn slowest(&self) -> Option<&TimedPath> {
        self.paths.first().filter(|p| !p.steps.is_empty())
    }
}

// ───────── 給畫面的 ─────────

/// 旋鈕的一格
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pick {
    pub value: f64,
    pub label: String,
    pub on: bool,
}

/// 一列數字：這次、上一次、差多少
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Row {
    pub name: &'static str,
    pub now: String,
    pub was: Option<String>,
    pub diff: Option<String>,
}

/// 這一站的圖
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Pic {
    /// 最慢那條路
    Path,
    Clock,
    /// 擁擠圖
    Jam,
}

/// 一站在流程裡走得怎樣：done、now、todo
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StepAt {
    pub name: &'static str,
    pub state: &'static str,
}

/// 在跑的那一次
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Busy {
    pub line: String,
    pub steps: Vec<StepAt>,
    /// 按了取消，等它停
    pub stopping: bool,
}

/// 十二站的一站裡，後段流程那塊
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct View {
    pub how: String,
    pub clocks: Vec<Pick>,
    pub utils: Vec<Pick>,
    /// 按得下「跑」
    pub can: bool,
    /// 正在送
    pub sending: bool,
    pub busy: Option<Busy>,
    /// 沒送成、沒跑成、讀不到
    pub bad: Option<String>,
    /// 還沒讀到跑過的：可以再試一次
    pub again: bool,
    /// 下面是哪一次的：`這次：2 ns、50%`；有得比就有 `was`
    pub now: String,
    pub was: Option<String>,
    pub stopped: Option<String>,
    /// 轉了哪個旋鈕、該看哪裡
    pub tip: Vec<String>,
    /// 沒走到這一站
    pub here: Option<String>,
    pub rows: Vec<Row>,
    pub notes: Vec<String>,
    pub pic: Option<Pic>,
    pub shapes: Vec<Shape>,
}

/// 一個可以打開的版圖
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Shape {
    pub label: String,
    /// 打開後檔案分頁上的字
    pub title: String,
    pub name: String,
    /// 哪一次跑的；None 是範例附的
    pub run: Option<String>,
}

/// 沒走到、沒有數字
const NONE: &str = "—";

/// 一列：`digits` 位小數，差多少照畫面上看到的位數算
fn row(name: &'static str, unit: &str, digits: usize, now: Option<f64>, was: Was) -> Row {
    let text = |v: f64| format!("{v:.digits$}{unit}").replace('-', "−");
    let k = 10f64.powi(digits as i32);
    let round = |v: f64| (v * k).round() / k;
    Row {
        name,
        now: now.map_or(NONE.into(), text),
        was: was.map(|w| w.map_or(NONE.into(), text)),
        diff: now.zip(was.flatten()).map(|(a, b)| {
            let d = round(a) - round(b);
            if d.abs() * k < 0.5 {
                "一樣".into()
            } else {
                format!("{d:+.digits$}").replace('-', "−")
            }
        }),
    }
}

/// 外層 None 是沒有上一次，裡層是那一次沒有這個數字
type Was = Option<Option<f64>>;

/// 十二站的 `key` 那一站用流程的哪幾步：最後一步沒過，就是沒走到
fn ids(key: &str) -> &'static [&'static str] {
    match key {
        "synth" => &["synth"],
        "timing" => &["place"],
        "floorplan" => &["power", "floorplan"],
        "place" => &["place"],
        "cts" => &["cts"],
        "route" => &["route"],
        "signoff" | "tapeout" => &["signoff"],
        _ => &[],
    }
}

/// 一站的數字、圖、說明
fn fill(v: &mut View, key: &str, now: &Stages, was: Option<&Stages>) {
    let ids = ids(key);
    let id = ids.first().copied().unwrap_or_default();
    v.here = match now.stage(id).map(|s| s.state.as_str()) {
        Some("ok") => None,
        Some("stopped") => Some("就是停在這一站".into()),
        _ => Some("這次沒走到這一站".into()),
    };
    // 沒走到、上一次也沒有的站，一整排「—」沒有用
    let any = now.stage(id).is_some_and(|s| s.state == "ok")
        || was
            .and_then(|w| w.stage(id))
            .is_some_and(|s| s.state == "ok");
    if !any {
        return;
    }
    let mut put = |name, unit: &str, digits, of: &dyn Fn(&Stages) -> Option<f64>| {
        v.rows.push(row(name, unit, digits, of(now), was.map(of)))
    };
    let at = |id: &'static str, of: fn(&Stage) -> Option<f64>| {
        move |s: &Stages| s.stage(id).and_then(of)
    };
    let util = |s: &Stage| s.util.map(|u| u * 100.);
    let side = |b: fn(&Stages) -> &Vec<f64>, i: usize| {
        move |s: &Stages| match b(s)[..] {
            [l, d, r, u] => Some([r - l, u - d][i]),
            _ => None,
        }
    };
    let sign = |of: fn(&Signoff) -> Option<f64>| move |s: &Stages| s.signoff.as_ref().and_then(of);
    match key {
        "synth" => {
            put("元件", " 顆", 0, &at("synth", |s| s.cells));
            put("面積", " µm²", 1, &at("synth", |s| s.area_um2));
            let used: Vec<String> = (now.used_cells.iter())
                .map(|c| format!("{} ×{}", c.cell, c.n))
                .collect();
            if !used.is_empty() {
                v.notes.push(format!("用到的元件：{}", used.join("、")));
            }
            v.notes.push(
                "名字最後的數字是推力，越大推得越快、也越佔地方。dfxtp 是正反器，記一個位元用一顆"
                    .into(),
            );
        }
        "timing" => {
            put("時脈週期", " ns", 2, &|s| Some(s.knobs?.clock_ns));
            put("最晚要到", " ns", 2, &|s| Some(s.slowest()?.need_ns));
            put("實際到的時間", " ns", 2, &|s| {
                Some(s.slowest()?.arrive_ns)
            });
            put("餘裕", " ns", 2, &|s| Some(s.slowest()?.slack_ns));
            if let Some(p) = now.slowest() {
                v.pic = Some(Pic::Path);
                v.notes.push(format!(
                    "最慢的一條：從 {} 到 {}。一段一段加起來就是實際到的時間，最長的那幾段最值得改",
                    p.from, p.to
                ));
            }
        }
        "floorplan" => {
            put("晶片寬", " µm", 1, &side(|s| &s.die_um, 0));
            put("晶片高", " µm", 1, &side(|s| &s.die_um, 1));
            put("核心寬", " µm", 1, &side(|s| &s.core_um, 0));
            put("核心高", " µm", 1, &side(|s| &s.core_um, 1));
            put("塞了多滿", "%", 1, &at("power", util));
            v.notes.push(
                "核心是放元件的地方，外面一圈留給電源環和接腳。塞多滿是元件面積除以核心面積，還沒算之後要加的緩衝器".into(),
            );
        }
        "place" => {
            put("元件", " 顆", 0, &at("place", |s| s.cells));
            put("塞了多滿", "%", 1, &at("place", util));
            put("估的線長", " µm", 1, &at("place", |s| s.wire_um));
            put("餘裕", " ns", 2, &at("place", |s| s.slack_ns));
            v.notes
                .push("線還沒真的接，線長和餘裕都是用元件的位置估的".into());
        }
        "cts" => {
            put("元件", " 顆", 0, &at("cts", |s| s.cells));
            put("塞了多滿", "%", 1, &at("cts", util));
            put("時脈偏斜", " ps", 1, &|s| Some(s.skew_ns? * 1000.));
            put("餘裕", " ns", 2, &at("cts", |s| s.slack_ns));
            if !now.clock_tree.is_empty() {
                v.pic = Some(Pic::Clock);
            }
            v.notes
                .push("多出來的元件是時脈緩衝器，比一般的大很多，所以這一站最容易塞滿".into());
        }
        "route" => {
            put("線長", " µm", 1, &at("route", |s| s.wire_um));
            put("擺位時估的", " µm", 1, &at("place", |s| s.wire_um));
            put("塞了多滿", "%", 1, &at("route", util));
            put("最擠的一格", "%", 0, &|s| {
                let r = &s.congestion.as_ref()?.ratio;
                Some(r.iter().copied().reduce(f64::max)? * 100.)
            });
            put("餘裕", " ns", 2, &at("route", |s| s.slack_ns));
            if now.congestion.as_ref().is_some_and(|c| !c.ratio.is_empty()) {
                v.pic = Some(Pic::Jam);
                v.notes
                    .push("一格是一小塊地方：要走的線除以走得下的線，超過 100% 就繞不過去".into());
            }
        }
        "signoff" => {
            put("設計規則違規", " 處", 0, &sign(|s| s.drc));
            put("跟電路圖對不上", " 處", 0, &sign(|s| s.lvs));
            put("天線違規", " 處", 0, &sign(|s| s.antenna));
            put(
                "最差的 setup",
                " ns",
                2,
                &sign(|s| Some(s.worst(|c| c.setup_ns)?.0)),
            );
            put(
                "最差的 hold",
                " ns",
                2,
                &sign(|s| Some(s.worst(|c| c.hold_ns)?.0)),
            );
            put("耗電", " µW", 1, &sign(|s| s.power_uw));
            put("電源壓降", " mV", 3, &sign(|s| s.ir_drop_mv));
            if let Some(s) = &now.signoff {
                let n = s.corners.len();
                let usual = now.slowest().is_some_and(|p| p.slack_ns >= 0.);
                match s.worst(|c| c.setup_ns) {
                    Some((x, at)) if x < 0. && usual => v.notes.push(format!(
                        "一般的條件過了，可是 {n} 種條件裡最差的（{at}）還差 {:.2} ns。送廠要每一種都過",
                        -x
                    )),
                    Some((_, at)) => v.notes.push(format!(
                        "快慢、溫度、電壓共 {n} 種條件都要算；setup 最差的是{at}"
                    )),
                    None => {}
                }
            }
        }
        "tapeout" => {
            put("晶片寬", " µm", 1, &side(|s| &s.die_um, 0));
            put("晶片高", " µm", 1, &side(|s| &s.die_um, 1));
            put("每一站加起來", " 秒", 0, &|s| {
                s.stages
                    .iter()
                    .filter_map(|x| x.seconds)
                    .reduce(|a, b| a + b)
            });
            if let Some(s) = &now.signoff {
                let bad = s.wrong();
                v.notes.push(if bad.is_empty() {
                    "簽核都過了，送廠交出去的就是這份版圖".into()
                } else {
                    format!("這份還不能送：{}", bad.join("；"))
                });
            }
        }
        _ => {}
    }
}

/// 自己的晶片（#1452）：一次的結果照站拆開，沒有數字的站不列；`(代號, 名字, 內容)`
pub fn parts(now: &Stages, layout: bool) -> Vec<(&'static str, &'static str, View)> {
    let all: &[_] = match layout {
        true => &[
            ("floorplan", "版面"),
            ("place", "擺位"),
            ("cts", "時脈樹"),
            ("route", "繞線"),
            ("timing", "時序"),
            ("signoff", "簽核"),
        ],
        false => &[("synth", "合成")],
    };
    (all.iter())
        .map(|&(key, name)| {
            let mut v = View::default();
            fill(&mut v, key, now, None);
            (key, name, v)
        })
        .filter(|x| !x.2.rows.is_empty())
        .collect()
}

/// 這一站的版圖檔名；沒走到就沒有
pub fn shape_of<'a>(now: &'a Stages, key: &str) -> Option<&'a str> {
    match key {
        "synth" | "timing" => None,
        _ => now.gds(ids(key)),
    }
}

/// 轉了旋鈕，該看哪裡：照兩次真的結果說
fn tips(now: &Stages, was: &Stages) -> Vec<String> {
    let (Some(a), Some(b)) = (now.knobs, was.knobs) else {
        return vec![];
    };
    let mut out = vec![];
    if a.clock_ns != b.clock_ns {
        let (how, slack) = if a.clock_ns < b.clock_ns {
            ("縮短", "變少")
        } else {
            ("放長", "變多")
        };
        let same = if a.util == b.util && now.die_um == was.die_um {
            "晶片還是一樣大，"
        } else {
            ""
        };
        out.push(format!("時脈週期{how}：{same}餘裕{slack}。看第 6 站的時序"));
    }
    if a.util != b.util {
        out.push(if a.util > b.util {
            "塞得更滿：核心變小、線變短，可是空位也少了，緩衝器加不進去就會停在半路。看第 7、8、9 站".into()
        } else {
            "塞得鬆一點：核心變大、線變長，空位多了比較走得完。看第 7、8、9 站".into()
        });
    }
    out
}

/// 這行有工具的錯誤代號（`[DPL-0038] …`）：比「下面這些錯」那種行講得清楚
fn coded(line: &str) -> bool {
    let tag = (line.split_once('[')).and_then(|(_, s)| s.split_once(']'));
    (tag.and_then(|(t, _)| t.split_once('-'))).is_some_and(|(a, n)| {
        a.len() >= 2
            && a.bytes().all(|b| b.is_ascii_uppercase())
            && n.len() >= 3
            && n.bytes().all(|b| b.is_ascii_digit())
    })
}

// ───────── 狀態 ─────────

/// 在跑的那次讀到哪
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Live {
    pub(crate) id: String,
    /// 下次 since 帶這個
    pub(crate) len: usize,
    /// 最後一行還沒印完的
    rest: String,
    /// 做到 [`STEPS`] 的第幾站
    at: usize,
    /// 那一站的最後一步開始了
    past: bool,
    stopping: bool,
}

impl Live {
    pub(crate) fn of(id: &str) -> Live {
        Live {
            id: id.into(),
            ..Live::default()
        }
    }

    /// 做到哪一站
    pub(crate) fn step(&self) -> &'static str {
        STEPS[self.at].1
    }

    /// log 又來一段。工具每一步先印 `Running '步驟' at`；前一站的最後一步過了，下一步就是下一站
    pub(crate) fn read(&mut self, r: &Run) {
        let got = r.log_tail.as_deref().unwrap_or_default();
        if r.log_reset {
            self.rest.clear();
        }
        self.len = (r.log_len).unwrap_or(self.len + got.chars().count());
        self.rest.push_str(got);
        let cut = self.rest.rfind('\n').map_or(0, |i| i + 1);
        for line in self.rest[..cut].lines() {
            let Some((_, s)) = line.split_once("Running '") else {
                continue;
            };
            let Some(step) = s.split_once('\'').map(|x| x.0) else {
                continue;
            };
            // 這一步是哪一站的最後一步：就在那一站；不是的話，過了哪一站的最後一步就是下一站
            if let Some(k) = STEPS.iter().position(|s| s.2 == step) {
                (self.at, self.past) = (k, true);
            } else if self.past {
                (self.at, self.past) = ((self.at + 1).min(STEPS.len() - 1), false);
            }
        }
        self.rest.drain(..cut);
    }
}

/// 後段流程現在的樣子：旋鈕轉到哪、跑過哪幾次、在跑的做到哪。電腦、手機同一份
#[derive(Debug, Clone, Default)]
pub struct Flow {
    pick: Option<Knobs>,
    /// 後段流程的，新的在前
    runs: Vec<Run>,
    /// 拿過整份（帶每一站）的
    full: HashMap<String, Run>,
    live: Option<Live>,
    worker: Worker,
    /// 問過後端跑過什麼了
    known: bool,
    sending: bool,
    bad: Option<String>,
}

/// 讀一輪要帶的：在跑哪一筆、讀到哪；哪幾筆拿過了
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Want {
    live: Option<(String, usize)>,
    have: Vec<String>,
}

/// 讀一輪回來的
#[derive(Debug, Clone)]
pub enum Got {
    /// 還在跑，log 的下一段
    Live(Box<Run>),
    /// 跑過的、要用到的那幾筆的整份、在跑那筆的 log
    All(Runs, Vec<Run>),
}

/// 畫面上放哪兩次：最新跑完的，和再之前旋鈕不一樣的
fn pair(runs: &[Run]) -> (Option<&Run>, Option<&Run>) {
    let mut done = runs.iter().filter(|r| r.status == "done");
    let now = done.next();
    let was = now.and_then(|n| done.find(|r| r.knobs.is_some() && r.knobs != n.knobs));
    (now, was)
}

/// 要拿整份的：放在畫面上的兩次，和最新那次沒跑成的（要看它說什麼）
fn needed(runs: &[Run]) -> Vec<&Run> {
    let (now, was) = pair(runs);
    let broken = runs.first().filter(|r| r.broken());
    [now, was, broken].into_iter().flatten().collect()
}

impl Flow {
    /// 有在跑：每 [`eda::POLL_SECS`] 秒讀一輪
    pub fn active(&self) -> bool {
        self.live.is_some()
    }

    /// 要不要去問：還沒問過（問過失敗的等人按再試一次），或有在跑
    pub fn stale(&self) -> bool {
        self.active() || (!self.known && self.bad.is_none())
    }

    pub fn want(&self) -> Want {
        Want {
            live: self.live.as_ref().map(|l| (l.id.clone(), l.len)),
            have: self.full.keys().cloned().collect(),
        }
    }

    /// 讀一輪回來了；`want` 是送出去時的
    pub fn got(&mut self, want: &Want, got: Result<Got>) {
        let got = match got {
            Ok(g) => g,
            Err(e) => {
                let e = error_text(&e);
                self.bad = Some(match self.active() {
                    true => format!("讀不到進度（{e}），過幾秒自己再試；跑的那邊不受影響"),
                    false => format!("讀不到跑過的（{e}）"),
                });
                return;
            }
        };
        self.bad = None;
        match got {
            Got::Live(r) => {
                // 中間又送了別的、或同一段讀了兩次：不接
                if let Some(l) = (self.live.as_mut())
                    .filter(|l| Some((&l.id, l.len)) == want.live.as_ref().map(|w| (&w.0, w.1)))
                {
                    l.read(&r);
                    if let Some(x) = self.runs.iter_mut().find(|x| x.id == r.id) {
                        x.status.clone_from(&r.status);
                    }
                }
            }
            Got::All(all, full) => {
                self.known = true;
                self.worker = all.worker;
                let was = self.live.take();
                // 這一輪送出去之後才開始跑的，清單還沒有它：留著，繼續讀
                let new = (was.as_ref())
                    .filter(|l| want.live.as_ref().map(|w| &w.0) != Some(&l.id))
                    .filter(|l| all.runs.iter().all(|r| r.id != l.id))
                    .and_then(|l| self.runs.iter().find(|r| r.id == l.id).cloned());
                self.runs = new.into_iter().chain(all.runs).collect();
                let on = self.runs.iter().find(|r| r.active()).map(|r| r.id.clone());
                self.live = on.map(|id| {
                    was.filter(|l| l.id == id).unwrap_or(Live {
                        id,
                        ..Default::default()
                    })
                });
                for r in full {
                    match &mut self.live {
                        Some(l) if l.id == r.id => l.read(&r),
                        // 沒跑完的不算拿過整份
                        _ if r.active() => {}
                        _ => {
                            self.full.insert(r.id.clone(), r);
                        }
                    }
                }
            }
        }
    }

    /// 讀不到的說明收掉、從頭問一次
    pub fn retry(&mut self) {
        (self.known, self.bad) = (false, None);
    }

    /// 又打開十二站：別台可能跑過，再問一次
    pub fn reopen(&mut self) {
        self.known = false;
    }

    /// 轉旋鈕；`choices` 沒有的不收
    pub fn turn(&mut self, all: &Stages, clock_ns: Option<f64>, util: Option<f64>) {
        let (Some(c), Some(mut k)) = (&all.choices, self.knobs(all)) else {
            return;
        };
        if let Some(x) = clock_ns.filter(|x| c.clock_ns.contains(x)) {
            k.clock_ns = x;
        }
        if let Some(x) = util.filter(|x| c.util.contains(x)) {
            k.util = x;
        }
        self.pick = Some(k);
    }

    /// 旋鈕現在轉到哪：沒轉過就是最近送的那一次（在跑的也算）
    fn knobs(&self, all: &Stages) -> Option<Knobs> {
        (self.pick)
            .or_else(|| self.runs.first()?.knobs)
            .or(all.knobs)
    }

    /// 要送出去跑：回旋鈕；在送、在跑、沒有選項是 None
    pub fn start(&mut self, all: &Stages) -> Option<Knobs> {
        let k = self.knobs(all).filter(|_| all.choices.is_some())?;
        if self.sending || self.active() {
            return None;
        }
        (self.sending, self.bad) = (true, None);
        Some(k)
    }

    pub fn started(&mut self, got: Result<Run>) {
        self.sending = false;
        match got {
            Ok(r) => self.arrived(r),
            Err(e) => self.bad = Some(format!("沒送成：{}", error_text(&e))),
        }
    }

    /// 真的送到了（等太久已經不等的那次也算）。清單先讀到它的話，那邊比較新
    pub fn arrived(&mut self, r: Run) {
        if self.runs.iter().any(|x| x.id == r.id) {
            return;
        }
        self.live = Some(Live {
            id: r.id.clone(),
            ..Default::default()
        });
        self.worker = r.worker.clone().unwrap_or_default();
        self.runs.insert(0, r);
    }

    /// 等太久，不等這次送的了：可以再按一次
    pub fn give_up(&mut self) {
        self.sending = false;
    }

    /// 要取消：回是哪一筆
    pub fn stop(&mut self) -> Option<String> {
        let l = self.live.as_mut().filter(|l| !l.stopping)?;
        l.stopping = true;
        Some(l.id.clone())
    }

    pub fn stopped(&mut self, got: Result<()>) {
        // 409 是它剛好跑完了：下一輪就讀到
        if let Err(e) = got.or_else(|e| match e {
            ApiError::Http(409) => Ok(()),
            e => Err(e),
        }) {
            if let Some(l) = &mut self.live {
                l.stopping = false;
            }
            self.bad = Some(format!("沒取消成：{}", error_text(&e)));
        }
    }

    /// 畫面上放哪一次的結果、跟哪一次比；沒跑過就是範例附的那份。後面的字是「這次」「範例」
    fn shown<'a>(&'a self, all: &'a Stages) -> (&'a Stages, Option<&'a Stages>, bool) {
        let of = |r: Option<&Run>| self.full.get(&r?.id)?.stages.as_ref();
        let (now, was) = pair(&self.runs);
        let Some(now) = of(now) else {
            return (all, None, false);
        };
        let was = of(was).or((all.knobs != now.knobs).then_some(all));
        (now, was, true)
    }

    /// 要畫的那張圖用哪一份
    pub fn result<'a>(&'a self, all: &'a Stages) -> &'a Stages {
        self.shown(all).0
    }

    fn busy(&self) -> Option<Busy> {
        let l = self.live.as_ref()?;
        let r = self.runs.iter().find(|r| r.id == l.id)?;
        let what = r.knobs.map(|k| k.text()).unwrap_or_default();
        let queued = r.status == "queued";
        // log 滿了：繞線那步還沒印就看不到了
        let blind = l.len >= LOG_FULL && l.at == ROUTE;
        let line = if l.stopping {
            format!("{what}：取消中…")
        } else if queued {
            format!("{what}：排隊中。{}", self.worker.text())
        } else if blind {
            format!("{what}：在繞線、簽核，後面的訊息太多看不到是哪一步，大約再一分鐘")
        } else {
            format!("{what}：做到「{}」，全部大約一分半", STEPS[l.at].1)
        };
        let steps = (STEPS.iter().enumerate()).map(|(i, s)| StepAt {
            name: s.1,
            state: match i {
                _ if queued => "todo",
                i if i < l.at => "done",
                i if i == l.at || blind => "now",
                _ => "todo",
            },
        });
        Some(Busy {
            line,
            steps: steps.collect(),
            stopping: l.stopping,
        })
    }

    /// 最新那次沒跑成（停在半路不算，那是跑完了）
    fn failed(&self) -> Option<String> {
        let r = self.runs.first()?;
        let what = r.knobs.map(|k| k.text()).unwrap_or_default();
        let when = (r.created_at.as_deref().and_then(tpe_md_hm))
            .map_or(String::new(), |t| format!("{t} 那次"));
        let head = format!("{when}（{what}）{}", r.status_text());
        match r.status.as_str() {
            "cancelled" => Some(format!("{head}，下面是更早的結果")),
            "done" => (self.full.get(&r.id).is_some_and(|f| f.stages.is_none()))
                .then(|| format!("{head}，可是沒有留下每一站的結果，再跑一次")),
            _ if r.broken() => {
                let log = self.full.get(&r.id).and_then(|f| f.log_tail.as_deref());
                let last = |of: fn(&str) -> bool| log?.lines().rev().find(|l| of(l));
                let why = last(coded).or_else(|| last(eda::log_bad));
                Some(match why {
                    Some(w) => format!("{head}：{}", eda::src_text(w.trim())),
                    None => format!("{head}，再跑一次"),
                })
            }
            _ => None,
        }
    }

    /// 十二站的 `key` 那一站要畫的；這一站沒有、後端還沒有旋鈕是 None
    pub fn view(&self, all: &Stages, key: &str) -> Option<View> {
        let c = all.choices.as_ref()?;
        if ids(key).is_empty() || c.clock_ns.is_empty() || c.util.is_empty() {
            return None;
        }
        let k = self.knobs(all)?;
        let picks = |all: &[f64], on: f64, unit: &str| {
            (all.iter())
                .map(|&value| Pick {
                    value,
                    label: format!("{value}{unit}"),
                    on: value == on,
                })
                .collect()
        };
        let (now, was, mine) = self.shown(all);
        let name = |s: &Stages, who: &str| match s.knobs {
            Some(k) => format!("{who} {}", k.text()),
            None => who.to_owned(),
        };
        let example = |s: &Stages| std::ptr::eq(s, all);
        let busy = self.busy();
        let mut v = View {
            how: "同一顆計數器，轉旋鈕真的再跑一次，每一站的數字會跟上一次比。大約一分半".into(),
            clocks: picks(&c.clock_ns, k.clock_ns, " ns"),
            utils: picks(&c.util, k.util, "%"),
            can: busy.is_none() && !self.sending,
            sending: self.sending,
            again: !self.known && !self.active() && self.bad.is_some(),
            bad: self.bad.clone().or_else(|| self.failed()),
            now: name(now, if mine { "這次" } else { "範例" }),
            was: was.map(|w| name(w, if example(w) { "範例" } else { "上一次" })),
            stopped: now.stopped(),
            tip: was.map(|w| tips(now, w)).unwrap_or_default(),
            busy,
            ..Default::default()
        };
        fill(&mut v, key, now, was);
        // 規劃那一步的版圖幾乎是空的，看鋪好電源網的
        let (done, before) = pair(&self.runs);
        let shape = |s: &Stages, run: Option<&Run>, label: String| {
            Some(Shape {
                label,
                title: format!("計數器 · {}", name(s, step_name(ids(key)[0]))),
                name: s.gds(ids(key))?.to_owned(),
                run: run.filter(|_| !example(s)).map(|r| r.id.clone()),
            })
        };
        if !matches!(key, "synth" | "timing") {
            v.shapes = [
                shape(now, done, "看這一站的版圖".into()),
                was.and_then(|w| {
                    let who = if example(w) { "範例" } else { "上一次" };
                    shape(w, before, format!("{who}的版圖"))
                }),
            ]
            .into_iter()
            .flatten()
            .collect();
        }
        Some(v)
    }
}

impl View {
    /// 給 Natasha 看的：這一站的數字，一條一件事
    pub fn say(&self) -> Vec<String> {
        let mut out = vec![];
        let head = match &self.was {
            Some(w) => format!("後段流程的結果（{}；比的是{w}）", self.now),
            None => format!("後段流程的結果（{}）", self.now),
        };
        let rows: Vec<String> = (self.rows.iter())
            .map(|r| match &r.was {
                Some(w) => format!("{} {}（之前 {w}）", r.name, r.now),
                None => format!("{} {}", r.name, r.now),
            })
            .collect();
        if !rows.is_empty() {
            out.push(format!("{head}：{}", rows.join("、")));
        }
        out.extend(self.stopped.iter().map(|s| format!("{}：{s}", self.now)));
        out
    }
}

impl Client {
    /// 送一次後段流程
    pub fn eda_layout(&self, k: Knobs) -> Result<Run> {
        // 利用率後端收整數
        let knobs = serde_json::json!({ "clock_ns": k.clock_ns, "util": k.util as u32 });
        let body = serde_json::json!({ "design": DESIGN, "flow": FLOW, "knobs": knobs });
        Ok(check(self.post("/api/v1/eda/runs", &body)?)?
            .body_mut()
            .read_json()?)
    }

    /// 讀一輪：有在跑就接它的 log，跑完了（或沒在跑）就看跑過哪些、把要放在畫面上的那幾筆拿齊
    pub fn eda_flow(&self, w: &Want) -> Result<Got> {
        if let Some((id, len)) = &w.live {
            let r = self.eda_run_since(id, *len)?;
            if r.active() {
                return Ok(Got::Live(Box::new(r)));
            }
        }
        let mut all: Runs = self.get_json(
            "/api/v1/eda/runs",
            &[("design", DESIGN.into()), ("limit", RUNS.into())],
        )?;
        all.runs.retain(|r| r.flow == FLOW);
        let mut full = vec![];
        for r in needed(&all.runs) {
            if !w.have.contains(&r.id) {
                full.push(self.eda_run(&r.id)?);
            }
        }
        if let Some(r) = all.runs.iter().find(|r| r.active()) {
            full.push(self.eda_run_since(&r.id, 0)?);
        }
        Ok(Got::All(all, full))
    }

    /// 下載一站的版圖
    pub fn eda_shape(&self, s: &Shape, dir: &Path) -> std::result::Result<PathBuf, String> {
        let bad = |e: ApiError| error_text(&e);
        match &s.run {
            Some(id) => self.eda_artifact(&self.eda_run(id).map_err(bad)?, &s.name, dir),
            None => {
                let ex = self.eda_example_detail(EXAMPLE).map_err(bad)?;
                let i = ex.files.iter().position(|f| f.name == s.name);
                let ex = i.and_then(|i| ex.with_open(i));
                self.eda_example(&ex.ok_or_else(|| format!("範例沒有 {}", s.name))?, dir)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};
    use serde_json::json;

    /// 真的跑出來的三份：10 ns／40% 走完、2 ns／40% 走完、2 ns／50% 停在繞線
    fn real(k: &str) -> Stages {
        let s = match k {
            "10-40" => include_str!("../tests/flow/10-40.json"),
            "2-40" => include_str!("../tests/flow/2-40.json"),
            _ => include_str!("../tests/flow/2-50.json"),
        };
        serde_json::from_str(s).unwrap()
    }

    fn all() -> Stages {
        Stages {
            choices: Some(Choices {
                clock_ns: vec![0.8, 2., 10.],
                util: vec![40., 50.],
            }),
            ..real("10-40")
        }
    }

    fn run(id: &str, status: &str, k: &str) -> Run {
        let s = real(k);
        Run {
            id: id.into(),
            flow: FLOW.into(),
            status: status.into(),
            knobs: s.knobs,
            stages: (status == "done").then_some(s),
            ..Default::default()
        }
    }

    fn after(runs: Vec<Run>) -> Flow {
        let mut f = Flow::default();
        let full = runs.clone();
        let all = Runs {
            runs,
            ..Default::default()
        };
        f.got(&f.want(), Ok(Got::All(all, full)));
        f
    }

    fn find<'a>(v: &'a View, name: &str) -> &'a Row {
        v.rows.iter().find(|r| r.name == name).unwrap()
    }

    #[test]
    fn 沒跑過_畫範例附的_沒有上一次() {
        let (f, all) = (Flow::default(), all());
        assert!(f.stale() && !f.active());
        let v = f.view(&all, "timing").unwrap();
        assert_eq!(
            (v.now.as_str(), &v.was, v.can),
            ("範例 10 ns、40%", &None, true)
        );
        assert_eq!(find(&v, "餘裕").now, "6.76 ns");
        assert_eq!(find(&v, "餘裕").diff, None);
        assert_eq!(v.pic, Some(Pic::Path));
        assert!(v.clocks[2].on && v.utils[0].on, "旋鈕停在範例那次");
        assert_eq!(f.view(&all, "rtl"), None, "前面幾站沒有");
        assert_eq!(f.view(&real("10-40"), "timing"), None, "後端還沒給旋鈕");
    }

    #[test]
    fn 每一站都有數字_版圖是範例的檔() {
        let (f, all) = (Flow::default(), all());
        for (key, name, now) in [
            ("synth", "元件", "19 顆"),
            ("floorplan", "晶片寬", "34.4 µm"),
            ("place", "估的線長", "210.4 µm"),
            ("cts", "時脈偏斜", "0.8 ps"),
            ("route", "最擠的一格", "70%"),
            ("signoff", "設計規則違規", "0 處"),
            ("tapeout", "晶片高", "45.2 µm"),
        ] {
            let v = f.view(&all, key).unwrap();
            assert_eq!(find(&v, name).now, now, "{key}");
            assert!(v.rows.iter().all(|r| r.now != NONE), "{key} {:?}", v.rows);
            assert!(v.here.is_none() && v.stopped.is_none());
            assert_eq!(v.shapes.len(), usize::from(key != "synth"), "{key}");
            assert!(v.shapes.iter().all(|s| s.run.is_none()));
        }
        assert_eq!(
            f.view(&all, "floorplan").unwrap().shapes[0].name,
            "stage-power.gds"
        );
    }

    #[test]
    fn 轉旋鈕前後比得出來() {
        let all = all();
        // 中間那次旋鈕一樣、最上面那次取消的都不拿來比
        let f = after(vec![
            run("d", "cancelled", "2-50"),
            run("c", "done", "2-40"),
            run("b", "done", "2-40"),
            run("a", "done", "2-50"),
        ]);
        let v = f.view(&all, "place").unwrap();
        assert_eq!(v.now, "這次 2 ns、40%");
        assert_eq!(v.was.as_deref(), Some("上一次 2 ns、50%"));
        assert_eq!(
            find(&v, "塞了多滿"),
            &Row {
                name: "塞了多滿",
                now: "51.0%".into(),
                was: Some("64.4%".into()),
                diff: Some("−13.4".into())
            }
        );
        assert_eq!(
            find(&v, "餘裕").diff.as_deref(),
            Some("一樣"),
            "看得到的位數一樣"
        );
        assert!(v.tip[0].starts_with("塞得鬆一點") && v.tip.len() == 1);
        assert_eq!(v.shapes[0].run.as_deref(), Some("c"));
        assert_eq!(v.shapes[1].run.as_deref(), Some("a"));
        assert!(v.bad.unwrap().contains("已取消"));

        // 只跑過一次：跟範例比，時脈縮短、晶片一樣大
        let f = after(vec![run("c", "done", "2-40")]);
        let v = f.view(&all, "signoff").unwrap();
        assert_eq!(v.was.as_deref(), Some("範例 10 ns、40%"));
        assert!(v.tip[0].contains("晶片還是一樣大，餘裕變少"), "{:?}", v.tip);
        assert_eq!(find(&v, "最差的 setup").now, "−0.30 ns");
        assert!(
            v.notes[0].contains("（慢的晶片、100°C、1.60 V）還差 0.30 ns"),
            "{:?}",
            v.notes
        );
        assert_eq!(v.shapes[1].run, None, "範例的版圖");
        let t = f.view(&all, "tapeout").unwrap();
        assert!(
            t.notes[0].starts_with("這份還不能送：setup 差 0.30 ns"),
            "{:?}",
            t.notes
        );
        assert!(v.say()[0].contains("最差的 setup −0.30 ns（之前"));
    }

    #[test]
    fn 停在半路_說停在哪為什麼_沒走到的站也畫得出來() {
        let all = all();
        let mut r = run("a", "done", "2-50");
        r.stages.as_mut().unwrap().say = Some("空位用完了。把利用率調低".into());
        let f = after(vec![r]);
        let v = f.view(&all, "route").unwrap();
        assert_eq!(
            v.stopped.as_deref(),
            Some("停在「繞線」。空位用完了。把利用率調低")
        );
        assert_eq!(v.here.as_deref(), Some("就是停在這一站"));
        let l = find(&v, "線長");
        assert_eq!(
            (l.now.as_str(), l.was.as_deref(), &l.diff),
            (NONE, Some("382.0 µm"), &None)
        );
        assert_eq!((v.pic, v.shapes.len()), (None, 1), "只有範例的版圖");
        assert!(v.shapes[0].run.is_none() && v.shapes[0].label == "範例的版圖");
        let v = f.view(&all, "signoff").unwrap();
        assert_eq!(v.here.as_deref(), Some("這次沒走到這一站"));
        let v = f.view(&all, "cts").unwrap();
        assert_eq!((v.here, v.pic), (None, Some(Pic::Clock)));
        // 後端不認得的錯：給工具的原句
        let f = after(vec![run("a", "done", "2-50")]);
        let v = f.view(&all, "synth").unwrap();
        assert!(v.stopped.unwrap().contains("工具說：[DPL-0038]"));
    }

    #[test]
    fn 跑的時候照log說做到哪_斷在半行也接得起來() {
        let all = all();
        let mut f = Flow::default();
        f.turn(&all, Some(2.), Some(7.));
        assert_eq!(
            f.start(&all),
            Some(Knobs {
                clock_ns: 2.,
                util: 40.
            }),
            "沒有的選項不收"
        );
        assert_eq!(f.start(&all), None, "送的時候不能再按");
        assert!(!f.view(&all, "cts").unwrap().can);
        f.started(Ok(run("x", "queued", "2-40")));
        let line = |f: &Flow| f.view(&all, "cts").unwrap().busy.unwrap();
        assert!(line(&f).line.contains("排隊中。模擬機離線"));
        let send = |f: &mut Flow, s: &str, len: usize| {
            let r = Run {
                log_tail: Some(s.into()),
                log_len: Some(len),
                ..run("x", "running", "2-40")
            };
            f.got(&f.want(), Ok(Got::Live(Box::new(r))));
        };
        send(
            &mut f,
            "[V] Running 'Verilator.Lint' at\n[V] Running 'Yosys.Syn",
            40,
        );
        assert!(line(&f).line.contains("做到「合成」"));
        send(&mut f, "thesis' at\n[I] Checker\n", 60);
        assert!(line(&f).line.contains("做到「合成」"), "最後一步還在跑");
        send(&mut f, "[V] Running 'OpenROAD.STAPrePNR' at\n", 90);
        assert!(line(&f).line.contains("做到「版面」"));
        send(
            &mut f,
            "[V] Running 'OpenROAD.CTS' at\n[V] Running 'OpenROAD.ResizerTimingPostCTS' at\n",
            200,
        );
        let b = line(&f);
        assert!(b.line.contains("做到「繞線」"), "{}", b.line);
        assert_eq!(
            b.steps.iter().map(|s| s.state).collect::<Vec<_>>(),
            ["done", "done", "done", "done", "done", "now", "todo"]
        );
        // 訊息滿了：後面看不到
        send(&mut f, "", LOG_FULL);
        assert!(line(&f).line.contains("看不到是哪一步"));
        // 舊的一段晚到：不接
        let old = Want {
            live: Some(("x".into(), 60)),
            have: vec![],
        };
        f.got(
            &old,
            Ok(Got::Live(Box::new(Run {
                log_len: Some(90),
                ..run("x", "running", "2-40")
            }))),
        );
        assert!(line(&f).line.contains("看不到是哪一步"));
        // 斷線：說一聲，接著等
        f.got(&f.want(), Err(ApiError::Http(502)));
        let v = f.view(&all, "cts").unwrap();
        assert!(v.bad.unwrap().contains("跑的那邊不受影響") && f.active() && !v.again);
        // 取消：剛好跑完了不算錯
        assert_eq!(f.stop().as_deref(), Some("x"));
        assert_eq!(f.stop(), None);
        f.stopped(Err(ApiError::Http(409)));
        assert!(line(&f).stopping);
        f.stopped(Err(ApiError::Http(500)));
        assert!(!line(&f).stopping && f.view(&all, "cts").unwrap().bad.is_some());
    }

    #[test]
    fn 沒送成_沒跑成_讀不到都有話說() {
        let all = all();
        let mut f = Flow::default();
        f.start(&all).unwrap();
        f.started(Err(ApiError::Http(429)));
        let v = f.view(&all, "place").unwrap();
        assert_eq!(
            v.bad.as_deref(),
            Some("沒送成：排隊已滿（最多 5 個），等前面的跑完")
        );
        assert!(v.can && !v.sending);
        f.got(&f.want(), Err(ApiError::Http(500)));
        assert!(f.view(&all, "place").unwrap().again);
        f.retry();
        assert!(f.stale() && f.view(&all, "place").unwrap().bad.is_none());

        let mut bad = run("x", "failed", "2-40");
        bad.log_tail = Some("好\n%Error: rtl/counter.v:3 壞了\n結束\n".into());
        let f = after(vec![bad, run("a", "done", "2-50")]);
        let v = f.view(&all, "place").unwrap();
        assert!(v
            .bad
            .unwrap()
            .ends_with("失敗：%Error: rtl/counter.v:3 壞了"));
        assert_eq!(v.now, "這次 2 ns、50%", "下面還是上一次跑完的");
        // 工具的錯誤代號比「下面這些錯」那行清楚；警告的代號不算
        let mut bad = run("x", "failed", "2-40");
        bad.log_tail = Some(
            "[1:2] [W] [A.B] [RSZ-0062] x\n  [PDN-0185] too narrow  \nfollowing errors:\n".into(),
        );
        let v = after(vec![bad]).view(&all, "place").unwrap();
        assert!(v.bad.unwrap().ends_with("失敗：[PDN-0185] too narrow"));
        assert!(v.can);
        // 後端說跑完了、可是沒有每一站的
        let mut none = run("x", "done", "2-40");
        none.stages = None;
        let v = after(vec![none]).view(&all, "place").unwrap();
        assert!(v.bad.unwrap().contains("沒有留下") && v.now.starts_with("範例"));
    }

    #[test]
    fn 讀一輪_跑完才換成清單_只拿要用的整份() {
        let on = json!({"id": "x", "flow": "layout", "status": "running", "log_tail": "Running 'OpenROAD.CTS' at\n", "log_len": 9});
        let list = json!({"worker": {"online": true}, "runs": [
            {"id": "i", "flow": "icarus", "status": "done"},
            {"id": "x", "flow": "layout", "status": "done", "knobs": {"clock_ns": 2.0, "util": 50}},
            {"id": "y", "flow": "layout", "status": "done", "knobs": {"clock_ns": 2.0, "util": 50}},
            {"id": "z", "flow": "layout", "status": "done", "knobs": {"clock_ns": 10.0, "util": 40}}
        ]});
        let mut x = json!({"id": "x", "flow": "layout", "status": "done", "log_reset": true});
        x["stages"] = serde_json::from_str(include_str!("../tests/flow/2-50.json")).unwrap();
        let (base, seen) = serve_many(vec![
            reply("200 OK", "", on.to_string().as_bytes()),
            reply("200 OK", "", x.to_string().as_bytes()),
            reply("200 OK", "", list.to_string().as_bytes()),
            reply("200 OK", "", x.to_string().as_bytes()),
        ]);
        let api = client(&base);
        let all = all();
        let mut f = Flow::default();
        f.started(Ok(Run {
            stages: None,
            ..run("x", "queued", "2-50")
        }));
        f.full.insert("z".into(), run("z", "done", "10-40"));
        let w = f.want();
        f.got(&w, api.eda_flow(&w));
        assert_eq!(
            f.view(&all, "cts").unwrap().busy.unwrap().steps[4].state,
            "now"
        );
        let w = f.want();
        f.got(&w, api.eda_flow(&w));
        assert!(!f.active() && !f.stale());
        let v = f.view(&all, "cts").unwrap();
        assert_eq!(
            (v.now.as_str(), v.was.as_deref()),
            ("這次 2 ns、50%", Some("上一次 10 ns、40%"))
        );
        let seen: Vec<String> = seen
            .join()
            .unwrap()
            .iter()
            .map(|r| r.lines().next().unwrap().to_owned())
            .collect();
        assert!(seen[0].contains("/runs/x?since=0"), "{seen:?}");
        assert!(seen[1].contains("/runs/x?since=9"), "{seen:?}");
        assert!(seen[2].contains("limit=50"), "{seen:?}");
        assert_eq!(seen.len(), 4, "z 拿過了、y 旋鈕一樣，都不拿");
    }

    #[test]
    fn 送跑之後才回來的舊清單不會弄丟這次() {
        let all = all();
        let list = |runs: Vec<Run>| {
            Ok(Got::All(
                Runs {
                    runs,
                    ..Default::default()
                },
                vec![],
            ))
        };
        let queued = || Run {
            stages: None,
            ..run("x", "queued", "2-50")
        };
        let old = || run("a", "done", "2-40");
        let mut f = Flow::default();
        let w = f.want();
        f.start(&all).unwrap();
        f.started(Ok(queued()));
        f.got(&w, list(vec![old()]));
        let v = f.view(&all, "cts").unwrap();
        assert!(f.active() && !v.can && v.busy.is_some());
        assert_eq!(f.runs.len(), 2);
        // 下一輪問的就是它；跑完了照清單的
        let w = f.want();
        assert_eq!(w.live.as_ref().unwrap().0, "x");
        f.got(&w, list(vec![run("x", "done", "2-50"), old()]));
        assert!(!f.active() && f.runs.len() == 2);

        // 等太久按再試：清單先回來、送的那次才到；反過來也一樣，不會變成兩筆
        let mut f = Flow::default();
        f.start(&all).unwrap();
        f.give_up();
        f.retry();
        f.got(&f.want(), list(vec![old()]));
        assert!(!f.active());
        f.arrived(queued());
        assert!(f.active() && !f.view(&all, "cts").unwrap().can);
        f.arrived(queued());
        assert_eq!(f.runs.len(), 2);

        // 別台又開了一筆：清單拿到一半的不算拿過整份
        let mut f = Flow::default();
        let w = f.want();
        f.started(Ok(queued()));
        let other = Run {
            stages: None,
            ..run("o", "running", "2-40")
        };
        let runs = Runs {
            runs: vec![other.clone()],
            ..Default::default()
        };
        f.got(&w, Ok(Got::All(runs, vec![other])));
        assert_eq!(f.want().live.unwrap().0, "x");
        assert!(f.want().have.is_empty());

        // 又打開十二站再問一次，畫面先留著
        let mut f = after(vec![old()]);
        assert!(!f.stale());
        f.reopen();
        assert!(f.stale() && f.view(&all, "cts").unwrap().now.starts_with("這次"));
    }

    #[test]
    fn 送出去的只有設計_流程_兩個旋鈕() {
        let (base, seen) = serve_many(vec![reply(
            "202 Accepted",
            "",
            br#"{"id": "x", "status": "queued", "flow": "layout"}"#,
        )]);
        let r = client(&base)
            .eda_layout(Knobs {
                clock_ns: 0.8,
                util: 40.,
            })
            .unwrap();
        assert_eq!(r.id, "x");
        let got = seen.join().unwrap();
        let body = &got[0][got[0].find('{').unwrap()..=got[0].rfind('}').unwrap()];
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(body).unwrap(),
            json!({"design": "counter", "flow": "layout", "knobs": {"clock_ns": 0.8, "util": 40}})
        );
    }
}
