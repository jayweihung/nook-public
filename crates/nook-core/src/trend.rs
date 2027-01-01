//! 熱門卡片上的小字：跟 Herdr 熱門面板（mods/trend/main.js 的 card）同一套判斷，桌面和 Android 共用，前端不自己算。
//! 時間都是 epoch 毫秒；本地時區由呼叫端給（分鐘，台灣 +480），這裡不碰系統時區。

use crate::api::{
    empty_object, ApiError, SyncItem, TrendList, TrendReport, TrendRise, TrendRow, TrendStatus,
    TrendTopics, TrendVideo, TrendVideos, VideoSuggest,
};
use std::path::Path;

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;

/// ISO 時間（`2026-12-15T03:00:00Z`、帶小數、帶 `+08:00`）→ epoch 毫秒；認不得是 None
pub fn iso_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let n = |i: usize, w: usize| -> Option<i64> {
        let t = s.get(i..i + w)?;
        t.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| t.parse().ok())?
    };
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') || !matches!(b.get(10), Some(b'T' | b' '))
    {
        return None;
    }
    let (y, mo, d, h, mi) = (n(0, 4)?, n(5, 2)?, n(8, 2)?, n(11, 2)?, n(14, 2)?);
    let mut i = 16;
    let sec = if b.get(i) == Some(&b':') {
        i += 3;
        n(17, 2)?
    } else {
        0
    };
    if b.get(i) == Some(&b'.') {
        i += 1;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    let off = match b.get(i) {
        None | Some(b'Z') => 0,
        Some(c @ (b'+' | b'-')) => {
            let m = n(i + 1, 2)? * 60 + n(i + 4, 2)?;
            if *c == b'-' {
                -m
            } else {
                m
            }
        }
        _ => return None,
    };
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    Some(((days(y, mo, d) * 24 + h) * 60 + mi - off) * MIN + sec * 1000)
}

/// 1970-01-01 起第幾天（Howard Hinnant 的 days_from_civil）
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// days 的反過來：(年, 月, 日)
pub(crate) fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// 數字縮寫：999、1.2k、15k（同面板的 num）
pub fn num(n: f64) -> String {
    if n >= 10_000.0 {
        format!("{:.0}k", n / 1000.0)
    } else if n >= 1000.0 {
        format!("{:.1}k", n / 1000.0)
    } else {
        format!("{n}")
    }
}

fn all(r: &TrendRow) -> impl Iterator<Item = &TrendRow> {
    std::iter::once(r).chain(&r.also)
}

/// 升溫：這張卡（含跨站的 also）漲最多的那筆，漲 10 以上、又漲了原本的兩成以上
fn up(r: &TrendRow) -> Option<TrendRise> {
    all(r)
        .filter_map(|x| x.rise)
        .filter(|u| u.by >= 10.0 && u.by >= 0.2 * u.from.max(1.0))
        .max_by(|a, b| a.by.total_cmp(&b.by))
}

/// 升溫的 chip：「↑ +40・2 小時」
pub fn rise_text(r: &TrendRow) -> Option<String> {
    let up = up(r)?;
    Some(format!("↑ +{}・{} 小時", num(up.by), up.hours))
}

/// 升溫篩選：有 rise_text 的
pub fn is_rising(r: &TrendRow) -> bool {
    up(r).is_some()
}

/// 去掉標點空白、轉小寫後 a 是 b 的一段（同面板的 same）：只是把標題再講一次的就不畫
pub(crate) fn same(a: &str, b: &str) -> bool {
    let flat = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let x = flat(a);
    x.is_empty() || flat(b).contains(&x)
}

/// 貼文的字比標題多才算（Threads 的標題就是前 120 字）
fn body(r: &TrendRow) -> Option<&str> {
    let b = r.body.as_deref()?.trim();
    let short = r.feed.as_deref() == Some("Threads")
        && b.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .count()
            <= 120;
    (!b.is_empty() && !short).then_some(b)
}

/// 卡片上的摘錄，換行併成空白（畫的時候只露前三行，同網頁的 .excerpt）：Threads 不放（標題已經是內文）、跟標題一樣的不放
pub fn excerpt(r: &TrendRow) -> Option<String> {
    body(r)
        .filter(|b| r.feed.as_deref() != Some("Threads") && !same(b, &r.topic))
        .map(|b| b.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// PTT 首頁的文還沒讀到內文時，「更多」裡說一聲
pub const PTT_WAIT: &str = "內文還沒讀到：每輪讀 20 篇，晚點再看";

fn searched(r: &TrendRow) -> bool {
    r.q.as_ref().is_some_and(|v| {
        !matches!(v, serde_json::Value::Null | serde_json::Value::Bool(false)) && v != ""
    })
}

/// 「更多」裡的全文；沒有內文的 PTT 文是 PTT_WAIT
pub fn full_text(r: &TrendRow) -> Option<&str> {
    body(r).or((r.feed.as_deref() == Some("PTT") && !searched(r)).then_some(PTT_WAIT))
}

/// 卡片的網址（只收 https），最多 6 條；第一條是點卡片開的
pub fn links(r: &TrendRow) -> impl Iterator<Item = &str> {
    r.evidence_urls
        .iter()
        .map(String::as_str)
        .filter(|u| {
            u.get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        })
        .take(6)
}

/// 連結的短寫法：主機＋路徑前 40 字（同面板的 shortLink）
pub fn short_link(u: &str) -> String {
    let rest = u.split_once("://").map_or(u, |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let (host, path) = rest.split_once('/').map_or((rest, ""), |(h, p)| (h, p));
    if path.is_empty() {
        host.to_owned()
    } else {
        format!("{host}/{}", path.chars().take(39).collect::<String>())
    }
}

/// last30days 的趨勢 chip
pub fn momentum_text(r: &TrendRow) -> Option<&'static str> {
    match r.momentum.as_deref()? {
        "new-this-week" => Some("本週新"),
        "building" => Some("升溫中"),
        _ => None,
    }
}

/// 看過的（點開過、或是我的主題搜到的）卡片變淡
pub fn is_seen(r: &TrendRow, seen: &[String]) -> bool {
    searched(r) || seen.contains(&r.topic)
}

/// 排列（同面板的「排列」）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Hot,
    New,
    Up,
    Comments,
}

impl Sort {
    pub const ALL: [Sort; 4] = [Sort::Hot, Sort::New, Sort::Up, Sort::Comments];

    pub fn label(self) -> &'static str {
        match self {
            Sort::Hot => "最熱",
            Sort::New => "最新進榜",
            Sort::Up => "升溫最快",
            Sort::Comments => "留言最多",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Sort::Hot => "hot",
            Sort::New => "new",
            Sort::Up => "up",
            Sort::Comments => "c",
        }
    }

    pub fn from_key(k: &str) -> Self {
        Sort::ALL
            .into_iter()
            .find(|s| s.key() == k)
            .unwrap_or_default()
    }
}

/// 照排列排；一樣的照名次。最新進榜看任一筆的上榜（沒有就發文）時間，升溫看漲最多的那筆，留言加總
pub fn sort(rows: &mut [&TrendRow], by: Sort) {
    let rank = |r: &TrendRow| r.rank.unwrap_or(0);
    let key = |r: &TrendRow| -> i64 {
        match by {
            Sort::Hot => 0,
            Sort::New => -all(r)
                .filter_map(|x| x.first.as_deref().or(x.created.as_deref()).and_then(iso_ms))
                .max()
                .unwrap_or(0),
            Sort::Up => -(up(r).map_or(0.0, |u| u.by) as i64),
            Sort::Comments => -all(r).filter_map(|x| x.comments).sum::<i64>(),
        }
    };
    rows.sort_by_key(|r| (key(r), rank(r)));
}

/// 這張卡（含 also）有沒有這個來源站
pub fn has_feed(r: &TrendRow, feed: &str) -> bool {
    all(r).any(|x| x.feed.as_deref() == Some(feed))
}

/// 熱門頁記在本機的：上次的篩選、排列、看過的標題（最多 500 個，舊的先丟）。登出要刪
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Prefs {
    #[serde(default)]
    pub pick: String,
    #[serde(default)]
    pub sort: String,
    #[serde(default)]
    pub seen: Vec<String>,
    /// 上次提示過的 Reddit 被擋時間（同一次被擋只提示一次）
    #[serde(default)]
    pub reddit_told: Option<String>,
    /// 看過的報告清單（名字）；None 是還沒記過（第一次拿到報告時全部當看過，不提示）
    #[serde(default)]
    pub reports: Option<Vec<String>>,
    /// 影片分頁的「看」（VSort 的 key）和選的主題（空的是全部）
    #[serde(default)]
    pub vsort: String,
    #[serde(default)]
    pub vpick: String,
    /// 改了還沒送上去的同步項目（收藏、主題、不想看的詞）：先記在這裡再送，送到才拿掉，關掉 App 也不丟
    #[serde(default)]
    pub outbox: Vec<SyncItem>,
    /// 上次的分頁、開著的報告（名字）、來源站、影片分頁看的收藏（`*` 是全部）；空的是沒有
    #[serde(default)]
    pub tab: String,
    #[serde(default)]
    pub report: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub vstar: String,
    /// 熱門、影片、報告三個分頁捲到哪（點，往下是負的）
    #[serde(default)]
    pub scroll: [f32; 3],
    /// 手機聽歌：上次的播放清單（影片 id，照順序）、聽到哪一首、音量（0–100，None 是沒調過）
    #[serde(default)]
    pub listen: Vec<String>,
    #[serde(default)]
    pub listen_at: String,
    #[serde(default)]
    pub vol: Option<u8>,
    /// 關 App 時開著的影片：下次開 App 停在那一秒接回來
    #[serde(default)]
    pub open: Option<OpenVideo>,
}

/// 開著的影片、看到第幾秒；聽歌的話連播放清單和第幾首
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OpenVideo {
    pub item: TrendVideo,
    #[serde(default)]
    pub at_s: i64,
    #[serde(default)]
    pub queue: Vec<TrendVideo>,
    #[serde(default)]
    pub at: usize,
}

const MAX_SEEN: usize = 500;

impl Prefs {
    /// 讀不到、壞掉都當沒有
    pub fn load(p: &Path) -> Self {
        std::fs::read(p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn mark_seen(&mut self, topic: &str) {
        if !self.seen.iter().any(|s| s == topic) {
            self.seen.push(topic.to_owned());
        }
        let over = self.seen.len().saturating_sub(MAX_SEEN);
        self.seen.drain(..over);
    }

    /// 打開熱門頁時，這時清單上的全部記成看過（同面板：下次打開才變淡）
    pub fn mark_all(&mut self, rows: &[TrendRow]) {
        for r in rows {
            self.mark_seen(&r.topic);
        }
    }

    /// 現在的報告都記成看過（看了報告分頁、按掉提示）
    pub fn saw_reports(&mut self, reports: &[TrendReport]) {
        self.reports = Some(reports.iter().map(|r| r.name.clone()).collect());
    }

    /// 先寫暫存檔再改名
    pub fn save(&self, p: &Path) -> std::io::Result<()> {
        let tmp = p.with_extension("json.part");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(&tmp, p)
    }
}

/// 側欄「熱門」上的數字：清單上還沒看過的（同面板 toggle 的 fresh）
pub fn unseen(rows: &[TrendRow], seen: &[String]) -> usize {
    rows.iter().filter(|r| !is_seen(r, seen)).count()
}

/// 上次看過報告清單之後才寫好的報告（同面板「熱門：報告寫好了」）；還沒記過就沒有
pub fn new_reports<'a>(
    reports: &'a [TrendReport],
    seen: Option<&[String]>,
) -> Vec<&'a TrendReport> {
    let Some(seen) = seen else { return Vec::new() };
    reports.iter().filter(|r| !seen.contains(&r.name)).collect()
}

/// 報告的標題：當初問的主題，沒有就用檔名
pub fn report_title(r: &TrendReport) -> &str {
    if r.topic.is_empty() {
        &r.name
    } else {
        &r.topic
    }
}

/// 新進榜：任一筆上榜不到 3 小時，而且 fetch.js 已經留了 6 小時以上的歷史（since）
pub fn is_new(r: &TrendRow, since: Option<&str>, now: i64) -> bool {
    let kept = since.and_then(iso_ms).is_some_and(|s| now - s > 6 * HOUR);
    kept && all(r).any(|x| {
        x.first
            .as_deref()
            .and_then(iso_ms)
            .is_some_and(|f| now - f < 3 * HOUR)
    })
}

/// 幾站或幾篇（有 also 才有）：「3 站」，同一站的多篇寫「2 篇」
pub fn sites_text(r: &TrendRow) -> Option<String> {
    if r.also.is_empty() {
        return None;
    }
    let mut feeds: Vec<_> = all(r).map(|x| x.feed.as_deref()).collect();
    feeds.sort();
    feeds.dedup();
    Some(if feeds.len() > 1 {
        format!("{} 站", feeds.len())
    } else {
        format!("{} 篇", r.also.len() + 1)
    })
}

/// 發文時間「12/15 03:00（2 小時前）」；沒有發文時間用上榜時間，前面加「上榜 」；不是今年加年。
/// `tz_min` 是本地時區（分鐘）
pub fn when_text(r: &TrendRow, now: i64, tz_min: i32) -> Option<String> {
    let (t, w) = match r.created.as_deref().and_then(iso_ms) {
        Some(t) => (t, ""),
        None => (r.first.as_deref().and_then(iso_ms)?, "上榜 "),
    };
    Some(format!("{w}{}", stamp(t, now, tz_min)))
}

/// 後端給的時間（status.finished、報告的 at）：ISO、epoch 秒或毫秒都收
pub fn value_ms(v: &serde_json::Value) -> Option<i64> {
    match v {
        serde_json::Value::String(s) => iso_ms(s),
        v => {
            let n = v.as_f64()?;
            Some(if n < 1e12 { n * 1000.0 } else { n } as i64)
        }
    }
}

/// 「剛剛」「5 分前」「3 小時前」「2 天前」（同面板的 ago，無條件捨去）
pub fn ago(t: i64, now: i64) -> String {
    match (now - t).max(0) / MIN {
        m if m < 1 => "剛剛".into(),
        m if m < 60 => format!("{m} 分前"),
        m if m < 1440 => format!("{} 小時前", m / 60),
        m => format!("{} 天前", m / 1440),
    }
}

