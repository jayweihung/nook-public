//! 人物模型檔（VRM，授權不可再散佈）：從後端下載，只存在 App 私人資料夾，登出時刪掉。電腦版和手機版同一套。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::api::Client;
use crate::natasha::avatar_key;

/// 存模型、刪模型一次一個：登出先停再刪，存的人拿到鎖先看有沒有被停，刪完就不會又寫回來
static FILES: Mutex<()> = Mutex::new(());

fn files() -> MutexGuard<'static, ()> {
    FILES.lock().unwrap_or_else(|e| e.into_inner())
}

/// 存檔名：Natasha 是 None，老師給 id
pub fn file_name(tutor: Option<&str>) -> String {
    format!("{}.vrm", avatar_key(tutor))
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
            eprintln!("nook: 刪不掉人物的模型：{e}");
        }
    }
}

/// 模型（授權不可散佈）的資料夾只給自己讀（資安審查 1d2dd8c）；Windows 的使用者資料夾本來就只有自己
fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let _ = dir;
    Ok(())
}

/// 本機有就用，沒有就下載存起來。`stop` 給停了的不留檔
pub fn load(
    api: &Arc<Client>,
    dir: &Path,
    tutor: Option<&str>,
    stop: &Arc<AtomicBool>,
) -> Result<Vec<u8>, String> {
    let name = file_name(tutor);
    if let Ok(b) = std::fs::read(dir.join(&name)) {
        // 舊版存的資料夾也改成只給自己（資安審查 bd78532）
        let _ = private_dir(dir);
        // 外型換過就在背景抓新的，下次打開是新的；連不上照用本機的
        let (api, tutor, stop) = (api.clone(), tutor.map(str::to_owned), stop.clone());
        let dir = dir.to_owned();
        std::thread::spawn(move || {
            let have = std::fs::read_to_string(dir.join(format!("{name}.etag")));
            match api.avatar_newer(tutor.as_deref(), &have.unwrap_or_default()) {
                Ok(Some((new, tag))) => {
                    let _ = save(&dir, &name, &new, Some(&tag), &stop);
                }
                Ok(None) => {}
                Err(e) => eprintln!("nook: 問不到人物有沒有換：{e}"),
            }
        });
        return Ok(b);
    }
    let (bytes, tag) = (api.avatar(tutor)).map_err(|e| format!("模型下載不到：{e}"))?;
    save(dir, &name, &bytes, tag.as_deref(), stop)?;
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
        eprintln!("nook: 模型存不了：{e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 停了就不留檔_登出刪乾淨() {
        let dir = std::env::temp_dir().join(format!("nook-avatar-file-{}", std::process::id()));
        let stop = AtomicBool::new(false);
        save(&dir, "tutor.math.vrm", b"vrm", Some("\"a\""), &stop).unwrap();
        assert_eq!(std::fs::read(dir.join("tutor.math.vrm")).unwrap(), b"vrm");
        assert_eq!(
            std::fs::read_to_string(dir.join("tutor.math.vrm.etag")).unwrap(),
            "\"a\""
        );
        halt(&stop);
        forget(&dir);
        assert!(save(&dir, "tutor.math.vrm", b"vrm", None, &stop).is_err());
        assert!(!dir.exists());
        assert_eq!(file_name(None), "manager.chief.vrm");
    }
}
