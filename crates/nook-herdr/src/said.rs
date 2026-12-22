//! 回答從那一格 Claude 的對話紀錄檔（jsonl）讀。格式不是我們的，看不懂就說看不懂，不猜。
//! 只開檔來讀：不複製、不快取、不寫 log，也不照裡面寫的路徑再去讀別的檔

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use crate::ask::Asked;
use crate::cell::Cell;

/// 從檔尾往前最多讀多少
const TAIL: u64 = 4 * 1024 * 1024;
/// Claude 記進紀錄時前後會加「Another Claude session sent a message…」那一段（2.1.354 約 580 字），留到這麼多；
/// 再多就是別的話剛好引用到。編號是亂數，每筆也核資料夾
const WRAP: usize = 2000;
/// 只讀的工具一兩秒就有結果；同一個等這麼久，多半是停在「可以讀嗎」等人按。
/// Windows 上 Herdr 這時還說它在忙（2.1.355 實測），所以從紀錄看
const STUCK: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    /// 還沒讀到這一題
    Nothing,
    /// 還在寫，到目前的字（可能是空的）
    Part(String),
    Done(String),
    /// 有人在那一格按了 Esc：停下前寫的字（可能是空的）
    Cut(String),
    /// 紀錄檔讀不懂：請使用者到 Herdr 那一格看
    Lost,
}

/// 等一題的回答
#[derive(Clone)]
pub struct Watch {
    dirs: Vec<PathBuf>,
    root: PathBuf,
    line: String,
    since: SystemTime,
    /// 找到這題的那個檔：之後只讀它
    file: Option<PathBuf>,
    /// 還沒有結果的那個工具，從什麼時候看到的
    tool: Option<(String, Instant)>,
}

impl Watch {
    pub fn new(root: &Path, cell: &Cell, asked: &Asked) -> Option<Watch> {
        let conf = (std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()))
            .map(PathBuf::from)
            .or_else(|| Some(crate::hc::home()?.join(".claude")))?;
        Some(Watch::at(&conf.join("projects"), root, cell, asked))
    }

    pub fn at(projects: &Path, root: &Path, cell: &Cell, asked: &Asked) -> Watch {
        // Claude 記的可能是那格的寫法，也可能是解開連結的
        let mut dirs: Vec<PathBuf> = [cell.cwd.as_path(), root]
            .map(|p| projects.join(folder_name(&p.to_string_lossy())))
            .into();
        dirs.dedup();
        Watch {
            dirs,
            root: root.to_owned(),
            line: asked.line(),
            // 檔案系統記的時間可能比較粗
            since: asked.sent_at().unwrap_or(SystemTime::now()) - Duration::from_secs(2),
            file: None,
            tool: None,
        }
    }

    /// 同一個工具一直沒有結果：多半停下來在問人
    pub fn stuck(&self) -> bool {
        (self.tool.as_ref()).is_some_and(|(_, since)| since.elapsed() >= STUCK)
    }

    /// 看一次。背景執行緒叫
    pub fn poll(&mut self) -> Said {
        if let Some(f) = &self.file {
            let Some((said, tool)) = self.read(f) else {
                return Said::Lost;
            };
            self.waits(tool);
            return said;
        }
        let mut hits = Vec::new();
        for f in self.dirs.iter().filter_map(|d| fs::read_dir(d).ok()) {
            for e in f.flatten() {
                let p = e.path();
                // DirEntry 的不跟捷徑
                let (Ok(kind), Ok(meta)) = (e.file_type(), e.metadata()) else {
                    continue;
                };
                let fresh = meta.modified().is_ok_and(|t| t >= self.since);
                if !kind.is_file() || !fresh || p.extension().is_none_or(|x| x != "jsonl") {
                    continue;
                }
                if let Some(got) = self.read(&p) {
                    hits.push((p, got));
                }
            }
        }
        match hits.len() {
            0 => Said::Nothing,
            1 => {
                let (p, (said, tool)) = hits.remove(0);
                self.file = Some(p);
                self.waits(tool);
                said
            }
            // 同一題在兩個檔：不知道哪個是真的
            _ => Said::Lost,
        }
    }

    fn waits(&mut self, tool: Option<String>) {
        if self.tool.as_ref().map(|(id, _)| id) != tool.as_ref() {
            self.tool = tool.map(|id| (id, Instant::now()));
        }
    }

    fn read(&self, f: &Path) -> Option<(Said, Option<String>)> {
        answer(&tail(f).ok()?.0, &self.line, &|cwd| self.here(cwd))
    }

    fn here(&self, cwd: &str) -> bool {
        Path::new(cwd) == self.root || fs::canonicalize(cwd).is_ok_and(|p| p == self.root)
    }

    /// 這題被中斷之後，那一格沒有再做別的。看不出來的都算有：
    /// 她可能正停在「可以讀嗎」，這時送一句加 Enter 等於替使用者按同意
    pub fn still_cut(&self) -> bool {
        let Some(f) = &self.file else {
            return false;
        };
        // 換了新對話就記在別的檔。中斷後 Claude 還會在原檔補幾行，所以跟送出的時間比，不跟原檔比
        for d in &self.dirs {
            let list = match fs::read_dir(d) {
                Ok(l) => l,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return false,
            };
            for e in list {
                let Ok(p) = e.map(|e| e.path()) else {
                    return false;
                };
                if p == *f || p.extension().is_none_or(|x| x != "jsonl") {
                    continue;
                }
                // Windows 資料夾清單裡的時間可能是舊的，直接問那個檔
                let old = fs::metadata(&p).and_then(|m| m.modified());
                if !old.is_ok_and(|t| t < self.since) {
                    return false;
                }
            }
        }
        // 最後一行還沒寫完：她正在記東西
        matches!(tail(f), Ok((b, true)) if cut_last(&b, &self.line, &|cwd| self.here(cwd)))
    }
}

