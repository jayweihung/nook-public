//! 開著的 App，磁碟上那份被換成新版（mac-dock-pull）以後：沒在用時自己重開成新版。
//! 按鈕、「做到一半的事」有哪些、重開後回到哪一頁，各 App 自己做；這裡只有兩邊一樣的：
//! 現在能不能重開（[`Now::ok`]）、那一份是不是完整的（[`intact`]）、重開不搶焦點（[`again`]）。
//! 只有 Mac 會自己重開；其他系統 [`unused`] 給 None，照舊按按鈕。

use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// 多久沒人動才算沒在用
pub const AWAY: Duration = Duration::from_secs(10 * 60);
/// 檔換好多久才重開：mac-dock-pull 一個檔一個檔換，剛看到的那一刻可能只換了一半
pub const SETTLED: Duration = Duration::from_secs(60);

/// 判斷那一刻的樣子
#[derive(Clone, Copy, Debug)]
pub struct Now {
    /// 這個 App 在最前面
    pub front: bool,
    /// 上次在這個 App 裡按鍵、按滑鼠到現在
    pub app: Duration,
    /// 上次動這台電腦（鍵盤、滑鼠、捲動）到現在，見 [`unused`]；問不到是 None
    pub machine: Option<Duration>,
    /// 發現檔換了到現在
    pub swapped: Duration,
    /// 有做到一半的事（打到一半的字、正在聊、正在播）
    pub busy: bool,
}

impl Now {
    /// 可不可以自己重開。在最前面時看整台電腦：只捲動、只看的時候 App 收不到按鍵，但人在
    pub fn ok(&self) -> bool {
        let Some(machine) = self.machine else {
            return false;
        };
        let away = if self.front {
            machine.min(self.app)
        } else {
            self.app
        };
        !self.busy && self.swapped >= SETTLED && away >= AWAY
    }
}

/// 這台電腦多久沒人動（鍵盤、滑鼠、捲動都算；只問秒數，不看按了什麼，不用另外給權限）
#[cfg(target_os = "macos")]
pub fn unused() -> Option<Duration> {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    }
    // kCGEventSourceStateCombinedSessionState、kCGAnyInputEventType
    // SAFETY: 兩個都是傳值的整數，回一個 f64
    let s = unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
    Duration::try_from_secs_f64(s).ok()
}

#[cfg(not(target_os = "macos"))]
pub fn unused() -> Option<Duration> {
    None
}

