//! 頁裡、回答裡的 `檔案:行號`、`文件.pdf 第 12 頁` → 這台電腦上的那個檔（#921）。
//! 只認使用者親手放行過的資料夾（呼叫的人先篩好）。先看字串、再碰磁碟：查 `\\\\主機\\…` 有沒有這個檔，
//! Windows 就可能把登入憑證送過去；來源裡的捷徑一律不跟（可能指到網路上），開頁時就會查，不等人點。

use std::fs;
use std::io::Read;
use std::path::PathBuf;

use crate::sources::Source;

const MAX: u64 = 4 * 1024 * 1024;
/// 一行最多幾個字：壓成一行的 js、json 整行排字會卡住畫面
const LINE: usize = 2000;

/// 放行過的來源；打不開的（資料夾搬走了）不在裡面
#[derive(Debug, Clone, Default)]
pub struct Origins(Vec<Root>);

#[derive(Debug, Clone)]
struct Root {
    name: String,
    /// 清單裡寫的路徑，只拿來比字
    path: String,
    real: PathBuf,
}

/// 找到的檔和要看的那一段（行，文件是頁；從 1 起）
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub file: PathBuf,
    /// `<來源>/<檔>`，給人看
    pub name: String,
    pub from: usize,
    pub to: usize,
}

impl Spot {
    /// 真的是 PDF（看真的檔名和檔頭）：這種才交給系統的程式開
    pub fn pdf(&self) -> bool {
        let mut head = [0; 4];
        (self.file.extension()).is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
            && fs::File::open(&self.file).is_ok_and(|mut f| f.read_exact(&mut head).is_ok())
            && head == *b"%PDF"
    }

    fn url(&self) -> String {
        format!("src:{}#{}-{}", self.name, self.from, self.to)
    }
}

impl Origins {
    pub fn new<'a>(list: impl IntoIterator<Item = &'a Source>) -> Origins {
        let root = |s: &Source| {
            Some(Root {
                name: s.name.clone(),
                path: s.path.trim_end_matches('/').to_owned(),
                real: fs::canonicalize(&s.path).ok()?,
            })
        };
        Origins(list.into_iter().filter_map(root).collect())
    }

    /// 這一頁（`<來源>/<單元>`）的來源資料夾這台有沒有：有才能說「找不到檔」
    pub fn has(&self, slug: &str) -> bool {
        self.0.iter().any(|r| of(slug, &r.name))
    }

    /// `slug` 是寫著它的那一頁：先當那個來源的檔找，沒有再找別的，兩個來源都有就不猜
    fn find(&self, slug: &str, path: &str) -> Option<(String, PathBuf)> {
        let path = path.replace('\\', "/");
        // 她有時寫整條路徑：開頭就是那個來源的，拿掉再照相對路徑看
        for r in &self.0 {
            if let Some(rel) = path.strip_prefix(&r.path).and_then(|p| p.strip_prefix('/')) {
                return r.get(rel);
            }
        }
        let at = |r: &Root| {
            r.get(&path)
                .or_else(|| r.get(path.strip_prefix(&r.name)?.strip_prefix('/')?))
        };
        if let Some(hit) = (self.0.iter()).filter(|r| of(slug, &r.name)).find_map(at) {
            return Some(hit);
        }
        let mut hits = self.0.iter().filter_map(at);
        let first = hits.next()?;
        hits.next().is_none().then_some(first)
    }

    /// `src/eval.c:12-18`、`手冊.pdf 第 12 頁`
    pub fn spot(&self, slug: &str, text: &str) -> Option<Spot> {
        let (path, from, to) = split(text.trim())?;
        let (name, file) = self.find(slug, path)?;
        Some(Spot {
            file,
            name,
            from,
            to,
        })
    }

    /// 頁首 `source_refs` 的一項；沒寫行號的從頭看。回連結
    pub fn link(&self, slug: &str, path: &str, lines: &str) -> Option<String> {
        let (name, file) = self.find(slug, path)?;
        let (from, to) = nums(lines).unwrap_or((1, 1));
        let s = Spot {
            file,
            name,
            from,
            to,
        };
        Some(s.url())
    }

    /// 點了 `src:` 連結：重找一次，檔可能剛被搬走
    pub fn open(&self, url: &str) -> Option<Spot> {
        let (path, at) = url.strip_prefix("src:")?.rsplit_once('#')?;
        let (from, to) = nums(at)?;
        let (name, file) =
            (self.0.iter()).find_map(|r| r.get(path.strip_prefix(&r.name)?.strip_prefix('/')?))?;
        Some(Spot {
            file,
            name,
            from,
            to,
        })
    }

    /// 內文裡找得到檔的 `檔案:行號` 換成連結；程式碼區塊、已經是連結的不動
    pub fn mark(&self, slug: &str, md: &str) -> String {
        if self.0.is_empty() {
            return md.to_owned();
        }
        let mut out = String::with_capacity(md.len());
        let mut fence: Option<&str> = None;
        for line in md.split_inclusive('\n') {
            let t = line.trim_start();
            let mark = ["```", "~~~"].into_iter().find(|f| t.starts_with(f));
            match (fence, mark) {
                (None, Some(f)) => fence = Some(f),
                (Some(a), Some(b)) if a == b => fence = None,
                (None, None) => {
                    self.line(slug, line, &mut out);
                    continue;
                }
                _ => {}
            }
            out.push_str(line);
        }
        out
    }

    fn line(&self, slug: &str, line: &str, out: &mut String) {
        let link = |text: &str| Some(format!("[`{text}`](<{}>)", self.spot(slug, text)?.url()));
        let mut rest = line;
        while let Some(c) = rest.chars().next() {
            let n = match c {
                '`' => {
                    let ticks = rest.len() - rest.trim_start_matches('`').len();
                    let end = rest[ticks..].find(&rest[..ticks]);
                    match end {
                        Some(e) => {
                            let inner = &rest[ticks..ticks + e];
                            let all = ticks * 2 + e;
                            let l = (ticks == 1).then(|| link(inner)).flatten();
                            out.push_str(l.as_deref().unwrap_or(&rest[..all]));
                            rest = &rest[all..];
                            continue;
                        }
                        None => ticks,
                    }
                }
                '[' => rest.find("](").map_or(1, |i| {
                    let close = if rest[i + 2..].starts_with('<') {
                        ">)"
                    } else {
                        ")"
                    };
                    rest[i..].find(close).map_or(1, |e| i + e + close.len())
                }),
                '<' => rest.find('>').map_or(1, |i| i + 1),
                c if word(c) => {
                    let n = rest.find(|c| !word(c)).unwrap_or(rest.len());
                    let w = rest[..n].trim_end_matches(['.', ':', '-', ',']);
                    if let Some(l) = link(w) {
                        out.push_str(&l);
                        rest = &rest[w.len()..];
                        continue;
                    }
                    n
                }
                c => c.len_utf8(),
            };
            out.push_str(&rest[..n]);
            rest = &rest[n..];
        }
    }

    /// 讀來當文字看：一行一個，看不到的控制字元和改方向的字元拿掉，太長的行截掉寫「…」
    pub fn read(spot: &Spot) -> Result<Vec<String>, String> {
        let bad = |e: std::io::Error| format!("讀不到 {}：{e}", spot.name);
        let f = fs::File::open(&spot.file).map_err(bad)?;
        let mut b = Vec::new();
        f.take(MAX + 1).read_to_end(&mut b).map_err(bad)?;
        if b.len() as u64 > MAX {
            return Err(format!("{} 太大（超過 4MB），請用編輯器開", spot.name));
        }
        if b.contains(&0) {
            return Err(format!("{} 不是文字檔", spot.name));
        }
        let s = String::from_utf8_lossy(&b);
        Ok(s.trim_start_matches('\u{feff}')
            .lines()
            .map(|l| {
                // 先截再換，不為一行 4MB 的檔多抄一份
                let (l, more) = match l.char_indices().nth(LINE) {
                    Some((i, _)) => (&l[..i], "…"),
                    None => (l, ""),
                };
                l.replace('\t', "    ")
                    .chars()
                    .filter(|c| {
                        !c.is_control()
                            && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    })
                    .chain(more.chars())
                    .collect()
            })
            .collect())
    }
}

