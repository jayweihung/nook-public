//! 後端 API 用戶端（同步）：打網頁書庫 /engine/books 現在用的同一組端點，App 只畫。
//!
//! 認證：App 不收帳密。金鑰由 qt-auth（PKCE）換來的 `qtk_…`（scope library:read/write、natasha，
//! #311 行動 16／18），每個請求帶 `Authorization: Bearer <金鑰>`；後端要讓 knowledge／wiki 路由收這種金鑰。
//! token 只放標頭，不進網址、不進 log（[`Token`] 的 Debug 會遮掉）。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use ureq::http::Response;
use ureq::Body;

use crate::kept::Kept;

/// 正式站：書庫 API 和登入都在這裡（書庫路由在根目錄：`/knowledge/…`）
pub const SITE: &str = "https://www.quarktech.org";
/// 書檔下載上限
pub const MAX_BOOK_BYTES: u64 = 300 * 1024 * 1024;
/// 大檔整段收完的上限：300MB 在 2 小時內＝每秒約 42KB，慢的手機網路也下得完；斷在半路也不會永遠等
pub(crate) const BIG_BODY: Duration = Duration::from_secs(2 * 3600);
/// 下載到一半，這麼久一個位元組都沒來就當斷線：畫面才有「再試一次」，不用等到整段的上限
const STALL: Duration = Duration::from_secs(30);
/// 下載到一半停了這麼久，進度那句就說一聲（這時還在等）
const QUIET: Duration = Duration::from_secs(8);
/// 沒另外寫的，內容整段收完的上限
const BODY: Duration = Duration::from_secs(15 * 60);
/// JSON 整段收完的上限：卡在半路就當斷線重拿，畫面才不會一直「讀取中」
const JSON_BODY: Duration = Duration::from_secs(60);
/// 縮圖下載上限
const MAX_THUMB_BYTES: u64 = 10 * 1024 * 1024;
/// 封面多久內不再問後端
const COVER_FRESH: Duration = Duration::from_secs(24 * 3600);
/// 沒有封面的書多久後再問：後端 404 帶的 max-age（秒）；沒帶就十分鐘，最多一天
fn no_cover(max_age: &str) -> Duration {
    Duration::from_secs(max_age.parse().unwrap_or(600)).min(COVER_FRESH)
}
/// YouTube 縮圖（mqdefault 約 10 KB）
const MAX_YT_THUMB_BYTES: u64 = 1024 * 1024;

#[derive(Debug)]
pub enum ApiError {
    /// 401：沒登入、token 過期或被撤銷，要重新登入
    Unauthorized,
    /// 其他非 2xx
    Http(u16),
    /// 非 2xx，後端在 `detail` 寫了原因（例：409「目前正在收集…」、400「這個 RSS 已經加過了」）；只有 [`check_detail`] 會給
    Refused(u16, String),
    /// 沒拿到回應（連不上、逾時、中途斷線）
    Network(String),
    /// 回應格式不對（JSON 對不上、書檔不是 pdf/epub）：裡面是給人看的一句
    Parse(String),
    /// 超過下載上限，已中止
    TooLarge(u64),
    /// base 不是 https（只有本機 loopback 可以 http）
    Insecure,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Unauthorized => write!(f, "未登入或登入已過期"),
            // 金鑰的 scope 不夠：多半是後端加了權限、舊的登入沒有（#5895），重新登入就拿得到
            ApiError::Http(403) => write!(f, "這次登入沒有這項權限（HTTP 403），登出再登入一次"),
            ApiError::Http(s) => write!(f, "伺服器回 HTTP {s}"),
            ApiError::Refused(_, detail) => write!(f, "{detail}"),
            ApiError::Network(e) => write!(f, "連線失敗：{e}"),
            ApiError::Parse(e) => write!(f, "{e}"),
            ApiError::TooLarge(n) => write!(f, "超過下載上限 {n} bytes"),
            ApiError::Insecure => write!(f, "站台網址只能是正式站或本機"),
        }
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    /// 再送一次可能就成功（斷線、逾時、5xx、429）；401、404、4xx 這類一直送也一樣
    pub fn retryable(&self) -> bool {
        match self {
            ApiError::Network(_) => true,
            ApiError::Http(s) | ApiError::Refused(s, _) => *s >= 500 || *s == 429,
            _ => false,
        }
    }

    /// 這個東西不在了，或這個帳號看不到：開 App 接回上次的地方時，退回那一區的首頁
    pub fn gone(&self) -> bool {
        matches!(
            self,
            ApiError::Http(403 | 404 | 410) | ApiError::Refused(403 | 404 | 410, _)
        )
    }
}

/// JSON 對不上時畫面上寫的
const BAD_REPLY: &str = "伺服器回的內容讀不懂，等一下再試";

/// JSON 對不上：缺哪個欄位、第幾行是給我們查的，只進 stderr
impl From<serde_json::Error> for ApiError {
    fn from(e: serde_json::Error) -> Self {
        eprintln!("nook: 回應格式不對：{e}");
        ApiError::Parse(BAD_REPLY.into())
    }
}

impl From<ureq::Error> for ApiError {
    fn from(e: ureq::Error) -> Self {
        match e {
            ureq::Error::Json(e) if !e.is_io() => e.into(),
            // http_status_as_error 關掉了，這裡剩下的都是沒拿到（完整）回應
            other => ApiError::Network(why(&other)),
        }
    }
}

/// 沒拿到回應的原因，給使用者看的；認不得的留原文，才查得到
fn why(e: &ureq::Error) -> String {
    use std::io::ErrorKind as K;
    let raw = e.to_string();
    let low = raw.to_lowercase();
    if low.contains("certificate") {
        return "對方的安全憑證不被認可（公司網路的代理可能會這樣）".into();
    }
    match e {
        ureq::Error::Timeout(_) => "等太久沒有回應".into(),
        ureq::Error::HostNotFound => "找不到伺服器，檢查網路".into(),
        ureq::Error::ConnectionFailed => "連不上伺服器，檢查網路".into(),
        ureq::Error::Io(io) => match io.kind() {
            K::TimedOut | K::WouldBlock => "等太久沒有回應".into(),
            K::ConnectionRefused
            | K::HostUnreachable
            | K::NetworkUnreachable
            | K::NetworkDown
            | K::AddrNotAvailable => "連不上伺服器，檢查網路".into(),
            K::UnexpectedEof | K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe => {
                "中途斷線".into()
            }
            _ if low.contains("lookup address") => "找不到伺服器，檢查網路".into(),
            _ => raw,
        },
        _ => raw,
    }
}

pub type Result<T> = std::result::Result<T, ApiError>;

/// qt-auth 換來的金鑰（`qtk_…`）。Debug 不印內容。
#[derive(Clone, PartialEq, Eq)]
pub struct Token(pub String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(***)")
    }
}

/// 書架上的一本（`GET /knowledge/documents?shelf=true` 每一筆；其他欄位忽略）
#[derive(Debug, Clone, Deserialize)]
pub struct Book {
    pub id: i64,
    pub filename: String,
    pub display_name: Option<String>,
    /// "pdf"、"epub"……
    pub file_type: Option<String>,
    /// 本機相對路徑或外部網址；要圖用 [`Client::thumbnail`]
    pub thumbnail_path: Option<String>,
    pub category: Option<String>,
    pub upload_date: Option<String>,
    /// 最後一次建索引的時間（書架的「最近索引」）
    #[serde(default)]
    pub last_indexed_at: Option<String>,
    /// 整理進 wiki 的狀態、頁、進度（同影音），見 [`crate::shelf::wiki_badge`]
    #[serde(default)]
    pub wiki_status: Option<String>,
    #[serde(default)]
    pub wiki_slug: Option<String>,
    #[serde(default)]
    pub wiki_progress: Option<serde_json::Value>,
    /// 派給哪一科整理、依據、誰決定的（#821，後端 6320）；沒派過、舊後端沒這欄、壞掉都是 None，見 [`crate::shelf::wiki_routed`]
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub wiki_routed: Option<crate::wiki_sources::Routed>,
    /// 只有 wiki 書摘頁寫得到，沒有是 null（#5886）
    #[serde(default)]
    pub author: Option<String>,
    /// 本人進度，沒讀過是 null（#5886；上線前用 [`Client::all_progress`]）
    #[serde(default)]
    pub progress: Option<ProgressSummary>,
    /// 分在哪些領域（網頁書架的「分類」篩選用這個，不是 category）
    #[serde(default)]
    pub domains: Vec<DomainRef>,
    /// 難度：beginner／intermediate／advanced／expert
    #[serde(default)]
    pub level: Option<String>,
    /// 類型：theory／practical／mindset／reference／biography
    #[serde(default)]
    pub nature: Option<String>,
}

/// 書上掛的領域（`domains` 每一筆）
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct DomainRef {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
}

/// `GET /knowledge/domains?shelf=true`：領域清單和每個的本數、難度和類型的本數（只算書架上的）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Domains {
    pub domains: Vec<Domain>,
    #[serde(default)]
    pub level_counts: HashMap<String, i64>,
    #[serde(default)]
    pub nature_counts: HashMap<String, i64>,
    #[serde(default)]
    pub total_count: i64,
    /// 難度、類型、圖書館排序的選單（後端的代號和字，照順序；#783）。舊後端沒給是空的，見 [`crate::shelf`] 的 levels()…
    #[serde(default, deserialize_with = "lenient")]
    pub levels: Vec<Named>,
    #[serde(default, deserialize_with = "lenient")]
    pub natures: Vec<Named>,
    #[serde(default, deserialize_with = "lenient")]
    pub sorts: Vec<Named>,
}

/// 選單的一個值：後端的代號和畫面的字
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Named {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Domain {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    #[serde(default)]
    pub book_count: i64,
}

impl Book {
    pub fn title(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.filename)
    }

    /// 下載到自己資料夾的檔名：書名＋原檔的副檔名（同網頁），檔案系統不收的字換成 `_`
    pub fn save_name(&self) -> String {
        let bad = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
        let clean = |s: &str| s.replace(bad, "_");
        // 開頭的 . 會變成隱藏檔
        let title = clean(self.title().trim().trim_start_matches('.'));
        match self.filename.rsplit_once('.') {
            Some((_, ext))
                if !title
                    .to_lowercase()
                    .ends_with(&format!(".{}", ext.to_lowercase())) =>
            {
                format!("{title}.{}", clean(ext))
            }
            _ => title,
        }
    }
}

/// 圖書館的一本（`GET /knowledge/library/books` 的 `items` 每一筆；其他欄位忽略）。
/// 後端不給作者，卡片下面照網頁寫分類
#[derive(Debug, Clone, Deserialize)]
pub struct LibraryBook {
    pub id: i64,
    pub display_name: Option<String>,
    /// "pdf"、"epub"……
    #[serde(default)]
    pub file_type: Option<String>,
    /// 有值才有書檔；後端沒書檔回空字串（網頁這時不給開）
    #[serde(default)]
    pub file_path: Option<String>,
    /// 有值才去拿封面（同網頁）
    #[serde(default)]
    pub thumbnail_path: Option<String>,
    /// 策展打的分數（網頁封面右上角的「N 分」）
    #[serde(default)]
    pub relevance_score: Option<f64>,
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub nature: Option<String>,
    #[serde(default)]
    pub ai_summary: Option<String>,
    #[serde(default)]
    pub domains: Vec<DomainRef>,
    /// 已經在本人的書架上（網頁的「已在書架」）
    #[serde(default)]
    pub in_shelf: Option<bool>,
    /// 整理進 wiki 的狀態，跟 [`Book`] 同樣四欄（有書檔的不用先加進書架就能整理）
    #[serde(default)]
    pub wiki_status: Option<String>,
    #[serde(default)]
    pub wiki_slug: Option<String>,
    #[serde(default)]
    pub wiki_progress: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "crate::api::lenient_one")]
    pub wiki_routed: Option<crate::wiki_sources::Routed>,
}

impl LibraryBook {
    pub fn title(&self) -> &str {
        self.display_name.as_deref().unwrap_or("（沒有書名）")
    }

    /// 有書檔才開得了
    pub fn has_file(&self) -> bool {
        self.file_path.as_deref().is_some_and(|p| !p.is_empty())
    }

    /// 當成書架的書：Wiki 徽章、整理、下載的檔名跟書架用同一套
    pub fn as_book(&self) -> Book {
        Book {
            id: self.id,
            // 後端這支沒給檔名，只拿副檔名來取下載的檔名
            filename: match self.file_type.as_deref() {
                Some(x) if !x.is_empty() => format!("{}.{x}", self.title()),
                _ => self.title().to_owned(),
            },
            display_name: Some(self.title().to_owned()),
            file_type: self.file_type.clone(),
            thumbnail_path: self.thumbnail_path.clone(),
            category: None,
            upload_date: None,
            last_indexed_at: None,
            wiki_status: self.wiki_status.clone(),
            wiki_slug: self.wiki_slug.clone(),
            wiki_progress: self.wiki_progress.clone(),
            wiki_routed: self.wiki_routed.clone(),
            author: None,
            progress: None,
            domains: self.domains.clone(),
            level: self.level.clone(),
            nature: self.nature.clone(),
        }
    }
}

/// `GET /knowledge/library/books` 的一頁（後端一頁 50 本）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LibraryPage {
    #[serde(default)]
    pub items: Vec<LibraryBook>,
    #[serde(default)]
    pub total: i64,
}

/// `GET /knowledge/progress/all` 的一筆（書架「繼續閱讀」用）
#[derive(Debug, Clone, Deserialize)]
pub struct ProgressSummary {
    pub percentage: Option<f64>,
    pub updated_at: Option<String>,
}

/// 一本書讀到哪：EPUB 用 location（CFI），PDF 用 page（location 是頁碼字串）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Progress {
    pub location: Option<String>,
    pub page: Option<i64>,
    /// 0–100；送 None 時後端不覆寫
    pub percentage: Option<f64>,
    pub settings: Option<serde_json::Value>,
    /// 伺服器那筆最後寫的時間：GET 回的欄位名是 timestamp（只收不送）
    #[serde(default, skip_serializing)]
    pub timestamp: Option<String>,
    /// 裝置上最後翻頁的時間（UTC ISO 8601，例如 `2026-12-15T01:30:00Z`）。送出時帶了，後端只在比它那筆新時才寫，
    /// 比伺服器時間晚 5 分鐘以上回 422；POST 回的現值也是這個欄位名（後端 #5878）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Annotation {
    pub id: i64,
    /// "highlight" 或 "note"
    #[serde(rename = "type")]
    pub kind: String,
    pub location: String,
    pub selected_text: String,
    pub color: String,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    // 以下只有跨書清單有
    #[serde(default)]
    pub wiki_slug: Option<String>,
    #[serde(default)]
    pub document_id: Option<i64>,
    #[serde(default)]
    pub document_title: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NewAnnotation {
    #[serde(rename = "type")]
    pub kind: String,
    pub location: String,
    pub selected_text: String,
    pub color: String,
    pub note: Option<String>,
    /// [`new_client_id`] 產生；先存進待送佇列再送，重送時同一個，後端靠它去重
    pub client_id: String,
}

/// 改劃線（後端 AnnotationUpdate）：沒給的欄位不送，後端照舊
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AnnotationEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// 書籤（後端 DocumentBookmark）。location 跟網頁版 bookmarkSpot 一樣：PDF 是 `{"page":N}`，EPUB 是頁首的 CFI
#[derive(Debug, Clone, Deserialize)]
pub struct Bookmark {
    pub id: i64,
    pub location: String,
    pub label: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NewBookmark {
    pub location: String,
    pub label: String,
    /// 重送時同一個，後端靠它（或同一個 location）回原本那筆
    pub client_id: String,
}

/// 現在的 UTC 時間，`2026-12-15T01:30:00Z` 這種格式（進度的 `updated_at`）
pub fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    utc_from_secs(secs)
}

pub(crate) fn utc_from_secs(secs: u64) -> String {
    // 公曆換算（Howard Hinnant 的 civil_from_days）
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

pub fn new_client_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// 熱門清單：Herdr 熱門 mod 的 fetch.js 算好送上來的 list.json（跟 Herdr 面板、手機同一份，前端只照著畫）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TrendList {
    /// 算好的時間（ISO）
    #[serde(default)]
    pub at: Option<String>,
    /// 開始留歷史的時間（ISO）；留不到 6 小時前，新進榜不算（不然全部都像新的）
    #[serde(default)]
    pub since: Option<String>,
    /// 分類，已照則數排好（其他在最後）
    #[serde(default)]
    pub cats: Vec<String>,
    #[serde(default)]
    pub rows: Vec<TrendRow>,
    /// 我的主題：主題 → 那個主題搜到的
    #[serde(default)]
    pub topics: std::collections::BTreeMap<String, Vec<TrendRow>>,
}

