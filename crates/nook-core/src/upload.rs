//! 館藏的「上傳」（#1494）：他選一個 PDF 或 EPUB，看過名字再按上傳，送到網頁書庫原本那支
//! `POST /knowledge/upload`。桌面和 Android 共用：狀態、進度、每一句話都在這裡，畫面只畫、只定時看 [`Upload::look`]。
//! 選檔時只看檔名和大小；按了上傳才打開檔，邊讀邊送，不整份放進記憶體。檔名、路徑不寫進紀錄。

use std::fs::File;
use std::io::{self, Cursor, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use ureq::SendBody;

use crate::api::{check_detail, ApiError, Client};
use crate::cache::BookKind;

/// 一個檔最大（後端 MAX_UPLOAD_BYTES）
pub const MAX_BYTES: u64 = 100 * 1024 * 1024;
/// 書名最長幾個字（後端同一個數）
pub const NAME_MAX: usize = 200;
/// 進度多久看一次
pub const LOOK_MS: u64 = 250;
/// 按上傳之前要先講的
pub const WHO: &str = "放進書庫後，能登入網站的帳號、Natasha 和整理書的老師都讀得到。";
pub const ONE: &str = "一次傳一個檔";
pub const FOLDER: &str = "資料夾不能上傳，選裡面的 PDF 或 EPUB";
/// 金鑰是加這項權限之前連的
pub const RELINK: &str = "這台連結的時候還沒有上傳的權限。重新連結一次，再選一次檔就能傳";
const LOST: &str = "連線斷了，不確定有沒有傳到。再按一次「重送」，已經傳到的話不會多一本";
/// 一個字都還沒送出去就斷了
const NO_NET: &str = "連不上伺服器，還沒傳。檢查網路再按「重送」";
const CHANGED: &str = "這個檔剛剛改過，再選一次";
const NO_NAME: &str = "書名不能空白";

/// 送的時候這麼久一點都沒動，就當斷線
const STALL: Duration = Duration::from_secs(60);
/// 整個送完後，最多等後端多久
const ANSWER: Duration = Duration::from_secs(120);
/// 慢的網路傳 100 MB 要很久：有沒有在動看 [`STALL`]，這個只是最後的上限
const SEND: Duration = Duration::from_secs(3 * 3600);

/// 選到的一個檔：格式收、大小可以
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub kind: BookKind,
    pub size: u64,
    /// 先填好的書名：檔名去掉副檔名
    pub name: String,
}

impl Pick {
    /// `file`：檔名（給整條路徑也只看最後一段）。不收的回那一句原因
    pub fn new(file: &str, size: u64) -> Result<Self, String> {
        let file = file.rsplit(['/', '\\']).next().unwrap_or(file).trim();
        let (stem, ext) = file.rsplit_once('.').unwrap_or((file, ""));
        let kind = BookKind::from_ext(&ext.to_lowercase()).ok_or_else(|| {
            let what = if ext.is_empty() || stem.is_empty() {
                "這個檔看不出格式".to_owned()
            } else {
                format!("這個是 {} 檔", ext.to_uppercase())
            };
            format!("只能上傳 PDF 和 EPUB，{what}")
        })?;
        if size == 0 {
            return Err("這個檔是空的".into());
        }
        if size > MAX_BYTES {
            return Err(format!("這個檔 {}，一個最多 100 MB", size_words(size)));
        }
        Ok(Self {
            kind,
            size,
            name: stem.trim().chars().take(NAME_MAX).collect(),
        })
    }

    /// 「PDF · 3.2 MB」
    pub fn line(&self) -> String {
        format!(
            "{} · {}",
            self.kind.ext().to_uppercase(),
            size_words(self.size)
        )
    }
}

fn size_words(n: u64) -> String {
    let mb = n as f64 / (1024. * 1024.);
    if mb >= 1. {
        format!("{mb:.1} MB")
    } else {
        format!("{} KB", n.div_ceil(1024))
    }
}

