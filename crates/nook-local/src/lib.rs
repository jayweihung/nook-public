//! 這台電腦上的 Wiki（#921）：一個放 `.md` 的資料夾，由本機的 agent 寫，Nook 直接讀來顯示。
//! 裡面可能是公司的文件和程式碼，不能離開這台，所以這個 crate 沒有任何相依、不連網；錯誤訊息只給畫面看，不寫 log。
//!
//! 只讀選的資料夾裡的 `.md` 和圖：不跟捷徑、連結（Windows 的 junction 也算）跑出去，`.` 開頭的（.git、.env、.obsidian）不看。

pub mod front;
pub mod origin;
pub mod sources;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use front::Front;

/// 一頁、一張圖最多讀多大；整個資料夾最多幾頁、幾層
const MAX_PAGE: u64 = 2 * 1024 * 1024;
const MAX_IMG: u64 = 8 * 1024 * 1024;
const MAX_PAGES: usize = 10_000;
const MAX_DEPTH: usize = 16;
/// 搜尋最多回幾筆
const MAX_HITS: usize = 50;

/// 選好的 Wiki 資料夾
#[derive(Debug, Clone)]
pub struct Vault {
    /// 解開連結之後的真路徑；讀每個檔之前都比對還在這底下
    root: PathBuf,
}

/// 清單上的一頁
#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub title: String,
    pub tags: Vec<String>,
    /// 相對路徑，用 `/` 分，大小寫照原檔（`calc/index.md`）
    pub file: String,
    /// 內文裡的 `[[目標]]`（去掉小節和顯示的字）
    links: Vec<String>,
    /// 檔案的大小和修改時間：沒變就不重讀
    stamp: (u64, Option<SystemTime>),
}

/// 整個資料夾的頁
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Index {
    /// 頁名（`a/b/index.md` 是 `a/b`，首頁是空字串）→ 那頁
    pub pages: BTreeMap<String, Meta>,
    /// 頁名 → 連到它的頁
    back: HashMap<String, Vec<String>>,
    /// 小寫的頁名、檔名 → 頁名（`[[連結]]` 不分大小寫）
    names: HashMap<String, String>,
    /// 太多頁，後面的沒列
    pub cut: bool,
}

/// 打開的一頁
#[derive(Debug, Clone)]
pub struct Page {
    pub slug: String,
    pub title: String,
    pub front: Front,
    /// 內文（frontmatter、重複的大標題拿掉，換行都是 `\n`）
    pub markdown: String,
    /// `[[目標]]` → 頁名；找不到是 None
    pub targets: HashMap<String, Option<String>>,
    /// 連到這頁的（頁名、標題）
    pub backlinks: Vec<(String, String)>,
    /// 這頁的資料夾，圖的相對路徑從這裡算
    pub dir: String,
}

/// 搜尋結果
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub slug: String,
    pub title: String,
    pub snippet: String,
}

impl Vault {
    /// 開一個已經有的資料夾
    pub fn open(dir: &Path) -> Result<Vault, String> {
        let root = fs::canonicalize(dir).map_err(|e| format!("打不開這個資料夾：{e}"))?;
        if !root.is_dir() {
            return Err("這不是資料夾".into());
        }
        Ok(Vault { root })
    }

