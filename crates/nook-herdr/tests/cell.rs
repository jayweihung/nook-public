//! 選格只看真的在跑的 Claude 的參數

use std::path::{Path, PathBuf};

use nook_herdr::cell::{addresses, claude, here, pick, read_only, says, visited, Cell, Proc, Role};
use serde_json::{json, Value};

fn v(s: &[&str]) -> Vec<String> {
    s.iter().map(|s| s.to_string()).collect()
}

struct Desk {
    dir: PathBuf,
    root: PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Desk {
    fn new(role: &str, mcp: &str) -> Desk {
        let dir = std::env::temp_dir().join(format!("nook-herdr-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("wiki")).unwrap();
        std::fs::create_dir_all(dir.join("tab/run")).unwrap();
        std::fs::write(dir.join("tab/run/mcp.json"), mcp).unwrap();
        std::fs::write(dir.join("tab/tab.tsv"), format!("agent\t{role}\nmade\t1\n")).unwrap();
        let root = std::fs::canonicalize(dir.join("wiki")).unwrap();
        Desk { dir, root }
    }
    fn args(&self, more: &[&str]) -> Vec<String> {
        let mcp = self.dir.join("tab/run/mcp.json");
        let mut a = v(&["/x/claude", "--mcp-config", mcp.to_str().unwrap()]);
        a.extend(v(more));
        a
    }
    fn get(&self, argv: &[String], fore: &[String], cwd: &Path) -> Value {
        json!({"address": "t5", "state": "live", "argv": argv, "status": {"state": "idle"},
            "foreground": {"argv": fore, "cwd": cwd, "pid": 10, "name": "x"}})
    }
}

const OK: [&str; 4] = [
    "--tools",
    "Read,Grep,Glob",
    "--strict-mcp-config",
    "--no-chrome",
];
const NONE: &str = "{\"mcpServers\":{}}\n";

#[test]
fn 只讀的參數() {
    let ok = |a: &[&str]| read_only(&[v(&["claude"]), v(a)].concat()).is_some();
    assert!(ok(&OK));
    assert!(ok(&[
        "--no-chrome",
        "--strict-mcp-config",
        "--tools=Glob,Read"
    ]));
    assert!(ok(&[
        "--tools",
        "Read",
        "Grep",
        "--strict-mcp-config",
        "--no-chrome",
        "--resume",
        "x"
    ]));
    assert!(ok(&[&OK[..], &["--permission-mode", "default"]].concat()));
    // 多一個工具、少一個旗標、沒寫 --tools
    assert!(!ok(&[
        "--tools",
        "Read,Grep,Glob,Bash",
        "--strict-mcp-config",
        "--no-chrome"
    ]));
    assert!(!ok(&[&OK[..], &["--tools", "Bash"]].concat()));
    assert!(!ok(&["--tools", "Read,Grep,Glob", "--no-chrome"]));
    assert!(!ok(&["--tools", "Read,Grep,Glob", "--strict-mcp-config"]));
    assert!(!ok(&["--strict-mcp-config", "--no-chrome"]));
    for bad in [
        &["--dangerously-skip-permissions"][..],
        &["--allow-dangerously-skip-permissions"],
        &["--permission-mode", "bypassPermissions"],
        &["--permission-mode=bypassPermissions"],
        &["--chrome"],
    ] {
        assert!(!ok(&[&OK[..], bad].concat()), "{bad:?}");
    }
}

#[test]
fn 看現在在跑的_不看開格的指令() {
    let d = Desk::new("local-natasha", NONE);
    // 開格的指令只有 shell，現在跑的是只讀的 Natasha
    let g = d.get(&v(&["/bin/zsh", "-l"]), &d.args(&OK), &d.root);
    let c = pick("t5", &g, &d.root, &[]).unwrap();
    assert_eq!((c.role, c.address.as_str()), (Role::Natasha, "t5"));
    // 不在程式清單裡：不知道什麼時候開始的
    assert_eq!((c.pid, c.start), (10, 0));
    // 開格寫著 local-natasha，現在跑的是一般 Claude
    let g = d.get(
        &v(&["kit", "open", "claude", "--agent", "local-natasha"]),
        &d.args(&[]),
        &d.root,
    );
    assert_eq!(pick("t5", &g, &d.root, &[]), None);
    // 別台、別的資料夾、關掉的、回的不是這一格
    let g = d.get(&[], &d.args(&OK), &d.root);
    assert_eq!(pick("far/x5", &g, &d.root, &[]), None);
    assert_eq!(pick("t6", &g, &d.root, &[]), None);
    let far = d.get(&[], &d.args(&OK), &d.dir);
    assert_eq!(pick("t5", &far, &d.root, &[]), None);
    let mut dead = g.clone();
    dead["state"] = json!("finished");
    assert_eq!(pick("t5", &dead, &d.root, &[]), None);
    let mut blind = g;
    blind.as_object_mut().unwrap().remove("foreground");
    assert_eq!(pick("t5", &blind, &d.root, &[]), None);
}

#[test]
fn 有_mcp_或不是這兩個角色就不選() {
    for (role, mcp, want) in [
        ("local-teacher", NONE, Some(Role::Teacher)),
        (
            "local-natasha",
            "{\"mcpServers\":{\"x\":{\"command\":\"y\"}}}",
            None,
        ),
        ("local-natasha", "壞掉", None),
        ("local-natasha", "{}", None),
        ("local-wiki-editor", NONE, None),
        ("security", NONE, None),
    ] {
        let d = Desk::new(role, mcp);
        let g = d.get(&[], &d.args(&OK), &d.root);
        assert_eq!(
            pick("t5", &g, &d.root, &[]).map(|c| c.role),
            want,
            "{role} {mcp}"
        );
    }
}

fn p(pid: u32, parent: u32, start: u64, argv: &[&str]) -> Proc {
    Proc {
        pid,
        parent,
        start,
        name: argv[0].to_owned(),
        argv: v(argv),
    }
}

/// Windows：cmd → kit → claude，Claude 自己再開一個沒有參數的 claude
#[test]
fn 往下找第一個_claude() {
    let cmd = v(&[
        "C:\\Windows\\system32\\cmd.exe",
        "/c",
        "kit.cmd",
        "open",
        "claude",
    ]);
    let mut all = vec![
        p(10, 1, 5, &["cmd.exe", "/c"]),
        p(
            11,
            10,
            6,
            &["kit-rs.exe", "open", "claude", "--agent", "local-natasha"],
        ),
        p(
            12,
            11,
            7,
            &["C:\\x\\claude.exe", "--tools", "Read,Grep,Glob"],
        ),
        p(13, 12, 8, &["C:\\x\\claude.exe"]),
        p(14, 1, 8, &["claude.exe", "--other"]),
    ];
    assert_eq!(
        claude(10, &cmd, &all).map(|(pid, a)| (pid, a[1].clone())),
        Some((12, "--tools".into()))
    );
    // 同一層兩個：不猜
    all.push(p(15, 11, 9, &["claude.exe"]));
    assert_eq!(claude(10, &cmd, &all), None);
    // 結束後回到 shell，下面沒有東西
    assert_eq!(
        claude(20, &v(&["powershell.exe", "local-natasha"]), &all),
        None
    );
    // 上一層的號碼被重用：比它早開始的不是它的
    let old = [p(10, 1, 50, &["cmd.exe"]), p(12, 10, 7, &["claude.exe"])];
    assert_eq!(claude(10, &cmd, &old), None);
    // 最外層讀不到開始時間、或不在清單裡：不能比，當找不到
    let zero = [p(10, 1, 0, &["cmd.exe"]), p(12, 10, 7, &["claude.exe"])];
    assert_eq!(claude(10, &cmd, &zero), None);
    assert_eq!(claude(10, &cmd, &zero[1..]), None);
    // npm 裝的
    let node = v(&[
        "/usr/bin/node",
        "/x/@anthropic-ai/claude-code/cli.js",
        "--no-chrome",
    ]);
    assert!(claude(9, &node, &[]).is_some());
    assert!(claude(9, &v(&["node", "server.js", "claude"]), &[]).is_none());
}

#[test]
fn 清單只留這台還活著的() {
    let t =
        |a: &str, agent: &str, state: &str| json!({"address": a, "agent": agent, "state": state});
    let ls = json!({"terminals": [t("t1", "claude-code", "live"), t("far/x2", "claude-code", "live"),
        t("t3", "powershell.exe", "live"), t("t4", "claude-code", "finished")]});
    assert_eq!(addresses(&ls).unwrap(), ["t1", "t3"]);
    assert_eq!(addresses(&json!({"x": 1})), None);
    assert!(!here("") && !here("a b") && !here("--on"));
}

#[test]
fn 認得出別台從_ssh_接進來() {
    let hc = "C:\\x\\herdr-core.exe";
    let ssh = [
        p(5, 1, 1, &["sshd-session.exe"]),
        p(6, 5, 2, &["cmd.exe", "/c", "if exist"]),
        p(7, 6, 3, &[hc, "connect"]),
    ];
    assert!(visited(&ssh, None));
    // 自己這台的 Herdr App 也是用 connect 接；ssh 進來做別的事不算
    let app = [
        p(5, 1, 1, &["Herdr"]),
        p(7, 5, 3, &[hc, "connect"]),
        p(8, 1, 1, &["sshd"]),
        p(9, 8, 2, &[hc, "ls"]),
    ];
    assert!(!visited(&app, None));
    // 測試版指定 session：接的是正式那個不算，接的是這個才算
    assert!(!visited(&ssh, Some("try")));
    let mine = [
        p(5, 1, 1, &["sshd"]),
        p(7, 5, 3, &["hc", "connect", "--session", "try"]),
    ];
    assert!(visited(&mine, Some("try")) && visited(&mine, None));
    // Windows 量到的：中間隔兩層 cmd，sshd 是系統帳號的、參數讀不到
    let blind = |pid, parent, name: &str| Proc {
        argv: Vec::new(),
        ..p(pid, parent, 1, &[name])
    };
    let win = |last: Proc| {
        [
            blind(2, 1, "services.exe"),
            blind(3, 2, "sshd.exe"),
            blind(4, 3, "sshd.exe"),
            p(5, 4, 1, &["cmd.exe", "/c"]),
            p(6, 5, 1, &["cmd.exe", "/c"]),
            last,
        ]
    };
    assert!(visited(&win(p(7, 6, 1, &[hc, "connect"])), None));
    // 用管理員帳號接進來：連 hc 的參數都讀不到，當成有人接
    assert!(visited(&win(blind(7, 6, "herdr-core.exe")), None));
    assert!(visited(&win(blind(7, 6, "herdr-core.exe")), Some("try")));
    assert!(!visited(&win(blind(7, 6, "powershell.exe")), None));
    assert!(!visited(&[blind(7, 0, "herdr-core.exe")], None));
    // Windows 量到的：上一層早就結束，號碼給了後來才開的，不算它的上一層
    let old = |sshd| [p(10, 1, sshd, &["sshd.exe"]), p(7, 10, 5, &[hc, "connect"])];
    assert!(!visited(&old(9), None));
    // 讀不到時間的（0）照樣算
    assert!(visited(&old(0), None));
    let mut mute = old(9);
    mute[1].start = 0;
    assert!(visited(&mute, None));
    // 父子繞圈不會卡住
    assert!(!visited(
        &[p(7, 8, 1, &["hc", "connect"]), p(8, 7, 1, &["x"])],
        None
    ));
}

/// 強制關掉的 Claude 檔會留著，號碼也會給別人：對不上就當沒有
#[test]
fn 狀態檔要是現在這支的() {
    let d = Desk::new("local-natasha", NONE);
    std::fs::create_dir_all(d.dir.join("sessions")).unwrap();
    let c = |pid, start| Cell {
        address: "t5".into(),
        role: Role::Natasha,
        cwd: d.root.clone(),
        pid,
        start,
    };
    let read = |k: &str, v: Value, c: &Cell| {
        let mut j =
            json!({"pid": 10, "cwd": d.root, "statusUpdatedAt": 1_000_500, "status": "idle"});
        j[k] = v;
        std::fs::write(d.dir.join("sessions/10.json"), j.to_string()).unwrap();
        says(&d.dir, c)
    };
    let her = c(10, 1000);
    assert_eq!(read("x", json!(1), &her).as_deref(), Some("idle"));
    for (k, v) in [
        ("pid", json!(5)),
        ("cwd", json!("/")),
        ("statusUpdatedAt", json!(999_999)),
        ("statusUpdatedAt", json!(null)),
        ("status", json!(null)),
    ] {
        assert_eq!(read(k, v.clone(), &her), None, "{k} {v}");
    }
    // 不知道什麼時候開始的、沒有這個檔、檔壞掉
    assert_eq!(read("x", json!(1), &c(10, 0)), None);
    assert_eq!(says(&d.dir, &c(11, 1000)), None);
    std::fs::write(d.dir.join("sessions/10.json"), "{\"pid\":").unwrap();
    assert_eq!(says(&d.dir, &her), None);
}
