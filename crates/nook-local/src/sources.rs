//! 來源清單 `sources.md`（#921）：館藏加的本機資料夾和本機編纂整理到哪，兩邊讀寫同一個檔。
//! 一張表，一列一個來源；格式同 local-wiki 技能。編纂可能在表的前後寫字，改的時候只動那一列，其他原樣留著。

use std::fs;
use std::io::Write;
use std::path::Path;

use crate::{shown, Vault};

pub const FILE: &str = "sources.md";
const HEAD: &str = "| 名稱 | 種類 | 路徑 | 版本 | 狀態 | 備註 |";
const RULE: &str = "|---|---|---|---|---|---|";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Code,
    Doc,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Code => "原始碼",
            Kind::Doc => "文件",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Waiting,
    Running,
    Done,
    Off,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Waiting => "等整理",
            State::Running => "整理中",
            State::Done => "整理好",
            State::Off => "停用",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// Wiki 裡這個來源的資料夾名
    pub name: String,
    pub kind: Kind,
    pub path: String,
    pub rev: String,
    pub state: State,
    pub note: String,
}

impl Source {
    fn row(&self) -> String {
        format!(
            "| {} | {} | {} | {} | {} | {} |",
            self.name,
            self.kind.label(),
            self.path,
            self.rev,
            self.state.label(),
            self.note
        )
    }
}

/// 一列 → 來源；表頭、分隔線、少欄的、種類不認得的是 None。狀態不認得當等整理
fn parse_row(line: &str) -> Option<Source> {
    let l = line.trim().strip_prefix('|')?;
    let l = l.strip_suffix('|').unwrap_or(l);
    let c: Vec<&str> = l.split('|').map(str::trim).collect();
    let [name, kind, path, rev, state, note] = c[..] else {
        return None;
    };
    if name.is_empty() || path.is_empty() {
        return None;
    }
    Some(Source {
        kind: match kind {
            "原始碼" => Kind::Code,
            "文件" => Kind::Doc,
            _ => return None,
        },
        state: match state {
            "整理中" => State::Running,
            "整理好" => State::Done,
            "停用" => State::Off,
            _ => State::Waiting,
        },
        name: name.into(),
        path: path.into(),
        rev: rev.into(),
        note: note.into(),
    })
}

pub fn parse(md: &str) -> Vec<Source> {
    md.lines().filter_map(parse_row).collect()
}

/// 讀清單；還沒有這個檔是空的
pub fn load(v: &Vault) -> Result<Vec<Source>, String> {
    Ok(parse(&text(v)?))
}

/// 沒有清單就放一份空的
pub(crate) fn init(v: &Vault) -> Result<(), String> {
    let p = v.root().join(FILE);
    if fs::symlink_metadata(&p).is_ok() {
        return Ok(());
    }
    write(v, &format!("# 來源\n\n{HEAD}\n{RULE}\n"))
}

/// 加一個資料夾：名字用資料夾名，跟別的撞名就加 -2
pub fn add(v: &Vault, kind: Kind, dir: &Path, home: Option<&Path>) -> Result<Source, String> {
    let real = fs::canonicalize(dir).map_err(|e| format!("打不開這個資料夾：{e}"))?;
    if !real.is_dir() {
        return Err("請選一個資料夾".into());
    }
    let home = home.and_then(|h| fs::canonicalize(h).ok());
    if real.parent().is_none() || home.as_ref().is_some_and(|h| h.starts_with(&real)) {
        return Err("這會把整台電腦或整個家目錄都算進去，請選專案那一層".into());
    }
    if real.starts_with(v.root()) || v.root().starts_with(&real) {
        return Err("Wiki 就放在這裡面，來源和 Wiki 要分開放".into());
    }
    let path = slashed(&real);
    if path.contains(['|', '\n', '\r']) {
        return Err("資料夾的路徑裡有清單放不下的字（|），請改名再加".into());
    }
    let md = text(v)?;
    let had = parse(&md);
    if let Some(s) = had.iter().find(|s| same(&s.path, &path)) {
        return Err(format!("這個資料夾加過了，叫「{}」", s.name));
    }
    let leaf = real
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let s = Source {
        name: free_name(&leaf, &had),
        kind,
        path,
        rev: String::new(),
        state: State::Waiting,
        note: String::new(),
    };
    write(v, &insert(&md, &s.row()))?;
    Ok(s)
}

