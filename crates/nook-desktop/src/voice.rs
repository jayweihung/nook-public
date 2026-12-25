//! 說話鍵錄音（按住說，或按一下、講完自己停）、一直聊的麥克風、念稿播放（cpal：Mac CoreAudio、Windows WASAPI）。音訊串流不能跨執行緒，各自一條執行緒擁有它。
//! 錄音最長 60 秒，轉 16kHz 單聲道交給 `nook_core::natasha::wav`；念稿一句一句拿 audio/L16，邊收邊播，
//! 播放中的音量（RMS）給人物的嘴。

use std::collections::VecDeque;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream};
use nook_core::api::{ApiError, Client};
use nook_core::chat::{Event, Hers, Live};
use nook_core::ear::{Ear, Heard};
use nook_core::natasha::{self, RECORD_MAX_S};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 開輸入或輸出串流：裝置的預設格式只收 f32 和 i16，cb 一律拿 f32
fn input_stream(
    buf: Arc<Mutex<Vec<f32>>>,
    max: Arc<AtomicUsize>,
    lost: Arc<AtomicBool>,
) -> Result<(Option<Stream>, u32, usize), String> {
    if let Some(f) = fake_mic() {
        max.store(usize::MAX, Ordering::Relaxed);
        std::thread::spawn(move || play_file(f.as_ref(), Arc::downgrade(&buf)));
        return Ok((None, natasha::LISTEN_RATE, 1));
    }
    let dev = cpal::default_host()
        .default_input_device()
        .ok_or("找不到麥克風")?;
    let cfg = dev
        .default_input_config()
        .map_err(|e| format!("麥克風開不了：{e}"))?;
    let (rate, ch) = (cfg.sample_rate(), cfg.channels() as usize);
    max.store(rate as usize * ch * RECORD_MAX_S, Ordering::Relaxed);
    let push = move |b: &mut Vec<f32>, it: &mut dyn Iterator<Item = f32>| {
        let room = max.load(Ordering::Relaxed).saturating_sub(b.len());
        b.extend(it.take(room));
    };
    let err = move |e: cpal::Error| {
        eprintln!("nook: 錄音：{e}");
        // 一時來不及收、排不到優先的，聲音還會繼續來；其他的當裝置不見了
        if !matches!(
            e.kind(),
            cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied
        ) {
            lost.store(true, Ordering::Relaxed);
        }
    };
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => dev.build_input_stream(
            cfg.config(),
            move |d: &[f32], _: &_| push(&mut lock(&buf), &mut d.iter().copied()),
            err,
            None,
        ),
        SampleFormat::I16 => dev.build_input_stream(
            cfg.config(),
            move |d: &[i16], _: &_| {
                push(&mut lock(&buf), &mut d.iter().map(|&s| s as f32 / 32768.0))
            },
            err,
            None,
        ),
        f => return Err(format!("麥克風的格式 {f} 不支援")),
    }
    .map_err(|e| format!("麥克風開不了：{e}"))?;
    stream.play().map_err(|e| format!("麥克風開不了：{e}"))?;
    Ok((Some(stream), rate, ch))
}

/// 測試用：debug build 帶 `NOOK_MIC=<檔>` 就不開麥克風，改聽這個檔（16kHz 單聲道 s16le）。
/// 讀完就刪，之後是安靜；再放一個就是再講一句
fn fake_mic() -> Option<std::ffi::OsString> {
    std::env::var_os("NOOK_MIC").filter(|_| cfg!(debug_assertions))
}

/// Nook 不在最前面：不聽。測試的視窗不搶到前面，用檔案當麥克風時不管這條
pub fn away(cx: &gpui_kit::App) -> bool {
    cx.active_window().is_none() && fake_mic().is_none()
}

