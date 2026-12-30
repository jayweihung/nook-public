//! 書檔快取（#311 第 1 步，設計 1215-0040 §1）：Rust 下載書檔放這裡，閱讀器頁面只能用
//! `nook://app/book/<id>` 讀「對照表裡有的那本」。對照表（`index.json`）只由這裡寫：
//! 下載先寫到暫存檔（[`BookCache::begin`]），寫完才 [`BookCache::commit`] 改名、登記。
//!
//! 資料夾 700、檔案 600（Unix）。Windows 放 `%LOCALAPPDATA%\Nook\books`，沒有 LOCALAPPDATA 就報錯，不退到 temp。

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// 一本書的上限跟下載同一個（api.rs），寫入器自己也擋
pub use crate::api::MAX_BOOK_BYTES;
use crate::kept::Kept;
use crate::place::Places;
use crate::words::Words;

/// id 最大值（12 位數）
const MAX_ID: u64 = 999_999_999_999;

const INDEX: &str = "index.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookKind {
    Pdf,
    Epub,
}

impl BookKind {
    pub fn ext(self) -> &'static str {
        match self {
            BookKind::Pdf => "pdf",
            BookKind::Epub => "epub",
        }
    }

    pub fn from_ext(s: &str) -> Option<Self> {
        match s {
            "pdf" => Some(BookKind::Pdf),
            "epub" => Some(BookKind::Epub),
            _ => None,
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            BookKind::Pdf => "application/pdf",
            BookKind::Epub => "application/epub+zip",
        }
    }
}

/// 網址裡的 id：1–12 位數字、不以 0 開頭（一本書只有一種寫法）；其他都是 None
pub fn parse_id(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 12 || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    s.parse().ok()
}

fn valid_id(id: u64) -> bool {
    (1..=MAX_ID).contains(&id)
}

/// 這台預設的快取資料夾
pub fn default_dir() -> io::Result<PathBuf> {
    // 開發版帶 NOOK_TOKEN（測試帳號、假後端）或 NOOK_KEY_FILE（測登入）跑：全部放暫存的另一處。不然金鑰失效時 forget() 會清掉
    // 正式裝的 Nook 存的書、熱門紀錄，熱門頁也會讀寫站長的篩選（#704）
    #[cfg(debug_assertions)]
    if ["NOOK_TOKEN", "NOOK_KEY_FILE"]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
    {
        return Ok(std::env::temp_dir().join("nook-dev").join("books"));
    }
    let missing = |what: &str| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("沒有 {what}，不建書的快取資料夾"),
        )
    };
    #[cfg(windows)]
    let base =
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or_else(|| missing("LOCALAPPDATA"))?)
            .join("Nook");
    #[cfg(target_os = "macos")]
    let base = PathBuf::from(std::env::var_os("HOME").ok_or_else(|| missing("HOME"))?)
        .join("Library/Caches/Nook");
    #[cfg(not(any(windows, target_os = "macos")))]
    let base = match std::env::var_os("XDG_CACHE_HOME") {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => PathBuf::from(std::env::var_os("HOME").ok_or_else(|| missing("HOME"))?).join(".cache"),
    }
    .join("nook");
    Ok(base.join("books"))
}

pub struct BookCache {
    dir: PathBuf,
    index: Mutex<BTreeMap<u64, BookKind>>,
    /// 每次 `clear` 加一；登出前開始的下載不准在登出後存進來
    round: AtomicU64,
    /// 每本讀到哪（這台記的那份）
    places: Places,
    /// 各頁上次拿到的內容
    kept: Arc<Kept>,
    /// 我的單字：清單、還沒送的、複習到哪
    words: Words,
}

/// 下載中的暫存檔；`commit` 之前掉了（下載失敗、超過上限）就刪掉
pub struct Pending {
    file: Option<File>,
    tmp: PathBuf,
    id: u64,
    kind: BookKind,
    written: u64,
    round: u64,
}

static SEQ: AtomicU64 = AtomicU64::new(0);

