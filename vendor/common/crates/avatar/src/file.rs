//! 人物模型檔（VRM，授權不可再散佈）：只存 App 私人資料夾，登出、金鑰失效時整個刪掉。
//! 這裡不連後端：下載由 App 給函式（[`Fetch`]），每次要下載時才叫，連線由它自己拿最新的。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// 模型和它的 ETag
pub type Got = (Vec<u8>, Option<String>);
/// 下載模型：給手上那份的 ETag（沒有是空的）；沒換過回 None
pub type Fetch = Arc<dyn Fn(&str) -> Result<Option<Got>, No> + Send + Sync>;

/// 為什麼沒有模型
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum No {
    /// 這把金鑰不能拿（401、403）：手上那份也要刪，不再試
    Refused,
    /// 連不上、壞了
    Lost(String),
}

/// 存模型、刪模型一次一個：登出先停再刪，存的人拿到鎖先看有沒有被停，刪完就不會又寫回來
static FILES: Mutex<()> = Mutex::new(());

fn files() -> MutexGuard<'static, ()> {
    FILES.lock().unwrap_or_else(|e| e.into_inner())
}

/// 停掉還在下載的：回來之後那邊不會再寫檔，可以刪了
pub fn halt(stop: &AtomicBool) {
    let _files = files();
    stop.store(true, Ordering::SeqCst);
}

/// 登出、金鑰失效：整個資料夾刪掉（授權只給登入的人看）。先停掉下載再叫
pub fn forget(dir: &Path) {
    let _files = files();
    if let Err(e) = std::fs::remove_dir_all(dir) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("avatar: 刪不掉人物的模型：{e}");
        }
    }
}

/// 模型（授權不可散佈）的資料夾只給自己讀；Windows 的使用者資料夾本來就只有自己
fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let _ = dir;
    Ok(())
}

/// 本機有就用，沒有就下載存起來。`name` 是存檔名，`stop` 給停了的不留檔
pub fn load(fetch: &Fetch, dir: &Path, name: &str, stop: &Arc<AtomicBool>) -> Result<Vec<u8>, No> {
    if let Ok(b) = std::fs::read(dir.join(name)) {
        let _ = private_dir(dir);
        // 外型換過就在背景抓新的，下次打開是新的；連不上照用本機的
        let (fetch, name, stop) = (fetch.clone(), name.to_owned(), stop.clone());
        let dir = dir.to_owned();
        std::thread::spawn(move || {
            let have = std::fs::read_to_string(dir.join(format!("{name}.etag")));
            match fetch(&have.unwrap_or_default()) {
                // 後端沒給 ETag 就分不出來有沒有換，不動
                Ok(Some((new, Some(tag)))) => {
                    let _ = save(&dir, &name, &new, Some(&tag), &stop);
                }
                Ok(_) => {}
                // 權限拿掉了：停下，手上那份刪掉
                Err(No::Refused) if !stop.load(Ordering::SeqCst) => {
                    halt(&stop);
                    forget(&dir);
                }
                Err(e) => eprintln!("avatar: 問不到人物有沒有換：{e:?}"),
            }
        });
        return Ok(b);
    }
    let (bytes, tag) = fetch("")?.ok_or_else(|| No::Lost("後端沒給模型".into()))?;
    save(dir, name, &bytes, tag.as_deref(), stop).map_err(No::Lost)?;
    Ok(bytes)
}

/// 存模型和它的 ETag（先寫暫存檔再改名，下到一半不會留壞檔）。存不了下次再下載，不算錯；被停了才是錯
fn save(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    tag: Option<&str>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let _files = files();
    // 下載途中登出、退下了：不留檔
    if stop.load(Ordering::SeqCst) {
        return Err("已停下".into());
    }
    let (tmp, etag) = (
        dir.join(format!("{name}.part")),
        dir.join(format!("{name}.etag")),
    );
    let saved = std::fs::create_dir_all(dir)
        .and_then(|()| private_dir(dir))
        .and_then(|()| std::fs::write(&tmp, bytes))
        // 先拿掉舊的 ETag：換到一半斷掉，下次會重抓，不會拿新標記配舊模型
        .and_then(|()| match std::fs::remove_file(&etag) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        })
        .and_then(|()| std::fs::rename(&tmp, dir.join(name)))
        .and_then(|()| tag.map_or(Ok(()), |t| std::fs::write(&etag, t)));
    if let Err(e) = saved {
        eprintln!("avatar: 模型存不了：{e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("avatar-file-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn stopped_keeps_nothing_and_logout_wipes() {
        let dir = dir("stop");
        let stop = AtomicBool::new(false);
        save(&dir, "chief.vrm", b"vrm", Some("\"a\""), &stop).unwrap();
        assert_eq!(std::fs::read(dir.join("chief.vrm")).unwrap(), b"vrm");
        assert_eq!(
            std::fs::read_to_string(dir.join("chief.vrm.etag")).unwrap(),
            "\"a\""
        );
        halt(&stop);
        forget(&dir);
        assert!(save(&dir, "chief.vrm", b"vrm", None, &stop).is_err());
        assert!(!dir.exists());
    }

    #[test]
    fn downloads_once_then_asks_with_its_tag() {
        let dir = dir("load");
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let tx = Mutex::new(tx);
        let fetch: Fetch = Arc::new(move |have| {
            tx.lock().unwrap().send(have.to_owned()).unwrap();
            Ok((have != "\"a\"").then(|| (b"vrm".to_vec(), Some("\"a\"".to_owned()))))
        });
        for _ in 0..2 {
            assert_eq!(load(&fetch, &dir, "chief.vrm", &stop).unwrap(), b"vrm");
        }
        assert_eq!(rx.recv().unwrap(), "");
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(),
            "\"a\""
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        halt(&stop);
        forget(&dir);
    }

    /// 權限拿掉了（403）：手上有的也刪掉、停下；連不上只是這次問不到，照用本機的
    #[test]
    fn refused_wipes_the_copy_but_a_lost_line_keeps_it() {
        let dir = dir("refused");
        let put = || save(&dir, "a", b"vrm", Some("t"), &AtomicBool::new(false)).unwrap();
        let ask = |no: No| -> (Result<Vec<u8>, No>, Arc<AtomicBool>) {
            let (tx, rx) = std::sync::mpsc::channel();
            let tx = Mutex::new(tx);
            let fetch: Fetch = Arc::new(move |_| {
                tx.lock().unwrap().send(()).unwrap();
                Err(no.clone())
            });
            let stop = Arc::new(AtomicBool::new(false));
            let got = load(&fetch, &dir, "a", &stop);
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            (got, stop)
        };
        put();
        let (got, stop) = ask(No::Lost("斷線".into()));
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(got.is_ok() && dir.exists() && !stop.load(Ordering::SeqCst));
        let (got, stop) = ask(No::Refused);
        assert!(got.is_ok(), "先用手上的，問到了才拿掉");
        let t = std::time::Instant::now();
        while dir.exists() && t.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!dir.exists() && stop.load(Ordering::SeqCst));
        assert_eq!(ask(No::Refused).0, Err(No::Refused), "沒有檔也不留");
        assert!(!dir.exists());
    }
}
