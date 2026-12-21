//! 登入拿 qtk_ 金鑰（跟手機同一套：PKCE S256＋state）。桌面用固定 loopback：
//! 伺服器白名單寫死回呼 `http://127.0.0.1:47913/callback`，App 不帶 redirect_uri。
//! 流程：`Pkce::new()` → `listen()` → 開瀏覽器到 `authorize_url()` → `wait_code()` → `exchange()`。
//! 開瀏覽器是各平台自己的事；電腦版存金鑰在 [`store`]（Android 的在 `android/` 的 KeyVault）。
//! qt-app 和 Nook 共用（#311）：`CLIENT`／`PORT` 是 qt-app 的；別的 App 用 [`authorize_url_for`]、[`listen_on`]
//! 帶自己在伺服器白名單的 client 和埠。

pub mod store;

use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};

/// 跟伺服器 `trend_link.QT_APP_PORT` 約定的埠，改了兩邊要一起改
pub const PORT: u16 = 47913;
pub const CLIENT: &str = "qt-app";

#[derive(Debug, PartialEq)]
pub enum LoginError {
    /// 47913 被別的程式佔走
    PortBusy,
    /// 使用者在確認頁按了拒絕
    Denied,
    TimedOut,
    Other(String),
}

impl std::fmt::Display for LoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoginError::PortBusy => write!(f, "登入用的埠被別的程式佔用，關掉它再試"),
            LoginError::Denied => write!(f, "在網頁上按了拒絕"),
            LoginError::TimedOut => write!(f, "等太久沒按同意"),
            LoginError::Other(s) => write!(f, "{s}"),
        }
    }
}

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

fn random_b64(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("系統亂數不能用");
    URL_SAFE_NO_PAD.encode(b)
}

