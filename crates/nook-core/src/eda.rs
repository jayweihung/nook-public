//! 晶片模擬（#680）：家裡的 eda-worker 回報設計、領工作跑 Icarus／Verilator，Nook 電腦版晶片頁只送跑、看狀態、拿波形。
//! 後端 `/api/v1/eda`（quarktech #6082）只認站長的 Nook 登入；qtk_ 金鑰、link token 會 401/403。
//! 型別欄位都 serde(default)：後端多給、少給都不壞。下載的檔核過 sha256 才交出去，名字只收 [`ARTIFACTS`] 那幾個。
//! 範例（#687）：後端固定的教學案例，檔案鏡像在本站；一個案例的檔下載到同一個資料夾，核過 sha256 再打開。

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::api::{check, copy_limited, lenient, lenient_one, ApiError, Client, Hashing, Result};
use crate::links::{safe_id, tpe_md_hm};
use crate::natasha::{design_key, NO_FILE};
use crate::scope::Spice;
use crate::wave::{self, Module, Radix, Scale, SigId};

/// 有在排隊、在跑的時候多久重讀一次
pub const POLL_SECS: u64 = 4;
/// 送跑的鈕：(flow, 鈕上的字)；yosys 是合成（不出波形，出元件統計）；systemc 編設計裡的 .cpp 模型來跑（出波形），
/// 沒有 .cpp 的設計不給（見 [`Design::flows`]）
pub const FLOWS: [(&str, &str); 6] = [
    ("compare", "比對兩邊"),
    ("systemc", "SystemC"),
    ("icarus", "Icarus"),
    ("verilator", "Verilator"),
    ("yosys", "Yosys 合成"),
    ("spice", "示波器"),
];
/// 示波器只有這兩顆閘有電晶體的電路圖可以算
const SPICE: [&str; 2] = ["inv", "nand2"];
/// Yosys 合成出的網表（電路圖從它排，見 [`crate::netlist`]）
pub const NETLIST: &str = "netlist.json";
/// 範例先合成好的那份（後端存的，內容跟 [`NETLIST`] 同一種）
const CIRCUIT: &str = "circuit.json";

/// 這個檔名是 Yosys 的網表：畫成電路圖
pub fn is_net(name: &str) -> bool {
    [NETLIST, CIRCUIT].contains(&name)
}

/// 後端只給這幾個檔，下載也只收這幾個；stage-*.gds 是後段流程（見 [`crate::flow`]）每一站的版圖
pub const ARTIFACTS: [&str; 9] = [
    "wave.fst",
    "wave.vcd",
    "run.log",
    "stage-floorplan.gds",
    "stage-power.gds",
    "stage-place.gds",
    "stage-cts.gds",
    "stage-route.gds",
    "stage-signoff.gds",
];

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Worker {
    pub online: bool,
    pub busy: bool,
    /// 沒有原因時後端可能給 null（#1195 訓練機）
    #[serde(deserialize_with = "null_str")]
    pub reason: String,
}