/// 送到哪、要不要停；讀檔那條執行緒寫，畫面讀
#[derive(Default)]
struct Meter {
    sent: AtomicU64,
    stop: AtomicBool,
}

/// 檔案那一段：每讀一塊記一次；按了取消就在下一塊停
struct Tap<R> {
    from: R,
    meter: Arc<Meter>,
}

impl<R: Read> Read for Tap<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.meter.stop.load(Ordering::Relaxed) {
            return Err(io::Error::other("取消了"));
        }
        let n = self.from.read(buf)?;
        self.meter.sent.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

#[derive(Deserialize)]
struct Saved {
    id: i64,
}

/// 409：書庫已經有同一個檔
#[derive(Deserialize)]
struct Same {
    message: String,
    document_id: i64,
}

#[derive(Deserialize)]
struct Clash {
    detail: Same,
}

enum Got {
    New(i64),
    Same(i64, String),
}

impl Client {
    /// 空的先問一次：沒有權限的在這裡就擋下，不用等整個檔傳完才知道（後端先看金鑰，再看欄位）
    fn may_upload(&self) -> Result<(), ApiError> {
        let resp = self
            .agent()
            .post(self.url("/knowledge/upload"))
            .header("Authorization", self.bearer()?)
            .config()
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .send_empty()?;
        match resp.status().as_u16() {
            401 => Err(ApiError::Unauthorized),
            s @ (403 | 404) => Err(ApiError::Http(s)),
            _ => Ok(()), // 422：金鑰可以，只是沒帶檔
        }
    }

    fn upload_book(
        &self,
        pick: &Pick,
        name: &str,
        file: impl Read + 'static,
        meter: Arc<Meter>,
    ) -> Result<Got, ApiError> {
        // 分隔線不能出現在檔案裡：每次換一個隨機的
        let line = format!("nook-{}", uuid::Uuid::new_v4().simple());
        let (ext, mime) = (pick.kind.ext(), pick.kind.mime());
        // 他電腦上的檔名不用送：書名是 display_name，後端存檔另外取名
        let head = format!(
            "--{line}\r\nContent-Disposition: form-data; name=\"display_name\"\r\n\r\n{name}\r\n\
             --{line}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"book.{ext}\"\r\nContent-Type: {mime}\r\n\r\n"
        );
        let tail = format!("\r\n--{line}--\r\n");
        let len = head.len() as u64 + pick.size + tail.len() as u64;
        let body = Cursor::new(head.into_bytes())
            .chain(Tap { from: file, meter }.take(pick.size))
            .chain(Cursor::new(tail.into_bytes()));
        let mut resp = self
            .agent()
            .post(self.url("/knowledge/upload"))
            .header("Authorization", self.bearer()?)
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={line}"),
            )
            .header("Content-Length", len.to_string())
            .config()
            // 檔案只送我們自己的站，不跟轉址走
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_send_body(Some(SEND))
            .timeout_recv_response(Some(ANSWER))
            .build()
            .send(SendBody::from_owned_reader(body))?;
        if resp.status().as_u16() == 409 {
            let c: Clash = resp.body_mut().read_json()?;
            return Ok(Got::Same(c.detail.document_id, c.detail.message));
        }
        Ok(Got::New(
            check_detail(resp)?.body_mut().read_json::<Saved>()?.id,
        ))
    }
}

/// 畫面看到的樣子
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// 還沒按；`Some` 是上次按了之後要講的一句（取消了、書名空白）
    Ready(Option<String>),
    /// 送到百分之幾；100 是都送出去了，在等後端存好
    Going(u8),
    /// 在書庫了；`Some` 是後端說本來就有的那句
    Done(i64, Option<String>),
    Failed {
        why: String,
        /// 再按一次可能就成
        again: bool,
        /// 要重新連結才傳得了
        relink: bool,
    },
    /// 金鑰失效：畫面回登入
    SignedOut,
}

