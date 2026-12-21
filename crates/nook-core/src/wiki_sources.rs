//! Wiki 的外部來源（#765）：站長登記的 GitHub repo、網站，後端每小時比對、有改就排給編纂重整。
//! 設定頁「Wiki 來源」只有 admin 看得到：讀清單回 401／403／404（不是 admin、後端還沒上、金鑰沒這個權限）整組不畫。
//! 從 repo／網站整理出來的 Wiki 頁，[`origin`] 算出「原始碼」「原網頁」要開的網址。桌面和手機共用，畫面只畫。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{check, check_detail, ApiError, Client, Result};
use crate::links::tpe_md_hm;
use crate::wiki::pct;

/// 那組的標題
pub const GROUP: &str = "Wiki 來源";
/// 看不到清單（不是站長的帳號、金鑰不收、後端還沒有）時分頁裡那句
pub const HIDDEN: &str = "這把金鑰看不到 Wiki 來源（要站長的帳號）";

/// 「館藏」的分頁名（#769）：repo 是「原始碼」，site 是「網站」
pub fn tab_label(kind: &str) -> &'static str {
    if kind == "repo" {
        "原始碼"
    } else {
        "網站"
    }
}

/// 分頁裡沒有登記任何來源時那句
pub fn empty_line(kind: &str) -> &'static str {
    if kind == "repo" {
        "還沒有登記的 repo：貼網址登記，後端會整理成 Wiki 頁"
    } else {
        "還沒有登記的網站：貼網址登記，後端會整理成 Wiki 頁"
    }
}

/// 貼網址那格的提示
pub fn input_hint(kind: &str) -> &'static str {
    if kind == "repo" {
        "貼 repo 網址（https://github.com/…，或 .git 結尾的）"
    } else {
        "貼網站網址（https://…）"
    }
}

/// 在某個分頁貼的網址：跟 [`parse_input`] 一樣，種類不對（在原始碼分頁貼網站）說要去哪一頁
pub fn parse_for(text: &str, kind: &str) -> std::result::Result<NewSource, String> {
    let s = parse_input(text)?;
    if s.kind != kind {
        return Err(format!(
            "這是{}的網址，到「{}」分頁登記",
            if s.kind == "repo" { " repo " } else { "網站" },
            tab_label(&s.kind)
        ));
    }
    Ok(s)
}
pub const HELP: &str = "登記後交給編纂整理成 Wiki 頁；之後每小時看有沒有改，有改就重整";
pub const ADD_HELP: &str = "按一下登記，之後有改就自動整理";
/// 還沒分科的來源（#820：登記時不選科，圖書館員看內容分）
pub const UNASSIGNED: &str = "等圖書館員分科";
/// 整理完的那筆，開它的 Wiki 頁（#825）
pub const OPEN_LABEL: &str = "看 Wiki";
/// 清單隔幾秒重讀一次（#825）：有在整理的；都還在等的
pub const POLL_SECS: u64 = 20;
pub const WAIT_SECS: u64 = 120;
/// 大來源切成的單元：哪些細寫、哪些略過和原因（#827）
pub const COVER: &str = "涵蓋表";
pub const DELETE_LABEL: &str = "移除";
pub const DELETE_HELP: &str = "不再追這個來源（已經整理好的 Wiki 頁留著）";

pub const INPUT_HINT: &str = "貼 repo 或網站網址（https://…）";
pub const ADD_LABEL: &str = "登記";
/// 「移除」按了一次，旁邊兩顆
pub const KEEP_LABEL: &str = "不要";
pub const CONFIRM_DELETE: &str = "確定移除";
/// 一科（後端 `colleges` 的一筆）
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct College {
    pub id: String,
    pub name: String,
}

/// 建議登記的一個（後端 `suggested` 的一筆，已登記的後端就不列）
#[derive(Debug, Clone, Deserialize)]
struct Suggest {
    kind: String,
    url: String,
}

/// 「原始碼」「網站」分頁要的全部：登記的來源、科名對照、建議登記的。
/// 科和建議都只看後端給的，App 裡不放清單（#820）；舊後端沒給就是空的
#[derive(Debug, Clone, Default)]
pub struct Listing {
    pub sources: Vec<WikiSource>,
    /// 拿 [`WikiSource::editor`] 查科名用
    pub colleges: Vec<College>,
    /// 還沒登記的建議
    pub suggested: Vec<NewSource>,
}

impl Listing {
    /// `?options=true` 的回應：新後端是 `{sources, colleges, suggested}`，舊後端不認參數照回陣列
    pub fn from_value(v: Value) -> std::result::Result<Listing, serde_json::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Got {
            Full {
                sources: Vec<WikiSource>,
                #[serde(default, deserialize_with = "crate::api::lenient")]
                colleges: Vec<College>,
                #[serde(default, deserialize_with = "crate::api::lenient")]
                suggested: Vec<Suggest>,
            },
            Bare(Vec<WikiSource>),
        }
        let (sources, colleges, suggested) = match serde_json::from_value(v)? {
            Got::Full {
                sources,
                colleges,
                suggested,
            } => (sources, colleges, suggested),
            Got::Bare(sources) => (sources, vec![], vec![]),
        };
        // 網址跟貼上的一樣看（`/tree/…` 才認得出分支、資料夾）；看不懂、種類不對的跳過
        let suggested = suggested
            .iter()
            .filter_map(|x| parse_for(&x.url, &x.kind).ok())
            .collect();
        Ok(Listing {
            sources,
            colleges,
            suggested,
        })
    }

    /// 那個分頁隔幾秒重讀，字才會自己變（#825）：有在整理的 [`POLL_SECS`]；都還在等的 [`WAIT_SECS`]
    /// （分科、排隊可能等很久）；都整理完就不重讀
    pub fn poll_secs(&self, kind: &str) -> Option<u64> {
        let looks = || {
            self.sources
                .iter()
                .filter(|s| s.kind == kind)
                .map(|s| s.badge().look)
        };
        if looks().any(|l| l == Look::Running) {
            return Some(POLL_SECS);
        }
        looks().any(|l| l == Look::Waiting).then_some(WAIT_SECS)
    }

    /// 那一列的大字（[`WikiSource::title`]，科名照這份清單）
    pub fn title(&self, s: &WikiSource) -> String {
        s.title(&self.colleges)
    }

    /// 這個來源派給誰（[`WikiSource::routed_line`]）
    pub fn routed(&self, s: &WikiSource) -> Option<String> {
        s.routed_line(&self.colleges)
    }
}

/// 後端的錯誤原因 → 給人看的：`ValueError: 轉址到別的主機，不跟` 拿掉例外名；整句沒有中文的
/// （`ReadTimeout: The read operation timed out`）換成一句中文
fn plain_error(e: &str) -> &str {
    let han = |s: &str| s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
    if han(e) {
        return match e.split_once(": ") {
            Some((name, rest)) if name.chars().all(|c| c.is_ascii_alphanumeric()) && han(rest) => {
                rest
            }
            _ => e,
        };
    }
    let low = e.to_ascii_lowercase();
    if low.contains("timeout") || low.contains("timed out") {
        "對方太久沒回應，下次再試"
    } else {
        "抓的時候出錯，下次再試"
    }
}

