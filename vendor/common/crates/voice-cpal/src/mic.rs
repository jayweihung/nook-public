//! 說話鍵錄音（按住說，或按一下、講完自己停）、一直聊的麥克風。錄音最長 60 秒，轉 16kHz 單聲道交給 `speech::wav`。
//! App 不在最前面時要不要停，由 App 看（測試用檔案當麥克風時見 [`fake_mic`]）

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::out::{self, DeviceId};
use crate::{input, lock};
use common_voice::ear::{Ear, Heard};
use common_voice::live::{Event, Hers, Live};
use common_voice::speech::{self, RECORD_MAX_S};

/// 開麥克風（[`input::open`]）；測試用檔案當麥克風時不開
fn input_stream(
    buf: Arc<Mutex<Vec<f32>>>,
    max: Arc<AtomicUsize>,
    lost: Arc<AtomicBool>,
) -> Result<(Option<input::Stream>, u32, usize), String> {
    if let Some(f) = fake_mic() {
        max.store(usize::MAX, Ordering::Relaxed);
        std::thread::spawn(move || play_file(f.as_ref(), Arc::downgrade(&buf)));
        return Ok((None, speech::LISTEN_RATE, 1));
    }
    let (stream, rate, ch) = input::open(buf, max, lost)?;
    Ok((Some(stream), rate, ch))
}

/// 測試用：debug build 帶 `VOICE_MIC=<檔>` 就不開麥克風，改聽這個檔（16kHz 單聲道 s16le）。
/// 讀完就刪，之後是安靜；再放一個就是再講一句
pub fn fake_mic() -> Option<std::ffi::OsString> {
    std::env::var_os("VOICE_MIC").filter(|_| cfg!(debug_assertions))
}