struct State {
    step: Step,
    /// 第幾次按：舊的那次回來不能蓋掉新的
    run: u64,
    meter: Arc<Meter>,
    /// 上次看到送了多少、什麼時候變的
    moved: (u64, Instant),
    /// 上一次斷在不知道有沒有傳到：這次說「已經有了」就是上次其實傳好了
    unsure: bool,
}

/// 選好的一個檔，從還沒按到傳完。放掉（關掉、登出、換帳號）就停
pub struct Upload {
    pub pick: Pick,
    state: Arc<Mutex<State>>,
}

impl Upload {
    pub fn new(pick: Pick) -> Self {
        Self {
            pick,
            state: Arc::new(Mutex::new(State {
                step: Step::Ready(None),
                run: 0,
                meter: Arc::default(),
                moved: (0, Instant::now()),
                unsure: false,
            })),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 他按了上傳（或重送）。`open` 在背景才叫：按之前不打開檔
    pub fn start(
        &self,
        api: Arc<Client>,
        name: &str,
        open: impl FnOnce() -> io::Result<File> + Send + 'static,
    ) {
        let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut s = self.state();
        if matches!(s.step, Step::Going(_) | Step::Done(..)) {
            return;
        }
        if name.is_empty() {
            s.step = Step::Ready(Some(NO_NAME.into()));
            return;
        }
        if name.chars().count() > NAME_MAX {
            s.step = Step::Ready(Some(format!("書名最長 {NAME_MAX} 個字")));
            return;
        }
        s.run += 1;
        s.meter = Arc::default();
        s.moved = (0, Instant::now());
        s.step = Step::Going(0);
        let (run, meter) = (s.run, s.meter.clone());
        drop(s);
        let (pick, state) = (self.pick.clone(), self.state.clone());
        thread::spawn(move || {
            let step = Self::send(&pick, &api, &name, open, meter);
            state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .finish(run, step);
        });
    }

    fn send(
        pick: &Pick,
        api: &Client,
        name: &str,
        open: impl FnOnce() -> io::Result<File>,
        meter: Arc<Meter>,
    ) -> Step {
        let fail = |why: String| Step::Failed {
            why,
            again: false,
            relink: false,
        };
        let lost = |meter: &Meter| Step::Failed {
            why: match meter.sent.load(Ordering::Relaxed) {
                0 => NO_NET.into(),
                _ => LOST.into(),
            },
            again: true,
            relink: false,
        };
        match api.may_upload() {
            Err(ApiError::Unauthorized) => return Step::SignedOut,
            Err(ApiError::Http(403)) => return no_key(),
            Err(ApiError::Network(_)) => return lost(&meter),
            Err(e) => return fail(e.to_string()),
            Ok(()) => {}
        }
        let file = match open() {
            Ok(f) => f,
            Err(e) => return fail(format!("打不開這個檔：{e}")),
        };
        // 選了之後又被改過：長度對不上，送出去的會是壞的
        if !file.metadata().is_ok_and(|m| m.len() == pick.size) {
            return fail(CHANGED.into());
        }
        match api.upload_book(pick, name, file, meter.clone()) {
            Ok(Got::New(id)) => Step::Done(id, None),
            Ok(Got::Same(id, words)) => Step::Done(id, Some(words)),
            Err(ApiError::Unauthorized) => Step::SignedOut,
            Err(ApiError::Http(403)) => no_key(),
            Err(ApiError::Refused(s, why)) => Step::Failed {
                why,
                again: s == 429,
                relink: false,
            },
            // 507：主機空間不夠；其他 5xx 多半是中間斷了，後端可能已經收好
            Err(ApiError::Http(507)) => fail("主機空間不夠，這次沒收".into()),
            Err(ApiError::Network(_)) | Err(ApiError::Http(500..)) => lost(&meter),
            Err(e) => fail(e.to_string()),
        }
    }

    /// 取消：都送出去之後就來不及了（畫面那時不給按）
    pub fn stop(&self) {
        let mut s = self.state();
        if matches!(s.step, Step::Going(_)) {
            s.meter.stop.store(true, Ordering::Relaxed);
            s.step = Step::Ready(Some("取消了，沒有傳上去".into()));
        }
    }

    /// 現在的樣子；太久沒動就在這裡當作斷線
    pub fn look(&self) -> Step {
        self.look_at(Instant::now())
    }

    fn look_at(&self, now: Instant) -> Step {
        let mut s = self.state();
        if let Step::Going(_) = s.step {
            let sent = s.meter.sent.load(Ordering::Relaxed);
            if sent != s.moved.0 {
                s.moved = (sent, now);
            }
            let all = sent >= self.pick.size;
            let wait = if all { ANSWER } else { STALL };
            if now.saturating_duration_since(s.moved.1) > wait {
                s.meter.stop.store(true, Ordering::Relaxed);
                s.unsure = true;
                s.step = Step::Failed {
                    why: LOST.into(),
                    again: true,
                    relink: false,
                };
            } else {
                // 還沒全部送完不寫 100
                let pct = (sent * 100 / self.pick.size).min(if all { 100 } else { 99 });
                s.step = Step::Going(pct as u8);
            }
        }
        s.step.clone()
    }

    pub fn busy(&self) -> bool {
        matches!(self.look(), Step::Going(_))
    }
}

impl State {
    fn finish(&mut self, run: u64, step: Step) {
        let done = matches!(step, Step::Done(..));
        // 取消或當作斷線之後才回來的：真的進了書庫就要講，其他的不管
        let old = self.run != run || !matches!(self.step, Step::Going(_));
        if old && (!done || matches!(self.step, Step::Done(..))) {
            return;
        }
        self.step = match step {
            Step::Done(id, Some(_)) if self.unsure => Step::Done(id, None),
            other => other,
        };
        self.unsure |= matches!(&self.step, Step::Failed { why, .. } if why == LOST);
    }
}

fn no_key() -> Step {
    Step::Failed {
        why: RELINK.into(),
        again: false,
        relink: true,
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        self.state().meter.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};
    use std::io::Write;

    const JSON: &str = "Content-Type: application/json\r\n";

    fn ok() -> Vec<u8> {
        reply("422 Unprocessable Entity", JSON, b"{}")
    }

    /// 一個真的檔，內容 `n` 個位元組
    fn file(n: usize) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("nook-up-{}.pdf", uuid::Uuid::new_v4()));
        let mut f = File::create(&p).unwrap();
        f.write_all(b"%PDF-").unwrap();
        f.write_all(&vec![b'x'; n - 5]).unwrap();
        p
    }

