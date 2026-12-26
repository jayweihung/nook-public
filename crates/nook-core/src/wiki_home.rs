//! Wiki 的首頁：接著讀、想讀、最近更新、領域。後端的首頁（index.md）是整站的索引，寫給維護 Wiki 的程式看的
//! （一千多 KB、讀九百分鐘），人打開 Wiki 要的是從哪裡讀起。拿樹和閱讀紀錄組成一頁 markdown，桌面、手機照一般的頁畫

use std::collections::{BTreeMap, HashMap};

use crate::api::{ApiError, Client, Result};
use crate::wiki::{norm_slug, Index, Page};
use crate::wiki_read::{History, Status};

/// 維護 Wiki 用的頁：左欄、首頁都不列（搜尋、連結照樣打得開）
const UPKEEP: [&str; 4] = ["schema", "log", "log-detail", "lint-report"];

pub(crate) fn upkeep(slug: &str) -> bool {
    UPKEEP.contains(&slug)
}

/// 接著讀、想讀、最近更新各列幾本
const READING: usize = 6;
const WANT: usize = 6;
const RECENT: usize = 8;

/// 組 markdown；連結寫成 `[[slug|名字]]`，同其他頁
#[derive(Default)]
struct Md {
    text: String,
    targets: HashMap<String, Option<String>>,
}

impl Md {
    fn link(&mut self, slug: &str, name: &str) -> String {
        let name: String = name
            .chars()
            .map(|c| if "|[]\n\r".contains(c) { ' ' } else { c })
            .collect();
        self.targets.insert(slug.to_owned(), Some(slug.to_owned()));
        format!("[[{slug}|{}]]", name.trim())
    }

    fn part(&mut self, title: &str, lines: Vec<String>) {
        if !lines.is_empty() {
            self.text
                .push_str(&format!("## {title}\n\n{}\n\n", lines.join("\n")));
        }
    }
}

fn domain(slug: &str) -> &str {
    slug.split('/').next().unwrap_or(slug)
}

/// 樹、閱讀紀錄 → 首頁；沒有的那段就不列；閱讀紀錄拿不到是 None
pub fn page(index: &Index, history: Option<&History>) -> Page {
    let mut md = Md::default();
    let none = History::default();
    let h = history.unwrap_or(&none);
    if history.is_none() {
        md.text.push_str("閱讀紀錄還拿不到，先列領域。\n\n");
    }
    let rows = h.rows();

    // 頁屬於第幾本（rows 和 books 同順序）
    let of: HashMap<&str, usize> = (h.books.iter().enumerate())
        .flat_map(|(i, b)| b.pages.iter().map(move |p| (p.as_str(), i)))
        .collect();
    // 最近讀過的書在前（entries 新的在前）
    let mut last: HashMap<usize, usize> = HashMap::new();
    for (at, e) in h.entries.iter().enumerate() {
        if let Some(i) = of.get(norm_slug(&e.path)) {
            last.entry(*i).or_insert(at);
        }
    }
    let mut reading: Vec<_> = (rows.iter().enumerate())
        .filter(|(_, r)| r.status == Status::Reading)
        .map(|(i, r)| (last.get(&i).copied().unwrap_or(usize::MAX), r))
        .collect();
    reading.sort_by_key(|(at, _)| *at);
    let lines = (reading.iter().take(READING))
        .filter_map(|(_, r)| {
            let next = r.next.as_deref()?;
            let book = md.link(&r.book, &r.title);
            let next = md.link(next, &h.label(next));
            Some(format!(
                "- {book}：讀了 {}/{} 頁，下一頁 {next}",
                r.read, r.total
            ))
        })
        .collect();
    md.part("接著讀", lines);

    let lines = (rows.iter().filter(|r| r.status == Status::Want).take(WANT))
        .map(|r| format!("- {}：{} 頁", md.link(&r.book, &r.title), r.total))
        .collect();
    md.part("想讀", lines);

    // 一本書一行：最近那天改了幾頁
    let mut days: BTreeMap<usize, (&str, usize)> = BTreeMap::new();
    for (slug, e) in &index.pages {
        let (Some(&i), Some(day)) = (of.get(slug.as_str()), e.day.as_deref()) else {
            continue;
        };
        let d = days.entry(i).or_insert((day, 0));
        match day.cmp(d.0) {
            std::cmp::Ordering::Greater => *d = (day, 1),
            std::cmp::Ordering::Equal => d.1 += 1,
            std::cmp::Ordering::Less => {}
        }
    }
    let mut recent: Vec<_> = days.into_iter().collect();
    recent.sort_by(|(a, x), (b, y)| y.cmp(x).then(a.cmp(b)));
    let lines = (recent.iter().take(RECENT))
        .map(|(i, (day, n))| {
            let b = &h.books[*i];
            let day = day.get(5..).unwrap_or(day).replace('-', "/");
            format!("- {}：{day} 更新 {n} 頁", md.link(&b.book, &b.title))
        })
        .collect();
    md.part("最近更新", lines);

    let mut count: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for slug in index.pages.keys() {
        let d = domain(slug);
        if !(d.is_empty() || d == "tags" || upkeep(d)) {
            count.entry(d).or_default().1 += 1;
        }
    }
    for b in &h.books {
        if let Some(c) = count.get_mut(domain(&b.book)) {
            c.0 += 1;
        }
    }
    let lines = (count.iter())
        .map(|(d, (books, pages))| {
            let e = index.pages.get(*d);
            let name = e
                .map(|e| e.title.trim())
                .filter(|t| !t.is_empty())
                .unwrap_or(d);
            let name = match e {
                Some(_) => md.link(d, name),
                None => name.to_owned(),
            };
            match books {
                0 => format!("- {name}：{pages} 頁"),
                _ => format!("- {name}：{books} 本，{pages} 頁"),
            }
        })
        .collect();
    md.part("領域", lines);

    Page {
        title: "Wiki".into(),
        markdown: md.text,
        targets: md.targets,
        minutes: Some(0),
        ..Page::default()
    }
}