    /// 沒有就建，放一份空的來源清單。會自動同步到網路的地方不建：內容不能離開這台
    pub fn create(dir: &Path) -> Result<Vault, String> {
        if let Some(who) = synced(dir) {
            return Err(format!("這個資料夾在 {who} 裡，會自動傳到網路上，請換一個"));
        }
        fs::create_dir_all(dir).map_err(|e| format!("建不了資料夾：{e}"))?;
        let v = Vault::open(dir)?;
        // 連結指到會同步的地方也算
        if let Some(who) = synced(&v.root) {
            return Err(format!("這個資料夾在 {who} 裡，會自動傳到網路上，請換一個"));
        }
        sources::init(&v)?;
        Ok(v)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 給人看的路徑：Windows 的 `\\?\` 開頭拿掉
    pub fn shown(&self) -> String {
        shown(&self.root)
    }

    /// 走一遍資料夾；`old` 是上次的，檔案沒變的頁不重讀。背景執行緒叫
    pub fn scan(&self, old: Option<&Index>) -> Index {
        let prev: HashMap<&str, &Meta> = old
            .iter()
            .flat_map(|i| i.pages.values())
            .map(|m| (m.file.as_str(), m))
            .collect();
        let mut out = Index::default();
        let mut dirs = vec![(self.root.clone(), String::new(), 0usize)];
        while let Some((dir, rel, depth)) = dirs.pop() {
            let Ok(list) = fs::read_dir(&dir) else {
                continue;
            };
            for e in list.flatten() {
                let Ok(name) = e.file_name().into_string() else {
                    continue;
                };
                // DirEntry::file_type 不跟連結，連結和 junction 在這裡就不收
                let Ok(kind) = e.file_type() else { continue };
                if name.starts_with('.') || name == "node_modules" || kind.is_symlink() {
                    continue;
                }
                let path = join(&rel, &name);
                if kind.is_dir() {
                    if depth < MAX_DEPTH {
                        dirs.push((e.path(), path, depth + 1));
                    }
                    continue;
                }
                if !kind.is_file() || !is_md(&name) || path == sources::FILE {
                    continue;
                }
                if out.pages.len() >= MAX_PAGES {
                    out.cut = true;
                    continue;
                }
                let stamp = (e.metadata()).map_or((0, None), |m| (m.len(), m.modified().ok()));
                let meta = match prev.get(path.as_str()) {
                    Some(m) if m.stamp == stamp && stamp.1.is_some() => (*m).clone(),
                    _ => {
                        let Ok(text) = self.text(&path) else { continue };
                        let (front, body) = front::split(&text);
                        Meta {
                            title: title(&front, body, &path),
                            tags: front.tags,
                            links: wiki_links(body),
                            file: path.clone(),
                            stamp,
                        }
                    }
                };
                let slug = slug_of(&path);
                // `calc.md` 和 `calc/index.md` 都有：資料夾的那頁用 calc，另一個寫全名
                match out.pages.get(&slug) {
                    None => {
                        out.pages.insert(slug, meta);
                    }
                    Some(had) => {
                        let index_first = !had.file.to_lowercase().ends_with("index.md");
                        let (keep, other) = if index_first {
                            (meta, had.clone())
                        } else {
                            (had.clone(), meta)
                        };
                        out.pages.insert(other.file.clone(), other);
                        out.pages.insert(slug, keep);
                    }
                }
            }
        }
        out.link();
        out
    }

    /// 讀一頁
    pub fn page(&self, idx: &Index, slug: &str) -> Result<Page, String> {
        let meta = idx.pages.get(slug).ok_or("找不到這頁")?;
        let text = self
            .text(&meta.file)
            .map_err(|e| format!("讀不到這頁：{e}"))?;
        let (front, body) = front::split(&text);
        let title = title(&front, body, &meta.file);
        let dir = meta.file.rsplit_once('/').map_or("", |(d, _)| d).to_owned();
        let targets = idx.targets(body, &dir);
        let backlinks = idx
            .back
            .get(slug)
            .into_iter()
            .flatten()
            .filter_map(|s| Some((s.clone(), idx.pages.get(s)?.title.clone())))
            .collect();
        Ok(Page {
            slug: slug.to_owned(),
            markdown: drop_title(body, &title).to_owned(),
            title,
            front,
            targets,
            backlinks,
            dir,
        })
    }

    /// 頁裡的圖：`rel` 是從 Wiki 資料夾算起的路徑
    pub fn image(&self, rel: &str) -> io::Result<Vec<u8>> {
        self.read(rel, MAX_IMG)
    }

    /// 每個字都要有（空白分開），標題有的排前面。背景執行緒叫
    pub fn search(&self, idx: &Index, query: &str) -> Vec<Found> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(bool, Found)> = Vec::new();
        for (slug, m) in &idx.pages {
            let title = m.title.to_lowercase();
            let in_title = words.iter().all(|w| title.contains(w));
            let Ok(text) = self.text(&m.file) else {
                continue;
            };
            let body = front::split(&text).1;
            let low = body.to_lowercase();
            if !in_title && !words.iter().all(|w| low.contains(w) || title.contains(w)) {
                continue;
            }
            hits.push((
                in_title,
                Found {
                    slug: slug.clone(),
                    title: m.title.clone(),
                    snippet: snippet(body, &words),
                },
            ));
        }
        hits.sort_by_key(|(t, _)| !t);
        hits.truncate(MAX_HITS);
        hits.into_iter().map(|(_, f)| f).collect()
    }

    fn text(&self, rel: &str) -> io::Result<String> {
        let b = self.read(rel, MAX_PAGE)?;
        let s = String::from_utf8_lossy(&b);
        Ok(s.trim_start_matches('\u{feff}').replace("\r\n", "\n"))
    }

    /// 讀資料夾裡的一個檔：路徑不能往上跳，解開連結後還要在這個資料夾裡
    fn read(&self, rel: &str, max: u64) -> io::Result<Vec<u8>> {
        let bad = || io::Error::new(io::ErrorKind::PermissionDenied, "不在 Wiki 資料夾裡");
        let p = Path::new(rel);
        let plain = p.components().all(|c| match c {
            Component::Normal(s) => !s.to_string_lossy().starts_with('.'),
            _ => false,
        });
        if rel.is_empty() || !plain {
            return Err(bad());
        }
        let real = fs::canonicalize(self.root.join(p))?;
        if !real.starts_with(&self.root) {
            return Err(bad());
        }
        let f = fs::File::open(real)?;
        if !f.metadata()?.is_file() {
            return Err(bad());
        }
        let mut out = Vec::new();
        f.take(max + 1).read_to_end(&mut out)?;
        if out.len() as u64 > max {
            return Err(io::Error::other("檔案太大"));
        }
        Ok(out)
    }
}

impl Index {
    /// 頁都收完之後：名字對照表、誰連到誰
    fn link(&mut self) {
        for (slug, m) in &self.pages {
            let full = m.file.strip_suffix(".md").unwrap_or(&m.file);
            for k in [slug.as_str(), full] {
                self.names.insert(k.to_lowercase(), slug.clone());
            }
        }
        // 只寫檔名的（Obsidian 預設這樣寫）：同名的有兩頁就不猜
        let mut leaves: HashMap<String, Option<String>> = HashMap::new();
        for slug in self.pages.keys().filter(|s| s.contains('/')) {
            let leaf = slug.rsplit('/').next().unwrap_or(slug).to_lowercase();
            leaves
                .entry(leaf)
                .and_modify(|v| *v = None)
                .or_insert_with(|| Some(slug.clone()));
        }
        for (leaf, slug) in leaves {
            if let Some(slug) = slug {
                self.names.entry(leaf).or_insert(slug);
            }
        }
        let mut back: HashMap<String, Vec<String>> = HashMap::new();
        for (slug, m) in &self.pages {
            let dir = m.file.rsplit_once('/').map_or("", |(d, _)| d);
            for t in &m.links {
                if let Some(to) = self.resolve(t, dir).filter(|to| to != slug) {
                    let v = back.entry(to).or_default();
                    if v.last() != Some(slug) && !v.contains(slug) {
                        v.push(slug.clone());
                    }
                }
            }
        }
        self.back = back;
    }

    /// 內文裡每個 `[[目標]]` 是哪頁；找不到是 None
    pub fn targets(&self, body: &str, dir: &str) -> HashMap<String, Option<String>> {
        (wiki_links(body).into_iter())
            .map(|t| {
                let got = self.resolve(&t, dir);
                (t, got)
            })
            .collect()
    }

    /// `[[目標]]` 是哪頁：先照整條路徑，再照同一個資料夾，再照檔名
    pub fn resolve(&self, target: &str, dir: &str) -> Option<String> {
        let t = target.trim().trim_matches('/').to_lowercase();
        let t = t.strip_suffix(".md").unwrap_or(&t);
        if t.is_empty() {
            return None;
        }
        if t == "index" {
            return self
                .names
                .get(&join(&dir.to_lowercase(), "index"))
                .or_else(|| self.names.get("index"))
                .cloned();
        }
        // 同資料夾的優先只在沒寫資料夾時：`[[index]]` 之外的短名，隔壁那頁比別處同名的更可能是它
        if !t.contains('/') && !dir.is_empty() {
            if let Some(s) = self.names.get(&join(&dir.to_lowercase(), t)) {
                return Some(s.clone());
            }
        }
        self.names
            .get(t)
            .or_else(|| self.names.get(&join(&dir.to_lowercase(), t)))
            .cloned()
    }
}

/// 會自動同步到網路的資料夾，回是哪一家
pub fn synced(p: &Path) -> Option<&'static str> {
    const WHO: &[(&str, &str)] = &[
        ("onedrive", "OneDrive"),
        ("dropbox", "Dropbox"),
        ("google drive", "Google 雲端硬碟"),
        ("googledrive", "Google 雲端硬碟"),
        ("mobile documents", "iCloud"),
        ("icloud", "iCloud"),
        ("cloudstorage", "雲端硬碟"),
    ];
    p.components().find_map(|c| {
        let s = c.as_os_str().to_string_lossy().to_lowercase();
        WHO.iter().find(|(k, _)| s.starts_with(k)).map(|(_, w)| *w)
    })
}

/// 給人看、寫進清單的路徑
pub fn shown(p: &Path) -> String {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\UNC\") {
        Some(r) => format!(r"\\{r}"),
        None => s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned(),
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn is_md(name: &str) -> bool {
    name.len() > 3 && name.to_lowercase().ends_with(".md")
}

/// `calc/index.md` → `calc`、`index.md` → 空字串、`calc/a.md` → `calc/a`
fn slug_of(file: &str) -> String {
    let s = &file[..file.len() - 3];
    let low = s.to_lowercase();
    if low == "index" {
        String::new()
    } else if low.ends_with("/index") {
        s[..s.len() - 6].to_owned()
    } else {
        s.to_owned()
    }
}

/// 標題：frontmatter 的，沒有用第一個 `# 標題`，再沒有用檔名（index.md 用資料夾名）
fn title(front: &Front, body: &str, file: &str) -> String {
    if !front.title.is_empty() {
        return front.title.clone();
    }
    let h1 = body
        .lines()
        .find(|l| !l.trim().is_empty())
        .and_then(|l| l.strip_prefix("# "))
        .map(str::trim)
        .filter(|t| !t.is_empty());
    if let Some(t) = h1 {
        return t.to_owned();
    }
    match slug_of(file).rsplit('/').next() {
        Some("") | None => "首頁".into(),
        Some(s) => s.to_owned(),
    }
}

/// 內文第一行就是頁名時拿掉（畫面自己會畫在最上面）
fn drop_title<'a>(body: &'a str, title: &str) -> &'a str {
    let md = body.trim_start();
    let (first, rest) = md.split_once('\n').unwrap_or((md, ""));
    if first.strip_prefix("# ").map(str::trim) == Some(title) {
        rest.trim_start_matches('\n')
    } else {
        body
    }
}