impl Worker {
    /// 晶片頁那一行：`模擬機閒置`、`模擬機忙：跑 alu`、`模擬機忙：主機忙（load 高）`
    pub fn text(&self) -> String {
        let reason = self.reason.trim();
        match (self.online, self.busy) {
            (false, _) => "模擬機離線（送了會排隊，等它上線）".into(),
            (true, true) if !reason.is_empty() => format!("模擬機忙：{reason}"),
            (true, true) => "模擬機忙".into(),
            (true, false) => "模擬機閒置".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DesignFile {
    pub path: String,
    pub size: u64,
    /// 原始碼純文字：只有 [`Client::eda_design`] 給（worker 只送小的文字檔，大的、二進位的沒有）
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Design {
    pub name: String,
    pub files: Vec<DesignFile>,
    pub sha: String,
    /// 帶 `?fields=rtl` 才有（#719 ③）：每個模組的訊號宣告在哪行、哪幾行驅動它
    pub rtl: Option<Rtl>,
    /// 這個設計的說明（#698，後端 design_notes.json，跟範例同格式）：比喻、看波形時看哪裡、名詞；沒寫是 null／空。
    /// 說明是格子手寫、後端照原樣轉的：型別不對就當沒寫（名詞只丟寫壞的那條），不能讓整份設計清單解析不了
    #[serde(deserialize_with = "loose_str")]
    pub story: Option<String>,
    #[serde(deserialize_with = "loose_str")]
    pub look_at: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub concepts: Vec<Concept>,
}

impl Design {
    /// 這個設計能送哪幾種：SystemC、比對兩邊要有 .cpp 才編得起來，示波器只有 [`SPICE`] 那幾個，其他都給
    pub fn flows(&self) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
        let model = self.files.iter().any(|f| ext(&f.path) == "cpp");
        (FLOWS.iter().copied()).filter(move |(f, _)| match *f {
            "systemc" | "compare" => model,
            "spice" => SPICE.contains(&self.name.as_str()),
            _ => true,
        })
    }
}

/// 是字串才收，其他（數字、陣列、物件）當沒有
fn loose_str<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<String>, D::Error> {
    Ok(serde_json::Value::deserialize(d)?
        .as_str()
        .map(str::to_owned))
}

/// 字串欄位給了 null（或別的型別）當空字串
fn null_str<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    Ok(serde_json::Value::deserialize(d)?
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

/// 後端用正則解析設計的 Verilog（照設計 sha 快取）；解析失敗 modules 是空的、error 寫原因
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Rtl {
    pub sha: String,
    /// eda.json 寫的頂層；沒寫是 None
    pub top: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub modules: Vec<RtlModule>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RtlModule {
    pub name: String,
    pub file: String,
    pub line: usize,
    #[serde(deserialize_with = "lenient")]
    pub signals: Vec<RtlSignal>,
    #[serde(deserialize_with = "lenient")]
    pub instances: Vec<RtlInstance>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RtlSignal {
    pub name: String,
    /// input、output、inout、wire、reg、logic…
    pub kind: String,
    pub width: u32,
    pub file: String,
    pub line: usize,
    /// assign、always 裡寫到它的行
    #[serde(deserialize_with = "lenient")]
    pub drivers: Vec<SrcAt>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SrcAt {
    pub file: String,
    pub line: usize,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RtlInstance {
    pub name: String,
    pub module: String,
    pub file: String,
    pub line: usize,
}

impl Rtl {
    /// 波形的完整路徑（`Top.dut.count`）找到原始碼裡的那個訊號：第一段是最上層模組
    /// （波形最上層通常是 testbench，跟 eda.json 的 top 不一定一樣，兩個都試），
    /// 中間每段是實例名，照 instances 走到下一個模組；最後一段是訊號名（`count[3:0]` 的範圍不算）
    pub fn locate(&self, path: &str) -> Option<&RtlSignal> {
        let module = |n: &str| self.modules.iter().find(|m| m.name == n);
        let mut segs = path.split('.');
        let first = segs.next()?;
        let mut rest: Vec<&str> = segs.collect();
        let name = rest.pop()?;
        let name = name.split_once('[').map_or(name, |(a, _)| a).trim_end();
        let mut m = module(first).or_else(|| self.top.as_deref().and_then(module))?;
        for inst in rest {
            let i = m.instances.iter().find(|i| i.name == inst)?;
            m = module(&i.module)?;
        }
        m.signals.iter().find(|s| s.name == name)
    }
}

impl Design {
    /// 清單那一列的小字：`3 個檔`。不帶 seen_at：那是 worker 每次全量回報都會刷新的時間（每分鐘都變），
    /// 不是設計改過的時間，放在清單上看起來像每個設計剛剛都被改過
    pub fn info(&self) -> String {
        format!("{} 個檔", self.files.len())
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Designs {
    /// 一個設計壞掉只略過它，其他照樣列
    #[serde(deserialize_with = "lenient")]
    pub designs: Vec<Design>,
    pub worker: Worker,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Artifact {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Run {
    pub id: String,
    pub design: String,
    pub flow: String,
    /// queued、running、done、failed、timeout、cancelled
    pub status: String,
    pub created_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub exit_code: Option<i64>,
    pub artifacts: Vec<Artifact>,
    /// 只有 GET /runs/{id} 給：尾 16KB，後端已清控制字元；帶 since 時只給那之後的（見 [`LiveLog`]）
    pub log_tail: Option<String>,
    /// 後端那份 log 有多長（字數，不是位元組），下次 since 帶這個
    pub log_len: Option<usize>,
    /// 這次給的是整份（結束時 log 換成尾巴、或 since 對不上）：要整份取代，不是接在後面
    pub log_reset: bool,
    pub worker: Option<Worker>,
    /// 只有 GET /runs/{id}、yosys 跑完才有（#719 ④）；網表讀不了是 null
    pub synth: Option<Synth>,
    /// 只有 GET /runs/{id}、compare 跑完才有（#935）
    pub compare: Option<Compare>,
    /// 只有 GET /runs/{id}、spice 跑完才有（#936）
    pub spice: Option<Spice>,
    /// 後段流程（flow 是 layout）才有：這次的旋鈕
    #[serde(deserialize_with = "lenient_one")]
    pub knobs: Option<crate::flow::Knobs>,
    /// 只有 GET /runs/{id}、後段流程跑完才有：每一站的結果
    #[serde(deserialize_with = "lenient_one")]
    pub stages: Option<crate::flow::Stages>,
    /// 我的晶片（flow 是 chip）才有：sim、synth、layout
    pub stage: Option<String>,
    /// 自己寫（#1194）才有：他送的那份；清單不帶
    pub code: Option<String>,
    /// 自己寫編不過時標在哪一行
    #[serde(deserialize_with = "lenient")]
    pub errors: Vec<crate::write::CodeError>,
}

/// SystemC 模型和 Verilog 跑同一組輸入，輸入不變的每一段比一次最後穩定的值（後端比的）
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Compare {
    pub ok: bool,
    pub left: String,
    pub right: String,
    pub unit: String,
    pub signals: Vec<CmpSignal>,
    /// 最多 200 列，超過時不一樣的優先留；全部幾段、幾段不一樣看 `total`、`bad`
    pub rows: Vec<CmpRow>,
    pub total: u64,
    pub bad: u64,
    /// 有訊號還沒有值（x，重置前）的段數，算在 `total` 裡；沒有值的不算對也不算錯
    pub unknown: u64,
    pub first_bad: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct CmpSignal {
    pub name: String,
    pub width: u32,
    pub input: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct CmpRow {
    pub t: f64,
    /// 16 進位，照 `signals` 的順序
    pub left: Vec<String>,
    pub right: Vec<String>,
    /// 不一樣的是第幾個訊號
    pub bad: Vec<usize>,
}

impl Compare {
    /// 一句結論：`兩邊一樣：4 段都對得上`；`兩邊不一樣：4 段有 1 段對不上，從 15 ns 的 y 開始`
    pub fn summary(&self) -> String {
        let mut s = if self.total == 0 {
            return "沒有比到任何一段".into();
        } else if self.ok && self.bad == 0 {
            let got = if self.unknown > 0 {
                "裡比得到的"
            } else {
                ""
            };
            format!("兩邊一樣：{} 段{got}都對得上", self.total)
        } else {
            let mut s = format!("兩邊不一樣：{} 段有 {} 段對不上", self.total, self.bad);
            if let Some(t) = self.first_bad {
                s += &format!("，從 {t} {} 的 {} 開始", self.unit, self.bad_names(t));
            }
            s
        };
        if self.unknown > 0 {
            s += &format!("（其中 {} 段有訊號還沒有值，沒有值的不算）", self.unknown);
        }
        s
    }

    pub(crate) fn bad_names(&self, t: f64) -> String {
        let row = self.rows.iter().find(|r| r.t == t);
        let names: Vec<&str> = (row.into_iter().flat_map(|r| &r.bad))
            .filter_map(|&i| self.signals.get(i))
            .map(|s| s.name.as_str())
            .collect();
        if names.is_empty() {
            return "輸出".into();
        }
        names.join("、")
    }

    /// 表頭：時間，再來每個訊號（輸入在後端就排在前面）
    pub fn head(&self) -> Vec<String> {
        std::iter::once(self.unit.clone())
            .chain(self.signals.iter().map(|s| s.name.clone()))
            .collect()
    }

    /// 一列的格子：`(字, 對不上)`；對不上寫 `左≠右`
    pub fn cells(&self, r: &CmpRow) -> Vec<(String, bool)> {
        let get = |v: &[String], i: usize| v.get(i).map_or("?", String::as_str).to_owned();
        std::iter::once((r.t.to_string(), false))
            .chain((0..self.signals.len()).map(|i| {
                let (a, b) = (get(&r.left, i), get(&r.right, i));
                match r.bad.contains(&i) {
                    true => (format!("{a}≠{b}"), true),
                    false => (b, false),
                }
            }))
            .collect()
    }
}

/// Yosys 合成後頂層模組的統計：proc; opt_clean 之後、沒 techmap，元件是 $add、$mux、$dff 這類
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Synth {
    pub top: String,
    pub cells: u64,
    pub by_type: std::collections::BTreeMap<String, u64>,
    pub wires: u64,
    pub wire_bits: u64,
    /// 沒有 liberty 時是 null
    pub area: Option<f64>,
}

impl Synth {
    /// `頂層 Top：12 個元件、9 條線（34 位元）`
    pub fn summary(&self) -> String {
        format!(
            "頂層 {}：{} 個元件、{} 條線（{} 位元）",
            self.top, self.cells, self.wires, self.wire_bits
        )
    }

    /// 元件種類照個數多到少（一樣多照名字），附白話：`($add, "加法器", 3)`
    pub fn kinds(&self) -> Vec<(&str, &'static str, u64)> {
        let mut v: Vec<_> = (self.by_type.iter())
            .map(|(k, &n)| (k.as_str(), cell_text(k), n))
            .collect();
        v.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(b.0)));
        v
    }
}

/// Yosys 內建元件的白話（沒列到的、子模組實例是空字串）
pub fn cell_text(t: &str) -> &'static str {
    match t {
        "$add" => "加法器",
        "$sub" => "減法器",
        "$mul" => "乘法器",
        "$div" | "$divfloor" => "除法器",
        "$mod" | "$modfloor" => "取餘數",
        "$neg" => "取負號",
        "$shl" | "$sshl" => "左移",
        "$shr" | "$sshr" => "右移",
        "$shift" | "$shiftx" => "位移",
        "$and" => "AND 閘",
        "$or" => "OR 閘",
        "$xor" => "XOR 閘",
        "$xnor" => "XNOR 閘",
        "$not" => "反相器",
        "$logic_and" => "邏輯 AND（&&）",
        "$logic_or" => "邏輯 OR（||）",
        "$logic_not" => "邏輯 NOT（!）",
        "$reduce_and" => "全部位元 AND",
        "$reduce_or" | "$reduce_bool" => "任一位元是 1",
        "$reduce_xor" => "同位（XOR 全部位元）",
        "$eq" | "$eqx" => "相等比較",
        "$ne" | "$nex" => "不相等比較",
        "$lt" | "$le" | "$gt" | "$ge" => "大小比較",
        "$mux" => "多工器（二選一）",
        "$pmux" => "多選一多工器（case）",
        "$bmux" | "$demux" => "多工器",
        "$dff" => "正反器（暫存器）",
        "$adff" | "$adffe" => "正反器，非同步重置",
        "$sdff" | "$sdffe" | "$sdffce" => "正反器，同步重置",
        "$dffe" => "正反器，有致能",
        "$dlatch" | "$adlatch" => "閂鎖器（latch，通常是漏寫 else）",
        "$mem" | "$mem_v2" | "$memrd" | "$memrd_v2" | "$memwr" | "$memwr_v2" | "$meminit"
        | "$meminit_v2" => "記憶體",
        "$pos" => "直通",
        _ => "",
    }
}

impl Run {
    /// 還沒結束：要輪詢、可以取消
    pub fn active(&self) -> bool {
        matches!(self.status.as_str(), "queued" | "running")
    }

    /// 沒跑成：可以展開看 log
    pub fn broken(&self) -> bool {
        matches!(self.status.as_str(), "failed" | "timeout")
    }

    pub fn status_text(&self) -> &str {
        match self.status.as_str() {
            "queued" => "排隊中",
            "running" => "執行中",
            "done" => "完成",
            "failed" => "失敗",
            "timeout" => "逾時",
            "cancelled" => "已取消",
            s => s,
        }
    }

    fn flow_label(&self) -> &str {
        (FLOWS.iter())
            .chain(&[
                (crate::flow::FLOW, "後段流程"),
                (crate::play::FLOW, "自己撥"),
                (crate::write::FLOW, "自己寫"),
                (crate::mychip::FLOW, "我的晶片"),
            ])
            .find(|(f, _)| *f == self.flow)
            .map_or(self.flow.as_str(), |(_, l)| l)
    }

    /// 一列：`Icarus · 完成 · 12/19 15:30`；沒跑成才帶 `exit N`
    pub fn line(&self) -> String {
        let mut s = format!("{} · {}", self.flow_label(), self.status_text());
        if let Some(t) = self.created_at.as_deref().and_then(tpe_md_hm) {
            s += &format!(" · {t}");
        }
        match self.exit_code {
            Some(c) if c != 0 || self.status != "done" => s += &format!(" · exit {c}"),
            _ => {}
        }
        s
    }

    /// 打開的波形標題：`alu · Icarus · 12/19 15:30`
    pub fn title(&self) -> String {
        let mut s = format!("{} · {}", self.design, self.flow_label());
        if let Some(t) = self.created_at.as_deref().and_then(tpe_md_hm) {
            s += &format!(" · {t}");
        }
        s
    }

    /// 示波器跑完了，可以打開
    pub fn scope(&self) -> bool {
        self.flow == "spice" && self.status == "done"
    }

    /// 完成的才有：先拿 wave.fst，沒有再 wave.vcd
    pub fn wave(&self) -> Option<&'static str> {
        if self.status != "done" {
            return None;
        }
        ["wave.fst", "wave.vcd"]
            .into_iter()
            .find(|n| self.artifacts.iter().any(|a| a.name == *n))
    }

    /// Yosys 合成完、有網表：畫得出電路圖（[`crate::netlist`]）
    pub fn netlist(&self) -> bool {
        (self.flow == "yosys" || self.stage.as_deref() == Some("synth"))
            && self.status == "done"
            && self.artifacts.iter().any(|a| a.name == NETLIST)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Runs {
    pub runs: Vec<Run>,
    pub worker: Worker,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Concept {
    pub term: String,
    pub text: String,
}

/// 範例的一個檔；回應裡的 url 不讀（網址自己組，只打本站）
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ExampleFile {
    pub name: String,
    /// vcd、gds、sch、sym、v、license
    pub kind: String,
    pub size: u64,
    pub sha256: String,
    pub license: String,
    pub source: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Example {
    pub id: String,
    pub title: String,
    /// 入門、基礎、進階
    pub level: String,
    /// 比喻
    pub story: String,
    /// 打開後看哪裡
    pub look_at: String,
    pub concepts: Vec<Concept>,
    pub files: Vec<ExampleFile>,
    /// 先開哪個檔名
    pub open: String,
    /// 已登記在 /eda/designs 的設計名：有才能送模擬
    pub design: Option<String>,
    /// 後端分好的四步（#782），鍵是 STEPS 的 key；舊後端沒給就照副檔名自己分
    pub steps: HashMap<String, StepInfo>,
    /// 來源集（#854）：builtin（內建）、custom（格自己寫的）、或收進來的設計集（tinytapeout…）；舊後端沒有＝內建
    pub source_set: String,
    /// 原作者
    pub author: String,
    pub tags: Vec<String>,
    /// 摘要清單（fields=summary）才有：授權和出處（完整內容在每個檔上）
    pub license: String,
    pub source: String,
    /// 會亮的板子：這個範例說好哪條訊號接哪種零件（#1147）
    #[serde(deserialize_with = "lenient_one")]
    pub board: Option<crate::board::Spec>,
    /// 狀態圖：哪條訊號是狀態、每個值叫什麼（#1121）；只有完整內容才有
    #[serde(deserialize_with = "lenient_one")]
    pub fsm: Option<crate::fsm::Spec>,
    /// 板子上的開關可以自己撥、再跑一次（#1147）；後端還沒有、這個範例不行是 None
    #[serde(deserialize_with = "lenient_one")]
    pub play: Option<crate::play::Spec>,
    /// 負載、電阻這些可以一格一格撥、曲線馬上換（#1147）；沒有是 None
    #[serde(deserialize_with = "lenient_one")]
    pub sweep: Option<crate::sweep::Spec>,
    /// 動手題（#1147）；只有完整內容才有
    #[serde(deserialize_with = "lenient")]
    pub labs: Vec<crate::journey::Lab>,
    /// 自己寫 Verilog、跟標準答案比（#1194）；只有單筆完整內容才有
    #[serde(deserialize_with = "lenient_one")]
    pub write: Option<crate::write::Spec>,
    /// 學習路線上的第幾個、學完會什麼；只有 [`Client::eda_examples_head`] 拿的那幾個有
    #[serde(deserialize_with = "lenient_one")]
    pub path: Option<PathStep>,
    /// 講得更深的那一節 Wiki（#1452）；沒有是 None
    #[serde(deserialize_with = "lenient_one")]
    pub deep: Option<Deep>,
    /// 「從原理推」（#1452）；只有單筆完整內容才有
    #[serde(deserialize_with = "lenient_one")]
    pub derive: Option<Derive>,
    /// 「實際接」：零件怎麼選、電表量哪裡（#1452）；只有單筆完整內容才有
    #[serde(deserialize_with = "lenient")]
    pub hookup: Vec<Hookup>,
}

/// 一課裡整頁都是字的分頁，內容是 Markdown，跟 Wiki 頁同一種排法
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaf {
    /// 從基本定律推到課裡的公式
    Derive,
    /// 零件怎麼選、電表量哪裡
    Hookup,
}

impl Leaf {
    pub const ALL: [Leaf; 2] = [Leaf::Derive, Leaf::Hookup];

    pub fn key(self) -> &'static str {
        match self {
            Leaf::Derive => "derive",
            Leaf::Hookup => "hookup",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Leaf::Derive => "從原理推",
            Leaf::Hookup => "實際接",
        }
    }

    pub fn of(key: &str) -> Option<Leaf> {
        Self::ALL.into_iter().find(|l| l.key() == key)
    }

    /// 給 Natasha：他停在這一頁（全文後端有）
    pub fn say(self, title: &str) -> Vec<String> {
        vec![format!("正在看「{}」：{title}", self.name())]
    }
}

/// 「實際接」的一段
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Hookup {
    pub title: String,
    pub text: String,
    /// 出處的網址，沒有是空的
    #[serde(deserialize_with = "crate::journey::or_default")]
    pub source: String,
}

/// 從基本定律一步一步推到課裡的公式
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Derive {
    pub title: String,
    /// Markdown，數學式是 LaTeX，跟 Wiki 頁同一種
    pub md: String,
    #[serde(deserialize_with = "lenient")]
    pub sources: Vec<DeriveSource>,
    /// 更底層的物理、數學在 Wiki 哪幾節
    #[serde(deserialize_with = "lenient")]
    pub wiki: Vec<Deep>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DeriveSource {
    pub title: String,
    #[serde(deserialize_with = "crate::journey::or_default")]
    pub page: String,
    #[serde(deserialize_with = "crate::journey::or_default")]
    pub url: String,
    #[serde(deserialize_with = "crate::journey::or_default")]
    pub license: String,
}

impl Derive {
    /// 標題和整頁的 [`Derive::page`]；沒寫是 None
    pub fn sheet(&self) -> Option<(String, String)> {
        let some = !self.md.trim().is_empty();
        some.then(|| (self.title.trim().to_owned(), self.page()))
    }

    /// 整頁的 markdown（還沒 [`crate::wiki::prepare`]）：推導、再往下的 Wiki、來源。
    /// Wiki 的連結是 `wiki:頁#節`，用 [`Deep::of_link`] 拆
    pub fn page(&self) -> String {
        let mut out = self.md.trim().to_owned();
        let deep: Vec<_> = (self.wiki.iter())
            .filter(|d| !d.slug.trim().is_empty())
            .map(|d| format!("- [{}](<{}>)", plain(d.name()), d.link()))
            .collect();
        if !deep.is_empty() {
            out.push_str(&format!("\n\n### 再往下\n\n{}", deep.join("\n")));
        }
        let from: Vec<_> = (self.sources.iter())
            .filter(|s| !s.title.trim().is_empty())
            .map(|s| {
                let t = plain(&s.title);
                let t = match s.url.starts_with("https://") {
                    true => format!("[{t}](<{}>)", s.url),
                    false => t,
                };
                let more = [s.page.trim(), s.license.trim()].map(plain);
                let more = more.iter().filter(|x| !x.is_empty());
                more.fold(format!("- {t}"), |a, x| format!("{a}，{x}"))
            })
            .collect();
        if !from.is_empty() {
            out.push_str(&format!("\n\n### 來源\n\n{}", from.join("\n")));
        }
        out
    }
}

/// 放進 markdown 的一小段字：會變成記號的跳脫
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.trim().chars() {
        if matches!(c, '[' | ']' | '\\' | '*' | '_' | '`' | '<' | '$') {
            out.push('\\');
        }
        out.push(if c == '\n' { ' ' } else { c });
    }
    out
}

/// 「講深一點」開到哪：Wiki 頁、頁裡的哪一節（沒寫就開在最上面）
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Deep {
    pub slug: String,
    pub anchor: Option<String>,
    pub title: String,
}

impl Deep {
    /// 按鈕上的字：「講深一點：整流電路」
    pub fn say(&self) -> String {
        format!("講深一點：{}", self.name())
    }

    /// 沒給名字就用頁名最後一段
    fn name(&self) -> &str {
        let last = || self.slug.rsplit('/').next().unwrap_or_default();
        let t = Some(self.title.trim()).filter(|t| !t.is_empty());
        t.unwrap_or_else(last)
    }

    fn link(&self) -> String {
        match self.anchor.as_deref().filter(|a| !a.is_empty()) {
            Some(a) => format!("wiki:{}#{a}", self.slug),
            None => format!("wiki:{}", self.slug),
        }
    }

    /// [`Derive::page`] 的 Wiki 連結開到哪；不是就 None
    pub fn of_link(url: &str) -> Option<(&str, Option<&str>)> {
        let u = crate::wiki::link_slug(url)?;
        Some(match u.split_once('#') {
            Some((slug, a)) => (slug, Some(a).filter(|a| !a.is_empty())),
            None => (u, None),
        })
    }
}

/// 學習路線有兩條（#1452），各自從第 1 個數起
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    /// 沒寫、這版還不認得的都算數位
    #[default]
    Digital,
    Circuit,
}

impl Track {
    pub const ALL: [Track; 2] = [Track::Digital, Track::Circuit];

    /// 手機傳回來的代號
    pub fn key(self) -> &'static str {
        match self {
            Track::Digital => "digital",
            Track::Circuit => "circuit",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Track::Digital => "數位",
            Track::Circuit => "電路",
        }
    }
}

/// 學習路線的一站：哪一條的第幾個（1 起）、學完會什麼
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PathStep {
    #[serde(deserialize_with = "crate::journey::or_default")]
    pub track: Track,
    pub no: usize,
    pub goal: String,
    /// 他自己做到哪；只有 [`Client::eda_path_labs`] 拿的有
    #[serde(deserialize_with = "lenient_one")]
    pub labs: Option<PathLabs>,
}

/// 這一站的動手題：共幾題、答對幾題、今天該再考哪幾題
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PathLabs {
    pub total: usize,
    pub right: usize,
    #[serde(deserialize_with = "lenient")]
    pub again: Vec<String>,
}

impl PathLabs {
    pub fn done(&self) -> bool {
        self.total > 0 && self.right >= self.total
    }

    pub fn say(&self) -> String {
        let (total, right) = (self.total, self.right);
        match right {
            _ if self.done() => format!("{total} 題都對了"),
            0 => format!("動手題 {total} 題"),
            _ => format!("做對 {right}／{total}"),
        }
    }

    /// 答過的隔幾天再考：今天到期的有幾題
    pub fn say_again(&self) -> Option<String> {
        (!self.again.is_empty()).then(|| format!("今天再考 {} 題", self.again.len()))
    }
}

impl Example {
    /// 可以自己撥開關的才有
    pub fn playable(&self) -> Option<&crate::play::Spec> {
        self.play.as_ref().filter(|p| p.ok())
    }

    /// 有題目可以自己寫
    pub fn writable(&self) -> Option<&crate::write::Spec> {
        self.write.as_ref().filter(|w| w.ok())
    }

    /// 有先算好的曲線可以改數值看
    pub fn sweepable(&self) -> Option<&crate::sweep::Spec> {
        self.sweep.as_ref().filter(|s| s.ok())
    }

    /// `file` 這個波形的板子怎麼接：範例說好的那個檔，或另外跑出來的（自己撥、跑模擬；訊號名一樣）
    pub fn board_for(&self, file: &str) -> Option<crate::board::Spec> {
        let mut b = self.board.clone()?;
        if self.played(file) {
            b.wave = file.into();
        }
        Some(b)
    }

    /// `file` 這個波形的狀態圖。另外跑出來的測試台可能不同，設計那層叫別的名字：只比訊號名
    pub fn fsm_for(&self, file: &str) -> Option<crate::fsm::Spec> {
        let mut f = self.fsm.clone()?;
        if self.played(file) {
            f.wave = file.into();
            f.sig = f.sig.rsplit('.').next().unwrap_or_default().into();
        }
        Some(f)
    }

    /// 自己撥、跑模擬跑出來的波形，不是範例附的檔
    fn played(&self, file: &str) -> bool {
        ["wave.fst", "wave.vcd"].contains(&file) && self.files.iter().all(|f| f.name != file)
    }

    /// 給 Natasha 的設計名：有登記的用設計名（後端讀得到原始碼），沒有的用標題，至少講得出在看什麼；
    /// 太長的照 [`design_key`] 截（跟送出去的一樣，找回來才對得上）
    pub fn seen_name(&self) -> Cow<'_, str> {
        design_key(self.design.as_deref().unwrap_or(&self.title))
    }

    /// 選了還沒開檔時給 Natasha 的檔名（後端必填）：先開的那個，沒有就第一個檔；摘要沒有檔寫 [`NO_FILE`]
    pub fn first_name(&self) -> &str {
        (self.files.iter().find(|f| f.name == self.open))
            .or(self.files.first())
            .map_or(NO_FILE, |f| &f.name)
    }

    /// [`Self::seen_name`]（或代號）是 `design` 的範例裡，`file` 是第幾個檔（Natasha 的連結點回來）。
    /// 設計的檔帶資料夾（`rtl/alu.sv`），範例的只有檔名：只比檔名
    pub fn file_of(&self, design: &str, file: &str) -> Option<usize> {
        let name = file.rsplit('/').next().unwrap_or(file);
        (self.seen_name() == design || self.id == design)
            .then(|| self.files.iter().position(|f| f.name == name))
            .flatten()
    }
}

/// 後端給的一步：`{state:"ok"|"skip", files:[檔名], run?:"yosys", reason?}`
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct StepInfo {
    pub state: String,
    pub files: Vec<String>,
    /// 沒有檔、要送模擬機跑才有的（電路圖：yosys）
    pub run: Option<String>,
    pub reason: Option<String>,
    /// 檔不是作者寫的那份時一句話：怎麼來的（自動給的輸入、送工廠的版本…）
    pub note: Option<String>,
}

/// 沒檔、後端也沒說原因
const NOT_YET: &str = "這個範例還沒有";

/// 每個範例固定的五步，照這個順序畫：key、標題、算這一步的副檔名
/// （SystemC 模型在 RTL 前面：先用 C++ 寫行為、再寫成硬體，站長 12/20 要的）
pub const STEPS: [(&str, &str, &[&str]); 5] = [
    ("model", "SystemC 模型", &MODEL_EXTS),
    ("rtl", "RTL", &["v", "sv"]),
    ("wave", "波形", &["vcd", "fst", "ghw"]),
    ("circuit", "電路圖", &["sch", "spice"]),
    ("layout", "版圖", &["gds"]),
];

/// 範例的一步：有檔就給 files 的索引；沒檔但能送模擬機跑的給 run（FLOWS 的 key）；
/// 兩個都沒有給原因（後端的 reason，或前端補的說明）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub key: &'static str,
    pub label: &'static str,
    pub file: Option<usize>,
    pub run: Option<&'static str>,
    pub why: String,
    /// 有檔、但不是作者寫的那份：是怎麼來的
    pub note: Option<String>,
}

impl Step {
    /// 沒有檔的寫為什麼（有檔的是空的）。`can_run`：這裡有沒有模擬的鈕；手機沒有，要跑的叫人去電腦版
    pub fn missing(&self, can_run: bool) -> String {
        match self.run {
            // 電腦、手機都按得到：合成好自己打開
            Some("yosys") => "還沒有檔，按這一步用 Yosys 合成出來".into(),
            Some(flow) => {
                let name = (FLOWS.iter().find(|(f, _)| *f == flow)).map_or(flow, |(_, n)| n);
                if can_run {
                    format!("還沒有檔，按這一步送模擬機跑 {name}")
                } else {
                    format!("在電腦版按這一步跑 {name}")
                }
            }
            None if !can_run && self.why == "按跑模擬產生" => "在電腦版按跑模擬產生".into(),
            None => self.why.clone(),
        }
    }
}

fn ext(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// testbench：檔名主幹 _tb 結尾或 tb_ 開頭
fn is_tb(name: &str) -> bool {
    let stem = name
        .rsplit_once('.')
        .map_or(name, |(s, _)| s)
        .to_ascii_lowercase();
    stem.ends_with("_tb") || stem.starts_with("tb_")
}

impl Example {
    /// 畫面上列的步：SystemC 模型只有我們自己寫的範例有，收進來的沒有就不列（一千多個每個都掛一行「還沒有」沒有用，#1462）
    pub fn shown_steps(&self) -> Vec<Step> {
        let mut v = self.steps();
        v.retain(|s| s.key != "model" || s.file.is_some() || s.why != NOT_YET);
        v
    }

    /// 固定五步 SystemC 模型 → RTL → 波形 → 電路圖 → 版圖：後端有分就照它（檔名要在 files 裡才算），沒分照副檔名。
    /// 一步有好幾個檔時先挑 open 那個，再挑不是 testbench、副檔名排在前面的
    pub fn steps(&self) -> Vec<Step> {
        STEPS
            .iter()
            .map(|&(key, label, exts)| {
                let info = self.steps.get(key);
                let hits = self.step_files(key, exts);
                // 沒 open 的：不是 testbench 的先，再照這步副檔名的順序（模型先 .cpp，不先挑它的 _model.vcd）
                let rank = |i: usize| {
                    let n = &self.files[i].name;
                    let e = ext(n);
                    (
                        is_tb(n),
                        exts.iter().position(|x| *x == e).unwrap_or(exts.len()),
                    )
                };
                let file = (hits.iter().copied())
                    .find(|&i| self.files[i].name == self.open)
                    .or_else(|| hits.iter().copied().min_by_key(|&i| rank(i)));
                // 只認得 FLOWS 裡的，要有設計才送得出去
                let run = (info.filter(|_| file.is_none() && self.design.is_some()))
                    .and_then(|s| s.run.as_deref())
                    .and_then(|r| FLOWS.iter().find(|(f, _)| *f == r).map(|(f, _)| *f));
                let reason = (info.and_then(|s| s.reason.as_deref()))
                    .map(str::trim)
                    .filter(|r| !r.is_empty());
                let why = match (file.or(run.map(|_| 0)), reason) {
                    (Some(_), _) => String::new(),
                    (None, Some(r)) => r.to_string(),
                    (None, None) if key == "wave" && self.design.is_some() => "按跑模擬產生".into(),
                    (None, None) => NOT_YET.into(),
                };
                Step {
                    key,
                    label,
                    file,
                    run,
                    why,
                    note: (info.filter(|_| file.is_some()))
                        .and_then(|s| s.note.as_deref())
                        .map(str::trim)
                        .filter(|n| !n.is_empty())
                        .map(str::to_owned),
                }
            })
            .collect()
    }

    /// 開著的這個檔是怎麼來的（不是作者寫的那份才有）
    pub fn note_of(&self, file: &str) -> Option<String> {
        let has = |s: &&Step| {
            self.step_files(s.key, &[])
                .iter()
                .any(|&i| self.files[i].name == file)
        };
        self.steps().iter().find(has)?.note.clone()
    }

    /// 這一步的檔：後端有分就照它，沒分照副檔名
    fn step_files(&self, key: &str, exts: &[&str]) -> Vec<usize> {
        let info = self.steps.get(key);
        (self.files.iter().enumerate())
            .filter(|(_, f)| match info {
                Some(s) => s.state != "skip" && s.files.contains(&f.name),
                None => exts.contains(&ext(&f.name).as_str()),
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// 跟 `file` 同一步的檔（六站的版圖、三種大小的元件、程式和它的測試台）：第幾個檔、畫面上的名字、是不是它。
    /// 只有一個檔就給空的，不用選。版圖照流程先後排，其他照後端給的
    pub fn beside(&self, file: &str) -> Vec<(usize, String, bool)> {
        let all = (STEPS.iter())
            .map(|(k, _, x)| self.step_files(k, x))
            .find(|v| v.iter().any(|&i| self.files[i].name == file));
        let mut all = all.filter(|v| v.len() > 1).unwrap_or_default();
        all.sort_by_key(|&i| crate::flow::stage_of(&self.files[i].name).map_or(0, |s| s.0));
        (all.into_iter())
            .map(|i| {
                let n = &self.files[i].name;
                let label = match crate::flow::stage_of(n) {
                    Some((_, l)) => l.to_owned(),
                    // sky130_fd_sc_hd__inv_1.gds：前面那段是元件庫，每個都一樣
                    None => {
                        let n = n.rsplit_once("__").map_or(n.as_str(), |x| x.1);
                        // 標準元件的電路圖兩種：裡面的電晶體（一種大小一張）、整顆畫成方塊
                        match n.strip_suffix(".spice") {
                            Some(n) => format!("{n} 電晶體"),
                            None if is_net(n) => "方塊圖".into(),
                            None => n.to_owned(),
                        }
                    }
                };
                (i, label, n == file)
            })
            .collect()
    }

    /// 開著 `file` 時分頁列要放的步：有檔的才列，照五步的順序；第三個是「現在就是這一步」
    /// （開的不是那一步先開的檔，例如 testbench，也算在同一種檔的那步）。`file` 不屬於哪一步就給空的
    pub fn file_steps(&self, file: &str) -> Vec<(&'static str, usize, bool)> {
        let steps: Vec<_> = (self.steps().into_iter())
            .filter_map(|s| Some((s.key, s.file?)))
            .collect();
        let e = ext(file);
        let now = (steps.iter().find(|(_, f)| self.files[*f].name == file))
            .or_else(|| {
                (steps.iter()).find(|(k, _)| {
                    STEPS
                        .iter()
                        .any(|(s, _, x)| s == k && x.contains(&e.as_str()))
                })
            })
            .map(|(k, _)| *k);
        if now.is_none() {
            return Vec::new();
        }
        (steps.into_iter())
            .map(|(k, f)| (k, f, Some(k) == now))
            .collect()
    }

    /// 會動的電路圖（#1452）要開的 .sch：曲線裡有 `anim`、範例又附了圖才有
    pub fn circuit(&self) -> Option<Example> {
        self.sweepable()?.runs.iter().find(|r| r.anim.is_some())?;
        self.with_open(self.files.iter().position(|f| f.name.ends_with(".sch"))?)
    }

    /// 打開 files[i]：複製一份把 open 換成那個檔名，交給 eda_example
    pub fn with_open(&self, i: usize) -> Option<Example> {
        let f = self.files.get(i)?;
        Some(Example {
            open: f.name.clone(),
            ..self.clone()
        })
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Examples {
    examples: Vec<Example>,
    /// 級別的順序（#783）
    levels: Vec<String>,
}

impl Examples {
    /// 照後端的級別順序排好、同級的排在一起（前端換級別就畫一個標題）；沒標或不認得的歸「其他」放最後。
    /// 後端沒給順序就照先出現的
    fn grouped(self) -> Vec<Example> {
        let mut levels = self.levels;
        if levels.is_empty() {
            for x in self.examples.iter().filter(|x| !x.level.is_empty()) {
                if !levels.contains(&x.level) {
                    levels.push(x.level.clone());
                }
            }
        }
        let mut list = self.examples;
        for x in &mut list {
            if !levels.contains(&x.level) {
                x.level = "其他".into();
            }
        }
        list.sort_by_key(|x| {
            levels
                .iter()
                .position(|l| *l == x.level)
                .unwrap_or(levels.len())
        });
        list
    }
}

/// 範例清單一次拿幾個（後端上限 200）
pub const EX_PAGE: usize = 50;
/// 搜尋字最長幾個字（後端上限 100）
const EX_Q_MAX: usize = 100;

/// 範例清單的篩選（#854）：搜尋字、難度、來源集、只看有波形的
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExQuery {
    pub q: String,
    pub level: Option<String>,
    pub source: Option<String>,
    pub wave: bool,
}

/// 各級、各來源集有幾個（照搜尋算；各級的照來源篩、各來源集的照難度篩，不套自己那一項；
/// 都照「只看有波形的」篩）
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ExCounts {
    pub level: std::collections::BTreeMap<String, usize>,
    pub source: std::collections::BTreeMap<String, usize>,
    /// 照搜尋、難度、來源篩完，有波形的有幾個（不套「只看有波形的」）；舊後端沒有是 0
    pub wave: usize,
}

/// 範例清單的一頁（帶了篩選或分頁參數的回應）
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ExPage {
    pub examples: Vec<Example>,
    /// 級別順序
    pub levels: Vec<String>,
    /// 篩完共幾個；舊後端（#854 前）沒有，[`Client::eda_examples_page`] 在本機篩完補上
    pub total: Option<usize>,
    pub counts: ExCounts,
    /// 學習路線（[`Client::eda_examples_head`] 另外拿的）；沒拿或沒拿成是 None
    #[serde(skip)]
    pub path: Option<Vec<Example>>,
}

/// 來源集的名字：內建、自訂照中文，認得的外部設計集用原專案的名字（Tiny Tapeout 一期一集：tt07、ttsky25a），
/// 其他照後端的代號
pub fn source_label(set: &str) -> Cow<'_, str> {
    Cow::Borrowed(match set {
        "" | "builtin" => "內建",
        "custom" => "自訂",
        "verilog-eval" => "VerilogEval",
        "rtllm" => "RTLLM",
        "sky130-hd" => "SkyWater sky130",
        s => {
            return match s.strip_prefix("tt") {
                Some(n) if !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric()) => {
                    let n = n
                        .strip_prefix("sky")
                        .map_or(n.to_string(), |r| format!("SKY{r}"));
                    Cow::Owned(format!("Tiny Tapeout {n}"))
                }
                _ => Cow::Borrowed(s),
            }
        }
    })
}

/// 範例的出處（#854）：從哪個設計集收來、原作者、授權、原網址
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Credit {
    pub set: String,
    pub author: String,
    pub license: String,
    /// 只收 https 的網址（點了用瀏覽器開）
    pub url: Option<String>,
}

impl Credit {
    /// 一行字：來源 · 作者 · 授權（空的略過）
    pub fn line(&self) -> String {
        [&self.set, &self.author, &self.license]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// 原網址只放 https、有主機名、沒有空白和控制字元的；其他不給點
pub(crate) fn web_link(u: &str) -> Option<String> {
    let u = u.trim();
    let rest = u.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (!host.is_empty() && u.len() <= 2048 && !u.chars().any(|c| c.is_whitespace() || c.is_control()))
        .then(|| u.to_string())
}

impl Example {
    fn set(&self) -> &str {
        if self.source_set.is_empty() {
            "builtin"
        } else {
            &self.source_set
        }
    }

    /// 搜尋字 `q`（小寫）有沒有出現在代號、標題、說明、名詞、標籤（跟後端同一套欄位）
    fn hit(&self, q: &str) -> bool {
        if q.is_empty() {
            return true;
        }
        let has = |s: &str| s.to_lowercase().contains(q);
        has(&self.id)
            || has(&self.title)
            || has(&self.story)
            || has(&self.look_at)
            || self.tags.iter().any(|t| has(t))
            || (self.concepts.iter()).any(|c| has(&c.term) || has(&c.text))
    }

    /// 清單上的是摘要（沒有檔）：打開前要拿完整的
    pub fn is_summary(&self) -> bool {
        self.files.is_empty()
    }

    /// 有沒有波形：摘要照後端說的那步狀態，完整的看波形那步有沒有檔
    pub fn has_wave(&self) -> bool {
        if self.is_summary() {
            self.steps.get("wave").is_some_and(|s| s.state == "ok")
        } else {
            self.steps()
                .iter()
                .any(|s| s.key == "wave" && s.file.is_some())
        }
    }

    /// 出處：摘要直接帶授權和原網址；完整的放在每個檔上，取第一個有值的
    pub fn credit(&self) -> Credit {
        let pick = |own: &str, of: fn(&ExampleFile) -> &str| {
            if own.trim().is_empty() {
                (self.files.iter())
                    .map(of)
                    .find(|s| !s.trim().is_empty())
                    .unwrap_or("")
                    .trim()
                    .to_string()
            } else {
                own.trim().to_string()
            }
        };
        Credit {
            set: source_label(self.set()).to_string(),
            author: self.author.trim().to_string(),
            license: pick(&self.license, |f| &f.license),
            url: web_link(&pick(&self.source, |f| &f.source)),
        }
    }
}

/// 舊後端回整包：照新後端的規則在本機篩、算個數、切一頁
fn local_page(all: Examples, qr: &ExQuery, offset: usize, limit: usize) -> ExPage {
    let mut levels = all.levels.clone();
    let list = all.grouped();
    for x in &list {
        if !levels.contains(&x.level) {
            levels.push(x.level.clone());
        }
    }
    let q = qr.q.trim().to_lowercase();
    let lv_ok = |x: &Example| qr.level.as_ref().is_none_or(|l| *l == x.level);
    let src_ok = |x: &Example| qr.source.as_ref().is_none_or(|s| s == x.set());
    let mut counts = ExCounts::default();
    let mut hits = Vec::new();
    for x in list.into_iter().filter(|x| x.hit(&q)) {
        let wave = x.has_wave();
        let wave_ok = !qr.wave || wave;
        if src_ok(&x) && wave_ok {
            *counts.level.entry(x.level.clone()).or_default() += 1;
        }
        if lv_ok(&x) && wave_ok {
            *counts.source.entry(x.set().to_owned()).or_default() += 1;
        }
        if lv_ok(&x) && src_ok(&x) {
            counts.wave += usize::from(wave);
            if wave_ok {
                hits.push(x);
            }
        }
    }
    let total = hits.len();
    ExPage {
        examples: hits.into_iter().skip(offset).take(limit).collect(),
        levels,
        total: Some(total),
        counts,
        path: None,
    }
}

/// 範例清單一段（一個難度）
#[derive(Debug, Clone, Default)]
pub struct ExSection {
    pub level: String,
    /// 照現在的搜尋、來源算有幾個
    pub count: usize,
    /// 拿到的（一次 [`EX_PAGE`] 個）
    pub items: Vec<Example>,
    pub open: bool,
    /// 正在拿下一頁
    pub loading: bool,
    /// items 是上次存的：第一頁到了整段換掉
    stale: bool,
}

impl ExSection {
    /// 還有幾個沒拿
    pub fn more(&self) -> usize {
        self.count.saturating_sub(self.items.len())
    }
}

/// 範例清單（#854，電腦版、手機共用）：上面搜尋和來源篩選，底下各級一段、點標題收合，
/// 打開才拿那一級的第一頁、按「再載入」拿下一頁。這裡只管狀態；連網由畫面那邊照
/// [`Self::head`]、[`Self::next`] 發、結果交回 [`Self::got_head`]、[`Self::got_page`]
#[derive(Debug, Clone, Default)]
pub struct ExBrowse {
    pub q: String,
    pub source: Option<String>,
    /// 只看有波形的
    pub wave: bool,
    /// 有波形的有幾個（照搜尋、來源算，不管有沒有只看有波形的）
    pub waves: usize,
    /// None：還沒讀到各級個數
    pub sections: Option<Vec<ExSection>>,
    /// 來源集和個數（照搜尋算），多的在前
    pub sources: Vec<(String, usize)>,
    /// 兩條學習路線接在一起，各自照順序；畫的時候用 [`Self::route`]
    path: Vec<Example>,
    /// 他挑的那條；讀的時候用 [`Self::track`]
    track: Track,
    /// 路線上每個做到哪（照 id）：跟著人走，不存本機；還沒拿到是空的
    labs: HashMap<String, PathLabs>,
    /// 換搜尋、來源、重新整理加一：晚回來的舊結果對不上就丟
    pub gen: u64,
    /// 按過標題後記住開著哪幾級（沒按過：有學習路線就都收著，沒有才打開第一個有範例的；搜尋時有結果的全打開）
    opened: Option<Vec<String>>,
    /// 手上的是更新前的（重新整理還沒拿到各級個數、或沒拿成）
    behind: bool,
}

impl ExBrowse {
    /// 換搜尋字或來源；一樣就回 false（不用重拿）
    pub fn set(&mut self, q: &str, source: Option<String>) -> bool {
        let q: String = q.trim().chars().take(EX_Q_MAX).collect();
        if q == self.q && source == self.source && self.sections.is_some() {
            return false;
        }
        (self.q, self.source) = (q, source);
        self.reset();
        true
    }

    /// 開、關「只看有波形的」；一樣就回 false
    pub fn set_wave(&mut self, on: bool) -> bool {
        if on == self.wave {
            return false;
        }
        self.wave = on;
        self.reset();
        true
    }

    /// 重新整理：同樣的篩選整個重拿
    pub fn reset(&mut self) {
        self.renew();
        self.sections = None;
        self.behind = false;
    }

    /// 同 [`Self::reset`]，手上的留著看，新的到了一段一段換
    pub fn renew(&mut self) {
        self.gen += 1;
        self.behind = self.sections.is_some();
        // 還在拿的那幾頁回來會被丟掉
        for s in self.sections.iter_mut().flatten() {
            s.loading = false;
        }
    }

    /// 看得到的還有更新前的：還沒更新成功，不能當新的
    pub fn old(&self) -> bool {
        self.behind || (self.sections.iter().flatten()).any(|s| s.open && s.stale)
    }

    /// 還沒有東西時先放上次存的（正在拿的那次照樣算數）；已經有、換過搜尋、來源或只看有波形的就不放，回 false
    pub fn put_last(&mut self, last: ExBrowse) -> bool {
        if self.sections.is_some() || !self.q.is_empty() || self.source.is_some() || self.wave {
            return false;
        }
        *self = ExBrowse {
            gen: self.gen,
            labs: std::mem::take(&mut self.labs),
            track: self.track,
            behind: true,
            ..last
        };
        true
    }

    /// 拿各級個數的那一次（只要個數，拿 1 個）
    pub fn head(&self) -> ExQuery {
        self.query(None)
    }

    fn query(&self, level: Option<&str>) -> ExQuery {
        ExQuery {
            q: self.q.clone(),
            level: level.map(str::to_owned),
            source: self.source.clone(),
            wave: self.wave,
        }
    }

    /// 讀到各級個數：建各段（手上有的留著，第一頁到了才換），回要接著拿第一頁的級別
    pub fn got_head(&mut self, gen: u64, page: ExPage) -> Vec<String> {
        if gen != self.gen {
            return Vec::new();
        }
        if let Some(p) = page.path {
            self.path = p;
            // 同一條的排在一起，裡面的先後不動
            (self.path).sort_by_key(|x| track_of(x) as u8);
        }
        let search = !self.q.is_empty();
        let routed = !self.route().is_empty();
        let mut have: HashMap<String, Vec<Example>> = (self.sections.take().into_iter().flatten())
            .map(|s| (s.level, s.items))
            .collect();
        let mut first = true;
        let sections: Vec<ExSection> = (page.levels.iter())
            .map(|l| {
                let count = page.counts.level.get(l).copied().unwrap_or(0);
                let open = count > 0
                    && match &self.opened {
                        _ if search => true,
                        Some(o) => o.contains(l),
                        None => !routed && std::mem::take(&mut first),
                    };
                let items = have.remove(l).unwrap_or_default();
                ExSection {
                    level: l.clone(),
                    count,
                    open,
                    loading: open,
                    stale: !items.is_empty(),
                    items,
                }
            })
            .collect();
        let load = (sections.iter())
            .filter(|s| s.open)
            .map(|s| s.level.clone())
            .collect();
        let mut sources: Vec<(String, usize)> = page.counts.source.into_iter().collect();
        sources.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        self.sources = sources;
        self.waves = page.counts.wave;
        self.sections = Some(sections);
        self.behind = false;
        load
    }

    fn section(&mut self, level: &str) -> Option<&mut ExSection> {
        (self.sections.as_mut()?)
            .iter_mut()
            .find(|s| s.level == level)
    }

    /// 拿某一級的下一頁要帶什麼：(篩選, offset)。[`Self::got_head`] 回的級別已經標好在拿，直接用這個組
    pub fn page_query(&self, level: &str) -> (ExQuery, usize) {
        let n = (self.sections.iter().flatten())
            .find(|s| s.level == level)
            .map_or(0, |s| if s.stale { 0 } else { s.items.len() });
        (self.query(Some(level)), n)
    }

    /// 按「再載入」：標成在拿，回要帶的；正在拿、沒有更多了回 None
    pub fn next(&mut self, level: &str) -> Option<(ExQuery, usize)> {
        let s = self.section(level)?;
        if s.loading || (s.more() == 0 && !s.stale) {
            return None;
        }
        s.loading = true;
        Some(self.page_query(level))
    }

    /// 讀到某一級的一頁（`offset` 是送出時帶的，跟現在拿到的個數對不上就丟）；`Err` 也要交回來放掉「在拿」
    pub fn got_page(&mut self, gen: u64, level: &str, offset: usize, page: Option<ExPage>) {
        if gen != self.gen {
            return;
        }
        let Some(s) = self.section(level) else { return };
        s.loading = false;
        let Some(p) = page else { return };
        if s.stale && offset == 0 {
            s.items.clear();
            s.stale = false;
        }
        if s.stale || s.items.len() != offset {
            return;
        }
        if let Some(t) = p.total {
            s.count = t;
        }
        // 拿到 0 個又說還有：當作沒有了，免得一直按
        if p.examples.is_empty() {
            s.count = s.items.len();
        }
        s.items.extend(p.examples);
    }

    /// 按段標題：開或收；回 true 是打開了、還沒拿過（要拿第一頁，已經標好在拿）
    pub fn toggle(&mut self, level: &str) -> bool {
        let Some(s) = self.section(level) else {
            return false;
        };
        s.open = !s.open;
        let load = s.open && (s.items.is_empty() || s.stale) && s.count > 0 && !s.loading;
        if load {
            s.loading = true;
        }
        let open: Vec<String> = (self.sections.iter().flatten())
            .filter(|s| s.open)
            .map(|s| s.level.clone())
            .collect();
        // 搜尋時全打開是暫時的，不記
        if self.q.is_empty() {
            self.opened = Some(open);
        }
        load
    }

    /// 符合現在篩選的總數
    pub fn total(&self) -> usize {
        self.sections.iter().flatten().map(|s| s.count).sum()
    }

    /// 照順序學的那幾個（他挑的那條），放在各級前面；在搜尋、挑來源、只看有波形的時不放（空的）
    pub fn route(&self) -> &[Example] {
        if self.q.is_empty() && self.source.is_none() && !self.wave {
            self.lane(self.track())
        } else {
            &[]
        }
    }

    fn lane(&self, t: Track) -> &[Example] {
        let from = self.path.partition_point(|x| (track_of(x) as u8) < t as u8);
        let n = self.path[from..].partition_point(|x| track_of(x) == t);
        &self.path[from..from + n]
    }

    /// 現在看哪一條：他挑的那條沒有課就看另一條
    pub fn track(&self) -> Track {
        let has = |t: &Track| !self.lane(*t).is_empty();
        (std::iter::once(self.track).chain(Track::ALL))
            .find(has)
            .unwrap_or_default()
    }

    /// 換一條；一樣就回 false
    pub fn set_track(&mut self, t: Track) -> bool {
        let new = self.track() != t;
        self.track = t;
        new
    }

    /// 能換的那幾條和各有幾課；只有一條、現在不放路線時是空的（不用畫切換）
    pub fn tracks(&self) -> Vec<(Track, usize)> {
        let l: Vec<_> = (Track::ALL.into_iter())
            .map(|t| (t, self.lane(t).len()))
            .filter(|(_, n)| *n > 0)
            .collect();
        if l.len() > 1 && !self.route().is_empty() {
            l
        } else {
            Vec::new()
        }
    }

    pub fn got_labs(&mut self, labs: HashMap<String, PathLabs>) {
        self.labs = labs;
    }

    /// 路線上的 `id` 做到哪；沒有動手題、還沒拿到是 None
    pub fn labs(&self, id: &str) -> Option<&PathLabs> {
        self.labs.get(id).filter(|l| l.total > 0)
    }

    /// 路線上每個的進度；有哪個沒有就不算（不然「做完幾個」「接著學哪個」會說錯）
    fn route_labs(&self) -> Option<Vec<&PathLabs>> {
        let l: Vec<_> = (self.route().iter())
            .map(|x| self.labs(&x.id))
            .collect::<Option<_>>()?;
        (!l.is_empty()).then_some(l)
    }

    /// 「照順序學」那塊的標題
    pub fn route_title(&self) -> String {
        let done = self.route_labs().map(|l| {
            let n = l.iter().filter(|l| l.done()).count();
            format!(" · 做完 {n}／{}", l.len())
        });
        format!("照順序學{}", done.unwrap_or_default())
    }

    /// 接下來學哪一個、旁邊寫什麼：第一個還沒全對的；全做完是 None。後面的照樣可以先點
    pub fn next_up(&self) -> Option<(&str, &'static str)> {
        let l = self.route_labs()?;
        let at = l.iter().position(|l| !l.done())?;
        let fresh = l.iter().all(|l| l.right == 0);
        let say = if fresh {
            "從這裡開始"
        } else {
            "接著學"
        };
        Some((&self.route()[at].id, say))
    }

    /// 已拿到的範例
    pub fn all(&self) -> impl Iterator<Item = &Example> {
        (self.path.iter()).chain(self.sections.iter().flatten().flat_map(|s| &s.items))
    }

    pub fn find(&self, id: &str) -> Option<&Example> {
        self.all().find(|x| x.id == id)
    }
}

impl Example {
    /// 開得了的「講深一點」：沒寫哪一頁的不算
    pub fn deep(&self) -> Option<&Deep> {
        self.deep.as_ref().filter(|d| !d.slug.trim().is_empty())
    }
}

impl Example {
    /// 這一課的這一頁：標題和整頁的 markdown；沒寫的是 None
    pub fn leaf(&self, leaf: Leaf) -> Option<(String, String)> {
        match leaf {
            Leaf::Derive => self.derive.as_ref()?.sheet(),
            Leaf::Hookup => {
                let parts: Vec<_> = (self.hookup.iter())
                    .filter(|h| !h.text.trim().is_empty())
                    .map(|h| {
                        let from = match h.source.strip_prefix("https://") {
                            Some(rest) => {
                                let site = rest.split('/').next().unwrap_or_default();
                                let site = plain(site.trim_start_matches("www."));
                                format!("\n\n[出處：{site}](<{}>)", h.source)
                            }
                            None => String::new(),
                        };
                        format!("### {}\n\n{}{from}", plain(&h.title), plain(&h.text))
                    })
                    .collect();
                (!parts.is_empty()).then(|| ("零件怎麼選、怎麼量".into(), parts.join("\n\n")))
            }
        }
    }

    pub fn leaves(&self) -> Vec<Leaf> {
        (Leaf::ALL.into_iter())
            .filter(|l| self.leaf(*l).is_some())
            .collect()
    }
}

fn track_of(x: &Example) -> Track {
    x.path.as_ref().map(|p| p.track).unwrap_or_default()
}

/// 範例檔名只收後端用的字元 [A-Za-z0-9._-]，不能 . 開頭（擋 ..、隱藏檔；沒有 /、\ 就拼不出別的路徑），
/// 也不能是 Windows 的保留名或 . 結尾（Windows 會指到裝置或去掉那個點）
pub(crate) fn safe_name(n: &str) -> bool {
    !n.is_empty()
        && !n.starts_with('.')
        && !n.ends_with('.')
        && !win_reserved(n)
        && (n.bytes()).all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// CON、PRN、AUX、NUL、COM1–9、LPT1–9，不分大小寫，帶副檔名也算（con.txt 一樣指到裝置）
fn win_reserved(n: &str) -> bool {
    let stem = n.split('.').next().unwrap_or(n).to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// 模擬 log（使用者的 Verilog 跑出來的）當純文字畫：去掉控制字元（終端機色碼）和看不見的方向、
/// 零寬字元（U+202E 能讓一行倒著顯示、假裝成別的訊息），只留最後 16000 字
pub fn log_text(s: &str) -> String {
    let l: Vec<char> = s.chars().filter(|&c| !hidden(c)).collect();
    l[l.len().saturating_sub(16_000)..].iter().collect()
}

/// 畫面上看不到、會讓字看起來是別的的字元：控制字元（留換行、tab）、方向控制、零寬
fn hidden(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\t'))
        || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}'..='\u{200F}' | '\u{061C}' | '\u{FEFF}')
}

/// 原始碼給畫面：拿掉 [`hidden`] 那些（方向字元會讓程式碼看起來跟實際不同），\r\n 當一行
pub fn src_text(s: &str) -> String {
    s.chars().filter(|&c| !hidden(c)).collect()
}

/// 主控台：跑的時候用 `?since=` 一段一段讀，接起來；後端說 `log_reset` 就整份換掉。
/// 畫面只留最後 [`LiveLog::KEEP`] 字（位移照後端算，不受影響）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveLog {
    pub text: String,
    /// 下次 since 帶這個；None 是還沒讀過（帶 0 拿整份）
    pub len: Option<usize>,
}

impl LiveLog {
    pub const KEEP: usize = 64_000;

    pub fn since(&self) -> usize {
        self.len.unwrap_or(0)
    }

    /// 接上這次讀到的。後端舊版沒給 log_len 時當整份（不會重複接）
    pub fn apply(&mut self, r: &Run) {
        let got = src_text(r.log_tail.as_deref().unwrap_or(""));
        match r.log_len {
            Some(n) if !r.log_reset => {
                self.text.push_str(&got);
                self.len = Some(n);
            }
            n => {
                self.len = Some(n.unwrap_or_else(|| got.chars().count()));
                self.text = got;
            }
        }
        let n = self.text.chars().count();
        if n > Self::KEEP {
            self.text = self.text.chars().skip(n - Self::KEEP).collect();
        }
    }
}

/// log 的這一行是不是錯誤（主控台標警告色；給 Natasha 的一定帶到）
pub fn log_bad(line: &str) -> bool {
    let low = line.to_ascii_lowercase();
    low.contains("error") || low.contains("fatal")
}

/// log 一行指到哪個原始碼的哪一行（主控台點錯誤跳過去）：Icarus `rtl/a.v:12: syntax error`、
/// Verilator `%Error: rtl/a.v:12:5: …`、絕對路徑 `/w/rtl/a.v:12:`。先比完整路徑（長的先），
/// 比不到再比檔名（設計裡只有一個這個檔名才算）。回 (files 的第幾個, 第幾行，從 1 起)
pub fn log_ref(line: &str, files: &[DesignFile]) -> Option<(usize, usize)> {
    let at = |key: &str| {
        line.match_indices(key).find_map(|(i, _)| {
            let before = line[..i].chars().next_back();
            let edge = before.is_none_or(|c| {
                c.is_whitespace() || matches!(c, '/' | '\\' | '\'' | '"' | '(' | '[')
            });
            let digits: String = (line[i + key.len()..].strip_prefix(':')?)
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok().filter(|&n| edge && n > 0)
        })
    };
    let mut by_len: Vec<usize> = (0..files.len())
        .filter(|&i| !files[i].path.is_empty())
        .collect();
    by_len.sort_by_key(|&i| std::cmp::Reverse(files[i].path.len()));
    if let Some(hit) = by_len.iter().find_map(|&i| Some((i, at(&files[i].path)?))) {
        return Some(hit);
    }
    let base = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or(p).to_owned();
    // 路徑以 / 結尾的檔名是空的，空字串會對到任何「:數字」，跳過
    let hits: Vec<(usize, usize)> = by_len
        .iter()
        .filter(|&&i| !base(&files[i].path).is_empty())
        .filter_map(|&i| Some((i, at(&base(&files[i].path))?)))
        .collect();
    let unique = |i: usize| {
        files
            .iter()
            .filter(|f| base(&f.path) == base(&files[i].path))
            .count()
            == 1
    };
    match hits.as_slice() {
        [(i, n)] if unique(*i) => Some((*i, *n)),
        _ => None,
    }
}

/// 原始碼存到快取 `dir/src/<設計>/<路徑的 sha 前 16 碼>.<副檔名>` 好讓晶片頁照開檔那條路打開、「返回」回得來。
/// 檔名不用後端給的路徑（可能有 ..），副檔名只留認得的 HDL，其他存 .txt
pub fn src_cache(
    dir: &Path,
    design: &str,
    file: &DesignFile,
) -> std::result::Result<PathBuf, String> {
    if !safe_name(design) {
        return Err(format!("設計名不對：{design}"));
    }
    let text = file
        .text
        .as_deref()
        .ok_or_else(|| format!("{} 沒有帶原始碼（太大或不是文字檔）", file.path))?;
    let ext = Path::new(&file.path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| SRC_EXTS.contains(&e.as_str()))
        .unwrap_or_else(|| "txt".into());
    let dir = dir.join("src").join(design);
    let path = dir.join(format!("{}.{ext}", src_key(&file.path)));
    let save = |e: std::io::Error| format!("存不進去：{e}");
    std::fs::create_dir_all(&dir).map_err(save)?;
    std::fs::write(&path, text).map_err(save)?;
    Ok(path)
}

/// 快取檔名：路徑的 sha256 前 16 碼
fn src_key(path: &str) -> String {
    let mut h = Sha256::new();
    h.update(path.as_bytes());
    sha_hex(h)[..16].to_owned()
}

/// 設計裡已經沒有的檔，從原始碼快取刪掉（[`src_cache`] 只寫不清）；設計名不對、資料夾不在就不動
pub fn src_prune(dir: &Path, design: &str, files: &[DesignFile]) {
    if !safe_name(design) {
        return;
    }
    let keep: std::collections::HashSet<String> = files.iter().map(|f| src_key(&f.path)).collect();
    let Ok(list) = std::fs::read_dir(dir.join("src").join(design)) else {
        return;
    };
    for e in list.flatten() {
        let p = e.path();
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        if p.is_file() && !keep.contains(stem) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// 原始碼頁「這個檔用到的語法」：(認得的字, 標題, 一句說明)；同一個標題的字只列一次
const HDL_GLOSS: &[(&[&str], &str, &str)] = &[
    (
        &["module", "endmodule"],
        "module … endmodule",
        "一個電路方塊的開頭和結尾；括號裡列出它對外的接腳",
    ),
    (
        &["input", "output", "inout"],
        "input／output",
        "接腳方向：input 從外面進來、output 送出去、inout 兩邊都行",
    ),
    (
        &["wire"],
        "wire",
        "線：把訊號接起來，值隨時跟著驅動它的那一端",
    ),
    (
        &["reg"],
        "reg",
        "在 always／initial 裡被指定的訊號要宣告成 reg（不一定真的變成正反器）",
    ),
    (
        &["logic"],
        "logic",
        "SystemVerilog 的通用型別，wire、reg 的地方都能用",
    ),
    (
        &["assign"],
        "assign",
        "連續指定：右邊一變，左邊馬上跟著變（組合邏輯）",
    ),
    (
        &["always"],
        "always @(…)",
        "括號裡的事件每發生一次，就把裡面執行一次",
    ),
    (
        &["posedge", "negedge"],
        "posedge／negedge",
        "訊號從 0 變 1（上升緣）／從 1 變 0（下降緣）的那一刻；時脈電路用 posedge clk",
    ),
    (
        &["always_ff", "always_comb", "always_latch"],
        "always_ff／always_comb",
        "SystemVerilog 明講這段是正反器（時序）或組合邏輯，工具會幫你檢查",
    ),
    (
        &["begin", "end"],
        "begin … end",
        "把好幾行包成一組，像其他語言的 { }",
    ),
    (
        &["if", "else"],
        "if／else",
        "條件；在 always 裡用，會變成選擇器（多工器）",
    ),
    (
        &["case", "casex", "casez", "endcase", "default"],
        "case … endcase",
        "照一個值選一條路；default 是都不符合時",
    ),
    (
        &["initial"],
        "initial",
        "模擬一開始執行一次；多半在測試檔（testbench）裡給輸入，不會變成電路",
    ),
    (
        &["parameter", "localparam"],
        "parameter",
        "常數；parameter 用的時候可以改，localparam 不行",
    ),
    (
        &["integer", "genvar", "for", "generate", "endgenerate"],
        "for／generate",
        "迴圈：在 generate 裡是複製好幾份電路，在 initial 裡才是一步一步跑",
    ),
    (
        &["function", "endfunction", "task", "endtask"],
        "function／task",
        "把一段重複的算法包起來；function 回一個值，task 可以等時間",
    ),
    (
        &["`timescale"],
        "`timescale",
        "時間單位／精度：1ns/1ps 表示 #1 是 1 奈秒",
    ),
    (
        &["`define", "`include", "`ifdef", "`endif"],
        "`define／`include",
        "前置處理：先替換文字或把別的檔貼進來，再編譯",
    ),
    (
        &["$dumpfile", "$dumpvars"],
        "$dumpfile／$dumpvars",
        "把訊號的變化寫進波形檔（.vcd），晶片頁打開的波形就是它",
    ),
    (
        &["$display", "$monitor", "$write", "$strobe"],
        "$display",
        "在 log 印字；$monitor 是訊號一變就印",
    ),
    (&["$finish", "$stop"], "$finish", "結束模擬"),
];

/// 符號類的語法（不是一個字）：看原始碼裡有沒有出現
const HDL_SIGNS: &[(&str, &str, &str)] = &[
    ("<=", "<=", "非阻塞指定：同一個時脈緣上的都先用舊值算、一起更新（正反器用它）；寫在條件裡則是「小於等於」"),
    ("'", "4'd1、8'hFF", "數字寫法「位元數 ' 進位 值」：4'd1 是 4 位元的十進位 1，8'hFF 是 8 位元的 16 進位 FF"),
    ("#", "#5", "等 5 個時間單位再往下（只在模擬有意義，電路裡沒有）"),
    ("[", "[3:0]", "位元範圍：[3:0] 是 4 條線，3 是最高位；q[0] 取最低那一位"),
];

/// 這個檔用到哪些語法，照第一次出現的順序（註解、字串裡的不算），給原始碼頁的說明（電腦、Android 共用）
pub fn hdl_glossary(text: &str) -> Vec<(&'static str, &'static str)> {
    let mut out: Vec<(&'static str, &'static str)> = Vec::new();
    let mut add = |t: &'static str, d: &'static str| {
        if !out.iter().any(|(o, _)| *o == t) {
            out.push((t, d));
        }
    };
    let toks = hdl_tokens(text);
    for (line, toks) in text.split('\n').zip(&toks) {
        // 註解、字串挖掉，剩下的看符號
        let mut code = String::new();
        let mut at = 0;
        for (r, k) in toks {
            if matches!(k, Tok::Comment | Tok::Str) {
                code.push_str(line.get(at..r.start).unwrap_or_default());
                at = r.end;
            }
        }
        code.push_str(line.get(at..).unwrap_or_default());
        for (r, k) in toks {
            let Some(w) = line.get(r.clone()) else {
                continue;
            };
            if matches!(k, Tok::Keyword | Tok::Directive) {
                if let Some((_, t, d)) = HDL_GLOSS.iter().find(|(ws, _, _)| ws.contains(&w)) {
                    add(t, d);
                }
            }
        }
        for (sign, t, d) in HDL_SIGNS {
            let hit = match *sign {
                // 數字寫法要在數字 token 裡；[ 要像 [3:0]
                "'" => toks.iter().any(|(r, k)| {
                    *k == Tok::Number && line.get(r.clone()).is_some_and(|w| w.contains('\''))
                }),
                "[" => code.contains('[') && code.contains(':'),
                "#" => code
                    .split('#')
                    .skip(1)
                    .any(|a| a.trim_start().starts_with(|c: char| c.is_ascii_digit())),
                s => code.contains(s),
            };
            if hit {
                add(t, d);
            }
        }
    }
    out
}

/// 原始碼上色的一段（位元組範圍）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tok {
    /// module、always、begin…
    Keyword,
    /// 可能是訊號名（點了到波形找）
    Ident,
    Number,
    Str,
    Comment,
    /// `timescale、$display 這類系統指令
    Directive,
}

const HDL_KEYWORDS: &[&str] = &[
    "always",
    "always_comb",
    "always_ff",
    "always_latch",
    "assign",
    "automatic",
    "begin",
    "bit",
    "case",
    "casex",
    "casez",
    "default",
    "defparam",
    "else",
    "end",
    "endcase",
    "endfunction",
    "endgenerate",
    "endinterface",
    "endmodule",
    "endpackage",
    "endtask",
    "enum",
    "for",
    "forever",
    "function",
    "generate",
    "genvar",
    "if",
    "initial",
    "inout",
    "input",
    "int",
    "integer",
    "interface",
    "localparam",
    "logic",
    "module",
    "negedge",
    "or",
    "output",
    "package",
    "parameter",
    "posedge",
    "real",
    "reg",
    "repeat",
    "return",
    "signed",
    "struct",
    "task",
    "typedef",
    "unsigned",
    "while",
    "wire",
];

/// Verilog／SystemVerilog 一行一行切成上色的段（沒列到的是一般字）。`/* */` 跨行接著算；
/// 字串裡、註解裡的不算關鍵字。回每一行的 (範圍, 種類)
pub fn hdl_tokens(text: &str) -> Vec<Vec<(std::ops::Range<usize>, Tok)>> {
    let mut in_block = false;
    text.split('\n')
        .map(|line| {
            let b = line.as_bytes();
            let mut out = Vec::new();
            let mut i = 0;
            while i < b.len() {
                let start = i;
                if in_block {
                    match line[i..].find("*/") {
                        Some(e) => {
                            i += e + 2;
                            in_block = false;
                        }
                        None => i = b.len(),
                    }
                    out.push((start..i, Tok::Comment));
                    continue;
                }
                let c = b[i];
                let word = |j: usize| {
                    j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'$')
                };
                if line[i..].starts_with("//") {
                    out.push((i..b.len(), Tok::Comment));
                    break;
                } else if line[i..].starts_with("/*") {
                    in_block = true;
                    i += 2;
                    match line[i..].find("*/") {
                        Some(e) => {
                            i += e + 2;
                            in_block = false;
                        }
                        None => i = b.len(),
                    }
                    out.push((start..i, Tok::Comment));
                } else if c == b'"' {
                    i += 1;
                    while i < b.len() && b[i] != b'"' {
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                    i = (i + 1).min(b.len());
                    out.push((start..i, Tok::Str));
                } else if c == b'`' || c == b'$' {
                    i += 1;
                    while word(i) {
                        i += 1;
                    }
                    out.push((start..i, Tok::Directive));
                } else if c.is_ascii_digit()
                    || (c == b'\'' && i + 1 < b.len() && b[i + 1].is_ascii_alphabetic())
                {
                    // 4'd1、'b0、8'hFF、1_000
                    i += 1;
                    while i < b.len()
                        && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'\'' | b'.'))
                    {
                        i += 1;
                    }
                    out.push((start..i, Tok::Number));
                } else if c.is_ascii_alphabetic() || c == b'_' {
                    while word(i) {
                        i += 1;
                    }
                    let w = &line[start..i];
                    out.push((
                        start..i,
                        if HDL_KEYWORDS.contains(&w) {
                            Tok::Keyword
                        } else {
                            Tok::Ident
                        },
                    ));
                } else {
                    i += line[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            out
        })
        .collect()
}

/// SystemC 模型（C++）的副檔名：當原始碼開
pub const MODEL_EXTS: [&str; 5] = ["cpp", "cc", "cxx", "h", "hpp"];

/// 晶片頁當原始碼打開的副檔名
pub const SRC_EXTS: [&str; 7] = ["v", "sv", "vh", "svh", "vhd", "vhdl", "txt"];
/// 原始碼最多讀多大（後端一個檔 64KB；本機開的檔放寬一點）
pub const SRC_MAX: u64 = 2 * 1024 * 1024;

/// 給畫面的錯誤：認得的狀態碼說人話，其他照 [`ApiError`] 的字
pub fn error_text(e: &ApiError) -> String {
    match e {
        ApiError::Unauthorized | ApiError::Http(401 | 403) => {
            "模擬要用 Nook 登入（這次的登入不能用），登出再登入一次".into()
        }
        ApiError::Http(429) => "排隊已滿（最多 5 個），等前面的跑完".into(),
        ApiError::Http(409) => "這筆已經結束了".into(),
        ApiError::Http(404) => "找不到（設計或這筆已經不在）".into(),
        e => e.to_string(),
    }
}

/// 下載的檔放哪：書的快取資料夾旁邊（Mac Library/Caches/Nook/eda、Windows %LOCALAPPDATA%\Nook\eda）
pub fn dir() -> Option<PathBuf> {
    Some(crate::cache::default_dir().ok()?.parent()?.join("eda"))
}

/// 登出：下載的波形、範例檔都刪掉（都能再下載；存的視圖在後端）。沒有那個資料夾不算錯
pub(crate) fn clear(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn sha_hex(h: Sha256) -> String {
    format!("{:x}", h.finalize())
}

/// 檔案的 sha256；讀不了是 None
fn file_sha(path: &Path) -> Option<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path).ok()?, &mut h).ok()?;
    Some(sha_hex(h))
}

/// 存起來的波形視圖（#719 ⑤）：每個設計、每個使用者一份，存在後端（`/eda/designs/{name}/view`）。
/// 下次從模擬開這個設計的波形，照它勾訊號、設進位、回到同一段時間和游標。
/// 訊號用完整路徑（`Top.dut.count`）認，換一次模擬 id 會變、路徑不會
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WaveSave {
    #[serde(default)]
    pub v: u32,
    /// 存的時候檔案的時間單位（`1ns`、`10ps`）；跟現在的檔不同，時間就不套（只套訊號）
    #[serde(default)]
    pub unit: String,
    /// 後端收 null（沒存時間範圍）
    #[serde(default)]
    pub win: Option<(u64, u64)>,
    #[serde(default)]
    pub cursor: Option<u64>,
    #[serde(default)]
    pub cursor2: Option<u64>,
    #[serde(default, deserialize_with = "lenient")]
    pub marks: Vec<u64>,
    #[serde(default, deserialize_with = "lenient")]
    pub signals: Vec<SavedSig>,
    /// 後端回的，送出去不帶
    #[serde(default, skip_serializing)]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedSig {
    pub path: String,
    /// hex、dec、signed、bin；不認得的當 hex
    #[serde(default)]
    pub radix: String,
}

/// 照後端量大小的方式算長度：Python `json.dumps(…, ensure_ascii=False)` 的預設格式
/// （陣列、物件的分隔是 `, `，鍵後是 `: `），`len()` 算的是字數不是位元組
fn py_len<T: Serialize>(v: &T) -> usize {
    struct PySep;
    impl serde_json::ser::Formatter for PySep {
        fn begin_array_value<W: ?Sized + std::io::Write>(
            &mut self,
            w: &mut W,
            first: bool,
        ) -> std::io::Result<()> {
            if first {
                Ok(())
            } else {
                w.write_all(b", ")
            }
        }
        fn begin_object_key<W: ?Sized + std::io::Write>(
            &mut self,
            w: &mut W,
            first: bool,
        ) -> std::io::Result<()> {
            if first {
                Ok(())
            } else {
                w.write_all(b", ")
            }
        }
        fn begin_object_value<W: ?Sized + std::io::Write>(
            &mut self,
            w: &mut W,
        ) -> std::io::Result<()> {
            w.write_all(b": ")
        }
    }
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, PySep);
    match v.serialize(&mut ser) {
        Ok(()) => String::from_utf8_lossy(&out).chars().count(),
        Err(_) => usize::MAX,
    }
}

/// 套到這個檔上的結果：訊號照存的順序（檔裡找不到的略過），時間單位對不上就沒有 time
#[derive(Debug, Clone, PartialEq)]
pub struct ViewApplied {
    pub signals: Vec<(SigId, Radix)>,
    /// 找不到的訊號幾條（給一句提示）
    pub missing: usize,
    pub time: Option<ViewTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ViewTime {
    pub win: (u64, u64),
    pub cursor: Option<u64>,
    pub cursor2: Option<u64>,
    pub marks: Vec<u64>,
}

impl WaveSave {
    /// 後端的上限（超過回 413）：訊號 500 條、標記 200 個
    pub const MAX_SIGNALS: usize = 500;
    pub const MAX_MARKS: usize = 200;

    /// 整份的上限：後端 #6189 是 `len(json.dumps(model_dump(), ensure_ascii=False)) > 64 * 1024` 回 413，
    /// 量法照 [`py_len`]（Python 預設的 `, `、`: ` 分隔，算字數）
    pub const MAX_BYTES: usize = 64 * 1024;

    /// 照現在畫面上的樣子做一份。後端不收的路徑（[`saveable`]）略過，訊號、標記、整份大小超過上限的從後面截掉
    pub fn new(
        tree: &[Module],
        scale: Option<Scale>,
        picked: &[(SigId, Radix)],
        t: ViewTime,
    ) -> WaveSave {
        let signals = (picked.iter())
            .filter_map(|&(id, r)| {
                Some(SavedSig {
                    path: sig_path(tree, id).filter(|p| saveable(p))?,
                    radix: radix_key(r).into(),
                })
            })
            .take(Self::MAX_SIGNALS)
            .collect();
        let mut v = WaveSave {
            v: 1,
            unit: unit_key(scale),
            win: Some(t.win),
            cursor: t.cursor,
            cursor2: t.cursor2,
            marks: t.marks.into_iter().take(Self::MAX_MARKS).collect(),
            signals,
            updated_at: None,
        };
        // 量一次整份，之後每拿掉一條扣它自己和前面的 `, `
        let mut len = py_len(&v);
        while v.signals.len() > 1 && len > Self::MAX_BYTES {
            let s = v.signals.pop().expect("len > 1");
            len -= py_len(&s) + 2;
        }
        v
    }

    /// 套到這個檔：訊號照路徑找；時間在檔案範圍外、單位不同或視窗是空的就不套時間
    pub fn apply(&self, tree: &[Module], scale: Option<Scale>, range: (u64, u64)) -> ViewApplied {
        let mut signals: Vec<(SigId, Radix)> = Vec::new();
        let mut missing = 0;
        for s in &self.signals {
            match sig_by_path(tree, &s.path) {
                Some(id) if !signals.iter().any(|(i, _)| *i == id) => {
                    signals.push((id, radix_of(&s.radix)))
                }
                Some(_) => {}
                None => missing += 1,
            }
        }
        let inside = |t: u64| t >= range.0 && t <= range.1;
        let (a, b) = self.win.unwrap_or_default();
        let time =
            (self.unit == unit_key(scale) && a < b && a <= range.1 && b >= range.0).then(|| {
                ViewTime {
                    win: (a.max(range.0), b.min(range.1).max(a.max(range.0) + 1)),
                    cursor: self.cursor.filter(|&t| inside(t)),
                    cursor2: self.cursor2.filter(|&t| inside(t)),
                    marks: self.marks.iter().copied().filter(|&t| inside(t)).collect(),
                }
            });
        ViewApplied {
            signals,
            missing,
            time,
        }
    }
}

/// `1ns`、`10ps`；檔案沒寫單位是空字串
fn unit_key(scale: Option<Scale>) -> String {
    scale.map_or_else(String::new, |s| {
        format!("{}{}", s.factor, wave::unit(Some(Scale { factor: 1, ..s }))).replace('µ', "u")
    })
}

/// 後端收的訊號路徑（PR #6189 的 _VIEW_PATH）：1–300 字，只有英數和 `_$.[]:\ -`；
/// 其他的（Verilog 跳脫名裡的怪字）送了整份會被 422 退回，所以存的時候略過
fn saveable(p: &str) -> bool {
    (1..=300).contains(&p.len())
        && (p.bytes()).all(|b| b.is_ascii_alphanumeric() || b"_$.[]:\\ -".contains(&b))
}

fn radix_key(r: Radix) -> &'static str {
    match r {
        Radix::Hex => "hex",
        Radix::Dec => "dec",
        Radix::Signed => "signed",
        Radix::Bin => "bin",
    }
}

fn radix_of(s: &str) -> Radix {
    match s {
        "dec" => Radix::Dec,
        "signed" => Radix::Signed,
        "bin" => Radix::Bin,
        _ => Radix::Hex,
    }
}

fn join_path(module: &str, name: &str) -> String {
    if module.is_empty() {
        name.to_owned()
    } else {
        format!("{module}.{name}")
    }
}

fn sig_path(tree: &[Module], id: SigId) -> Option<String> {
    tree.iter().find_map(|m| {
        (m.signals.iter())
            .find(|s| s.id == id)
            .map(|s| join_path(&m.path, &s.name))
    })
}

fn sig_by_path(tree: &[Module], path: &str) -> Option<SigId> {
    tree.iter().find_map(|m| {
        (m.signals.iter())
            .find(|s| join_path(&m.path, &s.name) == path)
            .map(|s| s.id)
    })
}

impl Client {
    /// 清單：不帶 fields 是全部欄位、但 files 不含原始碼文字（輕，輪詢也打這支）
    pub fn eda_designs(&self) -> Result<Designs> {
        self.get_json("/api/v1/eda/designs", &[])
    }

    /// 一個設計，files 帶原始碼文字（打開原始碼時才讀），rtl 帶訊號宣告／驅動的行（後端照 sha 快取，同一版只解析一次）
    pub fn eda_design(&self, name: &str) -> Result<Design> {
        if !safe_name(name) {
            return Err(ApiError::Parse(format!("設計名不對：{name}")));
        }
        self.get_json(
            &format!("/api/v1/eda/designs/{name}"),
            &[("fields", "rtl".into())],
        )
    }

    /// 這個設計最近 20 筆，新的在前
    pub fn eda_runs(&self, design: &str) -> Result<Runs> {
        self.get_json(
            "/api/v1/eda/runs",
            &[("design", design.into()), ("limit", "20".into())],
        )
    }

    /// 一筆（含 log_tail）
    pub fn eda_run(&self, id: &str) -> Result<Run> {
        safe_id(id)?;
        self.get_json(&format!("/api/v1/eda/runs/{id}"), &[])
    }

    /// 主控台的下一段：since 之後的 log（見 [`LiveLog::apply`]）
    pub fn eda_run_since(&self, id: &str, since: usize) -> Result<Run> {
        safe_id(id)?;
        self.get_json(
            &format!("/api/v1/eda/runs/{id}"),
            &[("since", since.to_string())],
        )
    }

    /// 送跑；worker 離線也會排隊（回的 worker 說得出來）
    pub fn eda_start(&self, design: &str, flow: &str) -> Result<Run> {
        if !FLOWS.iter().any(|(f, _)| *f == flow) {
            return Err(ApiError::Parse(format!("不認得的 flow：{flow}")));
        }
        let body = serde_json::json!({ "design": design, "flow": flow });
        Ok(check(self.post("/api/v1/eda/runs", &body)?)?
            .body_mut()
            .read_json()?)
    }

    /// 這個設計存的視圖；沒存過是 None
    pub fn eda_view(&self, name: &str) -> Result<Option<WaveSave>> {
        if !safe_name(name) {
            return Err(ApiError::Parse(format!("設計名不對：{name}")));
        }
        match self.get_json(&format!("/api/v1/eda/designs/{name}/view"), &[]) {
            Ok(v) => Ok(Some(v)),
            Err(ApiError::Http(404)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 存視圖（覆寫）；太大後端回 413
    pub fn eda_view_put(&self, name: &str, view: &WaveSave) -> Result<()> {
        if !safe_name(name) {
            return Err(ApiError::Parse(format!("設計名不對：{name}")));
        }
        check(self.put(&format!("/api/v1/eda/designs/{name}/view"), view)?).map(|_| ())
    }

    /// 排隊中的直接取消，在跑的要求取消（worker 下次心跳殺掉）；已結束是 409
    pub fn eda_cancel(&self, id: &str) -> Result<()> {
        safe_id(id)?;
        let resp = self
            .agent()
            .delete(self.url(&format!("/api/v1/eda/runs/{id}")))
            .header("Authorization", self.bearer()?)
            .call()?;
        check(resp).map(|_| ())
    }

    /// 這個設計合成出來的網表：最近一次 Yosys 跑好的直接下載；沒有就接在跑的那次、或送一次，
    /// 每看一次進度前叫一次 `wait`（睡一下），回 false 就不等了（回 None，送出去的照跑）
    pub fn eda_netlist(
        &self,
        design: &str,
        dir: &Path,
        mut wait: impl FnMut() -> bool,
    ) -> std::result::Result<Option<PathBuf>, String> {
        let say = |e: ApiError| error_text(&e);
        let runs = self.eda_runs(design).map_err(say)?.runs;
        let yosys = || runs.iter().filter(|r| r.flow == "yosys");
        let old = (yosys().find(|r| r.netlist())).or_else(|| yosys().find(|r| r.active()));
        let mut run = match old {
            Some(r) => r.clone(),
            None => self.eda_start(design, "yosys").map_err(say)?,
        };
        while run.active() {
            if !wait() {
                return Ok(None);
            }
            run = self.eda_run(&run.id).map_err(say)?;
        }
        self.eda_netlist_of(&run, dir).map(Some)
    }

    /// 下載這一筆合成出來的網表
    pub fn eda_netlist_of(&self, run: &Run, dir: &Path) -> std::result::Result<PathBuf, String> {
        safe_id(&run.id).map_err(|e| error_text(&e))?;
        let Some(art) = run.artifacts.iter().find(|a| a.name == NETLIST) else {
            let log = run.log_tail.as_deref().unwrap_or_default();
            let last = log.lines().rev().find(|l| !l.trim().is_empty());
            let why = last.map(|l| format!("。最後一行：{}", l.trim()));
            return Err(format!(
                "沒合成出電路圖（{}）{}",
                run.status_text(),
                why.unwrap_or_default()
            ));
        };
        let max = crate::netlist::MAX_JSON as u64;
        if art.size > max {
            return Err("網表檔超過 8MB，畫不了".into());
        }
        let url = format!("/api/v1/eda/runs/{}/artifacts/{NETLIST}", run.id);
        self.eda_fetch_max(&url, &dir.join(&run.id), NETLIST, &art.sha256, max)
    }

    /// 下載這筆的一個檔到 `dir/<run id>/<name>`，sha256 跟 artifacts 寫的一樣才交出路徑。
    /// 已經下載過、內容對得上就不再拿。先寫 .part，對上了才換成正式檔名
    pub fn eda_artifact(
        &self,
        run: &Run,
        name: &str,
        dir: &Path,
    ) -> std::result::Result<PathBuf, String> {
        safe_id(&run.id).map_err(|e| error_text(&e))?;
        let art = (run.artifacts.iter())
            .find(|a| a.name == name && ARTIFACTS.contains(&name))
            .ok_or_else(|| format!("這筆沒有 {name}"))?;
        let dir = dir.join(&run.id);
        self.eda_fetch(
            &format!("/api/v1/eda/runs/{}/artifacts/{name}", run.id),
            &dir,
            name,
            &art.sha256,
        )
    }

    /// 示波器：曲線在那筆 run 裡（不是 artifact），存成 `<dir>/<run id>/spice.scope`，走晶片頁開檔那條路
    pub fn eda_scope(&self, id: &str, dir: &Path) -> std::result::Result<PathBuf, String> {
        let run = self.eda_run(id).map_err(|e| error_text(&e))?;
        let s = run.spice.unwrap_or_default().checked()?;
        let dir = dir.join(id);
        let path = dir.join("spice.scope");
        std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&path, serde_json::to_vec(&s)?))
            .map_err(|e| format!("存不了曲線：{e}"))?;
        Ok(path)
    }

    /// 範例清單（#687）：後端固定的 12 個，照 level 分組畫
    pub fn eda_examples(&self) -> Result<Vec<Example>> {
        Ok(self
            .get_json::<Examples>("/api/v1/eda/examples", &[])?
            .grouped())
    }

    /// 範例清單的一頁（#854）：帶篩選、分頁，只拿清單用的欄位（fields=summary，沒有檔）。
    /// 舊後端不認這些參數、回整包，就在本機照同樣規則篩、切
    pub fn eda_examples_page(&self, qr: &ExQuery, offset: usize, limit: usize) -> Result<ExPage> {
        let mut query = vec![
            ("fields", "summary".to_owned()),
            ("offset", offset.to_string()),
            ("limit", limit.clamp(1, 200).to_string()),
        ];
        let q: String = qr.q.trim().chars().take(EX_Q_MAX).collect();
        if !q.is_empty() {
            query.push(("q", q));
        }
        if let Some(l) = &qr.level {
            query.push(("level", l.clone()));
        }
        if let Some(s) = &qr.source {
            query.push(("source", s.clone()));
        }
        if qr.wave {
            query.push(("wave", "1".to_owned()));
        }
        // 沒搜尋的第一頁存一份給下次開頁；搜尋字不存
        let page: ExPage = if qr.q.trim().is_empty() && offset == 0 {
            self.get_kept("/api/v1/eda/examples", &query)?
        } else {
            self.get_json("/api/v1/eda/examples", &query)?
        };
        if page.total.is_some() {
            return Ok(page);
        }
        let all = Examples {
            examples: page.examples,
            levels: page.levels,
        };
        Ok(local_page(all, qr, offset, limit))
    }

    /// 各級個數（只要個數，拿 1 個），沒在搜尋、挑來源、只看有波形的時連學習路線一起。路線沒拿成不算錯：清單照舊
    pub fn eda_examples_head(&self, qr: &ExQuery) -> Result<ExPage> {
        let mut page = self.eda_examples_page(qr, 0, 1)?;
        if qr.q.trim().is_empty() && qr.source.is_none() && !qr.wave {
            let query = [("fields", "summary".to_owned()), ("path", "1".to_owned())];
            page.path = (self
                .get_kept::<Examples>("/api/v1/eda/examples", &query)
                .ok())
            .map(|p| {
                // 舊後端不認 path、回整包：沒帶第幾個的不算
                let mut l = p.examples;
                l.retain(|x| x.path.is_some());
                l.sort_by_key(|x| x.path.as_ref().map(|p| p.no));
                l
            });
        }
        Ok(page)
    }

    /// 學習路線上每個範例的動手題做到哪。跟清單分開拿：清單不用等它，也不存本機
    pub fn eda_path_labs(&self) -> Result<HashMap<String, PathLabs>> {
        let query = ["path", "mine"].map(|k| (k, "1".to_owned()));
        let query = [&[("fields", "summary".to_owned())], &query[..]].concat();
        let got = self.get_json::<Examples>("/api/v1/eda/examples", &query)?;
        Ok((got.examples.into_iter())
            .filter_map(|x| Some((x.id, x.path?.labs?)))
            .collect())
    }

    /// 一次把 `b` 的各級個數、打開的那幾級第一頁拿完，缺一頁就整個不算；給 [`Client::last`] 用
    pub fn eda_examples_fill(&self, b: &mut ExBrowse) -> Result<()> {
        let gen = b.gen;
        let head = self.eda_examples_head(&b.head())?;
        for l in b.got_head(gen, head) {
            let (q, offset) = b.page_query(&l);
            let page = self.eda_examples_page(&q, offset, EX_PAGE)?;
            b.got_page(gen, &l, offset, Some(page));
        }
        Ok(())
    }

    /// 一個範例的完整內容（檔、說明、名詞）：摘要清單點開才拿
    pub fn eda_example_detail(&self, id: &str) -> Result<Example> {
        safe_id(id)?;
        self.get_json(&format!("/api/v1/eda/examples/{id}"), &[])
    }

    /// [`Self::eda_example`] 會把檔放在哪（不連網）；id 和每個檔名在這裡核過
    pub fn eda_example_path(ex: &Example, dir: &Path) -> std::result::Result<PathBuf, String> {
        if safe_id(&ex.id).is_err() || win_reserved(&ex.id) {
            return Err(format!("範例的 id 不對：{}", ex.id));
        }
        if let Some(f) = ex.files.iter().find(|f| !safe_name(&f.name)) {
            return Err(format!("範例的檔名不對：{}", f.name));
        }
        // 後端沒說先開哪個（收進來的範例 open 是空的）：照五步開第一個有檔的
        let open = match ex.open.as_str() {
            "" => (ex.steps().into_iter().find_map(|s| s.file))
                .map(|i| ex.files[i].name.as_str())
                .ok_or("這個範例沒有檔可以開")?,
            o if ex.files.iter().any(|f| f.name == o) => o,
            o => return Err(format!("這個範例沒有 {o}")),
        };
        Ok(dir.join("examples").join(&ex.id).join(open))
    }

    /// 下載一個範例要開的檔到 `dir/examples/<id>/`，交出 `open` 那個檔的路徑。只抓那一個（.sch 連同畫它要的
    /// .sym）：版圖有到 26MB 的，看幾 KB 的原始碼不必等它，點到了才抓。
    /// 名字先全部核過才發請求；網址自己組，不用回應裡的 url
    pub fn eda_example(&self, ex: &Example, dir: &Path) -> std::result::Result<PathBuf, String> {
        let path = Self::eda_example_path(ex, dir)?;
        let dir = dir.join("examples").join(&ex.id);
        let open = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let ext = |n: &str, e: &str| n.to_ascii_lowercase().ends_with(e);
        let need = |n: &str| n == open || (ext(open, ".sch") && ext(n, ".sym"));
        for f in ex.files.iter().filter(|f| need(&f.name)) {
            self.eda_fetch(
                &format!("/api/v1/eda/examples/{}/files/{}", ex.id, f.name),
                &dir,
                &f.name,
                &f.sha256,
            )?;
        }
        Ok(path)
    }

    /// 下載 `url` 到 `dir/<name>`，sha256 跟 `sha` 一樣才交出路徑。
    /// 已經下載過、內容對得上就不再拿。先寫 .part，對上了才換成正式檔名
    fn eda_fetch(
        &self,
        url: &str,
        dir: &Path,
        name: &str,
        sha: &str,
    ) -> std::result::Result<PathBuf, String> {
        self.eda_fetch_max(url, dir, name, sha, crate::wave::MAX_BYTES)
    }

    /// 同 [`Self::eda_fetch`]，最多收 `max` 位元組（訓練出的模型檔照設計算上限，見 [`crate::llm::train`]）
    pub(crate) fn eda_fetch_max(
        &self,
        url: &str,
        dir: &Path,
        name: &str,
        sha: &str,
        max: u64,
    ) -> std::result::Result<PathBuf, String> {
        let want = sha.to_ascii_lowercase();
        if want.len() != 64 || !want.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("{name} 的 sha256 不對"));
        }
        let path = dir.join(name);
        if file_sha(&path).as_deref() == Some(want.as_str()) {
            return Ok(path);
        }
        let save = |e: std::io::Error| format!("存不進去：{e}");
        std::fs::create_dir_all(dir).map_err(save)?;
        let resp = self
            .get_big(url)
            .map_err(|e| format!("下載失敗：{}", error_text(&e)))?;
        // 等太久按了再試一次：上一次還卡著，兩次各寫各的
        static NTH: AtomicU64 = AtomicU64::new(0);
        let nth = NTH.fetch_add(1, Ordering::Relaxed);
        let part = dir.join(format!("{name}.{nth}.part"));
        let mut f = std::fs::File::create(&part).map_err(save)?;
        let mut out = Hashing(&mut f, Sha256::new());
        let got = copy_limited(resp, &mut out, max)
            .map(|_| sha_hex(out.1))
            .map_err(|e| format!("下載失敗：{e}"));
        drop(f);
        let done = match got {
            Ok(h) if h == want => std::fs::rename(&part, &path).map_err(save),
            Ok(_) => Err(format!("下載的 {name} 對不上（sha256）")),
            Err(e) => Err(e),
        };
        if done.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        done.map(|()| path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 跑模擬跑出來的波形也照範例的板子接；範例附的別種檔（SystemC 的波形）不算
    #[test]
    fn a_run_uses_the_example_board() {
        let x: Example = serde_json::from_str(
            r#"{"id":"seg","files":[{"name":"seg_tb.vcd"},{"name":"seg_model.vcd"}],
                "board":{"wave":"seg_tb.vcd","parts":[{"kind":"seg7","sig":"Top.seg"}]}}"#,
        )
        .unwrap();
        let wave = |f: &str| x.board_for(f).unwrap().wave;
        assert_eq!(wave("wave.vcd"), "wave.vcd");
        assert_eq!(wave("wave.fst"), "wave.fst");
        assert_eq!(wave("seg_model.vcd"), "seg_tb.vcd");
    }

    fn ex_files(names: &[&str]) -> Example {
        Example {
            id: "x".into(),
            files: (names.iter())
                .map(|n| ExampleFile {
                    name: n.to_string(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn 網表_跑好的直接拿_沒有就送_yosys() {
        use crate::api::tests::{client, reply, serve_many};
        // "abc" 的 sha256
        let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let run = |status: &str, arts: &str| {
            format!(
                r#"{{"id":"r-9","design":"alu","flow":"yosys","status":"{status}","artifacts":[{arts}]}}"#
            )
        };
        let art =
            |size: u64| format!(r#"{{"name":"netlist.json","size":{size},"sha256":"{sha}"}}"#);
        let ok = |body: String| reply("200 OK", "", body.as_bytes());
        let dir = std::env::temp_dir().join(format!("nook-netlist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let list = |r: String| ok(format!(r#"{{"runs":[{r}]}}"#));
        let (base, h) = serve_many(vec![
            list(String::new()),
            reply("202 Accepted", "", run("queued", "").as_bytes()),
            ok(run("done", &art(3))),
            ok("abc".into()),
            list(run("done", &art(3))),
            list(run("running", "")),
            list(run("done", &art(9 << 20))),
        ]);
        let c = client(&base);
        let mut waits = 0;
        let path = c.eda_netlist("alu", &dir, || {
            waits += 1;
            true
        });
        let path = path.unwrap().unwrap();
        assert_eq!((std::fs::read(&path).unwrap(), waits), (b"abc".to_vec(), 1));
        // 跑好的那次：不送、下載過的不再拿
        assert_eq!(c.eda_netlist("alu", &dir, || true), Ok(Some(path)));
        // 在跑的那次接著等；不等了
        assert_eq!(c.eda_netlist("alu", &dir, || false), Ok(None));
        let e = c.eda_netlist("alu", &dir, || true).unwrap_err();
        assert!(e.contains("8MB"), "{e}");
        let sent = h.join().unwrap();
        assert!(sent[1].starts_with("post /api/v1/eda/runs "), "{}", sent[1]);
        assert!(sent[3].starts_with("get /api/v1/eda/runs/r-9/artifacts/netlist.json "));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn 範例四步_照副檔名分_rtl_先挑不是testbench() {
        let mut e = ex_files(&[
            "adder_tb.v",
            "adder.v",
            "adder.vcd",
            "inv.sch",
            "inv.sym",
            "LICENSE",
        ]);
        let s = e.steps()[1..].to_vec();
        assert_eq!(
            s.iter().map(|s| s.key).collect::<Vec<_>>(),
            ["rtl", "wave", "circuit", "layout"]
        );
        assert_eq!(
            (
                e.steps()[0].key,
                e.steps()[0].file,
                e.steps()[0].why.as_str()
            ),
            ("model", None, "這個範例還沒有")
        );
        assert_eq!(
            e.shown_steps().iter().map(|s| s.key).collect::<Vec<_>>(),
            ["rtl", "wave", "circuit", "layout"],
            "沒有 SystemC 模型就不列"
        );
        assert_eq!(s[0].file, Some(1));
        assert_eq!(s[1].file, Some(2));
        assert_eq!(s[2].file, Some(3));
        assert_eq!((s[3].file, s[3].why.as_str()), (None, "這個範例還沒有"));
        // open 指到 testbench 就開它
        e.open = "adder_tb.v".into();
        e.files.push(ExampleFile {
            name: "adder.CPP".into(),
            ..Default::default()
        });
        assert_eq!(e.steps()[0].file, Some(6), "SystemC 模型照 .cpp");
        assert_eq!(e.shown_steps().len(), 5);
        assert_eq!(e.steps()[1].file, Some(0));
    }

    #[test]
    fn 範例四步_照後端分的_缺的寫原因_電路圖可送yosys() {
        let mut e = ex_files(&["a.V", "a_tb.v", "a.vcd", "x.gds"]);
        e.design = Some("a".into());
        let s = e.steps()[1..].to_vec();
        assert_eq!((s[0].file, s[0].why.as_str()), (Some(0), ""));
        assert_eq!(s[2].why, "這個範例還沒有");
        // 後端分的：照它，不照副檔名；skip 的檔不算；run 只認 FLOWS
        let j: Example = serde_json::from_str(
            r#"{"id":"b","design":"b","open":"b_tb.v",
                "files":[{"name":"b.v"},{"name":"b_tb.v"},{"name":"b.gds"}],
                "steps":{"rtl":{"state":"ok","files":["b.v","b_tb.v"]},
                         "wave":{"state":"skip","files":[],"reason":" 不用模擬 "},
                         "circuit":{"state":"ok","files":[],"run":"yosys"},
                         "layout":{"state":"skip","files":["b.gds"],"reason":"沒有元件"}}}"#,
        )
        .unwrap();
        let s = j.steps()[1..].to_vec();
        assert_eq!(s[0].file, Some(1), "open 指的 testbench 先開");
        assert_eq!((s[1].file, s[1].why.as_str()), (None, "不用模擬"));
        assert_eq!(
            (s[2].file, s[2].run, s[2].why.as_str()),
            (None, Some("yosys"), "")
        );
        assert_eq!((s[3].file, s[3].why.as_str()), (None, "沒有元件"));
        // 沒有設計送不了；不認得的 flow 不給
        let mut k = j.clone();
        k.design = None;
        assert_eq!(k.steps()[3].run, None);
        k.design = Some("b".into());
        k.steps.get_mut("circuit").unwrap().run = Some("rm".into());
        assert_eq!(k.steps()[3].run, None);
        // 沒分的那步照舊：有設計沒波形叫人跑模擬
        k.steps.remove("wave");
        assert_eq!(k.steps()[2].why, "按跑模擬產生");
        assert_eq!(e.with_open(0).unwrap().open, "a.V");
        assert!(e.with_open(9).is_none());
        // 模型那步後端列了 _model.vcd 在 .cpp 前面：照副檔名順序先開 .cpp
        let m: Example = serde_json::from_str(
            r#"{"id":"m","files":[{"name":"m_model.vcd"},{"name":"m_model.cpp"}],
                "steps":{"model":{"state":"ok","files":["m_model.vcd","m_model.cpp"]}}}"#,
        )
        .unwrap();
        assert_eq!(m.steps()[0].file, Some(1));
    }

    #[test]
    fn 檔不是作者寫的那份_寫明怎麼來的() {
        let e: Example = serde_json::from_str(
            r#"{"id":"b","open":"b.v",
                "files":[{"name":"b.v"},{"name":"circuit.json"},{"name":"b.vcd"},{"name":"x__inv_1.spice"}],
                "steps":{"rtl":{"state":"ok","files":["b.v"],"note":" "},
                         "wave":{"state":"ok","files":["b.vcd"],"note":"輸入是自動給的"},
                         "circuit":{"state":"ok","files":["circuit.json","x__inv_1.spice"],"note":"送去工廠的版本"},
                         "layout":{"state":"skip","note":"自動","reason":"沒有"}}}"#,
        )
        .unwrap();
        assert!(is_net("circuit.json") && is_net(NETLIST) && !is_net("b.json"));
        let s = e.steps();
        assert_eq!(s[3].file, Some(3), "電晶體圖先");
        let b: Vec<_> = (e.beside("circuit.json").into_iter())
            .map(|b| b.1)
            .collect();
        assert_eq!(b, ["方塊圖", "inv_1 電晶體"]);
        // 作者自己寫的、沒有檔的不寫
        assert_eq!((&s[1].note, &s[4].note), (&None, &None));
        assert!(e.note_of("circuit.json").unwrap().contains("送去工廠"));
        assert!(e.note_of("b.vcd").unwrap().contains("自動給的"));
        assert_eq!((e.note_of("b.v"), e.note_of("沒有")), (None, None));
        // 她也知道
        let s = crate::chip_text::with_note(Some(&e), true, None, |_| None).unwrap();
        assert!(s.contains("波形：輸入是自動給的"), "{s}");
    }

    #[test]
    fn 同一步的其他檔都選得到() {
        let x: Example = serde_json::from_str(
            r#"{"id":"f","files":[{"name":"fifo.v"},{"name":"fifo_tb.v"},{"name":"fifo_tb.vcd"},
                  {"name":"stage-signoff.gds"},{"name":"stage-power.gds"},{"name":"stage-floorplan.gds"}],
                "steps":{"rtl":{"state":"ok","files":["fifo.v","fifo_tb.v"]},"wave":{"state":"ok","files":["fifo_tb.vcd"]},
                         "layout":{"state":"ok","files":["stage-signoff.gds","stage-power.gds","stage-floorplan.gds"]}}}"#,
        )
        .unwrap();
        let of = |x: &Example, f: &str| -> Vec<(usize, String)> {
            (x.beside(f).into_iter())
                .map(|(i, l, on)| (i, if on { format!("[{l}]") } else { l }))
                .collect()
        };
        let named = |v: &[(usize, &str)]| -> Vec<(usize, String)> {
            v.iter().map(|(i, l)| (*i, l.to_string())).collect()
        };
        // 版圖照流程排，寫站名；程式和測試台寫檔名
        assert_eq!(
            of(&x, "stage-power.gds"),
            named(&[(5, "版面"), (4, "[電源網]"), (3, "簽核")])
        );
        assert_eq!(
            of(&x, "fifo_tb.v"),
            named(&[(0, "fifo.v"), (1, "[fifo_tb.v]")])
        );
        // 只有一個檔的、不是它的檔：不用選
        assert!(x.beside("fifo_tb.vcd").is_empty() && x.beside("netlist.json").is_empty());
        // 元件庫的三種大小：前面一樣的那段不寫；後端沒分的照副檔名
        let c = ex_files(&["sky130_fd_sc_hd__a21o_1.gds", "sky130_fd_sc_hd__a21o_4.gds"]);
        assert_eq!(
            of(&c, "sky130_fd_sc_hd__a21o_4.gds"),
            named(&[(0, "a21o_1.gds"), (1, "[a21o_4.gds]")])
        );
    }

    #[test]
    fn 開著範例時分頁列有檔的每一步() {
        let x: Example = serde_json::from_str(
            r#"{"id":"cpu","files":[{"name":"cpu.v"},{"name":"tb.v"},{"name":"wave.vcd"},{"name":"cpu.gds"},{"name":"LICENSE.txt"}]}"#,
        )
        .unwrap();
        let on = |f| {
            (x.file_steps(f).into_iter())
                .map(|(k, _, on)| (k, on))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            on("wave.vcd"),
            [("rtl", false), ("wave", true), ("layout", false)]
        );
        assert_eq!(
            on("tb.v"),
            [("rtl", true), ("wave", false), ("layout", false)],
            "不是先開的那個檔也算這一步"
        );
        assert_eq!(on("LICENSE.txt"), []);
    }

    #[test]
    fn log_去控制和方向字元_留最後() {
        let s = "ok\u{1b}[31m err\u{202E}gnp.\u{200B}x\u{FEFF}\r\n\tnext";
        assert_eq!(log_text(s), "ok[31m errgnp.x\n\tnext");
        assert_eq!(log_text(&"a".repeat(16_005)).len(), 16_000);
    }
    use serde_json::json;

    fn tree() -> Vec<Module> {
        use crate::wave::SigInfo;
        let sig = |id: usize, name: &str| SigInfo {
            id,
            name: name.into(),
            width: 8,
        };
        vec![
            Module {
                path: "Top".into(),
                signals: vec![sig(0, "clk")],
            },
            Module {
                path: "Top.dut".into(),
                signals: vec![sig(1, "count"), sig(2, "en")],
            },
        ]
    }

    #[test]
    fn 視圖_存了再套回來() {
        let ns = Some(Scale { factor: 1, exp: -9 });
        let t = ViewTime {
            win: (10, 90),
            cursor: Some(20),
            cursor2: None,
            marks: vec![30, 500],
        };
        let v = WaveSave::new(&tree(), ns, &[(1, Radix::Signed), (0, Radix::Hex)], t);
        let j = serde_json::to_value(&v).unwrap();
        assert_eq!(j["unit"], "1ns");
        assert_eq!(
            j["signals"][0],
            json!({"path": "Top.dut.count", "radix": "signed"})
        );
        assert!(j.get("updated_at").is_none());

        // 後端多帶 updated_at、少帶 cursor2
        let mut back = j.clone();
        back["updated_at"] = json!("2026-12-20T07:00:00Z");
        back.as_object_mut().unwrap().remove("cursor2");
        back["signals"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path": "Top.gone", "radix": "bin"}));
        back["signals"].as_array_mut().unwrap().push(json!(3));
        let got: WaveSave = serde_json::from_value(back).unwrap();
        let a = got.apply(&tree(), ns, (0, 100));
        assert_eq!(a.signals, vec![(1, Radix::Signed), (0, Radix::Hex)]);
        assert_eq!(a.missing, 1);
        let time = a.time.unwrap();
        assert_eq!((time.win, time.cursor), ((10, 90), Some(20)));
        assert_eq!(time.marks, vec![30], "檔案外的標記丟掉");

        // 後端不收的路徑略過、null 的 win 收得下、不套時間
        assert!(
            saveable("Top.dut.q[3:0]")
                && saveable("\\bus$x ")
                && !saveable("a/b")
                && !saveable("a\"b")
        );
        let n: WaveSave =
            serde_json::from_value(json!({"v": 1, "unit": "1ns", "win": null})).unwrap();
        assert!(n.apply(&tree(), ns, (0, 100)).time.is_none());

        // 單位不同：只套訊號
        let ps = Some(Scale {
            factor: 10,
            exp: -12,
        });
        assert_eq!(unit_key(ps), "10ps");
        assert!(got.apply(&tree(), ps, (0, 100)).time.is_none());
        // 視窗整段在檔案外：不套時間
        assert!(got.apply(&tree(), ns, (200, 300)).time.is_none());
    }

    #[test]
    fn 視圖_照後端算法截到_65536() {
        use crate::wave::SigInfo;
        // 500 條、路徑約 100 字，書籤 200 個：照後端 json.dumps 預設格式量，不能超過 65536 字
        let m = Module {
            path: format!("Top.{}", "u_core_pipeline_stage.".repeat(4))
                .trim_end_matches('.')
                .into(),
            signals: (0..500)
                .map(|i| SigInfo {
                    id: i,
                    name: format!("sig_{i:03}_{}", "x".repeat(6)),
                    width: 1,
                })
                .collect(),
        };
        let picked: Vec<_> = (0..500).map(|i| (i, Radix::Hex)).collect();
        let t = ViewTime {
            win: (0, 1_000_000),
            cursor: Some(123_456),
            cursor2: Some(654_321),
            marks: (0..200).map(|i| 1_000_000 + i).collect(),
        };
        let ns = Some(Scale { factor: 1, exp: -9 });
        let v = WaveSave::new(&[m], ns, &picked, t);
        let path_len = v.signals[0].path.len();
        assert!((95..=120).contains(&path_len), "路徑 {path_len} 字");
        assert!(v.signals.len() < 500, "要截掉一些");
        // 後端：len(json.dumps(model_dump(), ensure_ascii=False))
        // 緊湊 JSON 字串外的 , 和 : 後面補一個空白，就是 Python 的預設格式
        let (mut py, mut in_str, mut esc) = (String::new(), false, false);
        for c in serde_json::to_string(&v).unwrap().chars() {
            py.push(c);
            match c {
                _ if esc => esc = false,
                '\\' if in_str => esc = true,
                '"' => in_str = !in_str,
                ',' | ':' if !in_str => py.push(' '),
                _ => {}
            }
        }
        assert_eq!(py_len(&v), py.chars().count());
        assert!(py_len(&v) <= 65536);
        // 再多一條就會超過（截得剛好，不是截太多）
        let mut more = v.clone();
        more.signals.push(v.signals[0].clone());
        assert!(py_len(&more) > 65536);
    }

    #[test]
    fn 設計說明_有寫才有_null_吃得下() {
        // 後端 #6136：沒寫的設計 story／look_at 是 null、concepts 是 []
        let d: Designs = serde_json::from_value(json!({"designs": [
            {"name": "counter", "files": [], "sha": "a",
             "story": "像計數器", "look_at": "看 count 每拍加一", "concepts": [{"term": "時脈", "text": "每一拍"}]},
            {"name": "mine", "files": [], "sha": "b", "story": null, "look_at": null, "concepts": []}
        ]}))
        .unwrap();
        let c = &d.designs[0];
        assert_eq!(c.story.as_deref(), Some("像計數器"));
        assert_eq!(c.look_at.as_deref(), Some("看 count 每拍加一"));
        assert_eq!(c.concepts[0].term, "時脈");
        assert!(d.designs[1].story.is_none() && d.designs[1].concepts.is_empty());

        // 說明寫錯：story 是數字、look_at 是陣列、concepts 是字串或 term 不是字串，那一段當沒寫，設計照樣列
        let d: Designs = serde_json::from_value(json!({"designs": [
            {"name": "adder", "sha": "a", "story": 3, "look_at": ["x"], "concepts": "進位"},
            {"name": "dff", "sha": "b", "concepts": [{"term": 1, "text": "x"}, {"term": "正反器", "text": "記住一位元"}]},
            {"name": "counter", "sha": "c", "story": "像計數器"},
            "壞掉的一筆"
        ]}))
        .unwrap();
        let names: Vec<&str> = d.designs.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["adder", "dff", "counter"]);
        let a = &d.designs[0];
        assert!(a.story.is_none() && a.look_at.is_none() && a.concepts.is_empty());
        assert_eq!(d.designs[1].concepts.len(), 1);
        assert_eq!(d.designs[1].concepts[0].term, "正反器");
        assert_eq!(d.designs[2].story.as_deref(), Some("像計數器"));
    }

    #[test]
    fn 比對兩邊() {
        let mut v = json!({
            "id": "a", "flow": "compare", "status": "done",
            "compare": {"ok": false, "left": "SystemC", "right": "Verilog", "unit": "ns",
                "signals": [{"name": "a", "width": 1, "input": true}, {"name": "y", "width": 1, "input": false}],
                "rows": [{"t": 5, "left": ["0", "1"], "right": ["0", "1"], "bad": []},
                         {"t": 15.5, "left": ["1", "0"], "right": ["1", "1"], "bad": [1]}],
                "total": 4, "bad": 1, "unknown": 0, "first_bad": 15.5, "only_left": [], "only_right": ["errors"]}
        });
        let get = |v: &serde_json::Value| -> Compare {
            serde_json::from_value::<Run>(v.clone())
                .unwrap()
                .compare
                .unwrap()
        };
        let c = get(&v);
        assert_eq!(
            c.summary(),
            "兩邊不一樣：4 段有 1 段對不上，從 15.5 ns 的 y 開始"
        );
        assert_eq!(c.head(), ["ns", "a", "y"]);
        assert_eq!(c.cells(&c.rows[0])[0], ("5".into(), false));
        assert_eq!(c.cells(&c.rows[1])[2], ("0≠1".into(), true));
        v["compare"]["ok"] = json!(true);
        // 說一樣、卻有對不上的：照對不上的講
        assert!(get(&v).summary().starts_with("兩邊不一樣"));
        v["compare"]["bad"] = json!(0);
        v["compare"]["unknown"] = json!(2);
        assert_eq!(
            get(&v).summary(),
            "兩邊一樣：4 段裡比得到的都對得上（其中 2 段有訊號還沒有值，沒有值的不算）"
        );
        v["compare"]["total"] = json!(0);
        assert_eq!(get(&v).summary(), "沒有比到任何一段");
        // 索引超出、少給值：不當掉
        let c = Compare {
            signals: vec![CmpSignal::default()],
            ..Default::default()
        };
        let row = CmpRow {
            bad: vec![0, 9],
            ..Default::default()
        };
        assert_eq!(c.cells(&row)[1], ("?≠?".into(), true));
    }

    #[test]
    fn 合成統計() {
        let r: Run = serde_json::from_value(json!({
            "id": "a", "flow": "yosys", "status": "done",
            "synth": {"top": "counter", "cells": 6, "by_type": {"$add": 1, "$adff": 4, "$mux": 1, "sub_m": 0},
                      "wires": 5, "wire_bits": 13, "area": null}
        }))
        .unwrap();
        let s = r.synth.as_ref().unwrap();
        assert_eq!(s.summary(), "頂層 counter：6 個元件、5 條線（13 位元）");
        assert_eq!(s.kinds()[0], ("$adff", "正反器，非同步重置", 4));
        assert_eq!(s.kinds()[1], ("$add", "加法器", 1));
        assert_eq!(s.kinds()[3], ("sub_m", "", 0));
        assert_eq!(r.line(), "Yosys 合成 · 完成");
        assert!(r.wave().is_none());
        // 網表讀不了：null
        let r: Run = serde_json::from_value(json!({"id": "b", "synth": null})).unwrap();
        assert!(r.synth.is_none());
    }

    // 後端 PR #6192 測試裡的形狀
    #[test]
    fn rtl_從波形路徑找到宣告和驅動() {
        let d: Design = serde_json::from_value(json!({"name": "counter", "files": [], "sha": "a1", "rtl": {
            "sha": "a1", "top": "Top", "error": null, "modules": [
                {"name": "counter", "file": "c.v", "line": 2, "instances": [], "signals": [
                    {"name": "count", "kind": "output", "width": 4, "file": "c.v", "line": 3,
                     "drivers": [{"file": "c.v", "line": 7}, {"file": "c.v", "line": 8}]},
                    {"name": "up", "kind": "wire", "width": 1, "file": "c.v", "line": 5, "drivers": []}]},
                {"name": "Top", "file": "tb.v", "line": 1, "signals": [
                    {"name": "clk", "kind": "reg", "width": 1, "file": "tb.v", "line": 2, "drivers": [{"file": "tb.v", "line": 5}]}],
                 "instances": [{"name": "dut", "module": "counter", "file": "tb.v", "line": 4}]},
                7]}
        }))
        .unwrap();
        let rtl = d.rtl.as_ref().unwrap();
        assert_eq!(rtl.modules.len(), 2, "壞掉的一筆略過");
        let c = rtl.locate("Top.dut.count").unwrap();
        assert_eq!((c.file.as_str(), c.line, c.drivers.len()), ("c.v", 3, 2));
        assert_eq!(rtl.locate("Top.dut.count[3:0]").unwrap().line, 3);
        assert_eq!(
            rtl.locate("Top.clk").unwrap().drivers[0],
            SrcAt {
                file: "tb.v".into(),
                line: 5
            }
        );
        assert!(rtl.locate("Top.nope.count").is_none());
        assert!(rtl.locate("Top.dut.gone").is_none());
        // 波形最上層名字不在 modules 裡：從 eda.json 的 top 開始
        assert_eq!(rtl.locate("tb.dut.up").unwrap().line, 5);
        // 沒帶 rtl（舊後端）：None
        let d: Design = serde_json::from_value(json!({"name": "x"})).unwrap();
        assert!(d.rtl.is_none());
    }

    // 後端給的回應形狀；多的欄位（size、design_sha）不壞，少的照預設
    #[test]
    fn 解析設計和_runs() {
        let d: Designs = serde_json::from_value(json!({
            "designs": [
                {"name": "alu", "files": [{"path": "alu.v", "size": 10}, {"path": "tb.v", "size": 20}],
                 "sha": "ab", "seen_at": "2026-12-19T07:30:00+00:00"},
                {"name": "bare"}
            ],
            "worker": {"online": false, "busy": false, "reason": ""}
        }))
        .unwrap();
        assert_eq!(d.designs[0].info(), "2 個檔");
        assert_eq!(d.designs[1].info(), "0 個檔");
        assert_eq!(d.worker.text(), "模擬機離線（送了會排隊，等它上線）");

        let r: Runs = serde_json::from_value(json!({
            "runs": [{"id": "0f8e2c1a-ab12", "design": "alu", "flow": "icarus", "status": "done",
                      "created_at": "2026-12-19T07:30:00.123+00:00", "started_at": null, "finished_at": null,
                      "exit_code": 0, "artifacts": [{"name": "wave.vcd", "size": 3, "sha256": "x"}], "extra": 1}],
            "worker": {"online": true, "busy": true, "reason": "跑 alu"}
        }))
        .unwrap();
        let run = &r.runs[0];
        assert_eq!(run.line(), "Icarus · 完成 · 12/19 15:30");
        assert_eq!(run.title(), "alu · Icarus · 12/19 15:30");
        assert_eq!(run.wave(), Some("wave.vcd"));
        assert!(!run.active() && !run.broken());
        assert_eq!(r.worker.text(), "模擬機忙：跑 alu");
    }

    // mutation：queued 不算 active → 不輪詢；fst 不優先 → 拿大的 vcd；沒完成也給波形 → 拿到半份
    #[test]
    fn 狀態字_輪詢_波形() {
        let run = |status: &str, arts: &[&str]| Run {
            status: status.into(),
            flow: "verilator".into(),
            artifacts: (arts.iter())
                .map(|n| Artifact {
                    name: (*n).into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let words: Vec<_> = [
            "queued",
            "running",
            "done",
            "failed",
            "timeout",
            "cancelled",
            "new",
        ]
        .iter()
        .map(|s| run(s, &[]).status_text().to_owned())
        .collect();
        assert_eq!(
            words,
            ["排隊中", "執行中", "完成", "失敗", "逾時", "已取消", "new"]
        );
        assert!(run("queued", &[]).active() && run("running", &[]).active());
        assert!(!run("cancelled", &[]).active());
        assert!(run("failed", &[]).broken() && run("timeout", &[]).broken());
        assert_eq!(run("queued", &[]).line(), "Verilator · 排隊中");
        // 沒跑成才帶 exit（127＝容器裡找不到指令，看得到才好問）；完成的 exit 0 不寫
        let failed = Run {
            exit_code: Some(127),
            ..run("failed", &[])
        };
        assert_eq!(failed.line(), "Verilator · 失敗 · exit 127");
        let ok = Run {
            exit_code: Some(0),
            ..run("done", &[])
        };
        assert_eq!(ok.line(), "Verilator · 完成");
        let both = ["wave.vcd", "wave.fst", "run.log"];
        assert_eq!(run("done", &both).wave(), Some("wave.fst"));
        assert_eq!(run("running", &both).wave(), None);
        assert_eq!(run("done", &["run.log"]).wave(), None);
    }

    fn ex(id: &str, level: &str, set: &str) -> Example {
        Example {
            id: id.into(),
            title: id.into(),
            level: level.into(),
            source_set: set.into(),
            ..Default::default()
        }
    }

    // mutation：個數套了自己那一項（選了來源後別的來源變 0）、q 沒比標籤或名詞、切頁從 0 起 → 紅
    #[test]
    fn 範例清單_舊後端在本機篩() {
        let mut nand = ex("nand", "入門", "");
        nand.tags = vec!["CMOS".into()];
        let mut tt = ex("tt_alu", "進階", "tinytapeout");
        tt.concepts = vec![Concept {
            term: "ALU".into(),
            text: "算術".into(),
        }];
        let all = Examples {
            examples: vec![nand, ex("inv", "入門", ""), tt, ex("odd", "", "")],
            levels: vec!["入門".into(), "基礎".into(), "進階".into()],
        };
        let q = |q: &str, level: Option<&str>, source: Option<&str>| ExQuery {
            q: q.into(),
            level: level.map(Into::into),
            source: source.map(Into::into),
            wave: false,
        };
        fn ids(p: &ExPage) -> Vec<&str> {
            p.examples.iter().map(|x| x.id.as_str()).collect()
        }
        let p = local_page(all.clone(), &q("", None, None), 0, 50);
        assert_eq!(p.total, Some(4));
        assert_eq!(p.levels, ["入門", "基礎", "進階", "其他"]);
        assert_eq!(ids(&p), ["nand", "inv", "tt_alu", "odd"]);
        // 選了一個來源：各級個數照它篩，各來源集個數不套來源
        let p = local_page(all.clone(), &q("", None, Some("tinytapeout")), 0, 50);
        assert_eq!(ids(&p), ["tt_alu"]);
        assert_eq!(p.counts.level.get("入門"), None);
        assert_eq!(p.counts.level["進階"], 1);
        assert_eq!(p.counts.source["builtin"], 3);
        assert_eq!(p.counts.source["tinytapeout"], 1);
        // 選了一級：各來源集照它篩，各級不套難度
        let p = local_page(all.clone(), &q("", Some("入門"), None), 1, 50);
        assert_eq!(ids(&p), ["inv"]);
        assert_eq!(p.total, Some(2));
        assert_eq!(p.counts.level["進階"], 1);
        assert_eq!(p.counts.source.get("tinytapeout"), None);
        // 搜標籤、名詞，不分大小寫
        assert_eq!(
            ids(&local_page(all.clone(), &q(" cmos ", None, None), 0, 9)),
            ["nand"]
        );
        assert_eq!(
            ids(&local_page(all, &q("alu", None, None), 0, 9)),
            ["tt_alu"]
        );
    }

    fn page(levels: &[(&str, usize)], sources: &[(&str, usize)], items: Vec<Example>) -> ExPage {
        ExPage {
            examples: items,
            levels: levels.iter().map(|(l, _)| (*l).into()).collect(),
            total: Some(levels.iter().map(|(_, n)| n).sum()),
            counts: ExCounts {
                level: levels.iter().map(|(l, n)| ((*l).into(), *n)).collect(),
                source: sources.iter().map(|(s, n)| ((*s).into(), *n)).collect(),
                wave: 0,
            },
            path: None,
        }
    }

    // mutation：不照波形篩、波形個數套了自己那一項或沒套難度來源、完整的不看檔 → 紅
    #[test]
    fn 範例清單_舊後端只看有波形的() {
        let waved = |id: &str, level: &str, set: &str| {
            let mut x = ex(id, level, set);
            x.steps.insert(
                "wave".into(),
                StepInfo {
                    state: "ok".into(),
                    ..Default::default()
                },
            );
            x
        };
        let mut skip = ex("skip", "入門", "");
        skip.steps.insert(
            "wave".into(),
            StepInfo {
                state: "skip".into(),
                ..Default::default()
            },
        );
        // 舊後端回整包、帶檔：照副檔名
        let mut full = ex("full", "進階", "");
        full.files = vec![ExampleFile {
            name: "full.vcd".into(),
            ..Default::default()
        }];
        assert!(full.has_wave() && !skip.has_wave() && !ex("x", "", "").has_wave());
        let all = Examples {
            examples: vec![
                waved("nand", "入門", ""),
                skip,
                waved("tt", "進階", "tinytapeout"),
                full,
                ex("inv", "進階", ""),
            ],
            levels: vec!["入門".into(), "進階".into()],
        };
        let ids = |p: &ExPage| p.examples.iter().map(|x| x.id.clone()).collect::<Vec<_>>();
        let qr = |level: Option<&str>, source: Option<&str>, wave| ExQuery {
            level: level.map(Into::into),
            source: source.map(Into::into),
            wave,
            ..Default::default()
        };
        // 沒開：照樣全列，旁邊的個數照算
        let p = local_page(all.clone(), &qr(None, None, false), 0, 50);
        assert_eq!((p.total, p.counts.wave), (Some(5), 3));
        let p = local_page(all.clone(), &qr(None, None, true), 0, 50);
        assert_eq!(ids(&p), ["nand", "tt", "full"]);
        assert_eq!((p.total, p.counts.wave), (Some(3), 3));
        assert_eq!(p.counts.level["入門"], 1);
        assert_eq!(p.counts.level["進階"], 2);
        assert_eq!(p.counts.source["builtin"], 2);
        // 波形個數照難度、來源篩
        let p = local_page(all.clone(), &qr(Some("進階"), None, true), 0, 50);
        assert_eq!(
            (ids(&p), p.counts.wave),
            (vec!["tt".into(), "full".into()], 2)
        );
        let p = local_page(all, &qr(None, Some("builtin"), false), 0, 50);
        assert_eq!((p.total, p.counts.wave), (Some(4), 2));
    }

    #[test]
    fn 範例清單_波形個數舊回應沒有是零() {
        let p: ExPage =
            serde_json::from_str(r#"{"examples":[],"total":3,"counts":{"level":{"入門":3}}}"#)
                .unwrap();
        assert_eq!(p.counts.wave, 0);
        let p: ExPage = serde_json::from_str(
            r#"{"examples":[{"id":"a","steps":{"wave":{"state":"ok"}}},{"id":"b"}],"total":2,"counts":{"wave":1}}"#,
        )
        .unwrap();
        assert_eq!(p.counts.wave, 1);
        assert!(p.examples[0].has_wave() && !p.examples[1].has_wave());
    }

    // mutation：開了不重拿、沒帶進篩選、波形個數沒記、開著還放路線或上次存的 → 紅
    #[test]
    fn 範例清單_只看有波形的() {
        let mut b = ExBrowse::default();
        assert!(b.set("", None));
        let mut p = page(&[("入門", 3)], &[("builtin", 3)], vec![]);
        p.counts.wave = 2;
        p.path = Some(vec![ex("p1", "", "")]);
        b.got_head(b.gen, p);
        assert_eq!((b.waves, b.route().len()), (2, 1));
        assert!(!b.head().wave);
        let gen = b.gen;
        assert!(b.set_wave(true));
        assert!(b.gen > gen && b.sections.is_none());
        assert!(!b.set_wave(true));
        assert!(b.head().wave && b.page_query("入門").0.wave);
        assert!(b.route().is_empty());
        assert!(!b.put_last(ExBrowse::default()));
        assert!(b.set_wave(false));
        assert!(!b.head().wave);
    }

    // mutation：搜尋時還放路線、有路線還自動打開一級、沒拿成就把手上的路線清掉 → 紅
    #[test]
    fn 範例清單_照順序學放最前面() {
        let step = |no| Example {
            id: format!("p{no}"),
            path: Some(PathStep {
                no,
                goal: "會數數".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let head = |path| ExPage {
            path,
            ..page(&[("入門", 84), ("基礎", 5)], &[("builtin", 89)], vec![])
        };
        let mut b = ExBrowse::default();
        assert!(b.set("", None));
        assert!(b
            .got_head(b.gen, head(Some(vec![step(1), step(2)])))
            .is_empty());
        assert_eq!(b.route().len(), 2);
        assert_eq!(b.total(), 89);
        assert_eq!(b.find("p2").unwrap().path.as_ref().unwrap().no, 2);
        // 搜尋、挑來源：只看結果
        assert!(b.set("alu", None));
        assert!(b.route().is_empty());
        assert_eq!(b.got_head(b.gen, head(None)), ["入門", "基礎"]);
        assert!(b.set("", Some("builtin".into())));
        assert!(b.route().is_empty());
        assert_eq!(b.got_head(b.gen, head(None)), ["入門"]);
        // 回來：這次沒拿成，手上的留著
        assert!(b.set("", None));
        assert!(b.got_head(b.gen, head(None)).is_empty());
        assert_eq!(b.route().len(), 2);
    }

    // mutation：兩條混在一起、另一條的動手題擋住「做完幾個」、挑的那條沒課還停在空的、認不得的 track 整個範例不見 → 紅
    #[test]
    fn 從原理推_一頁() {
        let e: Example = serde_json::from_value(serde_json::json!({
            "derive": {
                "title": "漣波", "from": "電荷守恆", "md": "### 從哪裡開始\n\n$$Q = CV$$\n",
                "checks": [{"key": "ripple_v"}],
                "wiki": [{"slug": "硬體/整流 電路", "anchor": "濾波器", "title": "濾波器"}, {"slug": ""}, {"slug": "a/b"}],
                "sources": [
                    {"title": "尼曼 [4 版]", "page": "式 2.9", "url": null, "license": null},
                    {"title": "Kuphaldt", "url": "https://ibiblio.org/kuphaldt", "license": "CC BY 4.0"},
                    {"title": "壞的", "url": "javascript:1"},
                ],
            }
        }))
        .unwrap();
        assert_eq!(e.leaves(), [Leaf::Derive]);
        let (title, md) = e.leaf(Leaf::Derive).unwrap();
        assert_eq!(title, "漣波");
        assert_eq!(
            md,
            "### 從哪裡開始\n\n$$Q = CV$$\n\n### 再往下\n\n- [濾波器](<wiki:硬體/整流 電路#濾波器>)\n- [b](<wiki:a/b>)\n\n\
             ### 來源\n\n- 尼曼 \\[4 版\\]，式 2.9\n- [Kuphaldt](<https://ibiblio.org/kuphaldt>)，CC BY 4.0\n- 壞的"
        );
        assert_eq!(
            Deep::of_link("wiki:硬體/整流 電路#濾波器"),
            Some(("硬體/整流 電路", Some("濾波器")))
        );
        assert_eq!(Deep::of_link("wiki:a/b"), Some(("a/b", None)));
        assert_eq!(Deep::of_link("https://a"), None);
        // 沒有內容、整個壞掉的：當沒有，不拖累這一課
        for bad in [
            serde_json::json!({"md": " "}),
            serde_json::json!(3),
            serde_json::Value::Null,
        ] {
            let e: Example = serde_json::from_value(serde_json::json!({ "derive": bad })).unwrap();
            assert!(e.leaves().is_empty());
        }
    }

    #[test]
    fn 實際接_一頁() {
        let e: Example = serde_json::from_value(serde_json::json!({"hookup": [
            {"title": "二極體怎麼選", "text": "看 *三個* 數字。", "source": "https://www.a.b/c.pdf"},
            {"title": "空的", "text": " "}, 3,
            {"title": "安全", "text": "只碰二次側。", "source": null},
        ]}))
        .unwrap();
        assert_eq!(e.leaves(), [Leaf::Hookup]);
        assert_eq!(
            e.leaf(Leaf::Hookup).unwrap().1,
            "### 二極體怎麼選\n\n看 \\*三個\\* 數字。\n\n[出處：a.b](<https://www.a.b/c.pdf>)\n\n### 安全\n\n只碰二次側。"
        );
    }

    #[test]
    fn 範例清單_兩條路線() {
        let list = |s: &str| serde_json::from_str::<Examples>(s).unwrap().examples;
        let head = |path| ExPage {
            path: Some(path),
            ..page(&[("入門", 4)], &[("builtin", 4)], vec![])
        };
        let ids = |b: &ExBrowse| b.route().iter().map(|x| x.id.clone()).collect::<Vec<_>>();
        let l = list(
            r#"{"examples":[
            {"id":"rect","path":{"no":1,"track":"circuit"},"deep":{"slug":"硬體-電子/整流電路","anchor":"lv","title":""}},
            {"id":"d1","path":{"no":1}},
            {"id":"rc","path":{"no":2,"track":"circuit"},"deep":{"slug":""}},
            {"id":"d2","path":{"no":2,"track":"還沒有的"}}]}"#,
        );
        assert_eq!(l.len(), 4);
        assert_eq!(l[0].deep().unwrap().say(), "講深一點：整流電路");
        assert!(l[2].deep().is_none());
        let mut b = ExBrowse::default();
        assert!(b.set("", None));
        b.got_head(b.gen, head(l.clone()));
        assert_eq!(
            (b.track(), ids(&b)),
            (Track::Digital, vec!["d1".into(), "d2".into()])
        );
        assert_eq!(b.tracks(), [(Track::Digital, 2), (Track::Circuit, 2)]);
        // 只算自己那條的動手題
        let labs = PathLabs {
            total: 3,
            right: 3,
            again: vec![],
        };
        b.got_labs(["rect", "rc"].map(|k| (k.to_owned(), labs.clone())).into());
        assert_eq!(b.route_title(), "照順序學");
        assert!(b.set_track(Track::Circuit));
        assert!(!b.set_track(Track::Circuit));
        assert_eq!(ids(&b), ["rect", "rc"]);
        assert_eq!(b.route_title(), "照順序學 · 做完 2／2");
        // 換到另一條，兩條的都還找得到（連結、Natasha 用）
        assert!(b.find("d1").is_some());
        // 重新整理留在同一條；放上次存的也是
        b.renew();
        b.got_head(b.gen, head(l.clone()));
        assert_eq!(b.track(), Track::Circuit);
        let last = b.clone();
        b.reset();
        assert!(b.put_last(ExBrowse {
            track: Track::Digital,
            ..last
        }));
        assert_eq!(b.track(), Track::Circuit);
        // 搜尋時不畫切換；那條沒課了就看另一條，也不用切換
        assert!(b.set("alu", None));
        assert!(b.tracks().is_empty());
        assert!(b.set("", None));
        b.got_head(b.gen, head(l[1..2].to_vec()));
        assert_eq!((b.track(), ids(&b)), (Track::Digital, vec!["d1".into()]));
        assert!(b.tracks().is_empty());
    }

    // mutation：缺一個也算「做完幾個」、下一個挑到做完的、搜尋時還寫、換成上次存的就把進度弄丟 → 紅
    #[test]
    fn 範例清單_照順序學做到哪() {
        let step = |no| Example {
            id: format!("p{no}"),
            path: Some(PathStep {
                no,
                ..Default::default()
            }),
            ..Default::default()
        };
        let labs = |l: &[(usize, usize, usize)]| {
            (l.iter().enumerate())
                .map(|(i, &(right, total, again))| {
                    let l = PathLabs {
                        total,
                        right,
                        again: vec!["q1".into(); again],
                    };
                    (format!("p{}", i + 1), l)
                })
                .collect::<HashMap<_, _>>()
        };
        let head = || ExPage {
            path: Some(vec![step(1), step(2), step(3)]),
            ..page(&[("入門", 3)], &[("builtin", 3)], vec![])
        };
        let mut b = ExBrowse::default();
        assert!(b.set("", None));
        b.got_head(b.gen, head());
        // 還沒拿到、有一個沒有題：只寫自己的
        assert_eq!((b.route_title().as_str(), b.next_up()), ("照順序學", None));
        b.got_labs(labs(&[(3, 3, 0), (1, 3, 0), (0, 0, 0)]));
        assert_eq!((b.route_title().as_str(), b.next_up()), ("照順序學", None));
        assert_eq!(b.labs("p2").unwrap().say(), "做對 1／3");
        assert!(b.labs("p3").is_none());

        b.got_labs(labs(&[(0, 3, 0), (0, 3, 0), (0, 3, 0)]));
        assert_eq!(b.route_title(), "照順序學 · 做完 0／3");
        assert_eq!(b.next_up(), Some(("p1", "從這裡開始")));
        assert_eq!(b.labs("p1").unwrap().say(), "動手題 3 題");
        // 跳著做：做完的算，下一個還是最前面沒做完的
        b.got_labs(labs(&[(3, 3, 1), (2, 3, 0), (3, 3, 0)]));
        assert_eq!(b.route_title(), "照順序學 · 做完 2／3");
        assert_eq!(b.next_up(), Some(("p2", "接著學")));
        let l = b.labs("p1").unwrap();
        assert_eq!(
            (l.say(), l.say_again().unwrap()),
            ("3 題都對了".into(), "今天再考 1 題".into())
        );
        b.got_labs(labs(&[(3, 3, 0), (3, 3, 0), (3, 3, 0)]));
        assert_eq!(b.next_up(), None);
        // 重新整理、換成新清單都留著；搜尋時不寫
        b.renew();
        b.got_head(b.gen, head());
        assert_eq!(b.route_title(), "照順序學 · 做完 3／3");
        let last = b.clone();
        b.reset();
        assert!(b.put_last(ExBrowse {
            labs: HashMap::new(),
            ..last
        }));
        assert_eq!(b.route_title(), "照順序學 · 做完 3／3");
        assert!(b.set("alu", None));
        assert_eq!((b.route_title().as_str(), b.next_up()), ("照順序學", None));
    }

    // mutation：舊的 gen 沒丟、offset 對不上照樣接、拿到 0 個還一直說有更多、搜尋時沒全打開 → 紅
    #[test]
    fn 範例清單_分段和再載入() {
        let mut b = ExBrowse::default();
        assert!(b.set("", None));
        let g = b.gen;
        let head = page(
            &[("入門", 0), ("基礎", 120), ("進階", 3)],
            &[("builtin", 9), ("tinytapeout", 114)],
            vec![],
        );
        // 第一次：打開第一個有範例的
        assert_eq!(b.got_head(g, head.clone()), ["基礎"]);
        assert_eq!(b.sources[0], ("tinytapeout".to_owned(), 114));
        assert_eq!(b.total(), 123);
        assert_eq!(b.page_query("基礎"), (b.query(Some("基礎")), 0));
        // 在拿第一頁時不能再按再載入
        assert_eq!(b.next("基礎"), None);
        let items = |n: usize, from: usize| {
            (from..from + n)
                .map(|i| ex(&format!("x{i}"), "基礎", ""))
                .collect()
        };
        b.got_page(
            g,
            "基礎",
            0,
            Some(ExPage {
                examples: items(50, 0),
                total: Some(120),
                ..Default::default()
            }),
        );
        let s = |b: &ExBrowse, l: &str| {
            b.sections
                .as_ref()
                .unwrap()
                .iter()
                .find(|s| s.level == l)
                .unwrap()
                .clone()
        };
        assert_eq!((s(&b, "基礎").items.len(), s(&b, "基礎").more()), (50, 70));
        assert_eq!(b.next("基礎").map(|(_, o)| o), Some(50));
        // 同一頁回來兩次：第二次 offset 對不上，丟掉
        b.got_page(
            g,
            "基礎",
            50,
            Some(ExPage {
                examples: items(50, 50),
                total: Some(120),
                ..Default::default()
            }),
        );
        b.got_page(
            g,
            "基礎",
            50,
            Some(ExPage {
                examples: items(50, 50),
                total: Some(120),
                ..Default::default()
            }),
        );
        assert_eq!(s(&b, "基礎").items.len(), 100);
        assert!(b.find("x99").is_some());
        // 說還有、卻拿到 0 個：當作沒有了
        assert!(b.next("基礎").is_some());
        b.got_page(
            g,
            "基礎",
            100,
            Some(ExPage {
                total: Some(120),
                ..Default::default()
            }),
        );
        assert_eq!(s(&b, "基礎").more(), 0);
        assert_eq!(b.next("基礎"), None);
        // 出錯：放掉在拿，可以再按
        assert!(b.toggle("進階"));
        b.got_page(g, "進階", 0, None);
        assert!(!s(&b, "進階").loading && s(&b, "進階").open);
        // 換搜尋：舊的晚回來丟掉；有結果的全打開
        assert!(b.set("alu", None));
        b.got_head(g, head.clone());
        assert!(b.sections.is_none());
        let g2 = b.gen;
        assert_eq!(b.got_head(g2, head.clone()), ["基礎", "進階"]);
        // 清掉搜尋：回到按過的那幾段（基礎、進階）
        let g3 = b.gen;
        b.set("", Some("tinytapeout".into()));
        assert_ne!(b.gen, g3);
        let g4 = b.gen;
        assert_eq!(b.got_head(g4, head.clone()), ["基礎", "進階"]);
        // 換篩選前發的那頁晚回來：段已經重建、offset 也是 0，還是要丟（看 gen）
        b.got_page(
            g3,
            "基礎",
            0,
            Some(ExPage {
                examples: items(50, 0),
                total: Some(120),
                ..Default::default()
            }),
        );
        assert!(s(&b, "基礎").items.is_empty() && s(&b, "基礎").loading);
    }

    // mutation：新的個數一到就清空（畫面閃）、上次的跟新的接在一起、上次的當成拿過不再拿 → 紅
    #[test]
    fn 範例清單_上次的留著_第一頁到了整段換() {
        let head = |n| page(&[("基礎", n), ("進階", 2)], &[("builtin", n + 2)], vec![]);
        let items = |l: &str, name: &str, n: usize| ExPage {
            examples: (0..n).map(|i| ex(&format!("{name}{i}"), l, "")).collect(),
            total: Some(n),
            ..Default::default()
        };
        let mut b = ExBrowse::default();
        b.got_head(0, head(3));
        b.got_page(0, "基礎", 0, Some(items("基礎", "old", 3)));
        assert!(b.toggle("進階"));
        b.got_page(0, "進階", 0, Some(items("進階", "p", 2)));
        assert!(!b.toggle("進階"));
        b.renew();
        assert!(b.find("old2").is_some());
        assert_eq!(b.got_head(1, head(4)), ["基礎"]);
        assert!(b.find("old2").is_some() && b.find("p1").is_some());
        assert_eq!(b.page_query("基礎").1, 0);
        // 沒拿成：上次的還在，按「再載入」從頭拿
        b.got_page(1, "基礎", 0, None);
        assert!(b.find("old2").is_some());
        assert_eq!(b.next("基礎").map(|(_, o)| o), Some(0));
        b.got_page(1, "基礎", 0, Some(items("基礎", "new", 4)));
        let ids: Vec<&str> = b.sections.as_ref().unwrap()[0]
            .items
            .iter()
            .map(|x| x.id.as_str())
            .collect();
        assert_eq!(ids, ["new0", "new1", "new2", "new3"]);
        assert_eq!(b.next("基礎"), None);
        // 收著的那級打開時才換
        assert!(b.toggle("進階"));
        b.got_page(1, "進階", 0, Some(items("進階", "q", 2)));
        assert!(b.find("p1").is_none() && b.find("q1").is_some());
    }

    // mutation：搜尋時不全打開（照沒搜尋時只開第一段）→ 紅
    #[test]
    fn 範例清單_搜尋時有結果的段全打開() {
        let head = page(
            &[("入門", 0), ("基礎", 5), ("進階", 2)],
            &[("builtin", 7)],
            vec![],
        );
        let mut b = ExBrowse::default();
        b.set("", None);
        assert_eq!(b.got_head(b.gen, head.clone()), ["基礎"]);
        let mut b = ExBrowse::default();
        b.set("adder", None);
        assert_eq!(b.got_head(b.gen, head), ["基礎", "進階"]);
    }

    // mutation：檔名放過 /、\、.. → 寫到資料夾外面；. 開頭放過 → 寫出隱藏檔
    #[test]
    fn 範例_解析和檔名() {
        let v: Examples = serde_json::from_value(json!({"examples": [
            {"id": "adder", "title": "加法器", "level": "入門", "concepts": [{"term": "進位", "text": "滿十進一"}],
             "files": [{"name": "adder.vcd", "kind": "vcd", "url": "https://evil/x", "sha256": "ab", "new": 1}],
             "open": "adder.vcd", "design": "adder"},
            {"id": "gate"}
        ]}))
        .unwrap();
        assert_eq!(v.examples[0].design.as_deref(), Some("adder"));
        assert_eq!(v.examples[0].concepts[0].term, "進位");
        assert_eq!(v.examples[1].design, None);
        // 分組：照後端的順序；沒給順序照先出現的；不認得、沒標的放最後
        let ids = |levels: serde_json::Value| {
            let v: Examples = serde_json::from_value(json!({"levels": levels, "examples": [
                {"id": "a", "level": "進階"}, {"id": "b"}, {"id": "c", "level": "入門"}, {"id": "d", "level": "進階"}
            ]}))
            .unwrap();
            let g = v.grouped();
            g.iter()
                .map(|x| format!("{}{}", x.id, x.level))
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(ids(json!(["入門", "進階"])), "c入門 a進階 d進階 b其他");
        assert_eq!(ids(json!([])), "a進階 d進階 c入門 b其他");
        assert_eq!(ids(json!(["入門"])), "c入門 a其他 b其他 d其他");
        for ok in [
            "adder.vcd",
            "inv_1.sym",
            "COPYING",
            "a..b",
            "console.v",
            "com0.v",
            "com10",
            "nul_gate.v",
        ] {
            assert!(safe_name(ok), "{ok}");
        }
        for bad in [
            "",
            ".",
            "..",
            "../x",
            "a/b",
            "a\\b",
            ".hidden",
            "a b",
            "a:b",
            "é.vcd",
            "a.",
            "CON",
            "nul.vcd",
            "Com1.sym",
            "lpt9",
            "aux.tar.gz",
        ] {
            assert!(!safe_name(bad), "{bad}");
        }
    }

    #[test]
    fn 錯誤說人話() {
        assert_eq!(
            error_text(&ApiError::Http(429)),
            "排隊已滿（最多 5 個），等前面的跑完"
        );
        assert_eq!(error_text(&ApiError::Http(409)), "這筆已經結束了");
        for e in [ApiError::Unauthorized, ApiError::Http(403)] {
            assert!(error_text(&e).starts_with("模擬要用 Nook 登入"), "{e:?}");
        }
        assert_eq!(error_text(&ApiError::Http(500)), "伺服器回 HTTP 500");
    }

    // mutation：不核白名單 → 名字拼出別的路徑；不核 sha 格式 → 空字串的 sha 讓任何內容都過
    #[test]
    fn 下載前先擋_不發請求() {
        // 9 號埠沒人聽：有發請求就會是「下載失敗」
        let c = Client::new("http://127.0.0.1:9", Some(crate::api::Token("k".into()))).unwrap();
        let dir = std::env::temp_dir().join(format!("nook-eda-pre-{}", std::process::id()));
        let sha = "a".repeat(64);
        let art = |name: &str, sha: &str| Artifact {
            name: name.into(),
            size: 1,
            sha256: sha.into(),
        };
        let run = |id: &str, a: Artifact| Run {
            id: id.into(),
            status: "done".into(),
            artifacts: vec![a],
            ..Default::default()
        };
        let e = c.eda_artifact(&run("r1", art("../x", &sha)), "../x", &dir);
        assert_eq!(e.unwrap_err(), "這筆沒有 ../x");
        let e = c.eda_artifact(&run("r1", art("wave.fst", "")), "wave.fst", &dir);
        assert_eq!(e.unwrap_err(), "wave.fst 的 sha256 不對");
        let e = c.eda_artifact(&run("../r1", art("wave.fst", &sha)), "wave.fst", &dir);
        assert_eq!(e.unwrap_err(), "伺服器回 HTTP 400");
        assert!(c.eda_start("alu", "rm -rf").is_err());
        // 詳情的 id 拼進網址：帶 /、?、.. 的不發請求（發了會是連不上，不是 400）
        for id in ["../x", "a/b", "a?b=1", ""] {
            let e = c.eda_example_detail(id).unwrap_err();
            assert!(matches!(e, ApiError::Http(400)), "{id}: {e:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // mutation：reset 時接在後面 → 重複一份；沒給 log_len 當增量 → 舊後端每次整份又接一次
    #[test]
    fn 主控台_增量接上_reset_整份換() {
        let run = |tail: &str, len: Option<usize>, reset: bool| Run {
            log_tail: Some(tail.into()),
            log_len: len,
            log_reset: reset,
            ..Default::default()
        };
        let mut l = LiveLog::default();
        assert_eq!(l.since(), 0);
        l.apply(&run("line1\n", Some(6), false));
        l.apply(&run("第二行\u{202E}\n", Some(10), false));
        assert_eq!((l.text.as_str(), l.since()), ("line1\n第二行\n", 10));
        l.apply(&run("…tail\n", Some(6), true));
        assert_eq!((l.text.as_str(), l.since()), ("…tail\n", 6));
        l.apply(&run("whole\n", None, false));
        assert_eq!((l.text.as_str(), l.since()), ("whole\n", 6));
        l.apply(&run(
            &"x".repeat(LiveLog::KEEP + 5),
            Some(LiveLog::KEEP + 11),
            false,
        ));
        assert_eq!(l.text.chars().count(), LiveLog::KEEP);
        assert_eq!(l.since(), LiveLog::KEEP + 11);
    }

    // mutation：不看邊界 → xa.v 算成 a.v；短的先比 → rtl/a.v 算成 a.v；檔名重複也跳 → 跳錯檔
    #[test]
    fn log_一行找原始碼() {
        let f = |p: &str| DesignFile {
            path: p.into(),
            ..Default::default()
        };
        let files = [
            f("a.v"),
            f("rtl/a.v"),
            f("tb/top_tb.sv"),
            f("lib/x.v"),
            f("lib2/x.v"),
        ];
        assert_eq!(log_ref("rtl/a.v:12: syntax error", &files), Some((1, 12)));
        assert_eq!(
            log_ref("%Error: a.v:3:5: Unsupported", &files),
            Some((0, 3))
        );
        assert_eq!(
            log_ref("/work/abc/rtl/a.v:7: warning", &files),
            Some((1, 7))
        );
        assert_eq!(
            log_ref("%Warning-WIDTH: top_tb.sv:40:9: …", &files),
            Some((2, 40))
        );
        assert_eq!(log_ref("xa.v:3: nope", &files), None);
        assert_eq!(log_ref("rtl/a.v:0: nope", &files), None);
        assert_eq!(log_ref("rtl/a.v: no line", &files), None);
        assert_eq!(log_ref("x.v:9: 兩個 x.v，不知道哪個", &files), None);
        assert_eq!(log_ref("lib2/x.v:9: ok", &files), Some((4, 9)));
        assert_eq!(log_ref("VCD info: dumpfile wave.vcd opened", &files), None);
        // 路徑以 / 結尾：檔名是空的，不能拿去比任何「:數字」
        let dir = [f("rtl/"), f("a.v")];
        assert_eq!(log_ref("at time :12 done", &dir), None);
        assert_eq!(log_ref("a.v:4: ok", &dir), Some((1, 4)));
    }

    // mutation：用後端的路徑當檔名 → ../ 寫到資料夾外；副檔名照收 → .gds 被當版圖開
    #[test]
    fn 原始碼存快取_檔名自己取() {
        let dir = std::env::temp_dir().join(format!("nook-src-{}", std::process::id()));
        let f = |p: &str, t: Option<&str>| DesignFile {
            path: p.into(),
            text: t.map(Into::into),
            ..Default::default()
        };
        let p = src_cache(&dir, "counter", &f("../../evil.SV", Some("module m;"))).unwrap();
        assert!(p.starts_with(dir.join("src").join("counter")));
        assert_eq!(p.extension().unwrap(), "sv");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "module m;");
        let g = src_cache(&dir, "counter", &f("x.gds", Some("t"))).unwrap();
        assert_eq!(g.extension().unwrap(), "txt");
        assert_ne!(p, g);
        assert!(src_cache(&dir, "../x", &f("a.v", Some("t"))).is_err());
        assert!(src_cache(&dir, "counter", &f("big.v", None)).is_err());
        let d: Design = serde_json::from_value(
            json!({"name": "c", "files": [{"path": "a.v", "size": 3, "text": "m;"}]}),
        )
        .unwrap();
        assert_eq!(d.files[0].text.as_deref(), Some("m;"));
        // 設計裡只剩 x.gds：evil.SV 的快取清掉，x.gds 的留著；設計名不對不動
        // ../outside 會指到 src 外面的 dir/outside：設計名擋下，那裡的檔不能刪
        let outside = dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "x").unwrap();
        src_prune(&dir, "../outside", &[]);
        assert!(outside.join("keep.txt").exists());
        src_prune(&dir, "counter", &[f("x.gds", None)]);
        assert!(!p.exists() && g.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn 原始碼語法說明_照出現順序_註解不算() {
        let src = "// module 只是註解 <=\n`timescale 1ns/1ps\nmodule c(input clk, output reg [3:0] q);\n  always @(posedge clk) q <= q + 4'd1;\n  initial begin #5 $finish; end\nendmodule";
        let got: Vec<&str> = hdl_glossary(src).iter().map(|(t, _)| *t).collect();
        assert_eq!(
            got,
            [
                "`timescale",
                "module … endmodule",
                "input／output",
                "reg",
                "[3:0]",
                "always @(…)",
                "posedge／negedge",
                "<=",
                "4'd1、8'hFF",
                "initial",
                "begin … end",
                "$finish",
                "#5",
            ]
        );
        // 只有註解：什麼都不列
        assert!(hdl_glossary("// always <= #5 [3:0]").is_empty());
    }

    // mutation：註解裡算關鍵字 → 註解變色；跨行 /* 不接 → 下一行當程式；4'd1 拆開 → 'd1 當名字
    #[test]
    fn 有_cpp_的設計才給_systemc() {
        let d = |files: &[&str]| Design {
            files: (files.iter())
                .map(|p| DesignFile {
                    path: (*p).into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let keys = |d: &Design| d.flows().map(|(f, _)| f).collect::<Vec<_>>();
        assert_eq!(
            keys(&d(&["counter.v", "counter_model.cpp"])),
            ["compare", "systemc", "icarus", "verilator", "yosys"]
        );
        assert_eq!(
            keys(&d(&["counter.v", "cpp"])),
            ["icarus", "verilator", "yosys"]
        );
        // 示波器只給有電晶體電路圖的
        let mut inv = d(&["inv.v"]);
        inv.name = "inv".into();
        assert_eq!(keys(&inv), ["icarus", "verilator", "yosys", "spice"]);
    }

    #[test]
    fn 原始碼上色() {
        let src = "module c(input wire clk); // 時脈 module\n  /* a\n b */ reg [3:0] q = 4'd1;\n  $display(\"x=%d end\", q);";
        let t = hdl_tokens(src);
        let lines: Vec<&str> = src.split('\n').collect();
        let pick = |l: usize, k: Tok| -> Vec<&str> {
            t[l].iter()
                .filter(|(_, x)| *x == k)
                .map(|(r, _)| &lines[l][r.clone()])
                .collect()
        };
        assert_eq!(pick(0, Tok::Keyword), ["module", "input", "wire"]);
        assert_eq!(pick(0, Tok::Ident), ["c", "clk"]);
        assert_eq!(pick(0, Tok::Comment), ["// 時脈 module"]);
        assert_eq!(pick(1, Tok::Comment), ["/* a"]);
        assert_eq!(pick(1, Tok::Keyword), Vec::<&str>::new());
        assert_eq!(pick(2, Tok::Comment), [" b */"]);
        assert_eq!(pick(2, Tok::Keyword), ["reg"]);
        assert_eq!(pick(2, Tok::Number), ["3", "0", "4'd1"]);
        assert_eq!(pick(2, Tok::Ident), ["q"]);
        assert_eq!(pick(3, Tok::Directive), ["$display"]);
        assert_eq!(pick(3, Tok::Str), ["\"x=%d end\""]);
        assert_eq!(pick(3, Tok::Ident), ["q"]);
    }

    #[test]
    fn 範例出處_摘要優先_沒有就拿檔上的_網址只收_https() {
        let ex: Example = serde_json::from_value(serde_json::json!({
            "id": "rtllm-adder", "source_set": "rtllm", "author": " HKUST ",
            "license": "MIT", "source": "https://github.com/hkust-zhiyao/RTLLM/tree/main/adder"
        }))
        .unwrap();
        let c = ex.credit();
        assert_eq!(c.line(), "RTLLM · HKUST · MIT");
        assert_eq!(
            c.url.as_deref(),
            Some("https://github.com/hkust-zhiyao/RTLLM/tree/main/adder")
        );

        // 完整的範例：授權和網址在檔上
        let full: Example = serde_json::from_value(serde_json::json!({
            "id": "x", "source_set": "sky130-hd",
            "files": [{"name": "a.v", "license": "", "source": ""},
                      {"name": "b.v", "license": "Apache-2.0", "source": "https://github.com/google/skywater-pdk-libs-sky130_fd_sc_hd"}]
        }))
        .unwrap();
        let c = full.credit();
        assert_eq!(c.line(), "SkyWater sky130 · Apache-2.0");
        assert!(c.url.is_some());

        // 內建、沒授權：只寫內建
        assert_eq!(Example::default().credit().line(), "內建");
        assert_eq!(source_label("someset"), "someset");
        assert_eq!(source_label("tt07"), "Tiny Tapeout 07");
        assert_eq!(source_label("ttsky25a"), "Tiny Tapeout SKY25a");
        assert_eq!(source_label("tt"), "tt");

        for bad in [
            "http://a.org/x",
            "javascript:alert(1)",
            "https://",
            "https:///x",
            "https://a.org/x y",
            "https://a.org/\nx",
        ] {
            assert_eq!(web_link(bad), None, "{bad}");
        }
        assert_eq!(
            web_link("https://a.org/x\n"),
            Some("https://a.org/x".into())
        );
    }
}