/// 頁 `slug` 是不是來源 `name` 的
fn of(slug: &str, name: &str) -> bool {
    slug.strip_prefix(name)
        .is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

impl Root {
    /// 這個來源裡的一個檔；`rel` 只收一般的相對路徑
    fn get(&self, rel: &str) -> Option<(String, PathBuf)> {
        let plain = |p: &str| !p.is_empty() && !p.starts_with('.') && !p.ends_with(['.', ' ']);
        if !rel.split('/').all(plain)
            || rel.contains(|c: char| c.is_control() || "\\:<>#".contains(c))
            || secret(rel)
        {
            return None;
        }
        // 一層一層看，碰到捷徑就停，後面的不查
        let mut at = self.real.clone();
        for p in rel.split('/') {
            at.push(p);
            if fs::symlink_metadata(&at).ok()?.is_symlink() {
                return None;
            }
        }
        let real = fs::canonicalize(at).ok()?;
        let rel = real.strip_prefix(&self.real).ok()?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        if secret(&rel) || !real.is_file() {
            return None;
        }
        Some((format!("{}/{rel}", self.name), real))
    }
}

/// 金鑰、密碼檔：跟 nook_herdr::access 擋她讀的同一份名單；這裡不分大小寫，那邊的規則照大小寫比
fn secret(rel: &str) -> bool {
    let n = rel.rsplit('/').next().unwrap_or(rel).to_lowercase();
    [".env", "id_rsa", "id_ed25519"]
        .iter()
        .any(|p| n.starts_with(p))
        || [".pem", ".key", ".pfx", ".p12"]
            .iter()
            .any(|e| n.ends_with(e))
}

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '\\' | '+' | ':')
}

/// 檔名和那一段：`a.c:12-18`、`a.pdf 第 12-13 頁`、`a.pdf:12`
fn split(s: &str) -> Option<(&str, usize, usize)> {
    if let Some((path, n)) = s.strip_suffix('頁').and_then(|s| s.rsplit_once('第')) {
        let (a, b) = nums(n)?;
        return Some((path.trim(), a, b));
    }
    let (path, n) = s.rsplit_once(':')?;
    let (a, b) = nums(n)?;
    Some((path, a, b))
}

/// `12`、`12-18`、`12–18`；有別的字就不是
fn nums(s: &str) -> Option<(usize, usize)> {
    let n = |s: &str| s.trim().parse::<usize>().ok().filter(|n| *n > 0);
    match s.split_once(['-', '–']) {
        Some((a, b)) => {
            let (a, b) = (n(a)?, n(b)?);
            Some((a, b.max(a)))
        }
        None => n(s).map(|a| (a, a)),
    }
}
