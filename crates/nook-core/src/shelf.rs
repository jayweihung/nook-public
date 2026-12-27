//! 書架的找書：搜尋、分類、排序、繼續閱讀。桌面和 Android 共用，照網頁 /engine/books 的做法（網頁也是在前端篩和排）。
//! 圖書館分頁的搜尋、篩選和排序在後端（[`crate::api::Client::library_books`]），這裡只接頁和照分類分組（同網頁 LibraryTab）。

use crate::api::{Book, Domain, Domains, LibraryBook, LibraryPage, Named};
use crate::media;

/// 難度、類型的字和網頁 DomainFilter 一樣，照這個順序排
pub const LEVELS: [(&str, &str); 4] = [
    ("beginner", "入門"),
    ("intermediate", "中階"),
    ("advanced", "進階"),
    ("expert", "專家"),
];
pub const NATURES: [(&str, &str); 5] = [
    ("theory", "理論"),
    ("practical", "實務"),
    ("mindset", "思維"),
    ("reference", "參考"),
    ("biography", "傳記"),
];

/// 圖書館的排序（後端的 sort 值、網頁的字），第一個是預設
pub const LIBRARY_SORTS: [(&str, &str); 3] = [
    ("discovered_at", "最近發現"),
    ("relevance", "相關度"),
    ("title", "書名 A-Z"),
];

/// 後端給的選單；沒給（舊後端）、給空的用寫死的那份。代號空的那筆不要
fn or_default<'a>(
    got: &'a [Named],
    old: &[(&'static str, &'static str)],
) -> Vec<(&'a str, &'a str)> {
    let got: Vec<_> = got
        .iter()
        .filter(|n| !n.id.is_empty() && !n.name.is_empty())
        .map(|n| (n.id.as_str(), n.name.as_str()))
        .collect();
    if got.is_empty() {
        old.to_vec()
    } else {
        got
    }
}

impl Domains {
    /// 難度選單（後端 /knowledge/domains 的 levels，沒給用 [`LEVELS`]）
    pub fn levels(&self) -> Vec<(&str, &str)> {
        or_default(&self.levels, &LEVELS)
    }

    /// 類型選單（沒給用 [`NATURES`]）
    pub fn natures(&self) -> Vec<(&str, &str)> {
        or_default(&self.natures, &NATURES)
    }

    /// 圖書館排序（`/library/books?sort=` 的值），第一個是預設；沒給用 [`LIBRARY_SORTS`]
    pub fn sorts(&self) -> Vec<(&str, &str)> {
        or_default(&self.sorts, &LIBRARY_SORTS)
    }
}

/// 圖書館排序：分類還沒拿到時用寫死的
pub fn library_sorts(d: Option<&Domains>) -> Vec<(&str, &str)> {
    d.map_or_else(|| LIBRARY_SORTS.to_vec(), Domains::sorts)
}

/// 書架的篩選（照網頁 DocumentManagementPage）：選了子領域只看那個；只選大領域時，掛在它或它底下的都算
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub domain: Option<i64>,
    pub sub: Option<i64>,
    pub level: Option<String>,
    pub nature: Option<String>,
    /// 讀到哪（只有書架有，圖書館不看）
    pub read: Option<Read>,
}

/// 這本讀到哪
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    Reading,
    Done,
    Unread,
}

/// 「讀到哪」篩選：代號（Android 經 JNI 傳的）、畫面的字；照這個順序放
pub const READS: [(&str, Read, &str); 3] = [
    ("reading", Read::Reading, "讀到一半"),
    ("done", Read::Done, "讀完"),
    ("unread", Read::Unread, "沒讀過"),
];

pub fn read_state(b: &Book) -> Read {
    match percent(b) {
        _ if finished(b) => Read::Done,
        Some(p) if p > 0. => Read::Reading,
        _ => Read::Unread,
    }
}