impl Pkce {
    /// verifier 43 字、state 22 字（都在伺服器接受的字元和長度內）
    pub fn new() -> Pkce {
        let verifier = random_b64(32);
        Pkce {
            challenge: challenge_of(&verifier),
            verifier,
            state: random_b64(16),
        }
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

fn challenge_of(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// 網址參數編碼（RFC 3986 保留字以外都編）；qt-core 各支 API 共用
pub fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// 瀏覽器要開的網址。`site` 例如 `https://www.quarktech.org`；`device` 會變成金鑰名稱「qt-app・{device}」
pub fn authorize_url(site: &str, p: &Pkce, device: &str) -> String {
    authorize_url_for(CLIENT, site, p, device)
}

/// 同上，指定 client：手機版的回呼是伺服器白名單裡的 App Link，不是桌面的 loopback
pub fn authorize_url_for(client: &str, site: &str, p: &Pkce, device: &str) -> String {
    let device: String = device.chars().take(30).collect();
    format!(
        "{}/api/v1/trend/link/authorize?client={}&code_challenge={}&code_challenge_method=S256&state={}&device={}",
        site.trim_end_matches('/'),
        enc(client),
        p.challenge,
        p.state,
        enc(&device)
    )
}

/// 綁 127.0.0.1（不是 localhost、::1）。Windows 要獨占，不然別的程式能用 SO_REUSEADDR 搶同一個埠。
pub fn listen() -> Result<TcpListener, LoginError> {
    listen_on(PORT)
}

/// 同 [`listen`]，綁別的埠（別的 App 在伺服器白名單的回呼埠）
pub fn listen_on(port: u16) -> Result<TcpListener, LoginError> {
    bind(SocketAddr::from(([127, 0, 0, 1], port))).map_err(|e| match e.kind() {
        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied => LoginError::PortBusy,
        _ => LoginError::Other(e.to_string()),
    })
}

#[cfg(not(windows))]
fn bind(addr: SocketAddr) -> io::Result<TcpListener> {
    TcpListener::bind(addr)
}

// shortcut: 這段沒在 Windows 編過（Mac 沒裝 Windows 目標），第一次在 Windows 編時確認
#[cfg(windows)]
fn bind(addr: SocketAddr) -> io::Result<TcpListener> {
    use socket2::{Domain, Socket, Type};
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{setsockopt, SOL_SOCKET, SO_EXCLUSIVEADDRUSE};
    let s = Socket::new(Domain::IPV4, Type::STREAM, None)?;
    let on: i32 = 1;
    // SAFETY: s 是剛開的 socket，optval 指向 4 bytes 的 i32
    let r = unsafe {
        setsockopt(
            s.as_raw_socket() as usize,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            (&on as *const i32).cast(),
            4,
        )
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    s.bind(&addr.into())?;
    s.listen(8)?;
    Ok(s.into())
}

/// `/callback?…` 的 query 取一個值（只需要 code、state、error，都是 URL 安全字元）
fn param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
}

/// 回呼伺服器收到一個請求
#[derive(Debug, PartialEq)]
enum Callback {
    /// 不是 /callback（例如 favicon）：404
    Other,
    /// state 不是這次的：400，繼續等（同一台別的程式打得到 127.0.0.1，不能讓它把登入弄失敗）
    BadState,
    /// 這次登入的結果
    Done(Result<String, LoginError>),
}

/// 一個請求的第一行 → 怎麼處理
fn parse_callback(request_line: &str, state: &str) -> Callback {
    let Some(query) = request_line
        .strip_prefix("GET ")
        .and_then(|r| r.split(' ').next())
        .and_then(|p| p.strip_prefix("/callback?"))
    else {
        return Callback::Other;
    };
    if param(query, "state") != Some(state) {
        return Callback::BadState;
    }
    Callback::Done(match (param(query, "code"), param(query, "error")) {
        (Some(c), _) if !c.is_empty() => Ok(c.to_string()),
        (_, Some("access_denied")) => Err(LoginError::Denied),
        _ => Err(LoginError::Other("回呼沒有 code".into())),
    })
}

fn respond(mut s: &TcpStream, status: &str, body: &str) {
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>QuarkTech</title>\
         <body style=\"font:16px system-ui;padding:40px\">{body}</body>"
    );
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Referrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{page}",
        page.len()
    );
}

/// 等瀏覽器帶 code 回來。收到這次的回呼（同意或拒絕）就回傳，listener 跟著關掉；state 不對的不算，繼續等到逾時。
pub fn wait_code(l: TcpListener, state: &str, timeout: Duration) -> Result<String, LoginError> {
    let end = Instant::now() + timeout;
    let other = |e: io::Error| LoginError::Other(e.to_string());
    l.set_nonblocking(true).map_err(other)?;
    loop {
        let s = match l.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() > end {
                    return Err(LoginError::TimedOut);
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(other(e)),
        };
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        if BufReader::new(&s).read_line(&mut line).is_err() {
            continue;
        }
        match parse_callback(line.trim_end(), state) {
            Callback::Other => respond(&s, "404 Not Found", ""),
            Callback::BadState => respond(&s, "400 Bad Request", "這不是這次登入的回呼。"),
            Callback::Done(r) => {
                let msg = match &r {
                    Ok(_) => "已連結 QuarkTech，可以關掉這個分頁回到 App。",
                    Err(LoginError::Denied) => "已取消連結，可以關掉這個分頁。",
                    Err(_) => "連結失敗，請回到 App 再試一次。",
                };
                respond(&s, "200 OK", msg);
                return r;
            }
        }
    }
}

/// 用授權碼換金鑰（一次有效，60 秒內）。回傳 `qtk_…`
pub fn exchange(site: &str, code: &str, verifier: &str) -> Result<String, String> {
    #[derive(serde::Deserialize)]
    struct Resp {
        key: String,
    }
    let url = format!("{}/api/v1/trend/link/token", site.trim_end_matches('/'));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut r = agent
        .post(&url)
        .send_json(serde_json::json!({"code": code, "code_verifier": verifier}))
        .map_err(|e| e.to_string())?;
    let status = r.status();
    if !status.is_success() {
        let body = r.body_mut().read_to_string().unwrap_or_default();
        let detail = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v["detail"].as_str().map(str::to_string))
            .unwrap_or(body);
        return Err(format!("換金鑰失敗（{status}）：{detail}"));
    }
    let k: Resp = r.body_mut().read_json().map_err(|e| e.to_string())?;
    if !k.key.starts_with("qtk_") {
        return Err("伺服器回的不是 qtk_ 金鑰".into());
    }
    Ok(k.key)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 別的 App（Nook，#311）帶自己的 client 和埠：網址的 client 是它的，埠照給的綁
    #[test]
    fn other_app_brings_its_own_client_and_port() {
        let p = Pkce::new();
        let u = authorize_url_for("nook", "https://x.org/", &p, "mac");
        assert!(
            u.starts_with("https://x.org/api/v1/trend/link/authorize?client=nook&"),
            "{u}"
        );
        assert!(authorize_url("https://x.org", &p, "mac").contains("client=qt-app&"));
        let l = listen_on(0).unwrap();
        let port = l.local_addr().unwrap().port();
        assert_ne!(port, PORT);
        assert!(matches!(listen_on(port), Err(LoginError::PortBusy)));
    }

