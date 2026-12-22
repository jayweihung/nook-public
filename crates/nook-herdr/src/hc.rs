//! 跑 `hc`：找格、送一句、看狀態。參數一個一個傳，不經過 shell。確定沒問題才送：失敗、逾時、看不懂都不送

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::ask::Asked;
use crate::cell::{self, Cell, Proc};

const WAIT: Duration = Duration::from_secs(10);
const REFUSED: &str =
    "那一格現在收不了話，可能還在開，或停在別的畫面。到 Herdr 那一格看一下，再送一次";

/// 為什麼沒送
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    /// 這台沒有開只讀的格
    NoCell,
    /// 那一格在忙
    Busy,
    /// 這台接著別台，或別台接進來：那邊看得到那一格的畫面和回答。一般版可以自己決定還是要問
    Linked,
    /// 其他：寫給人看的一句
    Other(String),
}

/// 測試版可以指定問哪個 session：試裝那台的正式 Herdr 接著家裡，試用的是另一個 session。正式版沒有這段
fn session() -> Option<String> {
    (cfg!(debug_assertions))
        .then(|| std::env::var("NOOK_HC_SESSION").ok())
        .flatten()
        .filter(|s| !s.is_empty())
}

fn other<T>(s: &str) -> Result<T, Stop> {
    Err(Stop::Other(s.to_owned()))
}

pub struct Herdr {
    hc: PathBuf,
    /// Wiki 資料夾（解開連結之後的真路徑）
    root: PathBuf,
    /// kit 的 office.conf
    office: PathBuf,
    /// Claude 的設定資料夾
    claude: PathBuf,
    procs: fn() -> Vec<Proc>,
}

impl Herdr {
    /// `root` 是 `nook_local::Vault::root`
    pub fn find(root: &Path) -> Result<Herdr, Stop> {
        let Some(hc) = find_hc(root) else {
            return other("這台找不到 Herdr（hc），先裝好 Herdr 再問");
        };
        let conf = (std::env::var_os("AGENTKIT_CONFIG").filter(|v| !v.is_empty()))
            .map(PathBuf::from)
            .or_else(|| Some(home()?.join(".config").join("agentkit")));
        match (conf, claude_dir()) {
            (Some(c), Some(claude)) => Ok(Herdr::with(
                hc,
                root,
                c.join("office.conf"),
                claude,
                cell::procs,
            )),
            _ => other("找不到家目錄"),
        }
    }