    fn up(n: usize) -> (Upload, std::path::PathBuf) {
        let u = Upload::new(Pick::new("/a/b/訊號 與系統.PDF", n as u64).unwrap());
        (u, file(n))
    }

    fn wait(u: &Upload) -> Step {
        for _ in 0..500 {
            match u.look() {
                Step::Going(_) => thread::sleep(Duration::from_millis(10)),
                s => return s,
            }
        }
        panic!("一直沒完")
    }

    fn go(u: &Upload, p: &std::path::Path, base: &str, name: &str) -> Step {
        let p = p.to_owned();
        u.start(Arc::new(client(base)), name, move || File::open(p));
        wait(u)
    }

    #[test]
    fn 選檔_只收pdf和epub_大小() {
        let p = Pick::new("C:\\書\\訊號.v2.PDF", 3 * 1024 * 1024).unwrap();
        assert_eq!(
            (&*p.name, p.kind, &*p.line()),
            ("訊號.v2", BookKind::Pdf, "PDF · 3.0 MB")
        );
        assert_eq!(Pick::new("a.epub", 10).unwrap().line(), "EPUB · 1 KB");
        let no = |f, n| Pick::new(f, n).unwrap_err();
        assert_eq!(no("a.docx", 9), "只能上傳 PDF 和 EPUB，這個是 DOCX 檔");
        assert_eq!(no("README", 9), "只能上傳 PDF 和 EPUB，這個檔看不出格式");
        assert_eq!(no(".pdf", 0), "這個檔是空的");
        assert_eq!(no("a.pdf", 0), "這個檔是空的");
        assert_eq!(
            no("a.pdf", MAX_BYTES + 1),
            "這個檔 100.0 MB，一個最多 100 MB"
        );
        assert!(Pick::new("a.pdf", MAX_BYTES).is_ok());
    }