    #[test]
    fn pkce_s256_rfc7636_example() {
        // RFC 7636 附錄 B
        assert_eq!(
            challenge_of("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let p = Pkce::new();
        assert_eq!(
            (p.verifier.len(), p.challenge.len(), p.state.len()),
            (43, 43, 22)
        );
        assert_ne!(p.state, Pkce::new().state);
    }

    #[test]
    fn authorize_url_has_no_redirect_uri() {
        let p = Pkce::new();
        let u = authorize_url("https://www.quarktech.org/", &p, "Jay 的 Mac&x");
        assert!(
            u.starts_with("https://www.quarktech.org/api/v1/trend/link/authorize?client=qt-app&")
        );
        assert!(u.contains(&format!("&state={}", p.state)));
        assert!(u.contains("&device=Jay%20%E7%9A%84%20Mac%26x"));
        assert!(!u.contains("redirect_uri"));
    }

    #[test]
    fn callback_parsing() {
        let ok = parse_callback("GET /callback?code=abc&state=s1 HTTP/1.1", "s1");
        assert_eq!(ok, Callback::Done(Ok("abc".into())));
        let denied = parse_callback("GET /callback?error=access_denied&state=s1 HTTP/1.1", "s1");
        assert_eq!(denied, Callback::Done(Err(LoginError::Denied)));
        for bad in [
            "GET /callback?code=abc&state=zz HTTP/1.1",
            "GET /callback?error=access_denied HTTP/1.1",
        ] {
            assert_eq!(parse_callback(bad, "s1"), Callback::BadState, "{bad}");
        }
        assert_eq!(
            parse_callback("GET /favicon.ico HTTP/1.1", "s1"),
            Callback::Other
        );
        assert_eq!(
            parse_callback("POST /callback?code=a&state=s1 HTTP/1.1", "s1"),
            Callback::Other
        );
    }

    #[test]
    fn loopback_roundtrip() {
        // 不綁 47913（CI 上可能被佔），用任意埠測 wait_code 的收發
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let _ = TcpStream::connect(("127.0.0.1", port))
                .and_then(|mut s| write!(s, "GET /favicon.ico HTTP/1.1\r\n\r\n"));
            // 別的程式送 state 不對的拒絕：回 400，登入照樣等下去（資安審查 nook-library 6775c37）
            let mut bad = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(
                bad,
                "GET /callback?error=access_denied&state=x HTTP/1.1\r\n\r\n"
            )
            .unwrap();
            let mut bad_page = String::new();
            let _ = io::Read::read_to_string(&mut bad, &mut bad_page);
            assert!(bad_page.starts_with("HTTP/1.1 400"), "{bad_page}");
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(
                s,
                "GET /callback?code=C0de&state=st HTTP/1.1\r\nHost: x\r\n\r\n"
            )
            .unwrap();
            let mut out = String::new();
            let _ = io::Read::read_to_string(&mut s, &mut out);
            out
        });
        assert_eq!(
            wait_code(l, "st", Duration::from_secs(5)),
            Ok("C0de".into())
        );
        let page = t.join().unwrap();
        assert!(page.starts_with("HTTP/1.1 200 OK"));
        assert!(page.contains("Referrer-Policy: no-referrer"));
    }
}
