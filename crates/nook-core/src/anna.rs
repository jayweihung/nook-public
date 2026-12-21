//! 書庫找書（Anna's Archive，網頁 AnnaSearchModal、annaSearch.ts、annaMd5.ts、AnnaQuotaNote 照搬，#621）：
//! 送出搜尋拿 job → 每幾秒問一次 → 結果；匯入拿 task → 問進度；已在書庫回 409 帶 doc_id。
//! 搜尋常被 Anna 的 DDoS-Guard 擋：可以把在自己瀏覽器找到的書網址或 md5 貼進來直接匯入。

use serde::{Deserialize, Serialize};

use crate::api::{check, ApiError, Client, Result};

/// 多久問一次、最多等多久（同網頁）
pub const POLL_MS: u64 = 3000;
pub const GIVE_UP_MS: u64 = 5 * 60_000;
/// 匯入進度多久問一次
pub const IMPORT_POLL_MS: u64 = 2000;
/// 重建書網址用，要跟後端 ANNA_ARCHIVE_BASE_URL 一樣（後端照 source_url 原字比對重複）
const BASE: &str = "https://annas-archive.gl";

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct Found {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub formats: Vec<String>,
    #[serde(default)]
    pub best_format: String,
    #[serde(default)]
    pub file_size: String,
    pub book_url: String,
    #[serde(default)]
    pub cover_url: Option<String>,
}

impl Found {
    /// 只下載 epub／pdf（其他格式下載了也整理不了）；貼連結進來的沒有格式，照樣能按，後端下載完會擋
    pub fn can_download(&self) -> bool {
        let f = self.best_format.to_ascii_lowercase();
        f.is_empty() || f == "epub" || f == "pdf"
    }

    /// 書名那行（貼連結的沒有書名）
    pub fn name(&self) -> &str {
        if self.title.is_empty() {
            "貼上的書籍連結"
        } else {
            &self.title
        }
    }

    /// 作者 · 語言
    pub fn by(&self) -> String {
        match (self.author.is_empty(), self.language.is_empty()) {
            (_, true) => self.author.clone(),
            (true, false) => self.language.clone(),
            _ => format!("{} · {}", self.author, self.language),
        }
    }

    /// EPUB · 2.1MB；不能下載的寫為什麼
    pub fn meta(&self) -> String {
        if self.best_format.is_empty() {
            return self.book_url.clone();
        }
        let f = self.best_format.to_ascii_uppercase();
        if self.can_download() {
            format!("{f} · {}", self.file_size)
        } else {
            format!("只下載 EPUB、PDF：這一筆是 {f}，下載了也整理不了")
        }
    }
}

/// 一次搜尋問到的狀態
#[derive(Debug, Clone, PartialEq)]
pub enum Search {
    /// running＝正在找；false＝還在排隊（找書那台一次只跑一件）
    Waiting {
        running: bool,
    },
    /// blocked＝Anna 把我們擋了（跟真的沒有這本不一樣）
    Done {
        results: Vec<Found>,
        blocked: bool,
    },
    Failed,
}

