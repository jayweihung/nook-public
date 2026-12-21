//! 電腦版存 qtk_ 金鑰（原 qt-desktop login.rs，#311 搬來給 Nook 共用）：
//! Mac 鑰匙圈、Windows 認證管理員、Linux Secret Service（`secret-tool`）。
//! Linux 沒有 Secret Service 才退回 600 檔案；舊版存的檔案讀到就搬進保管，讀回來一樣才刪檔。
//! 每支 App 帶自己的保管名稱和檔案位置（[`KeyStore`]），彼此的金鑰不會互蓋。
//!
//! Mac 為什麼透過 `/usr/bin/security` 存取、不用 keyring：App 是自簽（沒有 Apple 團隊 ID），App 自己建的鑰匙圈項目
//! 只認這個執行檔的指紋，每重編、每次更新讀金鑰就跳一次輸入密碼（站長 11/30 因此改存檔案）。
//! 由 `security` 建的項目只信任 `security` 這支系統工具，App 換版不會再問。代價跟 600 檔案一樣：同一個帳號跑的程式
//! 都能叫 `security` 讀到；多的是金鑰不再以明文放在磁碟和備份裡。

use std::path::{Path, PathBuf};

/// 保管裡的帳號欄；各 App 用保管名稱（service）分開
const ACCOUNT: &str = "qtk";

/// 一支 App 的金鑰放哪
pub struct KeyStore {
    /// 系統保管裡的名稱，例如 qt-app 的 `org.quarktech.qt.apikey`
    pub service: &'static str,
    /// 舊版的金鑰檔、退回存檔時的位置、`file_only` 時唯一的位置
    pub file: PathBuf,
    /// 只用檔案、不碰系統保管（測試新版時，不動到使用者的金鑰）
    pub file_only: bool,
    /// Linux `secret-tool` 項目的標籤（鑰匙圈 App 裡看到的名字）
    pub label: &'static str,
}

impl KeyStore {
    /// 讀金鑰，回 (金鑰, 設定頁那行「金鑰存在…」)
    pub fn load(&self) -> (Option<String>, String) {
        if !valid_service(self.service) {
            return (None, BAD_SERVICE.into());
        }
        if self.file_only {
            return (read_file(&self.file), in_file(&SYSTEM, true));
        }
        load_from(&SYSTEM, self.service, self.label, &self.file)
    }

    /// 存金鑰，回設定頁那行「金鑰存在…」。Mac、Windows 存不進保管就報錯，不寫明文
    pub fn save(&self, key: &str) -> std::io::Result<String> {
        if !valid(key) {
            return Err(std::io::Error::other(BAD_KEY));
        }
        if !valid_service(self.service) {
            return Err(std::io::Error::other(BAD_SERVICE));
        }
        if self.file_only {
            write_private(&self.file, key.as_bytes())?;
            return Ok(in_file(&SYSTEM, true));
        }
        save_to(&SYSTEM, self.service, self.label, &self.file, key)
    }

    /// 金鑰被撤銷或無效、登出時清掉（保管和檔案都清）。兩邊都試；有一邊還留著就回錯，呼叫端要讓使用者知道
    pub fn clear(&self) -> std::io::Result<()> {
        let vault = if !self.file_only && valid_service(self.service) {
            clear_in(&SYSTEM, self.service)
        } else {
            Ok(())
        };
        let file = match std::fs::remove_file(&self.file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
        vault.and(file)
    }
}

/// 刪完再讀一次，讀得到就是沒刪掉（各平台刪除指令的結束碼不一樣：Mac 找不到回 44、Linux 沒有 Secret Service 也失敗，不靠它）
fn clear_in(v: &Vault, service: &str) -> std::io::Result<()> {
    (v.del)(service);
    match (v.get)(service) {
        Some(_) => Err(std::io::Error::other(format!("{}裡的金鑰刪不掉", v.name))),
        None => Ok(()),
    }
}

/// 系統保管的動作；單元測試換成假的（搬移失敗時檔案要留著）
struct Vault {
    get: fn(&str) -> Option<String>,
    set: fn(&str, &str, &str) -> Result<(), String>,
    del: fn(&str),
    /// 設定頁寫的名字
    name: &'static str,
    /// 存不進保管時退回 600 檔案（Linux 很多主機沒有 Secret Service）；Mac、Windows 寧可報錯，不寫明文
    fallback: bool,
}

#[cfg(windows)]
mod vault {
    use super::ACCOUNT;
    use keyring::Entry;