/// 貼上的網址 → 要登記的來源：github.com 的是 repo（`/tree/` 後面整段送當分支，哪段是資料夾由後端拆，#819），
/// 其他 https 網址 `.git` 結尾的也是 repo，不然是網站。交給哪一科不在這裡選：圖書館員看內容分（#820）。
/// 檢查跟後端 validate 一樣嚴（https、不帶帳號和埠），不對回一句原因
pub fn parse_input(text: &str) -> std::result::Result<NewSource, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("先貼網址".into());
    }
    let t = if t.starts_with("github.com/") {
        format!("https://{t}")
    } else {
        t.to_owned()
    };
    let Some(host) = https_host(&t) else {
        return Err("網址要 https://，不帶帳號、埠".into());
    };
    let new = |kind: &str, url: String, branch: Option<String>| NewSource {
        kind: kind.into(),
        url,
        branch,
        scope_prefix: None,
    };
    if host == "github.com" || host == "www.github.com" {
        let path = t[t.find("github.com").unwrap() + "github.com".len()..]
            .split(['?', '#'])
            .next()
            .unwrap_or("");
        let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let (Some(owner), Some(repo)) = (segs.first(), segs.get(1)) else {
            return Err("GitHub 網址要到 repo：https://github.com/<帳號>/<repo>".into());
        };
        let repo = repo.trim_end_matches(".git");
        if !gh_part(owner) || !gh_part(repo) {
            return Err("GitHub 網址要到 repo：https://github.com/<帳號>/<repo>".into());
        }
        let branch = match (segs.get(2), segs.get(3)) {
            (Some(&"tree"), Some(b)) => (!b.is_empty()).then(|| segs[3..].join("/")),
            _ => None,
        };
        return Ok(new(
            "repo",
            format!("https://github.com/{owner}/{repo}"),
            branch,
        ));
    }
    // 別的 git 主機（例如 https://git.w1.fi/hostap.git，#819）：收不收看後端的主機清單，不收會回原因
    let bare = t
        .split(['?', '#'])
        .next()
        .unwrap_or(&t)
        .trim_end_matches('/');
    if bare.ends_with(".git") {
        return Ok(new("repo", bare.to_owned(), None));
    }
    Ok(new("site", t, None))
}

/// `GET /knowledge/wiki/sources` 的一筆
#[derive(Debug, Clone, Default, Deserialize)]
pub struct WikiSource {
    pub id: i64,
    /// repo 或 site
    pub kind: String,
    pub url: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub scope_prefix: Option<String>,
    /// 分給哪一科；空的是圖書館員還沒分
    #[serde(default)]
    pub editor: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// new、ok、blocked（站方擋機器人）、error
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    /// 原作者可能沒在維護了：封存、空的、很久沒 commit
    #[serde(default)]
    pub maintenance_warning: Option<String>,
    /// `{"ref":…, "files"|"urls":[…], "initial", "truncated"}`：有改、還沒整理的
    #[serde(default)]
    pub pending_changes: Option<Value>,
    #[serde(default)]
    pub last_checked_at: Option<String>,
    #[serde(default)]
    pub last_changed_at: Option<String>,
    /// 從這個來源整理出的 Wiki 頁（新到舊；後端 #769 加的，舊後端沒有、是 null 或有一筆壞掉都不拖垮整份清單）
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub pages: Vec<SourcePage>,
    /// 最近一次派給編纂的工（#825）；沒派過、舊後端沒這欄都是 None
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub work: Option<Work>,
    /// 派給哪一科、依據、誰決定的（#821，後端 `state.routed`）；沒派過、舊後端沒這欄都是 None
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub routed: Option<Routed>,
}

/// 派工紀錄（後端 `routed`）。只從物件解析：陣列照位置解會把 `["x"]` 當成 by=x、寫出「還沒分」，
/// 不是物件的整個當沒派過（外面的 `lenient_one` 收成 None）；某一欄型別不對只丟那一欄
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(from = "serde_json::Map<String, serde_json::Value>")]
pub struct Routed {
    /// 誰決定的：roster（照名冊）、librarian（圖書館員），或分派那格的角色名
    pub by: Option<String>,
    /// 派給的科（學院 id）；null 是名冊對不到、等圖書館員分
    pub to: Option<String>,
    /// 依據（看到什麼內容、對到名冊哪個主題）
    pub why: Option<String>,
    /// 派給的科的中文名（書單、影片列表沒有 colleges 對照，靠這欄；舊後端沒有）
    pub to_name: Option<String>,
}

impl From<serde_json::Map<String, serde_json::Value>> for Routed {
    fn from(m: serde_json::Map<String, serde_json::Value>) -> Self {
        let s = |k: &str| m.get(k).and_then(|v| v.as_str()).map(str::to_owned);
        Routed {
            by: s("by"),
            to: s("to"),
            why: s("why"),
            to_name: s("to_name"),
        }
    }
}

impl Routed {
    /// 派給誰那行小字：「圖書館員派給科技：看到 802.11 驅動」、「還沒分：名冊上沒有…」。
    /// 科名先照 `colleges`（Wiki 來源那支給的），再用後端帶的 `to_name`，都沒有就寫原本的 id。
    /// Wiki 來源、書庫書卡、影片卡都用這句
    pub fn line(&self, colleges: &[College]) -> String {
        fn text(x: &Option<String>) -> Option<&str> {
            x.as_deref().map(str::trim).filter(|x| !x.is_empty())
        }
        let head = match text(&self.to) {
            None => "還沒分".to_owned(),
            Some(id) => {
                let who = match text(&self.by) {
                    Some("roster") => "照名冊",
                    Some("librarian") | None => "圖書館員",
                    Some(b) => b,
                };
                let name = colleges
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.name.as_str())
                    .or_else(|| text(&self.to_name))
                    .unwrap_or(id);
                // 角色名是英文（teacher-lingo）：跟「派給」隔一格
                let gap = if who.ends_with(|c: char| c.is_ascii_alphanumeric()) {
                    " "
                } else {
                    ""
                };
                format!("{who}{gap}派給{name}")
            }
        };
        match text(&self.why) {
            Some(w) => format!("{head}：{w}"),
            None => head,
        }
    }
}

/// 最近一次派工做到哪（後端 `work`）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Work {
    /// checking（正在抓來源、比對）、unassigned、waiting、processing、done、failed
    #[serde(default)]
    pub stage: String,
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub progress: Option<Progress>,
    #[serde(default)]
    pub error: Option<String>,
    /// 頁面上站的時間；整理好、還沒上站是 None
    #[serde(default)]
    pub live_at: Option<String>,
    /// 大來源切成的單元（#827，涵蓋表）：哪些細寫、哪些略過和原因；沒切過是空的
    #[serde(default, deserialize_with = "crate::api::lenient")]
    pub coverage: Vec<Unit>,
}

