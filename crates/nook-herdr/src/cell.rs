//! 認出「真的只能讀」的那一格。看現在在跑的 Claude 自己的參數，不看開格時的指令、分頁名：
//! Claude 結束後那格會回到 shell，開格的指令還寫著原本的角色，之後手動開一般的 Claude 就會認錯。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// 只有這三個內建工具才算只讀；多一個就不選
const READ_TOOLS: [&str; 3] = ["Read", "Grep", "Glob"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Natasha,
    Teacher,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Role::Natasha => "本機 Natasha",
            Role::Teacher => "本機老師",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// 只有英數字；有「/」的是別台，不收
    pub address: String,
    pub role: Role,
    /// Claude 開在哪個資料夾（紀錄檔的資料夾名從這裡來）
    pub cwd: PathBuf,
    /// 那支 Claude 的號碼，和它開始的時間（秒；讀不到是 0）
    pub pid: u32,
    pub start: u64,
}

/// 一支程式：`start` 是開始的時間（秒），別的帳號的可能讀不到，是 0
#[derive(Debug, Clone)]
pub struct Proc {
    pub pid: u32,
    /// 拿不到就是 0
    pub parent: u32,
    pub start: u64,
    /// 系統寫的程式名：別的帳號的程式看不到參數，名字看得到
    pub name: String,
    pub argv: Vec<String>,
}

/// `hc ls --json` 裡值得再看的位址：這台的、還活著。
/// 不看它寫的 `agent`：那要 Claude 自己回報過才有，是不是 Claude 由 `pick` 看真的在跑的程式
pub fn addresses(ls: &Value) -> Option<Vec<String>> {
    let list = ls.get("terminals")?.as_array()?;
    let ok = |t: &&Value| t["state"] == "live" && t["address"].as_str().is_some_and(here);
    Some(
        (list.iter().filter(ok))
            .filter_map(|t| t["address"].as_str().map(str::to_owned))
            .collect(),
    )
}

