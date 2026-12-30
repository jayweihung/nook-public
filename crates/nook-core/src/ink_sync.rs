//! 手寫板同步（#1300）。只有他打開的那塊交給 Link，網路在背景，停用就丟掉整條連線。
//! 不印錯誤或訊框，裡面可能有金鑰或筆跡。
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use common_pad::{link::Link, Pad};
use serde_json::json;
use tungstenite::{client::IntoClientRequest, protocol::WebSocketConfig, Connector, Message};

use crate::api::{Client, SITE};

pub use common_pad::link::BEAT;

const TIMEOUT: Duration = Duration::from_secs(5);
const FRAME: usize = 64 * 1024;
const RETRY: Duration = Duration::from_secs(3);

/// 本機認證失效要清全部，對端失效只影響這條連線的板子。
#[derive(Debug, PartialEq, Eq)]
pub enum Revoked {
    Account,
    Board,
}

enum Received {
    Ready,
    Text(String, u64),
    Full,
}

const ACTIVE: u8 = 0;
const LEAVING: u8 = 1;
const CLOSED: u8 = 2;
const ACCOUNT: u8 = 3;
const BOARD: u8 = 4;

// 空房前排的段不能送給後來的人。只讀標頭，不複製筆跡。
#[derive(serde::Deserialize)]
struct Presence<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    others: usize,
}

/// 同步停止時丟棄。登出先停收送，撤銷 API 結束才丟棄這條連線。
pub struct Line {
    ready: bool,
    pending: Option<String>,
    room: u64,
    tx: mpsc::SyncSender<(u64, String)>,
    rx: mpsc::Receiver<Received>,
    state: Arc<AtomicU8>,
}

impl Drop for Line {
    fn drop(&mut self) {
        self.state.store(CLOSED, Ordering::Release);
    }
}

fn endpoint(site: &str) -> Option<String> {
    if site == SITE {
        return Some(format!("wss://{}/ws/board", SITE.strip_prefix("https://")?));
    }
    // 只有本機假後端可以走明文。整個 authority 重新核過，不沿用 base 裡的路徑。
    let (host, port) = site.strip_prefix("http://")?.rsplit_once(':')?;
    if !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
        return None;
    }
    Some(format!(
        "ws://{host}:{}/ws/board",
        port.parse::<u16>().ok()?
    ))
}

impl Line {
    fn start(api: &Client, key: &str) -> Option<Self> {
        let url = endpoint(api.site())?;
        let bearer = api.bearer().ok()?;
        let auth =
            json!({"type":"auth","token":bearer.strip_prefix("Bearer ")?,"id":key}).to_string();
        let state = Arc::new(AtomicU8::new(ACTIVE));
        let (tx, outgoing) = mpsc::sync_channel(1);
        let (incoming, rx) = mpsc::sync_channel(32);
        let quit = state.clone();
        std::thread::Builder::new()
            .name("board".into())
            .spawn(move || {
                session(&url, &auth, outgoing, incoming, &quit);
            })
            .ok()?;
        Some(Self {
            tx,
            room: 0,
            rx,
            state,
            ready: false,
            pending: None,
        })
    }
}