/// [`READS`] 每一樣有幾本；一本都沒讀過時是空的（不用篩）
pub fn read_counts(books: &[Book]) -> Vec<(&'static str, Read, &'static str, usize)> {
    let v: Vec<_> = READS
        .iter()
        .map(|&(k, r, label)| {
            let n = books.iter().filter(|b| read_state(b) == r).count();
            (k, r, label, n)
        })
        .collect();
    if v.iter().all(|x| x.1 == Read::Unread || x.3 == 0) {
        return Vec::new();
    }
    v
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        *self == Filter::default()
    }

    fn keeps(&self, b: &Book) -> bool {
        let domain_ok = match (self.sub, self.domain) {
            (Some(s), _) => b.domains.iter().any(|d| d.id == s),
            (None, Some(p)) => b
                .domains
                .iter()
                .any(|d| d.id == p || d.parent_id == Some(p)),
            (None, None) => true,
        };
        domain_ok
            && self.read.is_none_or(|r| read_state(b) == r)
            && self
                .level
                .as_ref()
                .is_none_or(|l| b.level.as_ref() == Some(l))
            && self
                .nature
                .as_ref()
                .is_none_or(|n| b.nature.as_ref() == Some(n))
    }
}

/// 書架怎麼排（同網頁，多一個最近讀）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    /// 最近讀的在前，沒讀過的照上傳排在後面
    #[default]
    Recent,
    /// 最近上傳的在前
    Uploaded,
    /// 最早上傳的在前
    Oldest,
    /// 最近建索引的在前，沒建過的在最後
    Indexed,
    /// 書名
    Title,
}

/// 書架的排序鈕：代號（Android 經 JNI 傳的）、排法、畫面的字；照這個順序放
pub const SORTS: [(&str, Sort, &str); 5] = [
    ("recent", Sort::Recent, "最近讀"),
    ("up", Sort::Uploaded, "最近上傳"),
    ("oldest", Sort::Oldest, "最早上傳"),
    ("indexed", Sort::Indexed, "最近索引"),
    ("title", Sort::Title, "書名"),
];

/// 讀到幾 %（0–100）；沒讀過是 None
pub fn percent(b: &Book) -> Option<f64> {
    b.progress
        .as_ref()
        .and_then(|p| p.percentage)
        .map(|p| p.clamp(0., 100.))
}

/// 讀完（網頁：≥ 99.5% 算讀完）
pub fn finished(b: &Book) -> bool {
    percent(b).is_some_and(|p| p >= 99.5)
}

/// 封面上的 wiki 徽章（同影音、網頁 WikiBadge）；沒排過的不畫。
/// 書名下面已經有 [`wiki_step`] 那句的也不畫：同一件事不寫兩次，也不蓋住封面的書名
pub fn wiki_badge(b: &Book) -> Option<String> {
    if wiki_step(b).is_some() {
        return None;
    }
    media::wiki_label(b.wiki_status.as_deref(), b.wiki_progress.as_ref())
}

/// 排隊、整理中做到哪那句（同影音）
pub fn wiki_step(b: &Book) -> Option<String> {
    media::step_line(b.wiki_status.as_deref(), b.wiki_progress.as_ref())
}

/// 這本派給哪一科整理那句（同 Wiki 來源的「照名冊派給科技：…」）；沒派過是 None
pub fn wiki_routed(b: &Book) -> Option<String> {
    Some(b.wiki_routed.as_ref()?.line(&[]))
}

/// 整理好了、點徽章要開的 wiki 頁
pub fn wiki_page(b: &Book) -> Option<&str> {
    media::wiki_page(b.wiki_status.as_deref(), b.wiki_slug.as_deref())
}

/// 還沒排進 Wiki、或上次整理失敗的書才有「整理到 Wiki」（同影片的 [`crate::media::Asset::can_ingest`]）
pub fn can_ingest(b: &Book) -> bool {
    media::can_queue(b.wiki_status.as_deref())
}

/// 有書在排隊或整理中：書單要自己重拿（隔 [`media::WIKI_POLL_MS`]），徽章才會動
pub fn wiki_busy(books: &[Book]) -> bool {
    books
        .iter()
        .any(|b| media::wiki_running(b.wiki_status.as_deref()))
}

fn read_at(b: &Book) -> Option<&str> {
    b.progress.as_ref().and_then(|p| p.updated_at.as_deref())
}