impl Client {
    /// 首頁：樹和閱讀紀錄一起拿，拿不到閱讀紀錄就只列領域
    pub(crate) fn wiki_home(&self) -> Result<Page> {
        let (index, history) = std::thread::scope(|s| {
            let h = s.spawn(|| self.wiki_history());
            let i = self.wiki_index();
            let h =
                (h.join()).unwrap_or_else(|_| Err(ApiError::Parse("閱讀紀錄讀到一半停了".into())));
            (i, h)
        });
        // 登入過期照樣往外報，畫面才會請他重新登入
        let history = match history {
            Err(ApiError::Unauthorized) => return Err(ApiError::Unauthorized),
            h => h.ok(),
        };
        Ok(page(&index?, history.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wiki;

    fn index() -> Index {
        let raw = r#"{"pages":[
            {"slug":"","title":"索引","minutes":909,"modified":"2026-12-25T08:36:52.000Z"},
            {"slug":"schema","title":"SCHEMA"},{"slug":"log","title":"操作日誌"},
            {"slug":"tags/a","title":"a"},
            {"slug":"財經/index","title":"財經投資"},
            {"slug":"財經/甲/index","title":"甲","modified":"2026-12-20T00:00:00Z"},
            {"slug":"財經/甲/一","title":"一","modified":"2026-12-24T00:00:00Z"},
            {"slug":"財經/甲/二","title":"二","modified":"2026-12-24T01:00:00Z"},
            {"slug":"音樂/乙/index","title":"乙","modified":"2026-12-25T00:00:00Z"},
            {"slug":"音樂/乙/x","title":"x"}]}"#;
        Index {
            etag: None,
            pages: wiki::parse_index(raw.as_bytes(), 1 << 20).unwrap(),
        }
    }

    fn history(v: serde_json::Value) -> History {
        serde_json::from_value(v).unwrap()
    }

    fn books() -> serde_json::Value {
        serde_json::json!([
            {"book":"財經/甲","title":"甲|書","pages":["財經/甲","財經/甲/一","財經/甲/二"],
             "titles":{"財經/甲/一":"第一章"}},
            {"book":"音樂/乙","title":"乙","pages":["音樂/乙","音樂/乙/x"]}])
    }

    #[test]
    fn 首頁_從哪裡讀起_不列維護頁() {
        let h = history(serde_json::json!({
            "entries":[{"path":"音樂/乙","day":"2026-12-25","seconds":60},
                       {"path":"財經/甲","day":"2026-12-24","seconds":60}],
            "read_paths":["財經/甲","音樂/乙"], "shelf":{}, "books":books()}));
        let p = page(&index(), Some(&h));
        assert_eq!(
            p.markdown,
            "## 接著讀\n\n\
             - [[音樂/乙|乙]]：讀了 1/2 頁，下一頁 [[音樂/乙/x|x]]\n\
             - [[財經/甲|甲 書]]：讀了 1/3 頁，下一頁 [[財經/甲/一|第一章]]\n\n\
             ## 最近更新\n\n\
             - [[音樂/乙|乙]]：12/25 更新 1 頁\n\
             - [[財經/甲|甲 書]]：12/24 更新 2 頁\n\n\
             ## 領域\n\n\
             - [[財經|財經投資]]：1 本，4 頁\n\
             - 音樂：1 本，2 頁\n\n"
        );
        assert_eq!((p.slug.as_str(), p.minutes), ("", Some(0)));
        // 每個連結都解得開
        let (md, ..) = wiki::prepare(&p.markdown, &p.targets, &HashMap::new());
        assert!(
            !md.contains("[[") && md.contains("[第一章](<wiki:財經/甲/一>)"),
            "{md}"
        );
    }

    #[test]
    fn 首頁_想讀_沒有紀錄_拿不到紀錄() {
        let h = history(serde_json::json!({"shelf":{"音樂/乙":"want"},"books":books()}));
        let md = page(&index(), Some(&h)).markdown;
        assert!(
            md.starts_with("## 想讀\n\n- [[音樂/乙|乙]]：2 頁\n"),
            "{md}"
        );
        let md = page(&index(), None).markdown;
        assert!(md.starts_with("閱讀紀錄還拿不到"), "{md}");
        assert!(md.contains("- [[財經|財經投資]]：4 頁\n"), "{md}");
        let t = wiki::site_tree(&index().pages);
        let t: Vec<_> = t.iter().map(|n| n.slug.as_str()).collect();
        assert_eq!(t, ["財經", "音樂"]);
        assert!(!md.contains("SCHEMA") && !md.contains("操作日誌"), "{md}");
    }
}