/// 整理到第幾塊；`checking` 時是抓到第幾頁；切成單元的（phase＝units）是第幾個單元，含最後的總覽
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Progress {
    #[serde(default)]
    pub done: u32,
    /// 還不知道總數是 null（正在抓網頁）
    #[serde(default)]
    pub total: Option<u32>,
    #[serde(default)]
    pub phase: Option<String>,
}

/// 涵蓋表的一個單元（後端 `work.coverage` 的一筆）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Unit {
    pub title: String,
    /// detail（細寫）或 skip（略過）
    #[serde(default)]
    pub mode: String,
    /// 略過的原因
    #[serde(default)]
    pub reason: Option<String>,
    /// pending、done、failed、skipped
    #[serde(default)]
    pub state: Option<String>,
    /// 寫好的那頁
    #[serde(default)]
    pub page: Option<String>,
    /// 那頁最近一次驗收
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub depth: Option<crate::wiki::Depth>,
}

impl Unit {
    pub fn skipped(&self) -> bool {
        self.mode == "skip"
    }

    /// 那一列前面的字和顏色
    pub fn mark(&self) -> (&'static str, Look) {
        if self.skipped() {
            return ("略過", Look::Off);
        }
        match self.state.as_deref() {
            Some("done") => ("寫好了", Look::Done),
            Some("failed") => ("沒寫成", Look::Trouble),
            _ => ("還沒寫", Look::Waiting),
        }
    }

    /// 單元下面那行：略過的寫原因，寫好的寫驗收答對幾題
    pub fn note(&self) -> Option<String> {
        if self.skipped() {
            let why = self.reason.as_deref().map(str::trim);
            return why.filter(|r| !r.is_empty()).map(str::to_owned);
        }
        self.depth.as_ref()?.line()
    }

    /// 點了開的頁：寫好的才有
    pub fn open(&self) -> Option<&str> {
        (self.page.as_deref()).filter(|p| self.mark().1 == Look::Done && !p.is_empty())
    }
}

impl Progress {
    fn badge(&self, verb: &str, total: u32, look: Look) -> Badge {
        let done = self.done.min(total);
        let unit = if self.phase.as_deref() == Some("units") {
            " 單元"
        } else {
            ""
        };
        Badge {
            text: format!("{verb} {done}/{total}{unit}"),
            look,
            frac: Some(done as f32 / total as f32),
        }
    }
}

/// 狀態標記的樣子：顏色、要不要轉圈
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Look {
    /// 停用，或不認得的狀態
    Off,
    Waiting,
    Running,
    Done,
    Trouble,
}

impl Look {
    /// 給手機畫的代號
    pub fn id(self) -> &'static str {
        match self {
            Look::Off => "off",
            Look::Waiting => "waiting",
            Look::Running => "running",
            Look::Done => "done",
            Look::Trouble => "trouble",
        }
    }
}

/// 每一筆最前面那個標記：還沒整理、整理中、整理完（#825）
#[derive(Debug, Clone, PartialEq)]
pub struct Badge {
    pub text: String,
    pub look: Look,
    /// 0～1；只有整理中、後端說得出總數時有
    pub frac: Option<f32>,
}

/// 來源整理出的一頁
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SourcePage {
    pub slug: String,
    /// 後端沒標題時是 null
    #[serde(default)]
    pub title: Option<String>,
}

impl SourcePage {
    /// 沒標題用路徑最後一段
    pub fn label(&self) -> &str {
        match self.title.as_deref().map(str::trim) {
            Some(t) if !t.is_empty() => t,
            _ => self.slug.rsplit('/').next().unwrap_or(&self.slug),
        }
    }
}

fn yes() -> bool {
    true
}

/// `POST /knowledge/wiki/sources` 的本文
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewSource {
    pub kind: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// 路徑前綴（`/` 開頭）；不帶是起點所在的目錄
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope_prefix: Option<String>,
}

impl NewSource {
    /// 設定頁鈕上的字
    pub fn label(&self) -> String {
        let at = self
            .branch
            .as_deref()
            .map_or(String::new(), |b| format!("（{b}）"));
        format!("登記 {}{at}", name(&self.kind, &self.url))
    }

    /// 貼回 [`parse_input`] 會得到同一個的網址（手機的建議鈕只帶網址）
    pub fn link(&self) -> String {
        self.branch
            .as_deref()
            .map_or(self.url.clone(), |b| format!("{}/tree/{b}", self.url))
    }
}

/// 設定頁的一個寫入：登記、停用／打開、移除（[`Client::wiki_source_do`] 送出、回結果那行）
#[derive(Debug, Clone)]
pub enum Act {
    Add(NewSource),
    Enable(i64, bool),
    Delete(i64),
}

/// 登記的結果
#[derive(Debug, Clone, PartialEq)]
pub enum Added {
    New,
    /// 409：之前登記過了（別台按過也算）
    Already,
}

/// repo 收成 `owner/repo`（GitHub 以外的前面帶主機），網站收成主機名；比對重複時也用它
fn name(kind: &str, url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    if kind == "repo" {
        let u = u.trim_end_matches(".git");
        return u
            .strip_prefix("https://github.com/")
            .or_else(|| u.strip_prefix("https://"))
            .unwrap_or(u)
            .to_owned();
    }
    let rest = u.split_once("://").map_or(u, |(_, r)| r);
    rest.split('/').next().unwrap_or(rest).to_owned()
}

impl WikiSource {
    /// 那一列的大字：`openwrt/mt76 · 科技`、`torvalds/linux/net/mac80211（master）`、`aiengineeringfromscratch.com`
    /// （分頁已經分了 repo、網站）；認不得的科不寫
    pub fn title(&self, colleges: &[College]) -> String {
        let dir = self
            .scope_prefix
            .as_deref()
            .filter(|_| self.kind == "repo")
            .map(|d| d.trim_matches('/'))
            .filter(|d| !d.is_empty())
            .map_or(String::new(), |d| format!("/{d}"));
        let branch = self
            .branch
            .as_deref()
            .map_or(String::new(), |b| format!("（{b}）"));
        let college = match self.editor.as_deref().map(str::trim) {
            None | Some("") => String::new(),
            Some(id) => colleges
                .iter()
                .find(|c| c.id == id)
                .map_or(String::new(), |c| format!(" · {}", c.name)),
        };
        format!("{}{dir}{branch}{college}", name(&self.kind, &self.url))
    }

