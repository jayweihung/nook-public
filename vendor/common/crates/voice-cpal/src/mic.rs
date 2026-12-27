//! 說話鍵錄音（按住說，或按一下、講完自己停）、一直聊的麥克風。錄音最長 60 秒，轉 16kHz 單聲道交給 `speech::wav`。
//! App 不在最前面時要不要停，由 App 看（測試用檔案當麥克風時見 [`fake_mic`]）

use std::any::Any;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use crate::echo::Echo;
pub use crate::mic_busy::others_listening;
use crate::out::{self, DeviceId};
use crate::{input, lock, Play, Soft, Speaker, Tap};
use common_voice::ear::{Ear, Heard};
use common_voice::live::{self, Event, Hers, Live, Slips};
use common_voice::speech::{self, RECORD_MAX_S};
use common_voice::stay;

/// 開好的麥克風：丟掉就關，取樣率、聲道數、名字
pub type Opened = (Box<dyn Any>, u32, usize, String);

/// 開麥克風、開通話收音的那兩支（[`input_stream`]、[`input::call`]），測試換成假的
type Plain = fn(Arc<Mutex<Vec<f32>>>, Arc<AtomicUsize>, Arc<AtomicBool>) -> Result<Opened, String>;
type Call = fn(
    Arc<Mutex<Vec<f32>>>,
    Arc<AtomicUsize>,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
) -> Result<Opened, String>;
/// 現在用的麥克風和喇叭（[`sound`]），測試也換成假的
type Sound = fn() -> [Option<DeviceId>; 2];

/// 開麥克風（[`input::open`]）；測試用檔案當麥克風時不開
fn input_stream(
    buf: Arc<Mutex<Vec<f32>>>,
    max: Arc<AtomicUsize>,
    lost: Arc<AtomicBool>,
) -> Result<Opened, String> {
    if let Some(f) = fake_mic() {
        max.store(usize::MAX, Ordering::Relaxed);
        play_file(f.into(), &buf);
        return Ok((Box::new(()), speech::LISTEN_RATE, 1, "測試的音檔".into()));
    }
    input::open(buf, max, lost)
}

/// 從開麥克風到現在一點聲音都沒有：靜音鍵、權限沒開、選到收不到音的那支（蓋著的筆電內建麥克風），
/// 系統照樣給一串 0。正常的麥克風再安靜也有底噪；有聲音進來過的就不算（有的耳機沒人講話時給的也是 0）
#[derive(Default)]
struct Dead {
    heard: bool,
    n: usize,
}

impl Dead {
    /// 這麼久都是 0 才說
    const S: usize = 2;

    fn hear(&mut self, pcm: &[i16]) -> bool {
        self.heard |= pcm.iter().any(|s| s.unsigned_abs() > 1);
        self.n += pcm.len();
        !self.heard && self.n >= Self::S * speech::LISTEN_RATE as usize
    }
}

/// 沒有聲音進來時說哪一支、去哪裡看
pub fn dead_note(name: &str) -> String {
    let ok = if cfg!(target_os = "linux") {
        ""
    } else {
        "，也要准這個 App 用麥克風"
    };
    format!("「{name}」沒有聲音進來：看看是不是靜音了，或到系統的聲音設定換一支{ok}")
}

/// 系統選麥克風的那一頁；Linux 各家桌面不一樣，沒有
pub const SOUND_SETTINGS: Option<&str> = if cfg!(target_os = "macos") {
    Some("x-apple.systempreferences:com.apple.Sound-Settings.extension?input")
} else if cfg!(windows) {
    Some("ms-settings:sound")
} else {
    None
};

/// 測試用：debug build 帶 `VOICE_MIC=<檔>` 就不開麥克風，改聽這個檔（16kHz 單聲道 s16le）。
/// 讀完就刪，之後是安靜；再放一個就是再講一句
pub fn fake_mic() -> Option<std::ffi::OsString> {
    cfg!(debug_assertions).then(|| std::env::var_os("VOICE_MIC"))?
}