/// 來源超過 12 小時沒讀到算舊（黃）
pub const STALE: i64 = 12 * HOUR;

/// 錯誤、狀態可能是字串以外的東西：字串照用，null 和空字串算沒有，其他寫成 JSON
fn text(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::Null => None,
        serde_json::Value::String(s) => (!s.is_empty()).then(|| s.clone()),
        v => Some(v.to_string()),
    }
}

/// snapshots/feeds 裡一個首頁：讀到幾則、什麼時候讀的、被擋的時間
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeedSite {
    pub n: usize,
    pub at: Option<i64>,
    pub blocked_at: Option<String>,
}

/// snapshots/feeds 只留來源那排要的（整份有幾百 KB，各站的文章不留）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Feeds {
    pub at: Option<i64>,
    /// hn、reddit、ptt、dcard、threads、digg
    pub sites: std::collections::BTreeMap<String, FeedSite>,
    pub errors: std::collections::BTreeMap<String, String>,
    /// 站、來源名、狀態名（`?with=lists` 帶來的；舊後端沒給就是寫死的那份）
    pub lists: Lists,
}

impl Feeds {
    /// 格式照 fetch.js 的 feeds.json：`{at, hn: [...], errors: {...}, redditAt, redditBlockedAt…}`；缺的、型別不對的都當沒有
    pub fn from_value(v: &serde_json::Value) -> Self {
        let lists = Lists::from_value(v);
        let sites = lists
            .feeds
            .iter()
            .map(|f| f.id.to_lowercase())
            .map(|k| {
                let s = FeedSite {
                    n: v.get(&k).and_then(|x| x.as_array()).map_or(0, Vec::len),
                    at: v.get(format!("{k}At")).and_then(value_ms),
                    blocked_at: v.get(format!("{k}BlockedAt")).and_then(text),
                };
                (k, s)
            })
            .collect();
        let errors = v
            .get("errors")
            .and_then(|e| e.as_object())
            .map(|o| {
                o.iter()
                    .filter_map(|(k, e)| Some((k.clone(), text(e)?)))
                    .collect()
            })
            .unwrap_or_default();
        Feeds {
            at: v.get("at").and_then(value_ms),
            sites,
            errors,
            lists,
        }
    }

    /// Reddit 擋了家裡的 IP 的時間（fetch.js 會等 6、12、24 小時再試）
    pub fn reddit_blocked(&self) -> Option<&str> {
        self.sites.get("reddit")?.blocked_at.as_deref()
    }
}

/// snapshots/trends（last30days 的 JSON）只拿 source_status：來源 → ok、rate-limited…
pub fn source_status(trends: &serde_json::Value) -> Vec<(String, String)> {
    trends
        .get("source_status")
        .and_then(|s| s.as_object())
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), text(v)?)))
                .collect()
        })
        .unwrap_or_default()
}

/// 來源那一格的顏色：好的、太久沒讀（黃）、出錯或被擋（紅）、沒有資料或沒設定（淡）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Stale,
    Bad,
    Off,
}

/// 來源那一排的一格：「HN 3 分前」「Reddit 抓不到」；why 是滑過、點了看的原因
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// 篩選鈕的站（[`FeedDef::id`]）；last30days 的其他來源沒有
    pub feed: Option<String>,
    pub text: String,
    pub why: Option<String>,
    pub level: Level,
}

/// 來源站：篩選鈕的順序、卡片色點的顏色。color 是主題調色盤的名字（series1–6），不認得的當沒有
#[derive(Debug, Clone, PartialEq)]
pub struct FeedDef {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

/// 熱門頁的清單：來源站、last30days 的來源名、狀態名。
/// 後端 `GET /trend/snapshots/feeds?with=lists` 跟快照一起給（#783）；舊後端沒給、給壞的，那一份用 [`Lists::default`]
#[derive(Debug, Clone, PartialEq)]
pub struct Lists {
    pub feeds: Vec<FeedDef>,
    /// last30days 的來源 → 名字（hackernews → HN）
    pub sources: Vec<(String, String)>,
    /// last30days 的狀態 → 說法（rate-limited → 被限流）
    pub states: Vec<(String, String)>,
}

impl Default for Lists {
    /// 後端還沒給清單時用的（跟後端 trend_store 的 FEED_SITES、SOURCE_NAMES、STATE_NAMES 同一份）
    fn default() -> Self {
        let pairs = |t: &[(&str, &str)]| {
            t.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };
        Lists {
            feeds: [
                ("HN", "series3"),
                ("Reddit", "series1"),
                ("PTT", "series4"),
                ("Dcard", "series6"),
                ("Threads", "series5"),
                ("Digg", "series2"),
            ]
            .map(|(id, c)| FeedDef {
                id: id.into(),
                name: id.into(),
                color: Some(c.into()),
            })
            .into(),
            sources: pairs(&[
                ("hackernews", "HN"),
                ("reddit", "Reddit"),
                ("digg", "Digg"),
                ("x", "X"),
                ("grounding", "網頁"),
                ("youtube", "YouTube"),
                ("polymarket", "Polymarket"),
                ("github", "GitHub"),
            ]),
            states: pairs(&[
                ("rate-limited", "被限流"),
                ("auth-failed", "登入失效"),
                ("payment-required", "額度用完"),
                ("unreachable", "連不到"),
                ("timeout", "逾時"),
                ("schema-drift", "讀不到（常是被擋）"),
                ("skipped-unconfigured", "沒設定"),
                ("error", "出錯"),
                ("partial", "部分"),
                ("no-results", "沒結果"),
                ("ok", "ok"),
            ]),
        }
    }
}

static DEFAULT_LISTS: std::sync::LazyLock<Lists> = std::sync::LazyLock::new(Lists::default);

/// 畫面用的清單：有快照用快照帶的，沒有用寫死的
pub fn lists(feeds: Option<&Feeds>) -> &Lists {
    feeds.map_or(&DEFAULT_LISTS, |f| &f.lists)
}

impl Lists {
    /// 從快照讀 `feeds`、`sources`、`states`；一份缺了、空的、不是陣列，那份照舊。壞的一筆跳過
    fn from_value(v: &serde_json::Value) -> Self {
        let base = Lists::default();
        let arr = |k: &str| v.get(k).and_then(|x| x.as_array());
        let id_name = |x: &serde_json::Value| {
            let id = text(x.get("id")?)?;
            let name = text(x.get("name")?)?;
            Some((id, name))
        };
        let pairs = |k: &str, old: Vec<(String, String)>| {
            let new: Vec<_> = arr(k).into_iter().flatten().filter_map(id_name).collect();
            if new.is_empty() {
                old
            } else {
                new
            }
        };
        let feeds: Vec<FeedDef> = arr("feeds")
            .into_iter()
            .flatten()
            .filter_map(|x| {
                let (id, name) = id_name(x)?;
                // 只收調色盤有的名字：Android 拿不認得的名字查顏色會丟例外
                let color = x.get("color").and_then(text).filter(|c| {
                    c.strip_prefix("series")
                        .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6"))
                });
                Some(FeedDef { id, name, color })
            })
            .collect();
        Lists {
            feeds: if feeds.is_empty() { base.feeds } else { feeds },
            sources: pairs("sources", base.sources),
            states: pairs("states", base.states),
        }
    }

    /// 這個站的色點顏色名（series1–6）；不認得的站是 None（畫淡色）
    pub fn color(&self, feed: Option<&str>) -> Option<&str> {
        let f = feed?;
        self.feeds.iter().find(|x| x.id == f)?.color.as_deref()
    }
}

fn lookup<'a>(t: &'a [(String, String)], k: &'a str) -> &'a str {
    t.iter()
        .find(|(x, _)| x == k)
        .map_or(k, |(_, v)| v.as_str())
}

/// 來源那一排（同面板 header 的 sites、手機的 sourcesHtml）：HN、Reddit、PTT、Dcard、Threads、Digg，
/// 再接 last30days 的其他來源。feeds、trends 都沒有就是空的。
/// 跟面板不同：HN、Digg 沒有自己的讀取時間，用整份 feeds 的 at 算幾分前、舊不舊。
pub fn sources(
    feeds: Option<&Feeds>,
    status: Option<&[(String, String)]>,
    now: i64,
) -> Vec<Source> {
    if feeds.is_none() && status.is_none() {
        return Vec::new();
    }
    let none = Feeds::default();
    let fe = feeds.unwrap_or(&none);
    let st = status.unwrap_or_default();
    let site = |name: &str, l30: Option<&str>, feed: Option<&str>| {
        let state = l30
            .and_then(|k| st.iter().find(|(x, _)| x == k))
            .map(|(_, s)| s.as_str())
            .filter(|s| *s != "ok");
        let why = state
            .map(|s| lookup(&fe.lists.states, s).to_owned())
            .or_else(|| feed.and_then(|f| fe.errors.get(f).cloned()));
        let page = feed.and_then(|f| fe.sites.get(f));
        let ok = why.is_none() && (feed.is_none() || page.is_some_and(|p| p.n > 0));
        let at = page.and_then(|p| p.at.or(fe.at));
        let blocked = page.and_then(|p| p.blocked_at.as_deref());
        // 程式的錯誤字（路徑、ETIMEDOUT）太長：排上寫「抓不到」，原文在 why（同手機）
        let short = why.as_deref().map(|w| {
            if w.chars().count() > 12 {
                "抓不到"
            } else {
                w
            }
        });
        let level = if short == Some("沒設定") {
            Level::Off
        } else if why.is_some() || blocked.is_some() {
            Level::Bad
        } else if ok && at.is_some_and(|a| now - a > STALE) {
            Level::Stale
        } else if ok {
            Level::Ok
        } else {
            Level::Off
        };
        let text = if ok {
            match at {
                Some(a) => format!("{name} {}", ago(a, now)),
                None => name.to_string(),
            }
        } else {
            format!("{name} {}", short.unwrap_or("—"))
        };
        let why = why
            .or_else(|| {
                blocked.map(|b| {
                    let when = iso_ms(b).map_or(b.to_owned(), |t| ago(t, now));
                    format!("被擋了（{when}），過幾小時會再試")
                })
            })
            .or_else(|| (level == Level::Stale).then(|| "超過 12 小時沒讀到這個首頁".to_owned()));
        Source {
            feed: None,
            text,
            why,
            level,
        }
    };
    let li = &fe.lists;
    // last30days 也有讀的站（hackernews → HN）：狀態併進那一格，不另外排一格
    let l30_of = |f: &FeedDef| {
        li.sources
            .iter()
            .find(|(_, n)| *n == f.id)
            .map(|(k, _)| k.as_str())
    };
    let mut v: Vec<Source> = li
        .feeds
        .iter()
        .map(|f| {
            // Reddit 照自己首頁讀到的算（被擋、403），不看 last30days 的（同面板）
            let l30 = l30_of(f).filter(|_| f.id != "Reddit");
            Source {
                feed: Some(f.id.clone()),
                ..site(&f.name, l30, Some(&f.id.to_lowercase()))
            }
        })
        .collect();
    v.extend(
        st.iter()
            .filter(|(k, _)| !li.feeds.iter().any(|f| l30_of(f) == Some(k.as_str())))
            .map(|(k, _)| site(lookup(&li.sources, k.as_str()), Some(k.as_str()), None)),
    );
    v
}

/// Reddit 被擋的提示（同面板只提示一次）：這次的被擋時間跟上次提示過的不一樣才有
pub fn reddit_notice(feeds: &Feeds, told: Option<&str>) -> Option<String> {
    let at = feeds.reddit_blocked()?;
    (told != Some(at)).then(|| match feeds.errors.get("reddit") {
        Some(e) => format!("Reddit 擋了家裡的 IP：{e}"),
        None => "Reddit 擋了家裡的 IP，過幾小時會再試".to_owned(),
    })
}

/// 排程多久跑一輪（fetch.js 的 StartInterval）
pub const EVERY: i64 = 10 * MIN;

/// 本地的「14:05」
pub fn hhmm(t: i64, tz_min: i32) -> String {
    let m = (t + i64::from(tz_min) * MIN).rem_euclid(24 * HOUR) / MIN;
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// 整輪正在抓：有 started 沒 finished；超過 30 分鐘還沒寫 finished 是中途被砍了（Mac 睡著、關機），不算
fn whole_running(s: &TrendStatus, now: i64) -> bool {
    let started = s.started.as_ref().and_then(value_ms);
    s.finished.as_ref().and_then(value_ms).is_none() && started.is_some_and(|t| now - t < 30 * MIN)
}

/// 只搜主題或影片（part）正在跑：回它開始的時間；超過 20 分鐘沒寫 finished 當被砍了
fn part_started(s: &TrendStatus, now: i64) -> Option<i64> {
    let p = s.part.as_ref()?;
    if p.finished.as_ref().and_then(value_ms).is_some() {
        return None;
    }
    p.started
        .as_ref()
        .and_then(value_ms)
        .filter(|t| now - t < 20 * MIN)
}

/// 正在抓：整輪或只搜主題、影片那一段
pub fn is_running(s: &TrendStatus, now: i64) -> bool {
    whole_running(s, now) || part_started(s, now).is_some()
}

/// 深入查的題目，照後端的整理：控制字元換空白、看不見的字拿掉、最多 100 字。空的是 None
pub fn ask_topic(s: &str) -> Option<String> {
    let t: String = s
        .chars()
        .filter(|c| !matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        .map(|c| if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c })
        .collect();
    let t: String = t.trim().chars().take(100).collect();
    let t = t.trim_end();
    (!t.is_empty()).then(|| t.to_owned())
}

/// 這個題目寫好的報告（新的在前的清單，拿第一份）
pub fn report_of<'a>(reports: &'a [TrendReport], topic: &str) -> Option<&'a TrendReport> {
    let asked = ask_topic(topic);
    reports
        .iter()
        .find(|r| r.topic == topic || Some(&r.topic) == asked.as_ref())
}