// 不跟轉址。跟 qt-app 同樣指定 ring，桌面版同時有兩個 rustls provider。
fn session(
    url: &str,
    auth: &str,
    outgoing: mpsc::Receiver<(u64, String)>,
    incoming: mpsc::SyncSender<Received>,
    state: &AtomicU8,
) -> Option<()> {
    let req = url.into_client_request().ok()?;
    let uri = req.uri();
    let host = uri.host()?.trim_matches(['[', ']']);
    let mut addrs = (host, uri.port_u16().unwrap_or(443))
        .to_socket_addrs()
        .ok()?;
    let live = || state.load(Ordering::Acquire) == ACTIVE;
    let tcp = addrs.find_map(|a| {
        if live() {
            TcpStream::connect_timeout(&a, TIMEOUT).ok()
        } else {
            None
        }
    })?;
    tcp.set_read_timeout(Some(TIMEOUT)).ok()?;
    tcp.set_write_timeout(Some(TIMEOUT)).ok()?;
    let raw = tcp.try_clone().ok()?;
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .ok()?
    .with_root_certificates(rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    })
    .with_no_client_auth();
    let config = WebSocketConfig::default()
        .max_message_size(Some(FRAME))
        .max_frame_size(Some(FRAME));
    let (mut ws, _) = tungstenite::client_tls_with_config(
        req,
        tcp,
        Some(config),
        Some(Connector::Rustls(Arc::new(tls))),
    )
    .ok()?;
    if !live() {
        return None;
    }
    raw.set_read_timeout(Some(Duration::from_millis(30))).ok()?;
    ws.send(Message::text(auth.to_owned())).ok()?;
    let mut deadline = Instant::now() + TIMEOUT;
    let mut ping = Instant::now() + Duration::from_secs(15);
    let mut authed = false;
    let mut room = 0;
    let mut next = Instant::now();
    while state.load(Ordering::Acquire) != CLOSED && Instant::now() < deadline {
        if live() && authed && Instant::now() >= next {
            if let Ok((queued, text)) = outgoing.try_recv() {
                if queued != room || !live() {
                    continue;
                }
                if text.len() > FRAME {
                    return None;
                }
                ws.send(Message::text(text)).ok()?;
                next = Instant::now() + Duration::from_millis(55);
            }
        }
        if Instant::now() >= ping {
            ws.send(Message::Ping(Default::default())).ok()?;
            ping = Instant::now() + Duration::from_secs(15);
        }
        match ws.read() {
            Ok(Message::Close(close)) => {
                let scope = match close.map(|f| u16::from(f.code)) {
                    Some(4401) => ACCOUNT,
                    Some(4410) if authed => BOARD,
                    Some(4429) => return incoming.send(Received::Full).ok(),
                    _ => return None,
                };
                // 停止與收到撤權只取先發生的那一個，通知不經過可能已滿的畫面佇列。
                let _ = state.compare_exchange(ACTIVE, scope, Ordering::AcqRel, Ordering::Acquire);
                return None;
            }
            Ok(Message::Text(_)) if !live() => {}
            Ok(Message::Text(t)) => {
                if !authed {
                    let v = serde_json::from_str::<serde_json::Value>(&t).ok()?;
                    if v["type"] != "auth_ok" || v["conn"].as_str()?.is_empty() {
                        return None;
                    }
                    authed = true;
                    incoming.send(Received::Ready).ok()?;
                }
                if let Ok(Presence {
                    kind: "peers",
                    others: 0,
                }) = serde_json::from_str(&t)
                {
                    room += 1;
                }
                incoming.send(Received::Text(t.to_string(), room)).ok()?;
            }
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue
            }
            _ => return None,
        }
        if authed {
            deadline = Instant::now() + Duration::from_secs(45);
        }
    }
    None
}

/// 同一塊板斷線後保留 Link，重連時會補整塊。收板、換人或登出時直接丟掉。
pub struct Sharing {
    key: String,
    api: Arc<Client>,
    link: Link,
    line: Option<Line>,
    retry: Instant,
    label: &'static str,
}

impl Sharing {
    /// Natasha 是空字串，老師用 tutor 的代號。兩者永遠分開。
    pub fn new(api: Arc<Client>, tutor: &str) -> Option<Self> {
        let key = if tutor.is_empty() {
            "natasha".to_string()
        } else {
            let id = <sha2::Sha256 as sha2::Digest>::digest(tutor.as_bytes());
            format!("{id:x}")
        };
        Some(Self {
            line: Some(Line::start(&api, &key)?),
            key,
            api,
            link: Link::default(),
            retry: Instant::now(),
            label: "連線中・停止",
        })
    }

    /// 停止畫面和網路之間的資料交換。只保留已認證的連線，不再重連。
    pub fn into_logout(self) -> Option<Line> {
        let mut line = self.line.filter(|l| l.ready)?;
        line.state.store(LEAVING, Ordering::Release);
        line.pending = None;
        Some(line)
    }

    /// 停止與斷線走同一處。只處理這條連線在停止之前收到的通知。
    pub fn stop(mut self) -> Result<(), Revoked> {
        self.close_line()
    }

