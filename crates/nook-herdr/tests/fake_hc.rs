//! 用假的 hc 從頭問一次：記下它收到的參數，只能有 ls、get、send、machine ls
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use nook_herdr::{cell::Proc, hc::in_dirs, Asked, Herdr, Question, Role, Said, Stop, Watch};
use serde_json::json;

/// Nook 自己
fn me() -> Proc {
    Proc {
        pid: std::process::id(),
        parent: 1,
        start: 1,
        name: "nook".into(),
        argv: vec!["nook".into()],
    }
}

struct Desk {
    dir: PathBuf,
    root: PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Desk {
    fn new() -> Desk {
        let dir = std::env::temp_dir().join(format!("nook-hc-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("wiki")).unwrap();
        fs::create_dir_all(dir.join("tab/run")).unwrap();
        fs::write(dir.join("tab/run/mcp.json"), "{\"mcpServers\":{}}").unwrap();
        fs::write(dir.join("tab/tab.tsv"), "agent\tlocal-natasha\n").unwrap();
        let root = fs::canonicalize(dir.join("wiki")).unwrap();
        let d = Desk { dir, root };
        let argv = [
            "claude",
            "--mcp-config",
            &d.at("tab/run/mcp.json"),
            "--tools",
            "Read,Grep,Glob",
            "--strict-mcp-config",
            "--no-chrome",
        ];
        d.put(
            "get",
            &json!({"address": "t5", "state": "live", "status": {"state": "idle"},
            "foreground": {"argv": argv, "cwd": &d.root, "pid": 4194000}})
            .to_string(),
        );
        d.put(
            "ls",
            &json!({"terminals": [
            {"address": "t5", "state": "live", "agent": "claude-code"},
            {"address": "far/x9", "state": "live", "agent": "claude-code"}]})
            .to_string(),
        );
        d.put("machine", "{\"machines\":[]}");
        d.put("send", "{}");
        let dir = d.dir.display();
        fs::write(
            d.dir.join("hc"),
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\037' \"$a\"; done >> {dir}/log\n\
             printf '\\n' >> {dir}/log\nenv | grep -q '^HC_' && exit 9\n\
             [ -e {dir}/fail-$1 ] && exit 1\ncat {dir}/out-$1\n"
            ),
        )
        .unwrap();
        fs::set_permissions(d.dir.join("hc"), fs::Permissions::from_mode(0o755)).unwrap();
        d
    }
    fn at(&self, p: &str) -> String {
        self.dir.join(p).to_str().unwrap().to_owned()
    }
    fn put(&self, cmd: &str, out: &str) {
        fs::write(self.dir.join(format!("out-{cmd}")), out).unwrap();
    }
    fn herdr(&self) -> Herdr {
        self.herdr_in(|| vec![me()])
    }
    fn herdr_in(&self, procs: fn() -> Vec<Proc>) -> Herdr {
        Herdr::with(
            self.dir.join("hc"),
            &self.root,
            self.dir.join("office.conf"),
            procs,
        )
    }
    fn log(&self) -> Vec<Vec<String>> {
        let s = fs::read_to_string(self.dir.join("log")).unwrap_or_default();
        (s.lines())
            .map(|l| {
                l.trim_end_matches('\u{1f}')
                    .split('\u{1f}')
                    .map(str::to_owned)
                    .collect()
            })
            .collect()
    }
    fn ask(&self) -> Asked {
        let q = Question {
            picked: "/clear\n!ls \"x\"".into(),
            text: "/quit 是什麼".into(),
            ..Default::default()
        };
        Asked::write(&self.root, &q).unwrap()
    }
    fn row(&self, text: &str) -> serde_json::Value {
        json!({"type": "user", "isSidechain": false, "cwd": &self.root, "message": {"content": text}})
    }
    /// 問過一題、在那一格被中斷：等那題的，和它的紀錄檔
    fn cut(&self) -> (Watch, PathBuf) {
        let mut a = self.ask();
        // 送之前那一格是閒著的
        let now = fs::read_to_string(self.dir.join("out-get")).unwrap();
        let idle = ["working", "blocked", "unknown"]
            .iter()
            .fold(now.clone(), |s, x| s.replace(x, "idle"));
        self.put("get", &idle);
        let c = self.herdr().send(&mut a, false).unwrap();
        self.put("get", &now);
        fs::remove_file(self.dir.join("log")).unwrap();
        let logs = self.dir.join("projects");
        let to = logs.join(nook_herdr::said::folder_name(&self.root.to_string_lossy()));
        fs::create_dir_all(&to).unwrap();
        let f = to.join("a.jsonl");
        let stop = "[Request interrupted by user for tool use]";
        fs::write(&f, format!("{}\n{}\n", self.row(&a.line()), self.row(stop))).unwrap();
        let mut w = Watch::at(&logs, &self.root, &c, &a);
        assert_eq!(w.poll(), Said::Cut("".into()));
        (w, f)
    }
    fn try_send(&self, anyway: bool) -> Result<nook_herdr::Cell, Stop> {
        self.herdr().send(&mut self.ask(), anyway)
    }
    fn sent(&self) -> usize {
        self.log().iter().filter(|a| a[0] == "send").count()
    }
}

#[test]
fn 從頭問一次() {
    let d = Desk::new();
    let mut a = d.ask();
    let c = d.herdr().send(&mut a, false).unwrap();
    assert_eq!((c.address.as_str(), c.role), ("t5", Role::Natasha));
    for args in d.log() {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args[..] {
            ["ls", "--json"] | ["machine", "ls", "--json"] | ["get", "t5", "--json"] => {}
            ["send", "t5", line] => assert_eq!(line, a.line()),
            _ => panic!("不該有的指令 {args:?}"),
        }
    }
    assert_eq!(d.sent(), 1);
    // 回答從紀錄檔讀
    let name = nook_herdr::said::folder_name(d.root.to_str().unwrap());
    let dir = d.dir.join("projects").join(name);
    fs::create_dir_all(&dir).unwrap();
    let mut w = Watch::at(&d.dir.join("projects"), &d.root, &c, &a);
    assert_eq!(w.poll(), Said::Nothing);
    let row = |cwd: &Path| {
        let u = json!({"type": "user", "isSidechain": false, "cwd": cwd, "message": {"content": a.line()}});
        let s = json!({"type": "assistant", "isSidechain": false, "cwd": cwd,
            "message": {"stop_reason": "end_turn", "content": [{"type": "text", "text": "答案"}]}});
        format!("{u}\n{s}\n")
    };
    // 資料夾名一樣、路徑不一樣的別人
    fs::write(dir.join("b.jsonl"), row(Path::new("/other"))).unwrap();
    assert_eq!(w.poll(), Said::Nothing);
    // 還沒寫完的一行不算；前面超過 4 MB 也找得到
    let big = format!("{{\"x\":\"{}\"}}\n", "a".repeat(5 * 1024 * 1024));
    let full = big + &row(&d.root);
    fs::write(dir.join("a.jsonl"), full.trim_end()).unwrap();
    assert_eq!(w.poll(), Said::Part(String::new()));
    fs::write(dir.join("a.jsonl"), &full).unwrap();
    assert_eq!(w.poll(), Said::Done("答案".into()));
    // 同一題在兩個檔：不猜
    fs::write(dir.join("c.jsonl"), row(&d.root)).unwrap();
    assert_eq!(
        Watch::at(&d.dir.join("projects"), &d.root, &c, &a).poll(),
        Said::Lost
    );
}

#[test]
fn 一項不對就不送() {
    let no = |d: &Desk, anyway: bool| {
        let e = d.try_send(anyway).unwrap_err();
        assert_eq!(d.sent(), 0);
        e
    };
    // 接著別台：仍然要問才送
    let d = Desk::new();
    d.put("machine", "{\"machines\":[{\"name\":\"home\"}]}");
    assert_eq!(no(&d, false), Stop::Linked);
    d.try_send(true).unwrap();
    let d = Desk::new();
    fs::write(d.dir.join("office.conf"), "x=1\ntasks-ssh=home\n").unwrap();
    assert_eq!(no(&d, false), Stop::Linked);
    fs::write(d.dir.join("office.conf"), "x=1\ntask_name=home\n").unwrap();
    d.try_send(false).unwrap();
    // 別台從 ssh 接進來
    let d = Desk::new();
    let ssh = || {
        let p = |pid, parent, a: &[&str]| Proc {
            pid,
            parent,
            start: 1,
            name: a[0].into(),
            argv: a.iter().map(|s| s.to_string()).collect(),
        };
        vec![me(), p(5, 1, &["sshd"]), p(6, 5, &["hc", "connect"])]
    };
    let got = d.herdr_in(ssh).send(&mut d.ask(), false);
    assert_eq!((got, d.sent()), (Err(Stop::Linked), 0));
    d.herdr_in(ssh).send(&mut d.ask(), true).unwrap();
    // 程式清單讀不到（連自己都沒有）：仍然要問也不送
    let d = Desk::new();
    let got = d.herdr_in(Vec::new).send(&mut d.ask(), true);
    assert!(matches!(got, Err(Stop::Other(_))) && d.sent() == 0);
    // 指令失敗、空的、壞的、少欄位：仍然要問也不送
    for cmd in ["ls", "machine", "get"] {
        for bad in ["", "壞", "[]", "{}"] {
            let d = Desk::new();
            d.put(cmd, bad);
            no(&d, true);
        }
        let d = Desk::new();
        fs::write(d.dir.join(format!("fail-{cmd}")), "").unwrap();
        no(&d, true);
    }
    // Herdr 不收那一句：不說成 hc 叫不動
    let d = Desk::new();
    fs::write(d.dir.join("fail-send"), "").unwrap();
    assert!(matches!(d.try_send(false), Err(Stop::Other(s)) if s.contains("收不了話")));
    // office.conf 在但讀不到（是資料夾）
    let d = Desk::new();
    fs::create_dir(d.dir.join("office.conf")).unwrap();
    assert!(matches!(no(&d, true), Stop::Other(_)));
    // 在忙、停下來問
    for (state, want) in [("working", true), ("blocked", false), ("unknown", false)] {
        let d2 = Desk::new();
        d2.put(
            "get",
            &fs::read_to_string(d2.dir.join("out-get"))
                .unwrap()
                .replace("idle", state),
        );
        assert_eq!(no(&d2, true) == Stop::Busy, want, "{state}");
        // 看過它被中斷、之後沒再做別的：一直說在忙也送；停下來問、別格的不算
        let (w, _) = d2.cut();
        let mut h = d2.herdr();
        h.cut = Some(("t6".into(), w.clone()));
        assert!(h.send(&mut d2.ask(), false).is_err());
        h.cut = Some(("t5".into(), w));
        assert_eq!(h.send(&mut d2.ask(), false).is_ok(), want, "{state}");
    }
}

/// 中斷後使用者在那一格問了別的，可能正停在「可以讀嗎」：送過去的 Enter 會替他按同意
#[test]
fn 中斷後又有動靜就不送() {
    use std::io::Write;
    let busy = |d: &Desk, w: &Watch| {
        let got = fs::read_to_string(d.dir.join("out-get")).unwrap();
        d.put("get", &got.replace("idle", "working"));
        let mut h = d.herdr();
        h.cut = Some(("t5".into(), w.clone()));
        let got = h.send(&mut d.ask(), false).err();
        (got, d.sent())
    };
    let (yes, no) = ((None, 1), (Some(Stop::Busy), 0));
    // Claude 自己補的一行、更早的對話檔：照送
    let d = Desk::new();
    let (w, f) = d.cut();
    let mut add = fs::OpenOptions::new().append(true).open(&f).unwrap();
    writeln!(add, "{}", json!({"type": "last-prompt"})).unwrap();
    let old = fs::File::create(f.with_file_name("old.jsonl")).unwrap();
    let hour = std::time::Duration::from_secs(3600);
    old.set_modified(std::time::SystemTime::now() - hour)
        .unwrap();
    assert_eq!(busy(&d, &w), yes);
    // 同一個對話又有新的一句
    let d = Desk::new();
    let (w, f) = d.cut();
    let mut add = fs::OpenOptions::new().append(true).open(&f).unwrap();
    writeln!(add, "{}", d.row("別的題目")).unwrap();
    assert_eq!(busy(&d, &w), no);
    // 最後一行還在寫
    let d = Desk::new();
    let (w, f) = d.cut();
    let mut add = fs::OpenOptions::new().append(true).open(&f).unwrap();
    write!(add, "{{\"type\":\"us").unwrap();
    assert_eq!(busy(&d, &w), no);
    // 換了新對話
    let d = Desk::new();
    let (w, f) = d.cut();
    fs::write(f.with_file_name("new.jsonl"), "").unwrap();
    assert_eq!(busy(&d, &w), no);
    // 紀錄檔不見了
    let d = Desk::new();
    let (w, f) = d.cut();
    fs::remove_file(f).unwrap();
    assert_eq!(busy(&d, &w), no);
}

#[test]
fn hc_不從_wiki_資料夾和相對路徑拿() {
    let d = Desk::new();
    fs::copy(d.dir.join("hc"), d.root.join("hc")).unwrap();
    assert_eq!(
        in_dirs(&[d.root.clone(), "bin".into(), ".".into()], &d.root),
        None
    );
    let real = fs::canonicalize(&d.dir).unwrap();
    assert_eq!(
        in_dirs(&[d.root.clone(), real.clone()], &d.root),
        Some(real.join("hc"))
    );
}