/// 清單裡已經有這個資料夾：回清單寫的路徑
pub fn listed(had: &[Source], dir: &Path) -> Option<String> {
    let real = slashed(&fs::canonicalize(dir).ok()?);
    (had.iter().find(|s| same(&s.path, &real))).map(|s| s.path.clone())
}

/// 清單裡一律用 `/`，Windows 也認得
fn slashed(p: &Path) -> String {
    let s = shown(p);
    if cfg!(windows) {
        s.replace('\\', "/")
    } else {
        s
    }
}

/// 這兩個系統的資料夾名不分大小寫
fn same(a: &str, b: &str) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
}

/// 停用、再開（回到等整理）
pub fn set_state(v: &Vault, name: &str, state: State) -> Result<(), String> {
    edit(v, name, |mut s| {
        s.state = state;
        Some(s)
    })
}

/// 從清單拿掉。整理好的頁和來源本身都不動
pub fn remove(v: &Vault, name: &str) -> Result<(), String> {
    edit(v, name, |_| None)
}

fn edit(v: &Vault, name: &str, f: impl Fn(Source) -> Option<Source>) -> Result<(), String> {
    let md = text(v)?;
    let mut hit = false;
    let mut out = String::with_capacity(md.len());
    for line in md.split_inclusive('\n') {
        match parse_row(line).filter(|s| s.name == name) {
            Some(s) => {
                hit = true;
                if let Some(s) = f(s) {
                    out.push_str(&s.row());
                    out.push('\n');
                }
            }
            None => out.push_str(line),
        }
    }
    if !hit {
        return Err("清單裡找不到這個來源，可能剛被改過".into());
    }
    write(v, &out)
}

/// 新的一列接在表的最後；沒有表就在檔尾開一張
fn insert(md: &str, row: &str) -> String {
    let lines: Vec<&str> = md.lines().collect();
    let head = lines.iter().position(|l| {
        let l: String = l.chars().filter(|c| !c.is_whitespace()).collect();
        l.starts_with("|名稱|種類|路徑|")
    });
    let mut out: Vec<&str> = lines.clone();
    match head {
        Some(h) => {
            let end = (h..lines.len())
                .take_while(|&i| lines[i].trim_start().starts_with('|'))
                .last()
                .unwrap_or(h);
            out.insert(end + 1, row);
            if end == h {
                out.insert(h + 1, RULE);
            }
        }
        None => {
            if !md.trim().is_empty() {
                out.push("");
            }
            out.extend([HEAD, RULE, row]);
        }
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// 資料夾名 → 清單和 Wiki 裡用的名字：連結和檔名放不下的字換成 -
fn free_name(leaf: &str, had: &[Source]) -> String {
    let s: String = leaf
        .chars()
        .map(|c| match c {
            '/' | '\\' | '|' | ':' | '*' | '?' | '"' | '<' | '>' | '#' | '[' | ']' | '^' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect();
    // 開頭的點會被當隱藏的不顯示；結尾的點和空白 Windows 建不了
    let s = s
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    let base = match s.to_lowercase().as_str() {
        "" | "index" | "sources" | "node_modules" => format!("來源{s}"),
        _ => s.to_owned(),
    };
    let taken = |n: &str| {
        had.iter()
            .any(|h| h.name.to_lowercase() == n.to_lowercase())
    };
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|i| format!("{base}-{i}"))
        .find(|n| !taken(n))
        .expect("總有沒用過的號碼")
}

fn text(v: &Vault) -> Result<String, String> {
    if fs::symlink_metadata(v.root().join(FILE)).is_err() {
        return Ok(String::new());
    }
    v.text(FILE).map_err(|e| format!("讀不到來源清單：{e}"))
}

/// 先寫旁邊再換上，寫到一半斷掉不會剩半份。暫存檔 `.` 開頭，掃頁時不看
fn write(v: &Vault, s: &str) -> Result<(), String> {
    let tmp = v.root().join(".sources.md.part");
    // 上次剩的先拿掉再新建：那個位置若是捷徑，不跟著寫到別的檔去
    let _ = fs::remove_file(&tmp);
    (fs::File::create_new(&tmp).and_then(|mut f| f.write_all(s.as_bytes())))
        .and_then(|()| fs::rename(&tmp, v.root().join(FILE)))
        .map_err(|e| format!("寫不了來源清單：{e}"))
}