/// 在這台按的深入查
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// 過了 [`ask_topic`] 的
    pub topic: String,
    /// 按的時間（epoch 毫秒）
    pub at: i64,
    /// 按的時候 status 的 report 是哪一題（它的 at）：變了才是這次的，不用比兩台的時鐘
    before: Option<i64>,
}

impl Asked {
    pub fn new(topic: String, s: Option<&TrendStatus>, now: i64) -> Self {
        Asked {
            topic,
            at: now,
            before: report_at(s),
        }
    }
}

fn report_at(s: Option<&TrendStatus>) -> Option<i64> {
    s?.report.as_ref()?.at.as_ref().and_then(value_ms)
}

/// 深入查跑到哪
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportRun {
    /// 送出去了、排隊中（後端寫 queued），還沒人接
    Waiting,
    /// 15 分鐘了還沒接
    Slow,
    Running,
    Failed(String),
}

impl ReportRun {
    /// 還在等結果（按鈕要停用、多久拿一次要快一點）
    pub fn busy(&self) -> bool {
        matches!(self, ReportRun::Waiting | ReportRun::Running)
    }

    /// 給人看的一行；Failed、Slow 要醒目
    pub fn text(&self, topic: &str) -> String {
        match self {
            ReportRun::Waiting => format!("「{topic}」送出了，排隊等著查"),
            ReportRun::Running => format!("正在深入查「{topic}」，通常三四分鐘；寫好會出現在報告"),
            ReportRun::Slow => format!("「{topic}」還沒開始查：前面可能還有一題；輪到了會自己跑"),
            ReportRun::Failed(e) => format!("「{topic}」沒查成：{e}"),
        }
    }
}

/// 最近一次深入查：哪一題、跑到哪。查好了、沒問過是 None。
/// 這台按的還沒被接手時看 `asked`，其他看 status（別台按的也看得到）
pub fn report_run(
    asked: Option<&Asked>,
    s: Option<&TrendStatus>,
    now: i64,
) -> Option<(String, ReportRun)> {
    if let Some(a) = asked.filter(|a| report_at(s) == a.before) {
        let late = now - a.at > 15 * MIN;
        let run = if late {
            ReportRun::Slow
        } else {
            ReportRun::Waiting
        };
        return Some((a.topic.clone(), run));
    }
    let r = s?.report.as_ref()?;
    let run = match r.state.as_str() {
        // 後端收了、還沒人領（#6102）
        "queued" => {
            let at = r.at.as_ref().and_then(value_ms)?;
            if now - at > 15 * MIN {
                ReportRun::Slow
            } else {
                ReportRun::Waiting
            }
        }
        "running" => {
            // 後端 30 分鐘沒交就寫 fail；過了還寫 running 是中途斷了
            let started = r.started.as_ref().or(r.at.as_ref()).and_then(value_ms)?;
            if now - started < 35 * MIN {
                ReportRun::Running
            } else {
                ReportRun::Failed("查到一半停了，可以再按一次".into())
            }
        }
        "fail" => ReportRun::Failed(
            r.error
                .clone()
                .filter(|e| !e.is_empty())
                .unwrap_or_else(|| "沒有寫原因".into()),
        ),
        _ => return None,
    };
    Some((r.topic.clone(), run))
}

/// 「現在更新」沒叫成時那句的開頭；下一次叫成了，兩個畫面都只收這一句
pub const RUN_FAIL: &str = "沒叫成更新";

/// 深入查沒送出去的原因：429 是上一題還在查、或 10 分鐘內剛查過（#6102）
pub fn report_error(e: &ApiError) -> String {
    match e {
        ApiError::Http(429) => "上一題還在查，或 10 分鐘內剛查過一題；等一下再按".into(),
        e => e.to_string(),
    }
}

/// 更新狀態那一行（同面板 header 的 line）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusLine {
    pub text: String,
    /// 上次抓失敗（正在抓的時候不紅）
    pub red: bool,
    pub running: bool,
}

/// 「更新中…（3 分開始，通常幾分鐘）」「更新於 5 分前・下次約 14:05」「更新失敗：原因」；
/// `list_at` 是熱門清單算好的時間，status 沒寫 finished 時拿來當更新時間
pub fn status_line(s: &TrendStatus, list_at: Option<i64>, now: i64, tz_min: i32) -> StatusLine {
    let whole = whole_running(s, now);
    let part = part_started(s, now);
    let running = whole || part.is_some();
    let started = s.started.as_ref().and_then(value_ms);
    // 只搜主題或影片時，「幾分開始」用那一段的時間
    let began = if whole { started } else { part };
    let failed = (s.ok == Some(false)).then(|| {
        s.error
            .as_deref()
            .filter(|e| !e.is_empty())
            .unwrap_or("上次沒抓成功")
    });
    let text = match (running, failed, began) {
        (true, _, Some(t)) => format!(
            "更新中…（{}，通常幾分鐘）",
            ago(t, now).replace('前', "開始")
        ),
        (_, Some(e), _) => format!("更新失敗：{e}"),
        _ => match s.finished.as_ref().and_then(value_ms).or(list_at) {
            Some(done) => {
                let next = started
                    .map(|t| t + EVERY)
                    .filter(|n| *n > now)
                    .map(|n| format!("・下次約 {}", hhmm(n, tz_min)))
                    .unwrap_or_default();
                format!("更新於 {}{next}", ago(done, now))
            }
            None => "還沒有資料：排程還沒跑過".into(),
        },
    };
    StatusLine {
        text,
        red: failed.is_some() && !running,
        running,
    }
}

/// 我的主題搜的站（同面板的 siteName）
const TOPIC_SITES: [(&str, &str); 4] = [
    ("hn", "HN"),
    ("ptt", "PTT"),
    ("reddit", "Reddit"),
    ("dcard", "Dcard"),
];

/// 這個主題有沒有哪一站搜好了
pub fn topic_searched(q: &str, topics: Option<&TrendTopics>) -> bool {
    topics.is_some_and(|t| {
        TOPIC_SITES
            .iter()
            .any(|(s, _)| t.done.contains_key(&format!("{s} {q}")))
    })
}

/// 主題下面那幾行：「正在搜…」或「還沒有結果：下一輪搜」，再接各站的錯誤（「Reddit：被擋了…」）。
/// 正在搜：這一輪排程在跑、這個主題哪一站都還沒搜好（Nook 不能自己叫搜，看排程）。後面的 bool：是錯誤（畫紅）
pub fn topic_notes(
    q: &str,
    n: Option<usize>,
    topics: Option<&TrendTopics>,
    running: bool,
) -> Vec<(String, bool)> {
    let none = TrendTopics::default();
    let t = topics.unwrap_or(&none);
    let mut v = Vec::new();
    if n.is_none() || (n == Some(0) && topics.is_none()) {
        v.push(("主題資料尚未載入".to_owned(), false));
    } else if n == Some(0) {
        let s = if running && !topic_searched(q, topics) {
            "正在搜 HN、PTT、Reddit、Dcard…（Reddit、Dcard 要開瀏覽器，一兩分鐘）"
        } else {
            "還沒有結果：下一輪搜（約一小時一次）"
        };
        v.push((s.to_owned(), false));
    }
    for (s, name) in TOPIC_SITES {
        let e = t.errors.get(&format!("{s} {q}")).or(t.errors.get(s));
        if let Some(e) = e.and_then(text) {
            v.push((format!("{name}：{e}"), true));
        }
    }
    v
}

// ---------------------------------------------------------------- 影片分頁（同面板的 videosHtml、手機的 videosHtml）

/// YouTube 影片 id：11 碼的英數、_、-（拼網址前先檢查）
pub fn video_id_ok(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

/// 縮圖網址（https，YouTube 自己的）
pub fn thumb_url(id: &str) -> Option<String> {
    video_id_ok(id).then(|| format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"))
}

/// 點影片用系統瀏覽器開的網址；看過 5 秒以上的從上次看到的地方開（`&t=65s`）
pub fn watch_url(id: &str, progress: Option<f64>) -> Option<String> {
    let t = progress
        .filter(|t| *t > 5.0)
        .map(|t| format!("&t={}s", t as i64))
        .unwrap_or_default();
    video_id_ok(id).then(|| format!("https://www.youtube.com/watch?v={id}{t}"))
}

// ---------------------------------------------------------------- 影片在 App 裡播（yt.html，#534 設計 yt-embed，審查和資安審查的條件）

/// 嵌入播放器的網域：只用 nocookie（改成 www.youtube.com 要再送審）
pub const YT_ORIGIN: &str = "https://www.youtube-nocookie.com";

/// yt.html 的 CSP：只准自己的腳本，子框架只准 nocookie，圖只准 YouTube 的縮圖站（背光），不能被放進別的框架
pub const YT_CSP: &str = "default-src 'none'; frame-src https://www.youtube-nocookie.com; img-src https://i.ytimg.com; script-src 'self'; style-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Mac 的影片頁掛在這個 https 來源（loadHTMLString 的 base URL，不是真的網站）：YouTube 要 Referer 認得出是哪個 App，
/// 沒有就回錯誤 153；給 WebView App 的建議是 `https://<bundle id>`
pub const YT_APP_ORIGIN: &str = "https://org.quarktech.nook";

/// 掛在 [`YT_APP_ORIGIN`] 的影片頁沒有回應 header，CSP 放 meta。https 頁面拿不到 `nook://app/` 的檔，
/// yt.js 由 App 注入（不受頁面 CSP 管），所以頁面自己一行腳本、樣式都不准；圖只准縮圖站（背光）
/// （frame-ancestors 在 meta 裡沒作用，那頁是主框架，由導覽檢查管）
pub const YT_CSP_APP: &str = "default-src 'none'; frame-src https://www.youtube-nocookie.com; img-src https://i.ytimg.com; script-src 'none'; style-src 'none'; base-uri 'none'; form-action 'none'";

/// 一支影片最長算 24 小時（秒）；超過的時間當壞訊息
const MAX_T: i64 = 24 * 3600;

/// 嵌入播放器網址：id 核過、start 是整數（Rust 組好放進頁面，不在 JS 拼）；
/// origin 是頁面自己的來源（App 的常數，不是外面來的字），YouTube 照它回 postMessage
pub fn embed_url(id: &str, start: i64, play: bool, origin: &str) -> Option<String> {
    video_id_ok(id).then(|| {
        format!(
            "{YT_ORIGIN}/embed/{id}?enablejsapi=1&autoplay={}&rel=0&start={}&playsinline=1&origin={origin}",
            u8::from(play),
            start.clamp(0, MAX_T)
        )
    })
}

/// 從上次看到的地方開始（同 [`watch_url`]：看過 5 秒以上才接著看）
pub fn start_at(progress: Option<f64>) -> i64 {
    progress
        .filter(|t| *t > 5.0)
        .map_or(0, |t| (t as i64).clamp(0, MAX_T))
}

/// 影片頁的子框架只准 nocookie 的 `/embed/<合法 id>`（後面可以接 `?`、`#`）
pub fn embed_allowed(url: &str) -> bool {
    url.strip_prefix(YT_ORIGIN)
        .and_then(|r| r.strip_prefix("/embed/"))
        .and_then(|r| r.split(['?', '#']).next())
        .is_some_and(video_id_ok)
}

/// yt.html 送來的（照白名單檢查過）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YtMsg {
    /// 播到第幾秒；paused 是剛暫停或播完（要馬上寫）。id 是頁面說的，App 要再比對自己開的那支
    Progress { id: String, t: i64, paused: bool },
    /// YouTube 播放器的錯誤碼（101、150 是不准嵌入）
    Error(u16),
    /// 頁面載好了，可以把標題、背光、字幕給它
    Ready,
    /// 按了「字卡」：開或關
    Card(bool),
    /// 播完了（收藏連續播接下一支）；id 同 Progress，App 要再比對
    Ended(String),
}

/// 頁面訊息只收 `{kind:"yt-progress", id, t, paused}`、`{kind:"yt-error", code}`、`{kind:"yt-ready"}`、
/// `{kind:"yt-card", on}`、`{kind:"yt-ended", id}`，多一個欄位都丟
pub fn parse_yt_msg(body: &str) -> Option<YtMsg> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let o = v.as_object()?;
    let only = |keys: &[&str]| o.keys().all(|k| keys.contains(&k.as_str()));
    match o.get("kind")?.as_str()? {
        "yt-progress" if only(&["kind", "id", "t", "paused"]) => {
            let id = o.get("id")?.as_str()?;
            Some(YtMsg::Progress {
                id: video_id_ok(id).then(|| id.to_owned())?,
                t: o.get("t")?.as_i64().filter(|t| (0..=MAX_T).contains(t))?,
                paused: o.get("paused")?.as_bool()?,
            })
        }
        "yt-error" if only(&["kind", "code"]) => {
            Some(YtMsg::Error(u16::try_from(o.get("code")?.as_u64()?).ok()?))
        }
        "yt-ready" if only(&["kind"]) => Some(YtMsg::Ready),
        "yt-card" if only(&["kind", "on"]) => Some(YtMsg::Card(o.get("on")?.as_bool()?)),
        "yt-ended" if only(&["kind", "id"]) => {
            let id = o.get("id")?.as_str()?;
            Some(YtMsg::Ended(video_id_ok(id).then(|| id.to_owned())?))
        }
        _ => None,
    }
}

/// 這個錯誤碼是「這部不准嵌入」
pub fn yt_not_embeddable(code: u16) -> bool {
    matches!(code, 101 | 150)
}

/// 播到哪寫回 progress 的節流（審查意見 ③）：每 30 秒最多寫一次，暫停、關掉時馬上寫；跟上次寫的差不到 5 秒就不寫
#[derive(Debug, Clone)]
pub struct YtSave {
    /// 上次寫的（開頁時是同步拿到的位置）
    saved: i64,
    /// 上次寫的時間（ms）
    at: i64,
    /// 頁面最後回報的
    last: i64,
}

impl YtSave {
    pub fn new(start: i64, now: i64) -> Self {
        YtSave {
            saved: start,
            at: now,
            last: start,
        }
    }

    /// 頁面回報播到 t；要寫就回 Some(t)。force 是暫停、關掉
    pub fn feed(&mut self, t: i64, force: bool, now: i64) -> Option<i64> {
        self.last = t;
        if (!force && now - self.at < 30_000) || (t - self.saved).abs() < 5 {
            return None;
        }
        self.saved = t;
        self.at = now;
        Some(t)
    }

