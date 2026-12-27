//! 登入（#311 行動 16／18）：qt-auth 的 PKCE，client `nook`、回呼 `http://127.0.0.1:47914/callback`（伺服器白名單，
//! 後端 PR #5889）。拿到的 `qtk_` 金鑰存系統保管：Mac 鑰匙圈、Windows 認證管理員；存不進去就報錯，不寫明文。
//! 流程：[`start`]（綁埠、組網址）→ 畫面執行緒開瀏覽器 → 背景 [`finish`]（等回呼、換金鑰、存起來）。

use std::net::TcpListener;
use std::path::PathBuf;
use std::time::Duration;

use nook_core::api::{Token, SITE};
use nook_core::hot::Saved;
use qt_auth::store::KeyStore;
use qt_auth::Pkce;

const CLIENT: &str = "nook";
const PORT: u16 = 47914;
/// 在瀏覽器按同意最多等多久
const WAIT: Duration = Duration::from_secs(300);

/// 這台的名字，金鑰會叫「Nook・<這個>」。網站在同名的重新連結時撤掉舊的，所以不能都叫 Mac：
/// 在第二台登入會把第一台登出
fn device() -> String {
    #[cfg(target_os = "macos")]
    let name = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok());
    #[cfg(not(target_os = "macos"))]
    let name = std::env::var("COMPUTERNAME").ok();
    let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
    name.unwrap_or_else(|| {
        (if cfg!(target_os = "macos") {
            "Mac"
        } else {
            "Windows"
        })
        .into()
    })
}

/// 後端網址。debug build 可以用 `NOOK_API` 換成本機的假後端（nook-core 只准正式站或本機 http）
pub fn site() -> String {
    #[cfg(debug_assertions)]
    if let Ok(s) = std::env::var("NOOK_API") {
        return s;
    }
    SITE.into()
}

/// debug build 用 `NOOK_KEY_FILE` 把金鑰存在這個檔：測登入、登出、重新連結時不動到系統保管裡的真金鑰
#[cfg(debug_assertions)]
fn test_key_file() -> Option<PathBuf> {
    // 帶 NOOK_TOKEN 跑也不碰正式的金鑰保管：失效時 forget() 只清開發用資料夾裡的檔
    std::env::var_os("NOOK_KEY_FILE")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("NOOK_TOKEN")?;
            Some(
                nook_core::cache::default_dir()
                    .ok()?
                    .parent()?
                    .join("apikey"),
            )
        })
}

/// 開登入頁；測試時（`NOOK_KEY_FILE`）只印網址，不開瀏覽器
pub fn open_page(url: &str, cx: &gpui_kit::App) {
    #[cfg(debug_assertions)]
    if test_key_file().is_some() {
        println!("nook: 登入網址 {url}");
        return;
    }
    cx.open_url(url);
}

fn store() -> KeyStore {
    #[cfg(debug_assertions)]
    if let Some(file) = test_key_file() {
        return KeyStore {
            service: "org.quarktech.nook.test",
            file,
            file_only: true,
            label: "Nook",
        };
    }
    // 檔案位置只有 Linux 沒有 Secret Service 時才用（桌面版不支援 Linux）；Mac、Windows 存不進保管就報錯
    let file = nook_core::cache::default_dir()
        .ok()
        .and_then(|d| Some(d.parent()?.join("apikey")))
        .unwrap_or_else(|| PathBuf::from("nook-apikey"));
    KeyStore {
        service: "org.quarktech.nook.apikey",
        file,
        file_only: false,
        label: "Nook",
    }
}

/// 正式版也認：測「沒有登入」時不讀系統保管裡的金鑰，也不能登入（不會蓋掉它）
fn no_login() -> bool {
    std::env::var_os("NOOK_NO_LOGIN").is_some()
}

/// 存著的金鑰。debug build 可以用 `NOOK_TOKEN` 直接給（測假後端用）
pub fn saved() -> Option<Token> {
    if no_login() {
        return None;
    }
    #[cfg(debug_assertions)]
    if let Ok(t) = std::env::var("NOOK_TOKEN") {
        return Some(Token(t));
    }
    store().load().0.map(Token)
}