/// 按了匯入
#[derive(Debug, Clone, PartialEq)]
pub enum Started {
    Task(String),
    /// 已在書庫（文件 id）
    Have(i64),
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Progress {
    /// resolving／downloading／converting／importing／completed／failed
    pub status: String,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub doc_id: Option<i64>,
    /// quota＝今日額度用完，重試沒用
    #[serde(default)]
    pub reason: Option<String>,
}

impl Progress {
    pub fn done(&self) -> bool {
        self.status == "completed"
    }
    pub fn failed(&self) -> bool {
        self.status == "failed"
    }
    /// 失敗了還能按重試（額度用完的不行）
    pub fn retry(&self) -> bool {
        self.failed() && self.reason.as_deref() != Some("quota")
    }
}

/// 最近一次下載時 Anna 回報的剩餘額度（沒有免費的查詢方式，所以附回報時間）
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Quota {
    #[serde(default)]
    pub left: Option<i64>,
    #[serde(default)]
    pub per_day: Option<i64>,
    #[serde(default)]
    pub at: Option<String>,
}

impl Quota {
    /// 頂端那行；用完時 warn＝true（按了匯入會失敗，先講清楚）。還沒回報過不寫
    pub fn words(&self) -> Option<(String, bool)> {
        let left = self.left?;
        let per = self.per_day.map_or(String::new(), |p| format!("/{p}"));
        let when = self
            .at
            .as_deref()
            .and_then(tpe_hm)
            .map_or(String::new(), |t| format!("（{t} 更新）"));
        Some(if left <= 0 {
            let per = self
                .per_day
                .map_or(String::new(), |p| format!("（每日 {p} 本）"));
            (
                format!("今日 Anna 下載額度已用完{per}，現在匯入會失敗，等額度恢復再試{when}"),
                true,
            )
        } else {
            (format!("今日 Anna 下載額度剩 {left}{per} 本{when}"), false)
        })
    }
}

/// UTC ISO 時間 → 台北的 HH:MM
fn tpe_hm(iso: &str) -> Option<String> {
    let t = iso.split('T').nth(1)?;
    let h: u32 = t.get(0..2)?.parse().ok()?;
    let m = t.get(3..5)?;
    // 後端給的是 UTC（帶 Z 或 +00:00）
    Some(format!("{:02}:{m}", (h + 8) % 24))
}

/// 貼進來的是書網址或 32 碼 md5 就回 md5（小寫）；一般書名回 None
pub fn md5_of(input: &str) -> Option<String> {
    let s = input.trim();
    let hex = |x: &str| x.len() == 32 && x.bytes().all(|b| b.is_ascii_hexdigit());
    if hex(s) {
        return Some(s.to_ascii_lowercase());
    }
    let i = s.to_ascii_lowercase().find("/md5/")?;
    let m = s.get(i + 5..i + 37)?;
    hex(m).then(|| m.to_ascii_lowercase())
}

/// 貼上的 md5 當成一筆結果（後端照這個網址比對重複）
pub fn pasted(md5: &str) -> Found {
    Found {
        book_url: format!("{BASE}/md5/{md5}"),
        ..Found::default()
    }
}

/// 等結果那一行
pub fn wait_words(running: bool, secs: u64) -> String {
    let what = if running {
        "正在找"
    } else {
        "排隊中：負責找書的那台一次只跑一件，前面有別的工作"
    };
    format!("{what} · 已等 {secs} 秒")
}

/// 搜尋沒結果、被擋、出錯時那一行
pub const BLOCKED: &str =
    "搜尋失敗（Anna 搜尋常被 DDoS-Guard 擋）。可在自己的瀏覽器搜到書後，把書籍網址或 md5 貼進來直接匯入。";
pub const NOTHING: &str = "找不到相關書籍";
pub const TIMEOUT: &str = "等了 5 分鐘還沒輪到：負責找書的那台正在忙別的工作，稍後再搜一次。";

/// 送出搜尋失敗時的話（429＝太頻繁，其他當被擋）；登入過期交給呼叫的人
pub fn search_failure(e: &ApiError) -> String {
    match e {
        ApiError::Http(429) => "搜尋太頻繁，請稍後再試".into(),
        ApiError::Http(403) | ApiError::Network(_) => e.to_string(),
        _ => BLOCKED.into(),
    }
}

/// 後端給的 job／task 編號接進路徑前先驗：1–128 個英數字或 `-`，不然不送（擋 `/`、`?`、`..`）
fn id_ok(id: &str) -> Result<&str> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if ok {
        Ok(id)
    } else {
        Err(ApiError::Parse("後端給的編號格式不對".into()))
    }
}

impl Client {
    /// 送出搜尋，回 job（之後用 [`Client::anna_poll`] 問）
    pub fn anna_search(&self, q: &str) -> Result<String> {
        #[derive(Deserialize)]
        struct Job {
            job: String,
        }
        let body = serde_json::json!({ "q": q.trim() });
        let j: Job = check(self.post("/knowledge/anna/search", &body)?)?
            .body_mut()
            .read_json()?;
        Ok(j.job)
    }

    /// 搜尋 job（anna-<uid>-<hex>）、匯入 task（uuid）都是後端給的，直接接在路徑上：只收英數字和 `-`
    pub fn anna_poll(&self, job: &str) -> Result<Search> {
        #[derive(Deserialize)]
        struct Got {
            state: String,
            #[serde(default)]
            results: Vec<Found>,
            #[serde(default)]
            blocked: bool,
        }
        let g: Got = self.get_json(&format!("/knowledge/anna/search/{}", id_ok(job)?), &[])?;
        Ok(match g.state.as_str() {
            "done" => Search::Done {
                results: g.results,
                blocked: g.blocked,
            },
            "failed" => Search::Failed,
            s => Search::Waiting {
                running: s == "running",
            },
        })
    }