/// 篩完、排好的書：書名、檔名或作者含 query（不分大小寫）、篩選對得上
pub fn pick<'a>(books: &'a [Book], query: &str, f: &Filter, sort: Sort) -> Vec<&'a Book> {
    let q = query.trim().to_lowercase();
    let mut out: Vec<&Book> = books
        .iter()
        .filter(|b| f.keeps(b))
        .filter(|b| {
            q.is_empty()
                || b.title().to_lowercase().contains(&q)
                || b.filename.to_lowercase().contains(&q)
                || b.author
                    .as_deref()
                    .is_some_and(|a| a.to_lowercase().contains(&q))
        })
        .collect();
    match sort {
        // None 排在 Some 後面：Option 的 Some 比 None 大，倒過來比
        Sort::Recent => out.sort_by(|a, b| {
            read_at(b)
                .cmp(&read_at(a))
                .then_with(|| b.upload_date.cmp(&a.upload_date))
        }),
        Sort::Uploaded => out.sort_by(|a, b| b.upload_date.cmp(&a.upload_date)),
        // 沒有日期的排最後（同 Uploaded）
        Sort::Oldest => out.sort_by_key(|b| (b.upload_date.is_none(), b.upload_date.as_deref())),
        Sort::Indexed => out.sort_by(|a, b| b.last_indexed_at.cmp(&a.last_indexed_at)),
        Sort::Title => out.sort_by_key(|b| b.title().to_lowercase()),
    }
    out
}