    pub const NAME: &str = "Windows 認證管理員";

    pub fn get(svc: &str) -> Option<String> {
        Entry::new(svc, ACCOUNT).ok()?.get_password().ok()
    }

    pub fn set(svc: &str, key: &str, _label: &str) -> Result<(), String> {
        let e = Entry::new(svc, ACCOUNT).map_err(|e| e.to_string())?;
        if e.set_password(key).is_err() {
            // 舊項目是別的簽章建的時，改它可能被拒：刪掉重建
            let _ = e.delete_credential();
            e.set_password(key).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn del(svc: &str) {
        if let Ok(e) = Entry::new(svc, ACCOUNT) {
            let _ = e.delete_credential();
        }
    }
}

/// Mac `/usr/bin/security`、Linux `secret-tool`：金鑰只走 stdin／stdout，不放在命令列（`ps` 看得到）
#[cfg(not(windows))]
mod vault {
    use super::ACCOUNT;
    use std::io::Write;
    use std::process::{Command, Stdio};

    #[cfg(target_os = "macos")]
    pub const NAME: &str = "Mac 鑰匙圈";
    #[cfg(not(target_os = "macos"))]
    pub const NAME: &str = "Linux Secret Service";

    fn run(mut c: Command, stdin: Option<&str>) -> Option<String> {
        let mut p = c
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        if let Some(s) = stdin {
            // 寫完就關 stdin，對方才會讀到結尾
            p.stdin.take()?.write_all(s.as_bytes()).ok()?;
        }
        let o = p.wait_with_output().ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }

    #[cfg(target_os = "macos")]
    fn cmd(args: &[&str]) -> Command {
        let mut c = Command::new("/usr/bin/security");
        c.args(args);
        c
    }

    #[cfg(target_os = "macos")]
    pub fn get(svc: &str) -> Option<String> {
        if !super::valid_service(svc) {
            return None;
        }
        run(
            cmd(&["find-generic-password", "-s", svc, "-a", ACCOUNT, "-w"]),
            None,
        )
        .filter(|k| !k.is_empty())
    }

    #[cfg(target_os = "macos")]
    pub fn set(svc: &str, key: &str, _label: &str) -> Result<(), String> {
        // 這行指令是拼出來的：名稱、金鑰都先核過字元，拆不出別的參數或指令
        if !super::valid_service(svc) {
            return Err(super::BAD_SERVICE.into());
        }
        if !super::valid(key) {
            return Err(super::BAD_KEY.into());
        }
        // `security -i` 從 stdin 讀指令，金鑰不上命令列；字元先擋過（`super::valid`），保管名稱是程式裡寫死的，拆不出別的參數
        run(
            cmd(&["-i"]),
            Some(&format!(
                "add-generic-password -U -s {svc} -a {ACCOUNT} -w {key}\n"
            )),
        )
        .map(drop)
        .ok_or_else(|| "存不進鑰匙圈".into())
    }

    #[cfg(target_os = "macos")]
    pub fn del(svc: &str) {
        if !super::valid_service(svc) {
            return;
        }
        run(
            cmd(&["delete-generic-password", "-s", svc, "-a", ACCOUNT]),
            None,
        );
    }

    #[cfg(not(target_os = "macos"))]
    fn tool(args: &[&str], svc: &str) -> Command {
        let mut c = Command::new("secret-tool");
        c.args(args).args(["service", svc, "account", ACCOUNT]);
        c
    }

    #[cfg(not(target_os = "macos"))]
    pub fn get(svc: &str) -> Option<String> {
        run(tool(&["lookup"], svc), None).filter(|k| !k.is_empty())
    }

    #[cfg(not(target_os = "macos"))]
    pub fn set(svc: &str, key: &str, label: &str) -> Result<(), String> {
        run(
            tool(&["store", &format!("--label={label}")], svc),
            Some(key),
        )
        .map(drop)
        .ok_or_else(|| "這台沒有 Secret Service（secret-tool）".into())
    }

    #[cfg(not(target_os = "macos"))]
    pub fn del(svc: &str) {
        run(tool(&["clear"], svc), None);
    }
}

const SYSTEM: Vault = Vault {
    get: vault::get,
    set: vault::set,
    del: vault::del,
    name: vault::NAME,
    fallback: cfg!(not(any(target_os = "macos", windows))),
};

fn in_vault(v: &Vault) -> String {
    format!("金鑰存在{}", v.name)
}

fn in_file(v: &Vault, file_only: bool) -> String {
    if file_only {
        "金鑰存在 App 測試資料夾的檔案（測試用，不碰系統保管）".into()
    } else {
        format!(
            "這台沒有{}，金鑰存在 App 資料夾的檔案（只有你能讀）",
            v.name
        )
    }
}

const BAD_SERVICE: &str = "保管名稱只能有英數和 ._-（程式寫錯了）";
const BAD_KEY: &str = "金鑰格式不對";

/// 保管名稱只准英數和 `._-`：Mac 經 `security -i` 一行指令帶進去，不能有空白、引號、換行拆出別的指令（審查 land-auth）
/// 開頭不能是 `-`（會被當成 security 的選項，例如 `-A` 讓所有程式都能讀）
fn valid_service(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// qtk_ 開頭、只有英數和 `_-`（Mac 經 `security -i` 一行指令存，不能有空白、引號）
pub fn valid(k: &str) -> bool {
    k.starts_with("qtk_")
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn read_file(p: &Path) -> Option<String> {
    let k = std::fs::read_to_string(p).ok()?.trim().to_string();
    valid(&k).then_some(k)
}

/// 存進保管，讀回來一樣才算（Mac `security -i` 失敗不一定回錯）
fn put(v: &Vault, svc: &str, label: &str, key: &str) -> bool {
    (v.set)(svc, key, label).is_ok() && (v.get)(svc).as_deref() == Some(key)
}

fn load_from(v: &Vault, svc: &str, label: &str, path: &Path) -> (Option<String>, String) {
    if let Some(k) = (v.get)(svc).filter(|k| valid(k)) {
        return (Some(k), in_vault(v));
    }
    let Some(k) = read_file(path) else {
        return (None, "這台還沒存金鑰".into());
    };
    // 舊版存在檔案：搬進系統保管，讀回來一樣才刪檔（搬到一半不丟金鑰）
    let place = if put(v, svc, label, &k) && std::fs::remove_file(path).is_ok() {
        in_vault(v)
    } else {
        in_file(v, false)
    };
    (Some(k), place)
}

fn save_to(v: &Vault, svc: &str, label: &str, p: &Path, key: &str) -> std::io::Result<String> {
    if put(v, svc, label, key) {
        // 舊的明文檔（如果有）不留
        let _ = std::fs::remove_file(p);
        return Ok(in_vault(v));
    }
    if !v.fallback {
        return Err(std::io::Error::other(format!("存不進{}", v.name)));
    }
    write_private(p, key.as_bytes())?;
    Ok(in_file(v, false))
}

/// App 自己的檔（金鑰、設定、版面、記錄檔）一律用這支開：Unix 上資料夾 700、檔 600，
/// 舊檔、舊資料夾權限比較鬆的也收緊（資安盤點 #297 L7：Linux `~/.config` 常是 755、檔是 644，同台別的使用者讀得到）。
/// Windows 的 `%APPDATA%` 本來就只有自己能讀，不動。`append` 接在後面寫（記錄檔），不然整個蓋掉
pub fn private_file(p: &Path, append: bool) -> std::io::Result<std::fs::File> {
    if let Some(d) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d)?;
        #[cfg(unix)]
        std::fs::set_permissions(d, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.create(true);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(true);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let f = o.open(p)?;
    #[cfg(unix)]
    f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(f)
}

/// 整個蓋掉寫一份（[`private_file`]）
pub fn write_private(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::io::Write::write_all(&mut private_file(p, false)?, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    // 假的系統保管：每個測試一條執行緒，各自一份
    thread_local! {
        static FAKE: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    }
    fn fget(s: &str) -> Option<String> {
        FAKE.with(|m| m.borrow().get(s).cloned())
    }
    fn fset(s: &str, k: &str, _: &str) -> Result<(), String> {
        FAKE.with(|m| m.borrow_mut().insert(s.into(), k.into()));
        Ok(())
    }
    fn fdel(s: &str) {
        FAKE.with(|m| m.borrow_mut().remove(s));
    }
    fn fail(_: &str, _: &str, _: &str) -> Result<(), String> {
        Err("壞了".into())
    }
    /// 說存好了其實沒存（Mac `security -i` 指令錯了也回 0）
    fn lie(_: &str, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn fake(set: fn(&str, &str, &str) -> Result<(), String>, fallback: bool) -> Vault {
        Vault {
            get: fget,
            set,
            del: fdel,
            name: "假保管",
            fallback,
        }
    }

    /// 測試專用的暫存資料夾裡的 key 檔
    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("common-auth-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("key")
    }

    /// #297 L7：資料夾 700、檔 600，舊的 755／644 也收緊；記錄檔接著寫不蓋掉
    #[cfg(unix)]
    #[test]
    fn app_files_are_owner_only_even_when_they_were_looser() {
        use std::os::unix::fs::PermissionsExt;
        fn mode(p: &Path) -> u32 {
            std::fs::metadata(p).unwrap().permissions().mode() & 0o777
        }
        let p = tmp("perm");
        let d = p.parent().unwrap().to_path_buf();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(&p, "old").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&p, b"{}").unwrap();
        assert_eq!((mode(&d), mode(&p)), (0o700, 0o600));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{}");
        // 新資料夾、新檔
        let q = d.join("new").join("panic.log");
        for line in ["a\n", "b\n"] {
            std::io::Write::write_all(&mut private_file(&q, true).unwrap(), line.as_bytes())
                .unwrap();
        }
        assert_eq!(std::fs::read_to_string(&q).unwrap(), "a\nb\n");
        assert_eq!((mode(q.parent().unwrap()), mode(&q)), (0o700, 0o600));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn old_key_file_moves_into_the_vault_then_is_deleted() {
        let v = fake(fset, false);
        let p = tmp("move");
        std::fs::write(&p, "qtk_fake1\n").unwrap();
        let (k, place) = load_from(&v, "svc", "L", &p);
        assert_eq!(k.as_deref(), Some("qtk_fake1"));
        assert_eq!(place, "金鑰存在假保管");
        assert!(!p.exists(), "搬好要刪檔");
        assert_eq!(fget("svc").as_deref(), Some("qtk_fake1"));
        assert_eq!(
            load_from(&v, "svc", "L", &p).0.as_deref(),
            Some("qtk_fake1"),
            "之後從保管讀"
        );
    }

    #[test]
    fn nothing_saved_says_so() {
        let (k, place) = load_from(&fake(fset, false), "none", "L", &tmp("none"));
        assert_eq!((k, place.as_str()), (None, "這台還沒存金鑰"));
    }

    #[test]
    fn key_file_stays_when_the_vault_fails_or_lies() {
        for (name, set) in [("fail", fail as fn(&str, &str, &str) -> _), ("lie", lie)] {
            let v = fake(set, false);
            let p = tmp(name);
            std::fs::write(&p, "qtk_fake2").unwrap();
            let (k, place) = load_from(&v, "svc", "L", &p);
            assert_eq!(k.as_deref(), Some("qtk_fake2"));
            assert!(place.contains("檔案"), "{name}：{place}");
            assert!(p.exists(), "{name}：沒搬成功不能刪檔");
        }
    }

    #[test]
    fn save_into_the_vault_removes_the_old_plain_file() {
        let v = fake(fset, false);
        let p = tmp("save");
        std::fs::write(&p, "qtk_old").unwrap();
        save_to(&v, "svc", "L", &p, "qtk_new").unwrap();
        assert!(!p.exists());
        assert_eq!(fget("svc").as_deref(), Some("qtk_new"));
    }

    #[test]
    fn save_falls_back_to_a_600_file_only_where_allowed() {
        let p = tmp("fallback");
        assert!(
            save_to(&fake(fail, false), "svc", "L", &p, "qtk_x").is_err(),
            "Mac、Windows：存不進保管就報錯"
        );
        assert!(!p.exists(), "也不寫明文");
        save_to(&fake(fail, true), "svc", "L", &p, "qtk_x").unwrap();
        assert_eq!(read_file(&p).as_deref(), Some("qtk_x"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    /// 兩支 App（qt-app、Nook）各用自己的保管名稱：存一支不會蓋到另一支
    #[test]
    fn two_apps_keep_separate_keys() {
        let v = fake(fset, false);
        let (a, b) = (tmp("app-a"), tmp("app-b"));
        save_to(&v, "org.quarktech.qt.apikey", "QuarkTech App", &a, "qtk_qt").unwrap();
        save_to(&v, "org.quarktech.nook.apikey", "Nook", &b, "qtk_nook").unwrap();
        assert_eq!(
            load_from(&v, "org.quarktech.qt.apikey", "QuarkTech App", &a)
                .0
                .as_deref(),
            Some("qtk_qt")
        );
        assert_eq!(
            load_from(&v, "org.quarktech.nook.apikey", "Nook", &b)
                .0
                .as_deref(),
            Some("qtk_nook")
        );
    }

    /// 測試新版（file_only）只用檔案；clear 清掉檔案
    #[test]
    fn file_only_store_never_touches_the_vault() {
        let p = tmp("fileonly");
        let s = KeyStore {
            service: "org.quarktech.qt.never-used",
            file: p.clone(),
            file_only: true,
            label: "x",
        };
        assert!(s.save("not a key").is_err(), "格式不對就不存");
        let place = s.save("qtk_t").unwrap();
        assert!(place.contains("測試"), "{place}");
        assert_eq!(s.load().0.as_deref(), Some("qtk_t"));
        s.clear().unwrap();
        assert!(!p.exists());
        assert_eq!(s.load().0, None);
        s.clear().expect("本來就沒有也算清好");
    }

    /// 保管刪不掉要回錯，不能當作登出成功（資安審查 nook-library 6775c37）
    #[test]
    fn clear_says_when_the_vault_keeps_the_key() {
        fn stuck(_: &str) {}
        let v = fake(fset, false);
        fset("qt-test", "qtk_x", "").unwrap();
        clear_in(&v, "qt-test").unwrap();
        assert_eq!(fget("qt-test"), None);
        clear_in(&v, "qt-test").expect("本來就沒有也算清好");
        fset("qt-test", "qtk_x", "").unwrap();
        let v = Vault { del: stuck, ..v };
        let e = clear_in(&v, "qt-test").unwrap_err();
        assert!(e.to_string().contains("假保管"), "{e}");
    }

    /// 保管名稱有空白、換行、引號的一律不碰保管（Mac 會被拆成別的 security 指令）
    #[test]
    fn odd_service_names_are_refused() {
        assert!(valid_service("org.quarktech.nook.apikey") && valid_service("a_b-C9"));
        for svc in [
            "",
            "a b",
            "-A",
            "-A x",
            "--x",
            "a\nadd-generic-password",
            "a\"b",
            "a;b",
            "a'b",
        ] {
            assert!(!valid_service(svc), "{svc:?}");
            let p = tmp("badsvc");
            let s = KeyStore {
                service: Box::leak(svc.to_string().into_boxed_str()),
                file: p.clone(),
                file_only: false,
                label: "x",
            };
            assert!(s.save("qtk_x").is_err(), "{svc:?}");
            assert!(!p.exists(), "{svc:?}：也不寫檔");
            assert_eq!(s.load(), (None, BAD_SERVICE.to_string()));
        }
    }

    #[test]
    fn only_plain_qtk_keys_are_accepted() {
        assert!(valid("qtk_AZaz09-_"));
        for k in ["", "abc", "qtk_a b", "qtk_a\"b", "qtk_a\nb", "qtk_a;b"] {
            assert!(!valid(k), "{k:?}");
        }
    }

    /// Mac 的 set 先核名稱再核金鑰，各回各的錯；兩個都在碰鑰匙圈之前回（審查 6c3fca8）
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_set_says_which_is_wrong() {
        assert_eq!(
            vault::set("bad name", "qtk_x", "x"),
            Err(BAD_SERVICE.to_string())
        );
        assert_eq!(
            vault::set("qt-test", "not a key", "x"),
            Err(BAD_KEY.to_string())
        );
    }

    /// 真的系統保管（Mac 鑰匙圈、Windows 認證管理員、Linux secret-tool）存、讀、刪一次，用測試名稱和假金鑰。
    /// 會寫進這台登入帳號的保管，預設不跑：`cargo test -p common-auth real_vault -- --ignored`
    #[test]
    #[ignore]
    fn real_vault_round_trip() {
        let svc = "org.quarktech.qt.test";
        (SYSTEM.del)(svc);
        assert!(put(&SYSTEM, svc, "QuarkTech test", "qtk_fake_round_trip"));
        assert_eq!((SYSTEM.get)(svc).as_deref(), Some("qtk_fake_round_trip"));
        assert!(
            put(&SYSTEM, svc, "QuarkTech test", "qtk_fake_again"),
            "第二次存是更新"
        );
        (SYSTEM.del)(svc);
        assert_eq!((SYSTEM.get)(svc), None);
    }
}