    /// 頁面最後回報的位置（用瀏覽器開時接著看）
    pub fn last(&self) -> i64 {
        self.last
    }

    /// 關掉影片：最後回報的位置還沒寫就寫
    pub fn close(&mut self, now: i64) -> Option<i64> {
        self.feed(self.last, true, now)
    }
}

/// 寫 progress 的一筆：只有 `{t}`（同一支影片在待送清單裡用 [`merge`] 併成一筆）
pub fn progress_change(id: &str, t: i64, at: i64) -> SyncItem {
    change("progress", id, Some(serde_json::json!({ "t": t })), at)
}

/// 播放器的設定（同面板的 syncSettings，settings／panel 一筆，值是 "0"、"1"）：沒記過就是開
pub fn panel_on(favs: &[SyncItem], name: &str) -> bool {
    !synced(favs, "settings")
        .filter(|x| x.key == "panel")
        .any(|x| x.data.get(name).and_then(|v| v.as_str()) == Some("0"))
}

/// 改一個播放器設定：同一筆裡別的設定照留
pub fn set_panel(favs: &[SyncItem], name: &str, on: bool, at: i64) -> SyncItem {
    let mut d = synced(favs, "settings")
        .find(|x| x.key == "panel" && x.data.is_object())
        .map_or_else(empty_object, |x| x.data.clone());
    d[name] = if on { "1" } else { "0" }.into();
    change("settings", "panel", Some(d), at)
}

/// 這支影片的重點（面板的「整理重點」寫好、同步上來的）
pub fn note<'a>(favs: &'a [SyncItem], id: &str) -> Option<&'a str> {
    let text = synced(favs, "note")
        .find(|x| x.key == id)?
        .data
        .get("text")?;
    text.as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// 「整理重點」問 Natasha 的話（格式跟面板寫的一樣）；`cut` 是字幕太長、只帶到第幾秒
pub fn notes_ask(title: &str, cut: Option<u64>) -> String {
    let title: String = title.chars().take(200).collect();
    let part = cut.map_or(String::new(), |s| {
        format!(
            "影片很長，字幕只帶到 {:02}:{:02}，第一行結尾註明。",
            s / 60,
            s % 60
        )
    });
    format!(
        "用繁體中文整理影片「{title}」的重點，照附上的整份字幕寫，不用查別的。{part}\
         只回純文字、不要 markdown：第一行一句話總結，接著 3 到 8 行「• 」開頭的重點\
         （講到的時間點放前面，例如「• 02:15 …」），最後一行寫「來源：字幕」。"
    )
}

/// 她回的是不是一份重點（有「• 」開頭的行）：不是就不存，免得蓋掉原本的
pub fn notes_in(answer: &str) -> Option<&str> {
    let ok = answer.lines().any(|l| l.trim_start().starts_with('•'));
    ok.then(|| answer.trim())
}

/// 存這支影片的重點：同一份同步，Herdr 面板也看得到
pub fn set_note(id: &str, text: &str, at: i64) -> SyncItem {
    change("note", id, Some(serde_json::json!({ "text": text })), at)
}

/// 重點展開著沒：沒記過是收起來（跟背光、字卡相反，同面板）
pub fn notes_open(favs: &[SyncItem]) -> bool {
    synced(favs, "settings")
        .any(|x| x.key == "panel" && x.data.get("notesOpen").and_then(|v| v.as_str()) == Some("1"))
}

/// 「三句話說明」：（問 Natasha 的話，當資料帶過去的：站和數字、連結、內文、最多讚的留言）。
/// 站外的字只有標題放進話裡（我看得到自己問了什麼），其他走 `Seeing::visible`，一段 100 字
pub fn three_ask(r: &TrendRow) -> (String, Vec<String>) {
    let title: String = r.topic.split_whitespace().collect::<Vec<_>>().join(" ");
    let title: String = title.chars().take(200).collect();
    let more = [&r.why, &r.why_spiking, &r.body, &r.top_comment];
    let more: String = more
        .into_iter()
        .flatten()
        .map(|s| format!("{s} "))
        .collect();
    let more: Vec<char> = more.chars().take(2000).collect();
    let mut seen: Vec<String> = [&r.feed, &r.line].into_iter().flatten().cloned().collect();
    seen.extend(
        links(r)
            .filter(|u| u.chars().count() <= 100)
            .map(String::from),
    );
    seen.extend(more.chunks(100).map(|c| c.iter().collect()));
    let ask = format!("用三句話說明「{title}」：最近發生什麼事、為什麼大家在討論。");
    (ask, seen)
}

/// 播放紀錄最多留幾筆（同面板）
const MAX_PLAYS: usize = 300;

/// 開了一支影片：記一筆播放紀錄（history），超過 300 筆的舊紀錄刪掉。`時間 id` 當 key，同面板的 play
pub fn play_changes(favs: &[SyncItem], x: &TrendVideo, at: i64) -> Vec<SyncItem> {
    let iso = starred_at(at);
    let data = serde_json::json!({ "id": x.id, "title": x.title, "channel": x.channel, "query": x.query, "at": iso });
    let mut old: Vec<&SyncItem> = synced(favs, "history").collect();
    old.sort_by_key(|x| std::cmp::Reverse(x.at));
    let mut out = vec![change(
        "history",
        &format!("{iso} {}", x.id),
        Some(data),
        at,
    )];
    out.extend(
        old.iter()
            .skip(MAX_PLAYS - 1)
            .map(|x| change("history", &x.key, None, at)),
    );
    out
}

/// 影片分頁的「看」：每個主題三份 YouTube 清單
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VSort {
    #[default]
    Rel,
    Views,
    New,
}

impl VSort {
    pub const ALL: [VSort; 3] = [VSort::Rel, VSort::Views, VSort::New];

    pub fn label(self) -> &'static str {
        match self {
            VSort::Rel => "最相關",
            VSort::Views => "最多人看",
            VSort::New => "最新上傳",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            VSort::Rel => "rel",
            VSort::Views => "views",
            VSort::New => "new",
        }
    }

    pub fn from_key(k: &str) -> Self {
        VSort::ALL
            .into_iter()
            .find(|s| s.key() == k)
            .unwrap_or_default()
    }
}

/// YouTube 的觀看數字成數字：「觀看次數：24,442,452次」「18萬次」「2.3億」「1.2M views」（同面板的 viewsOf）
pub fn views_of(s: &str) -> f64 {
    let Some(i) = s.find(|c: char| c.is_ascii_digit() || c == '.' || c == ',') else {
        return 0.0;
    };
    let rest = &s[i..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(rest.len());
    let n: f64 = rest[..end].replace(',', "").parse().unwrap_or(0.0);
    let unit = match rest[end..].trim_start().chars().next() {
        Some('萬' | '万') => 1e4,
        Some('億' | '亿') => 1e8,
        Some('k' | 'K') => 1e3,
        Some('m' | 'M') => 1e6,
        Some('b' | 'B') => 1e9,
        _ => 1.0,
    };
    n * unit
}

/// YouTube 的「2 年前」「3 天前」「1 hour ago」成毫秒；沒寫是 0（同面板的 agoMs）
pub fn ago_ms(s: &str) -> i64 {
    const UNITS: [(&str, i64); 18] = [
        ("秒", 1_000),
        ("second", 1_000),
        ("分鐘", MIN),
        ("分", MIN),
        ("minute", MIN),
        ("小時", HOUR),
        ("hour", HOUR),
        ("天", 24 * HOUR),
        ("day", 24 * HOUR),
        ("週", 7 * 24 * HOUR),
        ("周", 7 * 24 * HOUR),
        ("week", 7 * 24 * HOUR),
        ("個月", 30 * 24 * HOUR),
        ("月", 30 * 24 * HOUR),
        ("month", 30 * 24 * HOUR),
        ("年", 365 * 24 * HOUR),
        ("year", 365 * 24 * HOUR),
        ("yr", 365 * 24 * HOUR),
    ];
    let low = s.to_lowercase();
    let mut rest = low.as_str();
    while let Some(i) = rest.find(|c: char| c.is_ascii_digit()) {
        let d = &rest[i..];
        let end = d.find(|c: char| !c.is_ascii_digit()).unwrap_or(d.len());
        let after = d[end..].trim_start();
        if let Some((_, ms)) = UNITS.iter().find(|(u, _)| after.starts_with(u)) {
            return d[..end].parse::<i64>().unwrap_or(0).saturating_mul(*ms);
        }
        rest = &d[end..];
    }
    0
}

/// 上傳的時間：找到的時間減掉當時寫的「…前」；沒寫就不知道
pub fn up_at(x: &TrendVideo) -> Option<i64> {
    let ago = ago_ms(x.published.as_deref().unwrap_or(""));
    let found = x.found.as_deref().and_then(iso_ms)?;
    (ago > 0).then(|| found - ago)
}

/// 同步的東西裡沒刪掉的那一種
fn synced<'a>(favs: &'a [SyncItem], kind: &'a str) -> impl Iterator<Item = &'a SyncItem> {
    favs.iter().filter(move |x| x.kind == kind && !x.deleted)
}

/// 不想看的詞（muted_topic），小寫
pub fn muted(favs: &[SyncItem]) -> Vec<String> {
    synced(favs, "muted_topic")
        .map(|x| x.key.to_lowercase())
        .collect()
}

/// 收藏的影片 id（fav_video）：不想看的詞不藏它
pub fn starred(favs: &[SyncItem]) -> Vec<String> {
    synced(favs, "fav_video").map(|x| x.key.clone()).collect()
}

/// 播到哪（progress：影片 id → 秒）
pub fn progress(favs: &[SyncItem]) -> std::collections::HashMap<String, f64> {
    synced(favs, "progress")
        .filter_map(|x| Some((x.key.clone(), x.data.get("t")?.as_f64()?)))
        .collect()
}

// ---------------------------------------------------------------- 寫同步的東西（同面板的 syncPut、syncMerge、syncApply）

/// 一筆改動：data 是 None 就是刪掉（後端存成 deleted＋空的 data）
pub fn change(kind: &str, key: &str, data: Option<serde_json::Value>, at: i64) -> SyncItem {
    SyncItem {
        kind: kind.into(),
        key: key.into(),
        deleted: data.is_none(),
        data: data.unwrap_or_else(empty_object),
        at,
    }
}

/// 併進一筆：同 kind＋key 的，at 一樣或比較新才蓋過（同面板的 syncMerge）；
/// 伺服器拿回來的再併上還沒送上去的，畫面就是改過的樣子
pub fn merge(items: &mut Vec<SyncItem>, it: SyncItem) {
    match items
        .iter_mut()
        .find(|x| x.kind == it.kind && x.key == it.key)
    {
        Some(cur) if it.at >= cur.at => *cur = it,
        Some(_) => {}
        None => items.push(it),
    }
}

/// 一種東西沒刪的 key，照 at 排（加的順序，同面板的 syncApply）
pub fn keys_of(favs: &[SyncItem], kind: &str) -> Vec<String> {
    let mut v: Vec<&SyncItem> = synced(favs, kind).collect();
    v.sort_by_key(|x| x.at);
    v.into_iter().map(|x| x.key.clone()).collect()
}

/// 後端的 key 最多 200 字
const MAX_KEY: usize = 200;

/// 加或拿掉一個主題、不想看的詞（hot_topic、video_topic、muted_topic）：空白併成一個；
/// 加：一樣的（不分大小寫）已經有就 None；拿掉：用原本那筆的寫法（同面板的 add、drop）
pub fn set_word(favs: &[SyncItem], kind: &str, q: &str, on: bool, at: i64) -> Option<SyncItem> {
    // shortcut: 超過 200 字直接切掉（後端整筆不收）；真有人打這麼長再提示
    let q: String = q
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_KEY)
        .collect();
    if q.is_empty() {
        return None;
    }
    let low = q.to_lowercase();
    let had = synced(favs, kind).find(|x| x.key.to_lowercase() == low);
    match (on, had) {
        (true, Some(_)) => None,
        (true, None) => Some(change(kind, &q, Some(empty_object()), at)),
        (false, had) => Some(change(kind, had.map_or(&q, |x| &x.key), None, at)),
    }
}

/// 我的主題（熱門）：同步拿到了就照同步的 hot_topic（家裡 Mac 的排程也照它搜）；
/// 拿不到（後端還沒上線、斷線）照快照：topics.json 的順序，再接清單裡有的
pub fn my_topics(
    list: &TrendList,
    topics: Option<&TrendTopics>,
    synced: Option<&[SyncItem]>,
) -> Vec<String> {
    if let Some(f) = synced {
        return keys_of(f, "hot_topic");
    }
    let mut v: Vec<String> = topics.map(|t| t.queries.clone()).unwrap_or_default();
    v.dedup();
    for q in list.topics.keys() {
        if !v.contains(q) {
            v.push(q.clone());
        }
    }
    v
}

/// 影片主題：同步拿到了照同步的 video_topic，拿不到照 videos.json 的
pub fn video_topics(v: &TrendVideos, synced: Option<&[SyncItem]>) -> Vec<String> {
    match synced {
        Some(f) => keys_of(f, "video_topic"),
        None => v.queries.clone(),
    }
}

/// 後端一筆 data 最多 32 KB（Python 的 JSON 多空白，留一點）
const MAX_DATA: usize = 30 * 1024;

/// 收藏的熱門卡 key：標題（太長的切掉，同一張卡每次切出來都一樣）
pub fn card_key(topic: &str) -> String {
    topic.chars().take(MAX_KEY).collect()
}

pub fn is_starred_card(favs: &[SyncItem], topic: &str) -> bool {
    let k = card_key(topic);
    synced(favs, "fav_card").any(|x| x.key == k)
}

fn starred_at(at: i64) -> String {
    crate::api::utc_from_secs((at / 1000).max(0) as u64)
}

