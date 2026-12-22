//! 版號 0.1.<commit 數>+<sha 前 7 碼>，跟手機版（android/app/build.gradle.kts）、安裝檔的檔名同一個算法。

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).output().ok()?;
    let s = String::from_utf8(o.stdout).ok()?.trim().to_string();
    (o.status.success() && !s.is_empty()).then_some(s)
}

fn main() {
    // 公開版（scripts/public-export.sh 匯出的 nook-public）沒有這裡的歷史，照它寫的 VERSION（0.1.<N>+<sha>）
    let file =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../VERSION");
    if file.exists() {
        // 不存在時不寫：cargo 會當成每次都要重跑
        println!("cargo:rerun-if-changed={}", file.display());
    }
    let fixed = std::fs::read_to_string(&file).ok().and_then(|s| {
        let s = s.trim();
        let (n, sha) = s.strip_prefix("0.1.")?.split_once('+')?;
        (n.parse::<u32>().is_ok() && !sha.is_empty()).then(|| (n.to_string(), sha.to_string()))
    });
    // 沒有 git 的地方編（原始碼包）：第 0 版，網站上的都算新版
    let (n, sha) = fixed.unwrap_or_else(|| {
        (
            git(&["rev-list", "--count", "HEAD"]).unwrap_or_else(|| "0".into()),
            git(&["rev-parse", "--short=7", "HEAD"]).unwrap_or_else(|| "nogit".into()),
        )
    });
    // 公開版是公司那台自己編的：不給「把這個檔送出去」的按鈕（#921）
    println!("cargo:rustc-check-cfg=cfg(nook_public)");
    if file.exists() {
        println!("cargo:rustc-cfg=nook_public");
    }
    println!("cargo:rustc-env=NOOK_BUILD={n}");
    println!("cargo:rustc-env=NOOK_VERSION=0.1.{n}+{sha}");
    // Windows 主執行緒預設只有 1MB 堆疊（Mac、Linux 是 8MB），畫複雜的頁會爆（debug 版實測過）
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
    println!("cargo:rerun-if-changed=build.rs");
    // commit、換分支都會寫 logs/HEAD（工作樹有自己的一份）
    if let Some(p) = git(&["rev-parse", "--git-path", "logs/HEAD"]) {
        println!("cargo:rerun-if-changed={p}");
    }
}