fn play_file(path: std::path::PathBuf, buf: &Arc<Mutex<Vec<f32>>>) {
    // 執行緒不能自己留著 `buf`：關掉的那支會一直活著，把之後放的檔搶走
    let buf = Arc::downgrade(buf);
    std::thread::spawn(move || {
        let (since, mut fed) = (Instant::now(), 0);
        let mut said = VecDeque::new();
        while let Some(b) = buf.upgrade() {
            if let (true, Ok(raw)) = (said.is_empty(), std::fs::read(&path)) {
                let _ = std::fs::remove_file(&path);
                said.extend((raw.as_chunks::<2>().0.iter()).map(|&b| i16::from_le_bytes(b)));
            }
            let to = (since.elapsed().as_secs_f64() * speech::LISTEN_RATE as f64) as usize;
            let new = (fed..to).map(|_| said.pop_front().unwrap_or(0) as f32 / 32768.0);
            lock(&b).extend(new);
            fed = to;
            drop(b);
            std::thread::sleep(Duration::from_millis(20));
        }
    });
}

/// 畫面畫到第幾次：[`Recorder::seen`] 用來知道說話鍵還在不在畫面上
static FRAME: AtomicU64 = AtomicU64::new(0);

/// 開始畫整個畫面時叫
pub fn frame() {
    FRAME.fetch_add(1, Ordering::Relaxed);
}

/// 說話鍵、「在聽」那一列還在不在畫面上：暫停時（麥克風關著）也要知道它回來了沒
pub struct Seen(AtomicU64);

impl Default for Seen {
    fn default() -> Seen {
        Seen(AtomicU64::new(FRAME.load(Ordering::Relaxed)))
    }
}

impl Seen {
    /// 畫出來了
    pub fn mark(&self) {
        self.0
            .store(FRAME.load(Ordering::Relaxed), Ordering::Relaxed);
    }