/// 收藏或取消一張熱門卡（同面板的 hstar）：收藏時 data 是整張卡，加上收藏時在哪個主題或分類下（under）、收藏時間。
/// 太大先拿掉內文和留言，再不夠拿掉跨站的（卡片還畫得出來）
pub fn star_card(favs: &[SyncItem], r: &TrendRow, at: i64) -> SyncItem {
    let key = card_key(&r.topic);
    if is_starred_card(favs, &r.topic) {
        return change("fav_card", &key, None, at);
    }
    let under =
        r.q.as_ref()
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .or(r.cat.as_deref())
            .unwrap_or("其他");
    let mut row = r.clone();
    let data = |row: &TrendRow| {
        let mut d = serde_json::to_value(row).unwrap_or_else(|_| empty_object());
        d["under"] = under.into();
        d["starred"] = starred_at(at).into();
        d
    };
    let mut d = data(&row);
    if d.to_string().len() > MAX_DATA {
        (row.body, row.top_comment) = (None, None);
        for x in &mut row.also {
            (x.body, x.top_comment) = (None, None);
        }
        d = data(&row);
    }
    if d.to_string().len() > MAX_DATA {
        row.also.clear();
        d = data(&row);
    }
    change("fav_card", &key, Some(d), at)
}

/// 收藏或取消一支影片（同面板的 star）：收藏時 data 是整支影片和收藏時間
pub fn star_video(favs: &[SyncItem], x: &TrendVideo, at: i64) -> SyncItem {
    if synced(favs, "fav_video").any(|f| f.key == x.id) {
        return change("fav_video", &x.id, None, at);
    }
    let mut d = serde_json::to_value(x).unwrap_or_else(|_| empty_object());
    d["starred"] = starred_at(at).into();
    change("fav_video", &x.id, Some(d), at)
}

/// 收藏的照分組排：先 order 裡的（我的主題、分類），再其他的；每組新收藏的在前，沒東西的組不列
fn grouped<T>(mut xs: Vec<(String, String, T)>, order: &[String]) -> Vec<(String, Vec<T>)> {
    xs.sort_by(|a, b| b.1.cmp(&a.1));
    let mut names: Vec<String> = order.to_vec();
    for (u, ..) in &xs {
        if !names.contains(u) {
            names.push(u.clone());
        }
    }
    let mut out: Vec<(String, Vec<T>)> = names.into_iter().map(|u| (u, Vec::new())).collect();
    for (u, _, x) in xs {
        if let Some(g) = out.iter_mut().find(|g| g.0 == u) {
            g.1.push(x);
        }
    }
    out.retain(|g| !g.1.is_empty());
    out
}

fn str_of(v: &serde_json::Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned()
}

/// 收藏的熱門卡，照收藏時在哪分組（同面板的 starUnder）；order 是我的主題、再分類。
/// 「趣聞」是 11/20 前「生活」的名字
pub fn starred_cards(favs: &[SyncItem], order: &[String]) -> Vec<(String, Vec<TrendRow>)> {
    let xs = synced(favs, "fav_card")
        .filter_map(|f| {
            let row: TrendRow = serde_json::from_value(f.data.clone()).ok()?;
            let u = match str_of(&f.data, "under") {
                u if u == "趣聞" => "生活".to_owned(),
                u => u,
            };
            Some((u, str_of(&f.data, "starred"), row))
        })
        .collect();
    grouped(xs, order)
}

/// 收藏的影片，照找到它的主題分組（同面板的 starTopics）；queries 是影片主題的順序
pub fn starred_videos(favs: &[SyncItem], queries: &[String]) -> Vec<(String, Vec<TrendVideo>)> {
    let xs = synced(favs, "fav_video")
        .filter_map(|f| {
            let mut x: TrendVideo = serde_json::from_value(f.data.clone()).ok()?;
            x.id = f.key.clone();
            Some((
                x.query.clone().unwrap_or_default(),
                str_of(&f.data, "starred"),
                x,
            ))
        })
        .collect();
    grouped(xs, queries)
}

/// 一組收藏的影片照「看」排：最相關照收藏的順序（不動），不像 [`video_order`] 會拿掉不在那份清單的
pub fn sort_starred(xs: &mut [TrendVideo], by: VSort) {
    match by {
        VSort::Rel => {}
        VSort::Views => {
            xs.sort_by_key(|x| std::cmp::Reverse(views_of(x.views.as_deref().unwrap_or("")) as i64))
        }
        VSort::New => xs.sort_by_key(|x| std::cmp::Reverse(up_at(x))),
    }
}

/// 收藏連續播：從第 `cur` 支往後（`by` 1）或往前（-1）找下一支能播的，到底繞回頭；
/// `bad` 是這輪播過、不准嵌入的。只剩自己或都不能播就是 None
pub fn next_in(ids: &[String], cur: usize, by: isize, bad: &[String]) -> Option<usize> {
    let n = ids.len() as isize;
    (1..n)
        .map(|k| (cur as isize + by * k).rem_euclid(n) as usize)
        .find(|i| !bad.contains(&ids[*i]))
}

/// 收藏那一組的標題：「收藏 · 台積電」，沒分組的寫「收藏 · 其他」
pub fn star_group_title(u: &str) -> String {
    format!("收藏 · {}", if u.is_empty() { "其他" } else { u })
}

/// 「▶ 上次看到 1:05」：看超過 5 秒才寫
pub fn resume_text(t: f64) -> Option<String> {
    let s = t as i64;
    (t > 5.0).then(|| format!("▶ 上次看到 {}:{:02}", s / 60, s % 60))
}

/// 要畫的影片：主題（queries，見 [`video_topics`]）還在的，藏掉標題含不想看的詞的（詞裡跟主題一樣的字不算；收藏的不藏）
pub fn shown_videos<'a>(
    v: &'a TrendVideos,
    queries: &[String],
    muted: &[String],
    starred: &[String],
) -> Vec<&'a TrendVideo> {
    let qwords: Vec<String> = queries
        .iter()
        .flat_map(|q| {
            q.to_lowercase()
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect();
    let nots: Vec<Vec<String>> = muted
        .iter()
        .map(|m| {
            let mut s = m.to_lowercase();
            for w in &qwords {
                s = s.replace(w.as_str(), " ");
            }
            s.split_whitespace().map(str::to_owned).collect::<Vec<_>>()
        })
        .filter(|ws| !ws.is_empty())
        .collect();
    v.items
        .iter()
        .filter(|x| x.query.as_ref().is_some_and(|q| queries.contains(q)))
        .filter(|x| {
            let t = x.title.as_deref().unwrap_or("").to_lowercase();
            starred.contains(&x.id) || !nots.iter().any(|ws| ws.iter().all(|w| t.contains(w)))
        })
        .collect()
}

/// 一個主題選的那份清單：只留在那份裡的，最相關照 YouTube 的名次、最多人看照觀看數、
/// 最新上傳照上傳時間（不知道的排後面、照名次）
pub fn video_order<'a>(xs: &[&'a TrendVideo], by: VSort) -> Vec<&'a TrendVideo> {
    let rank = |x: &TrendVideo| match by {
        VSort::Rel => x.lists.rel,
        VSort::Views => x.lists.views,
        VSort::New => x.lists.new,
    };
    let mut v: Vec<&TrendVideo> = xs.iter().copied().filter(|x| rank(x).is_some()).collect();
    let key = |x: &TrendVideo| -> (bool, f64) {
        match by {
            VSort::Rel => (false, rank(x).unwrap_or(0.0)),
            VSort::Views => (false, -views_of(x.views.as_deref().unwrap_or(""))),
            VSort::New => match up_at(x) {
                Some(t) => (false, -(t as f64)),
                None => (true, rank(x).unwrap_or(0.0)),
            },
        }
    };
    v.sort_by(|a, b| {
        let (x, y) = (key(a), key(b));
        x.0.cmp(&y.0).then(x.1.total_cmp(&y.1))
    });
    v
}