/// 內文裡每個 `[[目標#小節|字]]` 的目標，不重複；程式碼區塊裡的不算。鍵要跟 nook_core::wiki::prepare 查的一樣
fn wiki_links(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut fenced = false;
    for line in body.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if fenced {
            continue;
        }
        let mut rest = line;
        while let Some(i) = rest.find("[[") {
            let Some(j) = rest[i + 2..].find("]]") else {
                break;
            };
            let inner = &rest[i + 2..i + 2 + j];
            let t = inner.split(['|', '#']).next().unwrap_or("").trim();
            if !t.is_empty() && !out.iter().any(|o| o == t) {
                out.push(t.to_owned());
            }
            rest = &rest[i + 2 + j + 2..];
        }
    }
    out
}

/// 第一個找到的字前後一小段
fn snippet(body: &str, words: &[String]) -> String {
    let line = body
        .lines()
        .find(|l| {
            let l = l.to_lowercase();
            !l.starts_with('#') && words.iter().any(|w| l.contains(w))
        })
        .or_else(|| {
            body.lines()
                .find(|l| !l.trim().is_empty() && !l.starts_with(['#', '|', '`']))
        })
        .unwrap_or("")
        .trim();
    let cs: Vec<char> = line.chars().collect();
    let low: String = line.to_lowercase();
    let at = words
        .iter()
        .filter_map(|w| low.find(w.as_str()))
        .min()
        .map_or(0, |b| low[..b].chars().count())
        .min(cs.len());
    let from = at.saturating_sub(30);
    let to = (from + 160).min(cs.len());
    let mut s: String = cs[from..to].iter().collect();
    if from > 0 {
        s.insert(0, '…');
    }
    if to < cs.len() {
        s.push('…');
    }
    s
}
