//! 上次拿到的內容：開頁先放這份，後端回了再換新的。只有走 [`crate::api::Client::slot`] 的幾支會存
//! （書架、書的封面、影音清單和進度、教室、單字、Wiki 的分類樹、晶片的範例清單）；對話、劃線、搜尋字、Wiki 的內文不存。
//!
//! 放在書快取底下的 `last/`，跟著 [`crate::cache::BookCache::clear`] 一起清。檔名是「站台、金鑰、網址」的 sha256，
//! 換了帳號就對不上舊的。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use sha2::{Digest, Sha256};

/// 一份的上限；更大的不存（下次照舊等後端）
const MAX: usize = 8 * 1024 * 1024;

pub struct Kept {
    dir: PathBuf,
    /// 清一次加一：清之前開始拿的，回來時不准再存
    round: AtomicU64,
    /// 存和清不同時做
    lock: Mutex<()>,
}

impl Kept {
    pub(crate) fn new(books: &Path) -> Self {
        Kept {
            dir: books.join("last"),
            round: AtomicU64::new(0),
            lock: Mutex::new(()),
        }
    }

    pub(crate) fn round(&self) -> u64 {
        self.round.load(Ordering::SeqCst)
    }

    pub(crate) fn get(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.dir.join(name)).ok()
    }

    /// 存了多久；沒存過、時鐘調回去過都當很久
    pub(crate) fn age(&self, name: &str) -> Duration {
        fs::metadata(self.dir.join(name))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .unwrap_or(Duration::MAX)
    }

    /// 存不了就算了：下次開頁照舊等後端
    pub(crate) fn put(&self, name: &str, round: u64, body: &[u8]) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if body.len() <= MAX && round == self.round() {
            let _ = (self.make_dir())
                .and_then(|()| crate::cache::replace(&self.dir.join(name), |f| f.write_all(body)));
        }
    }

    /// 這份內容的 ETag；記著是哪份內容的，對不起來（只存成一個）就不算
    pub(crate) fn put_tag(&self, name: &str, round: u64, tag: Option<&str>, body: &[u8]) {
        let tag = tag.unwrap_or_default();
        self.put(
            &tag_name(name),
            round,
            format!("{} {tag}", sum(body)).as_bytes(),
        );
    }

    /// 存著的那份和它的 ETag
    pub(crate) fn tagged(&self, name: &str) -> Option<(String, Vec<u8>)> {
        let line = String::from_utf8(self.get(&tag_name(name))?).ok()?;
        let (of, tag) = line.split_once(' ')?;
        let body = self.get(name)?;
        (!tag.is_empty() && of == sum(&body)).then(|| (tag.to_owned(), body))
    }

    fn make_dir(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    pub(crate) fn clear(&self) -> io::Result<()> {
        self.round.fetch_add(1, Ordering::SeqCst);
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        match fs::remove_dir_all(&self.dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

fn tag_name(name: &str) -> String {
    format!("{name}.etag")
}

fn sum(body: &[u8]) -> String {
    (Sha256::digest(body).iter())
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 檔名；`parts` 之間隔一個不會出現在網址和金鑰裡的 0
pub(crate) fn name(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0]);
    }
    let hex: String = (h.finalize().iter()).map(|b| format!("{b:02x}")).collect();
    format!("{hex}.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 存得回來_清掉之後晚到的不存() {
        let d = std::env::temp_dir().join(format!("nook-kept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let k = Kept::new(&d);
        let n = name(&["https://x.org", "key", "/a"]);
        assert!(k.get(&n).is_none());
        let before = k.round();
        k.put(&n, before, b"[1]");
        assert_eq!(k.get(&n).as_deref(), Some(&b"[1]"[..]));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&d.join("last")), 0o700);
            assert_eq!(mode(&d.join("last").join(&n)), 0o600);
        }
        k.put("big", before, &vec![0; MAX + 1]);
        assert!(k.get("big").is_none());
        k.clear().unwrap();
        assert!(k.get(&n).is_none());
        k.put(&n, before, b"[2]");
        assert!(k.get(&n).is_none(), "登出前開始拿的，登出後不存");
        k.put(&n, k.round(), b"[3]");
        assert!(k.get(&n).is_some());
        // 換金鑰、換站台、換網址都對不上
        for other in [
            ["https://y.org", "key", "/a"],
            ["https://x.org", "k2", "/a"],
        ] {
            assert_ne!(name(&other), n);
        }
        assert_ne!(name(&["ab", "c"]), name(&["a", "bc"]));
        fs::remove_dir_all(&d).unwrap();
    }

    /// 開頁那幾支：拿到就存；`last` 只讀存著的、不連網，別的金鑰讀不到，登出（書快取一起清）就沒有
    #[test]
    fn 上次的內容只給同一把金鑰_不連網_登出就清掉() {
        use crate::api::{tests::serve_many, ApiError, Client, Token};
        use crate::cache::BookCache;
        let d = std::env::temp_dir().join(format!("nook-kept-api-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let books = BookCache::open(&d).unwrap();
        let reply = |b: &str| {
            let n = b.len();
            format!("HTTP/1.1 200 OK\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n{b}")
                .into_bytes()
        };
        let shelf = r#"[{"id":7,"filename":"a.pdf","title":"甲"}]"#;
        let syl = r#"{"active":null,"draft":null,"building":true}"#;
        let (base, h) = serve_many(vec![reply(shelf), reply(syl), reply("[1"), reply(shelf)]);
        let client =
            |k: &str| (Client::new(&base, Some(Token(k.into()))).unwrap()).keep_in(books.kept());
        let a = client("k1");
        let none = |e: ApiError| assert!(matches!(e, ApiError::Network(_)), "{e:?}");
        none(a.last().list_books().unwrap_err());
        assert_eq!(a.list_books().unwrap()[0].id, 7);
        assert_eq!(a.last().list_books().unwrap()[0].id, 7);
        none(client("k2").last().list_books().unwrap_err());
        // 課綱：沒有現行的就當沒存過（只有草稿、還在寫的，不拿舊的出來）
        a.tutor_syllabus("cook").unwrap();
        none(a.last().tutor_syllabus("cook").unwrap_err());
        // 讀不懂的那次不蓋掉存著的
        assert!(matches!(a.list_books(), Err(ApiError::Parse(_))));
        assert_eq!(a.last().list_books().unwrap()[0].id, 7);
        // 沒有存的那幾支，不能從 last 連出去（伺服器只收這 4 次）
        none(a.last().wiki_page("x").unwrap_err());
        none(a.last().media_suggestions().unwrap_err());
        // 登出之後：存著的沒了，登出前那個 Client 晚到的也不存
        books.clear().unwrap();
        none(a.last().list_books().unwrap_err());
        a.list_books().unwrap();
        none(client("k1").last().list_books().unwrap_err());
        assert_eq!(h.join().unwrap().len(), 4);
        fs::remove_dir_all(&d).unwrap();
    }

    /// 分類樹：沒變（304）用存的、變了換新的；後端壞掉不動存著的，別的金鑰不帶舊的 ETag，登出就沒有
    #[test]
    fn 分類樹沒變不重抓_登出就清掉() {
        use crate::api::{tests::serve_many, ApiError, Client, Token};
        use crate::cache::BookCache;
        let d = std::env::temp_dir().join(format!("nook-kept-tree-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let books = BookCache::open(&d).unwrap();
        let reply = |head: &str, b: &str| {
            let n = b.len();
            format!("HTTP/1.1 {head}\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n{b}")
                .into_bytes()
        };
        let tree = |t: &str| {
            format!(
                r#"{{"pages":[{{"slug":"fin/index","modified":"2026-12-25T00:00:00Z","title":"{t}","file":"F.md"}}]}}"#
            )
        };
        let (base, h) = serve_many(vec![
            reply("200 OK\r\nETag: \"a\"", &tree("甲")),
            reply("304 Not Modified", ""),
            reply("500 X", ""),
            reply("200 OK\r\nETag: \"b\"", &tree("乙")),
            reply("200 OK\r\nETag: \"c\"", &tree("丙")),
            reply(
                "200 OK\r\nETag: \"d\"",
                &tree("丁").replace("modified", "x"),
            ),
            reply("200 OK\r\nETag: \"e\"", &tree("戊")),
        ]);
        let client =
            |k: &str| (Client::new(&base, Some(Token(k.into()))).unwrap()).keep_in(books.kept());
        let a = client("k1");
        let title = |c: &Client| c.wiki_index().map(|i| i.pages["fin"].title.clone());
        let none = |c: &Client| {
            let e = title(&c.last()).unwrap_err();
            assert!(matches!(e, ApiError::Network(_)), "{e:?}");
        };
        none(&a);
        assert_eq!(title(&a).unwrap(), "甲");
        assert_eq!(title(&a.last()).unwrap(), "甲");
        assert_eq!(title(&a).unwrap(), "甲", "304 用存的");
        assert!(matches!(title(&a), Err(ApiError::Http(500))));
        assert_eq!(title(&a.last()).unwrap(), "甲");
        assert_eq!(title(&a).unwrap(), "乙");
        assert_eq!(title(&a.last()).unwrap(), "乙");
        none(&client("k2"));
        assert_eq!(title(&client("k2")).unwrap(), "丙");
        books.clear().unwrap();
        none(&a);
        assert_eq!(title(&a).unwrap(), "丁");
        assert_eq!(title(&a).unwrap(), "戊", "存的沒有日期：整份重拿");
        none(&client("k1"));
        let seen = h.join().unwrap();
        let tag = |i: usize| {
            let r = seen[i].to_lowercase();
            (r.split("if-none-match: ").nth(1)).map(|t| t[..3].to_owned())
        };
        let a = Some("\"a\"".to_owned());
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6].map(tag),
            [None, a.clone(), a.clone(), a, None, None, None]
        );
        fs::remove_dir_all(&d).unwrap();
    }

    /// 兩萬字的字表：沒變（304）用存的、變了換新的；存的和 ETag 對不起來就整份重拿，登出就沒有
    #[test]
    fn 字表沒變不重抓_登出就清掉() {
        use crate::api::{tests::serve_many, Client, Token};
        use crate::cache::BookCache;
        let d = std::env::temp_dir().join(format!("nook-kept-words-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let books = BookCache::open(&d).unwrap();
        let reply = |head: &str, b: &str| {
            let n = b.len();
            format!("HTTP/1.1 {head}\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n{b}")
                .into_bytes()
        };
        let row = |zh: &str| format!(r#"[{{"word":"stack","zh":{zh}}}]"#);
        let (base, h) = serve_many(vec![
            reply("200 OK\r\nETag: \"a\"", &row("null")),
            reply("304 Not Modified", ""),
            reply("200 OK\r\nETag: \"b\"", &row("\"堆疊\"")),
            reply("200 OK", &row("\"疊\"")),
            reply("200 OK\r\nETag: \"c\"", &row("\"堆\"")),
            reply("200 OK\r\nETag: \"d\"", &row("\"堆\"")),
            reply("200 OK\r\nETag: \"e\"", &row("\"堆\"")),
        ]);
        let client =
            || (Client::new(&base, Some(Token("k".into()))).unwrap()).keep_in(books.kept());
        let c = client();
        let zh = || c.vocab_words().unwrap()[0].zh.clone().unwrap_or_default();
        assert_eq!(zh(), "");
        assert_eq!(zh(), "", "304 用存的");
        assert_eq!(zh(), "堆疊", "字典載好了：換新的");
        assert_eq!(zh(), "疊", "沒給 ETag 的照存");
        assert_eq!(c.last().vocab_words().unwrap()[0].zh.as_deref(), Some("疊"));
        assert_eq!(zh(), "堆");
        // 存的那份被換掉：不拿舊的 ETag 去問
        let q = [("limit", "20000".into()), ("fields", "zh".into())];
        let (name, kept, round) = c.slot("/knowledge/words", &q).unwrap().unwrap();
        kept.put(&name, round, row("\"別的\"").as_bytes());
        assert_eq!(zh(), "堆");
        books.clear().unwrap();
        assert!(c.last().vocab_words().is_err());
        client().vocab_words().unwrap();
        let seen = h.join().unwrap();
        let tag = |r: &String| {
            let r = r.to_lowercase();
            (r.split("if-none-match: ").nth(1)).map(|t| t[1..2].to_owned())
        };
        let t = |s: &str| Some(s.to_owned());
        let want = [None, t("a"), t("a"), t("b"), None, None, None];
        assert_eq!(seen.iter().map(tag).collect::<Vec<_>>(), want);
        fs::remove_dir_all(&d).unwrap();
    }

    /// 封面：一天內不連網；過了帶 ETag 問，沒換（304）或後端壞掉用存的，換了換新的；別的金鑰、登出後都重拿
    #[test]
    fn 封面一天內不重抓_過了才問有沒有換() {
        use crate::api::{tests::serve_many, ApiError, Client, Token};
        use crate::cache::BookCache;
        let d = std::env::temp_dir().join(format!("nook-kept-cover-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let books = BookCache::open(&d).unwrap();
        let reply = |head: &str, b: &str| {
            let n = b.len();
            format!("HTTP/1.1 {head}\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n{b}")
                .into_bytes()
        };
        let (base, h) = serve_many(vec![
            reply("200 OK\r\nETag: \"a\"", "甲\n甲"),
            reply("304 Not Modified", ""),
            reply("500 X", ""),
            reply("200 OK\r\nETag: \"b\"", "乙"),
            reply("404 Not Found\r\nCache-Control: private, max-age=43200", ""),
            reply("404 Not Found\r\nCache-Control: private, max-age=600", ""),
            reply("500 X", ""),
            reply("200 OK\r\nETag: \"c\"", "補上了"),
            reply("200 OK", "丙"),
            reply("200 OK", "丁"),
        ]);
        let client =
            |k: &str| (Client::new(&base, Some(Token(k.into()))).unwrap()).keep_in(books.kept());
        let a = client("k1");
        let pic = |c: &Client| c.thumbnail(3).map(|b| String::from_utf8(b).unwrap());
        let later = |minutes: u64| {
            for f in fs::read_dir(d.join("last")).unwrap() {
                let f = fs::File::options().append(true).open(f.unwrap().path());
                let at = std::time::SystemTime::now() - Duration::from_secs(minutes * 60);
                f.unwrap().set_modified(at).unwrap();
            }
        };
        assert!(matches!(pic(&a.last()), Err(ApiError::Network(_))));
        assert_eq!(pic(&a).unwrap(), "甲\n甲");
        assert_eq!(pic(&client("k1")).unwrap(), "甲\n甲", "重開 App 不連網");
        later(25 * 60);
        assert_eq!(pic(&a).unwrap(), "甲\n甲", "304 用存的");
        assert_eq!(pic(&a).unwrap(), "甲\n甲", "問過又可以放一天");
        later(25 * 60);
        assert_eq!(pic(&a).unwrap(), "甲\n甲", "後端壞掉用存的");
        assert_eq!(pic(&a).unwrap(), "乙");
        later(25 * 60);
        let none = |c: &Client| matches!(pic(c), Err(ApiError::Http(404)));
        assert!(none(&a));
        later(11 * 60);
        assert!(none(&a), "沒書檔的：後端說半天，半天內不連網");
        assert!(none(&client("k1").last()));
        later(13 * 60);
        assert!(none(&a), "過了重問，這次說封面還在做");
        later(9);
        assert!(none(&a), "十分鐘內不連網");
        later(11);
        assert!(matches!(pic(&a), Err(ApiError::Http(500))), "沒有舊圖可用");
        assert_eq!(pic(&a).unwrap(), "補上了");
        assert_eq!(pic(&client("k2")).unwrap(), "丙");
        books.clear().unwrap();
        assert_eq!(pic(&client("k1")).unwrap(), "丁");
        let seen = h.join().unwrap();
        let tag = |i: usize| {
            let r = seen[i].to_lowercase();
            (r.split("if-none-match: ").nth(1)).map(|t| t[..3].to_owned())
        };
        let [a, b] = ["\"a\"", "\"b\""].map(|t| Some(t.to_owned()));
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6, 7, 8].map(tag),
            [None, a.clone(), a.clone(), a, b, None, None, None, None]
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn 範例清單只存沒搜尋的第一頁() {
        use crate::api::{tests::serve_many, Client, Token};
        use crate::cache::BookCache;
        use crate::eda::ExQuery;
        let d = std::env::temp_dir().join(format!("nook-kept-ex-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let books = BookCache::open(&d).unwrap();
        let b = r#"{"examples":[],"levels":[],"total":0}"#;
        let n = b.len();
        let ok = format!("HTTP/1.1 200 OK\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n{b}");
        let (base, h) = serve_many(vec![ok.into_bytes(); 3]);
        let c = Client::new(&base, Some(Token("k".into())))
            .unwrap()
            .keep_in(books.kept());
        let files = || fs::read_dir(d.join("last")).map_or(0, |r| r.count());
        let get = |q: &str, offset| {
            let q = ExQuery {
                q: q.into(),
                ..Default::default()
            };
            c.eda_examples_page(&q, offset, 5).unwrap();
        };
        get("adder", 0);
        assert_eq!(files(), 0, "搜尋的不存");
        get("", 5);
        assert_eq!(files(), 0, "第二頁以後不存");
        get("", 0);
        assert_eq!(files(), 1);
        h.join().unwrap();
        fs::remove_dir_all(&d).unwrap();
    }
}