    /// 還沒開始、整理中、整理完（#825）：照後端的 `work`；沒有就從待整理的改動、整理出的頁推
    pub fn badge(&self) -> Badge {
        let b = |text: &str, look| Badge {
            text: text.to_owned(),
            look,
            frac: None,
        };
        let stage = self.work.as_ref().map_or("", |w| w.stage.as_str());
        let running = match stage {
            "processing" => Some(("整理中", "整理中")),
            "checking" if self.kind == "site" => Some(("抓網頁", "抓網頁中")),
            "checking" => Some(("比對中", "比對中")),
            _ => None,
        };
        if let Some((verb, plain)) = running {
            let p = self.work.as_ref().and_then(|w| w.progress.as_ref());
            return match p.map(|p| (p, p.total.unwrap_or(0))) {
                Some((p, total)) if total > 0 => p.badge(verb, total, Look::Running),
                Some((p, _)) if p.done > 0 => b(&format!("{verb} {}", p.done), Look::Running),
                _ => b(plain, Look::Running),
            };
        }
        if !self.enabled {
            return b("停用", Look::Off);
        }
        let live = self.work.as_ref().is_some_and(|w| w.live_at.is_some());
        match stage {
            "unassigned" => return b(UNASSIGNED, Look::Waiting),
            // 切成單元、做完幾個了：在排下一個單元，不是還沒開始
            "waiting" => {
                let p = self.work.as_ref().and_then(|w| w.progress.as_ref());
                return match p.map(|p| (p, p.total.unwrap_or(0))) {
                    Some((p, total)) if total > 0 && p.done > 0 => {
                        p.badge("排隊中 · 做完", total, Look::Waiting)
                    }
                    _ => b("排隊等整理", Look::Waiting),
                };
            }
            "failed" => return b("沒整理成", Look::Trouble),
            // 編纂看過、每個單元都略過（#827）：不會有頁，不是在等上站
            "done" if self.all_skipped() => {
                return match self.pending() {
                    None => b("看過了，全部略過", Look::Off),
                    Some(_) => b("有新改動，等整理", Look::Waiting),
                }
            }
            "done" if !live => return b("整理好了，等上站", Look::Waiting),
            _ => {}
        }
        if matches!(self.status.as_str(), "error" | "blocked") && self.pages.is_empty() {
            return b("抓不到", Look::Trouble);
        }
        if self.pending().is_some() && (live || !self.pages.is_empty()) {
            return b("有新改動，等整理", Look::Waiting);
        }
        match self.pages.len() {
            0 if live => b("整理完", Look::Done),
            0 if self.editor.as_deref().is_none_or(|e| e.trim().is_empty()) => {
                b(UNASSIGNED, Look::Waiting)
            }
            0 => b("還沒整理", Look::Waiting),
            n => b(&format!("整理完 · {n} 頁"), Look::Done),
        }
    }

    /// 涵蓋表那顆鈕上的字：`涵蓋表：細寫 8、略過 3`；沒切過單元是 None
    pub fn cover_label(&self) -> Option<String> {
        let all = self.units();
        let skip = all.iter().filter(|u| u.skipped()).count();
        let mut text = format!("{COVER}：細寫 {}", all.len() - skip);
        if skip > 0 {
            text += &format!("、略過 {skip}");
        }
        (!all.is_empty()).then_some(text)
    }

    fn all_skipped(&self) -> bool {
        !self.units().is_empty() && self.units().iter().all(Unit::skipped)
    }

    /// 涵蓋表，照編纂交的順序
    pub fn units(&self) -> &[Unit] {
        self.work.as_ref().map_or(&[], |w| &w.coverage)
    }

    /// 「看 Wiki」開哪頁（#825）：路徑最淺的那頁（總覽通常在最上層），一樣淺取最早整理的；還沒有頁是 None
    pub fn front(&self) -> Option<&str> {
        self.pages
            .iter()
            .rev()
            .min_by_key(|p| p.slug.split('/').count())
            .map(|p| p.slug.as_str())
    }

    /// 小字：狀態、上次看、待整理幾個（整理到哪在 [`Self::badge`]）
    pub fn line(&self) -> String {
        let mut parts = vec![match self.status.as_str() {
            "new" => "還沒比對過".to_owned(),
            "ok" => "正常".to_owned(),
            "blocked" => "站方擋抓取，不繞".to_owned(),
            "error" => "出錯".to_owned(),
            s => s.to_owned(),
        }];
        if let Some(t) = self.last_checked_at.as_deref().and_then(tpe_md_hm) {
            parts.push(format!("上次看 {t}"));
        }
        if let Some(t) = self.last_changed_at.as_deref().and_then(tpe_md_hm) {
            parts.push(format!("上次有改 {t}"));
        }
        if let Some(p) = self.pending() {
            parts.push(p);
        }
        parts.join(" · ")
    }

    /// 派給誰那行小字（[`Routed::line`]）；沒派過是 None
    pub fn routed_line(&self, colleges: &[College]) -> Option<String> {
        Some(self.routed.as_ref()?.line(colleges))
    }

    /// 停用／打開那顆鈕
    pub fn toggle_label(&self) -> &'static str {
        if self.enabled {
            "停用"
        } else {
            "打開"
        }
    }

    /// 錯誤原因（抓不到、沒整理成），沒錯就看「可能沒在維護」（#819）；畫成警告色。
    /// 照後端的原話，程式的英文例外換成看得懂的一句（[`plain_error`]）
    pub fn problem(&self) -> Option<&str> {
        fn text(x: &Option<String>) -> Option<&str> {
            x.as_deref().map(str::trim).filter(|x| !x.is_empty())
        }
        text(&self.error)
            .filter(|_| matches!(self.status.as_str(), "error" | "blocked"))
            .map(plain_error)
            .or_else(|| {
                let w = self.work.as_ref().filter(|w| w.stage == "failed")?;
                text(&w.error).map(plain_error)
            })
            .or_else(|| text(&self.maintenance_warning))
    }

    fn pending(&self) -> Option<String> {
        let p = self.pending_changes.as_ref()?.as_object()?;
        // 第一次整理：標記已經寫「還沒整理」
        if p.get("initial").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let n = |k| p.get(k).and_then(Value::as_array).map_or(0, Vec::len);
        let (files, urls) = (n("files"), n("urls"));
        let more = if p.get("truncated").and_then(Value::as_bool) == Some(true) {
            "至少 "
        } else {
            ""
        };
        match (files, urls) {
            (0, 0) => None,
            (f, 0) => Some(format!("{more}{f} 個檔待整理")),
            (_, u) => Some(format!("{more}{u} 頁待整理")),
        }
    }
}

/// 不是 admin（403）、後端還沒有這支（404）、Nook 金鑰後端還不收（401）：整組不畫
fn hidden(e: &ApiError) -> bool {
    matches!(e, ApiError::Http(403 | 404) | ApiError::Unauthorized)
}

/// 新增、移除、停用失敗那行
pub fn failure(e: &ApiError) -> String {
    match e {
        ApiError::Refused(_, d) => d.clone(),
        ApiError::Unauthorized | ApiError::Http(403) => {
            "這把金鑰不能改 Wiki 來源（要站長的帳號）".into()
        }
        e => format!("沒改成：{e}"),
    }
}

impl Client {
    /// 全部來源連同可選的科、建議（`?options=true`，#783）；不是 admin、後端還沒有、金鑰不收都是 None（整組不畫）
    pub fn wiki_sources(&self) -> Result<Option<Listing>> {
        match self.get_json::<Value>("/knowledge/wiki/sources", &[("options", "true".into())]) {
            Err(e) if hidden(&e) => Ok(None),
            r => Listing::from_value(r?)
                .map(Some)
                .map_err(|e| ApiError::Parse(e.to_string())),
        }
    }

    /// 登記一個；409 是已經登記過
    pub fn add_wiki_source(&self, s: &NewSource) -> Result<Added> {
        let resp = self.post("/knowledge/wiki/sources", s)?;
        if resp.status().as_u16() == 409 {
            return Ok(Added::Already);
        }
        check_detail(resp).map(|_| Added::New)
    }

