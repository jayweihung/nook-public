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
    /// Claude 自己沒回成（額度用完、連不上）：給人看的一句，後面帶它的原文
    Failed(String),
    /// 紀錄檔讀不懂：請使用者到 Herdr 那一格看
    Lost,
}

/// 等一題的回答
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
        let projects = crate::hc::claude_dir()?.join("projects");
        Some(Watch::at(&projects, root, cell, asked))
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
        answer(&tail(f).ok()?, &self.line, &|cwd| self.here(cwd))
    }

    fn here(&self, cwd: &str) -> bool {
        Path::new(cwd) == self.root || fs::canonicalize(cwd).is_ok_and(|p| p == self.root)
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

/// 檔尾完整的幾行：從中間開始的第一行、還沒寫完的最後一行不要
fn tail(f: &Path) -> std::io::Result<Vec<u8>> {
    let mut f = fs::File::open(f)?;
    let from = f.metadata()?.len().saturating_sub(TAIL);
    f.seek(SeekFrom::Start(from))?;
    let mut b = Vec::new();
    f.take(TAIL).read_to_end(&mut b)?;
    b.truncate(b.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1));
    if from > 0 {
        let i = b
            .iter()
            .position(|c| *c == b'\n')
            .map_or(b.len(), |i| i + 1);
        b.drain(..i);
    }
    Ok(b)
}

/// 找到 `line` 那一句，後面的回答到那一輪結束；還在寫時也回最早一個沒有結果的工具。沒有這一句是 None
pub fn answer(
    jsonl: &[u8],
    line: &str,
    here: &dyn Fn(&str) -> bool,
) -> Option<(Said, Option<String>)> {
    // 一行一筆；看不懂的是 Null
    let mut rows = (jsonl.split(|c| *c == b'\n'))
        .filter(|l| !l.trim_ascii().is_empty())
        .map(|l| serde_json::from_slice::<Value>(l).unwrap_or_default());
    rows.find(|v| asked(v, line) && v["cwd"].as_str().is_some_and(here))?;
    let mut out: Vec<String> = Vec::new();
    let mut tools: Vec<String> = Vec::new();
    for v in rows {
        // 有些行沒有 cwd；有寫的就要對
        if v["isSidechain"] == true || v["cwd"].as_str().is_some_and(|c| !here(c)) {
            continue;
        }
        // 這一筆不是她的回答，是 Claude Code 說為什麼沒回成
        if v["isApiErrorMessage"] == true {
            let why = (v["message"]["content"][0]["text"].as_str()).unwrap_or_default();
            let what = match v["error"].as_str() {
                Some("rate_limit") => "Claude 的額度用完了，這題沒有回答",
                _ => "Claude 沒有回成這題",
            };
            return Some((Said::Failed(format!("{what}：{}", why.trim())), None));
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