    #[test]
    fn 送出去的是書名和整個檔_不帶他的檔名() {
        let (u, p) = up(200_000);
        let (base, h) = serve_many(vec![ok(), reply("200 OK", JSON, br#"{"id":77}"#)]);
        assert_eq!(go(&u, &p, &base, "  訊號  與系統 "), Step::Done(77, None));
        let got = h.join().unwrap();
        assert!(
            got[0].starts_with("post /knowledge/upload") && got[0].contains("content-length: 0")
        );
        let b = &got[1];
        assert!(
            b.starts_with("post /knowledge/upload") && b.contains("authorization: bearer tok-123")
        );
        assert!(b.contains("name=\"display_name\"\r\n\r\n訊號 與系統\r\n"));
        assert!(b.contains(
            "name=\"file\"; filename=\"book.pdf\"\r\nContent-Type: application/pdf\r\n\r\n%PDF-xxx"
        ));
        assert_eq!(
            b.matches('x').count() - b.matches("xt").count(),
            199_995 + b[..400].matches('x').count() - b.matches("xt").count()
        );
        assert!(b.trim_end().ends_with("--"));
        assert!(!b.contains("nook-up-") && !b.to_lowercase().contains("transfer-encoding"));
    }

    #[test]
    fn 沒權限的不讀檔_帶去重新連結() {
        let (u, _p) = up(10);
        let (base, h) = serve_many(vec![reply("403 Forbidden", JSON, b"{}")]);
        u.start(Arc::new(client(&base)), "甲", || panic!("不該打開檔"));
        assert_eq!(wait(&u), no_key());
        h.join().unwrap();
        let (base, _h) = serve_many(vec![reply("401 Unauthorized", JSON, b"{}")]);
        u.start(Arc::new(client(&base)), "甲", || panic!("不該打開檔"));
        assert_eq!(wait(&u), Step::SignedOut);
    }

    /// 金鑰和書只給我們自己的網站：叫 App 轉去別台，別台連一條連線都收不到
    #[test]
    fn 不跟著轉到別台() {
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        other.set_nonblocking(true).unwrap();
        let to = format!("Location: http://{}/x\r\n", other.local_addr().unwrap());
        for code in ["302 Found", "307 Temporary Redirect"] {
            let away = || reply(code, &to, b"");
            // 先問的那次、真的送書的那次
            for resps in [vec![away()], vec![ok(), away()]] {
                let (u, p) = up(10);
                let (base, _h) = serve_many(resps);
                assert!(matches!(go(&u, &p, &base, "甲"), Step::Failed { .. }));
                assert!(other.accept().is_err(), "{code}：連到別台了");
            }
        }
    }

    #[test]
    fn 後端的原因照原話_本來就有的給那一本() {
        let (u, p) = up(10);
        let why = r#"{"detail":"內容不是 PDF"}"#;
        let same =
            r#"{"detail":{"message":"書庫已經有這一本：訊號","document_id":5,"in_shelf":true}}"#;
        let (base, _h) = serve_many(vec![
            ok(),
            reply("400 Bad Request", JSON, why.as_bytes()),
            ok(),
            reply(
                "429 Too Many Requests",
                JSON,
                r#"{"detail":"太快了"}"#.as_bytes(),
            ),
            ok(),
            reply("409 Conflict", JSON, same.as_bytes()),
        ]);
        let fail = |why: &str, again| Step::Failed {
            why: why.into(),
            again,
            relink: false,
        };
        assert_eq!(go(&u, &p, &base, "甲"), fail("內容不是 PDF", false));
        assert_eq!(go(&u, &p, &base, "甲"), fail("太快了", true));
        assert_eq!(
            go(&u, &p, &base, "甲"),
            Step::Done(5, Some("書庫已經有這一本：訊號".into()))
        );
    }

    #[test]
    fn 斷線重送_已經有了就是上次傳好了() {
        let (u, p) = up(10);
        let same = r#"{"detail":{"message":"已經有","document_id":5}}"#;
        // 第二個請求收完整個檔後不回就斷
        let (base, _h) = serve_many(vec![
            ok(),
            vec![],
            ok(),
            reply("409 Conflict", JSON, same.as_bytes()),
        ]);
        let lost = Step::Failed {
            why: LOST.into(),
            again: true,
            relink: false,
        };
        assert_eq!(go(&u, &p, &base, "甲"), lost);
        assert_eq!(go(&u, &p, &base, "甲"), Step::Done(5, None));
        // 連都連不上：明講還沒傳
        let (u, p) = up(10);
        let lost = Step::Failed {
            why: NO_NET.into(),
            again: true,
            relink: false,
        };
        assert_eq!(go(&u, &p, "http://127.0.0.1:9", "甲"), lost);
    }

    #[test]
    fn 書名空白_太長_檔改過_都不送() {
        let (u, p) = up(10);
        let c = || Arc::new(client("http://127.0.0.1:9"));
        u.start(c(), " \n ", || panic!("不該打開檔"));
        assert_eq!(u.look(), Step::Ready(Some(NO_NAME.into())));
        u.start(c(), &"字".repeat(201), || panic!("不該打開檔"));
        assert_eq!(u.look(), Step::Ready(Some("書名最長 200 個字".into())));
        std::fs::write(&p, b"%PDF-longer than before").unwrap();
        let (base, _h) = serve_many(vec![ok()]);
        let why = CHANGED.to_owned();
        assert_eq!(
            go(&u, &p, &base, "甲"),
            Step::Failed {
                why,
                again: false,
                relink: false
            }
        );
    }

    #[test]
    fn 取消和停住不動() {
        let (u, _) = up(1000);
        {
            let mut s = u.state();
            s.step = Step::Going(0);
            s.run = 1;
            s.meter.sent.store(500, Ordering::Relaxed);
        }
        let t = Instant::now();
        assert_eq!(u.look_at(t), Step::Going(50));
        assert_eq!(u.look_at(t + STALL), Step::Going(50));
        u.stop();
        assert!(u.state().meter.stop.load(Ordering::Relaxed));
        assert!(matches!(u.look(), Step::Ready(Some(_))));
        // 取消後那條才斷：不蓋掉；真的進了書庫就要講
        u.state().finish(1, no_key());
        assert!(matches!(u.look(), Step::Ready(Some(_))));
        u.state().finish(1, Step::Done(9, None));
        assert_eq!(u.look(), Step::Done(9, None));

        let (u, _) = up(1000);
        u.state().step = Step::Going(0);
        u.state().meter.sent.store(999, Ordering::Relaxed);
        assert_eq!(u.look_at(t), Step::Going(99));
        let late = u.look_at(t + STALL + Duration::from_secs(1));
        assert!(matches!(late, Step::Failed { again: true, .. }), "{late:?}");
        // 放掉就停：讀檔那邊下一塊就斷
        let m = u.state().meter.clone();
        m.stop.store(false, Ordering::Relaxed);
        drop(u);
        assert!(m.stop.load(Ordering::Relaxed));
        let mut t = Tap {
            from: &b"abc"[..],
            meter: m,
        };
        assert!(t.read(&mut [0; 3]).is_err());
    }
}