impl BookCache {
    /// 建資料夾（700）、讀對照表、清掉上次沒下載完的暫存檔
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        for e in fs::read_dir(&dir)?.flatten() {
            if e.file_name().to_string_lossy().ends_with(".part") {
                let _ = fs::remove_file(e.path());
            }
        }
        let index = match fs::read(dir.join(INDEX)) {
            Ok(b) => parse_index(&b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e),
        };
        Ok(BookCache {
            places: Places::open(&dir),
            words: Words::open(&dir),
            kept: Arc::new(Kept::new(&dir)),
            dir,
            index: Mutex::new(index),
            round: AtomicU64::new(0),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn places(&self) -> &Places {
        &self.places
    }

    pub fn words(&self) -> &Words {
        &self.words
    }

    pub fn kept(&self) -> &Arc<Kept> {
        &self.kept
    }

    /// 開一個暫存檔給下載寫；寫完交給 `commit`
    pub fn begin(&self, id: u64, kind: BookKind) -> io::Result<Pending> {
        if !valid_id(id) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "書的 id 不對"));
        }
        let round = self.round.load(Ordering::SeqCst);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self.dir.join(format!(
            "{id}.{}.{}-{n}.part",
            kind.ext(),
            std::process::id()
        ));
        let file = create_private(&tmp)?;
        Ok(Pending {
            file: Some(file),
            tmp,
            id,
            kind,
            written: 0,
            round,
        })
    }

    /// 下載完成：寫進磁碟、改名成 `<id>.<副檔名>`、登記到對照表。同一本再下載一次就換掉舊的。
    pub fn commit(&self, mut p: Pending) -> io::Result<PathBuf> {
        p.file
            .as_ref()
            .expect("commit 之前檔案一定還在")
            .sync_all()?;
        let dest = self.path_of(p.id, p.kind);
        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        // 跟 clear 在同一把鎖底下比：下載途中登出過，就丟掉（p 掉了暫存檔跟著刪）
        if p.round != self.round.load(Ordering::SeqCst) {
            return Err(io::Error::other("下載途中登出了，這本不存"));
        }
        drop(p.file.take());
        // 同一本換了格式：舊檔拿掉
        if let Some(old) = index.get(&p.id).filter(|&&k| k != p.kind) {
            let _ = fs::remove_file(self.path_of(p.id, *old));
        }
        fs::rename(&p.tmp, &dest)?;
        index.insert(p.id, p.kind);
        self.write_index(&index)?;
        Ok(dest)
    }

    /// 對照表裡有、檔案也還在的那本：檔案路徑和種類（檔案被刪了就當沒下載，會重抓）
    pub fn get(&self, id: u64) -> Option<(PathBuf, BookKind)> {
        let kind = *self
            .index
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)?;
        let path = self.path_of(id, kind);
        path.is_file().then_some((path, kind))
    }

    /// 登出：刪掉所有下載過的書、讀到哪、單字和各頁上次的內容（資料夾留著）
    pub fn clear(&self) -> io::Result<()> {
        // 先加：刪檔中途出錯，下載中的那本也不准再存進來
        self.round.fetch_add(1, Ordering::SeqCst);
        let kept = self.kept.clear();
        let places = self.places.clear();
        let words = self.words.clear();
        self.clear_but(None).and(places).and(kept).and(words)
    }

    /// 設定頁「清掉」：開著（或正在下載）的那本留著，其他都刪；要看時再下載
    pub fn clear_but(&self, keep: Option<u64>) -> io::Result<()> {
        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        for (&id, &kind) in index.iter().filter(|(&id, _)| Some(id) != keep) {
            match fs::remove_file(self.path_of(id, kind)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        index.retain(|&id, _| Some(id) == keep);
        self.write_index(&index)
    }

    /// 下載過幾本、共多少 byte（設定頁）
    pub fn usage(&self) -> (usize, u64) {
        let index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        index
            .iter()
            .filter_map(|(&id, &k)| fs::metadata(self.path_of(id, k)).ok())
            .fold((0, 0), |(n, b), m| (n + 1, b + m.len()))
    }

    fn path_of(&self, id: u64, kind: BookKind) -> PathBuf {
        self.dir.join(format!("{id}.{}", kind.ext()))
    }

    fn write_index(&self, index: &BTreeMap<u64, BookKind>) -> io::Result<()> {
        let map: serde_json::Map<String, serde_json::Value> = index
            .iter()
            .map(|(id, k)| (id.to_string(), k.ext().into()))
            .collect();
        replace(&self.dir.join(INDEX), |f| {
            f.write_all(serde_json::Value::Object(map).to_string().as_bytes())?;
            f.sync_all()
        })
    }
}

/// 先寫暫存檔（600）再改名，寫到一半掛掉也不會留下壞的
pub(crate) fn replace(
    dest: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(format!(
        ".{}-{}.part",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = PathBuf::from(tmp);
    let mut f = create_private(&tmp)?;
    let done = write(&mut f);
    drop(f);
    let done = done.and_then(|()| fs::rename(&tmp, dest));
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

/// `{"<id>":"pdf"|"epub", …}`；壞掉的整份當空的（快取，再下載就好），不對的項目跳過
fn parse_index(b: &[u8]) -> BTreeMap<u64, BookKind> {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(b) else {
        return BTreeMap::new();
    };
    map.iter()
        .filter_map(|(id, k)| Some((parse_id(id)?, BookKind::from_ext(k.as_str()?)?)))
        .collect()
}

fn create_private(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

impl Write for Pending {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written + buf.len() as u64 > MAX_BOOK_BYTES {
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, "書檔超過上限"));
        }
        let n = self
            .file
            .as_mut()
            .expect("commit 之前檔案一定還在")
            .write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().expect("commit 之前檔案一定還在").flush()
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.tmp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nook-cache-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn ids() {
        assert_eq!(parse_id("1"), Some(1));
        assert_eq!(parse_id("999999999999"), Some(MAX_ID));
        for bad in [
            "",
            "0",
            "007",
            "1000000000000",
            "abc",
            "1a",
            "-1",
            "+1",
            " 1",
            "../1",
            "1.pdf",
            "１",
        ] {
            assert_eq!(parse_id(bad), None, "{bad:?} 不該是 id");
        }
    }

    #[test]
    fn begin_commit_get() {
        let d = temp("flow");
        let c = BookCache::open(d.join("books")).unwrap();
        assert!(c.get(42).is_none());
        let mut p = c.begin(42, BookKind::Pdf).unwrap();
        p.write_all(b"%PDF-1.4 test").unwrap();
        // 還沒 commit：查不到，最後的檔名也還不在
        assert!(c.get(42).is_none());
        assert!(!d.join("books/42.pdf").exists());
        let path = c.commit(p).unwrap();
        assert_eq!(c.get(42), Some((path.clone(), BookKind::Pdf)));
        assert_eq!(fs::read(&path).unwrap(), b"%PDF-1.4 test");

        // 重開：對照表從 index.json 讀回來
        drop(c);
        let c = BookCache::open(d.join("books")).unwrap();
        assert_eq!(c.get(42), Some((path.clone(), BookKind::Pdf)));

        // 同一本換成 epub：舊檔拿掉
        let mut p = c.begin(42, BookKind::Epub).unwrap();
        p.write_all(b"PK").unwrap();
        let epub = c.commit(p).unwrap();
        assert_eq!(c.get(42), Some((epub, BookKind::Epub)));
        assert!(!path.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&d.join("books")), 0o700);
            assert_eq!(mode(&d.join("books/42.epub")), 0o600);
            assert_eq!(mode(&d.join("books/index.json")), 0o600);
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn clear_removes_books() {
        let d = temp("clear");
        let c = BookCache::open(&d).unwrap();
        for (id, k) in [(1, BookKind::Pdf), (2, BookKind::Epub)] {
            let mut p = c.begin(id, k).unwrap();
            p.write_all(b"x").unwrap();
            c.commit(p).unwrap();
        }
        assert_eq!(c.usage(), (2, 2));
        c.clear_but(Some(2)).unwrap();
        assert!(c.get(1).is_none() && c.get(2).is_some());
        assert_eq!(c.usage(), (1, 1));
        c.clear().unwrap();
        assert!(c.get(1).is_none() && c.get(2).is_none());
        assert!(!d.join("1.pdf").exists() && !d.join("2.epub").exists());
        // 重開也是空的
        assert!(BookCache::open(&d).unwrap().get(1).is_none());
    }

    #[test]
    fn missing_file_means_not_cached() {
        let d = temp("missing");
        let c = BookCache::open(&d).unwrap();
        let mut p = c.begin(5, BookKind::Epub).unwrap();
        p.write_all(b"PK").unwrap();
        let path = c.commit(p).unwrap();
        assert!(c.get(5).is_some());
        fs::remove_file(path).unwrap();
        assert!(c.get(5).is_none(), "檔案被刪了要重抓，不是回 404");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn download_started_before_sign_out_is_not_kept() {
        let d = temp("round");
        let c = BookCache::open(&d).unwrap();
        let mut p = c.begin(3, BookKind::Pdf).unwrap();
        p.write_all(b"%PDF").unwrap();
        c.clear().unwrap();
        assert!(c.commit(p).is_err());
        assert!(c.get(3).is_none() && !d.join("3.pdf").exists());
        let part = fs::read_dir(&d)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".part"));
        assert!(!part, "暫存檔要刪掉");
        // 登出後新開始的照常存
        let mut p = c.begin(3, BookKind::Pdf).unwrap();
        p.write_all(b"%PDF").unwrap();
        c.commit(p).unwrap();
        assert!(c.get(3).is_some());
    }

    #[test]
    fn dropped_download_leaves_nothing() {
        let d = temp("drop");
        let c = BookCache::open(&d).unwrap();
        let mut p = c.begin(7, BookKind::Epub).unwrap();
        p.write_all(b"half").unwrap();
        drop(p);
        assert!(c.get(7).is_none());
        let left: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(left.is_empty(), "留下了 {left:?}");
        // 上次沒清掉的暫存檔，open 時清
        fs::write(d.join("9.pdf.1-1.part"), b"x").unwrap();
        drop(c);
        let _c = BookCache::open(&d).unwrap();
        assert!(!d.join("9.pdf.1-1.part").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn rejects_bad_ids_and_oversize() {
        let d = temp("bad");
        let c = BookCache::open(&d).unwrap();
        assert!(c.begin(0, BookKind::Pdf).is_err());
        assert!(c.begin(MAX_ID + 1, BookKind::Pdf).is_err());
        let mut p = c.begin(1, BookKind::Pdf).unwrap();
        p.written = MAX_BOOK_BYTES - 1;
        assert!(p.write(b"ab").is_err());
        drop(p);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn index_only_takes_valid_entries() {
        let m = parse_index(
            br#"{"1":"pdf","2":"epub","abc":"pdf","3":"exe","../4":"pdf","5":1,"0":"pdf"}"#,
        );
        assert_eq!(
            m.into_iter().collect::<Vec<_>>(),
            vec![(1, BookKind::Pdf), (2, BookKind::Epub)]
        );
        assert!(parse_index(b"not json").is_empty());
        assert!(parse_index(b"[1]").is_empty());
    }
}