    pub fn with(
        hc: PathBuf,
        root: &Path,
        office: PathBuf,
        claude: PathBuf,
        procs: fn() -> Vec<Proc>,
    ) -> Herdr {
        Herdr {
            hc,
            root: root.to_owned(),
            office,
            claude,
            procs,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 能問的格：有 Natasha 就她，沒有就老師。背景執行緒叫
    pub fn cell(&self) -> Result<Cell, Stop> {
        let ls = self.json(&["ls", "--json"])?;
        let Some(all) = cell::addresses(&ls) else {
            return other("看不懂 Herdr 回的清單，先不送");
        };
        // 資料夾名字對得上的才細看，省得每一格都問一次
        let mut got: Vec<Cell> = Vec::new();
        let mut procs = None;
        for a in all {
            let Ok(get) = self.json(&["get", &a, "--json"]) else {
                continue; // 剛好關掉的格
            };
            let at = get["foreground"]["cwd"].as_str().map(Path::new);
            if at.and_then(|p| std::fs::canonicalize(p).ok()).as_deref() != Some(&self.root) {
                continue;
            }
            let procs = procs.get_or_insert_with(self.procs);
            got.extend(cell::pick(&a, &get, &self.root, procs));
        }
        got.into_iter().min_by_key(|c| c.role).ok_or(Stop::NoCell)
    }

    /// 那一格現在在做什麼（idle、done、working、blocked…）。Claude 自己記的比 Herdr 準，有就用它的：
    /// 停下來問人算 blocked；閒著才算 idle，其他沒看過的都算還在忙
    pub fn status(&self, c: &Cell) -> Result<String, Stop> {
        let get = self.json(&["get", &c.address, "--json"])?;
        let s = match get["status"]["state"].as_str() {
            Some(s) if get["state"] == "live" => s,
            _ => return other("那一格關掉了，或還沒準備好"),
        };
        if !matches!(s, "idle" | "done" | "working") {
            return Ok(s.to_owned());
        }
        Ok(match cell::says(&self.claude, c).as_deref() {
            None => s,
            Some("idle") => "idle",
            Some("waiting") => "blocked",
            Some(_) => "working",
        }
        .to_owned())
    }

    /// 送之前看這台有沒有接著別台、有沒有別台接進來。`anyway` 只略過「接著別台」，讀不到、看不懂一樣不送
    fn check(&self, anyway: bool) -> Result<(), Stop> {
        let m = self.json(&["machine", "ls", "--json"])?;
        let Some(list) = m.get("machines").and_then(Value::as_array) else {
            return other("看不懂 Herdr 的機器清單，先不送");
        };
        let tasks = match std::fs::read(&self.office) {
            Ok(b) => String::from_utf8_lossy(&b).lines().any(|l| {
                let key = l.trim_start_matches('\u{feff}').split('=').next();
                matches!(key.map(str::trim), Some("tasks" | "tasks-ssh")) && l.contains('=')
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => return other("讀不到 kit 的設定（office.conf），先不送"),
        };
        // 連自己都不在裡面就是清單沒讀到：看不出有沒有人接進來
        let procs = (self.procs)();
        if !procs.iter().any(|p| p.pid == std::process::id()) {
            return other("看不到這台在跑哪些程式，先不送");
        }
        if anyway {
            return Ok(());
        }
        if tasks || !list.is_empty() || cell::visited(&procs, session().as_deref()) {
            return Err(Stop::Linked);
        }
        Ok(())
    }

    /// 送一句「去讀那個檔」。重新找一次格再送：上次看到的可能已經換人了
    pub fn send(&self, asked: &mut Asked, anyway: bool) -> Result<Cell, Stop> {
        self.check(anyway)?;
        let c = self.cell()?;
        match self.status(&c)?.as_str() {
            "idle" | "done" => {}
            "blocked" => return other("它停下來在問你，先到 Herdr 那一格按"),
            "working" => return Err(Stop::Busy),
            _ => return other("那一格還沒準備好，先到 Herdr 看一下"),
        }
        asked.sent_at = Some(std::time::SystemTime::now());
        self.run(&["send", &c.address, &asked.line()])?;
        Ok(c)
    }

    fn json(&self, args: &[&str]) -> Result<Value, Stop> {
        let out = self.run(args)?;
        serde_json::from_slice(&out)
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| Stop::Other("看不懂 Herdr 回的東西，先不送".into()))
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>, Stop> {
        let mut cmd = Command::new(&self.hc);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Herdr 給每一格的（HC_SOCKET、HC_SCOPE…）會讓 hc 連到別的 Herdr，或把話標成別格說的；新版還會多，全拿掉
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("HC_") {
                cmd.env_remove(k);
            }
        }
        if let Some(s) = session() {
            cmd.env("HC_SESSION", s);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW：不要閃一個黑視窗
            cmd.creation_flags(0x0800_0000);
        }
        let fail = || Stop::Other("叫不動 Herdr（hc），先不送".into());
        let mut child = cmd.spawn().map_err(|_| fail())?;
        let mut out = child.stdout.take().ok_or_else(fail)?;
        let read = std::thread::spawn(move || {
            let mut b = Vec::new();
            out.read_to_end(&mut b).map(|_| b)
        });
        let since = Instant::now();
        let code = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if since.elapsed() < WAIT => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return other("Herdr 沒回應，先不送");
                }
            }
        };
        if !code.success() {
            // hc 叫得動、Herdr 不收：那一格還在開，或停在別的畫面
            return match args.first() {
                Some(&"send") => other(REFUSED),
                _ => Err(fail()),
            };
        }
        read.join().ok().and_then(Result::ok).ok_or_else(fail)
    }
}

/// Claude 的設定資料夾
pub(crate) fn claude_dir() -> Option<PathBuf> {
    (std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .or_else(|| Some(home()?.join(".claude")))
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// 使用者 PATH 裡的 hc，再看固定會裝的地方（從 Finder 開的 App 拿到的 PATH 很短）。
/// 相對路徑和 Wiki 資料夾底下的不要：那裡的檔不是使用者裝的
fn find_hc(root: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if cfg!(windows) {
        if let Some(d) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(d).join("Programs").join("herdr-core"));
        }
    } else {
        dirs.extend(home().map(|h| h.join(".local/bin")));
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    in_dirs(&dirs, root)
}

pub fn in_dirs(dirs: &[PathBuf], root: &Path) -> Option<PathBuf> {
    // Windows 只收 .exe：.cmd、.bat 會再經過一層 shell
    let name = if cfg!(windows) { "hc.exe" } else { "hc" };
    (dirs.iter().filter(|d| d.is_absolute()))
        .map(|d| d.join(name))
        .find(|p| p.is_file() && std::fs::canonicalize(p).is_ok_and(|real| !real.starts_with(root)))
}