/// 一張熱門卡；跨站同一則的放在 also
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrendRow {
    pub topic: String,
    #[serde(default)]
    pub cat: Option<String>,
    /// 來源站（HN、Reddit、PTT…）；last30days 的主題沒有
    #[serde(default)]
    pub feed: Option<String>,
    /// 各站自己的數字，已寫好（「HN 4.7k 分 · 3.5k 留言」）
    #[serde(default)]
    pub line: Option<String>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub why_spiking: Option<String>,
    #[serde(default)]
    pub evidence_urls: Vec<String>,
    #[serde(default)]
    pub comments: Option<i64>,
    /// 上榜時間（ISO）
    #[serde(default)]
    pub first: Option<String>,
    /// 發文時間（ISO）
    #[serde(default)]
    pub created: Option<String>,
    #[serde(default)]
    pub rise: Option<TrendRise>,
    #[serde(default)]
    pub also: Vec<TrendRow>,
    /// 貼文本身的字（PTT、Dcard 摘錄、Threads、Reddit），最多 2000 字
    #[serde(default)]
    pub body: Option<String>,
    /// 最多讚的那則留言
    #[serde(default)]
    pub top_comment: Option<String>,
    /// 在清單裡的名次（1 起）；「最熱」照它排
    #[serde(default)]
    pub rank: Option<i64>,
    /// last30days 的「new-this-week」「building」
    #[serde(default)]
    pub momentum: Option<String>,
    /// 我的主題搜到的才有（搜的字）；有就算看過、PTT 不等內文
    #[serde(default)]
    pub q: Option<serde_json::Value>,
}

/// 這段時間漲了多少（分數、讚數…）
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct TrendRise {
    #[serde(default)]
    pub by: f64,
    #[serde(default)]
    pub from: f64,
    #[serde(default)]
    pub hours: f64,
}

/// 熱門最近一次抓取
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TrendStatus {
    /// 這一輪開始的時間（ISO 時間或 epoch 秒／毫秒）；有 started 沒 finished 是正在抓
    #[serde(default)]
    pub started: Option<serde_json::Value>,
    /// ISO 時間或 epoch 秒／毫秒
    #[serde(default)]
    pub finished: Option<serde_json::Value>,
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub error: Option<String>,
    /// 只搜主題或影片（面板的＋、Nook 的現在更新）時寫的那一段；整輪的欄位不動
    #[serde(default)]
    pub part: Option<TrendPart>,
    /// 「深入查」最近一題跑到哪
    #[serde(default)]
    pub report: Option<TrendReportRun>,
}

/// status.json 的 report：`{topic, at, started, state: "running"|"done"|"fail", error}`
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TrendReportRun {
    #[serde(default)]
    pub topic: String,
    /// 後端收到這一題的時間，同一題再問一次會不一樣
    #[serde(default)]
    pub at: Option<serde_json::Value>,
    #[serde(default)]
    pub started: Option<serde_json::Value>,
    #[serde(default)]
    pub state: String,
    /// 沒查成的原因（給人看的中文）
    #[serde(default)]
    pub error: Option<String>,
}

/// status.json 的 part：`{what: "topics"|"videos", started, finished}`
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TrendPart {
    #[serde(default)]
    pub what: Option<String>,
    #[serde(default)]
    pub started: Option<serde_json::Value>,
    #[serde(default)]
    pub finished: Option<serde_json::Value>,
}

/// snapshots/topics：我的主題在 HN、PTT、Reddit、Dcard 搜的狀態（fetch.js 的 topics.json；搜到的已經併進 list 的 topics）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TrendTopics {
    #[serde(default)]
    pub queries: Vec<String>,
    /// 「站 主題」→ 搜好的時間
    #[serde(default)]
    pub done: std::collections::BTreeMap<String, serde_json::Value>,
    /// 「站 主題」或「站」（整站被擋）→ 錯誤
    #[serde(default)]
    pub errors: std::collections::BTreeMap<String, serde_json::Value>,
}

/// 陣列裡讀不懂的那幾筆跳過（一筆壞的不拖垮整份）；不是陣列就是空的
pub(crate) fn lenient_vec<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> Vec<T> {
    match v {
        serde_json::Value::Array(a) => a
            .into_iter()
            .filter_map(|x| serde_json::from_value(x).ok())
            .collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn lenient<'de, D, T>(d: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(lenient_vec(serde_json::Value::deserialize(d)?))
}

/// 單一欄位讀不懂就當沒有（一欄壞的不拖垮整份）
pub(crate) fn lenient_one<'de, D, T>(d: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}

/// snapshots/videos：我的影片主題在 YouTube 搜到的（fetch.js 的 videos.json）
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TrendVideos {
    /// 影片主題（使用者加的順序）
    #[serde(default, deserialize_with = "lenient")]
    pub queries: Vec<String>,
    /// 「清單 主題」（rel、views、new）→ 搜好的時間
    #[serde(default)]
    pub done: std::collections::BTreeMap<String, serde_json::Value>,
    /// 主題 → 錯誤；空字串是整個被擋
    #[serde(default)]
    pub errors: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default, deserialize_with = "lenient")]
    pub items: Vec<TrendVideo>,
    /// 建議加的搜尋（從播放紀錄、頻道、YouTube 的搜尋建議算的）
    #[serde(default, deserialize_with = "lenient")]
    pub suggest: Vec<VideoSuggest>,
}

/// 一支影片；字都是 YouTube 頁面上的原樣（「12:34」「3 天前」「觀看次數：1.2萬次」）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrendVideo {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub length: Option<String>,
    #[serde(default)]
    pub views: Option<String>,
    #[serde(default)]
    pub published: Option<String>,
    /// 找到的時間（ISO）
    #[serde(default)]
    pub found: Option<String>,
    /// 哪個主題找到的
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub lists: VideoLists,
}

/// 在主題三份清單裡的名次（沒有就是不在那份）
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoLists {
    #[serde(default)]
    pub rel: Option<f64>,
    #[serde(default)]
    pub views: Option<f64>,
    #[serde(default)]
    pub new: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct VideoSuggest {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub why: String,
}

/// `/api/v1/sync/items` 的一筆：電腦、手機、Nook 同步的 {kind, key, data, at, deleted}（fav_video、muted_topic、progress…）。
/// 同一個 kind＋key 是同一筆，at（改的那台的 epoch 毫秒）大的贏；刪掉是 deleted＋空的 data（同 Herdr 熱門面板的 syncPut）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncItem {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub key: String,
    /// 後端只收物件：沒給的當 `{}`
    #[serde(default = "empty_object")]
    pub data: serde_json::Value,
    #[serde(default)]
    pub at: i64,
    #[serde(default)]
    pub deleted: bool,
}

pub(crate) fn empty_object() -> serde_json::Value {
    serde_json::Value::Object(Default::default())
}

/// [`Client::sync_push`] 送完的結果
#[derive(Debug, Default)]
pub struct Pushed {
    /// 送上去了的（後端照 at 收或略過，都算送到）
    pub sent: Vec<SyncItem>,
    /// 後端不收的（403 這把金鑰不能寫、413 太大、422 格式不對）：再送也一樣，從待送拿掉
    pub refused: Vec<(SyncItem, ApiError)>,
    /// 沒送成、停在這裡的錯（斷線、5xx、401）：這筆和後面的留著下次再送
    pub failed: Option<ApiError>,
}

/// 網站放安裝檔的平台名（[`Client::app_latest`]）
pub const APP_ANDROID: &str = "nook-android";
pub const APP_MAC: &str = "nook-mac";
/// 安裝檔最大多少（Mac 的 .dmg 約幾十 MB）
const MAX_APP_BYTES: u64 = 500 * 1024 * 1024;

/// App 的一版（[`Client::app_latest`]）；下載網址和檔名 App 自己組，不用後端給的
#[derive(Debug, Clone, Deserialize)]
pub struct AppRelease {
    pub version: String,
    #[serde(default)]
    pub size: Option<u64>,
    pub sha256: String,
    #[serde(default)]
    pub changes: Option<String>,
}

impl AppRelease {
    /// 版號第三段（CI 放 0.1.<commit 數>，跟 App 自己的 commit 數比）
    pub fn build(&self) -> u64 {
        self.version
            .rsplit('.')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    }

    /// 只從自己後端下載這一版（版號已核過，只有數字和點）
    pub fn download_path(&self, platform: &str) -> String {
        format!("/api/v1/app/{platform}/{}/download", self.version)
    }

    fn check(&self) -> Result<()> {
        let parts: Vec<&str> = self.version.split('.').collect();
        let num = |p: &&str| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit());
        if parts.len() != 3 || !parts.iter().all(num) {
            return Err(ApiError::Parse(format!("版號不對：{}", self.version)));
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ApiError::Parse("sha256 不對".into()));
        }
        Ok(())
    }
}

/// 更新說明去掉 CI 附在最後的「commit <40 碼>」那行：是給查問題用的，不是給使用者看的
fn without_commit(s: &str) -> &str {
    let s = s.trim_end();
    let (head, last) = s.rsplit_once('\n').unwrap_or(("", s));
    match last.trim().strip_prefix("commit ") {
        Some(h) if h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()) => head.trim_end(),
        _ => s,
    }
}

/// 一份熱門報告（agent 深入查寫的 HTML）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrendReport {
    pub name: String,
    #[serde(default)]
    pub topic: String,
    /// ISO 時間或 epoch
    #[serde(default)]
    pub at: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BookLinks {
    pub links: Vec<BookLink>,
}