/// 清掉本機存的金鑰、熱門紀錄、下載的書和晶片檔（金鑰失效時；按登出走 [`sign_out`]）。保管或檔案還留著就回錯，畫面要說一聲
pub fn forget() -> Result<(), String> {
    let key = store()
        .clear()
        .map_err(|e| format!("本機的金鑰沒清掉：{e}"));
    // 跟登出一樣清書：下一個登入的不能從快取開到上一個人的書
    let books = nook_core::sign_out(None, crate::web::books(), nook_core::eda::dir().as_deref());
    both(both(key, forget_prefs()), books)
}

fn forget_prefs() -> Result<(), String> {
    let prefs = match trend_prefs().map(std::fs::remove_file) {
        Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("熱門的看過紀錄沒清掉：{e}"))
        }
        _ => Ok(()),
    };
    let saved = trend_saved().map_or(Ok(()), |p| {
        Saved::forget(&p).map_err(|e| format!("熱門的離線清單沒清掉：{e}"))
    });
    both(prefs, saved)
}

/// 兩件都做完，錯誤接成一行
fn both(a: Result<(), String>, b: Result<(), String>) -> Result<(), String> {
    match (a, b) {
        (Err(a), Err(b)) => Err(format!("{a}；{b}")),
        (a, b) => a.and(b),
    }
}

/// 熱門頁記住的篩選、排列、看過的：書的快取資料夾旁邊；登出、過期時刪
pub fn trend_prefs() -> Option<PathBuf> {
    Some(
        nook_core::cache::default_dir()
            .ok()?
            .parent()?
            .join("trend.json"),
    )
}

/// 熱門上次拿到的清單（離線看），放在 [`trend_prefs`] 旁邊；登出、過期時刪
pub fn trend_saved() -> Option<PathBuf> {
    Some(trend_prefs()?.with_file_name(Saved::FILE))
}

/// 登出：叫後端撤掉這把金鑰，再清本機的金鑰和下載過的書。後端撤不掉（沒網路）照樣清本機，回錯誤讓畫面說一聲
pub fn sign_out(api: &nook_core::api::Client) -> Result<(), String> {
    // forget 已經先清了書，這裡只叫後端撤金鑰
    let local = forget();
    both(local, nook_core::sign_out(Some(api), None, None))
}

/// 重新連結：新金鑰已經存好，撤掉舊的、清掉舊帳號的書、晶片檔和熱門紀錄。不能叫 [`forget`]，會把剛存的新金鑰刪掉
pub fn retire(old: &nook_core::api::Client) -> Result<(), String> {
    let local = forget_prefs();
    both(
        local,
        nook_core::sign_out(
            Some(old),
            crate::web::books(),
            nook_core::eda::dir().as_deref(),
        ),
    )
}

/// 綁回呼的埠、組瀏覽器要開的網址
pub fn start() -> Result<(Pkce, TcpListener, String), String> {
    if no_login() {
        return Err("這次是用 NOOK_NO_LOGIN 開的，不能登入".into());
    }
    ask()
}

/// 不看環境變數：同一個程式裡別的測試會設 NOOK_NO_LOGIN（swap.rs），誰先跑不一定
fn ask() -> Result<(Pkce, TcpListener, String), String> {
    let p = Pkce::new();
    let l = qt_auth::listen_on(PORT).map_err(|e| e.to_string())?;
    let url = qt_auth::authorize_url_for(CLIENT, &site(), &p, &device());
    Ok((p, l, url))
}

/// 背景跑：等瀏覽器帶 code 回來、換金鑰、存進系統保管
pub fn finish(p: Pkce, l: TcpListener) -> Result<Token, String> {
    let code = qt_auth::wait_code(l, &p.state, WAIT).map_err(|e| e.to_string())?;
    let key = qt_auth::exchange(&site(), &code, &p.verifier)?;
    store()
        .save(&key)
        .map_err(|e| format!("金鑰存不進系統保管：{e}"))?;
    Ok(Token(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_nook_client() {
        let (p, l, url) = ask().unwrap();
        drop(l);
        assert!(url.contains("/api/v1/trend/link/authorize?client=nook&"));
        assert!(url.contains(&format!("state={}", p.state)));
        assert!(url.contains("code_challenge_method=S256"));
        // 埠是伺服器白名單那個
        assert_eq!(PORT, 47914);
    }
}