/// 這台的位址只有英數字
pub fn here(address: &str) -> bool {
    !address.is_empty() && address.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// 這一格能不能問：真的在跑只讀的 Claude、開在這個 Wiki 資料夾、是 Natasha 或老師。少一樣就是 None
pub fn pick(address: &str, get: &Value, root: &Path, procs: &[Proc]) -> Option<Cell> {
    if !here(address) || get["address"].as_str() != Some(address) || get["state"] != "live" {
        return None;
    }
    let f = get.get("foreground")?;
    let cwd = PathBuf::from(f["cwd"].as_str()?);
    if std::fs::canonicalize(&cwd).ok()? != root {
        return None;
    }
    let top: Vec<String> = (f["argv"].as_array()?.iter())
        .map(|a| a.as_str().map(str::to_owned))
        .collect::<Option<_>>()?;
    let pid = u32::try_from(f["pid"].as_u64()?).ok()?;
    let (pid, argv) = claude(pid, &top, procs)?;
    let configs = read_only(&argv)?;
    if !configs.iter().all(|c| no_servers(c)) {
        return None;
    }
    Some(Cell {
        address: address.to_owned(),
        role: configs.iter().find_map(|c| role(Path::new(c)))?,
        cwd,
        pid,
        start: procs.iter().find(|p| p.pid == pid).map_or(0, |p| p.start),
    })
}

/// Claude 自己記的狀態（`<設定資料夾>/sessions/<號碼>.json`）：idle、busy、waiting（停在「可以讀嗎」）…
/// Windows 上 Herdr 在使用者按 Esc 之後會一直說它在忙，這個檔 1 秒內就對（#921 實測）。
/// 強制關掉的 Claude 檔會留著：號碼、資料夾要對，也不能比現在這支開始得早。看不出來是 None
pub fn says(conf: &Path, c: &Cell) -> Option<String> {
    let text = std::fs::read(conf.join("sessions").join(format!("{}.json", c.pid))).ok()?;
    let v: Value = serde_json::from_slice(&text).ok()?;
    let same = v["pid"].as_u64() == Some(c.pid.into())
        && c.start != 0
        && v["statusUpdatedAt"].as_u64()? / 1000 >= c.start
        && std::fs::canonicalize(v["cwd"].as_str()?).ok()? == std::fs::canonicalize(&c.cwd).ok()?;
    same.then(|| v["status"].as_str().map(str::to_owned))?
}

/// 從最外層那支往下找第一個 Claude：號碼和參數。Windows 是 cmd → kit → claude，Mac 最外層就是。
/// 找到就不再往下：Claude 自己會再開沒有這些參數的 claude。同一層有兩個就不猜
pub fn claude(pid: u32, top: &[String], procs: &[Proc]) -> Option<(u32, Vec<String>)> {
    if is_claude(top) {
        return Some((pid, top.to_vec()));
    }
    let mut seen = HashSet::from([pid]);
    // 最外層那支讀不到開始時間就不能比，當找不到
    let since = procs.iter().find(|p| p.pid == pid)?.start;
    if since == 0 {
        return None;
    }
    let mut level = vec![(pid, since)];
    while !level.is_empty() {
        // 上一層結束後號碼給了別人：比上一層還早開始的不是它的
        let kids: Vec<&Proc> = (procs.iter())
            .filter(|p| level.iter().any(|(up, t)| p.parent == *up && p.start >= *t))
            .filter(|p| seen.insert(p.pid))
            .collect();
        let mut found = kids.iter().filter(|p| is_claude(&p.argv));
        if let Some(p) = found.next() {
            return found.next().is_none().then(|| (p.pid, p.argv.clone()));
        }
        level = kids.iter().map(|p| (p.pid, p.start)).collect();
    }
    None
}

/// 有別台從 ssh 接進這台的 Herdr：`hc connect` 的上面有 sshd。機器清單只寫這台加了誰，看不到誰加了這台。
/// 參數讀不到的（Windows 用管理員帳號接進來）也算。只認系統的 sshd；VPN 軟體自己帶的 ssh 服務認不出來
/// （Windows 沒有；Linux 和 Mac 獨立安裝的那種有）。
/// `session` 是測試版指定的那個（別的 session 有人接不算）
pub fn visited(procs: &[Proc], session: Option<&str>) -> bool {
    let from_ssh = |p: &Proc| {
        let mut seen = HashSet::new();
        let (mut up, mut since) = (p.parent, p.start);
        while let Some(q) = procs.iter().find(|q| q.pid == up) {
            // 上一層結束後號碼給了別人：比它還晚開始的不是它的上一層
            if since != 0 && q.start > since {
                break;
            }
            if q.name.to_lowercase().starts_with("sshd") {
                return true;
            }
            if !seen.insert(up) {
                break;
            }
            up = q.parent;
            if q.start != 0 {
                since = q.start;
            }
        }
        false
    };
    procs.iter().any(|p| {
        if !matches!(
            &*stem(p.argv.first().unwrap_or(&p.name)),
            "hc" | "herdr-core"
        ) {
            return false;
        }
        let link = p.argv.iter().skip(1).any(|a| a == "connect");
        let ours = session.is_none_or(|s| p.argv.iter().any(|a| a.contains(s)));
        (p.argv.is_empty() || (link && ours)) && from_ssh(p)
    })
}

fn stem(p: &str) -> String {
    let name = p.rsplit(['/', '\\']).next().unwrap_or(p).to_lowercase();
    match name.strip_suffix(".exe") {
        Some(s) => s.to_owned(),
        None => name,
    }
}

/// 執行檔叫 claude；或是 node、bun 在跑 claude 的程式檔
fn is_claude(argv: &[String]) -> bool {
    match argv.first().map(|a| stem(a)).as_deref() {
        Some("claude") => true,
        Some("node" | "bun") => argv
            .get(1)
            .is_some_and(|s| stem(s) == "claude" || s.replace('\\', "/").contains("/claude-code/")),
        _ => false,
    }
}

/// 參數說它只能讀：回它讀的 MCP 設定（檔案路徑，或直接寫的 JSON）。不是只讀的回 None
pub fn read_only(argv: &[String]) -> Option<Vec<String>> {
    let (mut tools, mut configs) = (Vec::new(), Vec::new());
    let (mut strict, mut no_chrome) = (false, false);
    let mut i = 1;
    while i < argv.len() {
        let (name, inline) = match argv[i].split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_owned())),
            _ => (argv[i].as_str(), None),
        };
        i += 1;
        // 可以接好幾個值，到下一個 - 開頭的為止
        let mut values = || match &inline {
            Some(v) => vec![v.clone()],
            None => {
                let v: Vec<String> = (argv[i..].iter())
                    .take_while(|a| !a.starts_with('-'))
                    .cloned()
                    .collect();
                i += v.len();
                v
            }
        };
        match name {
            "--tools" => {
                let v = values();
                tools.extend(
                    (v.iter().flat_map(|v| v.split([',', ' '])))
                        .filter(|t| !t.is_empty())
                        .map(str::to_owned),
                );
            }
            "--mcp-config" => configs.extend(values()),
            "--permission-mode" => {
                let v = values();
                if v.is_empty()
                    || v.iter()
                        .any(|m| m.eq_ignore_ascii_case("bypassPermissions"))
                {
                    return None;
                }
            }
            "--strict-mcp-config" => strict = true,
            "--no-chrome" => no_chrome = true,
            "--chrome"
            | "--dangerously-skip-permissions"
            | "--allow-dangerously-skip-permissions" => return None,
            _ => {}
        }
    }
    let reads = tools.iter().any(|t| t == "Read");
    let only = tools.iter().all(|t| READ_TOOLS.contains(&t.as_str()));
    (reads && only && strict && no_chrome).then_some(configs)
}

/// MCP 設定裡一個伺服器都沒有（`--tools` 只管內建工具，管不到 MCP）
fn no_servers(config: &str) -> bool {
    let text = if config.trim_start().starts_with('{') {
        config.to_owned()
    } else {
        match std::fs::read_to_string(config) {
            Ok(t) => t,
            Err(_) => return false,
        }
    };
    serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}'))
        .ok()
        .and_then(|v| v.get("mcpServers")?.as_object().map(|m| m.is_empty()))
        .unwrap_or(false)
}

/// 哪個角色：kit 把那一格的資料放在 `<格>/run/mcp.json`，角色寫在 `<格>/tab.tsv`
fn role(config: &Path) -> Option<Role> {
    let tab = config.parent()?.parent()?.join("tab.tsv");
    let text = std::fs::read_to_string(tab).ok()?;
    let name = text.lines().find_map(|l| l.strip_prefix("agent\t"))?;
    match name.split('\t').next()?.trim() {
        "local-natasha" => Some(Role::Natasha),
        "local-teacher" => Some(Role::Teacher),
        _ => None,
    }
}

/// 這台現在在跑的程式
pub fn procs() -> Vec<Proc> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut s = System::new();
    s.refresh_processes_specifics(
        ProcessesToUpdate::All,
        ProcessRefreshKind::new().with_cmd(UpdateKind::Always),
    );
    (s.processes().values())
        .map(|p| Proc {
            pid: p.pid().as_u32(),
            parent: p.parent().map_or(0, |q| q.as_u32()),
            start: p.start_time(),
            name: p.name().to_string_lossy().into_owned(),
            argv: (p.cmd().iter())
                .map(|a| a.to_string_lossy().into_owned())
                .collect(),
        })
        .collect()
}