    /// 最近一次畫的畫面上沒有它
    pub fn hidden(&self) -> bool {
        self.0.load(Ordering::Relaxed) < FRAME.load(Ordering::Relaxed)
    }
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
    seen: Seen,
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
            let got = input_stream(buf.clone(), Arc::default(), Arc::default()).and_then(
                |(stream, rate, ch, name)| {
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
                    if Dead::default().hear(&s) {
                        return Err(dead_note(&name));
                    }
                    if tapped.load(Ordering::Relaxed) {
                        let r = ear.span(s.len());
                        // 他自己再按一下送的：聲音小到沒算成開口，也整段送去聽寫
                        if !r.is_empty() || end.load(Ordering::Relaxed) {
                            s = s[r].to_vec();
                        }
                    }
                    Ok(s)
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
            seen: Seen::default(),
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
        self.seen.mark();
    }

    /// 最近一次畫的畫面上沒有說話鍵（換頁、收起來）：麥克風不能還開著
    pub fn hidden(&self) -> bool {
        self.seen.hidden()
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

/// 一直聊現在開著幾支麥克風：暫停、結束後要是 0
static OPEN: AtomicUsize = AtomicUsize::new(0);

pub fn open_mics() -> usize {
    OPEN.load(Ordering::SeqCst)
}

/// 開著的那一支：執行緒當掉也會數回來
struct Open;

impl Open {
    fn new() -> Open {
        OPEN.fetch_add(1, Ordering::SeqCst);
        Open
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 麥克風開著卻連安靜的聲音都不送來這麼久：裝置出事了，不要停在「在聽」
const SILENT: Duration = Duration::from_secs(5);
const GONE: &str = "麥克風停了，要接著聊再按一次";

/// 通話收音開成功了，這麼久還沒有聲音（一格都沒來，或來的全是 0）：改開一般的麥克風，她念完才聽。
/// 能用的收得到底噪，不會剛好全是 0；加起來有 0.1 秒不是 0 才算有聲音，剛開的那一聲不算
const MUTE: Duration = Duration::from_secs(2);
const MUTED: &str = "系統的回音消除沒有給聲音";

/// 電腦版她在念時也聽（[`Talk::lasting`] 給 `Some`）開了沒，兩個 App 都看這個。只有 Mac 開，還沒用真喇叭量過：
/// 開不了、沒聲音就念完才聽，一直停錯看 [`Slips`]。Windows 量過再開
const BARGE: bool = cfg!(target_os = "macos");

/// [`BARGE`]；debug build 帶 `VOICE_BARGE` 先試
pub fn can_barge() -> bool {
    BARGE || cfg!(debug_assertions) && std::env::var_os("VOICE_BARGE").is_some()
}

/// 一直聊的麥克風那邊告訴畫面的
#[derive(Debug, PartialEq, Eq)]
pub enum Mic {
    Event(Event),
    /// 停了：為什麼
    Stopped(String),
}

/// 一直聊：麥克風開著，切句在 [`common_voice::live`]。丟掉就關麥克風，手上的聲音和還在聽寫的都不要。
/// 安靜太久、離開畫面要不要停看是怎麼開的：[`Talk::start`] 自己停，[`Talk::lasting`] 由 App 用
/// [`common_voice::stay::Stay`] 看
pub struct Talk {
    pub live: Arc<Live>,
    said: mpsc::Receiver<Mic>,
    /// 她在做什麼（[`Talk::hers`]）
    hers: Arc<AtomicUsize>,
    level: Arc<AtomicU32>,
    raw: Arc<AtomicU32>,
    talking: Arc<AtomicBool>,
    /// 她在念時也聽得到（[`Talk::barge`]）
    barge: Arc<AtomicBool>,
    /// 用的是哪支麥克風；還沒開好是空的
    name: Arc<OnceLock<String>>,
    why: Arc<OnceLock<String>>,
    dead: Arc<AtomicBool>,
    seen: Seen,
    /// 她在念時也聽的那個喇叭：一有聲音先叫她小聲（[`common_voice::live::Heard::less`]，量過回音來得及小下去才會）
    her: Option<Arc<Mutex<Play>>>,
}

impl Talk {
    /// 不開麥克風的一份，和塞事情給它的那頭：App 的測試用（開真的會跳權限視窗、錄到旁邊的人）
    /// `barge`、`why` 同 [`Talk::barge`]、[`Talk::why`]，`slips` 同 [`Talk::lasting`]
    pub fn parts(barge: bool, why: &str, slips: &Slips) -> (mpsc::Sender<Mic>, Talk) {
        let (tx, t) = Talk::with(Live::open(barge, slips), barge && !slips.deaf());
        let _ = t.name.set("測試".into());
        if !why.is_empty() {
            let _ = t.why.set(why.into());
        }
        (tx, t)
    }

    fn with(live: Live, barge: bool) -> (mpsc::Sender<Mic>, Talk) {
        let (tx, said) = mpsc::channel();
        let t = Talk {
            live: Arc::new(live),
            said,
            hers: Arc::default(),
            level: Arc::default(),
            raw: Arc::default(),
            talking: Arc::default(),
            barge: Arc::new(AtomicBool::new(barge)),
            name: Arc::default(),
            why: Arc::default(),
            dead: Arc::default(),
            seen: Seen::default(),
            her: None,
        };
        (tx, t)
    }

    /// 她在念的時候不聽；30 秒沒人講話、滿 30 分鐘自己停
    pub fn start() -> Talk {
        let (tx, t) = Talk::with(Live::new(false), false);
        t.run(tx, None, Slips::default(), input::call, input_stream, sound);
        t
    }

    /// 安靜也一直聽，什麼時候暫停、結束由 App 用 [`common_voice::stay::Stay`] 看；暫停就是丟掉這份。
    /// `her`：念她的話的那個 [`Speaker`]，給了就她在念時也聽，他開口就停。喇叭的聲音由系統的通話收音減掉
    /// （[`input::call`]，跟手機一樣）；這台沒有就念完才聽（[`Talk::why`]）。一直停錯的記在 `slips`，同一次聊天
    /// 每次都給同一份：已經說好整次念完才聽的，不再開通話收音。
    /// 測試用檔案當麥克風時沒有系統可用，用 [`Echo`] 減
    pub fn lasting(her: Option<&Speaker>, slips: &Slips) -> Talk {
        let her = her.filter(|_| !slips.for_good());
        let (tx, mut t) = Talk::with(Live::open(her.is_some(), slips), false);
        t.her = her.map(|s| s.queue.clone());
        t.run(
            tx,
            her.map(|s| (Echo::default(), Tap::new(s))),
            slips.clone(),
            input::call,
            input_stream,
            sound,
        );
        t
    }

    fn run(
        &self,
        tx: mpsc::Sender<Mic>,
        mut echo: Option<(Echo, Tap)>,
        slips: Slips,
        call: Call,
        plain: Plain,
        sound: Sound,
    ) {
        let (live, hers) = (self.live.clone(), self.hers.clone());
        let (level, talking) = (self.level.clone(), self.talking.clone());
        let (barge, mic) = (self.barge.clone(), self.name.clone());
        let (still, raw) = (self.dead.clone(), self.raw.clone());
        let why = self.why.clone();
        let soft = self.her.clone().map(Soft);
        std::thread::spawn(move || {
            let lost = Arc::new(AtomicBool::new(false));
            let buf = Arc::new(Mutex::new(Vec::new()));
            let gone = Arc::new(AtomicBool::new(false));
            let mut got = None;
            // 通話收音什麼時候開好的、有幾個不是 0；有聲音進來過就不用再看
            let mut fresh = None;
            if echo.is_some() && fake_mic().is_none() {
                echo = None;
                match call(buf.clone(), Arc::default(), lost.clone(), gone.clone()) {
                    Ok(o) => {
                        got = Some(Ok(o));
                        fresh = Some((Instant::now(), 0));
                    }
                    Err(e) => {
                        let _ = why.set(e);
                        slips.broke();
                    }
                }
            }
            let got = got.unwrap_or_else(|| plain(buf.clone(), Arc::default(), lost.clone()));
            let (mut stream, mut rate, mut ch, name) = match got {
                Ok(s) => s,
                Err(e) => {
                    let _ = tx.send(Mic::Stopped(e));
                    return;
                }
            };
            let _open = Open::new();
            let _ = mic.set(name);
            let mut dead = Dead::default();
            let mut room = Room::default();
            // 10 毫秒的整數倍才切：44100 也剛好換成 160 個，一段一段換不會走音
            let unit = |rate: u32, ch: usize| (rate as usize / 100).max(1) * ch.max(1);
            let was = sound();
            // 有一個分不出是哪個（測試用檔案當麥克風也是）就不說：每次開都重量
            if let [Some(mic), Some(out)] = &was {
                live.device(&format!("{mic:?} {out:?}"));
            }
            let (born, mut look) = (SystemTime::now(), Instant::now());
            let mut came = Instant::now();
            loop {
                // 她自己的回音要在 0.1 秒內小下去才不會停：不多等
                std::thread::sleep(Duration::from_millis(20));
                let new: Vec<f32> = {
                    let mut b = lock(&buf);
                    let to = b.len() - b.len() % unit(rate, ch);
                    b.drain(..to).collect()
                };
                if let Some((since, n)) = &mut fresh {
                    *n += new.iter().filter(|&&s| s != 0.0).count();
                    if *n >= rate as usize * ch / 10 {
                        // 它連底噪也減掉，小到 [`Dead`] 會當成沒聲音
                        (fresh, dead.heard) = (None, true);
                    } else if since.elapsed() > MUTE {
                        fresh = None;
                        let _ = why.set(MUTED.into());
                        slips.broke();
                        // 先關掉，不要兩支一起開
                        drop(std::mem::replace(&mut stream, Box::new(())));
                        lock(&buf).clear();
                        match plain(buf.clone(), Arc::default(), lost.clone()) {
                            Ok(o) => (stream, rate, ch, _) = o,
                            Err(e) => {
                                live.end();
                                let _ = tx.send(Mic::Stopped(e));
                                break;
                            }
                        }
                        (dead, came) = (Dead::default(), Instant::now());
                        continue;
                    }
                }
                if !new.is_empty() {
                    came = Instant::now();
                } else if came.elapsed() > SILENT {
                    live.end();
                    let _ = tx.send(Mic::Stopped(GONE.into()));
                    break;
                }
                if gone.swap(false, Ordering::Relaxed) {
                    let _ = why.set("系統的回音消除中途關了".into());
                    slips.broke();
                }
                let mut pcm = speech::to_listen(&new, rate, ch);
                still.store(dead.hear(&pcm), Ordering::Relaxed);
                if let Some((e, tap)) = &mut echo {
                    let (far, far_rate) = tap.take();
                    room.mix(&far, far_rate, &mut pcm);
                    if !pcm.is_empty() {
                        raw.store(speech::rms(&pcm).to_bits(), Ordering::Relaxed);
                    }
                    match e.clean(&far, far_rate, &pcm) {
                        Some(s) => {
                            pcm = s;
                            live.learning(!e.ready());
                        }
                        None => {
                            slips.broke();
                            echo = None;
                        }
                    }
                }
                let now = match hers.load(Ordering::Relaxed) {
                    2 => Hers::Speaking,
                    1 => Hers::Thinking,
                    _ => Hers::Quiet,
                };
                if let Some(s) = &soft {
                    live.played(s.loud());
                }
                // 按了結束：不再聽
                let Some(h) = live.hear(&pcm, now) else { break };
                if let Some(s) = &soft {
                    s.set(h.less);
                }
                if !pcm.is_empty() {
                    level.store(speech::rms(&pcm).to_bits(), Ordering::Relaxed);
                }
                talking.store(h.talking, Ordering::Relaxed);
                barge.store(h.barge, Ordering::Relaxed);
                if let Some(e) = h.event {
                    let _ = tx.send(Mic::Event(e));
                }
                let moved = look.elapsed() > Duration::from_secs(1) && {
                    look = Instant::now();
                    sound() != was
                };
                // App 那邊的鐘停了也不會一直開著
                if stay::long(born, SystemTime::now()) {
                    live.end();
                    let _ = tx.send(Mic::Stopped(stay::LONG_END.into()));
                    break;
                }
                if moved || lost.load(Ordering::Relaxed) {
                    live.end();
                    live::forget();
                    let why = "麥克風、耳機或喇叭換了，先結束了，要接著聊再按一次";
                    let _ = tx.send(Mic::Stopped(why.into()));
                    break;
                }
            }
            drop(stream);
        });
    }

    /// 她在念的時候也聽得到他：畫面寫「開口就能插話」，不然要給「換我說」。剛開始念的幾秒、
    /// 喇叭和麥克風重新對的時候還在學她的聲音怎麼繞回來，是 false；一直停錯看 [`Slips::note`]
    pub fn barge(&self) -> bool {
        self.barge.load(Ordering::Relaxed)
    }

    /// 她在念時為什麼聽不到他（這台沒有系統的回音消除）；沒問題是空的
    pub fn why(&self) -> &str {
        self.why.get().map_or("", String::as_str)
    }

    pub fn name(&self) -> &str {
        self.name.get().map_or("", String::as_str)
    }

    /// 開到現在一點聲音都沒進來
    pub fn dead(&self) -> bool {
        self.dead.load(Ordering::Relaxed)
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

    /// 錄音那條執行緒自己不見了（沒說為什麼）也回 [`Mic::Stopped`]，不會停在「在聽」
    pub fn next(&self) -> Option<Mic> {
        match self.said.try_recv() {
            Ok(m) => Some(m),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Mic::Stopped(GONE.into())),
        }
    }

    /// 他正在講、麥克風現在多大聲
    pub fn talking(&self) -> bool {
        self.talking.load(Ordering::Relaxed)
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// 減掉她的聲音之前麥克風多大聲（只有她在念時也聽的那種有）：她在念時跟安靜時一樣，
    /// 就是麥克風收不到喇叭，量不出會不會被自己打斷。系統減的看不到減之前，是 0
    pub fn raw(&self) -> f32 {
        f32::from_bits(self.raw.load(Ordering::Relaxed))
    }

    /// 聊天列畫出來了、最近一次畫的畫面上沒有它：同 [`Recorder::seen`]
    pub fn seen(&self) {
        self.seen.mark();
    }

    pub fn hidden(&self) -> bool {
        self.seen.hidden()
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        self.live.end();
    }
}

/// 現在用的麥克風和喇叭是哪一個：耳機拔掉會換
#[derive(Clone, PartialEq)]
pub struct Devices([Option<DeviceId>; 2]);

/// 暫停時記下來，回來時不一樣了（拔了耳機）就結束，不自己接著聽
pub fn devices() -> Devices {
    Devices(sound())
}

fn sound() -> [Option<DeviceId>; 2] {
    match fake_mic() {
        Some(_) => [None, None],
        None => [input::now(), out::now()],
    }
}

/// 測試用的房間：debug build 帶 `VOICE_ROOM=<0–1>`，假麥克風（[`fake_mic`]）也收得到她放出去的聲音，
/// 晚 0.15 秒、這麼大聲。沒有喇叭和真麥克風也試得出她會不會被自己的聲音打斷
#[derive(Default)]
struct Room {
    gain: OnceLock<f32>,
    rs: Option<(u32, crate::Resample)>,
    late: VecDeque<f32>,
}

impl Room {
    fn mix(&mut self, far: &[f32], rate: u32, mic: &mut [i16]) {
        let gain = *self.gain.get_or_init(|| {
            cfg!(debug_assertions)
                .then(|| std::env::var("VOICE_ROOM").ok()?.parse().ok())
                .flatten()
                .unwrap_or(0.0)
        });
        if gain == 0.0 || rate == 0 {
            return;
        }
        if self.rs.as_ref().is_none_or(|r| r.0 != rate) {
            self.rs = Some((rate, crate::Resample::new(rate, speech::LISTEN_RATE)));
            self.late = vec![0.0; speech::LISTEN_RATE as usize * 3 / 20].into();
        }
        let mut got = Vec::new();
        if let Some((_, rs)) = &mut self.rs {
            rs.run(far, &mut got);
        }
        self.late.extend(got);
        for m in mic {
            let e = self.late.pop_front().unwrap_or(0.0) * gain * 32767.0;
            *m = m.saturating_add(e as i16);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // mutation：執行緒留著 buf → 關掉的那支把後來放的檔讀走
    #[test]
    fn a_closed_one_leaves_the_file_alone() {
        let f = std::env::temp_dir().join(format!("voice-mic-{}.pcm", std::process::id()));
        let _ = std::fs::remove_file(&f);
        let buf = Arc::default();
        play_file(f.clone(), &buf);
        drop(buf);
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(&f, [1, 0]).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(f.exists(), "關掉的那支把檔讀走了");
        std::fs::remove_file(&f).unwrap();
    }

    // mutation：不記 heard → 耳機講完安靜下來也算壞掉；門檻拿掉 → 剛開 0.1 秒就說沒聲音
    #[test]
    fn 一直是零才算沒聲音_聽到過就不算() {
        let (zero, one) = (vec![0i16; 1600], [0, -3]);
        let mut d = Dead::default();
        assert!((0..19).all(|_| !d.hear(&zero)));
        assert!(d.hear(&zero));
        assert!(!d.hear(&one));
        assert!((0..50).all(|_| !d.hear(&zero)));
        assert!(dead_note("Yeti").starts_with("「Yeti」沒有聲音進來"));
    }

    /// 會動到 [`OPEN`] 的一次跑一題
    static ONE: Mutex<()> = Mutex::new(());

    /// 等麥克風都關了。前一題沒過時它的那支可能還沒關完：等到 0，不跟開頭記的比；等不到就說，不一直等
    fn closed() {
        let until = Instant::now() + Duration::from_secs(5);
        while open_mics() != 0 {
            assert!(Instant::now() < until, "麥克風沒有關");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 假的麥克風：每 20 毫秒給一段，丟掉就停。`n` 段之後全是 0
    fn feed(buf: Arc<Mutex<Vec<f32>>>, n: usize) -> Result<Opened, String> {
        let open = Arc::new(());
        let on = Arc::downgrade(&open);
        std::thread::spawn(move || {
            for at in 0.. {
                if on.upgrade().is_none() {
                    break;
                }
                let loud = if at < n { 0.003 } else { 0.0 };
                lock(&buf).extend((0..320).map(|i| if i % 2 == 0 { loud } else { -loud }));
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Ok((Box::new(open), speech::LISTEN_RATE, 1, "測試".into()))
    }

    /// 通話收音開得成但沒有聲音：關掉它、改用一般的麥克風接著聊，她念完才聽、寫得出為什麼。有聲音的不動
    // mutation：拿掉 MUTE 那段 → 一格都沒來的 5 秒後整個結束、全是 0（或只有剛開那一聲）的永遠聽不到；舊的那支不丟 → 還在給 0
    #[test]
    fn 通話收音沒有聲音就改用一般麥克風() {
        let _one = lock(&ONE);
        closed();
        let run = |call: Call| {
            let her = Speaker::new(Box::new(|_, _| Err(None)), true);
            let slips = Slips::default();
            let (tx, t) = Talk::with(Live::open(true, &slips), false);
            let echo = Some((Echo::default(), Tap::new(&her)));
            let plain: Plain = |buf, _, _| feed(buf, usize::MAX);
            t.run(tx, echo, slips.clone(), call, plain, || [None, None]);
            (t, slips)
        };
        let all = [
            run(|_, _, _, _| Ok((Box::new(()), 48_000, 1, "測試".into()))),
            run(|buf, _, _, _| feed(buf, 0)),
            run(|buf, _, _, _| feed(buf, 2)),
            run(|buf, _, _, _| feed(buf, usize::MAX)),
        ];
        std::thread::sleep(SILENT + Duration::from_secs(1));
        for (i, (t, slips)) in all.iter().enumerate() {
            let bad = i < 3;
            assert_eq!(t.next(), None, "{i}：聊天結束了");
            assert!(t.level() > 0.0025 && !t.dead(), "{i}：還是沒有聲音");
            assert_eq!(t.why(), if bad { MUTED } else { "" }, "{i}");
            assert_eq!((slips.for_good(), t.barge()), (bad, !bad), "{i}");
        }
        drop(all);
        closed();
    }

    /// 有聲音進來：她馬上小聲；麥克風關掉（聊完）就還原
    // mutation：run 不叫 set → 一直等不到小聲；Soft 沒有 Drop → 聊完還是小聲
    #[test]
    fn 她在念時有聲音就先小聲_麥克風關掉就還原() {
        let _one = lock(&ONE);
        closed();
        let her = Speaker::new(Box::new(|_, _| Err(None)), true);
        let slips = Slips::default();
        let (tx, mut t) = Talk::with(Live::open(true, &slips), false);
        t.her = Some(her.queue.clone());
        t.hers(Hers::Speaking);
        let echo = Some((Echo::default(), Tap::new(&her)));
        // 安靜 0.4 秒，之後一直有聲音
        let call: Call = |buf, _, _, _| {
            let open = Arc::new(());
            let on = Arc::downgrade(&open);
            std::thread::spawn(move || {
                for at in 0.. {
                    if on.upgrade().is_none() {
                        break;
                    }
                    let v = if at < 20 { 0.003 } else { 0.2 };
                    lock(&buf).extend((0..320).map(|i| if i % 2 == 0 { v } else { -v }));
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            Ok((Box::new(open), speech::LISTEN_RATE, 1, "測試".into()))
        };
        let plain: Plain = |_, _, _| Err("不會用到".into());
        t.run(tx, echo, slips, call, plain, || [None, None]);
        let less = || lock(&her.queue).less;
        assert_eq!(less(), 0.0);
        let until = Instant::now() + Duration::from_secs(5);
        while less() != 0.85 {
            assert!(Instant::now() < until, "沒有變小聲");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(t);
        closed();
        assert_eq!(less(), 0.0, "聊完了還是小聲");
    }

    /// 她放多大聲要交給認回音的那邊（麥克風只有一點底噪，沒有停錯，純粹看有沒有接上）
    // mutation：run 不叫 played → 一直等不到
    #[test]
    fn 她放多大聲有告訴認回音的() {
        let _one = lock(&ONE);
        closed();
        let her = Speaker::new(Box::new(|_, _| Err(None)), true);
        let slips = Slips::default();
        let (tx, mut t) = Talk::with(Live::open(true, &slips), false);
        t.her = Some(her.queue.clone());
        t.hers(Hers::Speaking);
        let echo = Some((Echo::default(), Tap::new(&her)));
        let call: Call = |buf, _, _, _| {
            let open = Arc::new(());
            let on = Arc::downgrade(&open);
            std::thread::spawn(move || {
                while on.upgrade().is_some() {
                    lock(&buf).extend((0..320).map(|i| if i % 2 == 0 { 0.003 } else { -0.003 }));
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            Ok((Box::new(open), speech::LISTEN_RATE, 1, "測試".into()))
        };
        let plain: Plain = |_, _, _| Err("不會用到".into());
        t.run(tx, echo, slips, call, plain, || [None, None]);
        {
            let mut q = lock(&her.queue);
            q.rate = 48_000;
            q.push(1, &vec![0.5; 960_000]);
        }
        let until = Instant::now() + Duration::from_secs(8);
        while !t.live.knows() {
            assert!(Instant::now() < until, "不知道她放多大聲");
            let mut q = lock(&her.queue);
            for _ in 0..960 {
                q.sound();
            }
            drop(q);
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(t);
        closed();
    }

    fn id(name: &str) -> Option<DeviceId> {
        #[cfg(target_os = "linux")]
        return Some(DeviceId(name.into()));
        #[cfg(not(target_os = "linux"))]
        Some(DeviceId::new(cpal::default_host().id(), name))
    }

    /// 開一支麥克風念三次、回音晚兩格：量好了就會留著
    fn measure(name: &str) {
        let live = Live::open(true, &Slips::default());
        live.device(name);
        let mut less = [0u8; 2];
        for i in 0..200 {
            let v = if i > 20 && i % 40 < 6 { 0.05 } else { 0.0 };
            let v = 0.002 + v * (1.0 - f32::from(less[0]) / 100.0);
            let h = live.hear(&loud(v), Hers::Speaking).unwrap();
            less = [less[1], h.less];
        }
        assert!(kept(name), "量好了");
    }

    fn loud(v: f32) -> Vec<i16> {
        let v = (v * 32767.0) as i16;
        (0..320).map(|i| if i % 2 == 0 { v } else { -v }).collect()
    }

    /// 這組裝置有沒有留著上次量的：有就一直小聲，沒有就在量（小兩格就放大）
    fn kept(name: &str) -> bool {
        let live = Live::open(true, &Slips::default());
        live.device(name);
        for _ in 0..20 {
            live.hear(&loud(0.002), Hers::Speaking);
        }
        let mut less = (0..3).map(|_| live.hear(&loud(0.05), Hers::Speaking).unwrap().less);
        less.next() == Some(85) && less.nth(1) == Some(85)
    }

    /// 麥克風和喇叭都要一樣才用上次量的；分不出來的不動它；聊到一半換了就丟掉
    // mutation：run 不叫 device、名字只看麥克風或只看喇叭 → 換了還用舊的；換了不叫 forget → 插回來還是舊的
    #[test]
    fn 麥克風或喇叭換了就不用上次量的() {
        let _one = lock(&ONE);
        closed();
        let was = format!("{:?} {:?}", id("麥").unwrap(), id("喇叭").unwrap());
        // 開一支、聽到聲音就關；`lost` 是裝置不見了，等它自己結束
        let talk = |sound: Sound, gone: bool| {
            let slips = Slips::default();
            let (tx, t) = Talk::with(Live::open(true, &slips), false);
            let plain: Plain = if gone {
                |buf, _, lost| {
                    lost.store(true, Ordering::Relaxed);
                    feed(buf, usize::MAX)
                }
            } else {
                |buf, _, _| feed(buf, usize::MAX)
            };
            t.run(tx, None, slips, input::call, plain, sound);
            let until = Instant::now() + Duration::from_secs(5);
            while t.level() == 0.0 {
                assert!(Instant::now() < until, "沒有聲音");
                std::thread::sleep(Duration::from_millis(5));
            }
            if !gone {
                drop(t);
            }
            closed();
        };
        let cases: [(&str, Sound, bool, bool); 6] = [
            ("一樣", || [id("麥"), id("喇叭")], false, true),
            ("分不出喇叭", || [id("麥"), None], false, true),
            ("分不出麥克風", || [None, id("喇叭")], false, true),
            ("換喇叭", || [id("麥"), id("耳機")], false, false),
            ("換麥克風", || [id("耳機"), id("喇叭")], false, false),
            ("聊到一半拔了", || [id("麥"), id("喇叭")], true, false),
        ];
        for (what, sound, gone, keep) in cases {
            live::forget();
            measure(&was);
            talk(sound, gone);
            assert_eq!(kept(&was), keep, "{what}");
        }
        live::forget();
    }

    /// 只有 Mac 先開；Windows 還沒量過
    #[test]
    fn 只有_mac_先開插話() {
        assert_eq!(BARGE, cfg!(target_os = "macos"));
    }

    // mutation：Disconnected 也回 None → 當掉後畫面一直寫在聽
    #[test]
    fn 錄音那條當掉了要說_先前說的照樣拿得到() {
        let (tx, t) = Talk::parts(false, "", &Slips::default());
        assert_eq!(t.next(), None);
        tx.send(Mic::Event(Event::Talk)).unwrap();
        drop(tx);
        assert_eq!(t.next(), Some(Mic::Event(Event::Talk)));
        assert_eq!(t.next(), Some(Mic::Stopped(GONE.into())));
        let _one = lock(&ONE);
        drop(Open::new());
        let n = open_mics();
        let _ = std::panic::catch_unwind(|| {
            let _open = Open::new();
            panic!("試");
        });
        assert_eq!(open_mics(), n);
    }
}