fn play_file(path: &std::path::Path, buf: std::sync::Weak<Mutex<Vec<f32>>>) {
    let (since, mut fed) = (Instant::now(), 0);
    let mut said = VecDeque::new();
    while let Some(b) = buf.upgrade() {
        if let (true, Ok(raw)) = (said.is_empty(), std::fs::read(path)) {
            let _ = std::fs::remove_file(path);
            said.extend((raw.as_chunks::<2>().0.iter()).map(|&b| i16::from_le_bytes(b)));
        }
        let to = (since.elapsed().as_secs_f64() * speech::LISTEN_RATE as f64) as usize;
        let new = (fed..to).map(|_| said.pop_front().unwrap_or(0) as f32 / 32768.0);
        lock(&b).extend(new);
        fed = to;
        drop(b);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 畫面畫到第幾次：[`Recorder::seen`] 用來知道說話鍵還在不在畫面上
static FRAME: AtomicU64 = AtomicU64::new(0);

/// 開始畫整個畫面時叫
pub fn frame() {
    FRAME.fetch_add(1, Ordering::Relaxed);
}

/// 比這快就放開的算按一下：接著聽，講完自己停
const TAP: Duration = Duration::from_millis(350);

/// 錄音中：`finish` 拿 16kHz 單聲道，丟掉就不送
pub struct Recorder {
    stop: mpsc::Sender<()>,
    done: mpsc::Receiver<Result<Vec<i16>, String>>,
    since: Instant,
    /// 只按了一下：講完自己停
    free: Arc<AtomicBool>,
    /// 該停了：講完、一直沒人講話、麥克風開不了
    over: Arc<AtomicBool>,
    /// 最近 0.1 秒麥克風的音量（RMS 0–1 的 f32 bits），給人物和聲波
    level: Arc<AtomicU32>,
    seen: AtomicU64,
}

impl Recorder {
    pub fn start() -> Recorder {
        let (stop, wait) = mpsc::channel::<()>();
        let (tx, done) = mpsc::channel();
        let (free, over): (Arc<AtomicBool>, Arc<AtomicBool>) = Default::default();
        let (tapped, end) = (free.clone(), over.clone());
        let level: Arc<AtomicU32> = Default::default();
        let loud = level.clone();
        std::thread::spawn(move || {
            let buf = Arc::new(Mutex::new(Vec::new()));
            let got = input_stream(buf.clone(), Arc::default(), Arc::default()).map(
                |(stream, rate, ch)| {
                    // 放開（或 60 秒到、不要了）才停；一邊聽講完了沒
                    let until = Instant::now() + Duration::from_secs(RECORD_MAX_S as u64);
                    let (mut ear, mut at) = (Ear::default(), 0);
                    while wait.recv_timeout(Duration::from_millis(100))
                        == Err(mpsc::RecvTimeoutError::Timeout)
                        && Instant::now() < until
                    {
                        let new = {
                            let b = lock(&buf);
                            let to = b.len() - b.len() % ch.max(1);
                            speech::to_listen(&b[std::mem::replace(&mut at, to)..to], rate, ch)
                        };
                        if !new.is_empty() {
                            loud.store(speech::rms(&new).to_bits(), Ordering::Relaxed);
                        }
                        if matches!(ear.hear(&new), Heard::Done | Heard::Nobody) {
                            end.store(true, Ordering::Relaxed);
                        }
                    }
                    drop(stream);
                    let b = std::mem::take(&mut *lock(&buf));
                    let mut s = speech::to_listen(&b, rate, ch);
                    if tapped.load(Ordering::Relaxed) {
                        let r = ear.span(s.len());
                        // 他自己再按一下送的：聲音小到沒算成開口，也整段送去聽寫
                        if !r.is_empty() || end.load(Ordering::Relaxed) {
                            s = s[r].to_vec();
                        }
                    }
                    s
                },
            );
            end.store(true, Ordering::Relaxed);
            let _ = tx.send(got);
        });
        Recorder {
            stop,
            done,
            since: Instant::now(),
            free,
            over,
            level,
            seen: AtomicU64::new(FRAME.load(Ordering::Relaxed)),
        }
    }

    /// 放開說話鍵：只按了一下就接著聽（回 true），不然該送了
    pub fn let_go(&self) -> bool {
        let tap = self.since.elapsed() < TAP;
        self.free.fetch_or(tap, Ordering::Relaxed) || tap
    }

    /// 按一下的那種，在等講完
    pub fn free(&self) -> bool {
        self.free.load(Ordering::Relaxed)
    }

    pub fn over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    /// 麥克風現在的音量（0–1）
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// 說話鍵畫出來了
    pub fn seen(&self) {
        self.seen
            .store(FRAME.load(Ordering::Relaxed), Ordering::Relaxed);
    }

    /// 最近一次畫的畫面上沒有說話鍵（換頁、收起來）：麥克風不能還開著
    pub fn hidden(&self) -> bool {
        self.seen.load(Ordering::Relaxed) < FRAME.load(Ordering::Relaxed)
    }

    /// 停錄、拿聲音（太短的當沒說）
    pub fn finish(self) -> Result<Vec<i16>, String> {
        let _ = self.stop.send(());
        let s = self
            .done
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "麥克風沒回應".to_string())??;
        // 不到 0.3 秒多半是誤按
        if s.len() < speech::LISTEN_RATE as usize * 3 / 10 {
            return Err("沒聽到聲音，再說一次".into());
        }
        Ok(s)
    }
}

/// 一直聊的麥克風那邊告訴畫面的
#[derive(Debug, PartialEq, Eq)]
pub enum Mic {
    Event(Event),
    /// 停了：為什麼
    Stopped(String),
}

/// 一直聊：麥克風開著，切句在 [`common_voice::live`]。丟掉就關麥克風，手上的聲音和還在聽寫的都不要。
/// 電腦這邊沒有回音消除，所以她在念的時候不聽
pub struct Talk {
    pub live: Arc<Live>,
    said: mpsc::Receiver<Mic>,
    /// 她在做什麼（[`Talk::hers`]）
    hers: Arc<AtomicUsize>,
    level: Arc<AtomicU32>,
    talking: Arc<AtomicBool>,
    seen: AtomicU64,
}

impl Talk {
    /// 不開麥克風的一份，和塞事情給它的那頭：App 的測試用（開真的會跳權限視窗、錄到旁邊的人）
    pub fn parts() -> (mpsc::Sender<Mic>, Talk) {
        let (tx, said) = mpsc::channel();
        let t = Talk {
            live: Arc::new(Live::new(false)),
            said,
            hers: Arc::default(),
            level: Arc::default(),
            talking: Arc::default(),
            seen: AtomicU64::new(FRAME.load(Ordering::Relaxed)),
        };
        (tx, t)
    }

    pub fn start() -> Talk {
        let (tx, t) = Talk::parts();
        let (live, hers) = (t.live.clone(), t.hers.clone());
        let (level, talking) = (t.level.clone(), t.talking.clone());
        std::thread::spawn(move || {
            let lost = Arc::new(AtomicBool::new(false));
            let buf = Arc::new(Mutex::new(Vec::new()));
            let (stream, rate, ch) = match input_stream(buf.clone(), Arc::default(), lost.clone()) {
                Ok(s) => s,
                Err(e) => {
                    let _ = tx.send(Mic::Stopped(e));
                    return;
                }
            };
            // 10 毫秒的整數倍才切：44100 也剛好換成 160 個，一段一段換不會走音
            let unit = (rate as usize / 100).max(1) * ch.max(1);
            let was = sound();
            let mut look = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(40));
                let new: Vec<f32> = {
                    let mut b = lock(&buf);
                    let to = b.len() - b.len() % unit;
                    b.drain(..to).collect()
                };
                let pcm = speech::to_listen(&new, rate, ch);
                let now = match hers.load(Ordering::Relaxed) {
                    2 => Hers::Speaking,
                    1 => Hers::Thinking,
                    _ => Hers::Quiet,
                };
                // 按了結束：不再聽
                let Some(h) = live.hear(&pcm, now) else { break };
                if !pcm.is_empty() {
                    level.store(speech::rms(&pcm).to_bits(), Ordering::Relaxed);
                }
                talking.store(h.talking, Ordering::Relaxed);
                if let Some(e) = h.event {
                    let _ = tx.send(Mic::Event(e));
                }
                let moved = look.elapsed() > Duration::from_secs(1) && {
                    look = Instant::now();
                    sound() != was
                };
                if moved || lost.load(Ordering::Relaxed) {
                    live.end();
                    let why = "麥克風、耳機或喇叭換了，先結束了，要接著聊再按一次";
                    let _ = tx.send(Mic::Stopped(why.into()));
                    break;
                }
            }
            drop(stream);
        });
        t
    }

    /// 她現在在做什麼：決定要不要聽
    pub fn hers(&self, now: Hers) {
        let n = match now {
            Hers::Quiet => 0,
            Hers::Thinking => 1,
            Hers::Speaking => 2,
        };
        self.hers.store(n, Ordering::Relaxed);
    }

    pub fn next(&self) -> Option<Mic> {
        self.said.try_recv().ok()
    }

    /// 他正在講、麥克風現在多大聲
    pub fn talking(&self) -> bool {
        self.talking.load(Ordering::Relaxed)
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// 聊天列畫出來了、最近一次畫的畫面上沒有它：同 [`Recorder::seen`]
    pub fn seen(&self) {
        (self.seen).store(FRAME.load(Ordering::Relaxed), Ordering::Relaxed);
    }

    pub fn hidden(&self) -> bool {
        self.seen.load(Ordering::Relaxed) < FRAME.load(Ordering::Relaxed)
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        self.live.end();
    }
}

/// 現在用的麥克風和喇叭是哪一個：耳機拔掉會換
fn sound() -> [Option<DeviceId>; 2] {
    match fake_mic() {
        Some(_) => [None, None],
        None => [input::now(), out::now()],
    }
}