/// 書裡一句已經整理進 wiki 的原句
#[derive(Debug, Clone, Deserialize)]
pub struct BookLink {
    pub q: String,
    pub refs: Vec<WikiRef>,
    /// 原句在書的第幾頁（帶 ?page= 時後端才給）
    #[serde(default)]
    pub page: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WikiRef {
    /// wiki 頁的 slug
    pub page: String,
    pub title: String,
    pub claim: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookFormat {
    Pdf,
    Epub,
}

pub struct Client {
    base: String,
    agent: ureq::Agent,
    /// 每次都開新連線：沒回應時換這個重送，不會又拿到另一條已經斷的
    fresh: ureq::Agent,
    token: Option<Token>,
    /// 各頁上次拿到的內容存在哪、這個 Client 建的時候清過幾次
    kept: Option<(Arc<Kept>, u64)>,
    /// [`Client::last`] 給的那個：只讀存著的，不連網路
    only_kept: bool,
    /// Natasha 的口音和語調（#1259）：換金鑰、登出是新的 Client，跟著重來
    pub(crate) voice: Arc<Mutex<crate::voices::Voice>>,
    /// 聽寫多帶「在看哪一頁」後端還不收：這次執行都不帶（[`Client::listen`]）
    pub(crate) hear_plain: Arc<AtomicBool>,
}

impl Client {
    /// `base` 例如 `https://站台`（結尾斜線會拿掉）。只收正式站（[`SITE`]）和本機的 http
    /// （127.0.0.1、localhost、[::1]）：網址打錯，金鑰不會送到別人的網域。
    pub fn new(base: &str, token: Option<Token>) -> Result<Client> {
        let base = base.trim_end_matches('/');
        // authority 有 @（userinfo）一律不收，免得 `http://localhost:1@evil.com` 被當成本機
        let host = |rest: &str| {
            rest.split(['/', '?', '#', '\\'])
                .next()
                .filter(|h| !h.contains('@'))
                .unwrap_or("")
                .to_string()
        };
        let ok = match base.split_once("://") {
            Some((s, r)) if s.eq_ignore_ascii_case("https") => {
                SITE.strip_prefix("https://") == Some(host(r).as_str())
            }
            Some((s, r)) if s.eq_ignore_ascii_case("http") => {
                let h = host(r);
                // 去掉埠號；IPv6 帶中括號
                let name = match h.strip_prefix('[') {
                    Some(v6) => match v6.split_once(']') {
                        Some((ip, rest)) if rest.is_empty() || rest.starts_with(':') => ip,
                        _ => "",
                    },
                    None => h.split(':').next().unwrap_or(""),
                };
                matches!(name, "127.0.0.1" | "localhost" | "::1")
            }
            _ => false,
        };
        if !ok {
            return Err(ApiError::Insecure);
        }
        let config = || {
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                // 轉址一律不帶 Authorization（ureq 預設也是；寫明，免得改版變了）
                .redirect_auth_headers(ureq::config::RedirectAuthHeaders::Never)
                .timeout_connect(Some(Duration::from_secs(10)))
                // 送到一半斷線一樣會一直等（ureq 預設不限）；附圖最大 3.5 MB，慢的網路也送得完
                .timeout_send_body(Some(Duration::from_secs(120)))
                .timeout_recv_response(Some(Duration::from_secs(30)))
                // body 收到一半斷線（睡眠、換 Wi-Fi、對方沒送 RST）會一直等：給個上限，畫面才不會永遠「載入中」。
                // 大檔（書、安裝檔、波形）走 get_big 另給 BIG_BODY
                .timeout_recv_body(Some(BODY))
        };
        Ok(Client {
            base: base.to_string(),
            agent: config().build().into(),
            fresh: config().max_idle_connections(0).build().into(),
            token,
            kept: None,
            only_kept: false,
            voice: Arc::default(),
            hear_plain: Arc::default(),
        })
    }

    /// 開頁要的那幾支（[`Client::get_kept`]）拿到就存一份在這裡，下次開頁先放
    pub fn keep_in(mut self, kept: &Arc<Kept>) -> Client {
        self.kept = Some((kept.clone(), kept.round()));
        self
    }

    /// 只回上次存的那份，不連網路；沒存過、別支都是 [`ApiError::Network`]
    pub fn last(&self) -> Client {
        Client {
            base: self.base.clone(),
            agent: self.agent.clone(),
            fresh: self.fresh.clone(),
            token: self.token.clone(),
            kept: self.kept.clone(),
            only_kept: true,
            voice: self.voice.clone(),
            hear_plain: self.hear_plain.clone(),
        }
    }

    pub(crate) fn only_kept(&self) -> bool {
        self.only_kept
    }

    pub fn set_token(&mut self, token: Option<Token>) {
        self.token = token;
    }

    pub fn list_books(&self) -> Result<Vec<Book>> {
        self.get_kept("/knowledge/documents", &[("shelf", "true".into())])
    }

    /// 書架的領域、難度、類型和本數（網頁書架的篩選列同一支）
    pub fn shelf_domains(&self) -> Result<Domains> {
        self.get_kept("/knowledge/domains", &[("shelf", "true".into())])
    }

    /// 圖書館書目，跟網頁 Library 分頁同一支：只看策展收進來的（status=auto），搜尋、篩選、排序都在後端。
    /// `query` 找書名、簡介、分類名；`page` 從 1 起，一頁 [`crate::shelf::LIBRARY_PAGE`] 本。
    /// 選了子領域只送子領域；只選大領域時後端會連它底下的一起算。`sort` 見 [`crate::shelf::LIBRARY_SORTS`]
    pub fn library_books(
        &self,
        f: &crate::shelf::Filter,
        sort: &str,
        query: &str,
        page: usize,
    ) -> Result<LibraryPage> {
        let mut q = vec![("status", "auto".to_string())];
        if let Some(d) = f.sub.or(f.domain) {
            q.push(("domain_id", d.to_string()));
        }
        if let Some(l) = &f.level {
            q.push(("level", l.clone()));
        }
        if let Some(n) = &f.nature {
            q.push(("nature", n.clone()));
        }
        q.push(("sort", sort.to_string()));
        let query: String = (query.trim().chars().take(crate::shelf::LIBRARY_Q_MAX)).collect();
        if !query.is_empty() {
            q.push(("q", query));
        }
        q.push(("page", page.to_string()));
        self.get_json("/knowledge/library/books", &q)
    }

    /// 把圖書館的一本加進書架（網頁「加入書架」同一支，要 library:write）。
    /// 後端只把那本標成在書架上，重送無害；id 是數字，直接放進網址
    pub fn add_to_shelf(&self, id: i64) -> Result<()> {
        let resp = self.post(
            &format!("/knowledge/library/books/{id}/add-to-shelf"),
            &serde_json::json!({}),
        )?;
        check(resp).map(|_| ())
    }

    /// 圖書館的領域、難度、類型和本數（只算策展收進來的，網頁 Library 分頁的篩選列同一支）
    pub fn library_domains(&self) -> Result<Domains> {
        self.get_json("/knowledge/domains", &[("source_type", "library".into())])
    }

    /// 所有書的進度，key 是 doc id 字串
    pub fn all_progress(&self) -> Result<HashMap<String, ProgressSummary>> {
        self.get_json("/knowledge/progress/all", &[])
    }

    /// 跟網頁閱讀器同一支 `GET /knowledge/document/{id}/download`。
    /// 串流寫進 `dest`；超過 `max_bytes` 回 [`ApiError::TooLarge`]，這時 `dest` 已寫了一部分：
    /// 用 [`crate::cache::BookCache::begin`] 的寫入器，沒 commit 就丟掉會刪掉暫存檔。`seen` 邊下載邊記收到多少。
    pub fn download_book(
        &self,
        id: i64,
        dest: &mut impl Write,
        max_bytes: u64,
        seen: &Got,
    ) -> Result<BookFormat> {
        let resp = self.get_big(&format!("/knowledge/document/{id}/download"))?;
        let fmt = book_format(&resp).ok_or_else(|| ApiError::Parse("書檔不是 pdf/epub".into()))?;
        seen.all
            .store(resp.body().content_length().unwrap_or(0), Ordering::Relaxed);
        copy_limited(resp, &mut Counting(dest, seen), max_bytes)?;
        // 收完了：接著拿進度、劃線時不算停住
        *seen.last.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(fmt)
    }

    /// 同一支的原檔，什麼格式都收（docx、txt…）：存到使用者選的 `path`。先寫旁邊的 .part，收完才換成正式檔名
    pub fn save_book(&self, id: i64, path: &std::path::Path) -> std::result::Result<(), String> {
        let resp = self
            .get_big(&format!("/knowledge/document/{id}/download"))
            .map_err(|e| format!("下載失敗：{e}"))?;
        let mut part = path.as_os_str().to_owned();
        part.push(".part");
        let part = std::path::PathBuf::from(part);
        let save = |e: std::io::Error| format!("存不進去：{e}");
        let mut out = std::fs::File::create(&part).map_err(save)?;
        let done = copy_limited(resp, &mut out, MAX_BOOK_BYTES)
            .map_err(|e| format!("下載失敗：{e}"))
            .and_then(|_| out.sync_all().map_err(save));
        drop(out);
        let done = done.and_then(|()| std::fs::rename(&part, path).map_err(save));
        if done.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        done
    }

    /// 封面圖（後端沒有就從書檔抽，外部網址會轉址過去；轉址一律不帶 Authorization，見 [`Client::new`]）
    /// 存一天（後端的 max-age）：一天內不連網；過了帶 ETag 問有沒有換，沒換（304）或連不上用存的。
    /// 存成「ETag、換行、圖」；這本沒有封面（404）記到後端說的時間（還在做的十分鐘、沒書檔的半天），存成「幾秒、換行、空的圖」
    pub fn thumbnail(&self, id: i64) -> Result<Vec<u8>> {
        let path = format!("/knowledge/documents/{id}/thumbnail");
        let slot = self.slot(&path, &[])?;
        let old = slot.as_ref().and_then(|(name, kept, _)| {
            let b = kept.get(name)?;
            let cut = b.iter().position(|c| *c == b'\n')?;
            let tag = String::from_utf8(b[..cut].to_vec()).ok()?;
            Some((tag, b[cut + 1..].to_vec(), kept.age(name)))
        });
        let old = match old {
            Some((tag, pic, age)) if pic.is_empty() && (self.only_kept || age < no_cover(&tag)) => {
                return Err(ApiError::Http(404));
            }
            Some((_, pic, age)) if !pic.is_empty() && (self.only_kept || age < COVER_FRESH) => {
                return Ok(pic);
            }
            None if self.only_kept => return Err(ApiError::Network("沒有上次的內容".into())),
            // 上次沒封面的：重問一次，問不到就是問不到
            o => o
                .map(|(tag, pic, _)| (tag, pic))
                .filter(|(_, pic)| !pic.is_empty()),
        };
        let keep = |tag: &str, pic: &[u8]| {
            if let Some((name, kept, round)) = &slot {
                kept.put(name, *round, &[tag.as_bytes(), b"\n", pic].concat());
            }
        };
        let auth = self.bearer()?;
        let got = again(|| {
            let mut req = (self.agent.get(self.url(&path))).header("Authorization", &auth);
            if let Some((tag, _)) = old.as_ref().filter(|(tag, _)| !tag.is_empty()) {
                req = req.header("If-None-Match", tag);
            }
            req.call()
        })
        .and_then(|resp| {
            if resp.status().as_u16() == 304 {
                return Ok(None);
            }
            if resp.status().as_u16() == 404 {
                let for_s = (resp.headers().get("cache-control"))
                    .and_then(|v| v.to_str().ok()?.split_once("max-age=")?.1.split(',').next())
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                return Ok(Some((for_s, Vec::new())));
            }
            let resp = check(resp)?;
            let tag = (resp.headers().get("etag"))
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            let mut pic = Vec::new();
            copy_limited(resp, &mut pic, MAX_THUMB_BYTES)?;
            Ok(Some((tag, pic)))
        });
        match (got, old) {
            (Ok(Some((tag, pic))), _) => {
                keep(&tag, &pic);
                if pic.is_empty() {
                    return Err(ApiError::Http(404));
                }
                Ok(pic)
            }
            (Ok(None), Some((tag, pic))) => {
                keep(&tag, &pic);
                Ok(pic)
            }
            (Ok(None), None) => Err(ApiError::Http(304)),
            (Err(ApiError::Network(_) | ApiError::Http(500..)), Some((_, pic))) => Ok(pic),
            (Err(e), _) => Err(e),
        }
    }

    pub fn get_progress(&self, id: i64) -> Result<Progress> {
        self.get_json(&format!("/knowledge/documents/{id}/progress"), &[])
    }

    /// 後端是覆寫（upsert），重送無害。帶 `updated_at` 時回伺服器現在的值（比伺服器舊的不寫，回的就是伺服器那筆）；
    /// 沒帶時後端只回 `{"message":…}`，這時回送出去的那份。
    pub fn save_progress(&self, id: i64, p: &Progress) -> Result<Progress> {
        let resp = self.post(&format!("/knowledge/documents/{id}/progress"), p)?;
        let v: serde_json::Value = check(resp)?.body_mut().read_json()?;
        if v.get("updated_at").is_none() {
            return Ok(p.clone());
        }
        Ok(serde_json::from_value(v)?)
    }

    pub fn annotations(&self, id: i64) -> Result<Vec<Annotation>> {
        self.get_json(&format!("/knowledge/documents/{id}/annotations"), &[])
    }

    /// 新增劃線。沒拿到回應（[`ApiError::Network`]）就用同一個 client_id 再送一次，只一次。
    pub fn create_annotation(&self, id: i64, a: &NewAnnotation) -> Result<Annotation> {
        let path = format!("/knowledge/documents/{id}/annotations");
        let resp = match self.post(&path, a) {
            Err(ApiError::Network(_)) => self.post(&path, a)?,
            r => r?,
        };
        Ok(check(resp)?.body_mut().read_json()?)
    }

    /// 改一筆劃線的顏色或筆記（後端只收本人、這本的）；回改好的那筆
    pub fn update_annotation(&self, id: i64, ann: i64, e: &AnnotationEdit) -> Result<Annotation> {
        let resp = self
            .agent
            .patch(self.url(&format!("/knowledge/documents/{id}/annotations/{ann}")))
            .header("Authorization", self.bearer()?)
            .send_json(e)?;
        Ok(check(resp)?.body_mut().read_json()?)
    }

    /// 刪劃線；已經不在（404）也算刪掉了（同書籤）
    pub fn delete_annotation(&self, id: i64, ann: i64) -> Result<()> {
        let resp = self
            .agent
            .delete(self.url(&format!("/knowledge/documents/{id}/annotations/{ann}")))
            .header("Authorization", self.bearer()?)
            .call()?;
        match check(resp) {
            Ok(_) | Err(ApiError::Http(404)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn bookmarks(&self, id: i64) -> Result<Vec<Bookmark>> {
        self.get_json(&format!("/knowledge/documents/{id}/bookmarks"), &[])
    }

    /// 新增書籤；同一處已經有就回那筆。沒拿到回應就用同一個 client_id 再送一次（同劃線）
    pub fn create_bookmark(&self, id: i64, b: &NewBookmark) -> Result<Bookmark> {
        let path = format!("/knowledge/documents/{id}/bookmarks");
        let resp = match self.post(&path, b) {
            Err(ApiError::Network(_)) => self.post(&path, b)?,
            r => r?,
        };
        Ok(check(resp)?.body_mut().read_json()?)
    }

    /// 刪書籤；已經不在（404）也算刪掉了
    pub fn delete_bookmark(&self, id: i64, bookmark: i64) -> Result<()> {
        let resp = self
            .agent
            .delete(self.url(&format!("/knowledge/documents/{id}/bookmarks/{bookmark}")))
            .header("Authorization", self.bearer()?)
            .call()?;
        match check(resp) {
            Ok(_) | Err(ApiError::Http(404)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// 登出：撤掉這把金鑰（後端只撤帶來的那把）。金鑰早就失效（401）也算撤掉了
    pub fn logout(&self) -> Result<()> {
        let resp = self.post("/api/v1/trend/link/logout", &serde_json::json!({}))?;
        match check(resp) {
            Ok(_) | Err(ApiError::Unauthorized) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// 跨書劃線清單
    pub fn all_annotations(
        &self,
        document_id: Option<i64>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Annotation>> {
        let mut q = vec![("limit", limit.to_string()), ("offset", offset.to_string())];
        if let Some(d) = document_id {
            q.push(("document_id", d.to_string()));
        }
        self.get_json("/knowledge/documents/annotations", &q)
    }

    /// 頁邊標記：這本書哪些句子已整理進 wiki
    pub fn book_links(&self, id: i64, page: Option<u32>) -> Result<BookLinks> {
        let q: Vec<_> = page.map(|p| ("page", p.to_string())).into_iter().collect();
        self.get_json(&format!("/knowledge/wiki/book-links/{id}"), &q)
    }

    /// 熱門清單（跟手機同一支 snapshots/list）
    pub fn trend_list(&self) -> Result<TrendList> {
        self.get_json("/api/v1/trend/snapshots/list", &[])
    }

    pub fn trend_status(&self) -> Result<TrendStatus> {
        self.get_json("/api/v1/trend/snapshots/status", &[])
    }

    /// 熱門的其他快照（feeds、trends、topics、videos），fetch.js 送上來的原樣；name 只由程式給
    pub fn trend_snapshot<T: serde::de::DeserializeOwned>(&self, name: &str) -> Result<T> {
        self.get_json(&format!("/api/v1/trend/snapshots/{name}"), &[])
    }

    /// feeds 快照帶站清單、來源名、狀態名（`?with=lists`，#783）：前端照後端給的畫，舊後端不認得參數就原樣回
    pub fn trend_feeds(&self) -> Result<serde_json::Value> {
        self.get_json(
            "/api/v1/trend/snapshots/feeds",
            &[("with", "lists".to_owned())],
        )
    }

    /// 同步的東西（收藏、主題、不想看的詞、播放進度…），跟網站同一支 `GET /api/v1/sync/items`（Nook 金鑰要 sync:read）。
    /// 不帶 since：回全部沒刪的。後端回 `{items, cursor}`，陣列也收；讀不懂的那筆跳過
    // shortcut: 每次全拉、不記 cursor；項目多到拉太久再改成帶 since 只拿變了的（刪掉的要另外記）
    pub fn sync_items(&self) -> Result<Vec<SyncItem>> {
        let v: serde_json::Value = self.get_json("/api/v1/sync/items", &[])?;
        let list = match v {
            serde_json::Value::Object(mut o) => o.remove("items").unwrap_or_default(),
            v => v,
        };
        Ok(lenient_vec(list))
    }

    /// 寫同步的東西（`PUT /api/v1/sync/items`，要 sync:write）。後端照 at 決定誰贏，重送無害。
    /// 一筆一筆送：後端一批裡有一筆不合格就整批不寫，分開送才不會一筆壞的拖垮別筆
    pub fn sync_push(&self, items: &[SyncItem]) -> Pushed {
        let mut out = Pushed::default();
        for it in items {
            let sent = self
                .bearer()
                .and_then(|b| {
                    Ok(self
                        .agent
                        .put(self.url("/api/v1/sync/items"))
                        .header("Authorization", b)
                        .send_json(serde_json::json!({ "items": [it] }))?)
                })
                .and_then(check);
            match sent {
                Ok(_) => out.sent.push(it.clone()),
                Err(e @ ApiError::Http(403 | 413 | 422)) => out.refused.push((it.clone(), e)),
                Err(e) => {
                    out.failed = Some(e);
                    break;
                }
            }
        }
        out
    }

    /// 「現在更新」、加了主題馬上搜：`POST /api/v1/trend/run?what=topics|videos|all`，家裡 Mac 的排程看到就跑 fetch.js，
    /// 跑的狀態照舊看 snapshots/status
    pub fn trend_run(&self, what: &str) -> Result<()> {
        if !matches!(what, "topics" | "videos" | "all") {
            return Err(ApiError::Parse(format!("不認得要更新什麼：{what}")));
        }
        check(self.post(
            &format!("/api/v1/trend/run?what={what}"),
            &serde_json::json!({}),
        )?)?;
        Ok(())
    }

    /// 「深入查」一題：後端排給情報查核員（#625），查完寫成報告，出現在報告清單；跑到哪看 status 的 report。
    /// 題目先過 [`crate::trend::ask_topic`]
    pub fn trend_report_run(&self, topic: &str) -> Result<()> {
        check(self.post(
            "/api/v1/trend/run?what=report",
            &serde_json::json!({ "topic": topic }),
        )?)?;
        Ok(())
    }

    /// YouTube 縮圖：直接跟 i.ytimg.com 拿（不帶金鑰）；id 不對就不打
    pub fn yt_thumb(&self, id: &str) -> Result<Vec<u8>> {
        let url = crate::trend::thumb_url(id)
            .ok_or_else(|| ApiError::Parse(format!("影片 id 不對：{id}")))?;
        let resp = check(self.agent.get(&url).call()?)?;
        let mut out = Vec::new();
        copy_limited(resp, &mut out, MAX_YT_THUMB_BYTES)?;
        Ok(out)
    }

    /// 報告清單；後端回陣列、`{reports}` 或 `{items}` 都收（同手機）
    pub fn trend_reports(&self) -> Result<Vec<TrendReport>> {
        let v: serde_json::Value = self.get_json("/api/v1/trend/reports", &[])?;
        let list = match v {
            serde_json::Value::Object(mut o) => o
                .remove("reports")
                .or_else(|| o.remove("items"))
                .unwrap_or_default(),
            v => v,
        };
        Ok(serde_json::from_value(list)?)
    }

    /// 一份報告的 HTML。名字只收 `[\w.-]`（同手機的白名單），不讓路徑跑出 reports/
    pub fn trend_report(&self, name: &str) -> Result<String> {
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
            || name.starts_with('.')
        {
            return Err(ApiError::Parse(format!("報告名字不對：{name}")));
        }
        #[derive(Deserialize)]
        struct Html {
            html: String,
        }
        let h: Html = self.get_json(&format!("/api/v1/trend/reports/{name}"), &[])?;
        Ok(h.html)
    }

    /// 這個平台最新一版（後端 #5915：跟網站、qt-app 同一支 `/api/v1/app/{platform}/latest`）。
    /// 版號要 x.y.z、sha256 要 64 碼，不對回 Parse；還沒放過檔是 Http(404)
    pub fn app_latest(&self, platform: &str) -> Result<AppRelease> {
        let mut v: AppRelease = self.get_json(&format!("/api/v1/app/{platform}/latest"), &[])?;
        v.sha256 = v.sha256.to_ascii_lowercase();
        v.check()?;
        v.changes = v.changes.map(|c| without_commit(&c).to_owned());
        Ok(v)
    }

    /// 下載一版的安裝檔寫進 `dest`，邊寫邊算 sha256，對不上回 Parse。回錯時 `dest` 已寫了一部分，呼叫端要刪掉
    pub fn download_app(
        &self,
        platform: &str,
        v: &AppRelease,
        dest: &mut impl Write,
    ) -> Result<()> {
        v.check()?;
        let resp = check(
            self.agent
                .get(self.url(&v.download_path(platform)))
                .header("Authorization", self.bearer()?)
                .config()
                // 傳到一半卡住也會停，畫面不會一直寫「下載中」
                .timeout_recv_body(Some(BIG_BODY))
                .build()
                .call()?,
        )?;
        let mut out = Hashing(dest, Sha256::new());
        copy_limited(resp, &mut out, MAX_APP_BYTES)?;
        let got: String = out
            .1
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if !got.eq_ignore_ascii_case(&v.sha256) {
            return Err(ApiError::Parse("下載的檔案對不上（sha256）".into()));
        }
        Ok(())
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// 這個 Client 連的站（結尾沒有斜線）
    pub fn site(&self) -> &str {
        &self.base
    }

    /// 同一個站、同一把金鑰（Android 的畫面重建時會再設一次同一把，不算換帳號）
    pub fn same_login(&self, other: &Client) -> bool {
        self.base == other.base && self.token == other.token
    }

    pub(crate) fn agent(&self) -> &ureq::Agent {
        &self.agent
    }

    pub(crate) fn fresh(&self) -> &ureq::Agent {
        &self.fresh
    }

    pub(crate) fn bearer(&self) -> Result<String> {
        if self.only_kept {
            return Err(ApiError::Network("沒有上次的內容".into()));
        }
        self.token
            .as_ref()
            .map(|t| format!("Bearer {}", t.0))
            .ok_or(ApiError::Unauthorized)
    }

    /// 只檢查有沒有回應，狀態碼交給 [`check`]（新增劃線要分得出「沒回應」）
    pub(crate) fn post(&self, path: &str, body: &impl Serialize) -> Result<Response<Body>> {
        Ok(self
            .agent
            .post(self.url(path))
            .header("Authorization", self.bearer()?)
            .send_json(body)?)
    }

    /// 後端幾十毫秒就回的那幾支（跟她、跟老師對話的）：回應偶爾會掉在路上（正式站大約 400 次一次，換版時更多），
    /// 等滿 `waits` 那一次的秒數就換新連線再送，不要傻等。只給多送一次也沒關係的：讀取、帶 key 的、做兩次一樣的。
    /// 502–504 是後端在換版，一樣再送；其他的錯、最後一次的錯照回
    pub(crate) fn brisk<T>(
        &self,
        waits: [u64; 3],
        send: impl Fn(&ureq::Agent, Duration) -> Result<T>,
    ) -> Result<T> {
        let wait = |i: usize| Duration::from_secs(waits[i]);
        for (i, agent) in [&self.agent, &self.fresh].into_iter().enumerate() {
            match send(agent, wait(i)) {
                Err(ApiError::Network(_) | ApiError::Http(502..=504)) => {
                    std::thread::sleep(Duration::from_millis(300 << i));
                }
                r => return r,
            }
        }
        send(&self.fresh, wait(2))
    }

    /// [`Client::brisk`] 的 GET，`hold`：後端說好最多等幾秒才回
    pub(crate) fn get_brisk<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        hold: u64,
    ) -> Result<T> {
        let auth = self.bearer()?;
        self.brisk(BRISK.map(|s| s + hold), |agent, wait| {
            let req = (agent.get(self.url(path)).header("Authorization", &auth))
                .query_pairs(query.iter().map(|(k, v)| (*k, v.as_str())));
            Ok(check(hurry(req, wait).call()?)?.body_mut().read_json()?)
        })
    }

    /// [`Client::brisk`] 的 POST：多送一次也沒關係的才用。`check` 是 [`check`] 或 [`check_detail`]
    /// 每次嘗試都重新取內容，等待期間手寫板可能已撤權。
    pub(crate) fn post_brisk<T: serde::de::DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: impl Fn() -> B,
        check: fn(Response<Body>) -> Result<Response<Body>>,
    ) -> Result<T> {
        let auth = self.bearer()?;
        self.brisk(BRISK, |agent, wait| {
            let req = agent.post(self.url(path)).header("Authorization", &auth);
            Ok(check(hurry(req, wait).send_json(body())?)?
                .body_mut()
                .read_json()?)
        })
    }

    pub(crate) fn put(&self, path: &str, body: &impl Serialize) -> Result<Response<Body>> {
        Ok(self
            .agent
            .put(self.url(path))
            .header("Authorization", self.bearer()?)
            .send_json(body)?)
    }

    /// 大檔（書最多 300MB、波形 256MB）：body 上限放寬到 [`BIG_BODY`]，慢網路才下得完
    pub(crate) fn get_big(&self, path: &str) -> Result<Response<Body>> {
        let auth = self.bearer()?;
        check(again(|| {
            self.agent
                .get(self.url(path))
                .header("Authorization", &auth)
                .config()
                .timeout_recv_body(Some(BIG_BODY))
                .build()
                .call()
        })?)
    }

    pub(crate) fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Response<Body>> {
        self.get_in(path, query, BODY)
    }

    /// `body`：內容整段收完最多等多久
    fn get_in(
        &self,
        path: &str,
        query: &[(&str, String)],
        body: Duration,
    ) -> Result<Response<Body>> {
        self.get_unless(path, query, body, None)
    }

    /// `tag`：手上那份的 ETag，沒變後端回 304
    fn get_unless(
        &self,
        path: &str,
        query: &[(&str, String)],
        body: Duration,
        tag: Option<&str>,
    ) -> Result<Response<Body>> {
        let auth = self.bearer()?;
        let tag = tag.map(str::to_owned);
        let get = |agent: &ureq::Agent, wait| {
            let query: Vec<_> = (query.iter())
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect();
            let (agent, url, auth) = (agent.clone(), self.url(path), auth.clone());
            let tag = tag.clone();
            move || {
                again(|| {
                    let mut req = agent.get(&url).header("Authorization", &auth);
                    if let Some(t) = &tag {
                        req = req.header("If-None-Match", t);
                    }
                    req.query_pairs(query.iter().map(|(k, v)| (k, v)))
                        .config()
                        .timeout_recv_response(Some(Duration::from_secs(wait)))
                        .timeout_recv_body(Some(body))
                        .build()
                        .call()
                })
            }
        };
        // 10 秒沒回：可能掉在路上，也可能只是慢。換新連線再要一次，原本那次留著一起等，最多還是 30 秒
        let after = Duration::from_secs(10);
        let r = race(after, get(&self.agent, 30), get(&self.fresh, 20))?;
        match r.status().as_u16() {
            304 if tag.is_some() => Ok(r),
            _ => check(r),
        }
    }

    pub(crate) fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        match self.get_in(path, query, JSON_BODY)?.body_mut().read_json() {
            // 內容收到一半才斷：整個重拿一次
            Err(ureq::Error::Io(_)) => {}
            Err(ureq::Error::Json(e)) if e.is_io() => {}
            r => return Ok(r?),
        }
        Ok(self
            .get_in(path, query, JSON_BODY)?
            .body_mut()
            .read_json()?)
    }

    /// 同 [`Client::get_json`]，讀得懂的存一份給 [`Client::last`]
    pub(crate) fn get_kept<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        self.get_saved(path, query, false)
    }

    /// 同 [`Client::get_kept`]，再記 ETag：沒變就用存的，不重抓（給大的）
    pub(crate) fn get_tagged<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        self.get_saved(path, query, true)
    }

    fn get_saved<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        tagged: bool,
    ) -> Result<T> {
        let Some((name, kept, round)) = self.slot(path, query)? else {
            return self.get_json(path, query);
        };
        let parse = |b: &[u8]| serde_json::from_slice(b).map_err(ApiError::from);
        if self.only_kept {
            let b = (kept.get(&name)).ok_or(ApiError::Network("沒有上次的內容".into()))?;
            return parse(&b);
        }
        // 讀不懂的那份不算：整份重拿
        let old = (tagged.then(|| kept.tagged(&name)).flatten())
            .and_then(|(tag, b)| Some((tag, parse(&b).ok()?)));
        let read = || {
            let mut r = self.get_unless(path, query, JSON_BODY, old.as_ref().map(|o| &*o.0))?;
            if r.status().as_u16() == 304 {
                return Ok(Ok(None));
            }
            let tag = (r.headers().get("etag")).and_then(|v| v.to_str().ok().map(str::to_owned));
            Ok::<_, ApiError>(r.body_mut().read_to_vec().map(|b| Some((tag, b))))
        };
        let new = match read()? {
            // 內容收到一半才斷：整個重拿一次
            Err(ureq::Error::Io(_)) => read()??,
            r => r?,
        };
        let Some((tag, body)) = new else {
            return (old.map(|o| o.1)).ok_or(ApiError::Http(304));
        };
        let got = parse(&body)?;
        kept.put(&name, round, &body);
        if tagged {
            kept.put_tag(&name, round, tag.as_deref(), &body);
        }
        Ok(got)
    }

    /// 這個網址存在哪：檔名、存檔、開始拿時的回合；沒有 [`Client::keep_in`] 是 None
    pub(crate) fn slot(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Option<(String, &Kept, u64)>> {
        let Some((kept, round)) = &self.kept else {
            return Ok(None);
        };
        let token = self.token.as_ref().ok_or(ApiError::Unauthorized)?;
        let mut parts = vec![self.base.as_str(), &token.0, path];
        parts.extend(query.iter().flat_map(|(k, v)| [*k, v.as_str()]));
        Ok(Some((crate::kept::name(&parts), kept, *round)))
    }
}

/// 第一、二、三次各等幾秒：平常 0.03 秒就回，最久的不到 1 秒；手機訊號差、後端很慢時第三次等得到
pub(crate) const BRISK: [u64; 3] = [3, 6, 30];

/// 連線、等回應、收內容各最多等 `wait`
pub(crate) fn hurry<B>(req: ureq::RequestBuilder<B>, wait: Duration) -> ureq::RequestBuilder<B> {
    req.config()
        .timeout_resolve(Some(wait))
        .timeout_connect(Some(wait))
        .timeout_recv_response(Some(wait))
        .timeout_recv_body(Some(wait))
        .build()
}

/// 連線被切斷就重送，只給讀取用（重送無害）：手機換網路、開關 VPN、回到前景時，系統會砍掉還留著重用的連線，
/// 第一個請求就失敗。同一站最多留 3 條閒置的（ureq 預設），重送 3 次一定會開到新的；逾時不重送
pub(crate) fn again(
    send: impl Fn() -> std::result::Result<Response<Body>, ureq::Error>,
) -> Result<Response<Body>> {
    for ms in [0, 300, 900] {
        match send() {
            Err(ureq::Error::Io(_)) => std::thread::sleep(Duration::from_millis(ms)),
            r => return Ok(r?),
        }
    }
    Ok(send()?)
}

/// 先送 `first`；連不上、或 `after` 還沒回就送 `second`，兩個一起等，先拿到回應的算；都沒有就回最後那個的錯。
/// 只給讀取用；晚到的那份丟掉
fn race<T: Send + 'static>(
    after: Duration,
    first: impl FnOnce() -> Result<T> + Send + 'static,
    second: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let (tx, rx) = mpsc::channel();
    let late = tx.clone();
    std::thread::spawn(move || late.send(first()));
    match rx.recv_timeout(after) {
        Ok(Err(_)) => return second(),
        Ok(r) => return r,
        Err(_) => std::thread::spawn(move || tx.send(second())),
    };
    let gone = |_| ApiError::Network("沒有回應".into());
    match rx.recv().map_err(gone)? {
        Err(_) => rx.recv().map_err(gone)?,
        r => r,
    }
}

pub(crate) fn check(resp: Response<Body>) -> Result<Response<Body>> {
    match resp.status().as_u16() {
        200..=299 => Ok(resp),
        401 => Err(ApiError::Unauthorized),
        s => Err(ApiError::Http(s)),
    }
}

/// 同 [`check`]，但 4xx 的 `detail` 是字串（或帶 `words` 的物件）時交回 [`ApiError::Refused`]，畫面照原話寫（同網頁）；401、403 照舊
pub(crate) fn check_detail(mut resp: Response<Body>) -> Result<Response<Body>> {
    let s = resp.status().as_u16();
    if !(400..500).contains(&s) || matches!(s, 401 | 403) {
        return check(resp);
    }
    let detail = resp
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_json::<serde_json::Value>()
        .ok()
        .and_then(|v| {
            // 字串，或 {code, words}（教室的 AI 額度用完 409 ai_out）就照 words 寫
            let d = v.get("detail")?;
            let d = d.as_str().or_else(|| d.get("words")?.as_str())?;
            Some(d.trim().to_owned())
        })
        .filter(|d| !d.is_empty());
    Err(detail.map_or(ApiError::Http(s), |d| ApiError::Refused(s, d)))
}

/// 後端一律回 application/octet-stream，型態看 Content-Disposition 檔名的副檔名
fn book_format(resp: &Response<Body>) -> Option<BookFormat> {
    let h = |name| {
        resp.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let ct = h("content-type");
    if ct.starts_with("application/pdf") {
        return Some(BookFormat::Pdf);
    }
    if ct.starts_with("application/epub+zip") {
        return Some(BookFormat::Epub);
    }
    let cd = h("content-disposition");
    match cd.rsplit('.').next()?.trim_end_matches(['"', ';', ' ']) {
        "pdf" if cd.contains("filename") => Some(BookFormat::Pdf),
        "epub" if cd.contains("filename") => Some(BookFormat::Epub),
        _ => None,
    }
}

/// 寫進去的同時算 sha256
pub(crate) struct Hashing<'a, W>(pub(crate) &'a mut W, pub(crate) Sha256);

impl<W: Write> Write for Hashing<'_, W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.0.write(b)?;
        self.1.update(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// 一本書下載了多少（位元組），下載的執行緒寫、畫面讀
#[derive(Debug, Default)]
pub struct Got {
    got: AtomicU64,
    all: AtomicU64,
    /// 上次收到東西的時候
    last: Mutex<Option<Instant>>,
}

impl Got {
    /// 收過書檔後，已經一段時間沒有新資料。
    pub fn stalled(&self) -> bool {
        self.last
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|t| t.elapsed() >= QUIET)
    }

    /// 「下載中… 12 / 80 MB」；還沒開始收是 None。不知道全部多大（或後端壓縮過、對不起來）就只寫收了多少。
    /// 停了 [`QUIET`] 沒收到東西就在後面說一聲
    pub fn line(&self) -> Option<String> {
        let mb = |n: u64| n.div_ceil(1_000_000);
        let (got, all) = (
            self.got.load(Ordering::Relaxed),
            self.all.load(Ordering::Relaxed),
        );
        let quiet = match self.stalled() {
            true => "，停住了，還在等…",
            false => "",
        };
        (got > 0).then(|| match all >= got {
            true => format!("下載中… {} / {} MB{quiet}", mb(got), mb(all)),
            false => format!("下載中… {} MB{quiet}", mb(got)),
        })
    }
}

struct Counting<'a, W>(&'a mut W, &'a Got);

impl<W: Write> Write for Counting<'_, W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.0.write(b)?;
        self.1.got.fetch_add(n as u64, Ordering::Relaxed);
        *self.1.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

pub(crate) fn copy_limited(resp: Response<Body>, dest: &mut impl Write, max: u64) -> Result<u64> {
    copy_until(resp, dest, max, STALL)
}

/// 讀在另一條執行緒：ureq 只有「整段收完」的上限，停在半路時讀的那下醒不過來。
/// 放棄之後那條等連線斷掉（或又收到東西）就自己結束，不會再寫進 `dest`
fn copy_until(
    resp: Response<Body>,
    dest: &mut impl Write,
    max: u64,
    stall: Duration,
) -> Result<u64> {
    if resp.body().content_length().is_some_and(|n| n > max) {
        return Err(ApiError::TooLarge(max));
    }
    let io = |e: std::io::Error| ApiError::from(ureq::Error::from(e));
    let (tx, rx) = std::sync::mpsc::sync_channel::<std::io::Result<Vec<u8>>>(4);
    let mut r = resp.into_body().into_reader().take(max + 1);
    std::thread::Builder::new()
        .name("nook-download".into())
        .spawn(move || loop {
            let mut buf = vec![0; 64 * 1024];
            let got = match r.read(&mut buf) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                got => got,
            };
            let last = !matches!(got, Ok(n) if n > 0);
            let sent = tx.send(got.map(|n| {
                buf.truncate(n);
                buf
            }));
            if last || sent.is_err() {
                return;
            }
        })
        .map_err(io)?;
    let mut n = 0;
    loop {
        // 讀的那條一定先送結尾（空的）或錯誤才走；沒送就不見是它當掉，也當斷線
        let part = (rx.recv_timeout(stall))
            .map_err(|_| ApiError::Network("收到一半停住了，檢查網路".into()))?
            .map_err(io)?;
        if part.is_empty() {
            return Ok(n);
        }
        n += part.len() as u64;
        dest.write_all(&part).map_err(io)?;
        if n > max {
            return Err(ApiError::TooLarge(max));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 資料夾裡沒有留下下載到一半的檔
    fn no_part(dir: &std::path::Path) -> bool {
        !(std::fs::read_dir(dir).unwrap())
            .any(|e| e.unwrap().file_name().to_string_lossy().ends_with(".part"))
    }

    /// 新版：版號只收 x.y.z 數字、sha256 64 碼，下載路徑用核過的版號自己組
    #[test]
    fn app_release_checks_version_and_sha() {
        let r = |v: &str, sha: &str| AppRelease {
            version: v.into(),
            size: None,
            sha256: sha.into(),
            changes: None,
        };
        let sha = "a".repeat(64);
        let ok = r("0.1.180", &sha);
        assert!(ok.check().is_ok());
        assert_eq!(ok.build(), 180);
        assert_eq!(
            ok.download_path(APP_ANDROID),
            "/api/v1/app/nook-android/0.1.180/download"
        );
        for bad in ["0.1", "0.1.180.1", "0.1.x", "0.1.", "../1.2", "0.1.18%2F"] {
            assert!(r(bad, &sha).check().is_err(), "{bad}");
        }
        assert!(r("0.1.180", "abc").check().is_err());
        assert!(r("0.1.180", &"g".repeat(64)).check().is_err());
    }

    #[test]
    fn release_notes_drop_the_commit_line() {
        let c = format!("commit {}", "6a0ae355".repeat(5));
        assert_eq!(
            without_commit(&format!("- 改了甲\n- 改了乙\n\n{c}\n")),
            "- 改了甲\n- 改了乙"
        );
        assert_eq!(without_commit(&c), "");
        assert_eq!(
            without_commit("- 改了甲\n- commit 說明"),
            "- 改了甲\n- commit 說明"
        );
    }

    /// 下載安裝檔：走自己組的路徑、帶金鑰；sha256 對得上才算成功，對不上、後端回錯都回 Err
    #[test]
    fn download_app_checks_sha() {
        // "abc" 的 sha256（FIPS 180-2 的範例）
        let rel = |sha: &str| AppRelease {
            version: "0.1.200".into(),
            size: None,
            sha256: sha.into(),
            changes: None,
        };
        let good = rel("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let (base, h) = serve(reply("200 OK", "", b"abc"));
        let mut out = Vec::new();
        client(&base)
            .download_app(APP_MAC, &good, &mut out)
            .unwrap();
        assert_eq!(out, b"abc");
        let head = h.join().unwrap();
        assert!(
            head.starts_with("get /api/v1/app/nook-mac/0.1.200/download "),
            "{head}"
        );
        assert!(head.contains("authorization: bearer tok-123"), "{head}");

        let (base, h) = serve(reply("200 OK", "", b"abd"));
        let bad = client(&base).download_app(APP_MAC, &good, &mut Vec::new());
        assert!(matches!(bad, Err(ApiError::Parse(_))), "{bad:?}");
        h.join().unwrap();

        let (base, h) = serve(reply("404 Not Found", "", b"{}"));
        let gone = client(&base).download_app(APP_MAC, &good, &mut Vec::new());
        assert!(matches!(gone, Err(ApiError::Http(404))), "{gone:?}");
        h.join().unwrap();
        // 版號、sha 沒核過的不會發請求（這個網址沒人聽）
        assert!(matches!(
            client("http://127.0.0.1:9").download_app(APP_MAC, &rel("x"), &mut Vec::new()),
            Err(ApiError::Parse(_))
        ));
    }

    #[test]
    fn 內容對不上_畫面寫人看得懂的一句() {
        let e: ApiError = serde_json::from_str::<Vec<u8>>("{}").unwrap_err().into();
        assert_eq!(e.to_string(), BAD_REPLY);
        // 收到的 JSON 對不上（統計那次缺 daily）：不會把 missing field 那句丟給他
        let (base, h) = serve(reply("200 OK", "", b"{}"));
        let got = client(&base).get_json::<Vec<u8>>("/x", &[]);
        assert_eq!(got.unwrap_err().to_string(), BAD_REPLY);
        h.join().unwrap();
        // 自己寫的原因照舊看得到，前面不加術語
        assert_eq!(
            ApiError::Parse("只能附圖片".into()).to_string(),
            "只能附圖片"
        );
    }

    #[test]
    fn utc_時間格式() {
        assert_eq!(utc_from_secs(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_from_secs(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc_from_secs(1_797_298_200), "2026-12-15T01:30:00Z");
        assert!(utc_now().ends_with('Z'));
    }
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    /// 收一個請求、回 `resp`（完整 HTTP 回應），交回收到的請求標頭（小寫）；有本文的話接在最後一個 `\r\n` 後面
    fn serve(resp: Vec<u8>) -> (String, thread::JoinHandle<String>) {
        let (base, h) = serve_many(vec![resp]);
        (base, thread::spawn(move || h.join().unwrap().remove(0)))
    }

    /// 照順序收幾個請求（一個連線一個），各回一份
    pub(crate) fn serve_many(resps: Vec<Vec<u8>>) -> (String, thread::JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let h = thread::spawn(move || {
            let mut heads = Vec::new();
            for resp in resps {
                let (s, _) = l.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    head.push_str(&line.to_ascii_lowercase());
                }
                let mut len = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .map_or(0, |v| v.trim().parse().unwrap());
                if head.contains("transfer-encoding: chunked") {
                    // 一塊就送完：一行長度（十六進位）＋一塊
                    let mut size = String::new();
                    r.read_line(&mut size).unwrap();
                    len = usize::from_str_radix(size.trim(), 16).unwrap();
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                head.push_str(&String::from_utf8_lossy(&body));
                let mut s = s;
                let _ = s.write_all(&resp);
                heads.push(head);
            }
            heads
        });
        (base, h)
    }

    pub(crate) fn reply(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        let mut v = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
            body.len()
        )
        .into_bytes();
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn 讀wiki頁_開頭重複的標題已拿掉() {
        let body = r##"{"slug":"a","title":"譜半徑","markdown":"# 譜半徑\n\n前言","headings":[{"level":1,"text":"譜半徑","anchor":"t"}]}"##;
        let (base, h) = serve(reply("200 OK", "", body.as_bytes()));
        let p = client(&base).wiki_page("a").unwrap();
        h.join().unwrap();
        assert_eq!((&*p.markdown, p.headings.len()), ("前言", 0));
    }

    pub(crate) fn client(base: &str) -> Client {
        Client::new(base, Some(Token("tok-123".into()))).unwrap()
    }

    /// 晶片模擬（#680）：打對方法和路徑；429、409 說人話；波形核過 sha256 才交出，下載過的不再拿
    #[test]
    fn 模擬_路徑_錯誤_下載核_sha() {
        let run = br#"{"id":"r-1","design":"alu","flow":"icarus","status":"queued","artifacts":[],
            "worker":{"online":false,"busy":false,"reason":""}}"#;
        let (base, h) = serve_many(vec![
            reply(
                "200 OK",
                "",
                br#"{"designs":[{"name":"alu"}],"worker":{"online":true}}"#,
            ),
            reply("202 Accepted", "", run),
            reply("429 Too Many Requests", "", br#"{"detail":"x"}"#),
            reply("409 Conflict", "", br#"{"detail":"x"}"#),
            reply("200 OK", "", b"abc"),
            reply("200 OK", "", b"abd"),
        ]);
        let c = client(&base);
        assert_eq!(c.eda_designs().unwrap().designs[0].name, "alu");
        let r = c.eda_start("alu", "icarus").unwrap();
        assert_eq!(r.status_text(), "排隊中");
        assert_eq!(
            r.worker.unwrap().text(),
            "模擬機離線（送了會排隊，等它上線）"
        );
        let e = c.eda_start("alu", "verilator").unwrap_err();
        assert_eq!(
            crate::eda::error_text(&e),
            "排隊已滿（最多 5 個），等前面的跑完"
        );
        let e = c.eda_cancel("r-1").unwrap_err();
        assert_eq!(crate::eda::error_text(&e), "這筆已經結束了");

        let dir = std::env::temp_dir().join(format!("nook-eda-dl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let done = crate::eda::Run {
            id: "r-1".into(),
            status: "done".into(),
            artifacts: vec![crate::eda::Artifact {
                name: "wave.vcd".into(),
                size: 3,
                // "abc" 的 sha256（大寫也收）
                sha256: "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD".into(),
            }],
            ..Default::default()
        };
        let p = c.eda_artifact(&done, "wave.vcd", &dir).unwrap();
        assert_eq!(p, dir.join("r-1").join("wave.vcd"));
        assert_eq!(std::fs::read(&p).unwrap(), b"abc");
        // 下載過、對得上：不發請求
        assert_eq!(c.eda_artifact(&done, "wave.vcd", &dir).unwrap(), p);
        // 檔被改了：重拿，這次後端給錯的內容 → 不交出、不留 .part
        std::fs::write(&p, b"zzz").unwrap();
        let e = c.eda_artifact(&done, "wave.vcd", &dir).unwrap_err();
        assert_eq!(e, "下載的 wave.vcd 對不上（sha256）");
        assert!(no_part(&dir.join("r-1")));
        let _ = std::fs::remove_dir_all(&dir);

        let heads = h.join().unwrap();
        let path = |i: usize, p: &str| assert!(heads[i].starts_with(p), "{}", heads[i]);
        // 清單不帶 fields（後端 #6144 起預設就是全部欄位、files 不含原始碼）
        path(0, "get /api/v1/eda/designs ");
        path(1, "post /api/v1/eda/runs ");
        assert!(
            heads[1].contains(r#""design": "alu""#) && heads[1].contains(r#""flow": "icarus""#),
            "{}",
            heads[1]
        );
        path(3, "delete /api/v1/eda/runs/r-1 ");
        path(4, "get /api/v1/eda/runs/r-1/artifacts/wave.vcd ");
        path(5, "get /api/v1/eda/runs/r-1/artifacts/wave.vcd ");
    }

    /// 範例（#687）：要開的檔（.sch 連同 .sym）下載到同一個資料夾、核過 sha256 才交出 open 的路徑；
    /// 沒要開的版圖不抓，點到才抓；下載過的不再拿；
    /// 有一個對不上整個不交出；檔名不對、open 不在清單裡，一個請求都不發
    #[test]
    fn 範例_只下載要開的_核_sha() {
        let (base, h) = serve_many(vec![
            reply(
                "200 OK",
                "",
                br#"{"examples":[{"id":"inv","files":[{"name":"inv.sch"}],"open":"inv.sch"}]}"#,
            ),
            reply("200 OK", "", b"abc"),
            reply("200 OK", "", b"abd"),
            // 點版圖才抓版圖
            reply("200 OK", "", b"abc"),
            // 第二輪：.sch 被改了要重拿，這次後端給錯的
            reply("200 OK", "", b"abd"),
        ]);
        let c = client(&base);
        assert_eq!(c.eda_examples().unwrap()[0].open, "inv.sch");
        // "abc"、"abd" 的 sha256
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let abd = "a52d159f262b2c6ddb724a61840befc36eb30c88877a4030b65cbe86298449c9";
        let file = |name: &str, sha: &str| crate::eda::ExampleFile {
            name: name.into(),
            sha256: sha.into(),
            ..Default::default()
        };
        let mut ex = crate::eda::Example {
            id: "inv".into(),
            open: "inv.sch".into(),
            files: vec![
                file("inv.sch", abc),
                file("inv.sym", abd),
                file("layout.gds", abc),
            ],
            ..Default::default()
        };
        let dir = std::env::temp_dir().join(format!("nook-eda-ex-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let at = dir.join("examples").join("inv");
        assert_eq!(c.eda_example(&ex, &dir).unwrap(), at.join("inv.sch"));
        assert_eq!(std::fs::read(at.join("inv.sym")).unwrap(), b"abd");
        assert!(!at.join("layout.gds").exists());
        // 下載過、對得上：不發請求
        assert_eq!(c.eda_example(&ex, &dir).unwrap(), at.join("inv.sch"));
        // 收進來的範例沒寫 open：照五步開第一個有檔的（這裡是電路圖那步的 inv.sch）
        ex.open.clear();
        assert_eq!(c.eda_example(&ex, &dir).unwrap(), at.join("inv.sch"));
        let gds = ex.with_open(2).unwrap();
        assert_eq!(c.eda_example(&gds, &dir).unwrap(), at.join("layout.gds"));
        ex.open = "inv.sch".into();
        std::fs::write(at.join("inv.sch"), b"zzz").unwrap();
        let e = c.eda_example(&ex, &dir).unwrap_err();
        assert_eq!(e, "下載的 inv.sch 對不上（sha256）");
        assert!(no_part(&at));
        assert_eq!(std::fs::read(at.join("inv.sch")).unwrap(), b"zzz");

        // 下面都不發請求（假伺服器只剩 0 個回應，發了會連不上變成「下載失敗」）
        ex.files[1].name = "../inv.sym".into();
        let e = c.eda_example(&ex, &dir).unwrap_err();
        assert_eq!(e, "範例的檔名不對：../inv.sym");
        ex.files[1].name = "inv.sym".into();
        ex.open = "other.sch".into();
        assert_eq!(
            c.eda_example(&ex, &dir).unwrap_err(),
            "這個範例沒有 other.sch"
        );
        // 沒寫 open、五步也都沒有檔（只剩 .sym）：不發請求、說清楚
        let only_sym = crate::eda::Example {
            open: String::new(),
            files: vec![ex.files[1].clone()],
            ..ex.clone()
        };
        assert_eq!(
            c.eda_example(&only_sym, &dir).unwrap_err(),
            "這個範例沒有檔可以開"
        );
        ex.open = "inv.sch".into();
        ex.id = "../x".into();
        assert!(c
            .eda_example(&ex, &dir)
            .unwrap_err()
            .starts_with("範例的 id 不對"));
        let _ = std::fs::remove_dir_all(&dir);

        let heads = h.join().unwrap();
        let path = |i: usize, p: &str| assert!(heads[i].starts_with(p), "{}", heads[i]);
        path(0, "get /api/v1/eda/examples ");
        path(1, "get /api/v1/eda/examples/inv/files/inv.sch ");
        path(2, "get /api/v1/eda/examples/inv/files/inv.sym ");
        path(3, "get /api/v1/eda/examples/inv/files/layout.gds ");
        path(4, "get /api/v1/eda/examples/inv/files/inv.sch ");
    }

    /// 學習路線跟各級個數一起拿、照順序；舊後端回整包（沒寫第幾個）當沒有，路線讀不到清單照舊；搜尋、只看有波形的時不拿
    #[test]
    fn 範例清單_學習路線() {
        let head = || {
            reply(
                "200 OK",
                "",
                r#"{"examples":[],"levels":["入門"],"total":7,"counts":{"level":{"入門":7}}}"#
                    .as_bytes(),
            )
        };
        let (base, h) = serve_many(vec![
            head(),
            reply(
                "200 OK",
                "",
                r#"{"examples":[{"id":"b","path":{"no":2,"goal":"乙"}},{"id":"a","path":{"no":1,"goal":"甲"}}]}"#.as_bytes(),
            ),
            head(),
            reply("200 OK", "", br#"{"examples":[{"id":"a"}]}"#),
            head(),
            reply("422 Unprocessable Entity", "", b"{}"),
            head(),
            head(),
        ]);
        let c = client(&base);
        let all = crate::eda::ExQuery::default();
        let p = c.eda_examples_head(&all).unwrap().path.unwrap();
        assert_eq!(
            p.iter()
                .map(|x| (x.id.as_str(), x.path.as_ref().unwrap().goal.as_str()))
                .collect::<Vec<_>>(),
            [("a", "甲"), ("b", "乙")]
        );
        assert_eq!(c.eda_examples_head(&all).unwrap().path.unwrap().len(), 0);
        let p = c.eda_examples_head(&all).unwrap();
        assert!(p.path.is_none() && p.total == Some(7));
        // 只看有波形的：拿了路線就會吃掉下一次的回應
        let wave = crate::eda::ExQuery {
            wave: true,
            ..Default::default()
        };
        assert!(c.eda_examples_head(&wave).unwrap().path.is_none());
        let q = crate::eda::ExQuery {
            q: "alu".into(),
            ..Default::default()
        };
        assert!(c.eda_examples_head(&q).unwrap().path.is_none());
        let heads = h.join().unwrap();
        assert!(heads[6].contains("&wave=1 "), "{}", heads[6]);
        assert!(
            heads[1].starts_with("get /api/v1/eda/examples?fields=summary&path=1 "),
            "{}",
            heads[1]
        );
    }

    /// 進度跟著人走：不存本機；舊後端不認 mine、那幾格沒有或壞的，就當還沒有
    #[test]
    fn 照順序學的進度() {
        let one = r#"{"examples":[{"id":"a","path":{"no":1,"goal":"甲","labs":{"total":3,"right":2,"again":["q3",5]}}},{"id":"b","path":{"no":2,"goal":"乙"}},{"id":"c","path":{"no":3,"labs":7}},{"id":"d"}]}"#;
        let (base, h) = serve_many(vec![reply("200 OK", "", one.as_bytes())]);
        let c = client(&base);
        let got = c.eda_path_labs().unwrap();
        assert_eq!(got.keys().collect::<Vec<_>>(), ["a"]);
        assert_eq!((got["a"].total, got["a"].right), (3, 2));
        assert_eq!(got["a"].again, ["q3"]);
        let heads = h.join().unwrap();
        assert!(
            heads[0].starts_with("get /api/v1/eda/examples?fields=summary&path=1&mine=1 "),
            "{}",
            heads[0]
        );
        assert!(c.last().eda_path_labs().is_err());
    }

    /// #854：新後端照它給的；舊後端（沒有 total）在本機篩。帶的參數照順序，搜尋字截 100 字；詳情 id 先核
    #[test]
    fn 範例清單_分頁和詳情() {
        let (base, h) = serve_many(vec![
            reply(
                "200 OK",
                "",
                r#"{"examples":[{"id":"a","level":"入門","source_set":"tinytapeout","steps":{"rtl":{"state":"ok"}}}],"levels":["入門"],"total":7,"counts":{"level":{"入門":7},"source":{"tinytapeout":7}}}"#.as_bytes(),
            ),
            reply(
                "200 OK",
                "",
                r#"{"examples":[{"id":"a","level":"入門","files":[{"name":"a.v"}]},{"id":"b","level":"進階"}],"levels":["入門","基礎","進階"]}"#.as_bytes(),
            ),
            reply("200 OK", "", br#"{"id":"a","files":[{"name":"a.v"}],"open":"a.v"}"#),
        ]);
        let c = client(&base);
        let q = crate::eda::ExQuery {
            q: "x".repeat(120),
            level: Some("入門".into()),
            source: Some("tinytapeout".into()),
            wave: true,
        };
        let p = c.eda_examples_page(&q, 50, 50).unwrap();
        assert_eq!((p.total, p.examples[0].is_summary()), (Some(7), true));
        assert_eq!(p.examples[0].source_set, "tinytapeout");
        let old = crate::eda::ExQuery {
            level: Some("進階".into()),
            ..Default::default()
        };
        let p = c.eda_examples_page(&old, 0, 50).unwrap();
        assert_eq!(p.total, Some(1));
        assert_eq!(p.examples[0].id, "b");
        assert_eq!(p.counts.level["入門"], 1);
        assert_eq!(c.eda_example_detail("a").unwrap().open, "a.v");
        assert!(c.eda_example_detail("../a").is_err());
        let heads = h.join().unwrap();
        let x100 = "x".repeat(100);
        assert!(heads[0].starts_with(&format!(
            "get /api/v1/eda/examples?fields=summary&offset=50&limit=50&q={x100}&level=%e5%85%a5%e9%96%80&source=tinytapeout&wave=1 "
        )), "{}", heads[0]);
        assert!(
            heads[1]
                .starts_with("get /api/v1/eda/examples?fields=summary&offset=0&limit=50&level="),
            "{}",
            heads[1]
        );
        assert!(
            heads[2].starts_with("get /api/v1/eda/examples/a "),
            "{}",
            heads[2]
        );
        assert_eq!(heads.len(), 3);
    }

    /// 沒有待核准的：再拿連著的算續期（後端照 status 篩，只拿 pending 永遠看不到要續期的）
    #[test]
    fn 重送_只有暫時性的錯() {
        assert!(ApiError::Network("斷了".into()).retryable());
        // 原因用中文說；認不得的留原文
        let say = |k, m: &str| {
            ApiError::from(ureq::Error::Io(std::io::Error::new(k, m.to_string()))).to_string()
        };
        use std::io::ErrorKind as K;
        assert_eq!(
            say(K::UnexpectedEof, "Peer disconnected"),
            "連線失敗：中途斷線"
        );
        assert_eq!(
            say(K::ConnectionRefused, "Connection refused"),
            "連線失敗：連不上伺服器，檢查網路"
        );
        assert!(
            say(K::InvalidData, "invalid peer certificate: UnknownIssuer").contains("安全憑證")
        );
        assert!(say(K::StorageFull, "No space left").contains("No space left"));
        assert!(ApiError::Http(503).retryable());
        assert!(ApiError::Http(429).retryable());
        assert!(!ApiError::Http(404).retryable());
        assert!(!ApiError::Refused(400, "不收".into()).retryable());
        assert!(!ApiError::Unauthorized.retryable());
    }

    #[test]
    fn 連結_沒待核准就看續期() {
        let (base, h) = serve_many(vec![
            reply("200 OK", "", b"[]"),
            reply(
                "200 OK",
                "",
                br#"[{"id":"b","status":"active","machine":"home","machine_id":"m1","renew_by":"2026-12-21T06:00:00Z"}]"#,
            ),
        ]);
        let c = client(&base);
        let now = crate::trend::iso_ms("2026-12-19T06:00:00Z").unwrap();
        let p = c.pending_link(now).unwrap().expect("要提醒續期");
        assert!(p.url.ends_with("/links"), "{}", p.url);
        let heads = h.join().unwrap();
        assert!(heads[0].contains("status=pending"), "{}", heads[0]);
        assert!(heads[1].contains("status=active"), "{}", heads[1]);
    }

    /// Wiki 來源（#765）：不是 admin／金鑰不收當沒有；409 是已登記；400 照後端原話；移除 404 算成；方法、路徑、本文對
    #[test]
    fn wiki_來源_權限_登記_停用_移除() {
        use crate::wiki_sources::{parse_input, Added};
        let (base, h) = serve_many(vec![
            reply("403 Forbidden", "", r#"{"detail":"只有管理員能改建站設定"}"#.as_bytes()),
            reply("401 Unauthorized", "", b"{}"),
            reply("200 OK", "", br#"[{"id":3,"kind":"repo","url":"https://github.com/openwrt/mt76","status":"new"}]"#),
            reply("201 Created", "", br#"{"id":4}"#),
            reply("409 Conflict", "", r#"{"detail":"這個來源已經登記過了"}"#.as_bytes()),
            reply("400 Bad Request", "", r#"{"detail":"scope_prefix 要以 / 開頭"}"#.as_bytes()),
            reply("200 OK", "", br#"{"ok":true}"#),
            reply("404 Not Found", "", br#"{"detail":"x"}"#),
        ]);
        let c = client(&base);
        assert!(c.wiki_sources().unwrap().is_none());
        assert!(c.wiki_sources().unwrap().is_none());
        let have = c.wiki_sources().unwrap().unwrap();
        assert_eq!(have.sources[0].id, 3);
        let s =
            ["https://github.com/openwrt/mt76", "https://a.com/"].map(|u| parse_input(u).unwrap());
        assert_eq!(c.add_wiki_source(&s[0]).unwrap(), Added::New);
        assert_eq!(c.add_wiki_source(&s[0]).unwrap(), Added::Already);
        let e = c.add_wiki_source(&s[1]).unwrap_err();
        assert_eq!(crate::wiki_sources::failure(&e), "scope_prefix 要以 / 開頭");
        c.set_wiki_source(3, false).unwrap();
        c.delete_wiki_source(3).unwrap();
        let heads = h.join().unwrap();
        for h in &heads[..3] {
            assert!(
                h.starts_with("get /knowledge/wiki/sources?options=true "),
                "{h}"
            );
        }
        assert!(
            heads[3].starts_with("post /knowledge/wiki/sources "),
            "{}",
            heads[3]
        );
        let body = |h: &str| {
            serde_json::from_str::<serde_json::Value>(h.rsplit("\r\n").next().unwrap()).unwrap()
        };
        assert_eq!(
            body(&heads[3]),
            serde_json::json!({"kind": "repo", "url": "https://github.com/openwrt/mt76"})
        );
        assert!(
            heads[6].starts_with("patch /knowledge/wiki/sources/3 "),
            "{}",
            heads[6]
        );
        assert_eq!(body(&heads[6]), serde_json::json!({"enabled": false}));
        assert!(
            heads[7].starts_with("delete /knowledge/wiki/sources/3 "),
            "{}",
            heads[7]
        );
    }

    /// 連結（#679）：後端還沒上（404）當沒有；中止打 DELETE、id 不能拼出別的路徑
    #[test]
    fn 連結_404_當沒有_紀錄的路徑() {
        let (base, h) = serve_many(vec![
            reply("404 Not Found", "", b"{}"),
            reply("404 Not Found", "", b"{}"),
            reply(
                "200 OK",
                "",
                br#"[{"at":"2026-12-19T05:00:00Z","event":"approved"}]"#,
            ),
        ]);
        let c = client(&base);
        assert_eq!(c.pending_link(0).unwrap(), None);
        assert!(c.active_links().unwrap().is_none());
        let id = "0f8e2c1a-AB12-4cde-9f00-123456789abc";
        assert_eq!(c.link_log(id).unwrap()[0].text(), "12/19 13:00 · 核准");
        for bad in ["../x", "a/b", "a?b", ""] {
            assert!(matches!(c.link_log(bad), Err(ApiError::Http(400))), "{bad}");
        }
        let heads = h.join().unwrap();
        let path = |i: usize, p: &str| assert!(heads[i].starts_with(p), "{}", heads[i]);
        path(0, "get /api/v1/auth/links?status=pending ");
        path(1, "get /api/v1/auth/links?status=active ");
        path(
            2,
            "get /api/v1/auth/links/0f8e2c1a-ab12-4cde-9f00-123456789abc/log ",
        );
    }

    /// 播客來源（#541）、教室：4xx 有 detail 照原話交回，打對方法和路徑
    #[test]
    fn 後端寫的錯誤原因和路徑() {
        let edit = crate::podcast::SourceEdit {
            episode_limit: Some(5),
            ..Default::default()
        };
        let (base, _h) = serve(reply(
            "404 Not Found",
            "",
            br#"{"detail":"Podcast source not found"}"#,
        ));
        assert!(matches!(
            client(&base).podcast_edit(3, &edit),
            Err(ApiError::Refused(404, d)) if d == "Podcast source not found"
        ));
        // 教室 AI 額度用完：detail 是 {code, words}，照 words 寫
        let (base, _h) = serve(reply(
            "409 Conflict",
            "",
            r#"{"detail":{"code":"ai_out","words":"老師今天的 AI 額度用完了"}}"#.as_bytes(),
        ));
        assert!(matches!(
            client(&base).finish_lesson("invest", 7),
            Err(ApiError::Refused(409, d)) if d == "老師今天的 AI 額度用完了"
        ));
        // detail 不是字串（422 驗證錯誤）、讀取的 401、5xx 照舊
        let (base, _h) = serve(reply(
            "422 Unprocessable Entity",
            "",
            br#"{"detail":[{"loc":["body"]}]}"#,
        ));
        assert!(matches!(
            client(&base).podcast_edit(3, &edit),
            Err(ApiError::Http(422))
        ));
        let (base, _h) = serve(reply(
            "401 Unauthorized",
            "",
            br#"{"detail":"Not authenticated"}"#,
        ));
        assert!(matches!(
            client(&base).podcast_sources(),
            Err(ApiError::Unauthorized)
        ));
        let (base, h) = serve(reply("200 OK", "", b"{}"));
        client(&base).podcast_edit(3, &edit).unwrap();
        let req = h.join().unwrap();
        assert!(
            req.starts_with("patch /knowledge/podcast_sources/3 "),
            "{req}"
        );
        let body: String = req
            .rsplit("\r\n")
            .next()
            .unwrap()
            .split_whitespace()
            .collect();
        assert_eq!(body, r#"{"episode_limit":5}"#, "{req}");
    }

    /// 這四支收 Nook 的寫入金鑰（#5935）：401 是金鑰失效要重新登入，403 是金鑰缺權限
    #[test]
    fn 影音的寫入_路徑和過期() {
        type Act = fn(&Client) -> Result<()>;
        let acts: [(&str, Act); 4] = [
            ("post /knowledge/wiki/ingest ", |c| c.ingest_video("v1")),
            ("post /knowledge/wiki/queue/4/start ", |c| {
                c.answer_suggestion(4, true)
            }),
            ("post /knowledge/wiki/queue/4/cancel ", |c| {
                c.answer_suggestion(4, false)
            }),
            ("patch /knowledge/podcast_sources/3 ", |c| {
                c.podcast_edit(3, &Default::default())
            }),
        ];
        for (line, act) in acts {
            let (base, h) = serve(reply("401 Unauthorized", "", b"{}"));
            let e = act(&client(&base)).unwrap_err();
            assert!(matches!(e, ApiError::Unauthorized), "{line}{e:?}");
            assert!(h.join().unwrap().starts_with(line), "{line}");
            let (base, _h) = serve(reply("403 Forbidden", "", b"{}"));
            let e = act(&client(&base)).unwrap_err();
            assert!(matches!(e, ApiError::Http(403)), "{line}{e:?}");
        }
    }

    #[test]
    fn 刪書籤_404_算成功_其他錯照回() {
        let (base, h) = serve(reply("404 Not Found", "", b"{}"));
        client(&base).delete_bookmark(3, 5).unwrap();
        let head = h.join().unwrap();
        assert!(
            head.starts_with("delete /knowledge/documents/3/bookmarks/5 "),
            "{head}"
        );
        assert!(head.contains("authorization: bearer tok-123"), "{head}");
        let (base, h) = serve(reply("401 Unauthorized", "", b"{}"));
        assert!(matches!(
            client(&base).delete_bookmark(3, 5),
            Err(ApiError::Unauthorized)
        ));
        h.join().unwrap();
    }

    #[test]
    fn 改劃線_只送有給的欄位_刪劃線_404_算成功() {
        let ann = br#"{"id":9,"type":"note","location":"epubcfi(/6/4)","selected_text":"q","color":"red","note":"","created_at":"t","updated_at":"t"}"#;
        let (base, h) = serve(reply("200 OK", "Content-Type: application/json\r\n", ann));
        let e = AnnotationEdit {
            note: Some(String::new()),
            ..Default::default()
        };
        let got = client(&base).update_annotation(3, 9, &e).unwrap();
        assert_eq!((got.id, got.color.as_str()), (9, "red"));
        let head = h.join().unwrap();
        assert!(
            head.starts_with("patch /knowledge/documents/3/annotations/9 "),
            "{head}"
        );
        let body: serde_json::Value =
            serde_json::from_str(head.rsplit("\r\n").next().unwrap()).unwrap();
        assert_eq!(body, serde_json::json!({ "note": "" }), "{head}");
        let (base, h) = serve(reply("404 Not Found", "", b"{}"));
        client(&base).delete_annotation(3, 9).unwrap();
        assert!(h
            .join()
            .unwrap()
            .starts_with("delete /knowledge/documents/3/annotations/9 "));
        let (base, h) = serve(reply("500 Internal Server Error", "", b"{}"));
        assert!(matches!(
            client(&base).delete_annotation(3, 9),
            Err(ApiError::Http(500))
        ));
        h.join().unwrap();
    }

    #[test]
    fn 進度_帶_updated_at_回伺服器現值() {
        let now = br#"{"location":"epubcfi(/6/8)","page":null,"percentage":40.0,"settings":null,"updated_at":"2026-12-15T02:00:00"}"#;
        let (base, h) = serve(reply("200 OK", "Content-Type: application/json\r\n", now));
        let mine = Progress {
            location: Some("epubcfi(/6/4)".into()),
            percentage: Some(20.0),
            updated_at: Some("2026-12-15T01:30:00Z".into()),
            ..Default::default()
        };
        let got = client(&base).save_progress(3, &mine).unwrap();
        let head = h.join().unwrap();
        assert!(
            head.starts_with("post /knowledge/documents/3/progress "),
            "{head}"
        );
        let body = head.rsplit("\r\n").next().unwrap();
        let sent: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(sent["updated_at"], "2026-12-15T01:30:00Z");
        assert!(sent.get("timestamp").is_none());
        assert_eq!(got.location.as_deref(), Some("epubcfi(/6/8)"));
        assert_eq!(got.percentage, Some(40.0));
        assert_eq!(got.updated_at.as_deref(), Some("2026-12-15T02:00:00"));

        // 沒帶 updated_at：送出的 JSON 沒這欄，後端回 message，就回送出去那份
        let (base, h) = serve(reply(
            "200 OK",
            "Content-Type: application/json\r\n",
            br#"{"message":"Progress saved"}"#,
        ));
        let old = Progress {
            page: Some(5),
            ..Default::default()
        };
        let got = client(&base).save_progress(3, &old).unwrap();
        assert!(!h.join().unwrap().contains("updated_at"));
        assert_eq!(got.page, Some(5));

        // 比伺服器晚 5 分鐘以上
        let (base, h) = serve(reply("422 Unprocessable Entity", "", br#"{"detail":"x"}"#));
        assert!(matches!(
            client(&base).save_progress(3, &mine),
            Err(ApiError::Http(422))
        ));
        h.join().unwrap();
    }

    #[test]
    fn base_只收正式站_或本機() {
        for b in [
            SITE,
            "https://www.quarktech.org/",
            "http://127.0.0.1:8000",
            "http://localhost",
            "http://[::1]:9/",
        ] {
            assert!(Client::new(b, None).is_ok(), "{b}");
        }
        for b in [
            "https://x.example", // 網址打錯，金鑰會送到別人的網域
            "https://quarktech.org",
            "https://www.quarktech.org.evil.com",
            "https://www.quarktech.org:8443",
            "https://localhost",
            "http://x.example",
            "http://127.0.0.1.evil.com",
            "http://localhost@evil.com",
            "http://localhost:80@evil.com",
            "https://u@x.example",
            "http://[::1].evil.com",
            "ftp://x",
            "x.example",
            "https://",
        ] {
            assert!(
                matches!(Client::new(b, None), Err(ApiError::Insecure)),
                "{b}"
            );
        }
    }

    #[test]
    fn 連線斷了自己重拿_寫入不重送() {
        let cut = b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\n[".to_vec();
        // 沒回就斷兩次 → 內容收到一半斷 → 好的
        let (base, h) = serve_many(vec![vec![], vec![], cut, reply("200 OK", "", b"[7]")]);
        let got: Vec<i64> = client(&base).get_json("/x", &[]).unwrap();
        assert_eq!(got, [7]);
        assert_eq!(h.join().unwrap().len(), 4);
        // POST 斷了就回錯，不多送（假後端只收得到一個）
        let (base, h) = serve_many(vec![vec![]]);
        let r = client(&base).post("/x", &serde_json::json!({}));
        assert!(matches!(r, Err(ApiError::Network(_))));
        assert_eq!(h.join().unwrap().len(), 1);
    }

    /// 收下了但不回（回應掉在路上）：等滿那幾秒就換新連線再拿，不傻等
    #[test]
    fn 沒回應就換新連線再送() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let h = thread::spawn(move || {
            let (lost, _) = l.accept().unwrap();
            let (mut s, _) = l.accept().unwrap();
            let mut got = [0; 4096];
            let n = s.read(&mut got).unwrap();
            s.write_all(&reply("200 OK", "", b"7")).unwrap();
            drop(lost);
            String::from_utf8_lossy(&got[..n]).to_lowercase()
        });
        let c = client(&base);
        let from = std::time::Instant::now();
        let got: i64 = (c.brisk([1, 5, 5], |agent, wait| {
            let req = agent.get(c.url("/x")).header("Authorization", c.bearer()?);
            Ok(hurry(req, wait).call()?.body_mut().read_json()?)
        }))
        .unwrap();
        assert_eq!(got, 7);
        assert!(
            from.elapsed() < Duration::from_secs(4),
            "{:?}",
            from.elapsed()
        );
        assert!(h.join().unwrap().contains("bearer tok-123"));
    }

    /// 後端只是慢：再要一次時，原本那次不能丟掉，不然要等的時間從頭算起
    #[test]
    fn 慢的那次留著一起等_先回的算() {
        let ms = Duration::from_millis;
        let say = |wait: u64, r: Result<i32>| {
            move || {
                thread::sleep(ms(wait));
                r
            }
        };
        let lost = || Err(ApiError::Network("逾時".into()));
        let run = |first: (u64, Result<i32>), second: (u64, Result<i32>)| {
            let from = Instant::now();
            let r = race(ms(200), say(first.0, first.1), say(second.0, second.1));
            (r.ok(), from.elapsed())
        };
        // 慢：第一次 0.6 秒回，第二次更久
        let (r, t) = run((600, Ok(1)), (3000, Ok(2)));
        assert!(r == Some(1) && t < ms(2000), "{r:?} {t:?}");
        // 第一次掉了，第二次馬上回
        let (r, t) = run((3000, lost()), (10, Ok(2)));
        assert!(r == Some(2) && t < ms(2000), "{r:?} {t:?}");
        // 先壞的不算，等另一個；兩個都壞才是壞
        assert_eq!(run((500, Ok(1)), (10, lost())).0, Some(1));
        assert_eq!(run((10, lost()), (10, Ok(2))).0, Some(2));
        assert_eq!(run((300, lost()), (10, lost())).0, None);
    }

    #[test]
    fn 縮圖轉址不帶_token() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let h = thread::spawn(move || {
            let mut heads = Vec::new();
            for resp in [
                reply("302 Found", "Location: /elsewhere.png\r\n", b""),
                reply("200 OK", "", b"png"),
            ] {
                let (s, _) = l.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    head.push_str(&line.to_ascii_lowercase());
                }
                let mut s = s;
                let _ = s.write_all(&resp);
                heads.push(head);
            }
            heads
        });
        assert_eq!(client(&base).thumbnail(3).unwrap(), b"png");
        let heads = h.join().unwrap();
        assert!(heads[0].contains("authorization: bearer tok-123"));
        assert!(heads[1].starts_with("get /elsewhere.png"));
        assert!(
            !heads[1].contains("authorization"),
            "轉址後還帶 token：{}",
            heads[1]
        );
    }

    #[test]
    fn 熱門清單照手機的欄位讀_缺的不當掉() {
        let body = r#"{"at":"2026-12-15T03:00:00Z","cats":["AI","其他"],"rows":[
            {"topic":"T","cat":"AI","feed":"HN","line":"HN 1k 分","why":"x.com","evidence_urls":["https://a"],
             "rank":1,"first":"2026-12-15T02:00:00Z","rise":{"by":40,"from":10,"hours":2},
             "also":[{"topic":"T2","feed":"Reddit","line":"Reddit 3 分","evidence_urls":[]}],"key":null}],
            "topics":{"Rust":[{"topic":"R"}]}}"#;
        let (base, h) = serve(reply(
            "200 OK",
            "Content-Type: application/json\r\n",
            body.as_bytes(),
        ));
        let l = client(&base).trend_list().unwrap();
        assert!(h
            .join()
            .unwrap()
            .starts_with("get /api/v1/trend/snapshots/list "));
        assert_eq!(
            (l.cats.len(), l.rows[0].also[0].feed.as_deref()),
            (2, Some("Reddit"))
        );
        assert_eq!(l.rows[0].rise.map(|r| r.by), Some(40.0));
        assert_eq!(l.topics["Rust"][0].topic, "R");
    }

    #[test]
    fn 熱門報告清單三種形狀都收_名字擋路徑() {
        for body in [
            r#"[{"name":"a.html","topic":"t","at":1}]"#,
            r#"{"reports":[{"name":"a.html"}]}"#,
            r#"{"items":[{"name":"a.html"}]}"#,
        ] {
            let (base, h) = serve(reply(
                "200 OK",
                "Content-Type: application/json\r\n",
                body.as_bytes(),
            ));
            assert_eq!(client(&base).trend_reports().unwrap()[0].name, "a.html");
            h.join().unwrap();
        }
        let c = client("http://127.0.0.1:9");
        for bad in ["", "../x", "a/b", ".h", "a%2f", "報告"] {
            assert!(
                matches!(c.trend_report(bad), Err(ApiError::Parse(_))),
                "{bad}"
            );
        }
        let (base, h) = serve(reply(
            "200 OK",
            "Content-Type: application/json\r\n",
            br#"{"html":"<p>x</p>"}"#,
        ));
        assert_eq!(
            client(&base)
                .trend_report("2026-12-15-0300-a.html")
                .unwrap(),
            "<p>x</p>"
        );
        assert!(h
            .join()
            .unwrap()
            .starts_with("get /api/v1/trend/reports/2026-12-15-0300-a.html "));
    }

    #[test]
    fn 熱門快照打_snapshots_名字() {
        let (base, h) = serve(reply(
            "200 OK",
            "Content-Type: application/json\r\n",
            br#"{"at":"2026-12-16T00:00:00Z","hn":[]}"#,
        ));
        let v: serde_json::Value = client(&base).trend_snapshot("feeds").unwrap();
        assert_eq!(v["at"], "2026-12-16T00:00:00Z");
        assert!(h
            .join()
            .unwrap()
            .starts_with("get /api/v1/trend/snapshots/feeds "));
        let (base, h) = serve(reply(
            "200 OK",
            "Content-Type: application/json\r\n",
            br#"{"hn":[],"feeds":[{"id":"HN","name":"HN","color":"series3"}]}"#,
        ));
        let v = client(&base).trend_feeds().unwrap();
        assert_eq!(v["feeds"][0]["id"], "HN");
        assert!(h
            .join()
            .unwrap()
            .starts_with("get /api/v1/trend/snapshots/feeds?with=lists "));
    }

    #[test]
    fn 影片快照和同步的東西_壞的那筆跳過() {
        let v: TrendVideos = serde_json::from_value(serde_json::json!({
            "queries": ["子瑜", 3],
            "items": [
                {"id": "abcdefghijk", "title": "T", "views": "1.2萬次", "query": "子瑜", "lists": {"rel": 0, "new": 2}},
                {"title": "沒有 id"},
                {"id": "x", "lists": null}
            ],
            "suggest": "壞的",
            "errors": {"": "被 YouTube 擋了"}
        }))
        .unwrap();
        assert_eq!(v.queries, ["子瑜"]);
        assert_eq!(v.items.len(), 1);
        assert_eq!(v.items[0].lists.rel, Some(0.0));
        assert_eq!(v.items[0].lists.views, None);
        assert!(v.suggest.is_empty());
        for body in [
            r#"[{"kind":"progress","key":"abcdefghijk","data":{"t":75}},{"kind":1}]"#,
            r#"{"items":[{"kind":"progress","key":"abcdefghijk","data":{"t":75},"at":5,"deleted":false}],"cursor":"9"}"#,
        ] {
            let (base, h) = serve(reply(
                "200 OK",
                "Content-Type: application/json\r\n",
                body.as_bytes(),
            ));
            let f = client(&base).sync_items().unwrap();
            assert_eq!((f.len(), f[0].kind.as_str()), (1, "progress"));
            assert!(h.join().unwrap().starts_with("get /api/v1/sync/items "));
        }
        let c = client("http://127.0.0.1:9");
        for bad in ["", "../../x/abc", "abcdefghij", "abcdefghijk?"] {
            assert!(matches!(c.yt_thumb(bad), Err(ApiError::Parse(_))), "{bad}");
        }
    }

    #[test]
    fn 找書_排隊到結果_匯入_已在書庫_進度過期() {
        use crate::anna::{Search, Started};
        let j = |st: &str, b: &[u8]| reply(st, "Content-Type: application/json\r\n", b);
        let (base, h) = serve_many(vec![
            j("202 Accepted", br#"{"job":"j1"}"#),
            j("200 OK", br#"{"state":"queued"}"#),
            j("200 OK", br#"{"state":"done","results":[{"title":"T","author":"A","language":"en","formats":["epub"],"best_format":"epub","file_size":"1MB","book_url":"u1","cover_url":null}],"blocked":false}"#),
            j("409 Conflict", br#"{"task_id":"","status":"duplicate","doc_id":42}"#),
            j("200 OK", br#"{"task_id":"t9","status":"started"}"#),
            j("404 Not Found", br#"{"detail":"Task not found or expired"}"#),
            j("429 Too Many Requests", br#"{"detail":"slow"}"#),
        ]);
        let c = client(&base);
        assert_eq!(c.anna_search(" 快思慢想 ").unwrap(), "j1");
        assert_eq!(
            c.anna_poll("j1").unwrap(),
            Search::Waiting { running: false }
        );
        let Search::Done { results, blocked } = c.anna_poll("j1").unwrap() else {
            panic!("要有結果")
        };
        assert!(!blocked && results[0].book_url == "u1");
        assert_eq!(c.anna_import(&results[0]).unwrap(), Started::Have(42));
        assert_eq!(
            c.anna_import(&results[0]).unwrap(),
            Started::Task("t9".into())
        );
        assert_eq!(c.anna_progress("t9").unwrap(), None);
        let e = c.anna_search("x").unwrap_err();
        assert_eq!(crate::anna::search_failure(&e), "搜尋太頻繁，請稍後再試");
        let heads = h.join().unwrap();
        assert!(
            heads[0].starts_with("post /knowledge/anna/search ")
                && heads[0].contains("\"快思慢想\""),
            "{}",
            heads[0]
        );
        assert!(heads[2].starts_with("get /knowledge/anna/search/j1 "));
        assert!(heads[4].contains("u1") && heads[4].contains("epub"));
        assert!(heads[5].starts_with("get /knowledge/anna/import/t9/status "));
    }

    #[test]
    fn 聽寫沒開_照後端那句講() {
        let r = |line, b| reply(line, "Content-Type: application/json\r\n", b);
        let off = r"503 Service Unavailable";
        const WHY: &str = "聽寫暫時沒開，請再說一次或打字";
        let body = format!(r#"{{"detail":{{"reason":"asr_down","message":"{WHY}"}}}}"#);
        let (base, h) = serve_many(vec![
            r(off, body.as_bytes()),
            r(off, body.as_bytes()),
            r(off, b"{}"),
            r("200 OK", br#"{"text":""}"#),
        ]);
        let c = client(&base);
        assert!(
            matches!(c.listen(&[0; 64], &crate::natasha::HearAt::default()), Err(ApiError::Refused(503, w)) if w == WHY)
        );
        // 一直聊的那句會自己再試，不照這句結束
        let live = c
            .listen_live(&[0; 64], &crate::natasha::HearAt::default())
            .unwrap_err();
        assert_eq!(common_voice::Fail::from(live), common_voice::Fail::Lost);
        assert!(matches!(
            c.listen(&[0; 64], &crate::natasha::HearAt::default()),
            Err(ApiError::Http(503))
        ));
        assert_eq!(
            c.listen(&[0; 64], &crate::natasha::HearAt::default())
                .unwrap(),
            "",
            "空的才是沒說話"
        );
        h.join().unwrap();
    }

    #[test]
    fn 念稿_老師帶_voice_natasha_不帶() {
        let pcm = reply(
            "200 OK",
            "Content-Type: audio/L16\r\nX-Sample-Rate: 16000\r\n",
            &[1, 0, 2, 0],
        );
        let busy = |b: &[u8]| {
            reply(
                "503 Service Unavailable",
                "Content-Type: application/json\r\n",
                b,
            )
        };
        let (base, h) = serve_many(vec![
            // 第一次念之前先問上次選的口音、快慢（#1259、#1294）
            reply("200 OK", "", b"{}"),
            pcm.clone(),
            pcm,
            busy(br#"{"detail":{"reason":"no_voice","message":"x"}}"#),
            busy(br#"{"detail":{"reason":"gpu_down","message":"x"}}"#),
        ]);
        let c = client(&base);
        let (rate, mut r) = c.tts_as(Some("ko"), "안녕").unwrap();
        let mut got = Vec::new();
        r.read_to_end(&mut got).unwrap();
        assert_eq!((rate, got), (16000, vec![1, 0, 2, 0]));
        drop(r);
        c.tts("你好").unwrap();
        assert!(
            matches!(c.tts_as(Some("ja"), "x"), Err(ApiError::Refused(503, r)) if r == "no_voice"),
            "老師還沒有聲音跟 GPU 用不了分開"
        );
        assert!(matches!(c.tts("x"), Err(ApiError::Http(503))));
        let heads = h.join().unwrap();
        let body = |i: usize| -> serde_json::Value {
            serde_json::from_str(heads[i].rsplit("\r\n").next().unwrap()).unwrap()
        };
        assert!(
            heads[1].starts_with("post /knowledge/agents/say "),
            "{}",
            heads[1]
        );
        assert_eq!(body(1)["voice"], "tutor.ko");
        assert_eq!(body(1)["text"], "안녕");
        assert!(body(2).get("voice").is_none(), "Natasha 照舊不帶 voice");
    }

    #[test]
    fn 同步_一筆一筆送_不收的丟_斷線的留() {
        let it = |k: &str, deleted: bool| SyncItem {
            kind: "hot_topic".into(),
            key: k.into(),
            data: empty_object(),
            at: 7,
            deleted,
        };
        let items = [
            it("a", false),
            it("b", true),
            it("c", false),
            it("d", false),
        ];
        let (base, h) = serve_many(vec![
            reply("200 OK", "", br#"{"applied":1,"skipped":0}"#),
            reply("422 Unprocessable Entity", "", br#"{"detail":"x"}"#),
            reply("503 Service Unavailable", "", b""),
        ]);
        let got = client(&base).sync_push(&items);
        let heads = h.join().unwrap();
        assert_eq!(got.sent, [items[0].clone()]);
        assert_eq!(got.refused.len(), 1);
        assert_eq!(got.refused[0].0.key, "b");
        assert!(
            matches!(got.failed, Some(ApiError::Http(503))),
            "c 沒送成就停，d 不送"
        );
        assert_eq!(heads.len(), 3);
        assert!(
            heads[0].starts_with("put /api/v1/sync/items "),
            "{}",
            heads[0]
        );
        assert!(heads[0].contains("authorization: bearer tok-123\r\n"));
        let body: serde_json::Value =
            serde_json::from_str(heads[1].rsplit("\r\n").next().unwrap()).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"items": [{"kind": "hot_topic", "key": "b", "data": {}, "at": 7, "deleted": true}]})
        );
        // 沒有 data 的也送 {}（後端只收物件）
        let x: SyncItem = serde_json::from_str(r#"{"kind":"fav_video","key":"k"}"#).unwrap();
        assert_eq!(x.data, empty_object());
        // 沒金鑰：一筆都不送
        let none = Client::new("http://127.0.0.1:1", None)
            .unwrap()
            .sync_push(&items);
        assert!(none.sent.is_empty() && matches!(none.failed, Some(ApiError::Unauthorized)));
    }

    #[test]
    fn 現在更新_打_trend_run_只收三種() {
        let (base, h) = serve(reply("200 OK", "", br#"{"name":"run"}"#));
        client(&base).trend_run("topics").unwrap();
        let head = h.join().unwrap();
        assert!(
            head.starts_with("post /api/v1/trend/run?what=topics "),
            "{head}"
        );
        assert!(head.contains("authorization: bearer tok-123\r\n"));
        let c = client("http://127.0.0.1:9");
        for bad in ["", "x", "all&y=1"] {
            assert!(matches!(c.trend_run(bad), Err(ApiError::Parse(_))), "{bad}");
        }
        let (base, h) = serve(reply("401 Unauthorized", "", b"{}"));
        assert!(matches!(
            client(&base).trend_run("all"),
            Err(ApiError::Unauthorized)
        ));
        h.join().unwrap();
    }

    #[test]
    fn list_books_帶_token_並忽略多的欄位() {
        let body = br#"[{"id":7,"filename":"a.epub","display_name":"A","file_type":"epub",
            "thumbnail_path":null,"tags":[],"domains":[],"in_shelf":true,"wiki_status":null}]"#;
        let (base, h) = serve(reply("200 OK", "Content-Type: application/json\r\n", body));
        let books = client(&base).list_books().unwrap();
        let head = h.join().unwrap();
        assert!(
            head.starts_with("get /knowledge/documents?shelf=true "),
            "{head}"
        );
        assert!(head.contains("authorization: bearer tok-123\r\n"), "{head}");
        assert_eq!(books[0].id, 7);
        assert_eq!(books[0].title(), "A");
        assert_eq!(books[0].file_type.as_deref(), Some("epub"));
    }

    #[test]
    fn 書整理到_wiki_送書的_id_回狀態() {
        let body = br#"{"queue_id": 9, "status": "unassigned"}"#;
        let (base, h) = serve(reply("200 OK", "Content-Type: application/json\r\n", body));
        assert_eq!(client(&base).ingest_book(7).unwrap(), "unassigned");
        let head = h.join().unwrap();
        assert!(head.starts_with("post /knowledge/wiki/ingest "), "{head}");
        // 鍵的順序、冒號後的空白跟序列化的設定走，去掉空白只看兩個欄位都在
        let flat = head.replace(' ', "");
        assert!(flat.contains(r#""kind":"book""#), "{head}");
        assert!(flat.contains(r#""id":"7""#), "{head}");
    }

    #[test]
    fn 下載原檔_檔名和存檔() {
        let book = |title: &str, file: &str| -> Book {
            serde_json::from_value(
                serde_json::json!({"id": 1, "filename": file, "display_name": title}),
            )
            .unwrap()
        };
        assert_eq!(
            book("C/C++: 入門?", "x1.DOCX").save_name(),
            "C_C++_ 入門_.DOCX"
        );
        assert_eq!(book("筆記.txt", "a.TXT").save_name(), "筆記.txt");
        assert_eq!(book("..隱藏", "noext").save_name(), "隱藏");

        let dir = std::env::temp_dir().join(format!("nook-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("筆記.docx");
        let (base, h) = serve(reply("200 OK", "", b"PK docx"));
        client(&base).save_book(5, &path).unwrap();
        assert!(h
            .join()
            .unwrap()
            .starts_with("get /knowledge/document/5/download "));
        assert_eq!(std::fs::read(&path).unwrap(), b"PK docx");
        // 斷在一半（說有 99 bytes 只給 3）：原本的檔不動，也不留 .part
        let cut = b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\nConnection: close\r\n\r\nabc";
        let (base, h) = serve(cut.to_vec());
        assert!(client(&base).save_book(5, &path).is_err());
        h.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"PK docx");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn 圖書館書目_篩選照網頁送_缺的欄位不當掉() {
        let body = br#"{"items":[
            {"id":9,"display_name":"Options","file_type":"pdf","file_path":"lib/9.pdf",
             "thumbnail_path":"/thumbs/9.png","relevance_score":87,"level":"advanced","nature":null,
             "ai_summary":"options","domains":[{"id":11,"name":"TA","parent_id":1}],
             "tags":[],"in_shelf":false,"wiki_status":null},
            {"id":10,"display_name":null,"file_path":"","in_shelf":true}
        ],"total":2,"pending_count":0}"#;
        let (base, h) = serve(reply("200 OK", "Content-Type: application/json\r\n", body));
        let f = crate::shelf::Filter {
            domain: Some(1),
            sub: Some(11),
            level: Some("advanced".into()),
            nature: None,
            read: None,
        };
        let page = client(&base)
            .library_books(&f, "title", " c&d ", 2)
            .unwrap();
        let head = h.join().unwrap();
        assert!(
            head.starts_with(
                "get /knowledge/library/books?status=auto&domain_id=11&level=advanced&sort=title&q=c%26d&page=2 "
            ),
            "{head}"
        );
        assert!(head.contains("authorization: bearer tok-123\r\n"), "{head}");
        assert_eq!(page.total, 2);
        let (a, b) = (&page.items[0], &page.items[1]);
        assert_eq!((a.id, a.title(), a.has_file()), (9, "Options", true));
        assert_eq!(a.relevance_score, Some(87.));
        assert_eq!(a.domains[0].parent_id, Some(1));
        assert_eq!((a.in_shelf, b.in_shelf), (Some(false), Some(true)));
        assert_eq!(
            (b.title(), b.has_file(), b.file_type.as_deref()),
            ("（沒有書名）", false, None)
        );

        let (base, h) = serve(reply(
            "200 OK",
            "Content-Type: application/json\r\n",
            br#"{"domains":[{"id":1,"name":"Finance","parent_id":null,"icon":null,"book_count":3}],
                "level_counts":{"advanced":1},"nature_counts":{},"total_count":3}"#,
        ));
        let d = client(&base).library_domains().unwrap();
        assert!(h
            .join()
            .unwrap()
            .starts_with("get /knowledge/domains?source_type=library "));
        assert_eq!((d.total_count, d.domains[0].book_count), (3, 3));
    }

    #[test]
    fn 加入書架_網址是數字_403_照回() {
        let (base, h) = serve(reply(
            "200 OK",
            "Content-Type: application/json\r\n",
            br#"{"ok":true}"#,
        ));
        client(&base).add_to_shelf(42).unwrap();
        let head = h.join().unwrap();
        assert!(
            head.starts_with("post /knowledge/library/books/42/add-to-shelf "),
            "{head}"
        );
        assert!(head.contains("authorization: bearer tok-123\r\n"), "{head}");

        let (base, h) = serve(reply("403 Forbidden", "", b"{}"));
        assert!(matches!(
            client(&base).add_to_shelf(-1),
            Err(ApiError::Http(403))
        ));
        // 負數也只會是數字，跑不出這條路徑
        assert!(h
            .join()
            .unwrap()
            .starts_with("post /knowledge/library/books/-1/add-to-shelf "));
    }

    #[test]
    fn 回_401_對應_unauthorized() {
        let (base, h) = serve(reply(
            "401 Unauthorized",
            "",
            br#"{"detail":"Not authenticated"}"#,
        ));
        assert!(matches!(
            client(&base).get_progress(1),
            Err(ApiError::Unauthorized)
        ));
        h.join().unwrap();
        // 沒 token 不送請求
        assert!(matches!(
            Client::new("http://127.0.0.1:1", None)
                .unwrap()
                .list_books(),
            Err(ApiError::Unauthorized)
        ));
    }

    #[test]
    fn 登出_帶金鑰_失效也算撤掉() {
        for (status, ok) in [
            ("200 OK", true),
            ("401 Unauthorized", true),
            ("500 Oops", false),
        ] {
            let (base, h) = serve(reply(status, "", b"{}"));
            assert_eq!(client(&base).logout().is_ok(), ok, "{status}");
            let head = h.join().unwrap();
            assert!(
                head.starts_with("post /api/v1/trend/link/logout "),
                "{head}"
            );
            assert!(head.contains("authorization: bearer tok-123\r\n"), "{head}");
        }
    }

    #[test]
    fn 下載_記得收了多少() {
        let cd = "Content-Disposition: attachment; filename=\"a.pdf\"\r\n";
        let (base, h) = serve(reply("200 OK", cd, b"%PDF-1.7 hello"));
        let seen = Got::default();
        assert_eq!(seen.line(), None);
        client(&base)
            .download_book(3, &mut Vec::new(), MAX_BOOK_BYTES, &seen)
            .unwrap();
        h.join().unwrap();
        assert_eq!(seen.line().unwrap(), "下載中… 1 / 1 MB");
        assert!(seen.last.lock().unwrap().is_none()); // 收完了，之後不會說停住
        let g = |got: u64, all: u64| Got {
            got: got.into(),
            all: all.into(),
            ..Default::default()
        };
        assert_eq!(
            g(12_300_000, 80_000_000).line().unwrap(),
            "下載中… 13 / 80 MB"
        );
        assert_eq!(g(12_300_000, 0).line().unwrap(), "下載中… 13 MB");
        assert_eq!(g(12_300_000, 4_000_000).line().unwrap(), "下載中… 13 MB");
        // 停一陣子就說；又收到就拿掉
        let slow = g(2_000_000, 43_000_000);
        *slow.last.lock().unwrap() = Instant::now().checked_sub(QUIET);
        assert!(slow.stalled());
        assert_eq!(slow.line().unwrap(), "下載中… 2 / 43 MB，停住了，還在等…");
        Counting(&mut Vec::new(), &slow).write_all(b"x").unwrap();
        assert!(!slow.stalled());
        assert_eq!(slow.line().unwrap(), "下載中… 3 / 43 MB");
    }

    /// 收到一半就不再送、連線也不斷：不能一直等，要回錯誤（畫面才有「再試一次」）
    #[test]
    fn 下載_停在半路會放棄() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let h = thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut head = [0; 4096];
            let _ = s.read(&mut head).unwrap();
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n%PDF-1.7")
                .unwrap();
            let _ = wait.recv();
        });
        let mut out = Vec::new();
        let resp = client(&base).get_big("/x").unwrap();
        let got = copy_until(resp, &mut out, 1000, Duration::from_millis(300));
        assert!(
            matches!(&got, Err(ApiError::Network(w)) if w.contains("停住")),
            "{got:?}"
        );
        assert_eq!(out, b"%PDF-1.7");
        drop(done);
        h.join().unwrap();
    }

    #[test]
    fn 下載_看檔名決定型態() {
        let cd = "Content-Disposition: attachment; filename*=utf-8''%E6%9B%B8.pdf\r\n";
        let (base, h) = serve(reply("200 OK", cd, b"%PDF-1.7 hello"));
        let mut out = Vec::new();
        let fmt = client(&base)
            .download_book(3, &mut out, MAX_BOOK_BYTES, &Got::default())
            .unwrap();
        assert!(h
            .join()
            .unwrap()
            .starts_with("get /knowledge/document/3/download "));
        assert_eq!(fmt, BookFormat::Pdf);
        assert_eq!(out, b"%PDF-1.7 hello");
    }

    #[test]
    fn 下載_超過上限就中止() {
        let cd = "Content-Disposition: attachment; filename=\"a.epub\"\r\n";
        // 有 Content-Length：一開始就擋，什麼都不寫
        let (base, h) = serve(reply("200 OK", cd, &[0u8; 100]));
        let mut out = Vec::new();
        assert!(matches!(
            client(&base).download_book(1, &mut out, 10, &Got::default()),
            Err(ApiError::TooLarge(10))
        ));
        assert!(out.is_empty());
        h.join().unwrap();
        // chunked 沒長度：讀到超過才停
        let mut resp = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n{cd}\r\n"
        )
        .into_bytes();
        resp.extend_from_slice(b"64\r\n");
        resp.extend_from_slice(&[0u8; 100]);
        resp.extend_from_slice(b"\r\n0\r\n\r\n");
        let (base, h) = serve(resp);
        let mut out = Vec::new();
        assert!(matches!(
            client(&base).download_book(1, &mut out, 10, &Got::default()),
            Err(ApiError::TooLarge(10))
        ));
        assert!(out.len() <= 11);
        h.join().unwrap();
    }

    /// 後端壓過的回應解開才給；上限算解開後的（1000 個 a 壓成 29 byte，不能靠 Content-Length 混過去）
    #[test]
    fn 下載_gzip_解開_上限算解開後() {
        let gz = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\xff\x4b\x4c\x1c\x05\xa3\x60\x14\x0c\x77\x00\x00\x03\xda\x38\x9a\xe8\x03\x00\x00";
        let h =
            "Content-Encoding: gzip\r\nContent-Disposition: attachment; filename=\"a.epub\"\r\n";
        for (max, ok) in [(1000, true), (999, false)] {
            let (base, srv) = serve(reply("200 OK", h, gz));
            let mut out = Vec::new();
            let got = client(&base).download_book(1, &mut out, max, &Got::default());
            assert!(srv.join().unwrap().contains("accept-encoding: gzip"));
            if ok {
                got.unwrap();
                assert_eq!(out, [b'a'; 1000]);
            } else {
                assert!(matches!(got, Err(ApiError::TooLarge(999))));
            }
        }
    }

    #[test]
    fn 下載_不是書就拒絕() {
        let cd = "Content-Disposition: attachment; filename=\"a.docx\"\r\n";
        let (base, h) = serve(reply("200 OK", cd, b"PK"));
        let mut out = Vec::new();
        assert!(matches!(
            client(&base).download_book(1, &mut out, 10, &Got::default()),
            Err(ApiError::Parse(_))
        ));
        assert!(out.is_empty());
        h.join().unwrap();
    }

    #[test]
    fn 新增劃線_沒回應重送一次() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let ok = reply(
            "200 OK",
            "Content-Type: application/json\r\n",
            br#"{"id":9,"type":"highlight","location":"epubcfi(/6/2)","selected_text":"x","color":"yellow","note":null,"created_at":"t","updated_at":"t"}"#,
        );
        let h = thread::spawn(move || {
            let mut bodies = Vec::new();
            for i in 0..2 {
                let (s, _) = l.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut len = 0;
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    if line == "\r\n" {
                        break;
                    }
                }
                if len == 0 {
                    // chunked：一行長度（十六進位）＋一塊
                    let mut size = String::new();
                    r.read_line(&mut size).unwrap();
                    len = usize::from_str_radix(size.trim(), 16).unwrap();
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                bodies.push(String::from_utf8(body).unwrap());
                if i == 1 {
                    let mut s = s;
                    s.write_all(&ok).unwrap();
                } // 第一次不回就斷線
            }
            bodies
        });
        let a = NewAnnotation {
            kind: "highlight".into(),
            location: "epubcfi(/6/2)".into(),
            selected_text: "x".into(),
            color: "yellow".into(),
            note: None,
            client_id: new_client_id(),
        };
        let got = client(&base).create_annotation(5, &a).unwrap();
        assert_eq!(got.id, 9);
        let bodies = h.join().unwrap();
        assert_eq!(bodies[0], bodies[1]);
        let sent: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
        assert_eq!(sent["client_id"], a.client_id.as_str());
    }

    #[test]
    fn 頁邊標記與跨書劃線的格式() {
        let links: BookLinks = serde_json::from_str(
            r#"{"links":[{"q":"一句","refs":[{"page":"books/x","title":"X","claim":"c"}],"page":12}]}"#,
        )
        .unwrap();
        assert_eq!(links.links[0].page, Some(12));
        assert_eq!(links.links[0].refs[0].page, "books/x");
        let a: Vec<Annotation> = serde_json::from_str(
            r#"[{"id":1,"type":"note","location":"3","selected_text":"s","color":"blue","note":"n",
                "wiki_slug":null,"document_id":4,"document_title":"T","created_at":"a","updated_at":"b"}]"#,
        )
        .unwrap();
        assert_eq!((a[0].document_id, a[0].kind.as_str()), (Some(4), "note"));
        assert_eq!(format!("{:?}", Token("secret".into())), "Token(***)");
    }
}