/// 整包 `.app` 簽章驗得過：換到一半、少檔的不開。要讀整包，放背景跑
pub fn intact(app: &Path) -> bool {
    Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(app)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// 等這個程序結束，再打開 `app`。本來在最前面（`front`）就開在最前面，不然開在後面（`open -g`：
/// 不搶正在打字的視窗；新的那份要自己認 `args`，不把自己叫到前面）。叫完就照平常的方式結束自己；
/// 一定要 `-n`：程序結束後系統的登記還會留著零點幾秒，沒有 `-n` 這時 `open` 去叫那份已經不在的，
/// 錯誤 -600，什麼都沒開（2026-12-30 21:45 關掉就沒回來）。
/// 一分鐘還沒結束就不開了，不然之後他自己關掉時會又被打開。`args` 看得到（`ps`），只放旗標
pub fn again(app: &Path, front: bool, args: &[&str]) -> std::io::Result<()> {
    after(std::process::id(), 600, "/usr/bin/open", app, front, args)
}

/// 每 0.1 秒看一次，看 `tries` 次
fn after(
    pid: u32,
    tries: u32,
    open: &str,
    app: &Path,
    front: bool,
    args: &[&str],
) -> std::io::Result<()> {
    let wait = r#"n=$1; shift
while kill -0 "$0" 2>/dev/null; do [ $((n-=1)) -gt 0 ] || exit 1; sleep 0.1; done; exec "$@""#;
    let mut c = Command::new("/bin/bash");
    c.args(["-c", wait])
        .args([&pid.to_string(), &tries.to_string()])
        .arg(open);
    c.arg("-n").args((!front).then_some("-g"));
    c.arg(app).arg("--args").args(args);
    // 自己一組：App 結束時不會跟著被收掉
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    c.spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(3600);
    const JUST: Duration = Duration::from_secs(5);
    const IDLE: Now = Now {
        front: false,
        app: LONG,
        machine: Some(LONG),
        swapped: LONG,
        busy: false,
    };

    #[test]
    fn reopens_only_when_nobody_is_using_it() {
        assert!(IDLE.ok());
        assert!(
            Now {
                front: true,
                ..IDLE
            }
            .ok(),
            "在最前面，但電腦沒人動"
        );
        // 在別的 App 打字：這個在後面，可以重開（不搶焦點）
        let typing_elsewhere = Now {
            machine: Some(JUST),
            ..IDLE
        };
        assert!(typing_elsewhere.ok());
        assert!(
            !Now {
                front: true,
                ..typing_elsewhere
            }
            .ok(),
            "在最前面，人在捲動或在看"
        );
        assert!(!Now { app: JUST, ..IDLE }.ok(), "剛按過");
        assert!(!Now { busy: true, ..IDLE }.ok(), "做到一半");
        assert!(
            !Now {
                swapped: JUST,
                ..IDLE
            }
            .ok(),
            "可能只換了一半"
        );
        assert!(
            !Now {
                machine: None,
                ..IDLE
            }
            .ok(),
            "問不到就不自己重開"
        );
        let edge = Now {
            app: AWAY,
            swapped: SETTLED,
            ..IDLE
        };
        assert!(edge.ok());
        assert!(!Now {
            app: AWAY - JUST,
            ..edge
        }
        .ok());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_half_swapped_app_is_not_opened() {
        let d = dir("intact");
        let bin = d.join("A.app/Contents/MacOS/A");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::create_dir_all(d.join("A.app/Contents/Resources")).unwrap();
        std::fs::copy("/usr/bin/true", &bin).unwrap();
        let plist = "<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>A</string>\
                     <key>CFBundleIdentifier</key><string>test.a</string></dict></plist>";
        std::fs::write(d.join("A.app/Contents/Info.plist"), plist).unwrap();
        let res = d.join("A.app/Contents/Resources/x");
        std::fs::write(&res, "one").unwrap();
        let app = d.join("A.app");
        let signed = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&app)
            .output()
            .unwrap();
        assert!(signed.status.success(), "{signed:?}");
        assert!(intact(&app));
        std::fs::write(&res, "two").unwrap();
        assert!(!intact(&app), "一個檔換了、簽章還是舊的");
        assert!(!intact(&d.join("none.app")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 舊的還在跑就不開；結束後才開，路徑有空白、參數都原樣交過去；本來在後面才帶 `-g`，
    /// 兩種都要帶 `-n`（沒帶會偶爾關掉就沒開回來，#1450）
    #[cfg(unix)]
    #[test]
    fn opens_only_after_the_old_one_is_gone() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = dir("behind");
        let (fake, out) = (d.join("open"), d.join("out"));
        std::fs::write(
            &fake,
            format!(
                "#!/bin/bash\nprintf '%s\\n' \"$@\" > '{0}.t'; mv '{0}.t' '{0}'\n",
                out.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = Path::new("/x/My App.app");
        for (front, want) in [
            (false, "-n\n-g\n/x/My App.app\n--args\n--a\nb c\n"),
            (true, "-n\n/x/My App.app\n--args\n--a\nb c\n"),
        ] {
            let mut old = Command::new("/bin/sleep").arg("60").spawn().unwrap();
            after(
                old.id(),
                600,
                fake.to_str().unwrap(),
                app,
                front,
                &["--a", "b c"],
            )
            .unwrap();
            std::thread::sleep(Duration::from_millis(500));
            assert!(!out.exists(), "舊的還在跑");
            old.kill().unwrap();
            old.wait().unwrap();
            let t = std::time::Instant::now();
            while !out.exists() {
                assert!(t.elapsed() < Duration::from_secs(20), "沒開");
                std::thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(std::fs::read_to_string(&out).unwrap(), want);
            std::fs::remove_file(&out).unwrap();
        }
        // 舊的一直沒結束：不等了，之後才結束也不開
        let mut old = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        after(old.id(), 3, fake.to_str().unwrap(), app, false, &[]).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        old.kill().unwrap();
        old.wait().unwrap();
        std::thread::sleep(Duration::from_secs(1));
        assert!(!out.exists(), "等太久了還是開了");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("common-reopen-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}
