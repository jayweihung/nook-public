//! 老師想加的書（網頁教室的書單：BookList、BookRow、bookStage.ts 照搬）：每一本走到哪、說什麼、能按什麼、按下去怎麼送。
//! 讀 `GET /knowledge/agents?view=class` 的 books、skipped_books（後端 tutor_books.listing／skipped_list，Nook 的 library:read 金鑰只讀得到這個 view），
//! 篩出那位老師的；不讀缺口帳（`/tutor/{t}/gaps`）：沒有現行課綱的老師那裡是空的，提的書就看不到；
//! 動作是 `POST /knowledge/agents/books/{id}/{approve|skip|unskip|search|choose|retry}`，409 的原因照原話給站長看。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{check_detail, ApiError, Client, Result};

/// 走到哪一步（後端 tutor_books._stage）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Stage {
    /// 等批准（要下載的＝還沒找檔）
    #[default]
    Pending,
    Searching,
    /// 找到候選，等挑一個檔
    Choose,
    /// 找不到檔
    Empty,
    Downloading,
    Stuck,
    Failed,
    /// 已在書庫、還沒排整理
    Ready,
    Queued,
    Ingesting,
    IngestFailed,
    Done,
}

impl Stage {
    fn parse(s: &str) -> Option<Stage> {
        Some(match s {
            "pending" => Stage::Pending,
            "searching" => Stage::Searching,
            "choose" => Stage::Choose,
            "empty" => Stage::Empty,
            "downloading" => Stage::Downloading,
            "stuck" => Stage::Stuck,
            "failed" => Stage::Failed,
            "ready" => Stage::Ready,
            "queued" => Stage::Queued,
            "ingesting" => Stage::Ingesting,
            "ingest_failed" => Stage::IngestFailed,
            "done" => Stage::Done,
            _ => return None,
        })
    }

    /// 書已經在書庫了
    fn in_library(self) -> bool {
        matches!(
            self,
            Stage::Ready | Stage::Queued | Stage::Ingesting | Stage::IngestFailed | Stage::Done
        )
    }
}

/// 那幾句的語氣（同網頁 Tone）：要你處理、壞了、有人在做、做完、排著但沒人在做
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Todo,
    Bad,
    Busy,
    Ok,
    Hold,
}

/// 送出去的動作；Choose 帶候選的第幾筆（後端只收索引，不收網址）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Approve,
    Skip,
    Unskip,
    Search,
    Choose(usize),
    Retry,
}

impl Act {
    /// 網址最後一段
    pub fn name(self) -> &'static str {
        match self {
            Act::Approve => "approve",
            Act::Skip => "skip",
            Act::Unskip => "unskip",
            Act::Search => "search",
            Act::Choose(_) => "choose",
            Act::Retry => "retry",
        }
    }

    pub fn parse(name: &str, index: usize) -> Option<Act> {
        Some(match name {
            "approve" => Act::Approve,
            "skip" => Act::Skip,
            "unskip" => Act::Unskip,
            "search" => Act::Search,
            "choose" => Act::Choose(index),
            "retry" => Act::Retry,
            _ => return None,
        })
    }

    /// 沒成功那一句的開頭：講出動到哪裡
    fn fail_text(self) -> &'static str {
        match self {
            Act::Approve => "沒排成",
            Act::Skip => "沒標成不用",
            Act::Unskip => "沒改成要用",
            Act::Search => "搜尋檔案沒成功",
            Act::Choose(_) => "下載沒成功",
            Act::Retry => "重試沒成功",
        }
    }

    /// 送出去、還沒回來時那一列寫的
    pub fn busy_text(self) -> &'static str {
        match self {
            Act::Approve => "排進整理中…",
            Act::Skip => "標成不用…",
            Act::Unskip => "改成要用…",
            Act::Search => "送出搜尋…",
            Act::Choose(_) => "送出下載中…",
            Act::Retry => "重試中…",
        }
    }
}

/// 一顆鈕；act 是 None＝攤開找到的檔（不送請求）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub act: Option<Act>,
    pub label: String,
}

impl Key {
    fn send(act: Act, label: &str) -> Key {
        Key {
            act: Some(act),
            label: label.into(),
        }
    }

    /// 不用這本、攤開檔：次要的鈕
    pub fn quiet(&self) -> bool {
        matches!(self.act, None | Some(Act::Skip))
    }
}

pub const SKIP_LABEL: &str = "不用這本上課";
pub const UNSKIP_LABEL: &str = "還是要用這本上課";
pub const EXACT_PENDING: &str = "老師正在查這本書是哪一冊、哪一版、ISBN · 查完才開始找檔";

/// 找到的一個檔（公開講義另外有 host、why）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Candidate {
    #[serde(default)]
    pub source: Option<crate::anna::Source>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub why: Option<String>,
    /// 檔名裡有老師查到的 ISBN
    #[serde(default)]
    pub isbn: Option<bool>,
}

/// 老師查到的精確資料（查不到的欄是空字串）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Exact {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    volume: Option<String>,
    #[serde(default)]
    edition: Option<String>,
    #[serde(default)]
    publisher: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    isbn: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Ahead {
    #[serde(default)]
    name: String,
    #[serde(default)]
    doing: bool,
}

/// 整理中做到哪（runner 回報）
#[derive(Debug, Clone, Default, Deserialize)]
struct Progress {
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    done: Option<f64>,
    #[serde(default)]
    total: Option<f64>,
}

/// 一本（後端 tutor_books.listing 的一筆）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Book {
    pub id: i64,
    pub title: String,
    #[serde(default)]
    pub author: Option<String>,
    /// library 書庫已有｜new 要下載｜resource 公開講義｜page 網頁短文
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    unit_no: Option<i64>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default, rename = "stage")]
    stage_raw: Option<String>,
    #[serde(skip)]
    pub stage: Stage,
    /// 只有書名相符，不能當成老師已選的書，也不能混入下載候選。
    #[serde(skip)]
    shelf_hints: Vec<String>,
    #[serde(default)]
    todo: Option<bool>,
    #[serde(default)]
    pub candidates: Vec<Candidate>,
    #[serde(default)]
    chosen: Option<usize>,
    #[serde(default)]
    exact: Option<Exact>,
    #[serde(default)]
    exact_pending: Option<bool>,
    #[serde(default)]
    auto: Option<bool>,
    #[serde(default)]
    origin: Option<String>,
    #[serde(default)]
    started: Option<bool>,
    #[serde(default)]
    ahead: Option<usize>,
    #[serde(default)]
    ahead_items: Option<Vec<Ahead>>,
    #[serde(default)]
    seats: Option<Vec<String>>,
    #[serde(default)]
    editor: Option<String>,
    #[serde(default)]
    wait: Option<String>,
    #[serde(default)]
    queue_full: bool,
    #[serde(default)]
    progress: Option<Progress>,
    /// 下載額度用完：候選看得到、不能下載
    #[serde(default)]
    pub blocked: Option<String>,
}

fn some(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.is_empty())
}

impl Book {
    /// 讀不懂的一筆（缺 id、書名，或不認得的階段）就不列：按鈕對不上會送錯
    fn parse(v: &Value) -> Option<Book> {
        let mut b: Book = serde_json::from_value(v.clone()).ok()?;
        b.stage = match b.stage_raw.as_deref() {
            Some(s) => Stage::parse(s)?,
            // 舊後端沒有 stage：只有等批准和下載失敗
            None if b.status == "failed" => Stage::Failed,
            None => Stage::Pending,
        };
        if b.kind == "new" && !b.stage.in_library() {
            b.shelf_hints = arr(&v["shelf_matches"])
                .iter()
                .filter_map(|m| {
                    let title = m["title"].as_str()?.trim();
                    let id = m["document_id"].as_u64()?;
                    if title.is_empty() || id == 0 {
                        return None;
                    }
                    let state = match m["stage"].as_str() {
                        Some("done") => " · 已進 Wiki",
                        Some("queued") => " · 已排入整理",
                        Some("ingesting") => " · 整理中",
                        _ => "",
                    };
                    Some(format!("《{title}》 · 館藏 {id}{state}"))
                })
                .collect();
        }
        Some(b)
    }