/// Claude 把路徑裡英數字以外的都換成 `-`（照 JavaScript 的字算）
pub fn folder_name(cwd: &str) -> String {
    let cwd = cwd.strip_prefix(r"\\?\").unwrap_or(cwd);
    (cwd.encode_utf16())
        .map(|u| match u8::try_from(u) {
            Ok(b) if b.is_ascii_alphanumeric() => b as char,
            _ => '-',
        })
        .collect()
}

/// 檔尾完整的幾行：從中間開始的第一行、還沒寫完的最後一行不要。後面那個是最後一行寫完了沒
fn tail(f: &Path) -> std::io::Result<(Vec<u8>, bool)> {
    let mut f = fs::File::open(f)?;
    let from = f.metadata()?.len().saturating_sub(TAIL);
    f.seek(SeekFrom::Start(from))?;
    let mut b = Vec::new();
    f.take(TAIL).read_to_end(&mut b)?;
    let whole = b.ends_with(b"\n");
    b.truncate(b.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1));
    if from > 0 {
        let i = b
            .iter()
            .position(|c| *c == b'\n')
            .map_or(b.len(), |i| i + 1);
        b.drain(..i);
    }
    Ok((b, whole))
}

/// 找到 `line` 那一句，後面的回答到那一輪結束；還在寫時也回最早一個沒有結果的工具。沒有這一句是 None
pub fn answer(
    jsonl: &[u8],
    line: &str,
    here: &dyn Fn(&str) -> bool,
) -> Option<(Said, Option<String>)> {
    reply(&mut rows(jsonl), line, here)
}

/// `line` 那一題被中斷，後面沒有新的一句。看不懂的行也算有
pub fn cut_last(jsonl: &[u8], line: &str, here: &dyn Fn(&str) -> bool) -> bool {
    let mut rows = rows(jsonl);
    matches!(reply(&mut rows, line, here), Some((Said::Cut(_), _)))
        && rows.all(|v| {
            v["isSidechain"] == true
                || (v["type"].as_str())
                    .is_some_and(|t| !matches!(t, "user" | "assistant" | "queue-operation"))
        })
}