    /// 停用、打開（後端 PATCH）
    pub fn set_wiki_source(&self, id: i64, enabled: bool) -> Result<()> {
        let resp = self
            .agent()
            .patch(self.url(&format!("/knowledge/wiki/sources/{id}")))
            .header("Authorization", self.bearer()?)
            .send_json(serde_json::json!({ "enabled": enabled }))?;
        check_detail(resp).map(drop)
    }

    /// 送一個設定頁的寫入，回畫在那組下面的一行（成了或沒成的原因）
    pub fn wiki_source_do(&self, act: &Act) -> String {
        let r = match act {
            Act::Add(s) => self.add_wiki_source(s).map(|a| {
                let n = name(&s.kind, &s.url);
                match a {
                    Added::New => format!("登記好了：{n}，做到哪會寫在那一列"),
                    Added::Already => format!("{n} 之前登記過了"),
                }
            }),
            Act::Enable(id, on) => self
                .set_wiki_source(*id, *on)
                .map(|_| (if *on { "打開了" } else { "停用了" }).into()),
            Act::Delete(id) => self.delete_wiki_source(*id).map(|_| "移除了".into()),
        };
        r.unwrap_or_else(|e| failure(&e))
    }

    /// 移除；已經不在（404）也算成
    pub fn delete_wiki_source(&self, id: i64) -> Result<()> {
        let resp = self
            .agent()
            .delete(self.url(&format!("/knowledge/wiki/sources/{id}")))
            .header("Authorization", self.bearer()?)
            .call()?;
        match check(resp) {
            Ok(_) | Err(ApiError::Http(404)) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

// ---- 頁的出處：原始碼、原網頁 ----

/// 從 repo／網站整理的頁：鈕上的字、讀了哪些檔或網址（標籤, 網址）
#[derive(Debug, Clone, PartialEq)]
pub struct Origin {
    /// `原始碼 · openwrt/mt76@1a2b3c4`、`原網頁 · aiengineeringfromscratch.com`
    pub label: String,
    /// 滑上去、讀螢幕那句
    pub help: &'static str,
    /// 只有一個就直接開；多個讓人挑
    pub links: Vec<(String, String)>,
}

/// GitHub 的 owner、repo 只准這些字（跟後端 _GH 一樣寬），免得拼出別的網址
fn gh_part(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

fn hex40(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

/// https、不帶帳號和埠的主機（小寫）；不是就 None
fn https_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let ok = !host.is_empty()
        && host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-.".contains(&c));
    ok.then(|| host.to_ascii_lowercase())
}

/// 頁的 frontmatter（後端 wiki_save_source_page 寫的 source_kind、source_id、source_sha、source_refs）→ 要開的網址。
/// repo 開 GitHub 那個 commit 的檔，網站開同一個主機的網址；欄位不對、網址不合規的不列
pub fn origin(fm: &HashMap<String, Value>) -> Option<Origin> {
    let s = |k: &str| fm.get(k).and_then(Value::as_str).map(str::trim);
    let id = s("source_id")?.trim_end_matches('/');
    let refs: Vec<&serde_json::Map<String, Value>> = fm
        .get("source_refs")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |a| {
            a.iter().filter_map(Value::as_object).collect()
        });
    let field = |r: &serde_json::Map<String, Value>, k: &str| {
        r.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .map(str::to_owned)
    };
    match s("source_kind")? {
        // 別的 git 主機：各家的檔案網頁長得不一樣，開主機首頁就好
        "repo" if !id.starts_with("https://github.com/") && id.ends_with(".git") => {
            let host = https_host(id)?;
            let short = s("source_sha")
                .filter(|h| hex40(h))
                .map_or(String::new(), |h| format!("@{}", &h[..7]));
            Some(Origin {
                label: format!("原始碼 · {}{short}", name("repo", id)),
                help: "在瀏覽器開放這份原始碼的網站",
                links: vec![(host.clone(), format!("https://{host}/"))],
            })
        }
        "repo" => {
            let (owner, repo) = id.strip_prefix("https://github.com/")?.split_once('/')?;
            let repo = repo.trim_end_matches(".git");
            if !gh_part(owner) || !gh_part(repo) {
                return None;
            }
            let base = format!("https://github.com/{owner}/{repo}");
            let head = s("source_sha").filter(|h| hex40(h));
            let mut links: Vec<(String, String)> = refs
                .iter()
                .filter_map(|r| {
                    let path = field(r, "path")?;
                    let sha = field(r, "sha")
                        .filter(|h| hex40(h))
                        .or(head.map(str::to_owned))?;
                    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
                    if segs.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
                        return None;
                    }
                    let enc: Vec<String> = segs.iter().map(|p| pct(p)).collect();
                    Some((path, format!("{base}/blob/{sha}/{}", enc.join("/"))))
                })
                .collect();
            // 沒列檔的：開那個 commit 的整個 repo
            if links.is_empty() {
                let at = head.map_or(String::new(), |h| format!("/tree/{h}"));
                links.push((format!("{owner}/{repo}"), format!("{base}{at}")));
            }
            let short = head.map_or(String::new(), |h| format!("@{}", &h[..7]));
            Some(Origin {
                label: format!("原始碼 · {owner}/{repo}{short}"),
                help: "在瀏覽器開這頁整理時讀的原始碼（那個 commit 的檔）",
                links,
            })
        }
        "site" => {
            let host = https_host(id)?;
            let mut links: Vec<(String, String)> = refs
                .iter()
                .filter_map(|r| {
                    let url = field(r, "url")?;
                    (https_host(&url).as_deref() == Some(host.as_str())).then(|| {
                        let path = url["https://".len() + host.len()..].to_owned();
                        (if path.is_empty() { "/".into() } else { path }, url)
                    })
                })
                .collect();
            if links.is_empty() {
                links.push((host.clone(), format!("{id}/")));
            }
            Some(Origin {
                label: format!("原網頁 · {host}"),
                help: "在瀏覽器開這頁整理時讀的網頁",
                links,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SHA: &str = "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b";
    const OLD: &str = "ffffffffffffffffffffffffffffffffffffffff";

    fn fm(v: Value) -> HashMap<String, Value> {
        serde_json::from_value(v).unwrap()
    }

    fn src(v: Value) -> WikiSource {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn 涵蓋表的標記_原因_開哪頁() {
        let s: WikiSource = serde_json::from_value(serde_json::json!({
            "id": 1, "kind": "repo", "url": "https://github.com/a/b",
            "work": {"stage": "waiting", "coverage": [
                {"key": "mac", "title": "MAC", "mode": "detail", "state": "done", "page": "科技/b/mac",
                 "depth": {"asked": 10, "correct": 8, "state": "queued"}},
                {"key": "dma", "title": "DMA", "mode": "detail", "state": "pending", "page": null},
                {"key": "usb", "title": "USB", "mode": "detail", "state": "failed", "page": "科技/b/usb"},
                {"key": "t", "title": "測試工具", "mode": "skip", "state": "skipped", "reason": " 只有測試 "},
                "壞掉的一筆"]}
        }))
        .unwrap();
        assert_eq!(s.cover_label().as_deref(), Some("涵蓋表：細寫 3、略過 1"));
        let got: Vec<_> = (s.units().iter())
            .map(|u| (u.mark(), u.note(), u.open()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    ("寫好了", Look::Done),
                    Some("驗收答對 8/10 題，等補寫".into()),
                    Some("科技/b/mac")
                ),
                (("還沒寫", Look::Waiting), None, None),
                (("沒寫成", Look::Trouble), None, None),
                (("略過", Look::Off), Some("只有測試".into()), None),
            ]
        );
        // 沒切過單元：null、沒這欄、沒派過工都沒有鈕
        for work in [
            serde_json::json!({"stage": "done", "coverage": null}),
            serde_json::json!({"stage": "done"}),
            serde_json::json!(null),
        ] {
            let s: WikiSource = serde_json::from_value(serde_json::json!({
                "id": 1, "kind": "repo", "url": "https://github.com/a/b", "work": work
            }))
            .unwrap();
            assert_eq!(s.cover_label(), None);
        }
    }

    #[test]
    fn repo_開那個_commit_的檔() {
        let o = origin(&fm(json!({
            "source_kind": "repo", "source_id": "https://github.com/openwrt/mt76", "source_sha": SHA,
            "source_refs": [{"path": "mt7921/main.c", "sha": SHA}, {"path": "舊 檔.c", "sha": OLD}, {"path": "x", "sha": "壞"}]
        })))
        .unwrap();
        assert_eq!(o.label, "原始碼 · openwrt/mt76@1a2b3c4");
        assert_eq!(
            o.links,
            vec![
                (
                    "mt7921/main.c".into(),
                    format!("https://github.com/openwrt/mt76/blob/{SHA}/mt7921/main.c")
                ),
                (
                    "舊 檔.c".into(),
                    format!("https://github.com/openwrt/mt76/blob/{OLD}/%E8%88%8A%20%E6%AA%94.c")
                ),
                // ref 的 sha 壞了用頁的 source_sha
                (
                    "x".into(),
                    format!("https://github.com/openwrt/mt76/blob/{SHA}/x")
                ),
            ]
        );
    }

    #[test]
    fn repo_拼不出別的網址() {
        let bad = |id: &str, path: &str| {
            origin(&fm(
                json!({"source_kind": "repo", "source_id": id, "source_sha": SHA,
                "source_refs": [{"path": path, "sha": SHA}]}),
            ))
        };
        // 路徑有 .. 的那筆不列，退回開整個 repo
        assert_eq!(
            bad("https://github.com/a/b", "../../x").unwrap().links,
            vec![("a/b".into(), format!("https://github.com/a/b/tree/{SHA}"))]
        );
        for id in [
            "https://evil.com/a/b",
            "https://github.com/a",
            "https://github.com/a/b?x",
            "https://github.com/../b",
            "http://github.com/a/b",
        ] {
            assert!(bad(id, "x").is_none(), "{id}");
        }
        // 別的 git 主機：只開主機首頁
        let o = bad("https://git.w1.fi/hostap.git", "wpa_supplicant/events.c").unwrap();
        assert_eq!(o.label, "原始碼 · git.w1.fi/hostap@1a2b3c4");
        assert_eq!(
            o.links,
            vec![("git.w1.fi".into(), "https://git.w1.fi/".into())]
        );
        for id in [
            "http://a.com/x.git",
            "https://u@a.com/x.git",
            "https://a.com:1/x.git",
        ] {
            assert!(bad(id, "x").is_none(), "{id}");
        }
        // 沒 sha 也沒 refs：開 repo 首頁
        let o = origin(&fm(
            json!({"source_kind": "repo", "source_id": "https://github.com/a/b.git"}),
        ))
        .unwrap();
        assert_eq!(o.label, "原始碼 · a/b");
        assert_eq!(
            o.links,
            vec![("a/b".into(), "https://github.com/a/b".into())]
        );
    }

    #[test]
    fn 網站只開同一個主機() {
        let o = origin(&fm(json!({
            "source_kind": "site", "source_id": "https://aiengineeringfromscratch.com/",
            "source_refs": [
                {"url": "https://aiengineeringfromscratch.com/ch1/attention", "fetched_at": "x"},
                {"url": "https://evil.com/ch1"},
                {"url": "javascript:alert(1)"},
                {"url": "https://aiengineeringfromscratch.com.evil.com/x"},
                {"url": "https://user@aiengineeringfromscratch.com/x"}
            ]
        })))
        .unwrap();
        assert_eq!(o.label, "原網頁 · aiengineeringfromscratch.com");
        assert_eq!(
            o.links,
            vec![(
                "/ch1/attention".into(),
                "https://aiengineeringfromscratch.com/ch1/attention".into()
            )]
        );
        assert!(origin(&fm(
            json!({"source_kind": "site", "source_id": "http://a.com"})
        ))
        .is_none());
        // 書、概念頁不是
        assert!(origin(&fm(json!({"source_kind": "concept", "source_id": "x"}))).is_none());
        assert!(origin(&fm(json!({"title": "x"}))).is_none());
    }

    fn tech() -> Vec<College> {
        vec![College {
            id: "tech".into(),
            name: "科技".into(),
        }]
    }

    #[test]
    fn 科和建議只看後端給的() {
        // 舊後端只回陣列：沒有建議、沒有科名，清單照樣列
        let l = Listing::from_value(json!([
            {"id": 1, "kind": "repo", "url": "https://github.com/openwrt/mt76", "editor": "tech"}
        ]))
        .unwrap();
        assert!(l.colleges.is_empty() && l.suggested.is_empty());
        assert_eq!(l.title(&l.sources[0]), "openwrt/mt76");
        // 建議的網址跟貼上的一樣看（帶資料夾的也是）；壞的、種類不對的跳過
        let l = Listing::from_value(json!({
            "sources": [{"id": 2, "kind": "site", "url": "https://a.com", "editor": "lang"}],
            "colleges": [{"id": "tech", "name": "科技"}, {"id": "lang", "name": "語言"}, {"name": "沒 id"}],
            "suggested": [
                {"kind": "repo", "url": "https://github.com/torvalds/linux/tree/master/net/mac80211"},
                {"kind": "site", "url": "https://b.com/"},
                {"kind": "ftp", "url": "x"}, {"kind": "site", "url": "https://github.com/a/b"}, 3
            ]
        }))
        .unwrap();
        assert_eq!(l.colleges.len(), 2);
        assert_eq!(l.title(&l.sources[0]), "a.com · 語言");
        assert_eq!(l.suggested.len(), 2);
        assert_eq!(
            l.suggested[0].label(),
            "登記 torvalds/linux（master/net/mac80211）"
        );
        assert_eq!(parse_input(&l.suggested[0].link()).unwrap(), l.suggested[0]);
        // 送出去的不帶科：圖書館員看內容分
        assert_eq!(
            serde_json::to_value(&l.suggested).unwrap(),
            json!([
                {"kind": "repo", "url": "https://github.com/torvalds/linux", "branch": "master/net/mac80211"},
                {"kind": "site", "url": "https://b.com/"}
            ])
        );
    }

    #[test]
    fn 標題帶資料夾和分科() {
        let t = |v| src(v).title(&tech());
        assert_eq!(
            t(
                json!({"id": 1, "kind": "repo", "url": "https://github.com/torvalds/linux", "branch": "master",
                "scope_prefix": "/net/mac80211", "editor": "tech"})
            ),
            "torvalds/linux/net/mac80211（master） · 科技"
        );
        // 還沒分（標記會寫「等圖書館員分科」）、認不得的科都不寫
        for e in [json!(null), json!("")] {
            assert_eq!(
                t(
                    json!({"id": 1, "kind": "site", "url": "https://a.com/x", "scope_prefix": "/", "editor": e})
                ),
                "a.com"
            );
        }
        assert_eq!(
            t(json!({"id": 1, "kind": "site", "url": "https://a.com", "editor": "新科"})),
            "a.com"
        );
    }

    #[test]
    fn 派給誰() {
        let cs = vec![College {
            id: "tech".into(),
            name: "科技".into(),
        }];
        let line = |r: Value| {
            serde_json::from_value::<WikiSource>(
                json!({"id": 1, "kind": "repo", "url": "https://github.com/a/b", "routed": r}),
            )
            .unwrap()
            .routed_line(&cs)
        };
        assert_eq!(
            line(json!({"by": "librarian", "to": "tech", "why": "802.11 驅動", "at": "x"}))
                .as_deref(),
            Some("圖書館員派給科技：802.11 驅動")
        );
        assert_eq!(
            line(json!({"by": "roster", "to": "tech"})).as_deref(),
            Some("照名冊派給科技")
        );
        // 認不得的科寫原本的 id；分派的是別的角色就寫角色名
        assert_eq!(
            line(json!({"by": "boss", "to": "新科", "why": " "})).as_deref(),
            Some("boss 派給新科")
        );
        assert_eq!(
            line(json!({"by": "roster", "to": null, "why": "名冊上沒有「X」"})).as_deref(),
            Some("還沒分：名冊上沒有「X」")
        );
        // 沒派過、舊後端沒這欄、壞掉的都不畫、不拖垮整筆
        assert_eq!(line(json!(null)), None);
        assert_eq!(line(json!("壞的")), None);
        let old: WikiSource = serde_json::from_value(
            json!({"id": 1, "kind": "repo", "url": "https://github.com/a/b"}),
        )
        .unwrap();
        assert_eq!(old.routed_line(&cs), None);
    }

    #[test]
    fn 貼上的網址() {
        let p = parse_input;
        let r = p(" https://github.com/openwrt/mt76.git ").unwrap();
        assert_eq!(
            (r.kind.as_str(), r.url.as_str(), r.branch),
            ("repo", "https://github.com/openwrt/mt76", None)
        );
        let r = p("github.com/a/b/tree/release/2.0?x=1").unwrap();
        assert_eq!(
            (r.url.as_str(), r.branch.as_deref()),
            ("https://github.com/a/b", Some("release/2.0"))
        );
        let r = p("https://github.com/a/b/blob/main/x.c").unwrap();
        assert_eq!(r.branch, None);
        assert_eq!(
            p("https://aiengineeringfromscratch.com/").unwrap().kind,
            "site"
        );
        // GitHub 以外的官方 git 庫（wpa_supplicant，#819）
        let r = p("https://git.w1.fi/hostap.git/").unwrap();
        assert_eq!(
            (r.kind.as_str(), r.url.as_str()),
            ("repo", "https://git.w1.fi/hostap.git")
        );
        assert_eq!(name("repo", &r.url), "git.w1.fi/hostap");
        for bad in [
            "",
            "http://a.com",
            "https://u@a.com/",
            "https://a.com:8443/",
            "javascript:alert(1)",
            "https://github.com/a",
            "https://github.com/../x",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn 列表那行() {
        let s = src(
            json!({"id": 1, "kind": "repo", "url": "https://github.com/openwrt/mt76", "enabled": true,
            "editor": "tech", "status": "ok", "last_checked_at": "2026-12-20T06:00:00+00:00",
            "pending_changes": {"ref": SHA, "files": ["a", "b"], "truncated": true}}),
        );
        assert_eq!(s.title(&tech()), "openwrt/mt76 · 科技");
        assert_eq!(s.line(), "正常 · 上次看 12/20 14:00 · 至少 2 個檔待整理");
        let s = src(
            json!({"id": 2, "kind": "site", "url": "https://a.com/x", "enabled": false,
            "status": "blocked", "error": "站方擋", "pending_changes": {"initial": true}}),
        );
        assert_eq!(s.line(), "站方擋抓取，不繞");
        assert_eq!(s.badge().text, "停用");
        assert_eq!(s.problem(), Some("站方擋"));
        // 程式的英文例外不照貼
        for (raw, shown) in [
            (
                "ReadTimeout: The read operation timed out",
                "對方太久沒回應，下次再試",
            ),
            (
                "ConnectError: [Errno 111] Connection refused",
                "抓的時候出錯，下次再試",
            ),
            ("RuntimeError: boom", "抓的時候出錯，下次再試"),
            ("ValueError: 轉址到別的主機，不跟", "轉址到別的主機，不跟"),
            (
                "https://a.com/ 回 403（站方擋機器人）",
                "https://a.com/ 回 403（站方擋機器人）",
            ),
        ] {
            let s = src(
                json!({"id": 1, "kind": "site", "url": "https://a.com", "status": "error", "error": raw}),
            );
            assert_eq!(s.problem(), Some(shown));
        }
        let s = src(
            json!({"id": 6, "kind": "repo", "url": "https://github.com/a/b", "status": "ok",
            "maintenance_warning": "可能沒在維護：最後 commit 2023-01-02"}),
        );
        assert_eq!(s.problem(), Some("可能沒在維護：最後 commit 2023-01-02"));
        // 整理出的頁（#769）：列幾頁，沒標題用路徑最後一段
        let s = src(
            json!({"id": 3, "kind": "repo", "url": "https://github.com/a/b", "status": "ok",
            "pages": [{"slug": "科技/b/mac", "title": "MAC 層"}, {"slug": "科技/b/dma"}]}),
        );
        assert_eq!(s.line(), "正常");
        assert_eq!((s.pages[0].label(), s.pages[1].label()), ("MAC 層", "dma"));
        // 後端送 null 標題、壞掉的一筆、pages 是 null：清單照樣讀得到
        let s = src(
            json!({"id": 4, "kind": "repo", "url": "https://github.com/a/b",
            "pages": [{"slug": "科技/b/x", "title": null}, {"title": "沒 slug"}]}),
        );
        assert_eq!(s.pages.len(), 1);
        assert_eq!(s.pages[0].label(), "x");
        assert!(
            src(json!({"id": 5, "kind": "site", "url": "https://a.com", "pages": null}))
                .pages
                .is_empty()
        );
    }

    #[test]
    fn 看得出還沒整理_整理中_整理完() {
        let b = |extra: Value| {
            let mut v = json!({"id": 1, "kind": "repo", "url": "https://github.com/a/b", "editor": "tech", "status": "ok"});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let b = src(v).badge();
            (b.text, b.look, b.frac)
        };
        let pages = json!([{"slug": "科技/b/mac"}, {"slug": "科技/b"}]);
        for (v, text, look) in [
            // 後端有 work
            (
                json!({"work": {"stage": "unassigned"}}),
                UNASSIGNED,
                Look::Waiting,
            ),
            (
                json!({"work": {"stage": "waiting"}}),
                "排隊等整理",
                Look::Waiting,
            ),
            (
                json!({"work": {"stage": "processing"}}),
                "整理中",
                Look::Running,
            ),
            (
                json!({"work": {"stage": "failed"}}),
                "沒整理成",
                Look::Trouble,
            ),
            (
                json!({"work": {"stage": "done", "live_at": null}}),
                "整理好了，等上站",
                Look::Waiting,
            ),
            (
                json!({"work": {"stage": "done", "live_at": "2026-12-20T06:00:00Z"}, "pages": pages}),
                "整理完 · 2 頁",
                Look::Done,
            ),
            (
                json!({"work": {"stage": "done", "live_at": "2026-12-20T06:00:00Z"}}),
                "整理完",
                Look::Done,
            ),
            (
                json!({"status": "new", "work": {"stage": "checking"}}),
                "比對中",
                Look::Running,
            ),
            (
                json!({"kind": "site", "url": "https://a.com", "status": "new", "work": {"stage": "checking"}}),
                "抓網頁中",
                Look::Running,
            ),
            // 停用了、手上那輪還在整理：照寫整理中
            (
                json!({"enabled": false, "work": {"stage": "processing"}}),
                "整理中",
                Look::Running,
            ),
            (json!({"enabled": false, "pages": pages}), "停用", Look::Off),
            // 舊後端沒有 work，或壞掉：從頁、改動推
            (json!({"pages": pages}), "整理完 · 2 頁", Look::Done),
            (
                json!({"pages": pages, "work": "壞掉"}),
                "整理完 · 2 頁",
                Look::Done,
            ),
            (
                json!({"pages": pages, "pending_changes": {"files": ["a"]}}),
                "有新改動，等整理",
                Look::Waiting,
            ),
            (
                json!({"pending_changes": {"initial": true}}),
                "還沒整理",
                Look::Waiting,
            ),
            (json!({"editor": null}), UNASSIGNED, Look::Waiting),
            (json!({"status": "error"}), "抓不到", Look::Trouble),
        ] {
            assert_eq!(b(v.clone()), (text.to_owned(), look, None), "{v}");
        }
        assert_eq!(
            b(
                json!({"work": {"stage": "processing", "progress": {"done": 2, "total": 8, "label": "mac"}}})
            ),
            ("整理中 2/8".to_owned(), Look::Running, Some(0.25))
        );
        assert_eq!(
            b(json!({"kind": "site", "url": "https://a.com",
                "work": {"stage": "checking", "progress": {"done": 12, "total": 48}}})),
            ("抓網頁 12/48".to_owned(), Look::Running, Some(0.25))
        );
        // 還不知道總數（後端給 null）：寫抓到第幾頁；一頁都還沒有就只寫在抓
        for (done, text) in [(12, "抓網頁 12"), (0, "抓網頁中")] {
            assert_eq!(
                b(json!({"kind": "site", "url": "https://a.com",
                    "work": {"stage": "checking", "progress": {"done": done, "total": null}}})),
                (text.to_owned(), Look::Running, None)
            );
        }
        // 切成單元的（#827）：單元之間在排隊也看得到做完幾個
        let units = |stage: &str, done: u32| json!({"work": {"stage": stage, "progress": {"done": done, "total": 4, "phase": "units"}}});
        assert_eq!(
            b(units("processing", 1)),
            ("整理中 1/4 單元".to_owned(), Look::Running, Some(0.25))
        );
        assert_eq!(
            b(units("waiting", 1)),
            (
                "排隊中 · 做完 1/4 單元".to_owned(),
                Look::Waiting,
                Some(0.25)
            )
        );
        assert_eq!(
            b(units("waiting", 0)),
            ("排隊等整理".to_owned(), Look::Waiting, None)
        );
        // 全部略過：不會有頁，不寫等上站；之後有新改動再照等整理
        let skipped = |pending: Value| {
            json!({"id": 1, "kind": "repo", "url": "https://github.com/a/b", "editor": "tech", "status": "ok",
            "pending_changes": pending, "pages": [],
            "work": {"stage": "done", "live_at": null, "units": {"done": 0, "total": 0, "failed": 0},
                "coverage": [{"key": "a", "title": "測試", "mode": "skip", "state": "skipped", "reason": "只有測試"}]}})
        };
        assert_eq!(
            b(skipped(Value::Null)),
            ("看過了，全部略過".to_owned(), Look::Off, None)
        );
        assert_eq!(
            b(skipped(json!({"files": ["a"]}))),
            ("有新改動，等整理".to_owned(), Look::Waiting, None)
        );
        assert_eq!(
            src(skipped(Value::Null)).cover_label().as_deref(),
            Some("涵蓋表：細寫 0、略過 1")
        );
        // 沒整理成的原因
        let s = src(
            json!({"id": 1, "kind": "repo", "url": "https://github.com/a/b", "status": "ok",
            "work": {"stage": "failed", "error": "太大"}, "pages": pages}),
        );
        assert_eq!(s.problem(), Some("太大"));
        // 「看 Wiki」開最上層那頁；沒有頁就沒有鈕
        assert_eq!(s.front(), Some("科技/b"));
        assert_eq!(
            src(json!({"id": 1, "kind": "repo", "url": "https://github.com/a/b"})).front(),
            None
        );
        // 有在等、在整理的才自動重讀，只看自己那個分頁
        let l = Listing::from_value(json!([
            {"id": 1, "kind": "repo", "url": "https://github.com/a/b", "work": {"stage": "processing"}},
            {"id": 2, "kind": "site", "url": "https://a.com", "status": "ok", "pages": pages}
        ]))
        .unwrap();
        assert_eq!(
            (l.poll_secs("repo"), l.poll_secs("site")),
            (Some(POLL_SECS), None)
        );
        // 都還在等：慢慢讀
        let l = Listing::from_value(json!([{"id": 1, "kind": "repo", "url": "https://github.com/a/b", "work": {"stage": "queued"}}])).unwrap();
        assert_eq!(l.poll_secs("repo"), Some(WAIT_SECS));
    }

    #[test]
    fn 分頁只收自己那種() {
        assert_eq!(
            parse_for("https://github.com/a/b", "repo").unwrap().kind,
            "repo"
        );
        assert_eq!(
            parse_for("https://github.com/a/b", "site").unwrap_err(),
            "這是 repo 的網址，到「原始碼」分頁登記"
        );
        assert_eq!(
            parse_for("https://a.com/", "repo").unwrap_err(),
            "這是網站的網址，到「網站」分頁登記"
        );
        assert_eq!((tab_label("repo"), tab_label("site")), ("原始碼", "網站"));
    }
}
