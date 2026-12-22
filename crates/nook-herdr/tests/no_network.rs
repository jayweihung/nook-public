//! 問的話和回答不能離開這台（#921）：這個 crate 沒有會連網的套件，自己也不碰網路，只開 `hc` 一支程式。

use std::collections::{HashMap, HashSet};

const SRC: [(&str, &str); 6] = [
    ("lib.rs", include_str!("../src/lib.rs")),
    ("ask.rs", include_str!("../src/ask.rs")),
    ("cell.rs", include_str!("../src/cell.rs")),
    ("hc.rs", include_str!("../src/hc.rs")),
    ("said.rs", include_str!("../src/said.rs")),
    ("access.rs", include_str!("../src/access.rs")),
];

/// 從 Cargo.lock 一路往下的套件，沒有會連網的
#[test]
fn 用到的套件都不連網() {
    let lock = include_str!("../../../Cargo.lock").replace("\r\n", "\n");
    let deps: HashMap<&str, Vec<&str>> = (lock.split("[[package]]").skip(1))
        .map(|p| {
            let name = p
                .split("name = \"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            let list = p.split("dependencies = [").nth(1).unwrap_or("");
            let list = list.split("\n]").next().unwrap();
            let list = (list.lines().map(|l| l.trim().trim_matches([',', '"'])))
                .map(|l| l.split(' ').next().unwrap())
                .filter(|l| !l.is_empty());
            (name, list.collect())
        })
        .collect();
    let me = &deps["nook-herdr"];
    assert_eq!(*me, ["serde_json", "sysinfo", "uuid"]);
    let (mut seen, mut todo) = (HashSet::new(), me.clone());
    while let Some(d) = todo.pop() {
        if seen.insert(d) {
            todo.extend(deps.get(d).into_iter().flatten());
        }
    }
    for bad in [
        "ureq",
        "reqwest",
        "hyper",
        "tokio",
        "socket2",
        "rustls",
        "native-tls",
        "curl",
        "mio",
    ] {
        assert!(!seen.contains(bad), "用到 {bad}");
    }
    assert!(!include_str!("../Cargo.toml").contains("\"network\""));
}

#[test]
fn 程式不碰網路_只在_hc_rs_開程式() {
    for (f, s) in SRC {
        for line in s.lines().filter(|l| !l.trim_start().starts_with("//")) {
            for bad in [
                "std::net",
                "TcpStream",
                "UdpSocket",
                "unsafe",
                "print!",
                "println!",
                "dbg!",
            ] {
                assert!(!line.contains(bad), "{f} 用了 {bad}：{line}");
            }
            assert!(f == "hc.rs" || !line.contains("process::"), "{f}：{line}");
        }
    }
    let hc = SRC[3].1;
    assert_eq!(hc.matches("Command::new").count(), 1);
    // 只有這幾種指令
    assert_eq!(hc.matches("self.run(&[\"").count(), 1);
    assert!(hc.contains("self.run(&[\"send\""));
    for bad in ["\"exec\"", "\"keys\"", "\"put\"", "\"--force\"", "\"--on\""] {
        assert!(!hc.contains(bad), "{bad}");
    }
}