/// 一行一筆；看不懂的是 Null
fn rows(jsonl: &[u8]) -> impl Iterator<Item = Value> + '_ {
    (jsonl.split(|c| *c == b'\n'))
        .filter(|l| !l.trim_ascii().is_empty())
        .map(|l| serde_json::from_slice(l).unwrap_or_default())
}

/// 讀到這題的結尾就停，後面的留在 `rows`
fn reply(
    rows: &mut impl Iterator<Item = Value>,
    line: &str,
    here: &dyn Fn(&str) -> bool,
) -> Option<(Said, Option<String>)> {
    rows.find(|v| asked(v, line) && v["cwd"].as_str().is_some_and(here))?;
    let mut out: Vec<String> = Vec::new();
    let mut tools: Vec<String> = Vec::new();
    for v in rows {
        // 有些行沒有 cwd；有寫的就要對
        if v["isSidechain"] == true || v["cwd"].as_str().is_some_and(|c| !here(c)) {
            continue;
        }
        let done = match v["type"].as_str() {
            Some("assistant") => {
                let m = &v["message"];
                let before = out.len();
                for b in m["content"].as_array().into_iter().flatten() {
                    let s = b["text"].as_str().map(str::trim).unwrap_or_default();
                    if b["type"] == "text" && !s.is_empty() {
                        out.push(s.to_owned());
                    }
                    if b["type"] == "tool_use" {
                        tools.extend(b["id"].as_str().map(str::to_owned));
                    }
                }
                // 想的那行可能先寫著 end_turn，字在下一行：有字的那行才算
                out.len() > before && m["stop_reason"].as_str().is_some_and(|r| r != "tool_use")
            }
            // 換下一題了，或這一輪結束了
            Some("user") => {
                for b in v["message"]["content"].as_array().into_iter().flatten() {
                    tools.retain(|id| b["tool_use_id"] != id.as_str());
                }
                let text = user_text(&v).filter(|_| v["isMeta"] != true);
                if text.is_some_and(|s| s.starts_with(CUT)) {
                    return Some((Said::Cut(out.join("\n\n")), None));
                }
                text.is_some()
            }
            Some("system") => v["subtype"] == "turn_duration",
            _ => false,
        };
        if done {
            let said = if out.is_empty() {
                Said::Lost
            } else {
                Said::Done(out.join("\n\n"))
            };
            return Some((said, None));
        }
    }
    Some((
        Said::Part(out.join("\n\n")),
        (!tools.is_empty()).then(|| tools.remove(0)),
    ))
}

/// 按了 Esc 時 Claude 記的字；停在工具時後面多「 for tool use」
const CUT: &str = "[Request interrupted by user";

/// 使用者打的字（工具結果也記成 user，那種沒有字）
fn user_text(v: &Value) -> Option<&str> {
    match &v["message"]["content"] {
        Value::String(s) => Some(s),
        Value::Array(a) => match a.as_slice() {
            [b] if b["type"] == "text" => b["text"].as_str(),
            _ => None,
        },
        _ => None,
    }
}

/// 就是 Nook 送的那一句。工具結果、還在排隊的、子代理的記錄裡出現編號都不算
fn asked(v: &Value, line: &str) -> bool {
    // 送到時她剛好又在寫：Claude 把它併進同一輪，記成 queued_command
    let text = match v["type"].as_str() {
        Some("user") => user_text(v),
        Some("attachment") if v["attachment"]["type"] == "queued_command" => {
            v["attachment"]["prompt"].as_str()
        }
        _ => None,
    };
    v["isSidechain"] == false
        && text
            .is_some_and(|s| s.contains(line) && s.chars().count() <= line.chars().count() + WRAP)
}
