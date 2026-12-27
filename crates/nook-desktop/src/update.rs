//! Mac 版換新版：CI 編好就把站長那台「應用程式」裡的 Nook.app 換掉（scripts/mac-dmg.sh），
//! 這裡只看磁碟上的是不是比正在跑的新，重開就是。不從網路自動裝東西。

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::settings::BUILD;

/// 這支在哪個 .app 裡；`cargo run` 和 Windows 的沒有
pub fn bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let app = exe.ancestors().nth(3)?;
    (app.extension()? == "app").then(|| app.to_path_buf())
}

/// 從 DMG 直接開（或被 macOS 搬到暫時的位置）：換新版、重開機後都找不到它
fn off_disk(p: &Path) -> bool {
    p.starts_with("/Volumes") || p.components().any(|c| c.as_os_str() == "AppTranslocation")
}

/// 正在跑的是從安裝檔裡直接開的
pub fn from_dmg() -> bool {
    bundle().is_some_and(|p| off_disk(&p))
}

/// 那個位置的 Nook 是第幾版（commit 數）；沒有、或是別人家同名的 App 回 None
fn installed(app: &Path) -> Option<u64> {
    let read = |key: &str| {
        let o = Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(app.join("Contents/Info.plist"))
            .output()
            .ok()?;
        let s = String::from_utf8(o.stdout).ok()?.trim().to_owned();
        o.status.success().then_some(s)
    };
    let id = read("CFBundleIdentifier")?;
    // 測試版打包成另一個 id：`open` 才不會叫到正式裝的那份
    let test = cfg!(debug_assertions) && id == "org.quarktech.nook.dev";
    (id == "org.quarktech.nook" || test).then_some(())?;
    read("CFBundleVersion")?.parse().ok()
}

/// 磁碟上這一份已經換成比較新的，重開就是
pub fn ready() -> bool {
    bundle().and_then(|p| installed(&p)) > BUILD.parse().ok()
}

/// 從安裝檔裡直接開、「應用程式」裡有一樣新或更新的：回那一份，改開它
/// （Dock 圖示可能釘在舊的安裝檔上，不然怎麼點都是舊版）
pub fn better() -> Option<PathBuf> {
    if !from_dmg() {
        return None;
    }
    let home = PathBuf::from(std::env::var_os("HOME")?).join("Applications/Nook.app");
    [home, "/Applications/Nook.app".into()]
        .into_iter()
        .find(|p| installed(p) >= BUILD.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_from_the_dmg_is_noticed() {
        for p in [
            "/Volumes/Nook 0.1.200/Nook.app",
            "/private/var/folders/x/T/AppTranslocation/1/d/Nook.app",
        ] {
            assert!(off_disk(Path::new(p)), "{p}");
        }
        for p in ["/Applications/Nook.app", "/Users/a/Volumes/Nook.app"] {
            assert!(!off_disk(Path::new(p)), "{p}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reads_only_our_own_version() {
        let d = std::env::temp_dir().join(format!("nook-installed-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Contents")).unwrap();
        assert_eq!(installed(&d), None);
        for (id, want) in [("org.quarktech.nook", Some(7)), ("com.example.nook", None)] {
            let plist = format!(
                "<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string>\
                 <key>CFBundleVersion</key><string>7</string></dict></plist>"
            );
            std::fs::write(d.join("Contents/Info.plist"), plist).unwrap();
            assert_eq!(installed(&d), want, "{id}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