/// 影片卡上的一行：頻道 · 長度 · 上傳 · 觀看
pub fn video_meta(x: &TrendVideo) -> String {
    [&x.channel, &x.length, &x.published, &x.views]
        .into_iter()
        .filter_map(|s| s.as_deref().filter(|s| !s.is_empty()))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// 影片卡第二行：「12/16 14:05 找到 · ▶ 上次看到 1:05」
pub fn video_found(x: &TrendVideo, progress: Option<f64>, tz_min: i32) -> String {
    let found = x.found.as_deref().and_then(iso_ms).map(|t| {
        let (_, m, d) = civil((t + i64::from(tz_min) * MIN).div_euclid(24 * HOUR));
        format!("{m}/{d} {} 找到", hhmm(t, tz_min))
    });
    [found, progress.and_then(resume_text)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// 影片主題下面那幾行：還沒搜、正在搜、搜過了沒有；再接這個主題的錯誤。bool：是錯誤（畫紅）。
/// shown 是這個主題全部清單的影片數，listed 是選的那份清單裡的
pub fn video_notes(
    q: &str,
    shown: usize,
    listed: usize,
    v: Option<&TrendVideos>,
    running: bool,
) -> Vec<(String, bool)> {
    let Some(v) = v else {
        return vec![("影片資料尚未載入".to_owned(), false)];
    };
    let mut out = Vec::new();
    if shown == 0 {
        let searched = v.done.keys().any(|k| k.ends_with(&format!(" {q}")));
        out.push((
            if searched {
                format!("搜過了，沒有標題含「{q}」的影片：YouTube 上常用別的寫法，試試中英並列（例如「中文名 英文名」）")
            } else if running {
                "正在搜 YouTube…（三份清單，約半分鐘）".into()
            } else {
                "還沒搜：下一輪會搜".into()
            },
            false,
        ));
    } else if listed == 0 {
        out.push(("這份清單還沒有影片".into(), false));
    }
    if let Some(e) = v.errors.get(q).and_then(text) {
        out.push((e, true));
    }
    out
}

/// 不是哪個主題的錯誤（整個被 YouTube 擋了）
pub fn video_error(v: &TrendVideos) -> Option<String> {
    v.errors.get("").and_then(text)
}

/// 建議詞：不想看的、已經是主題的不列
pub fn suggestions<'a>(
    v: &'a TrendVideos,
    queries: &[String],
    muted: &[String],
) -> Vec<&'a VideoSuggest> {
    v.suggest
        .iter()
        .filter(|s| {
            let q = s.q.to_lowercase();
            !q.is_empty() && !muted.contains(&q) && !queries.iter().any(|x| x.to_lowercase() == q)
        })
        .collect()
}

/// 「12/15 03:00（2 小時前）」；不是今年加年，一週以上不寫多久前
pub fn stamp(t: i64, now: i64, tz_min: i32) -> String {
    let local = |ms: i64| ms + i64::from(tz_min) * MIN;
    let (lt, ln) = (local(t), local(now));
    let (y, mo, d) = civil(lt.div_euclid(24 * HOUR));
    let mins = lt.rem_euclid(24 * HOUR) / MIN;
    let year = if civil(ln.div_euclid(24 * HOUR)).0 != y {
        format!("{y}/")
    } else {
        String::new()
    };
    let m = (now - t) as f64 / MIN as f64;
    let ago = match m.round() as i64 {
        x if x < 1 => "（剛剛）".to_string(),
        x if x < 60 => format!("（{x} 分鐘前）"),
        x if x < 1440 => format!("（{} 小時前）", (m / 60.0).round()),
        x if x < 10_080 => format!("（{} 天前）", (m / 1440.0).round()),
        _ => String::new(),
    };
    format!("{year}{mo}/{d} {:02}:{:02}{ago}", mins / 60, mins % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(feed: &str) -> TrendRow {
        TrendRow {
            topic: "t".into(),
            feed: Some(feed.into()),
            ..Default::default()
        }
    }

    #[test]
    fn iso_各種寫法() {
        assert_eq!(iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_ms("1970-01-01T08:00:00+08:00"), Some(0));
        assert_eq!(iso_ms("1970-01-01T00:01:00.123Z"), Some(60_000));
        assert_eq!(iso_ms("2026-12-15T03:00Z"), Some(1_797_303_600_000));
        for bad in [
            "",
            "2026-13-01T00:00Z",
            "2026/12/15T03:00Z",
            "2026-12-15T03:00:00X",
            "x",
        ] {
            assert_eq!(iso_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn 升溫取漲最多的那筆_太小不算() {
        let mut r = row("HN");
        r.rise = Some(TrendRise {
            by: 12.0,
            from: 100.0,
            hours: 1.0,
        });
        assert_eq!(rise_text(&r), None);
        let mut b = row("Reddit");
        b.rise = Some(TrendRise {
            by: 1500.0,
            from: 200.0,
            hours: 2.0,
        });
        r.also.push(b);
        assert_eq!(rise_text(&r).as_deref(), Some("↑ +1.5k・2 小時"));
        assert_eq!(sites_text(&r).as_deref(), Some("2 站"));
        assert_eq!(num(15_400.0), "15k");
        assert_eq!(num(42.0), "42");
    }

    #[test]
    fn 新進榜要有六小時歷史() {
        let now = iso_ms("2026-12-15T12:00:00Z").unwrap();
        let mut r = row("PTT");
        r.first = Some("2026-12-15T10:00:00Z".into());
        assert!(is_new(&r, Some("2026-12-15T00:00:00Z"), now));
        assert!(!is_new(&r, Some("2026-12-15T08:00:00Z"), now));
        assert!(!is_new(&r, None, now));
        r.first = Some("2026-12-15T08:00:00Z".into());
        assert!(!is_new(&r, Some("2026-12-15T00:00:00Z"), now));
    }

    #[test]
    fn 時間文字用本地時區() {
        let now = iso_ms("2026-12-15T06:00:00Z").unwrap();
        let mut r = row("HN");
        r.first = Some("2026-12-15T04:30:00Z".into());
        assert_eq!(
            when_text(&r, now, 480).as_deref(),
            Some("上榜 12/15 12:30（2 小時前）")
        );
        r.created = Some("2025-12-31T15:59:00Z".into());
        assert_eq!(when_text(&r, now, 480).as_deref(), Some("2025/12/31 23:59"));
        r.created = Some("2026-12-15T05:59:40Z".into());
        assert_eq!(
            when_text(&r, now, 480).as_deref(),
            Some("12/15 13:59（剛剛）")
        );
        assert_eq!(when_text(&row("HN"), now, 480), None);
        let t = iso_ms("2026-12-15T04:00:00Z").unwrap();
        for v in [json!("2026-12-15T04:00:00Z"), json!(t / 1000), json!(t)] {
            assert_eq!(value_ms(&v), Some(t), "{v}");
        }
        assert_eq!(value_ms(&json!(null)), None);
    }

    #[test]
    fn 摘錄_更多_連結() {
        let mut r = row("PTT");
        r.topic = "[問卦] 台積電".into();
        assert_eq!(excerpt(&r), None);
        assert_eq!(full_text(&r), Some(PTT_WAIT));
        r.q = Some(json!("台積電"));
        assert_eq!(full_text(&r), None);
        assert!(is_seen(&r, &[]));
        r.body = Some("  問卦 台積電！ ".into());
        assert_eq!(excerpt(&r), None, "只是把標題再講一次");
        assert_eq!(full_text(&r), Some("問卦 台積電！"));
        r.body = Some("今天漲停\n大家怎麼看".into());
        assert_eq!(excerpt(&r).as_deref(), Some("今天漲停 大家怎麼看"));
        let mut t = row("Threads");
        t.body = Some("短短一句".into());
        assert_eq!((excerpt(&t), full_text(&t)), (None, None));
        t.body = Some("字".repeat(121));
        assert_eq!(excerpt(&t), None);
        assert!(full_text(&t).is_some());
        r.evidence_urls = [
            "javascript:alert(1)",
            "http://a.com",
            "HTTPS://a.com/x",
            "ftp://b",
        ]
        .iter()
        .map(|s| s.to_string())
        .chain((0..9).map(|i| format!("https://c.com/{i}")))
        .collect();
        let l: Vec<_> = links(&r).collect();
        assert_eq!(l.len(), 6);
        assert_eq!(l[0], "HTTPS://a.com/x");
        assert_eq!(short_link("https://a.com/"), "a.com");
        assert_eq!(short_link("https://a.com/p?q=1#x"), "a.com/p");
        assert_eq!(
            short_link(&format!("https://a.com/{}", "z".repeat(60))).len(),
            "a.com/".len() + 39
        );
        r.momentum = Some("building".into());
        assert_eq!(momentum_text(&r), Some("升溫中"));
    }

    #[test]
    fn 排列() {
        let mk = |rank: i64, first: &str, by: f64, c: i64| {
            let mut r = row("HN");
            r.rank = Some(rank);
            r.first = Some(first.into());
            r.rise = Some(TrendRise {
                by,
                from: 10.0,
                hours: 1.0,
            });
            r.comments = Some(c);
            r
        };
        let a = mk(1, "2026-12-15T01:00:00Z", 5.0, 9);
        let mut b = mk(2, "2026-12-15T03:00:00Z", 50.0, 1);
        let c = mk(3, "2026-12-15T02:00:00Z", 30.0, 3);
        b.also.push(mk(9, "2026-12-15T00:00:00Z", 0.0, 20));
        let order = |by| {
            let mut v = vec![&c, &a, &b];
            sort(&mut v, by);
            v.iter().map(|r| r.rank.unwrap()).collect::<Vec<_>>()
        };
        assert_eq!(order(Sort::Hot), [1, 2, 3]);
        assert_eq!(order(Sort::New), [2, 3, 1]);
        assert_eq!(order(Sort::Up), [2, 3, 1], "a 只漲 5，不算升溫，排最後");
        assert_eq!(order(Sort::Comments), [2, 1, 3], "b 加上 also 的 20");
        assert_eq!(Sort::from_key("up"), Sort::Up);
        assert_eq!(Sort::from_key("壞"), Sort::Hot);
        assert!(has_feed(&b, "HN") && !has_feed(&b, "PTT"));
    }

    #[test]
    fn 本機記住_看過最多五百() {
        let p = std::env::temp_dir().join(format!("nook-trend-prefs-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        assert_eq!(Prefs::load(&p), Prefs::default());
        let mut x = Prefs {
            pick: "site:HN".into(),
            sort: "up".into(),
            ..Default::default()
        };
        for i in 0..502 {
            x.mark_seen(&i.to_string());
        }
        x.mark_seen("5");
        merge(&mut x.outbox, change("fav_video", "abcdefghijk", None, 3));
        assert_eq!(x.seen.len(), 500);
        assert_eq!(x.seen[0], "2");
        x.save(&p).unwrap();
        assert_eq!(Prefs::load(&p), x);
        std::fs::write(&p, b"{bad").unwrap();
        assert_eq!(Prefs::load(&p), Prefs::default());
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn 三句話和重點() {
        let r: TrendRow = serde_json::from_value(json!({
            "topic": "台積電\n1.4 奈米", "feed": "PTT", "line": "PTT 爆", "body": "字".repeat(5000),
            "evidence_urls": ["https://www.ptt.cc/1", "http://x.com/2", format!("https://x/{}", "a".repeat(200))]
        }))
        .unwrap();
        let (ask, seen) = three_ask(&r);
        assert_eq!(
            ask,
            "用三句話說明「台積電 1.4 奈米」：最近發生什麼事、為什麼大家在討論。"
        );
        assert_eq!(&seen[..3], ["PTT", "PTT 爆", "https://www.ptt.cc/1"]);
        assert_eq!(seen.len(), 3 + 20);
        assert!(seen.iter().all(|s| s.chars().count() <= 100));

        let mut favs = vec![set_note("abc", " 一句話\n• 重點 ", 1)];
        assert_eq!(notes_in("\n一句話\n • 重點\n"), Some("一句話\n • 重點"));
        assert_eq!(notes_in("我現在看不到字幕"), None);
        assert!(notes_ask("甲", Some(125)).contains("只帶到 02:05"));
        assert!(!notes_ask("甲", None).contains("只帶到"));
        assert_eq!(note(&favs, "abc"), Some("一句話\n• 重點"));
        assert_eq!(note(&favs, "x"), None);
        assert!(!notes_open(&favs));
        favs.push(set_panel(&favs, "notesOpen", true, 2));
        assert!(notes_open(&favs) && panel_on(&favs, "glow"));
    }

    #[test]
    fn 來源那一排() {
        let now = iso_ms("2026-12-16T12:00:00Z").unwrap();
        let feeds = Feeds::from_value(&json!({
            "at": "2026-12-16T11:57:00Z",
            "hn": [1, 2], "reddit": [], "ptt": [1], "dcard": [1], "threads": "壞的", "digg": [1],
            "pttAt": "2026-12-15T20:00:00Z", "dcardAt": "2026-12-16T11:00:00Z",
            "redditBlockedAt": "2026-12-16T10:00:00Z",
            "errors": {"reddit": "HTTP 403", "threads": "Error: ENOENT /Users/x/chrome", "digg": null}
        }));
        let st = source_status(&json!({"source_status": {
            // 照字母排：跟桌面一起編時 serde_json 保留原順序，單獨編時照字母，兩種要一樣
            "digg": "ok", "hackernews": "ok", "polymarket": "ok", "reddit": "ok", "weird": 3,
            "x": "skipped-unconfigured", "youtube": "rate-limited"
        }}));
        let v = sources(Some(&feeds), Some(&st), now);
        let t: Vec<_> = v.iter().map(|s| (s.text.as_str(), s.level)).collect();
        assert_eq!(
            t,
            [
                ("HN 3 分前", Level::Ok),
                ("Reddit HTTP 403", Level::Bad),
                ("PTT 16 小時前", Level::Stale),
                ("Dcard 1 小時前", Level::Ok),
                ("Threads 抓不到", Level::Bad),
                ("Digg 3 分前", Level::Ok),
                ("Polymarket", Level::Ok),
                ("weird 3", Level::Bad),
                ("X 沒設定", Level::Off),
                ("YouTube 被限流", Level::Bad),
            ]
        );
        assert_eq!(v[4].why.as_deref(), Some("Error: ENOENT /Users/x/chrome"));
        assert!(v[2].why.as_deref().unwrap().contains("12 小時"));
        assert!(sources(None, None, now).is_empty());
        // 只有 trends 也畫：各首頁沒資料是淡的「—」
        let only = sources(None, Some(&st), now);
        assert_eq!(
            (only[2].text.as_str(), only[2].level),
            ("PTT —", Level::Off)
        );
        // 壞資料：不是物件也不當掉
        assert_eq!(Feeds::from_value(&json!([1])).sites["hn"].n, 0);
        assert!(source_status(&json!("x")).is_empty());
    }

    #[test]
    fn 站清單照後端給的_舊後端退回寫死的() {
        // 舊後端沒給：跟寫死的一樣
        let old = Feeds::from_value(&json!({"hn": [1]}));
        assert_eq!(old.lists, Lists::default());
        assert_eq!(lists(None), &Lists::default());
        assert_eq!(old.lists.color(Some("HN")), Some("series3"));
        assert_eq!(old.lists.color(Some("沒這站")), None);
        // 後端加了一站、改了名字和顏色；壞的那筆跳過、不認得的顏色當沒有
        let f = Feeds::from_value(&json!({
            "at": "2026-12-16T11:57:00Z", "hn": [1], "lobsters": [1, 2],
            "feeds": [
                {"id": "HN", "name": "Hacker News", "color": "series2"},
                {"id": "Lobsters", "name": "Lobsters", "color": "javascript:x"},
                {"id": "", "name": "空的"}, "壞的",
            ],
            "sources": [{"id": "hackernews", "name": "HN"}, {"id": "lobsters", "name": "Lobsters"}],
            "states": "不是陣列",
        }));
        let ids: Vec<_> = f.lists.feeds.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["HN", "Lobsters"]);
        assert_eq!(f.lists.color(Some("HN")), Some("series2"));
        assert_eq!(f.lists.color(Some("Lobsters")), None);
        assert_eq!(f.lists.states, Lists::default().states);
        assert_eq!(f.sites["lobsters"].n, 2);
        let now = iso_ms("2026-12-16T12:00:00Z").unwrap();
        let st = source_status(
            &json!({"source_status": {"hackernews": "timeout", "lobsters": "ok", "x": "ok"}}),
        );
        let v = sources(Some(&f), Some(&st), now);
        let t: Vec<_> = v.iter().map(|s| s.text.as_str()).collect();
        // last30days 的 hackernews、lobsters 併進站那格；x 不在新的來源名單就照原字
        assert_eq!(t, ["Hacker News 逾時", "Lobsters 3 分前", "x"]);
    }

    #[test]
    fn reddit_被擋只提示一次() {
        let mut f = Feeds::from_value(
            &json!({"redditBlockedAt": "2026-12-16T10:00:00Z", "errors": {"reddit": "403"}}),
        );
        assert_eq!(
            reddit_notice(&f, None).as_deref(),
            Some("Reddit 擋了家裡的 IP：403")
        );
        assert_eq!(reddit_notice(&f, Some("2026-12-16T10:00:00Z")), None);
        assert!(reddit_notice(&f, Some("2026-12-15T10:00:00Z")).is_some());
        f.errors.clear();
        assert!(reddit_notice(&f, None).unwrap().contains("過幾小時"));
        assert_eq!(reddit_notice(&Feeds::default(), None), None);
        assert_eq!(ago(0, 59_999), "剛剛");
        assert_eq!(ago(0, 59 * MIN), "59 分前");
        assert_eq!(ago(0, 25 * HOUR), "1 天前");
        assert_eq!(ago(10, 0), "剛剛");
    }

    #[test]
    fn 更新狀態那一行() {
        let now = iso_ms("2026-12-16T06:00:00Z").unwrap();
        let st = |v: serde_json::Value| serde_json::from_value::<TrendStatus>(v).unwrap();
        let line = |v| status_line(&st(v), None, now, 480);
        let s = line(json!({"started": "2026-12-16T05:57:00Z", "finished": null, "ok": null}));
        assert_eq!(s.text, "更新中…（3 分開始，通常幾分鐘）");
        assert!(s.running && !s.red);
        let s = line(
            json!({"started": "2026-12-16T05:55:00Z", "finished": "2026-12-16T05:58:00Z", "ok": true}),
        );
        assert_eq!(s.text, "更新於 2 分前・下次約 14:05");
        assert!(!s.running && !s.red);
        let s = line(
            json!({"started": "2026-12-16T05:00:00Z", "finished": "2026-12-16T05:03:00Z", "ok": true}),
        );
        assert_eq!(s.text, "更新於 57 分前", "下次已經過了就不寫");
        let s = line(
            json!({"started": "2026-12-16T05:55:00Z", "finished": "2026-12-16T05:58:00Z", "ok": false, "error": "last30days 逾時"}),
        );
        assert_eq!(
            (s.text.as_str(), s.red),
            ("更新失敗：last30days 逾時", true)
        );
        assert_eq!(line(json!({"ok": false})).text, "更新失敗：上次沒抓成功");
        // 只搜主題（part）：整輪照舊寫完了，part 沒 finished 就是更新中，時間用 part 的
        let s = line(
            json!({"started": "2026-12-16T05:00:00Z", "finished": "2026-12-16T05:03:00Z", "ok": true,
            "part": {"what": "topics", "started": "2026-12-16T05:58:00Z", "finished": null}}),
        );
        assert!(s.running && !s.red);
        assert!(s.text.starts_with("更新中…（2 分"), "{}", s.text);
        let s = line(
            json!({"started": "2026-12-16T05:00:00Z", "finished": "2026-12-16T05:03:00Z", "ok": true,
            "part": {"what": "videos", "started": "2026-12-16T05:58:00Z", "finished": "2026-12-16T05:59:00Z"}}),
        );
        assert!(!s.running);
        // part 超過 20 分鐘沒寫 finished：被砍了，不算
        let s = line(
            json!({"started": "2026-12-16T05:00:00Z", "finished": "2026-12-16T05:03:00Z", "ok": true,
            "part": {"what": "topics", "started": "2026-12-16T05:30:00Z"}}),
        );
        assert!(!s.running);
        // 中途被砍（超過 30 分鐘沒寫 finished）：不算更新中，用清單的時間
        let s = status_line(
            &st(json!({"started": "2026-12-16T04:00:00Z"})),
            iso_ms("2026-12-16T03:50:00Z"),
            now,
            480,
        );
        assert_eq!((s.text.as_str(), s.running), ("更新於 2 小時前", false));
        assert_eq!(line(json!({})).text, "還沒有資料：排程還沒跑過");
        assert_eq!(hhmm(iso_ms("2026-12-16T16:30:00Z").unwrap(), 480), "00:30");
    }

    #[test]
    fn 我的主題的狀態() {
        let t: TrendTopics = serde_json::from_value(json!({
            "queries": ["台積電", "Rust"],
            "done": {"hn 台積電": "2026-12-16T00:00:00Z"},
            "errors": {"reddit": "被擋了：6 小時後再試一次", "ptt Rust": "HTTP 500", "dcard Rust": null}
        }))
        .unwrap();
        let texts = |v: Vec<(String, bool)>| v.into_iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(
            topic_notes("台積電", Some(0), Some(&t), true),
            [
                ("還沒有結果：下一輪搜（約一小時一次）".to_owned(), false),
                ("Reddit：被擋了：6 小時後再試一次".to_owned(), true)
            ]
        );
        let v = texts(topic_notes("Rust", Some(0), Some(&t), true));
        assert!(v[0].starts_with("正在搜 HN、PTT、Reddit、Dcard…"));
        assert_eq!(
            &v[1..],
            ["PTT：HTTP 500", "Reddit：被擋了：6 小時後再試一次"]
        );
        assert_eq!(
            topic_notes("Rust", Some(3), Some(&t), true).len(),
            2,
            "有結果就不寫還沒有"
        );
        assert_eq!(
            texts(topic_notes("x", Some(0), None, false)),
            ["主題資料尚未載入"]
        );
        assert!(topic_notes("x", Some(1), None, false).is_empty());
        assert_eq!(
            texts(topic_notes("Rust", None, Some(&t), true)),
            [
                "主題資料尚未載入",
                "PTT：HTTP 500",
                "Reddit：被擋了：6 小時後再試一次"
            ]
        );
        assert_eq!(
            texts(topic_notes(
                "x",
                Some(0),
                Some(&TrendTopics::default()),
                false
            )),
            ["還沒有結果：下一輪搜（約一小時一次）"]
        );
        let mut l = TrendList::default();
        l.topics.insert("AI".into(), vec![]);
        l.topics.insert("Rust".into(), vec![]);
        assert_eq!(my_topics(&l, Some(&t), None), ["台積電", "Rust", "AI"]);
        assert_eq!(my_topics(&l, None, None), ["AI", "Rust"]);
        // 同步拿到了：照同步的（加的順序），快照的不算
        let favs = [
            change("hot_topic", "晚加的", Some(json!({})), 9),
            change("hot_topic", "先加的", Some(json!({})), 1),
            change("hot_topic", "拿掉的", None, 5),
            change("video_topic", "影片的", Some(json!({})), 2),
        ];
        assert_eq!(my_topics(&l, Some(&t), Some(&favs)), ["先加的", "晚加的"]);
        assert!(my_topics(&l, Some(&t), Some(&[])).is_empty());
    }

    #[test]
    fn 沒看過的數量和新報告() {
        let rows: Vec<TrendRow> = ["a", "b", "c"]
            .iter()
            .map(|t| TrendRow {
                topic: t.to_string(),
                ..Default::default()
            })
            .collect();
        let mut p = Prefs::default();
        assert_eq!(unseen(&rows, &p.seen), 3);
        p.mark_seen("b");
        assert_eq!(unseen(&rows, &p.seen), 2);
        p.mark_all(&rows);
        assert_eq!((unseen(&rows, &p.seen), p.seen.len()), (0, 3));
        let rep = |name: &str, topic: &str| TrendReport {
            name: name.into(),
            topic: topic.into(),
            at: None,
        };
        let reports = vec![rep("1.html", "台積電"), rep("2.html", "")];
        assert!(new_reports(&reports, None).is_empty(), "還沒記過不提示");
        p.saw_reports(&reports[1..]);
        let n = new_reports(&reports, p.reports.as_deref());
        assert_eq!(
            n.iter().map(|r| report_title(r)).collect::<Vec<_>>(),
            ["台積電"]
        );
        assert_eq!(report_title(&reports[1]), "2.html");
        p.saw_reports(&reports);
        assert!(new_reports(&reports, p.reports.as_deref()).is_empty());
    }

    #[test]
    fn 影片的數字和時間() {
        assert_eq!(views_of("觀看次數：24,442,452次"), 24_442_452.0);
        assert_eq!(views_of("18萬次"), 180_000.0);
        assert_eq!(views_of("2.3億").round(), 230_000_000.0);
        assert_eq!(views_of("1.2M views").round(), 1_200_000.0);
        assert_eq!(views_of(""), 0.0);
        assert_eq!(views_of("沒有觀看"), 0.0);
        assert_eq!(ago_ms("3 天前"), 3 * 24 * HOUR);
        assert_eq!(ago_ms("1 hour ago"), HOUR);
        assert_eq!(ago_ms("Streamed 2 years ago"), 2 * 365 * 24 * HOUR);
        assert_eq!(ago_ms("4 個月前"), 4 * 30 * 24 * HOUR);
        assert_eq!(ago_ms("第 2 集 5分鐘前"), 5 * MIN);
        assert_eq!(ago_ms(""), 0);
        assert!(video_id_ok("abc_DEF-123") && !video_id_ok("abc/DEF-123") && !video_id_ok("短"));
        assert_eq!(
            watch_url("abc_DEF-123", Some(5.0)).as_deref(),
            Some("https://www.youtube.com/watch?v=abc_DEF-123")
        );
        assert_eq!(
            watch_url("abc_DEF-123", Some(65.9)).as_deref(),
            Some("https://www.youtube.com/watch?v=abc_DEF-123&t=65s")
        );
        assert_eq!(watch_url("../x", Some(65.0)), None);
        assert_eq!(thumb_url("../x"), None);
        assert_eq!(resume_text(65.9).as_deref(), Some("▶ 上次看到 1:05"));
        assert_eq!(resume_text(5.0), None);
    }

    #[test]
    fn 影片清單_藏_排_狀態() {
        let v: TrendVideos = serde_json::from_value(json!({
            "queries": ["tzuyu", "貓"],
            "done": {"rel tzuyu": "2026-12-16T00:00:00Z"},
            "errors": {"tzuyu": "HTTP 429", "": "被 YouTube 擋了：3 小時後再試一次"},
            "items": [
                {"id": "aaaaaaaaaaa", "title": "Tzuyu OWNDAYS ad", "query": "tzuyu", "views": "10萬", "lists": {"rel": 1, "views": 1}},
                {"id": "bbbbbbbbbbb", "title": "Tzuyu fancam", "query": "tzuyu", "views": "200萬",
                 "published": "2 天前", "found": "2026-12-16T00:00:00Z", "lists": {"rel": 0, "views": 0, "new": 5}},
                {"id": "ccccccccccc", "title": "TZUYU vlog", "query": "tzuyu", "views": "3萬",
                 "published": "1 小時前", "found": "2026-12-16T00:00:00Z", "lists": {"rel": 2, "new": 9}},
                {"id": "ddddddddddd", "title": "舊主題", "query": "拿掉了", "lists": {"rel": 0}}
            ],
            "suggest": [{"q": "Tzuyu", "why": "主題"}, {"q": "owndays", "why": "不想看"}, {"q": "子瑜 直拍", "why": "頻道"}]
        }))
        .unwrap();
        let favs: Vec<SyncItem> = serde_json::from_value(json!([
            {"kind": "muted_topic", "key": "tzuyu OWNDAYS"},
            {"kind": "muted_topic", "key": "刪掉的", "deleted": true},
            {"kind": "progress", "key": "bbbbbbbbbbb", "data": {"t": 75}},
            {"kind": "fav_video", "key": "zzzzzzzzzzz"}
        ]))
        .unwrap();
        let m = muted(&favs);
        assert_eq!(m, ["tzuyu owndays"]);
        let ids = |xs: &[&TrendVideo]| xs.iter().map(|x| x.id[..1].to_owned()).collect::<Vec<_>>();
        let q = video_topics(&v, None);
        let shown = shown_videos(&v, &q, &m, &starred(&favs));
        assert_eq!(ids(&shown), ["b", "c"], "OWNDAYS 的藏起來、拿掉的主題不畫");
        assert_eq!(
            ids(&shown_videos(&v, &q, &m, &["aaaaaaaaaaa".into()])),
            ["a", "b", "c"],
            "收藏的不藏"
        );
        let all = shown_videos(&v, &q, &[], &[]);
        assert_eq!(ids(&video_order(&all, VSort::Rel)), ["b", "a", "c"]);
        assert_eq!(ids(&video_order(&all, VSort::Views)), ["b", "a"]);
        assert_eq!(
            ids(&video_order(&all, VSort::New)),
            ["c", "b"],
            "1 小時前上傳的比 2 天前新"
        );
        assert_eq!(VSort::from_key("views"), VSort::Views);
        assert_eq!(VSort::from_key(""), VSort::Rel);
        let p = progress(&favs);
        assert_eq!(
            video_found(shown[0], p.get("bbbbbbbbbbb").copied(), 480),
            "12/16 08:00 找到 · ▶ 上次看到 1:15"
        );
        assert_eq!(video_meta(shown[0]), "2 天前 · 200萬");
        assert_eq!(
            video_notes("tzuyu", 3, 0, Some(&v), false),
            [
                ("這份清單還沒有影片".to_owned(), false),
                ("HTTP 429".to_owned(), true)
            ]
        );
        for running in [false, true] {
            assert_eq!(
                video_notes("貓", 0, 0, None, running),
                [("影片資料尚未載入".to_owned(), false)]
            );
        }
        assert!(video_notes("tzuyu", 0, 0, Some(&v), true)[0]
            .0
            .starts_with("搜過了"));
        assert_eq!(
            video_notes("貓", 0, 0, Some(&v), true)[0].0,
            "正在搜 YouTube…（三份清單，約半分鐘）"
        );
        assert_eq!(
            video_notes("貓", 0, 0, Some(&v), false)[0].0,
            "還沒搜：下一輪會搜"
        );
        assert_eq!(
            video_error(&v).as_deref(),
            Some("被 YouTube 擋了：3 小時後再試一次")
        );
        let s: Vec<_> = suggestions(&v, &q, &["owndays".into()])
            .iter()
            .map(|s| s.q.as_str())
            .collect();
        assert_eq!(s, ["子瑜 直拍"]);
    }

    #[test]
    fn 同步_併進來_新的蓋舊的_刪掉的不算() {
        let mut v = vec![change("muted_topic", "a", Some(json!({})), 5)];
        merge(&mut v, change("muted_topic", "a", None, 4));
        assert!(!v[0].deleted, "比較舊的不蓋");
        merge(&mut v, change("muted_topic", "a", None, 5));
        assert!(
            v[0].deleted && v[0].data == json!({}),
            "一樣新的蓋（同面板）"
        );
        merge(&mut v, change("video_topic", "a", Some(json!({})), 1));
        assert_eq!(v.len(), 2, "不同 kind 是不同筆");
        assert!(muted(&v).is_empty());
        assert_eq!(keys_of(&v, "video_topic"), ["a"]);
    }

    #[test]
    fn 加減主題和不想看的詞() {
        let favs = [change("video_topic", "TWICE 子瑜", Some(json!({})), 1)];
        assert_eq!(
            set_word(&favs, "video_topic", "  twice   子瑜 ", true, 2),
            None,
            "不分大小寫、空白併起來，已經有就不加"
        );
        let add = set_word(&favs, "video_topic", " 貓  咪 ", true, 2).unwrap();
        assert_eq!((add.key.as_str(), add.deleted, add.at), ("貓 咪", false, 2));
        let drop = set_word(&favs, "video_topic", "twice 子瑜", false, 3).unwrap();
        assert_eq!(
            (drop.key.as_str(), drop.deleted),
            ("TWICE 子瑜", true),
            "拿掉用原本的寫法"
        );
        // 快照裡有、同步沒有的也送刪除（後端記一筆刪掉，無害）
        assert!(
            set_word(&favs, "hot_topic", "Rust", false, 3)
                .unwrap()
                .deleted
        );
        assert_eq!(set_word(&favs, "muted_topic", "   ", true, 3), None);
        let long = set_word(&[], "muted_topic", &"字".repeat(300), true, 3).unwrap();
        assert_eq!(long.key.chars().count(), 200);
        assert_eq!(
            video_topics(&TrendVideos::default(), Some(&favs)),
            ["TWICE 子瑜"]
        );
    }

    #[test]
    fn 收藏熱門卡_照收藏時在哪分組() {
        let mut r = row("PTT");
        r.topic = "[問卦] 台積電".into();
        r.cat = Some("財經".into());
        r.q = Some(json!("台積電"));
        let it = star_card(&[], &r, 1_797_298_200_000);
        assert_eq!((it.kind.as_str(), it.deleted), ("fav_card", false));
        assert_eq!(it.data["under"], "台積電", "我的主題搜到的放在主題下");
        assert_eq!(it.data["starred"], "2026-12-15T01:30:00Z");
        assert_eq!(it.data["topic"], "[問卦] 台積電");
        let favs = vec![it];
        assert!(is_starred_card(&favs, &r.topic));
        let off = star_card(&favs, &r, 9);
        assert!(off.deleted && off.data == json!({}), "再按一次是取消");
        // 分組：先照給的順序（我的主題、分類），再其他的；每組新收藏的在前；趣聞改叫生活
        let mut a = row("HN");
        a.topic = "a".into();
        a.cat = Some("AI".into());
        let mut b = a.clone();
        b.topic = "b".into();
        let mut c = row("HN");
        c.topic = "c".into();
        let mut d = row("Dcard");
        d.topic = "d".into();
        d.cat = Some("趣聞".into());
        let mut favs = vec![
            star_card(&[], &a, 1_000),
            star_card(&[], &b, 2_000),
            star_card(&[], &c, 3_000),
            star_card(&[], &d, 4_000),
        ];
        favs.push(SyncItem {
            kind: "fav_card".into(),
            key: "壞的".into(),
            data: json!({"under": "AI"}),
            ..Default::default()
        });
        let g = starred_cards(&favs, &["台積電".into(), "AI".into()]);
        let names: Vec<_> = g
            .iter()
            .map(|(u, xs)| {
                (
                    u.as_str(),
                    xs.iter().map(|x| x.topic.as_str()).collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("AI", vec!["b", "a"]),
                ("生活", vec!["d"]),
                ("其他", vec!["c"])
            ],
            "沒有 topic 的那筆跳過"
        );
        assert_eq!(star_group_title(""), "收藏 · 其他");
    }

    #[test]
    fn 收藏熱門卡_太大先拿掉內文() {
        let mut r = row("Reddit");
        r.topic = "長".repeat(250);
        r.body = Some("字".repeat(2000));
        let mut also = row("PTT");
        also.body = Some("字".repeat(2000));
        r.also = vec![also; 6];
        let it = star_card(&[], &r, 1);
        assert_eq!(it.key.chars().count(), 200, "key 切到 200 字");
        assert!(it.data.to_string().len() <= MAX_DATA);
        assert_eq!(it.data["body"], json!(null));
        assert_eq!(
            it.data["also"].as_array().map(Vec::len),
            Some(6),
            "跨站的還在"
        );
        assert!(is_starred_card(&[it], &r.topic));
        r.also = vec![row("HN"); 400];
        assert_eq!(
            star_card(&[], &r, 1).data["also"],
            json!([]),
            "還太大就拿掉跨站的"
        );
    }

    #[test]
    fn 收藏影片_照主題分組() {
        let x: TrendVideo = serde_json::from_value(json!({
            "id": "aaaaaaaaaaa", "title": "T", "query": "貓", "lists": {"rel": 1}
        }))
        .unwrap();
        let it = star_video(&[], &x, 1_000);
        assert_eq!(
            (it.key.as_str(), it.data["title"].as_str()),
            ("aaaaaaaaaaa", Some("T"))
        );
        assert!(star_video(std::slice::from_ref(&it), &x, 2_000).deleted);
        let mut y = x.clone();
        y.id = "bbbbbbbbbbb".into();
        y.query = Some("拿掉的主題".into());
        let favs = [it, star_video(&[], &y, 2_000)];
        assert_eq!(starred(&favs).len(), 2);
        let g = starred_videos(&favs, &["狗".into(), "貓".into()]);
        let names: Vec<_> = g
            .iter()
            .map(|(q, xs)| (q.as_str(), xs[0].id.as_str()))
            .collect();
        assert_eq!(
            names,
            [("貓", "aaaaaaaaaaa"), ("拿掉的主題", "bbbbbbbbbbb")]
        );
        assert_eq!(g[0].1[0].lists.rel, Some(1.0));
    }

    #[test]
    fn yt_embed_url_and_frames() {
        assert_eq!(
            embed_url("abc_DEF-123", 65, true, YT_APP_ORIGIN).as_deref(),
            Some("https://www.youtube-nocookie.com/embed/abc_DEF-123?enablejsapi=1&autoplay=1&rel=0&start=65&playsinline=1&origin=https://org.quarktech.nook")
        );
        assert!(embed_url("abc_DEF-123", -3, true, YT_APP_ORIGIN)
            .unwrap()
            .contains("&start=0&"));
        assert!(embed_url("abc_DEF-123", 99_999_999, true, YT_APP_ORIGIN)
            .unwrap()
            .contains("&start=86400&"));
        for bad in ["", "abc", "abc_DEF-12\"", "../../x/abcd", "abc_DEF-123?"] {
            assert_eq!(embed_url(bad, 0, true, YT_APP_ORIGIN), None, "{bad}");
        }
        // App 掛的 https 來源：頁面自己不准任何腳本、樣式（yt.js 是注入的），不能放寬成 *
        assert!(
            YT_CSP_APP.contains("script-src 'none'") && YT_CSP_APP.contains("style-src 'none'")
        );
        assert!(!YT_CSP_APP.contains('*') && !YT_CSP_APP.contains("unsafe"));
        assert_eq!(YT_APP_ORIGIN, "https://org.quarktech.nook");
        assert_eq!(
            (start_at(None), start_at(Some(4.9)), start_at(Some(65.9))),
            (0, 0, 65)
        );
        // 子框架：只准 nocookie 的 /embed/<合法 id>
        for ok in [
            "https://www.youtube-nocookie.com/embed/abc_DEF-123",
            "https://www.youtube-nocookie.com/embed/abc_DEF-123?enablejsapi=1&start=0",
            "https://www.youtube-nocookie.com/embed/abc_DEF-123#x",
        ] {
            assert!(embed_allowed(ok), "{ok}");
        }
        for bad in [
            "https://www.youtube.com/embed/abc_DEF-123",
            "https://www.youtube-nocookie.com.evil.com/embed/abc_DEF-123",
            "https://www.youtube-nocookie.com/watch?v=abc_DEF-123",
            "https://www.youtube-nocookie.com/embed/abc_DEF-123/x",
            "https://www.youtube-nocookie.com/embed/",
            "https://www.youtube-nocookie.com/EMBED/abc_DEF-123",
            "http://www.youtube-nocookie.com/embed/abc_DEF-123",
            "https://accounts.google.com/",
            "about:blank",
            "nook://app/yt.html",
        ] {
            assert!(!embed_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn yt_messages_whitelisted() {
        assert_eq!(
            parse_yt_msg(r#"{"kind":"yt-progress","id":"abc_DEF-123","t":65,"paused":false}"#),
            Some(YtMsg::Progress {
                id: "abc_DEF-123".into(),
                t: 65,
                paused: false
            })
        );
        assert_eq!(
            parse_yt_msg(r#"{"kind":"yt-error","code":150}"#),
            Some(YtMsg::Error(150))
        );
        assert_eq!(parse_yt_msg(r#"{"kind":"yt-ready"}"#), Some(YtMsg::Ready));
        assert_eq!(
            parse_yt_msg(r#"{"kind":"yt-ended","id":"abc_DEF-123"}"#),
            Some(YtMsg::Ended("abc_DEF-123".into()))
        );
        assert_eq!(parse_yt_msg(r#"{"kind":"yt-ended","id":"../x"}"#), None);
        assert_eq!(
            parse_yt_msg(r#"{"kind":"yt-card","on":false}"#),
            Some(YtMsg::Card(false))
        );
        for bad in [
            r#"{"kind":"yt-progress","id":"abc_DEF-123","t":65}"#,
            r#"{"kind":"yt-progress","id":"abc_DEF-123","t":65.5,"paused":false}"#,
            r#"{"kind":"yt-progress","id":"abc_DEF-123","t":-1,"paused":false}"#,
            r#"{"kind":"yt-progress","id":"abc_DEF-123","t":86401,"paused":false}"#,
            r#"{"kind":"yt-progress","id":"../x","t":1,"paused":false}"#,
            r#"{"kind":"yt-progress","id":"abc_DEF-123","t":1,"paused":"no"}"#,
            r#"{"kind":"yt-progress","id":"abc_DEF-123","t":1,"paused":false,"url":"https://x"}"#,
            r#"{"kind":"yt-error","code":70000}"#,
            r#"{"kind":"yt-error","code":150,"x":1}"#,
            r#"{"kind":"yt-ready","x":1}"#,
            r#"{"kind":"yt-card","on":1}"#,
            r#"{"kind":"yt-card","on":true,"x":1}"#,
            r#"{"kind":"yt-card"}"#,
            r#"{"kind":"progress","id":"abc_DEF-123","t":1,"paused":false}"#,
            r#"["yt-error",150]"#,
            "nope",
        ] {
            assert_eq!(parse_yt_msg(bad), None, "{bad}");
        }
        assert!(yt_not_embeddable(101) && yt_not_embeddable(150) && !yt_not_embeddable(152));
    }

    #[test]
    fn player_settings_and_plays() {
        // 沒記過、空字串（面板沒按過時存的）都是開
        let mut favs = vec![change(
            "settings",
            "panel",
            Some(json!({"glow": "", "notesOpen": "1"})),
            1,
        )];
        assert!(panel_on(&favs, "glow") && panel_on(&favs, "card") && panel_on(&[], "glow"));
        let it = set_panel(&favs, "glow", false, 2);
        assert_eq!(it.data, json!({"glow": "0", "notesOpen": "1"}));
        merge(&mut favs, it);
        assert!(!panel_on(&favs, "glow") && panel_on(&favs, "card"));

        let x = TrendVideo {
            id: "abc_DEF-123".into(),
            title: Some("貓".into()),
            ..Default::default()
        };
        let new = play_changes(&favs, &x, 1_797_485_000_000);
        assert_eq!(new.len(), 1);
        assert!(new[0].key.ends_with(" abc_DEF-123") && new[0].key.starts_with("2026-12-"));
        assert_eq!(new[0].data["title"], "貓");
        // 滿 300：最舊的那筆刪掉
        for i in 0..300 {
            favs.push(change("history", &format!("h{i}"), Some(json!({})), 10 + i));
        }
        let new = play_changes(&favs, &x, 1_797_485_000_000);
        assert_eq!(new.len(), 2);
        assert!(new[1].deleted && new[1].key == "h0");
    }

    #[test]
    fn yt_save_throttles() {
        let mut s = YtSave::new(60, 0);
        // 30 秒內不寫，暫停就寫
        assert_eq!(s.feed(70, false, 10_000), None);
        assert_eq!(s.feed(80, true, 20_000), Some(80));
        // 差不到 5 秒：暫停也不寫
        assert_eq!(s.feed(83, true, 25_000), None);
        // 過了 30 秒（從上次寫算）才寫
        assert_eq!(s.feed(100, false, 49_000), None);
        assert_eq!(s.feed(110, false, 50_000), Some(110));
        // 關掉：最後回報的還沒寫就寫，寫過就不再寫
        assert_eq!(s.feed(120, false, 60_000), None);
        assert_eq!(s.close(61_000), Some(120));
        assert_eq!(s.close(62_000), None);
        // 往回拉也算差
        assert_eq!(s.feed(10, true, 63_000), Some(10));
        // 一打開就關：跟開頁的位置一樣，不寫
        assert_eq!(YtSave::new(60, 0).close(1_000), None);
        // 同一支影片在待送清單併成一筆，新的蓋舊的
        let mut out = Vec::new();
        merge(&mut out, progress_change("abc_DEF-123", 80, 1));
        merge(&mut out, progress_change("abc_DEF-123", 110, 2));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].data, json!({"t": 110}));
        assert_eq!(progress(&out)["abc_DEF-123"], 110.0);
    }

    #[test]
    fn deep_dive_states() {
        assert_eq!(ask_topic(" a\nb\u{200b}c ").as_deref(), Some("a bc"));
        assert_eq!(ask_topic("\u{feff} \t"), None);
        assert_eq!(ask_topic(&"字".repeat(120)).unwrap().chars().count(), 100);
        let now = 1_800_000_000_000;
        let st = |v: serde_json::Value| -> TrendStatus {
            serde_json::from_value(serde_json::json!({ "report": v })).unwrap()
        };
        assert_eq!(report_run(None, None, now), None);
        // 按的時候上一題已經查好：status 還是上一題就是在等
        let old = st(serde_json::json!({ "topic": "舊", "at": now - 999, "state": "done" }));
        assert_eq!(report_run(None, Some(&old), now), None);
        let a = Asked::new("新".into(), Some(&old), now);
        let run = |s: &TrendStatus, now| report_run(Some(&a), Some(s), now);
        assert_eq!(run(&old, now), Some(("新".into(), ReportRun::Waiting)));
        let late = now + 16 * MIN;
        assert_eq!(run(&old, late), Some(("新".into(), ReportRun::Slow)));
        // 換成新的一題
        let new = |state: &str, e: &str| {
            st(
                serde_json::json!({ "topic": "新", "at": now + 5, "started": now + 9, "state": state, "error": e }),
            )
        };
        assert_eq!(
            run(&new("running", ""), now + MIN),
            Some(("新".into(), ReportRun::Running))
        );
        assert!(run(&new("running", ""), now + 30 * MIN).unwrap().1.busy());
        assert!(!run(&new("running", ""), now + 40 * MIN).unwrap().1.busy());
        // 後端排隊中：15 分鐘內在等，過了算慢
        assert_eq!(
            run(&new("queued", ""), now + MIN),
            Some(("新".into(), ReportRun::Waiting))
        );
        assert_eq!(
            run(&new("queued", ""), now + 16 * MIN),
            Some(("新".into(), ReportRun::Slow))
        );
        assert!(report_error(&ApiError::Http(429)).contains("10 分鐘"));
        assert_eq!(run(&new("done", ""), now + MIN), None);
        assert_eq!(
            run(&new("fail", "只有 Mac 能查"), now + MIN),
            Some(("新".into(), ReportRun::Failed("只有 Mac 能查".into())))
        );
    }

    #[test]
    fn 收藏連續播_繞回頭也跳過不能播的() {
        let ids: Vec<String> = ["a", "b", "c"].map(String::from).into();
        let none: Vec<String> = Vec::new();
        assert_eq!(next_in(&ids, 0, 1, &none), Some(1));
        assert_eq!(next_in(&ids, 2, 1, &none), Some(0));
        assert_eq!(next_in(&ids, 0, -1, &none), Some(2));
        assert_eq!(next_in(&ids, 0, 1, &["b".into()]), Some(2));
        assert_eq!(next_in(&ids, 0, 1, &["b".into(), "c".into()]), None);
        assert_eq!(next_in(&ids[..1], 0, 1, &none), None);
        assert_eq!(next_in(&[], 0, 1, &none), None);
    }

    #[test]
    fn starred_videos_follow_the_sort() {
        let v = |id: &str, views: &str| -> TrendVideo {
            serde_json::from_value(serde_json::json!({ "id": id, "title": id, "views": views }))
                .unwrap()
        };
        let mut xs = vec![v("a", "1萬"), v("b", ""), v("c", "20萬")];
        let ids = |xs: &[TrendVideo]| xs.iter().map(|x| x.id.clone()).collect::<Vec<_>>();
        sort_starred(&mut xs, VSort::Rel);
        assert_eq!(ids(&xs), ["a", "b", "c"]);
        sort_starred(&mut xs, VSort::Views);
        assert_eq!(ids(&xs), ["c", "a", "b"]);
    }
}