fn play_file(path: &std::path::Path, buf: std::sync::Weak<Mutex<Vec<f32>>>) {
    let (since, mut fed) = (Instant::now(), 0);
    let mut said = VecDeque::new();
    while let Some(b) = buf.upgrade() {
        if let (true, Ok(raw)) = (said.is_empty(), std::fs::read(path)) {
            let _ = std::fs::remove_file(path);
            said.extend((raw.as_chunks::<2>().0.iter()).map(|&b| i16::from_le_bytes(b)));
        }
        let to = (since.elapsed().as_secs_f64() * natasha::LISTEN_RATE as f64) as usize;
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
                            natasha::to_listen(&b[std::mem::replace(&mut at, to)..to], rate, ch)
                        };
                        if !new.is_empty() {
                            loud.store(natasha::rms(&new).to_bits(), Ordering::Relaxed);
                        }
                        if matches!(ear.hear(&new), Heard::Done | Heard::Nobody) {
                            end.store(true, Ordering::Relaxed);
                        }
                    }
                    drop(stream);
                    let b = std::mem::take(&mut *lock(&buf));
                    let mut s = natasha::to_listen(&b, rate, ch);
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
        if s.len() < natasha::LISTEN_RATE as usize * 3 / 10 {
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

/// 一直聊：麥克風開著，切句在 [`nook_core::chat`]。丟掉就關麥克風，手上的聲音和還在聽寫的都不要。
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
    pub fn start() -> Talk {
        let (tx, said) = mpsc::channel();
        let t = Talk {
            live: Arc::new(Live::new(false)),
            said,
            hers: Arc::default(),
            level: Arc::default(),
            talking: Arc::default(),
            seen: AtomicU64::new(FRAME.load(Ordering::Relaxed)),
        };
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
                let pcm = natasha::to_listen(&new, rate, ch);
                let now = match hers.load(Ordering::Relaxed) {
                    2 => Hers::Speaking,
                    1 => Hers::Thinking,
                    _ => Hers::Quiet,
                };
                // 按了結束：不再聽
                let Some(h) = live.hear(&pcm, now) else { break };
                if !pcm.is_empty() {
                    level.store(natasha::rms(&pcm).to_bits(), Ordering::Relaxed);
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
fn sound() -> [Option<cpal::DeviceId>; 2] {
    if fake_mic().is_some() {
        return [None, None];
    }
    let h = cpal::default_host();
    [h.default_input_device(), h.default_output_device()].map(|d| d?.id().ok())
}

/// 線性內插換取樣率，一段一段接（上一段最後一個樣本留著接下一段）
struct Resample {
    step: f64,
    pos: f64,
    last: f32,
}

impl Resample {
    fn new(from: u32, to: u32) -> Resample {
        Resample {
            step: from as f64 / to as f64,
            pos: 1.0,
            last: 0.0,
        }
    }

    fn run(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let n = input.len();
        // 位置 0 是上一段的最後一個，1..=n 是這一段
        let at = |i: usize| if i == 0 { self.last } else { input[i - 1] };
        while self.pos < n as f64 {
            let i = self.pos as usize;
            let f = (self.pos - i as f64) as f32;
            let (a, b) = (at(i), at(i + 1));
            out.push(a + (b - a) * f);
            self.pos += self.step;
        }
        self.pos -= n as f64;
        if let Some(&l) = input.last() {
            self.last = l;
        }
    }
}

/// 存幾句念過的聲音（輸出取樣率的 f32，5 秒一句約 1MB）
const SAID_MAX: usize = 6;
/// 一句超過這麼多秒就不存
const SAID_SECS: usize = 60;
/// (哪位老師, 那一句) → 聲音
type Said = VecDeque<((Option<String>, String), Vec<f32>)>;

/// 等著播的聲音，一段一段記是哪一句（tag，0＝沒標）：畫面要知道正在念哪句（#775）
#[derive(Default)]
struct Play {
    parts: VecDeque<(u64, VecDeque<f32>)>,
    /// 暫停：喇叭放靜音、不往下拿，後面的照樣收進來
    paused: bool,
    /// 上次停掉之後放出去幾個樣本、喇叭的取樣率：聲波圖要知道播到哪
    played: usize,
    rate: u32,
}

impl Play {
    /// 排著的都不要（喇叭還是同一個，取樣率留著）
    fn clear(&mut self) {
        *self = Play {
            rate: self.rate,
            ..Play::default()
        };
    }

    fn push(&mut self, tag: u64, s: &[f32]) {
        match self.parts.back_mut() {
            Some((t, b)) if *t == tag => b.extend(s.iter().copied()),
            _ => self.parts.push_back((tag, s.iter().copied().collect())),
        }
    }

    fn pop(&mut self) -> Option<f32> {
        if self.paused {
            return None;
        }
        loop {
            let (_, b) = self.parts.front_mut()?;
            if let Some(s) = b.pop_front() {
                self.played += 1;
                return Some(s);
            }
            self.parts.pop_front();
        }
    }

    fn is_empty(&self) -> bool {
        self.parts.iter().all(|p| p.1.is_empty())
    }

    /// 正在播（暫停時是停在）哪一句
    fn now(&self) -> Option<u64> {
        self.parts.iter().find(|p| !p.1.is_empty()).map(|p| p.0)
    }
}

enum Cmd {
    /// 第幾輪、哪位老師的聲音（None＝Natasha）、那一句、標記
    Say(u64, Option<String>, String, u64),
    /// 已經解好的單聲道 s16（Wiki 朗讀，nook_core::audio）
    Pcm(u64, u32, Vec<u8>),
}

/// 念稿：`say` 排一句，`stop` 全部停（插話）。`level` 是正在播的音量
pub struct Speaker {
    tx: mpsc::Sender<Cmd>,
    /// 每 stop 一次加一，舊的句子不念
    round: Arc<AtomicU64>,
    queue: Arc<Mutex<Play>>,
    level: Arc<AtomicU32>,
    /// 排著還沒拿完的句數
    waiting: Arc<AtomicUsize>,
    /// 念不出來的原因（503 這類），畫面拿走就清；裡面是 None 表示 401（要走登入過期）
    error: Arc<Mutex<Option<Option<String>>>>,
}

impl Speaker {
    pub fn new(api: Arc<Client>) -> Speaker {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let s = Speaker {
            tx,
            round: Arc::default(),
            queue: Arc::default(),
            level: Arc::default(),
            waiting: Arc::default(),
            error: Arc::default(),
        };
        let (round, queue, level, waiting, error) = (
            s.round.clone(),
            s.queue.clone(),
            s.level.clone(),
            s.waiting.clone(),
            s.error.clone(),
        );
        std::thread::spawn(move || {
            let mut out: Option<(Option<Stream>, u32)> = None;
            // 最近念過的幾句（已換成輸出取樣率）：暫停後繼續、重聽這句不用再叫一次念稿
            let mut said = Said::new();
            // 讀停掉那句時先拿出來看的下一個命令
            let mut next: Option<Cmd> = None;
            while let Some(cmd) = next.take().or_else(|| rx.recv().ok()) {
                let r = match &cmd {
                    Cmd::Say(r, _, _, _) | Cmd::Pcm(r, _, _) => *r,
                };
                let tag = match &cmd {
                    Cmd::Say(_, _, _, tag) => *tag,
                    Cmd::Pcm(..) => 0,
                };
                let res = (|| {
                    if r != round.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                    if out.is_none() {
                        out = Some(output_stream(queue.clone(), level.clone()).map_err(Some)?);
                    }
                    let rate_out = out.as_ref().map_or(48_000, |o| o.1);
                    lock(&queue).rate = rate_out;
                    let key = match &cmd {
                        Cmd::Say(_, who, text, _) => Some((who.clone(), text.clone())),
                        Cmd::Pcm(..) => None,
                    };
                    if let Some(hit) = key.as_ref().and_then(|k| said.iter().find(|(x, _)| x == k))
                    {
                        lock(&queue).push(tag, &hit.1);
                        return Ok(());
                    }
                    let (rate, mut body): (u32, Box<dyn Read + Send>) = match cmd {
                        Cmd::Say(_, who, text, _) => {
                            api.tts_as(who.as_deref(), &text).map_err(|e| match e {
                                ApiError::Http(503) => Some("現在念不出來，看字就好".to_string()),
                                ApiError::Refused(503, _) => {
                                    Some("這位老師還沒有聲音，看字就好".to_string())
                                }
                                ApiError::Http(404 | 422) => {
                                    Some("這位老師還沒有聲音，看字就好".to_string())
                                }
                                ApiError::Http(429) => Some("念太多句了，等一分鐘".to_string()),
                                ApiError::Unauthorized => None,
                                e => Some(format!("念不出來：{e}")),
                            })?
                        }
                        Cmd::Pcm(_, rate, pcm) => (rate, Box::new(std::io::Cursor::new(pcm))),
                    };
                    let mut rs = Resample::new(rate, rate_out);
                    let mut raw = [0u8; 8192];
                    let mut odd: Option<u8> = None;
                    let mut pcm = Vec::new();
                    let mut buf = Vec::new();
                    // 存起來的聲音；超過 SAID_SECS 秒就不存
                    let mut all = Some(Vec::new());
                    loop {
                        let n = body
                            .read(&mut raw)
                            .map_err(|e| Some(format!("念稿斷了：{e}")))?;
                        let live = r == round.load(Ordering::SeqCst);
                        if n == 0 {
                            if let (Some(k), Some(all)) = (key, all) {
                                if said.len() >= SAID_MAX {
                                    said.pop_front();
                                }
                                said.push_back((k, all));
                            }
                            return Ok(());
                        }
                        // 被停掉的：還沒有下一個命令（暫停中）或下一個是同一句（繼續），就收完存起來給它播，
                        // 後端反正在算；換了別句、Wiki 的聲音、太長存不了，就丟掉
                        if !live {
                            if next.is_none() {
                                next = rx.try_recv().ok();
                            }
                            let same = match (&next, &key) {
                                (None, Some(_)) => true,
                                (Some(Cmd::Say(_, w, t, _)), Some((kw, kt))) => w == kw && t == kt,
                                _ => false,
                            };
                            if !same || all.is_none() {
                                return Ok(());
                            }
                        }
                        let mut bytes: Vec<u8> = odd.take().into_iter().collect();
                        bytes.extend_from_slice(&raw[..n]);
                        if bytes.len() % 2 == 1 {
                            odd = bytes.pop();
                        }
                        pcm.clear();
                        pcm.extend(
                            bytes
                                .as_chunks::<2>()
                                .0
                                .iter()
                                .map(|&b| i16::from_le_bytes(b) as f32 / 32768.0),
                        );
                        buf.clear();
                        rs.run(&pcm, &mut buf);
                        if all
                            .as_ref()
                            .is_some_and(|a| a.len() + buf.len() > SAID_SECS * rate_out as usize)
                        {
                            all = None;
                        }
                        if let Some(a) = all.as_mut() {
                            a.extend_from_slice(&buf);
                        }
                        if live {
                            lock(&queue).push(tag, &buf);
                        }
                    }
                })();
                waiting.fetch_sub(1, Ordering::SeqCst);
                // 已經停掉的那句出錯不算：不然它會把接著排的句子（暫停後繼續）一起取消
                if let (Err(e), true) = (res, r == round.load(Ordering::SeqCst)) {
                    *lock(&error) = Some(e);
                    // 一句念不出來，後面的也不念了（多半 GPU 掛了），字照常看
                    round.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        s
    }

    /// 用老師的聲音念一句；tag 同 [`Speaker::say_tag`]，0 是不標
    pub fn say_as(&self, tutor: String, text: String, tag: u64) {
        self.say_tagged(Some(tutor), text, tag);
    }

    /// 念一句並標上 tag（1 起），`now` 回正在播的是哪個 tag
    pub fn say_tag(&self, tag: u64, text: String) {
        self.say_tagged(None, text, tag);
    }

    fn say_tagged(&self, tutor: Option<String>, text: String, tag: u64) {
        // 上課的一句可能超過念稿上限：切開排著念
        for part in nook_core::natasha::chunks(&text) {
            self.waiting.fetch_add(1, Ordering::SeqCst);
            let cmd = Cmd::Say(self.round.load(Ordering::SeqCst), tutor.clone(), part, tag);
            if self.tx.send(cmd).is_err() {
                self.waiting.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }

    /// 播一段解好的聲音（單聲道 s16le 位元組）；跟念稿排同一條
    pub fn play(&self, rate: u32, pcm: Vec<u8>) {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        if self
            .tx
            .send(Cmd::Pcm(self.round.load(Ordering::SeqCst), rate, pcm))
            .is_err()
        {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// 插話、登出：排著的不念，正在播的馬上停
    pub fn stop(&self) {
        self.round.fetch_add(1, Ordering::SeqCst);
        lock(&self.queue).clear();
        self.level.store(0, Ordering::Relaxed);
    }

    /// 暫停／繼續：停在這句的這個位置，繼續從同一處接著播
    pub fn pause(&self, on: bool) {
        lock(&self.queue).paused = on;
        if on {
            self.level.store(0, Ordering::Relaxed);
        }
    }

    pub fn paused(&self) -> bool {
        lock(&self.queue).paused
    }

    /// 正在播（或暫停停在）哪個 tag；還在等聲音、播完了是 None
    pub fn now(&self) -> Option<u64> {
        lock(&self.queue).now()
    }

    /// 上次 [`Speaker::stop`] 之後放了幾秒
    pub fn played(&self) -> f32 {
        let q = lock(&self.queue);
        q.played as f32 / q.rate.max(1) as f32
    }

    /// 還有要念的（排著、正在拿、正在播）
    pub fn speaking(&self) -> bool {
        self.waiting.load(Ordering::SeqCst) > 0 || !lock(&self.queue).is_empty()
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    pub fn take_error(&self) -> Option<Option<String>> {
        lock(&self.error).take()
    }
}

/// 喇叭：從 queue 拿單聲道 f32，每個聲道放一樣的；這一段的 RMS 放進 level
fn output_stream(
    queue: Arc<Mutex<Play>>,
    level: Arc<AtomicU32>,
) -> Result<(Option<Stream>, u32), String> {
    // 測試用：debug build 帶 NOOK_SILENT，沒有音效裝置的機器也照樣拿念稿，照時間把聲音丟掉
    #[cfg(debug_assertions)]
    if std::env::var_os("NOOK_SILENT").is_some() {
        let queue = Arc::downgrade(&queue);
        std::thread::spawn(move || {
            while let Some(q) = queue.upgrade() {
                {
                    let mut q = lock(&q);
                    for _ in 0..960 {
                        q.pop();
                    }
                }
                drop(q);
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        return Ok((None, 48_000));
    }
    let dev = cpal::default_host()
        .default_output_device()
        .ok_or("找不到喇叭")?;
    let cfg = dev
        .default_output_config()
        .map_err(|e| format!("喇叭開不了：{e}"))?;
    let (rate, ch) = (cfg.sample_rate(), cfg.channels().max(1) as usize);
    let fill = move |n: usize, put: &mut dyn FnMut(usize, f32)| {
        let mut q = lock(&queue);
        let (mut sum, mut got) = (0f32, 0usize);
        for f in 0..n / ch {
            let s = match q.pop() {
                Some(s) => {
                    sum += s * s;
                    got += 1;
                    s
                }
                None => 0.0,
            };
            for c in 0..ch {
                put(f * ch + c, s);
            }
        }
        let rms = if got == 0 {
            0.0
        } else {
            (sum / got as f32).sqrt()
        };
        level.store(rms.to_bits(), Ordering::Relaxed);
    };
    let err = |e| eprintln!("nook: 念稿播放：{e}");
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => dev.build_output_stream(
            cfg.config(),
            move |d: &mut [f32], _: &_| {
                let n = d.len();
                fill(n, &mut |i, s| d[i] = s)
            },
            err,
            None,
        ),
        SampleFormat::I16 => dev.build_output_stream(
            cfg.config(),
            move |d: &mut [i16], _: &_| {
                let n = d.len();
                fill(n, &mut |i, s| d[i] = (s.clamp(-1.0, 1.0) * 32767.0) as i16)
            },
            err,
            None,
        ),
        f => return Err(format!("喇叭的格式 {f} 不支援")),
    }
    .map_err(|e| format!("喇叭開不了：{e}"))?;
    stream.play().map_err(|e| format!("喇叭開不了：{e}"))?;
    Ok((Some(stream), rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 分段換取樣率跟一次換一樣() {
        let x: Vec<f32> = (0..240).map(|i| (i as f32 * 0.1).sin()).collect();
        let mut one = Vec::new();
        Resample::new(24_000, 48_000).run(&x, &mut one);
        let mut parts = Vec::new();
        let mut r = Resample::new(24_000, 48_000);
        for c in x.chunks(37) {
            r.run(c, &mut parts);
        }
        assert_eq!(one.len(), parts.len());
        assert!(one.iter().zip(&parts).all(|(a, b)| (a - b).abs() < 1e-6));
        // 24k → 48k 約兩倍
        assert!((one.len() as i64 - 480).abs() <= 2);
    }

    #[test]
    fn 分段記得正在播哪一句_暫停不往下拿() {
        let mut p = Play::default();
        p.push(1, &[0.1, 0.2]);
        p.push(1, &[0.3]);
        p.push(2, &[0.4]);
        assert_eq!(p.now(), Some(1));
        assert_eq!((p.pop(), p.pop()), (Some(0.1), Some(0.2)));
        p.paused = true;
        assert_eq!(p.pop(), None);
        assert_eq!(p.now(), Some(1));
        p.paused = false;
        assert_eq!(p.pop(), Some(0.3));
        assert_eq!(p.now(), Some(2));
        assert_eq!(p.pop(), Some(0.4));
        assert!(p.is_empty());
        assert_eq!((p.pop(), p.now()), (None, None));
        // 放出去的才算；停掉重算，喇叭的取樣率留著
        assert_eq!(p.played, 4);
        p.rate = 48_000;
        p.paused = true;
        p.clear();
        assert_eq!((p.played, p.rate, p.paused), (0, 48_000, false));
    }
}