    fn close_line(&mut self) -> Result<(), Revoked> {
        match self
            .line
            .take()
            .map(|l| l.state.swap(CLOSED, Ordering::AcqRel))
        {
            Some(ACCOUNT) => Err(Revoked::Account),
            Some(BOARD) => Err(Revoked::Board),
            _ => Ok(()),
        }
    }

    #[cfg(feature = "sample")]
    pub fn wait_for_board_close(&self) {
        let start = Instant::now();
        while Arc::strong_count(&self.line.as_ref().unwrap().state) > 1 {
            assert!(start.elapsed() < TIMEOUT);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn label(&self) -> &'static str {
        self.label
    }

    /// 每 BEAT 一次。回傳是否重畫，失去權限時呼叫端立即停線並丟掉受影響的板子。
    pub fn tick(&mut self, pad: &mut Pad) -> Result<bool, Revoked> {
        let key = &self.key;
        let mut boards = |f: &mut dyn FnMut(&str, &mut Pad)| f(key, pad);
        let mut changed = false;
        if self.line.is_none() && Instant::now() >= self.retry {
            self.line = Line::start(&self.api, &self.key);
            if self.line.is_some() {
                self.label = "連線中・停止";
            }
            self.retry = Instant::now() + RETRY;
        }
        let Some(line) = &mut self.line else {
            return Ok(false);
        };
        loop {
            match line.rx.try_recv() {
                Ok(Received::Ready) => line.ready = true,
                Ok(Received::Text(text, room)) => {
                    if room != line.room {
                        // 另一端已全離開，先清舊請求與未收完的批次，保留本機筆跡。
                        self.link.down();
                        line.room = room;
                        line.pending = None;
                    }
                    changed |= self.link.take(&text, &mut boards);
                }
                Ok(Received::Full) => {
                    self.disconnect()?;
                    self.label = "連線已滿・停止";
                    self.retry = Instant::now() + Duration::from_secs(30);
                    return Ok(changed);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.disconnect()?;
                    return Ok(changed);
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if !line.ready {
            return Ok(changed);
        }
        if self.link.others() == 0 {
            line.pending = None;
        }
        // beat 拿出一段就會前進。寫入端忙，下一拍先重試原段，不阻塞畫面。
        if let Some(text) = line.pending.take().or_else(|| self.link.beat(&mut boards)) {
            match line.tx.try_send((line.room, text)) {
                Ok(()) => {}
                Err(mpsc::TrySendError::Full((_, text))) => line.pending = Some(text),
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.disconnect()?;
                    return Ok(changed);
                }
            }
        }
        self.label = if self.link.others() == 0 {
            "等另一台・停止"
        } else if self.link.too_big(key) {
            "板子太大，暫停傳送・停止"
        } else {
            "同步中・停止"
        };
        Ok(changed)
    }

    fn disconnect(&mut self) -> Result<(), Revoked> {
        self.close_line()?;
        self.link.down();
        self.retry = Instant::now() + RETRY;
        self.label = "斷線重連中・停止";
        Ok(())
    }
}

/// 電腦版測試的假後端都用這個挑埠。打包用的受限帳號只連得到 CI_PORT_BASE 起的 50 個本機埠，
/// 連到別的會被擋，假後端就一直等（#1044）；平常沒有這個變數，隨機挑
/// 每次換下一個埠：放掉的埠馬上再用，上一題的 App 晚到的請求會打進這一題的假後端（#1044）
#[cfg(feature = "sample")]
pub fn test_listener() -> std::net::TcpListener {
    static NEXT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
    let bind = |p| std::net::TcpListener::bind(("127.0.0.1", p));
    let base = std::env::var("CI_PORT_BASE").ok();
    match base.and_then(|b| b.parse::<u16>().ok()) {
        Some(b) => (0..50)
            .find_map(|_| bind(b + NEXT.fetch_add(1, Ordering::Relaxed) % 50).ok())
            .unwrap(),
        None => bind(0).unwrap(),
    }
}

/// 桌面與 JNI 走相同的測試連線，先正常認證、通知沒有其他人，再由後端關線。
#[cfg(feature = "sample")]
pub fn closing_board(code: u16, teacher: bool) -> (String, std::thread::JoinHandle<()>) {
    let server = test_listener();
    let site = format!("http://{}", server.local_addr().unwrap());
    let task = std::thread::spawn(move || {
        let (tcp, _) = server.accept().unwrap();
        tcp.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut ws = tungstenite::accept(tcp).unwrap();
        let auth = ws.read().unwrap();
        let auth: serde_json::Value = serde_json::from_str(auth.to_text().unwrap()).unwrap();
        assert_eq!(auth["type"], "auth");
        if teacher {
            let id = <sha2::Sha256 as sha2::Digest>::digest(b"math");
            assert_eq!(auth["id"], format!("{id:x}"));
        } else {
            assert_eq!(auth["id"], "natasha");
        }
        ws.send(Message::text(r#"{"type":"auth_ok","conn":"a"}"#))
            .unwrap();
        ws.send(Message::text(r#"{"type":"peers","others":0}"#))
            .unwrap();
        ws.close(Some(tungstenite::protocol::CloseFrame {
            code: code.into(),
            reason: Default::default(),
        }))
        .unwrap();
    });
    (site, task)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Token;
    use common_pad::Tool;
    use std::net::TcpListener;
    use tungstenite::protocol::CloseFrame;

    #[test]
    fn empty_room_cancels_queued_snapshot() {
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = format!("http://{}", server.local_addr().unwrap());
        let api = Arc::new(Client::new(&addr, Some(Token("fixture".into()))).unwrap());
        let mut share = Sharing::new(api, "").unwrap();
        let mut pad = crate::picture::board("d");
        pad.down(10., 10., 0, 400., Tool::Pen);
        pad.up();
        let (tcp, _) = server.accept().unwrap();
        tcp.set_nodelay(true).unwrap();
        tcp.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut ws = tungstenite::accept(tcp).unwrap();
        assert!(ws.read().unwrap().is_text());
        let peers = |others| Message::text(json!({"type":"peers","others":others}).to_string());
        let hello = Message::text(r#"{"type":"board","from":"b","n":1,"op":"hello"}"#);
        ws.send(Message::text(r#"{"type":"auth_ok","conn":"a"}"#))
            .unwrap();
        let mut tick_until = |share: &mut Sharing, n| {
            let start = Instant::now();
            while share.link.others() != n {
                assert!(start.elapsed() < TIMEOUT);
                share.tick(&mut pad).unwrap();
                std::thread::sleep(Duration::from_millis(1));
            }
            share.tick(&mut pad).unwrap();
        };
        ws.send(peers(1)).unwrap();
        ws.send(hello).unwrap();
        tick_until(&mut share, 1);
        assert!(ws.read().unwrap().to_text().unwrap().contains("hello"));
        ws.send(peers(0)).unwrap();
        tick_until(&mut share, 0);
        ws.get_mut()
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        assert!(
            matches!(ws.read(),Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::TimedOut|ErrorKind::WouldBlock))
        );
        ws.send(peers(1)).unwrap();
        ws.send(Message::text(
            r#"{"type":"board","from":"c","n":1,"op":"hello"}"#,
        ))
        .unwrap();
        tick_until(&mut share, 1);
        assert!(ws.read().unwrap().to_text().unwrap().contains("hello"));
        share.tick(&mut pad).unwrap();
        assert!(ws.read().unwrap().to_text().unwrap().contains("snapshot"));
    }

    #[test]
    fn slow_writer_finishes_snapshot_in_order() {
        let (tx, outgoing) = mpsc::sync_channel(1);
        let (incoming, rx) = mpsc::sync_channel(32);
        let mut share = Sharing {
            key: "natasha".into(),
            api: Arc::new(Client::new(SITE, None).unwrap()),
            line: Some(Line {
                tx,
                room: 0,
                rx,
                ready: false,
                pending: None,
                state: Arc::new(AtomicU8::new(ACTIVE)),
            }),
            link: Link::default(),
            retry: Instant::now(),
            label: "連線中・停止",
        };
        let mut pad = crate::picture::board("d");
        for y in 0..4 {
            pad.down(10., (y * 40 + 10) as f64, 0, 400., Tool::Pen);
            for n in 1..3500 {
                assert!(pad.drag(
                    (n % 180 * 2 + 10) as f64,
                    (y * 40 + 10) as f64,
                    n * 16,
                    400.
                ));
            }
            pad.up();
        }
        incoming.send(Received::Ready).unwrap();
        for m in [
            r#"{"type":"auth_ok","conn":"a"}"#,
            r#"{"type":"peers","others":1}"#,
            r#"{"type":"board","from":"b","n":1,"op":"hello"}"#,
        ] {
            incoming.send(Received::Text(m.into(), 0)).unwrap();
        }
        share.tick(&mut pad).unwrap();
        assert!(outgoing.try_recv().unwrap().1.contains("hello"));
        let mut total = 0;
        for part in 1..=100 {
            for _ in 0..4 {
                share.tick(&mut pad).unwrap();
                assert!(share.line.is_some(), "暫滿時不能斷線");
            }
            let (_, msg) = outgoing.try_recv().unwrap();
            let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
            assert_eq!(v["op"], "snapshot");
            assert_eq!(v["part"], part);
            assert!(v["parts"].as_u64().unwrap() >= 3);
            for stroke in v["strokes"].as_array().unwrap() {
                total += stroke["pts"].as_array().unwrap().len();
            }
            if v["parts"] == part {
                break;
            }
        }
        assert_eq!(total, 14000);
        share.tick(&mut pad).unwrap();
        assert!(outgoing.try_recv().is_err());
        drop(outgoing);
        pad.clear();
        share.tick(&mut pad).unwrap();
        assert!(share.line.is_none());
    }

    #[test]
    fn logout_keeps_the_socket_without_sending_queued_ink() {
        for status in ["200 OK", "500 Internal Server Error"] {
            check_logout(status);
        }
    }

    fn check_logout(status: &str) {
        use std::io::{Read, Write};
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let api = Client::new(
            &format!("http://{}", listener.local_addr().unwrap()),
            Some(Token("fixture".into())),
        )
        .unwrap();
        let mut share = Sharing::new(Arc::new(api), "").unwrap();
        let (tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut ws = tungstenite::accept(tcp).unwrap();
        assert!(ws.read().unwrap().is_text());
        ws.send(Message::text(r#"{"type":"auth_ok","conn":"a"}"#))
            .unwrap();
        let mut pad = crate::picture::board("d");
        let start = Instant::now();
        while !share.line.as_ref().unwrap().ready {
            share.tick(&mut pad).unwrap();
            assert!(start.elapsed() < TIMEOUT);
            std::thread::sleep(Duration::from_millis(5));
        }
        let api = share.api.clone();
        let held = share.into_logout().unwrap();
        held.tx.try_send((held.room, "queued".into())).unwrap();
        let request = std::thread::spawn(move || {
            let _until_revoked = held;
            crate::sign_out(Some(&api), None, None)
        });
        let (mut http, _) = listener.accept().unwrap();
        http.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut request_bytes = Vec::new();
        while !request_bytes.ends_with(b"{}") {
            let mut buf = [0; 1024];
            let n = http.read(&mut buf).unwrap();
            assert!(n > 0 && request_bytes.len() < 8192);
            request_bytes.extend_from_slice(&buf[..n]);
        }
        assert!(request_bytes.starts_with(b"POST /api/v1/trend/link/logout "));
        ws.get_mut().set_read_timeout(Some(3 * BEAT)).unwrap();
        assert!(
            matches!(ws.read(), Err(tungstenite::Error::Io(e)) if matches!(e.kind(),ErrorKind::TimedOut|ErrorKind::WouldBlock))
        );
        write!(
            http,
            "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        assert_eq!(request.join().unwrap().is_ok(), status == "200 OK");
        ws.get_mut().set_read_timeout(Some(TIMEOUT)).unwrap();
        match ws.read() {
            Err(tungstenite::Error::Io(e)) => assert!(!matches!(
                e.kind(),
                ErrorKind::TimedOut | ErrorKind::WouldBlock
            )),
            Err(tungstenite::Error::Protocol(_) | tungstenite::Error::ConnectionClosed) => {}
            _ => panic!("撤銷請求結束後應關線"),
        }
    }

    #[test]
    fn only_the_site_and_local_fixture() {
        assert_eq!(
            endpoint(SITE).as_deref(),
            Some("wss://www.quarktech.org/ws/board")
        );
        for site in [
            "http://www.quarktech.org",
            "https://other",
            "http://127.0.0.1:1@other:1",
            "http://localhost:1/path",
        ] {
            assert_eq!(endpoint(site), None);
        }
        let anon = Arc::new(Client::new(SITE, None).unwrap());
        assert!(Sharing::new(anon, "").is_none());
        let cache = Client::new(SITE, Some(Token("test".into())))
            .unwrap()
            .last();
        assert!(Sharing::new(Arc::new(cache), "").is_none());
    }

    #[test]
    fn waiting_reconnect_snapshot_and_revocation() {
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let api = Client::new(
            &format!("http://{}", server.local_addr().unwrap()),
            Some(Token("fixture".into())),
        )
        .unwrap();
        let mut pad = crate::picture::board("d");
        pad.down(10., 10., 0, 400., Tool::Pen);
        pad.up();
        let mut share = Sharing::new(Arc::new(api), "").unwrap();
        let server = std::thread::spawn(move || {
            for round in 0..2 {
                let (tcp, _) = server.accept().unwrap();
                tcp.set_read_timeout(Some(TIMEOUT)).unwrap();
                let mut ws = tungstenite::accept(tcp).unwrap();
                let read = |ws: &mut tungstenite::WebSocket<TcpStream>| {
                    serde_json::from_str::<serde_json::Value>(ws.read().unwrap().to_text().unwrap())
                        .unwrap()
                };
                assert_eq!(
                    read(&mut ws),
                    json!({"type":"auth","token":"fixture","id":"natasha"})
                );
                ws.send(Message::text(r#"{"type":"auth_ok","conn":"a"}"#))
                    .unwrap();
                ws.send(Message::text(r#"{"type":"peers","others":0}"#))
                    .unwrap();
                ws.get_mut().set_read_timeout(Some(3 * BEAT)).unwrap();
                assert!(
                    matches!(ws.read(), Err(tungstenite::Error::Io(e)) if matches!(e.kind(),ErrorKind::TimedOut|ErrorKind::WouldBlock))
                );
                ws.get_mut().set_read_timeout(Some(TIMEOUT)).unwrap();
                ws.send(Message::text(r#"{"type":"peers","others":1}"#))
                    .unwrap();
                assert_eq!(read(&mut ws)["op"], "hello");
                ws.send(Message::text(
                    r#"{"type":"board","from":"b","n":1,"op":"hello"}"#,
                ))
                .unwrap();
                let board = read(&mut ws);
                assert_eq!(board["op"], "snapshot");
                assert_eq!(board["id"], "natasha");
                assert_eq!(board["strokes"].as_array().unwrap().len(), 1);
                if round == 1 {
                    ws.send(Message::text(r#"{"type":"board","from":"b","n":2,"op":"add","id":"natasha","strokes":[{"id":"b-1","at":0,"pts":[[0.5,0.5,0]]}]}"#)).unwrap();
                    ws.close(Some(CloseFrame {
                        code: 4401.into(),
                        reason: Default::default(),
                    }))
                    .unwrap();
                }
            }
        });
        let start = Instant::now();
        let mut retried = false;
        loop {
            if let Err(scope) = share.tick(&mut pad) {
                assert_eq!(scope, Revoked::Account);
                break;
            }
            assert!(start.elapsed() < 2 * TIMEOUT);
            if share.line.is_none() {
                assert!(!retried);
                retried = true;
                share.retry = Instant::now();
            }
            std::thread::sleep(BEAT);
        }
        server.join().unwrap();
        assert!(retried);
        assert_eq!(pad.save().matches("\"by\"").count(), 2);
    }
}
