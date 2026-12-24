//! 上次拿到的內容：開頁先放這份，後端回了再換新的。只有 [`crate::api::Client::get_kept`] 走過的幾支會存
//! （書架、影音清單和進度、教室、單字）；對話、劃線、搜尋字、Wiki 不存。
//!
//! 放在書快取底下的 `last/`，跟著 [`crate::cache::BookCache::clear`] 一起清。檔名是「站台、金鑰、網址」的 sha256，
//! 換了帳號就對不上舊的。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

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

    /// 存不了就算了：下次開頁照舊等後端
    pub(crate) fn put(&self, name: &str, round: u64, body: &[u8]) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if body.len() <= MAX && round == self.round() {
            let _ = (self.make_dir())
                .and_then(|()| crate::cache::replace(&self.dir.join(name), |f| f.write_all(body)));
        }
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
}