    /// 要站長動手的（後端 TODO_STAGES）
    pub fn todo(&self) -> bool {
        self.todo.unwrap_or(true)
    }

    fn exact_pending(&self) -> bool {
        self.exact_pending == Some(true) && self.stage == Stage::Pending && self.kind == "new"
    }

    pub fn tone(&self) -> Tone {
        if self.exact_pending() {
            return Tone::Busy;
        }
        match self.stage {
            Stage::Queued if some(&self.wait).is_some() => Tone::Hold,
            Stage::Pending | Stage::Choose | Stage::Empty => Tone::Todo,
            Stage::Failed | Stage::Stuck | Stage::IngestFailed => Tone::Bad,
            Stage::Searching | Stage::Downloading | Stage::Queued | Stage::Ingesting => Tone::Busy,
            Stage::Done => Tone::Ok,
            Stage::Ready => Tone::Hold,
        }
    }

    // 舊書籍候選只有 Anna。講義與網頁的出處仍顯示原網站。
    fn book_source(&self, c: &Candidate) -> Option<&'static str> {
        (self.kind == "new").then(|| c.source.unwrap_or_default().name())
    }

    /// 哪來的 · 哪一種 · 哪個網站 · 補第幾單元（一行）
    pub fn meta(&self) -> String {
        let web = matches!(self.kind.as_str(), "resource" | "page");
        let origin = (self.origin.as_deref())
            .filter(|o| !web || *o == "weekly")
            .map(|o| match o {
                "syllabus" => "課綱的參考書",
                "ask" => "舉手時找不到答案，老師另外找的",
                "weekly" => "老師這週在外面找到的新東西",
                _ => "老師另外想加的",
            });
        let kind = match self.kind.as_str() {
            "library" => "書庫已有",
            "resource" => "公開的課程講義（老師在網路上找的 PDF）",
            "page" => "網頁短文（老師在網路上找的官方公告、文件改版；只留正文存進書庫）",
            _ if self.stage.in_library() => "下載好了，在書庫",
            _ if !self.shelf_hints.is_empty() => "有同名館藏",
            _ => "要下載",
        };
        let host = web
            .then(|| {
                let c =
                    (self.chosen.and_then(|i| self.candidates.get(i))).or(self.candidates.first());
                c.and_then(|c| some(&c.host))
            })
            .flatten();
        let unit = self.unit_no.map(|n| format!("老師想拿來補第 {n} 單元"));
        let parts = [
            origin.map(str::to_owned),
            Some(kind.into()),
            host.or_else(|| {
                self.chosen
                    .and_then(|i| self.book_source(self.candidates.get(i)?))
            })
            .map(str::to_owned),
            unit,
        ];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }

    /// 「要找的是：書名（冊）· 版次 · 出版社 · 語言 · ISBN …」；老師沒查到就沒有
    pub fn exact_line(&self) -> Option<String> {
        let x = self.exact.as_ref()?;
        let name = match (some(&x.title), some(&x.volume)) {
            (Some(t), Some(v)) if !t.contains(v) => format!("{t}（{v}）"),
            (Some(t), _) => t.into(),
            (None, Some(v)) => format!("第 {v} 冊"),
            (None, None) => String::new(),
        };
        let isbn = some(&x.isbn).map(|i| format!("ISBN {i}"));
        let parts: Vec<String> = [
            Some(name),
            x.edition.clone(),
            x.publisher.clone(),
            x.language.clone(),
            isbn,
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
        (!parts.is_empty()).then(|| format!("要找的是：{}", parts.join(" · ")))
    }

    /// 整理中做到幾 %；不知道總共幾步就沒有
    fn pct(&self) -> Option<i64> {
        let p = self
            .progress
            .as_ref()
            .filter(|_| self.stage == Stage::Ingesting)?;
        let total = p.total.filter(|t| *t > 0.)?;
        Some(
            (100. * p.done.unwrap_or(0.) / total)
                .round()
                .clamp(0., 100.) as i64,
        )
    }

    /// 現在怎樣，一句一件事（同網頁 stageParts）
    pub fn lines(&self) -> Vec<String> {
        if self.exact_pending() {
            return vec![EXACT_PENDING.into()];
        }
        let picked = self.chosen.and_then(|i| self.candidates.get(i));
        let who = some(&self.editor).unwrap_or("編纂");
        let stopped: Vec<String> = some(&self.wait).map_or(vec![], |w| {
            let parts = w.split(" · ").enumerate();
            parts
                .map(|(i, x)| {
                    if i == 0 {
                        format!("{who}{x}")
                    } else {
                        x.into()
                    }
                })
                .collect()
        });
        // 編纂停著時按之前就講：現在按只會先排著
        let later = |first: String| {
            let mut v = vec![first];
            if !stopped.is_empty() {
                v.extend(stopped.iter().cloned());
                v.push("現在按會先排著，到時候自己開始".into());
            }
            v
        };
        let auto = self.auto == Some(true);
        let n = self.candidates.len();
        let mut lines = match self.stage {
            Stage::Pending if self.kind == "library" => {
                later(format!("書庫已有 · 按「用這本上課」排給{who}整理進 wiki（不會下載）"))
            }
            Stage::Pending if !self.shelf_hints.is_empty() => {
                vec!["可以繼續搜尋，挑檔後才會下載".into()]
            }
            Stage::Pending => {
                vec!["書庫沒有 · 先搜尋可下載的檔（這一步只列出候選，不會下載；你挑一個檔才下載）".into()]
            }
            Stage::Searching => {
                let mut v = vec!["排隊搜尋中 · 輪到就找，找到的檔會自己出現在這裡（不會下載）。可以先離開".into()];
                // 被來源擋了一次，後端晚一點自己再試
                v.extend(some(&self.error).map(|e| format!("{e}，你不用做什麼")));
                v
            }
            Stage::Choose => vec![match self.kind.as_str() {
                "resource" => format!("老師找到 {n} 份公開講義 · 挑一份才下載（下載完進書庫，你按「整理進 wiki」才整理）"),
                "page" => format!("老師找到 {n} 篇網頁短文 · 挑一份才下載（下載完進書庫，你按「整理進 wiki」才整理）"),
                _ => format!("找到 {n} 個檔 · 挑一個才下載"),
            }],
            Stage::Empty if !self.shelf_hints.is_empty() => {
                vec!["這次找不到檔，可以改書名或作者再找".into()]
            }
            Stage::Empty => vec![
                "書庫沒有 · 這個書名找不到檔，可以改書名或作者再找，或按「不用這本上課」".into(),
            ],
            Stage::Downloading => {
                let file = picked.map(|c| {
                    let f = c.format.as_deref().unwrap_or("").to_uppercase();
                    [f, c.size.clone().unwrap_or_default()]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                });
                let file = file.filter(|f| !f.is_empty()).map(|f| format!("（{f}）"));
                let mut v = vec![format!(
                    "{}{}{}",
                    if auto { "書名與作者都對得上 · 自動" } else { "已挑檔 · " },
                    if self.started == Some(false) { "排隊等下載" } else { "下載中" },
                    file.unwrap_or_default()
                )];
                // 上一個檔是掃描圖片、自動換了這一筆
                v.extend(some(&self.error).map(|e| format!("{e}，你不用做什麼")));
                v
            }
            Stage::Ready if self.queue_full => {
                let mut lines = vec![format!("已在書庫 · {who}的整理佇列已滿，尚未排入")];
                lines.extend(stopped);
                lines
            }
            Stage::Ready => later(format!(
                "已在書庫 · 還沒整理進 wiki · 要整理時按「整理進 wiki」排給{who}"
            )),
            Stage::Stuck => {
                vec![format!("下載卡住了：{}", some(&self.error).unwrap_or("沒有回應"))]
            }
            Stage::Failed => vec![match some(&self.error) {
                Some(e) if e.contains("掃描圖片") => format!("找不到能用的檔：{e}"),
                e => format!("下載失敗：{}", e.unwrap_or("原因不明")),
            }],
            Stage::Queued => {
                let mut v = if stopped.is_empty() {
                    let a = if auto { "自動下載好了 · " } else { "" };
                    vec![format!("{a}你按了整理，排給{who}了")]
                } else {
                    stopped
                };
                let seats = self.seats.as_deref().unwrap_or_default();
                v.push(match self.ahead.unwrap_or(0) {
                    0 if !seats.is_empty() => format!(
                        "輪到這本了，在等空位（同時最多兩位編纂在整理，現在是 {}）",
                        seats.join("；")
                    ),
                    0 => "下一個就輪到這本".into(),
                    a => {
                        let names = queue_names(self.ahead_items.as_deref().unwrap_or_default(), a);
                        let names = if names.is_empty() { format!("{a} 件") } else { names };
                        format!("這本排第 {}（前面：{names}）", a + 1)
                    }
                });
                v.push("你不用做什麼".into());
                v
            }
            // shortcut: 步驟名照後端原字（網頁 stepWords 換成白話），整理中的書少；要白話時再搬 stepWords
            Stage::Ingesting => {
                let pct = self.pct().map(|p| format!("（{p}%）")).unwrap_or_default();
                let label = (self.progress.as_ref()).and_then(|p| some(&p.label));
                vec![format!("{who}整理中{pct}{}", label.map(|l| format!(" · {l}")).unwrap_or_default())]
            }
            Stage::IngestFailed => {
                vec![format!("整理沒成功：{}", some(&self.error).unwrap_or("原因不明"))]
            }
            Stage::Done => match some(&self.wait) {
                Some(w) => std::iter::once("整理完成".into()).chain(w.split(" · ").map(str::to_owned)).collect(),
                None => vec!["整理完成 · 已進 wiki".into()],
            },
        };
        if !self.shelf_hints.is_empty() {
            lines.push("書庫有同名書，請核對作者、版次和冊次".into());
            lines.extend(self.shelf_hints.iter().cloned());
        }
        lines
    }

    /// 接成一行（最近處理的那幾本）
    pub fn text(&self) -> String {
        format!("{} · {}", self.title, self.lines().join(" · "))
    }

    /// 下載失敗、卡住：候選要按「換一個檔」才攤開
    fn broke(&self) -> bool {
        matches!(self.stage, Stage::Failed | Stage::Stuck)
    }

    /// 找到的檔攤開給他挑：等挑檔時一直開著；失敗、卡住按了「換一個檔」（picking）才開
    pub fn candidates_open(&self, picking: bool) -> bool {
        !self.candidates.is_empty() && (self.stage == Stage::Choose || (self.broke() && picking))
    }

    /// 等挑檔時就攤開的（不用按「換一個檔」）
    pub fn candidates_always(&self) -> bool {
        self.candidates_open(false)
    }

    /// 一個檔的兩行：書名；作者 · 語言 · 格式 · 大小 · 網站 · ISBN 對得上 · 上次試的
    pub fn candidate_text(&self, i: usize) -> Option<(String, String)> {
        let c = self.candidates.get(i)?;
        let title = some(&c.title).unwrap_or("（沒有書名）").to_owned();
        let up = |s: &Option<String>| s.as_deref().unwrap_or("").to_uppercase();
        let spec: Vec<String> = [
            up(&c.language),
            up(&c.format),
            c.size.clone().unwrap_or_default(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
        let spec = if spec.is_empty() {
            "格式不明".into()
        } else {
            spec.join(" · ")
        };
        let mut d: Vec<String> = self
            .book_source(c)
            .into_iter()
            .chain(some(&c.author))
            .map(str::to_owned)
            .collect();
        d.push(spec);
        d.extend(some(&c.host).map(str::to_owned));
        if c.isbn == Some(true) {
            d.push("ISBN 對得上".into());
        }
        if self.broke() && self.chosen == Some(i) {
            d.push("上次試的".into());
        }
        Some((title, d.join(" · ")))
    }

    /// 這一步能按的（同網頁 bookButtons，不用這本排最後）。等挑檔時檔已經攤開，不另外給「挑檔」
    pub fn keys(&self) -> Vec<Key> {
        if !self.todo() && self.stage != Stage::Ready {
            return vec![];
        }
        let skip = Key::send(Act::Skip, SKIP_LABEL);
        let pick = |l: &str| Key {
            act: None,
            label: l.into(),
        };
        let n = self.candidates.len();
        match self.stage {
            Stage::Pending if self.kind == "library" => {
                vec![Key::send(Act::Approve, "用這本上課"), skip]
            }
            Stage::Pending => vec![Key::send(Act::Search, "搜尋可下載的檔"), skip],
            Stage::Choose => vec![skip],
            Stage::Empty => vec![Key::send(Act::Search, "再找一次"), skip],
            // 改版前留下來的失敗（那時沒有候選）：只能重新找
            Stage::Failed | Stage::Stuck if n == 0 && self.kind == "new" => {
                vec![Key::send(Act::Search, "搜尋可下載的檔"), skip]
            }
            Stage::Failed | Stage::Stuck if n == 0 => vec![skip],
            Stage::Failed | Stage::Stuck => {
                let retry = (self.chosen.is_some() && self.blocked.is_none())
                    .then(|| Key::send(Act::Retry, "重試"));
                retry.into_iter().chain([pick("換一個檔"), skip]).collect()
            }
            Stage::IngestFailed => vec![Key::send(Act::Retry, "重新排入整理"), skip],
            Stage::Ready => vec![Key::send(Act::Retry, "整理進 wiki"), skip],
            _ => vec![],
        }
    }
}

/// 一串名字：最多列 3 個，其餘寫「…等 n 件」；正在整理的標出來
fn queue_names(items: &[Ahead], total: usize) -> String {
    let shown: Vec<String> = (items.iter().take(3))
        .map(|x| format!("{}{}", x.name, if x.doing { "（正在整理）" } else { "" }))
        .collect();
    let more = if total > shown.len() && !shown.is_empty() {
        format!(" …等 {total} 件")
    } else {
        String::new()
    };
    shown.join("、") + &more
}

/// 說過不用的一本
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Skipped {
    pub id: i64,
    pub title: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    unit_no: Option<i64>,
}

impl Skipped {
    /// 書名 / 作者 · 書庫已有 · 原本要補第幾單元
    pub fn text(&self) -> String {
        let by = some(&self.author)
            .map(|a| format!(" / {a}"))
            .unwrap_or_default();
        let kind = if self.kind == "library" {
            "書庫已有"
        } else {
            "要下載"
        };
        let unit = self
            .unit_no
            .map(|n| format!(" · 原本要補第 {n} 單元"))
            .unwrap_or_default();
        format!("{}{by} · {kind}{unit}", self.title)
    }
}

/// 一位老師的書單
#[derive(Debug, Clone, Default)]
pub struct Books {
    /// 照提的先後
    pub books: Vec<Book>,
    /// 最近說不用的在前
    pub skipped: Vec<Skipped>,
}

fn arr(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

impl Books {
    /// 教室總覽（view=class）裡這位老師的書：books 照提的先後，skipped_books 照後端（最近說不用的在前）；壞的跳過
    pub fn from_class(v: &Value, tutor: &str) -> Books {
        let mine = |x: &&Value| x["tutor"].as_str() == Some(tutor);
        let mut books: Vec<Book> = arr(&v["books"])
            .iter()
            .filter(mine)
            .filter_map(Book::parse)
            .collect();
        books.sort_by_key(|b| b.id);
        let skipped = (arr(&v["skipped_books"]).iter())
            .filter(mine)
            .filter_map(|s| serde_json::from_value(s.clone()).ok())
            .collect();
        Books { books, skipped }
    }

    pub fn is_empty(&self) -> bool {
        self.books.is_empty() && self.skipped.is_empty()
    }

    /// 還沒整理完的
    pub fn active(&self) -> impl Iterator<Item = &Book> {
        self.books.iter().filter(|b| b.stage != Stage::Done)
    }

    /// 最近整理完的（後端只留幾天）
    pub fn recent(&self) -> impl Iterator<Item = &Book> {
        self.books.iter().filter(|b| b.stage == Stage::Done)
    }

    /// 標題底下那一句、是不是有等你的；沒有還沒整理完的就沒有
    pub fn summary(&self) -> Option<(String, bool)> {
        let active: Vec<_> = self.active().collect();
        if active.is_empty() {
            return None;
        }
        let n = active.iter().filter(|b| b.todo()).count();
        Some(if n > 0 {
            (format!("{n} 本書等你處理"), true)
        } else if active.iter().any(|b| b.stage == Stage::Ready) {
            ("有書尚未排入整理".into(), false)
        } else {
            ("都在處理中，不用你動手".into(), false)
        })
    }

    /// 收起來的「不用的書」那一行
    pub fn skipped_head(&self) -> String {
        format!(
            "不用的書（{} 本）· 你說過不用來上課的，書庫裡的書都還在",
            self.skipped.len()
        )
    }
}

/// 有中文才是寫給人看的（FastAPI 預設的「Not Found」不是）
fn readable(s: &str) -> bool {
    s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// 沒成功那一句：「沒排成：後端講的原因」（同網頁 reqError）
pub fn book_failure(act: Act, e: &ApiError) -> String {
    format!("{}：{}", act.fail_text(), book_why(e))
}

fn book_why(e: &ApiError) -> String {
    match e {
        // 還不收 Nook 金鑰的後端、或舊連結沒有 library:write：不登出，講怎麼辦
        ApiError::Unauthorized | ApiError::Http(401 | 403) | ApiError::Refused(401 | 403, _) => {
            "這個連結還不能處理書單，請到設定按重新連結".into()
        }
        // 後端每把金鑰每分鐘 10 次（六個動作共用）
        ApiError::Http(429) | ApiError::Refused(429, _) => "按太快了，等一分鐘再按".into(),
        ApiError::Refused(_, d) if readable(d) => d.clone(),
        ApiError::Http(404) | ApiError::Refused(404, _) => {
            "這一筆現在不能這樣處理（可能已經處理過了），等它更新成現在的狀態".into()
        }
        ApiError::Network(_) => "連不上伺服器，檢查網路後再按一次".into(),
        _ => "伺服器現在沒辦法處理，稍後再按一次".into(),
    }
}

/// 教室首頁「全部開始找檔」名單上的一本（還沒找檔、按得到「搜尋可下載的檔」的）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suggested {
    pub id: i64,
    pub tutor: String,
    pub title: String,
}

/// 「全部開始找檔」底下那一句
pub const SEARCH_ALL_HINT: &str =
    "只找檔、不會下載；找到的會列在那位老師的書單，你再挑要下載哪一個。";

/// 教室總覽（view=class）裡所有老師的，照提的先後
fn suggested(v: &Value) -> Vec<Suggested> {
    let mut l: Vec<Suggested> = (arr(&v["books"]).iter())
        .filter_map(|x| Some((x["tutor"].as_str()?, Book::parse(x)?)))
        .filter(|(_, b)| b.stage == Stage::Pending && !b.exact_pending())
        .filter(|(_, b)| b.keys().iter().any(|k| k.act == Some(Act::Search)))
        .map(|(tutor, b)| Suggested {
            id: b.id,
            tutor: tutor.into(),
            title: b.title,
        })
        .collect();
    l.sort_by_key(|b| b.id);
    l
}

/// 名單上面那一句；不到兩本就沒有（那位老師底下自己按就好）
pub fn suggested_line(l: &[Suggested]) -> Option<String> {
    (l.len() > 1).then(|| format!("老師建議的 {} 本書還沒找檔", l.len()))
}

/// 再送下一本也一樣會失敗的：按太快（一分鐘 10 次）、斷線、這把金鑰不能處理書單
fn stops(e: &ApiError) -> bool {
    use ApiError::*;
    matches!(
        e,
        Unauthorized | Network(_) | Http(401 | 403 | 429) | Refused(401 | 403 | 429, _)
    )
}

/// 送完要列的每一行、是不是好消息：送成的合成一行，沒送成的照原因併在一起；rest＝半路停下來時，沒送的書、為什麼
fn search_lines(
    got: &[(&str, Option<String>)],
    rest: Option<(Vec<&str>, String)>,
) -> Vec<(String, bool)> {
    let ok = got.iter().filter(|(_, e)| e.is_none()).count();
    let mut out: Vec<(String, bool)> = vec![];
    if ok > 0 {
        out.push((
            format!("開始找 {ok} 本的檔了：一本一本找，要等一陣子，找到會列在那位老師的書單"),
            true,
        ));
    }
    let mut bad: Vec<(&str, Vec<&str>)> = vec![];
    for (t, e) in got {
        let Some(e) = e else { continue };
        match bad.iter_mut().find(|(w, _)| w == e) {
            Some((_, l)) => l.push(t),
            None => bad.push((e, vec![t])),
        }
    }
    out.extend((bad.into_iter()).map(|(e, l)| (format!("《{}》{e}", l.join("》《")), false)));
    out.extend(rest.map(|(l, why)| {
        let (n, l) = (l.len(), l.join("》《"));
        (format!("還剩 {n} 本沒送（《{l}》）：{why}"), false)
    }));
    out
}

impl Client {
    /// 所有老師建議、還沒找檔的書
    pub fn suggested_books(&self) -> Result<Vec<Suggested>> {
        Ok(suggested(&self.book_lists()?))
    }

    /// 一本一本送「搜尋可下載的檔」（只列候選，不下載）；一本沒成功不擋別本；
    /// 再送也一樣會失敗的（按太快、斷線、沒權限）就停。回要列的每一行
    pub fn search_all(&self, l: &[Suggested]) -> Vec<(String, bool)> {
        let (mut got, mut rest) = (vec![], None);
        for (i, b) in l.iter().enumerate() {
            let e = self.book_act(b.id, Act::Search).err();
            if let Some(e) = e.as_ref().filter(|e| stops(e)) {
                let left = l[i..].iter().map(|b| b.title.as_str()).collect();
                rest = Some((left, book_why(e)));
                break;
            }
            got.push((b.title.as_str(), e.map(|e| book_failure(Act::Search, &e))));
        }
        search_lines(&got, rest)
    }

    /// 只要書單那兩塊：整份連每位老師最新一堂的全文，有幾百 KB
    fn book_lists(&self) -> Result<Value> {
        let q = [
            ("view", "class".into()),
            ("fields", "books,skipped_books".into()),
        ];
        self.get_json("/knowledge/agents", &q)
    }

    /// 一位老師想加的書
    pub fn tutor_books(&self, tutor: &str) -> Result<Books> {
        Ok(Books::from_class(&self.book_lists()?, tutor))
    }

    /// 對一本書送一個動作；搜尋照老師給的書名＋作者
    pub fn book_act(&self, id: i64, act: Act) -> Result<()> {
        let body = match act {
            Act::Choose(i) => serde_json::json!({ "index": i }),
            _ => serde_json::json!({}),
        };
        let path = format!("/knowledge/agents/books/{id}/{}", act.name());
        self.post(&path, &body).and_then(check_detail).map(|_| ())
    }

    /// 改書名、作者再找（找不到檔時）；字先用 [`search_words`] 整理過
    pub fn book_search(&self, id: i64, title: &str, author: &str) -> Result<()> {
        let path = format!("/knowledge/agents/books/{id}/search");
        let body =
            serde_json::json!({ "title": title, "author": (!author.is_empty()).then_some(author) });
        self.post(&path, &body).and_then(check_detail).map(|_| ())
    }
}

/// 改關鍵詞再找的兩格：去掉前後空白，書名不能空；超過後端上限（書名 300、作者 200 字）截掉
pub fn search_words(title: &str, author: &str) -> Option<(String, String)> {
    let cut = |s: &str, n: usize| s.trim().chars().take(n).collect::<String>();
    let t = cut(title, 300);
    (!t.is_empty()).then(|| (t, cut(author, 200)))
}

/// 缺口帳（GET /knowledge/agents/tutor/{t}/gaps，老師上一次看缺口時記的）：沒教材的節靠哪本書補、找不到教材的節、拿掉的節
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Gaps {
    #[serde(default)]
    checked_at: Option<String>,
    #[serde(default)]
    sections: GapCount,
    #[serde(default)]
    pub books: Vec<GapBook>,
    #[serde(default)]
    pub stuck: Vec<GapSection>,
    #[serde(default)]
    pub dropped: Vec<GapSection>,
    #[serde(default)]
    week: Week,
    /// 舊後端沒有：整塊摘要不畫
    #[serde(default)]
    summary: Option<Summary>,
    #[serde(default)]
    todo: Option<Todo>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct GapCount {
    #[serde(default)]
    gap: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Week {
    #[serde(default)]
    filled: usize,
    #[serde(default)]
    books_done: usize,
    #[serde(default)]
    reread: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Summary {
    #[serde(default)]
    approve: usize,
    #[serde(default)]
    ingest: usize,
    #[serde(default)]
    download: usize,
    #[serde(default)]
    picked: usize,
    #[serde(default)]
    busy: usize,
    #[serde(default)]
    stuck: usize,
}

/// 這一科等你的事（後端 tutor.todo；網頁、課程選單同一個數）
#[derive(Debug, Clone, Default, Deserialize)]
struct Todo {
    #[serde(default)]
    counts: std::collections::HashMap<String, usize>,
    #[serde(default)]
    nag: usize,
}

/// 補缺口的一本書
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GapBook {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    author: Option<String>,
    /// 補的是哪幾節（課綱的 section key）
    #[serde(default)]
    pub keys: Vec<String>,
    #[serde(default)]
    covers: usize,
    #[serde(default)]
    suggestion_id: Option<i64>,
    /// 這本書在書單裡的那一筆：有就用書單同一組鈕
    #[serde(default, deserialize_with = "one_book")]
    pub book: Option<Book>,
    /// 這本找不到檔時，老師建議、已經找到檔的替代書
    #[serde(default, deserialize_with = "some_books")]
    pub alts: Vec<Book>,
    /// 書庫已有、還在等你按：可以整批排
    #[serde(default)]
    approvable: bool,
    #[serde(default)]
    state_text: Option<String>,
}

fn one_book<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Book>, D::Error> {
    Ok(Option::<Value>::deserialize(d)?
        .as_ref()
        .and_then(Book::parse))
}

fn some_books<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<Book>, D::Error> {
    let v = Option::<Vec<Value>>::deserialize(d)?.unwrap_or_default();
    Ok(v.iter().filter_map(Book::parse).collect())
}

/// 找不到教材的節、拿掉的節
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GapSection {
    pub id: i64,
    #[serde(default)]
    pub section: String,
    #[serde(default)]
    no: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    track: String,
    /// 試過什麼，一句一件
    #[serde(default)]
    pub tried: Vec<String>,
}

impl GapSection {
    /// 主題線 · 1.2 節名
    pub fn text(&self) -> String {
        format!("{} · {} {}", self.track, self.no, self.title)
    }
}

impl GapBook {
    /// 節底下那一行（同網頁 SectionGap）
    pub fn head(&self) -> String {
        match self.keys.len().max(self.covers) {
            n if n > 1 => format!(
                "補這一節的書：整本一起處理，同一本也補另外 {} 節，在哪一節按都一樣",
                n - 1
            ),
            _ => "補這一節的書".into(),
        }
    }

    /// 書單裡沒有這一筆時，只寫書名和現在的狀況
    pub fn text(&self) -> String {
        let by = some(&self.author)
            .map(|a| format!(" / {a}"))
            .unwrap_or_default();
        let st = some(&self.state_text)
            .map(|t| format!(" · {t}"))
            .unwrap_or_default();
        format!("{}{by}{st}", self.title)
    }
}

pub const ALTS_HEAD: &str = "這本找不到檔 · 老師建議的替代書：";
pub const STUCK_HEAD: &str = "這一節找不到教材（書和公開講義都找過了），等你決定怎麼辦";
pub const STUCK_HELP: &str = "「老師自己寫」：沒有教材可依，老師用自己知道的內容教，黑板上會寫明；「這一節拿掉」：不排課、不算節數，之後可以放回來；「我指定一本書」：老師會自動找那本書的檔。";
pub const GAP_HINT: &str = "要按的都在那一節底下：地圖上點開標著「沒書」「有書，沒進 wiki」的節。書庫已有的：你按「用這本上課」才排給編纂；要下載的：書名作者對得上會自動下載，對不上的等你挑檔。整理進 wiki 一律等你按。";

impl Gaps {
    /// 補這一節的那本書
    /// 列在節底下的書（那一節還沒有教材才列）：底部書單就不再列一次
    pub fn listed(&self, lacking: &[&str]) -> Vec<i64> {
        (self.books.iter())
            .filter(|b| b.keys.iter().any(|k| lacking.contains(&k.as_str())))
            .flat_map(|b| b.book.iter().chain(&b.alts))
            .map(|b| b.id)
            .collect()
    }

    pub fn book_for(&self, key: &str) -> Option<&GapBook> {
        self.books.iter().find(|b| b.keys.iter().any(|k| k == key))
    }

    /// 這一節是不是找不到教材
    pub fn stuck_for(&self, key: &str) -> Option<&GapSection> {
        self.stuck.iter().find(|s| s.section == key)
    }

    /// 地圖上面那一塊要不要畫（舊後端沒有摘要、或沒缺口也沒拿掉的節就不畫）
    pub fn shown(&self) -> bool {
        self.summary.is_some() && (self.sections.gap > 0 || !self.dropped.is_empty())
    }

    /// 還有缺口時那一行：幾節沒教材、要你按幾件（同網頁 GapSummary）
    pub fn summary_line(&self) -> Option<String> {
        let s = self.summary.as_ref().filter(|_| self.sections.gap > 0)?;
        let mut out = vec![format!("{} 節還沒有教材", self.sections.gap)];
        let n = |k: &str| {
            self.todo
                .as_ref()
                .and_then(|t| t.counts.get(k))
                .copied()
                .unwrap_or(0)
        };
        if let Some(t) = &self.todo {
            let what: Vec<_> = [
                ("decide", "決定用不用 {} 本"),
                ("pick", "挑檔 {} 本"),
                ("retry", "重試 {} 本"),
                ("section", "找不到教材 {} 節"),
                ("start", "按開始 {} 件"),
            ]
            .iter()
            .filter(|(k, _)| n(k) > 0)
            .map(|(k, w)| w.replace("{}", &n(k).to_string()))
            .collect();
            if t.nag > 0 {
                out.push(format!("要你按 {} 件：{}", t.nag, what.join("、")));
            }
            if n("ingest") > 0 {
                out.push(format!(
                    "{} 本在書庫，要整理時按「整理進 wiki」",
                    n("ingest")
                ));
            }
        } else {
            // 舊後端沒有 todo：照摘要的數字講
            let download = match s.picked {
                0 => "本要下載，等你處理".to_owned(),
                n => format!("本要下載，等你處理（其中 {n} 本找到檔、等你挑）"),
            };
            for (c, w) in [
                (s.approve, "本書庫已有，等你按「用這本上課」"),
                (s.ingest, "本已在書庫，等你按「整理進 wiki」"),
                (s.download, download.as_str()),
                (s.stuck, "節找不到教材，等你決定"),
            ] {
                if c > 0 {
                    out.push(format!("{c} {w}"));
                }
            }
        }
        if s.busy > 0 {
            out.push(format!("{} 本書下載或整理中", s.busy));
        }
        Some(out.join(" · "))
    }

    /// 書庫已有、可以整批排進整理的：書單 id、補幾節
    pub fn library(&self) -> (Vec<i64>, usize) {
        let lib: Vec<_> = self.books.iter().filter(|b| b.approvable).collect();
        let ids = lib.iter().filter_map(|b| b.suggestion_id).collect();
        let covers = lib
            .iter()
            .map(|b| {
                if b.keys.is_empty() {
                    b.covers
                } else {
                    b.keys.len()
                }
            })
            .sum();
        (ids, covers)
    }

    /// 這週做了多少、老師上次核對是什麼時候
    pub fn week_line(&self) -> String {
        let w = &self.week;
        let at = (self.checked_at.as_deref()).and_then(tpe_md_hm).map_or(
            "老師還沒核對過（啟用課綱之後幾分鐘內會做）".into(),
            |t| format!("老師上次核對是 {t}"),
        );
        format!(
            "這週：{} 節的教材到了、{} 本書整理完、{} 章排了回原書重讀 · {at}",
            w.filled, w.books_done, w.reread
        )
    }
}

pub fn approve_label(n: usize) -> String {
    format!("書庫已有的 {n} 本全部用來上課")
}

pub fn approve_help(covers: usize) -> String {
    format!("排給編纂整理進 wiki，補 {covers} 節；不會下載任何東西")
}

pub fn approved_text(n: usize) -> String {
    format!("排進整理了 {n} 本，編纂會照順序一本一本做")
}

/// UTC ISO 時間 → 台北的 `M/D HH:MM`（後端 checked_at 帶 +00:00）
fn tpe_md_hm(iso: &str) -> Option<String> {
    let num = |r: std::ops::Range<usize>| iso.get(r)?.parse::<u32>().ok();
    let (y, mut mo, mut d, h, mi) = (
        num(0..4)?,
        num(5..7)?,
        num(8..10)?,
        num(11..13)? + 8,
        num(14..16)?,
    );
    if h >= 24 {
        let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
        let last = [
            31,
            if leap { 29 } else { 28 },
            31,
            30,
            31,
            30,
            31,
            31,
            30,
            31,
            30,
            31,
        ][(mo as usize).checked_sub(1)?.min(11)];
        d += 1;
        if d > last {
            (d, mo) = (1, mo % 12 + 1);
        }
    }
    Some(format!("{mo}/{d} {:02}:{mi:02}", h % 24))
}

/// 找不到教材的一節怎麼辦（POST …/gaps/{id}/resolve）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolve {
    /// 老師自己寫
    Own,
    /// 這一節拿掉（不排課、不算節數，可以放回來）
    Drop,
    /// 我指定一本書：書名、作者（可以空）
    Book(String, String),
    /// 拿掉的節放回來
    Restore,
}

impl Resolve {
    pub fn name(&self) -> &'static str {
        match self {
            Resolve::Own => "own",
            Resolve::Drop => "drop",
            Resolve::Book(..) => "book",
            Resolve::Restore => "restore",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Resolve::Own => "老師自己寫",
            Resolve::Drop => "這一節拿掉",
            Resolve::Book(..) => "我指定一本書",
            Resolve::Restore => "放回來",
        }
    }

    /// 改成之後那一句（同網頁 RESOLVED_TEXT）
    pub fn done_text(&self) -> &'static str {
        match self {
            Resolve::Own => {
                "好，這一節由老師自己寫，下一次備課就排得到（黑板上會寫明這一節沒有教材）"
            }
            Resolve::Drop => "好，這一節拿掉了：不排課、不算節數；在地圖上面「拿掉的節」可以放回來",
            Resolve::Book(..) => "好，記下這本書了，老師會自動找可以下載的檔（找到了列在書單上）",
            Resolve::Restore => "放回來了，老師下次核對缺口時會重新找教材",
        }
    }

    fn body(&self) -> Value {
        match self {
            Resolve::Book(t, a) => {
                serde_json::json!({ "action": "book", "title": t, "author": (!a.is_empty()).then_some(a) })
            }
            r => serde_json::json!({ "action": r.name() }),
        }
    }
}

/// 指定一本書的兩格：書名不能空；超過後端上限（書名 120、作者 80 字）截掉
pub fn resolve_words(title: &str, author: &str) -> Option<Resolve> {
    let cut = |s: &str, n: usize| s.trim().chars().take(n).collect::<String>();
    let t = cut(title, 120);
    (!t.is_empty()).then(|| Resolve::Book(t, cut(author, 80)))
}

pub fn dropped_head(n: usize) -> String {
    format!("拿掉的節（{n}）· 不排課、不算節數，放回來老師會重新找教材")
}

impl Client {
    /// 一位老師的缺口帳；不是排課綱的老師（404）當沒有
    pub fn tutor_gaps(&self, tutor: &str) -> Result<Gaps> {
        let path = format!(
            "/knowledge/agents/tutor/{}/gaps",
            crate::classroom::url_seg(tutor)
        );
        match self.get_json(&path, &[]) {
            Err(ApiError::Http(404)) => Ok(Gaps::default()),
            got => got,
        }
    }

    /// 找不到教材的一節：老師自己寫、拿掉、指定一本書；拿掉的放回來
    pub fn resolve_gap(&self, tutor: &str, id: i64, r: &Resolve) -> Result<()> {
        let path = format!(
            "/knowledge/agents/tutor/{}/gaps/{id}/resolve",
            crate::classroom::url_seg(tutor)
        );
        self.post(&path, &r.body()).and_then(check_detail).map(drop)
    }

    /// 書庫已有的幾本一次排進整理；回排了幾本
    pub fn approve_gap_books(&self, tutor: &str, ids: &[i64]) -> Result<usize> {
        let path = format!(
            "/knowledge/agents/tutor/{}/gaps/approve",
            crate::classroom::url_seg(tutor)
        );
        let mut r = self
            .post(&path, &serde_json::json!({ "suggestion_ids": ids }))
            .and_then(check_detail)?;
        let v = r.body_mut().read_json::<Value>();
        Ok(v.ok()
            .and_then(|v| v["queued"].as_u64())
            .unwrap_or(ids.len() as u64) as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn book(v: Value) -> Book {
        let mut base = json!({"id": 1, "title": "On Food and Cooking", "author": "McGee", "kind": "new", "todo": true});
        base.as_object_mut()
            .unwrap()
            .extend(v.as_object().unwrap().clone());
        Book::parse(&base).unwrap()
    }

    // mutation：不 trim → 空白書名送出去被後端 422；不截 → 超長被 422
    #[test]
    fn 改關鍵詞_書名不能空_超長截掉() {
        assert_eq!(search_words("  ", "x"), None);
        assert_eq!(search_words(" 鹽 ", " "), Some(("鹽".into(), "".into())));
        let (t, a) = search_words(&"字".repeat(301), &"a".repeat(201)).unwrap();
        assert_eq!((t.chars().count(), a.len()), (300, 200));
    }

    #[test]
    fn 選檔與重試顯示原書源_不影響講義和網頁() {
        let files = json!([{"format":"pdf"}, {"format":"epub","source":"zlib"}]);
        let choose = book(json!({"stage":"choose","candidates":files}));
        assert_eq!(choose.candidate_text(0).unwrap().1, "Anna · PDF");
        assert_eq!(choose.candidate_text(1).unwrap().1, "Z-Library · EPUB");
        for stage in ["downloading", "failed", "stuck"] {
            let b = book(json!({"stage":stage,"chosen":1,"candidates":files}));
            assert!(b.meta().contains("Z-Library"));
            assert!(!b.meta().contains("Anna"));
        }
        for kind in ["resource", "page"] {
            let b =
                book(json!({"kind":kind,"stage":"choose","candidates":[{"host":"example.org"}]}));
            assert_eq!(b.candidate_text(0).unwrap().1, "格式不明 · example.org");
        }
    }

    fn labels(b: &Book) -> Vec<String> {
        b.keys().into_iter().map(|k| k.label).collect()
    }

    // mutation：拿掉 tutor 篩選 → 別位老師的書混進來；壞資料不跳過 → 整份讀不到
    #[test]
    fn 教室總覽_只收這位老師的書_壞的跳過() {
        let v = json!({
            "books": [{"id": 6, "tutor": "cook", "title": "沒有階段的舊後端", "status": "failed"},
                      {"id": 5, "tutor": "cook", "title": "舉手找的", "stage": "pending", "kind": "library"},
                      {"id": 8, "tutor": "math", "title": "別位老師的", "stage": "pending"},
                      {"id": 7, "tutor": "cook", "title": "不認得的階段", "stage": "teleporting"},
                      {"tutor": "cook", "title": "沒有 id"},
                      "壞的"],
            "skipped_books": [{"id": 2, "tutor": "cook", "title": "不要的", "kind": "library", "unit_no": 4},
                              {"id": 3, "tutor": "math", "title": "別位的", "kind": "new"}, {"id": "x", "tutor": "cook"}],
        });
        let s = Books::from_class(&v, "cook");
        let ids: Vec<i64> = s.books.iter().map(|b| b.id).collect();
        assert_eq!(ids, [5, 6]);
        assert_eq!(s.books[1].stage, Stage::Failed);
        assert_eq!(s.skipped.len(), 1);
        assert_eq!(s.skipped[0].text(), "不要的 · 書庫已有 · 原本要補第 4 單元");
        assert!(Books::from_class(&json!({}), "cook").is_empty());
    }

    #[test]
    fn 同名書只供比對_不改老師指定的書或可用動作() {
        let mut v = json!({"title":"Calculus","author":"Spivak","exact":{"edition":"4th"},
            "shelf_matches":[{"document_id":2722,"title":"Calculus — Stewart","stage":"done"},
                             {"document_id":2723,"title":"Calculus 2nd","stage":"ready"}]});
        for stage in ["pending", "empty", "choose"] {
            v["stage"] = json!(stage);
            let b = book(v.clone());
            let mut old = v.clone();
            old.as_object_mut().unwrap().remove("shelf_matches");
            let text = b.lines().join(" ");
            assert!(text.contains("Stewart") && text.contains("Calculus 2nd"));
            assert!(!text.contains("書庫沒有") && !b.meta().contains("書庫已有"));
            assert_eq!(b.author.as_deref(), Some("Spivak"));
            assert!(b.exact_line().unwrap().contains("4th"));
            assert_eq!(labels(&b), labels(&book(old)));
        }
        let missing = book(
            json!({"stage":"pending", "shelf_matches":[null,{},{"document_id":123,"title":" "}]}),
        );
        assert_eq!(missing.lines(), book(json!({"stage":"pending"})).lines());
        v["stage"] = json!("ready");
        assert!(!book(v.clone()).lines().join(" ").contains("Stewart"));
        v["stage"] = json!("pending");
        v["kind"] = json!("library");
        assert_eq!(book(v).keys()[0].act, Some(Act::Approve));
    }

    // 每個階段說什麼、給哪些鈕（同網頁 stageParts、bookButtons）
    #[test]
    fn 每個階段_說的話和鈕() {
        let cands = json!([{"title": "OFC", "format": "epub", "size": "12MB", "language": "en", "isbn": true}, {"title": ""}]);
        let lib = book(json!({"kind": "library", "stage": "pending", "editor": "料理編纂"}));
        assert!(lib.lines()[0].contains("排給料理編纂整理進 wiki"));
        assert_eq!(labels(&lib), ["用這本上課", SKIP_LABEL]);
        assert_eq!(lib.keys()[0].act, Some(Act::Approve));
        assert_eq!(lib.tone(), Tone::Todo);

        let new = book(json!({"stage": "pending"}));
        assert!(new.lines()[0].starts_with("書庫沒有"));
        assert_eq!(labels(&new), ["搜尋可下載的檔", SKIP_LABEL]);

        let looking = book(json!({"stage": "searching", "todo": false}));
        assert!(looking.lines()[0].starts_with("排隊搜尋中"));
        assert_eq!(looking.lines().len(), 1);
        let again = json!({"stage": "searching", "todo": false, "error": "10 分鐘後自動再試一次"});
        assert_eq!(
            book(again).lines()[1],
            "10 分鐘後自動再試一次，你不用做什麼"
        );
        assert!(looking.keys().is_empty());
        assert_eq!(looking.tone(), Tone::Busy);

        let choose = book(json!({"stage": "choose", "candidates": cands}));
        assert_eq!(choose.lines(), ["找到 2 個檔 · 挑一個才下載"]);
        assert_eq!(labels(&choose), [SKIP_LABEL]);
        assert!(choose.candidates_always());
        assert_eq!(
            choose.candidate_text(0).unwrap(),
            ("OFC".into(), "Anna · EN · EPUB · 12MB · ISBN 對得上".into())
        );
        assert_eq!(choose.candidate_text(1).unwrap().0, "（沒有書名）");

        let empty = book(json!({"stage": "empty", "candidates": []}));
        assert_eq!(labels(&empty), ["再找一次", SKIP_LABEL]);

        let dl = book(
            json!({"stage": "downloading", "todo": false, "candidates": cands, "chosen": 0, "started": false}),
        );
        assert_eq!(dl.lines(), ["已挑檔 · 排隊等下載（EPUB 12MB）"]);
        assert!(dl.keys().is_empty());

        let failed =
            book(json!({"stage": "failed", "candidates": cands, "chosen": 0, "error": "逾時"}));
        assert_eq!(failed.lines(), ["下載失敗：逾時"]);
        assert_eq!(labels(&failed), ["重試", "換一個檔", SKIP_LABEL]);
        assert_eq!(failed.keys()[1].act, None);
        assert!(!failed.candidates_always() && failed.candidates_open(true));
        assert!(failed.candidate_text(0).unwrap().1.ends_with("上次試的"));
        assert_eq!(failed.tone(), Tone::Bad);
        // 額度用完：不給重試
        let blocked = book(
            json!({"stage": "stuck", "candidates": cands, "chosen": 0, "blocked": "額度用完"}),
        );
        assert_eq!(labels(&blocked), ["換一個檔", SKIP_LABEL]);
        assert!(blocked.lines()[0].starts_with("下載卡住了"));
        // 改版前的失敗：沒有候選，只能重新找
        assert_eq!(
            labels(&book(json!({"stage": "failed"}))),
            ["搜尋可下載的檔", SKIP_LABEL]
        );

        let ready = book(json!({"stage": "ready", "todo": false, "wait": "暫停中 · 額度用完"}));
        assert_eq!(labels(&ready), ["整理進 wiki", SKIP_LABEL]);
        assert_eq!(
            ready.lines()[1..],
            ["編纂暫停中", "額度用完", "現在按會先排著，到時候自己開始"]
        );
        assert_eq!(ready.meta(), "下載好了，在書庫");

        let q = |mut v: Value| {
            (v["stage"], v["todo"]) = (json!("queued"), json!(false));
            book(v).lines()
        };
        assert_eq!(q(json!({"ahead": 0}))[1], "下一個就輪到這本");
        assert_eq!(
            q(json!({"ahead": 4, "ahead_items": [{"name": "甲", "doing": true}, {"name": "乙"}]}))
                [1],
            "這本排第 5（前面：甲（正在整理）、乙 …等 4 件）"
        );
        assert!(q(json!({"seats": ["編纂：甲"]}))[1].contains("在等空位"));

        let ing = book(
            json!({"stage": "ingesting", "todo": false, "editor": "料理編纂", "progress": {"label": "收尾", "done": 1, "total": 3}}),
        );
        assert_eq!(ing.lines(), ["料理編纂整理中（33%） · 收尾"]);

        let bad = book(json!({"stage": "ingest_failed"}));
        assert_eq!(
            (bad.lines()[0].as_str(), labels(&bad)[0].as_str()),
            ("整理沒成功：原因不明", "重新排入整理")
        );

        let done = book(json!({"stage": "done", "todo": false}));
        assert_eq!(done.text(), "On Food and Cooking · 整理完成 · 已進 wiki");
        assert!(done.keys().is_empty());

        let x = book(json!({"stage": "pending", "exact_pending": true}));
        assert_eq!(
            (x.lines()[0].as_str(), x.tone()),
            (EXACT_PENDING, Tone::Busy)
        );
    }

    #[test]
    fn 哪來的_哪一種_精確資料() {
        let b = book(
            json!({"stage": "pending", "origin": "syllabus", "unit_no": 3,
            "exact": {"title": "On Food and Cooking", "volume": "", "edition": "2nd", "publisher": "", "language": "英文", "isbn": "978"}}),
        );
        assert_eq!(b.meta(), "課綱的參考書 · 要下載 · 老師想拿來補第 3 單元");
        assert_eq!(
            b.exact_line().unwrap(),
            "要找的是：On Food and Cooking · 2nd · 英文 · ISBN 978"
        );
        let web = book(
            json!({"stage": "choose", "kind": "resource", "origin": "syllabus", "candidates": [{"title": "講義", "host": "mit.edu"}]}),
        );
        assert_eq!(
            web.meta(),
            "公開的課程講義（老師在網路上找的 PDF） · mit.edu"
        );
        assert!(web.lines()[0].starts_with("老師找到 1 份公開講義"));
    }

    #[test]
    fn 沒成功_講原因_不登出() {
        let e = ApiError::Refused(
            409,
            "這本已經在處理了（下載中、排隊整理或整理完成），不能再標成不用".into(),
        );
        assert_eq!(
            book_failure(Act::Skip, &e),
            "沒標成不用：這本已經在處理了（下載中、排隊整理或整理完成），不能再標成不用"
        );
        assert!(book_failure(Act::Approve, &ApiError::Unauthorized).contains("重新連結"));
        assert!(book_failure(Act::Choose(0), &ApiError::Http(403)).starts_with("下載沒成功："));
        assert!(
            book_failure(Act::Retry, &ApiError::Refused(404, "Not Found".into()))
                .contains("可能已經處理過了")
        );
        assert!(book_failure(
            Act::Approve,
            &ApiError::Refused(429, "Rate limit exceeded: 10 per 1 minute".into())
        )
        .contains("按太快了"));
        assert_eq!(Act::parse("choose", 2), Some(Act::Choose(2)));
        assert_eq!(Act::parse("rm", 0), None);
    }

    #[test]
    fn 學院已滿和已排入不同() {
        let b = book(json!({"stage":"ready", "todo":false,"queue_full":true, "wait":"暫停中"}));
        assert!(b.lines()[0].contains("尚未排入"));
        assert!(b.lines().join(" ").contains("暫停中"));
        assert!(!b.lines().join(" ").contains("會先排著"));
        let queued = book(json!({"stage":"queued","queue_full":true}));
        assert!(!queued.lines().join(" ").contains("尚未排入"));
    }

    #[test]
    fn 標題底下那一句() {
        let of = |mut v: Value| {
            v.as_array_mut()
                .unwrap()
                .iter_mut()
                .for_each(|b| b["tutor"] = json!("t"));
            Books::from_class(&json!({"books": v}), "t")
        };
        let s = of(
            json!([{"id": 1, "title": "a", "stage": "pending", "todo": true}, {"id": 2, "title": "b", "stage": "queued", "todo": false}]),
        );
        assert_eq!(s.summary(), Some(("1 本書等你處理".into(), true)));
        let s = of(json!([{"id": 2, "title": "b", "stage": "queued", "todo": false}]));
        assert_eq!(s.summary(), Some(("都在處理中，不用你動手".into(), false)));
        let s = of(
            json!([{"id": 4, "title": "d", "stage": "ready", "queue_full": true, "todo": false}]),
        );
        assert!(s.summary().unwrap().0.contains("尚未排入"));
        let s = of(json!([{"id": 3, "title": "c", "stage": "done", "todo": false}]));
        assert_eq!((s.summary(), s.recent().count()), (None, 1));
    }

    #[test]
    fn 缺口帳_節底下的書_找不到教材_整批() {
        let g: Gaps = serde_json::from_value(json!({
            "checked_at": "2026-12-17T23:05:00+00:00",
            "sections": {"total": 9, "gap": 3},
            "books": [
                {"title": "On Food", "author": "McGee", "keys": ["k1", "k2"], "covers": 2, "suggestion_id": 4,
                 "approvable": true, "book": {"id": 4, "title": "On Food", "stage": "pending"},
                 "alts": [{"id": 5, "title": "Salt", "stage": "pending"}, {"title": "壞的"}]},
                {"title": "Kitchen", "author": null, "keys": ["k3"], "suggestion_id": null, "book": null,
                 "state_text": "還沒有書可用"}],
            "stuck": [{"id": 8, "section": "k9", "no": "2.1", "title": "醬汁", "track": "法式", "tried": ["書", "講義"]}],
            "dropped": [],
            "week": {"filled": 1, "books_done": 0, "reread": 2},
            "summary": {"gap": 3, "approve": 1, "busy": 1},
            "todo": {"counts": {"decide": 1, "section": 1, "ingest": 2}, "nag": 2}
        }))
        .unwrap();
        let b = g.book_for("k2").unwrap();
        assert!(b.head().contains("另外 1 節"), "{}", b.head());
        assert_eq!(b.book.as_ref().map(|b| b.id), Some(4));
        // 壞的替代書跳過，不讓整份讀不了
        assert_eq!(b.alts.len(), 1);
        let k = g.book_for("k3").unwrap();
        assert!(k.book.is_none());
        assert_eq!(k.text(), "Kitchen · 還沒有書可用");
        assert_eq!(g.stuck_for("k9").unwrap().text(), "法式 · 2.1 醬汁");
        assert!(g.shown());
        assert_eq!(
            g.summary_line().unwrap(),
            "3 節還沒有教材 · 要你按 2 件：決定用不用 1 本、找不到教材 1 節 · 2 本在書庫，要整理時按「整理進 wiki」 · 1 本書下載或整理中"
        );
        assert_eq!(g.library(), (vec![4], 2));
        // 列在還沒有教材的節底下的書（含替代書），底部書單不再列；那幾節有教材了就照舊列在底下
        assert_eq!(g.listed(&["k2", "k3"]), [4, 5]);
        assert!(g.listed(&["k9"]).is_empty());
        // UTC 23:05 → 台北隔天 07:05
        assert!(
            g.week_line().ends_with("老師上次核對是 12/18 07:05"),
            "{}",
            g.week_line()
        );
        assert_eq!(
            tpe_md_hm("2026-12-31T16:00:00+00:00").as_deref(),
            Some("1/1 00:00")
        );
        // 舊後端沒有摘要：整塊不畫
        assert!(!Gaps::default().shown());
    }

    #[test]
    fn 指定一本書_書名不能空_送的欄位() {
        assert_eq!(resolve_words("  ", "x"), None);
        let r = resolve_words(&"書".repeat(200), " 作者 ").unwrap();
        let Resolve::Book(t, a) = &r else { panic!() };
        assert_eq!((t.chars().count(), a.as_str()), (120, "作者"));
        assert_eq!(
            Resolve::Book("書".into(), String::new()).body(),
            json!({"action": "book", "title": "書", "author": null})
        );
        assert_eq!(Resolve::Restore.body(), json!({"action": "restore"}));
    }

    #[test]
    fn 全部找檔_只列還沒找檔的_沒成功照原因併() {
        let b = |id: i64, tutor: &str, kind: &str, stage: &str| serde_json::json!({"id": id, "tutor": tutor, "title": format!("書{id}"), "kind": kind, "stage": stage});
        let mut wait = b(5, "biz", "new", "pending");
        wait["exact_pending"] = true.into();
        let l = suggested(&serde_json::json!({"books": [
            b(9, "biz", "new", "pending"), b(2, "psy", "new", "pending"),
            b(3, "psy", "library", "pending"), b(4, "psy", "new", "choose"), wait,
            b(6, "psy", "new", "empty"),
        ]}));
        let ids: Vec<_> = l.iter().map(|x| (x.id, x.tutor.as_str())).collect();
        assert_eq!(ids, [(2, "psy"), (9, "biz")]);
        assert_eq!(suggested_line(&l).unwrap(), "老師建議的 2 本書還沒找檔");
        assert_eq!(suggested_line(&l[..1]), None);

        use crate::api::tests::{client, reply, serve_many};
        // 一本不能找照樣送下一本；按太快就停，後面的不再送
        let (base, h) = serve_many(vec![
            reply("404 Not Found", "", b"{}"),
            reply("200 OK", "", b"{}"),
            reply("429 Too Many Requests", "", b"{}"),
        ]);
        let all = [&l[0], &l[1], &l[0], &l[1]].map(Clone::clone);
        let got = client(&base).search_all(&all);
        let sent = h.join().unwrap();
        assert!(sent[1].contains("/knowledge/agents/books/9/search"));
        assert_eq!(got.len(), 3);
        assert!(got[0].1 && got[0].0.contains("1 本"));
        assert!(!got[1].1 && got[1].0.starts_with("《書2》搜尋檔案沒成功："));
        let stop = "還剩 2 本沒送（《書2》《書9》）：按太快了，等一分鐘再按";
        assert_eq!(got[2], (stop.to_string(), false));
        // 後端講了話的 429、連不上，也是第一本就停
        let words = r#"{"detail": "太多了"}"#.as_bytes();
        let (base, h) = serve_many(vec![reply("429 Too Many Requests", "", words)]);
        let got = client(&base).search_all(&l);
        assert_eq!(h.join().unwrap().len(), 1);
        assert!(got.len() == 1 && got[0].0.starts_with("還剩 2 本沒送"));
        let got = client("http://127.0.0.1:9").search_all(&l);
        assert!(
            got.len() == 1
                && got[0].0.starts_with("還剩 2 本沒送")
                && got[0].0.contains("連不上伺服器")
        );
    }
}