    /// 匯入一本；已在書庫（409 duplicate）回 [`Started::Have`]
    pub fn anna_import(&self, f: &Found) -> Result<Started> {
        #[derive(Deserialize)]
        struct Got {
            #[serde(default)]
            task_id: String,
            #[serde(default)]
            doc_id: Option<i64>,
        }
        let body = serde_json::json!({
            "book_url": f.book_url, "best_format": f.best_format,
            "title": f.title, "author": f.author, "language": f.language,
        });
        let mut resp = self.post("/knowledge/anna/import", &body)?;
        if resp.status().as_u16() == 409 {
            let g: Got = resp.body_mut().with_config().limit(64 * 1024).read_json()?;
            return Ok(Started::Have(g.doc_id.unwrap_or_default()));
        }
        let g: Got = check(resp)?.body_mut().read_json()?;
        Ok(Started::Task(g.task_id))
    }

    /// 匯入進度；過期了（後端只留幾分鐘）回 None
    pub fn anna_progress(&self, task: &str) -> Result<Option<Progress>> {
        match self.get_json(
            &format!("/knowledge/anna/import/{}/status", id_ok(task)?),
            &[],
        ) {
            Err(ApiError::Http(404)) => Ok(None),
            r => r.map(Some),
        }
    }

    pub fn anna_quota(&self) -> Result<Quota> {
        self.get_json("/knowledge/anna/quota", &[])
    }

    /// 搜尋結果的封面（外站的圖，網頁也是瀏覽器直接拿）：只拿 https、不帶金鑰、最多 1MB
    pub fn anna_cover(&self, url: &str) -> Result<Vec<u8>> {
        if !url.starts_with("https://") {
            return Err(ApiError::Insecure);
        }
        let resp = check(self.agent().get(url).call()?)?;
        let mut out = Vec::new();
        crate::api::copy_limited(resp, &mut out, 1024 * 1024)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 接進路徑的編號只收英數字和減號() {
        assert!(id_ok("anna-12-0123456789abcdef0123456789abcdef").is_ok());
        assert!(id_ok("6f1c2a9e-1b2c-4d5e-8f90-123456789abc").is_ok());
        for bad in ["", "../x", "a/b", "a?b=1", "a%2F", "a b", &"x".repeat(129)] {
            assert!(id_ok(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn 貼網址或_md5_直接匯入_書名不算() {
        let m = "0123456789abcdef0123456789ABCDEF";
        assert_eq!(md5_of(m).as_deref(), Some(&m.to_ascii_lowercase()[..]));
        let url = format!("https://annas-archive.org/md5/{m}?x=1");
        assert_eq!(md5_of(&url), md5_of(m));
        assert_eq!(md5_of("Thinking, Fast and Slow"), None);
        assert_eq!(md5_of("/md5/123"), None);
        assert_eq!(pasted("ab").book_url, "https://annas-archive.gl/md5/ab");
        assert_eq!(pasted("ab").name(), "貼上的書籍連結");
        assert!(pasted("ab").can_download());
    }

    #[test]
    fn 只下載_epub_pdf_額度用完先講() {
        let f = |b: &str| Found {
            best_format: b.into(),
            file_size: "2.1MB".into(),
            ..Found::default()
        };
        assert!(f("EPUB").can_download() && f("pdf").can_download() && !f("mobi").can_download());
        assert_eq!(f("epub").meta(), "EPUB · 2.1MB");
        assert!(f("mobi").meta().contains("MOBI"));
        let q = |left| Quota {
            left: Some(left),
            per_day: Some(25),
            at: Some("2026-12-18T07:05:00Z".into()),
        };
        assert_eq!(
            q(3).words(),
            Some(("今日 Anna 下載額度剩 3/25 本（15:05 更新）".into(), false))
        );
        assert!(q(0).words().unwrap().1);
        assert_eq!(Quota::default().words(), None);
        let p = |r: Option<&str>| Progress {
            status: "failed".into(),
            reason: r.map(Into::into),
            ..Progress::default()
        };
        assert!(p(None).retry() && !p(Some("quota")).retry());
    }
}