/// 「繼續閱讀」那排，照網頁 pickContinueReading：讀到 0–95% 的，最近讀的在前（一樣時 % 高的在前），最多 n 本
pub fn continue_reading(books: &[Book], n: usize) -> Vec<&Book> {
    let mut out: Vec<&Book> = books
        .iter()
        .filter(|b| percent(b).is_some_and(|p| p > 0. && p < 95.))
        .collect();
    out.sort_by(|a, b| {
        read_at(b).cmp(&read_at(a)).then_with(|| {
            percent(b)
                .partial_cmp(&percent(a))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    out.truncate(n);
    out
}

/// 加入書架被擋（401／403）：金鑰沒有 library:write，是舊的連結
pub const NO_WRITE: &str = "這個連結還沒有加入書架的權限，請重新連結 Nook";

/// 圖書館一頁幾本（後端的預設，同網頁）
pub const LIBRARY_PAGE: usize = 50;

/// 圖書館搜尋最多送幾個字：後端超過就回 422
pub const LIBRARY_Q_MAX: usize = 200;

/// 圖書館的搜尋框停多久沒再打才送（毫秒）；Android 的 Library.kt 用同樣的數字
pub const LIBRARY_TYPE_MS: u64 = 300;

/// 圖書館拿到的書，一頁一頁接上去
#[derive(Default)]
pub struct LibraryList {
    pub books: Vec<LibraryBook>,
    total: usize,
    /// 拿到第幾頁
    page: usize,
}

impl LibraryList {
    /// 接上剛拿到的那頁；翻頁途中有新書進來、整排往後推時，前一頁拿過的不重複放
    pub fn add(&mut self, p: LibraryPage) {
        self.page += 1;
        // 空的一頁：後面沒有了
        self.total = match p.items.is_empty() {
            true => 0,
            false => usize::try_from(p.total).unwrap_or(0),
        };
        for b in p.items {
            if !self.books.iter().any(|x| x.id == b.id) {
                self.books.push(b);
            }
        }
    }

    /// 下一頁是第幾頁
    pub fn next(&self) -> usize {
        self.page + 1
    }

    /// 還有幾本沒拿
    pub fn left(&self) -> usize {
        self.total.saturating_sub(self.page * LIBRARY_PAGE)
    }

    /// 剛排進 Wiki 的那本：徽章先換上後端回的狀態
    pub fn queued(&mut self, id: i64, status: &str) {
        for b in self.books.iter_mut().filter(|b| b.id == id) {
            b.wiki_status = Some(status.to_owned());
        }
    }

    /// 有書在排隊、整理中的是哪幾頁（隔 [`media::WIKI_POLL_MS`] 只重拿這幾頁，不用整份重來）；空的就不用等
    pub fn busy_pages(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (self.books.iter().enumerate())
            .filter(|(_, b)| media::wiki_running(b.wiki_status.as_deref()))
            .map(|(i, _)| i / LIBRARY_PAGE + 1)
            .collect();
        v.dedup();
        v
    }

    /// 重拿的那頁：只換手上有的書的 Wiki 狀態，書的順序和本數不動
    pub fn refresh(&mut self, p: LibraryPage) {
        for n in p.items {
            if let Some(b) = self.books.iter_mut().find(|b| b.id == n.id) {
                b.wiki_status = n.wiki_status;
                b.wiki_slug = n.wiki_slug;
                b.wiki_progress = n.wiki_progress;
                b.wiki_routed = n.wiki_routed;
            }
        }
    }
}

/// 圖書館書卡第二行：「中階 · 技術分析、數學」。難度的字照後端的選單，不認得的寫原字
pub fn library_sub(b: &LibraryBook, d: Option<&Domains>) -> String {
    let level = b.level.as_deref().filter(|l| !l.is_empty()).map(|l| {
        d.map_or_else(|| LEVELS.to_vec(), Domains::levels)
            .iter()
            .find(|(k, _)| *k == l)
            .map_or(l, |(_, name)| name)
            .to_owned()
    });
    let names: Vec<_> = b.domains.iter().map(|d| d.name.as_str()).collect();
    let names = Some(names.join("、")).filter(|s| !s.is_empty());
    level
        .into_iter()
        .chain(names)
        .collect::<Vec<_>>()
        .join(" · ")
}

/// 選了分類才分組，組名是空的就是沒分：全部的書照分類分，一組常常只有一本，畫面大半是空的，也看不出照什麼排序。
/// 照分類分組（照網頁 groupBooksByDomain）：優先放進跟篩選對得上的分類，沒有就第一個；
/// 子分類寫成「大分類 > 子分類」，沒分類的放「未分類」。組照第一次出現的順序排。
/// 一頁一頁各自分組：按「再載入」新的書接在最下面，不會插進上面看過的組裡
pub fn library_groups<'a>(
    books: &'a [LibraryBook],
    domains: &[Domain],
    f: &Filter,
) -> Vec<(String, Vec<&'a LibraryBook>)> {
    let Some(active) = f.sub.or(f.domain) else {
        let all: Vec<_> = books.iter().collect();
        return (!all.is_empty())
            .then(|| (String::new(), all))
            .into_iter()
            .collect();
    };
    let wanted = |id: i64| {
        id == active || (domains.iter()).any(|d| d.id == id && d.parent_id == Some(active))
    };
    let mut out: Vec<(String, Vec<&LibraryBook>)> = Vec::new();
    let mut from = 0;
    for (i, b) in books.iter().enumerate() {
        if i % LIBRARY_PAGE == 0 {
            from = out.len();
        }
        let label = match b
            .domains
            .iter()
            .find(|d| wanted(d.id))
            .or(b.domains.first())
        {
            None => "未分類".to_owned(),
            Some(d) => match d.parent_id.and_then(|p| domains.iter().find(|x| x.id == p)) {
                Some(p) => format!("{} > {}", p.name, d.name),
                None => d.name.clone(),
            },
        };
        match out[from..].iter_mut().find(|(l, _)| *l == label) {
            Some((_, v)) => v.push(b),
            None => out.push((label, vec![b])),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 選單照後端給的_舊後端退回寫死的() {
        let old: Domains = serde_json::from_value(serde_json::json!({"domains": []})).unwrap();
        assert_eq!(old.levels(), LEVELS.to_vec());
        assert_eq!(old.natures(), NATURES.to_vec());
        assert_eq!(library_sorts(Some(&old)), LIBRARY_SORTS.to_vec());
        assert_eq!(library_sorts(None), LIBRARY_SORTS.to_vec());
        // 後端加了一級、換了排序；壞的那筆跳過，整份不會讀不懂
        let new: Domains = serde_json::from_value(serde_json::json!({
            "domains": [],
            "levels": [{"id": "beginner", "name": "入門"}, {"id": "master", "name": "大師"}, 3, {"id": "", "name": "空"}],
            "natures": "壞的",
            "sorts": [{"id": "title", "name": "書名"}],
        }))
        .unwrap();
        assert_eq!(new.levels(), [("beginner", "入門"), ("master", "大師")]);
        assert_eq!(new.natures(), NATURES.to_vec());
        assert_eq!(library_sorts(Some(&new)), [("title", "書名")]);
    }
    use crate::api::{DomainRef, ProgressSummary};

    /// 領域：1 財經（底下 11 技術分析）、2 數學
    fn dom(id: i64) -> DomainRef {
        let (name, parent_id) = match id {
            1 => ("財經", None),
            11 => ("技術分析", Some(1)),
            _ => ("數學", None),
        };
        DomainRef {
            id,
            name: name.into(),
            parent_id,
        }
    }

    fn book(id: i64, name: &str, doms: &[i64], up: &str, pct: Option<(f64, &str)>) -> Book {
        Book {
            id,
            filename: format!("{name}.pdf"),
            display_name: Some(name.to_owned()),
            file_type: Some("pdf".into()),
            thumbnail_path: None,
            category: None,
            upload_date: Some(up.to_owned()),
            last_indexed_at: None,
            wiki_status: None,
            wiki_slug: None,
            wiki_progress: None,
            wiki_routed: None,
            author: None,
            progress: pct.map(|(p, at)| ProgressSummary {
                percentage: Some(p),
                updated_at: Some(at.to_owned()),
            }),
            domains: doms.iter().map(|d| dom(*d)).collect(),
            level: None,
            nature: None,
        }
    }

    fn shelf() -> Vec<Book> {
        let mut v = vec![
            book(
                1,
                "Python for Finance",
                &[1],
                "2026-01-01",
                Some((42., "2026-12-10")),
            ),
            book(
                2,
                "Digital Logic",
                &[2],
                "2026-03-01",
                Some((4., "2026-12-15")),
            ),
            book(3, "台指當沖", &[11], "2026-02-01", None),
            book(4, "讀完的書", &[], "2025-12-01", Some((100., "2026-12-16"))),
            book(5, "快讀完", &[], "2025-11-01", Some((96., "2026-12-16"))),
            book(
                6,
                "同時間讀的",
                &[],
                "2025-10-01",
                Some((60., "2026-12-10")),
            ),
        ];
        v[0].level = Some("beginner".into());
        v[2].level = Some("advanced".into());
        v[2].nature = Some("practical".into());
        v[0].author = Some("Yves Hilpisch".into());
        v
    }

    fn ids(v: &[&Book]) -> Vec<i64> {
        v.iter().map(|b| b.id).collect()
    }

    fn all() -> Filter {
        Filter::default()
    }

    #[test]
    fn sorts() {
        let s = shelf();
        assert_eq!(ids(&pick(&s, "", &all(), Sort::Recent)), [4, 5, 2, 1, 6, 3]);
        assert_eq!(
            ids(&pick(&s, "", &all(), Sort::Uploaded)),
            [2, 3, 1, 4, 5, 6]
        );
        assert_eq!(ids(&pick(&s, "", &all(), Sort::Title)), [2, 1, 3, 6, 5, 4]);
        let mut s = s;
        s[3].upload_date = None;
        s[0].last_indexed_at = Some("2026-02-01T00:00:00".into());
        s[5].last_indexed_at = Some("2026-05-01T00:00:00".into());
        assert_eq!(ids(&pick(&s, "", &all(), Sort::Oldest)), [6, 5, 1, 3, 2, 4]);
        // 沒建過索引的照書單原本的順序排在後面
        assert_eq!(
            ids(&pick(&s, "", &all(), Sort::Indexed)),
            [6, 1, 2, 3, 4, 5]
        );
    }

    #[test]
    fn wiki_badge_of_a_book() {
        let mut b = shelf().remove(0);
        assert_eq!((wiki_badge(&b), wiki_page(&b)), (None, None));
        b.wiki_slug = Some("書摘/python-for-finance.md".into());
        b.wiki_status = Some("processing".into());
        b.wiki_progress = Some(serde_json::json!({"done": 2, "total": 8}));
        assert_eq!(wiki_badge(&b).as_deref(), Some("W 25%"));
        assert_eq!(wiki_page(&b), None);
        assert!(wiki_busy(std::slice::from_ref(&b)));
        b.wiki_status = Some("done".into());
        assert_eq!(wiki_badge(&b).as_deref(), Some("W ✓"));
        assert_eq!(wiki_page(&b), Some("書摘/python-for-finance"));
        assert!(!can_ingest(&b));
        b.wiki_status = Some("failed".into());
        assert_eq!(wiki_badge(&b).as_deref(), Some("W ✗"));
        assert!(can_ingest(&b), "失敗的可以重排");
        assert!(!wiki_busy(&[b]));
        assert!(can_ingest(&shelf().remove(0)));
    }

    #[test]
    fn book_says_which_college_its_wiki_job_went_to() {
        // 6320 書單每本的 wiki_routed：同 Wiki 來源那一句；書單沒有 colleges，科名靠 to_name，沒有就寫 id
        let parse = |routed: serde_json::Value| -> Book {
            serde_json::from_value(serde_json::json!({
                "id": 1, "filename": "a.pdf", "display_name": null, "file_type": "pdf",
                "thumbnail_path": null, "category": null, "upload_date": null,
                "wiki_status": "processing", "wiki_routed": routed,
            }))
            .unwrap()
        };
        let b = parse(
            serde_json::json!({"by": "roster", "to": "tech", "to_name": "科技", "why": "書架領域：AI-軟體", "at": "x"}),
        );
        assert_eq!(
            wiki_routed(&b).as_deref(),
            Some("照名冊派給科技：書架領域：AI-軟體")
        );
        let b = parse(serde_json::json!({"by": "librarian", "to": "tech"}));
        assert_eq!(
            wiki_routed(&b).as_deref(),
            Some("圖書館員派給tech"),
            "舊後端沒 to_name：寫 id"
        );
        let b =
            parse(serde_json::json!({"by": "roster", "to": null, "why": "名冊上沒有對得到的主題"}));
        assert_eq!(
            wiki_routed(&b).as_deref(),
            Some("還沒分：名冊上沒有對得到的主題")
        );
        // 沒派過、壞掉（不是物件）都不拖垮整本，也不寫那一行
        assert_eq!(wiki_routed(&parse(serde_json::Value::Null)), None);
        assert_eq!(wiki_routed(&parse(serde_json::json!(["bad"]))), None);
        // 陣列不照位置解：四個元剛好對上 by／to／why／to_name，也要當沒派過
        assert_eq!(
            wiki_routed(&parse(serde_json::json!(["roster", "tech", "why", "科技"]))),
            None
        );
        // 某一欄型別不對只丟那一欄：to 不是字串當沒分，why 照寫
        assert_eq!(
            wiki_routed(&parse(serde_json::json!({"to": 5, "why": "x"}))).as_deref(),
            Some("還沒分：x")
        );
        assert_eq!(wiki_routed(&shelf().remove(0)), None, "舊後端沒這欄");
    }

    #[test]
    fn search_title_and_author() {
        let s = shelf();
        assert_eq!(ids(&pick(&s, "  python ", &all(), Sort::Recent)), [1]);
        assert_eq!(ids(&pick(&s, "hilpisch", &all(), Sort::Recent)), [1]);
        assert!(pick(&s, "沒這本", &all(), Sort::Recent).is_empty());
    }

    #[test]
    fn filters_like_the_web() {
        let s = shelf();
        let f = |domain, sub, level: Option<&str>, nature: Option<&str>| Filter {
            domain,
            sub,
            level: level.map(Into::into),
            nature: nature.map(Into::into),
            read: None,
        };
        // 大領域：掛在它底下子領域的也算
        assert_eq!(
            ids(&pick(&s, "", &f(Some(1), None, None, None), Sort::Uploaded)),
            [3, 1]
        );
        // 選了子領域只看那個
        assert_eq!(
            ids(&pick(
                &s,
                "",
                &f(Some(1), Some(11), None, None),
                Sort::Uploaded
            )),
            [3]
        );
        assert_eq!(
            ids(&pick(
                &s,
                "",
                &f(None, None, Some("beginner"), None),
                Sort::Uploaded
            )),
            [1]
        );
        assert_eq!(
            ids(&pick(
                &s,
                "",
                &f(Some(1), None, Some("advanced"), Some("practical")),
                Sort::Uploaded
            )),
            [3]
        );
        assert!(pick(
            &s,
            "",
            &f(Some(2), None, Some("advanced"), None),
            Sort::Uploaded
        )
        .is_empty());
        assert!(all().is_empty() && !f(None, None, Some("x"), None).is_empty());
    }

    fn lib(id: i64, name: &str, doms: &[i64], summary: &str) -> LibraryBook {
        LibraryBook {
            id,
            display_name: Some(name.to_owned()),
            file_type: Some("pdf".into()),
            file_path: Some(format!("lib/{id}.pdf")),
            thumbnail_path: None,
            relevance_score: None,
            level: None,
            nature: None,
            ai_summary: Some(summary.to_owned()),
            domains: doms.iter().map(|d| dom(*d)).collect(),
            in_shelf: None,
            wiki_status: None,
            wiki_slug: None,
            wiki_progress: None,
            wiki_routed: None,
        }
    }

    #[test]
    fn 圖書館的書_整理到_wiki_只重拿在排的那頁() {
        let page = |ids: std::ops::Range<i64>| LibraryPage {
            items: ids.map(|i| lib(i, "x", &[], "")).collect(),
            total: 100,
        };
        let mut l = LibraryList::default();
        l.add(page(0..50));
        l.add(page(50..100));
        assert!(l.busy_pages().is_empty());
        l.queued(70, "pending");
        assert_eq!(l.busy_pages(), [2]);
        l.queued(3, "processing");
        assert_eq!(l.busy_pages(), [1, 2]);
        l.queued(3, "failed");
        // 後端整理好了；那頁多一本新的，手上的不多不少
        let mut p = page(50..101);
        p.items[20].wiki_status = Some("done".into());
        p.items[20].wiki_slug = Some("書摘/x.md".into());
        l.refresh(p);
        assert_eq!((l.books.len(), l.busy_pages().len()), (100, 0));
        let b = l.books[70].as_book();
        assert_eq!(wiki_badge(&b).as_deref(), Some("W ✓"));
        assert_eq!(wiki_page(&b), Some("書摘/x"));
        assert!(!can_ingest(&b) && can_ingest(&l.books[3].as_book()));
        assert_eq!(b.save_name(), "x.pdf");
    }

    #[test]
    fn 圖書館書卡寫難度和分類() {
        let mut b = lib(1, "x", &[], "");
        assert_eq!(library_sub(&b, None), "");
        b.level = Some("intermediate".into());
        assert_eq!(library_sub(&b, None), "中階");
        b.domains = vec![dom(11), dom(2)];
        let names = format!("{}、{}", b.domains[0].name, b.domains[1].name);
        assert_eq!(library_sub(&b, None), format!("中階 · {names}"));
        b.level = Some("guru".into());
        assert_eq!(library_sub(&b, None), format!("guru · {names}"));
    }

    #[test]
    fn library_pages_append() {
        let page = |ids: std::ops::Range<i64>, total| LibraryPage {
            items: ids.map(|i| lib(i, "x", &[i % 2], "")).collect(),
            total,
        };
        let by = |id| Filter {
            domain: Some(id),
            ..Filter::default()
        };
        let mut l = LibraryList::default();
        assert_eq!((l.next(), l.left()), (1, 0));
        l.add(page(0..50, 120));
        assert_eq!((l.next(), l.left()), (2, 70));
        let first = |l: &LibraryList| {
            library_groups(&l.books, &[], &by(9))
                .iter()
                .map(|(n, v)| (n.clone(), v.len()))
                .collect::<Vec<_>>()
        };
        let before = first(&l);
        // 中間進來一本新的：49 又出現一次，不重複；上面兩組原封不動
        l.add(page(49..99, 121));
        assert_eq!((l.books.len(), l.left()), (99, 21));
        assert_eq!(first(&l)[..before.len()], before[..]);
        assert_eq!(first(&l).len(), 4);
        // 總數說還有、拿到卻是空的：不再叫人按再載入
        l.add(page(0..0, 500));
        assert_eq!(l.left(), 0);
    }

    #[test]
    fn library_groups_like_the_web() {
        let books = vec![
            lib(1, "Options Volatility", &[11], "選擇權"),
            lib(2, "Linear Algebra", &[2], "矩陣"),
            lib(3, "Market Wizards", &[1, 11], "訪談"),
            lib(4, "沒分類的", &[], ""),
        ];
        let lids = |v: &[&LibraryBook]| v.iter().map(|b| b.id).collect::<Vec<_>>();
        let domains: Vec<Domain> = [
            (1, "財經", None),
            (11, "技術分析", Some(1)),
            (2, "數學", None),
        ]
        .into_iter()
        .map(|(id, name, parent_id)| Domain {
            id,
            name: name.into(),
            parent_id,
            book_count: 0,
        })
        .collect();
        let groups = |f: &Filter| {
            library_groups(&books, &domains, f)
                .into_iter()
                .map(|(l, v)| (l, lids(&v)))
                .collect::<Vec<_>>()
        };
        // 沒選分類：不分組，照後端的排序
        let level = Filter {
            level: Some("beginner".into()),
            ..Filter::default()
        };
        for f in [Filter::default(), level] {
            assert_eq!(groups(&f), [(String::new(), vec![1, 2, 3, 4])]);
        }
        assert!(library_groups(&[], &domains, &Filter::default()).is_empty());
        // 都對不上：放第一個分類，子分類寫上大分類
        let other = Filter {
            domain: Some(9),
            ..Filter::default()
        };
        assert_eq!(
            groups(&other),
            [
                ("財經 > 技術分析".to_owned(), vec![1]),
                ("數學".to_owned(), vec![2]),
                ("財經".to_owned(), vec![3]),
                ("未分類".to_owned(), vec![4]),
            ]
        );
        // 選了子分類：3 號改放對得上的那個
        let f = Filter {
            domain: Some(1),
            sub: Some(11),
            ..Filter::default()
        };
        assert_eq!(groups(&f)[0], ("財經 > 技術分析".to_owned(), vec![1, 3]));
        // 分類清單拿不到：只寫自己的名字
        assert_eq!(library_groups(&books, &[], &other)[0].0, "技術分析");
    }

    #[test]
    fn continue_row_skips_unread_and_finished() {
        let s = shelf();
        // 96% 的不算（網頁 < 95），同一天讀的 % 高的在前
        assert_eq!(ids(&continue_reading(&s, 6)), [2, 6, 1]);
        assert_eq!(ids(&continue_reading(&s, 1)), [2]);
        assert!(finished(&s[3]) && !finished(&s[0]));
    }

    #[test]
    fn 讀到哪_一本都沒讀過就不放() {
        let b =
            |id, p: Option<f64>| book(id, "書", &[1], "2026-01-01", p.map(|p| (p, "2026-12-10")));
        // 打開過、還在 0% 的算沒讀過；99.5% 起算讀完
        let v = [b(1, Some(0.)), b(2, Some(4.)), b(3, Some(99.6)), b(4, None)];
        let n: Vec<_> = read_counts(&v).into_iter().map(|x| (x.0, x.3)).collect();
        assert_eq!(n, [("reading", 1), ("done", 1), ("unread", 2)]);
        let f = Filter {
            read: Some(Read::Unread),
            ..Filter::default()
        };
        assert!(!f.is_empty());
        let got: Vec<_> = pick(&v, "", &f, Sort::Recent)
            .iter()
            .map(|b| b.id)
            .collect();
        assert_eq!(got, [1, 4]);
        assert!(read_counts(&v[3..]).is_empty());
    }

    #[test]
    fn 書名下面有寫排隊的_封面不再掛徽章() {
        let mut b = book(1, "書", &[1], "2026-01-01", None);
        b.wiki_status = Some("pending".into());
        assert_eq!(wiki_badge(&b).as_deref(), Some("W 排隊")); // 後端沒給那句：徽章照掛
        b.wiki_progress = Some(serde_json::json!({ "label": "前面還有 3 件" }));
        assert_eq!(wiki_step(&b).as_deref(), Some("Wiki：前面還有 3 件"));
        assert_eq!(wiki_badge(&b), None);
        b.wiki_status = Some("done".into());
        assert_eq!(wiki_badge(&b).as_deref(), Some("W ✓"));
    }
}
