//! 抓熱門資料的程式（`trend/`，node）自己的測試，跟著 cargo test 一起在 CI 跑。

#[test]
fn trend_collector() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../trend/test.js");
    let out = std::process::Command::new("node")
        .arg(script)
        .output()
        .expect("要有 node 才能測 trend/");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
