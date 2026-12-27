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

/// 系統給的那幾樣，測試換成假的
#[derive(Clone, Copy)]
struct System {
    call: Call,
    plain: Plain,
    sound: Sound,
    muted: fn() -> Option<bool>,
}

const SYSTEM: System = System {
    call: input::call,
    plain: input_stream,
    sound,
    muted,
};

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

/// 麥克風開著卻一點聲音都沒有：靜音鍵、權限沒開、選到收不到音的那支（蓋著的筆電內建麥克風）、USB 麥克風
/// 自己當掉，系統照樣給一串 0。正常的麥克風再安靜也有底噪。聊到一半才變成這樣的也要說（#1318），
/// 要不要算由 [`Talk::run`] 對照過再決定（[`Dead::gone`]）；沒人講話就送全 0 的耳機沒有底噪，不算壞
#[derive(Default)]
struct Dead {
    heard: bool,
    /// 連著幾個都是 0
    n: usize,
    said: bool,
    floor: Floor,
}

/// 這支麥克風安靜時有沒有底噪：連著 1 秒小聲、又不是 0
#[derive(Default)]
struct Floor {
    n: usize,
    has: bool,
}

impl Floor {
    fn hear(&mut self, pcm: &[i16]) {
        if !pcm.is_empty() {
            let low = pcm.iter().any(|s| s.unsigned_abs() > 1) && speech::rms(pcm) < LOUD;
            self.n = if low { self.n + pcm.len() } else { 0 };
            self.has |= self.n >= speech::LISTEN_RATE as usize;
        }
    }
}

impl Dead {
    /// 這麼久都是 0 才說
    const S: Duration = Duration::from_secs(2);

    /// 現在要不要說沒聲音
    fn hear(&mut self, pcm: &[i16]) -> bool {
        self.floor.hear(pcm);
        if pcm.iter().any(|s| s.unsigned_abs() > 1) {
            self.alive();
        } else {
            self.n += pcm.len();
        }
        self.said |= !self.heard && self.still(Self::S);
        self.said
    }

    /// 連著這麼久都是 0
    fn still(&self, long: Duration) -> bool {
        self.n as f32 >= long.as_secs_f32() * speech::LISTEN_RATE as f32
    }

    /// 麥克風是好的
    fn alive(&mut self) {
        (self.heard, self.said, self.n) = (true, false, 0);
    }

    /// 要不要重開試試。他按了靜音的不用：放開時這支就收得到
    fn retry(&self, muted: bool, tries: &Tries) -> bool {
        self.said && self.heard && !muted && tries.left()
    }

    /// 有過聲音，後來沒了：有聲音進來之前都算
    fn gone(&mut self) {
        self.said = true;
    }
}

/// 這次聊天重開過麥克風幾次
#[derive(Default)]
struct Tries {
    n: usize,
    last: Option<Instant>,
    /// 上次重開有用
    helped: bool,
}

impl Tries {
    /// 還能重開：沒用過，或上次重開有用；最多 [`TIMES`] 次
    fn left(&self) -> bool {
        self.n < TIMES && (self.last.is_none() || self.helped)
    }

    /// 有別支可以換時還值不值得重開：剛重開過又壞的就直接換
    fn worth(&self) -> bool {
        self.left() && self.last.is_none_or(|t| t.elapsed() > AGAIN)
    }

    fn again(&mut self) {
        (self.n, self.last, self.helped) = (self.n + 1, Some(Instant::now()), false);
    }

    /// 有聲音：剛重開的話算它有用
    fn heard(&mut self) {
        self.helped |= self.last.is_some_and(|t| t.elapsed() < HELPED);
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

/// 沒有聲音進來時說為什麼：系統說它被按成靜音了就直接說，不知道的照 [`dead_note`]
fn why_dead(name: &str, muted: Option<bool>) -> String {
    match muted {
        Some(true) => format!("「{name}」被按成靜音了：在麥克風上再按一下就會開"),
        _ => dead_note(name),
    }
}

/// 現在用的麥克風是不是被按成靜音；系統不知道、不是 Mac 是 `None`。
/// 測試用檔案當麥克風時看 `<檔>.off` 裡寫什麼
fn muted() -> Option<bool> {
    let Some(mut off) = fake_mic() else {
        return input::muted();
    };
    off.push(".off");
    Some(std::fs::read_to_string(off).ok()? == "mute")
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
/// 讀完就刪，之後是安靜（有一點底噪，跟真的一樣）；再放一個就是再講一句。有 `<檔>.off` 時像按了靜音，全是 0
pub fn fake_mic() -> Option<std::ffi::OsString> {
    cfg!(debug_assertions).then(|| std::env::var_os("VOICE_MIC"))?
}

fn play_file(path: std::path::PathBuf, buf: &Arc<Mutex<Vec<f32>>>) {
    // 執行緒不能自己留著 `buf`：關掉的那支會一直活著，把之後放的檔搶走
    let buf = Arc::downgrade(buf);
    std::thread::spawn(move || {
        let (since, mut fed) = (Instant::now(), 0);
        let mut said = VecDeque::new();
        let mut off = path.clone().into_os_string();
        off.push(".off");
        let off = std::path::PathBuf::from(off);
        while let Some(b) = buf.upgrade() {
            if let (true, Ok(raw)) = (said.is_empty(), std::fs::read(&path)) {
                let _ = std::fs::remove_file(&path);
                said.extend((raw.as_chunks::<2>().0.iter()).map(|&b| i16::from_le_bytes(b)));
            }
            let to = (since.elapsed().as_secs_f64() * speech::LISTEN_RATE as f64) as usize;
            let on = !off.exists();
            let new = (fed..to).map(|i| {
                let hiss = if i % 2 == 0 { 3 } else { -3 };
                f32::from(said.pop_front().unwrap_or(hiss) * i16::from(on)) / 32768.0
            });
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
                        return Err(why_dead(&name, muted()));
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

/// 通話收音開成功了，這麼久一格都沒送來：沒啟動，改開一般的麥克風，她念完才聽，下次開麥克風再試
const MUTE: Duration = Duration::from_secs(2);
const STALLED: &str = "系統的回音消除沒有啟動";

/// 送來的全是 0 這麼久：可能是壞了，也可能只是安靜（有的麥克風自己去底噪，通話收音再減一次就剛好是 0），
/// 另外開一般的麥克風對照（[`Side`]）
const DOUBT: Duration = Duration::from_secs(1);
/// 一般的麥克風聽得到有人講話這麼久（安靜的扣掉一半），通話收音還是全 0：真的壞了
const TALKED: f32 = 0.5;
/// 一般的麥克風這麼大聲（RMS）一定算有人在講
const LOUD: f32 = 0.01;
/// 講得小聲的：比這支麥克風安靜時大 [`OVER`] 倍，而且不小於這個
const FAINT: f32 = 0.004;
const OVER: f32 = 4.;
const MUTED: &str = "系統的回音消除沒有給聲音";

/// 收到這麼多有聲音的（秒）才算有聲音，剛開的那一聲不算
const SOUND: f32 = 0.1;
/// 比這小的不算聲音：靜音的麥克風過了通話收音不是剛好 0，剩一百萬分之一（Air 上量到 -119 dB）
const NONE: f32 = 1.5 / 32768.;

/// 聊到一半通話收音變成全 0：對照的麥克風開了這麼久也是 0，就是麥克風自己沒聲音
const BOTH: Duration = Duration::from_millis(1500);
/// 對照過是好的（只是安靜，減光了）：這麼久以內不再開對照的
const AGAIN: Duration = Duration::from_secs(30);
/// 沒聲音時多久問一次系統是不是按到靜音
const ASK: Duration = Duration::from_secs(1);
/// 重開之後這麼快就有聲音，算重開有用，下次沒聲音可以再重開；一次聊天最多 [`TIMES`] 次
const HELPED: Duration = Duration::from_secs(3);
const TIMES: usize = 3;

/// 通話收音剛開，還不知道有沒有在動；或聊到一半變成全 0，再查一次
struct Fresh {
    since: Instant,
    /// 聊到一半才查的
    mid: bool,
    /// 送來過東西（0 也算）
    came: bool,
    /// 幾個有聲音的
    n: usize,
    side: Option<Side>,
    /// 對照的開過了（開不成就不再開）
    tried: bool,
}

impl Fresh {
    fn new(mid: bool) -> Fresh {
        Fresh {
            since: Instant::now(),
            mid,
            came: mid,
            n: 0,
            side: None,
            tried: false,
        }
    }
}

/// 對照用的一般麥克風：只看有沒有聲音，換過去之前不送聽寫。真的要換時，剛講的那段接過去
struct Side {
    stream: Box<dyn Any>,
    rate: u32,
    ch: usize,
    buf: Arc<Mutex<Vec<f32>>>,
    lost: Arc<AtomicBool>,
    /// 最近 [`Side::KEEP`] 秒
    kept: Vec<f32>,
    /// 目前最安靜的那段（RMS）
    floor: f32,
    talked: f32,
    /// 這次收到的有聲音；上次有聲音是什麼時候
    heard: bool,
    last: Instant,
    quiet: Floor,
}

impl Side {
    const KEEP: usize = 2;

    fn open(plain: Plain) -> Option<Side> {
        let (buf, lost) = (Arc::default(), Arc::default());
        let (stream, rate, ch, _) =
            plain(Arc::clone(&buf), Arc::default(), Arc::clone(&lost)).ok()?;
        Some(Side {
            stream,
            rate,
            ch,
            buf,
            lost,
            kept: Vec::new(),
            floor: LOUD,
            talked: 0.,
            heard: false,
            last: Instant::now(),
            quiet: Floor::default(),
        })
    }

    /// 有人講了夠久沒有。她在念時不算：那時一般的麥克風收得到她、通話收音減光了是對的
    fn hear(&mut self, hers: bool) -> bool {
        let new = whole(&self.buf, self.rate, self.ch);
        let one = self.rate as usize * self.ch.max(1);
        let pcm = speech::to_listen(&new, self.rate, self.ch);
        self.heard = pcm.iter().any(|s| s.unsigned_abs() > 1);
        if self.heard {
            self.last = Instant::now();
        }
        self.quiet.hear(&pcm);
        let long = new.len() as f32 / one.max(1) as f32;
        let loud = speech::rms(&pcm);
        if !pcm.is_empty() {
            self.floor = self.floor.min(loud);
        }
        let talks = loud >= (self.floor * OVER).clamp(FAINT, LOUD);
        self.talked = match (hers, talks) {
            (true, _) => 0.,
            (_, true) => self.talked + long,
            (_, false) => (self.talked - long / 2.).max(0.),
        };
        // 她念的不留：換過去時只接他講的
        match hers {
            true => self.kept.clear(),
            false => self.kept.extend(new),
        }
        let old = self.kept.len().saturating_sub(one * Self::KEEP);
        self.kept.drain(..old - old % self.ch.max(1));
        self.talked >= TALKED
    }
}

/// 10 毫秒的整數倍才切：44100 也剛好換成 160 個，一段一段換不會走音
fn whole(buf: &Mutex<Vec<f32>>, rate: u32, ch: usize) -> Vec<f32> {
    let unit = (rate as usize / 100).max(1) * ch.max(1);
    let mut b = lock(buf);
    let to = b.len() - b.len() % unit;
    b.drain(..to).collect()
}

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
    /// 沒聲音時系統說它有沒有被按成靜音（[`Talk::muted`]）
    muted: Arc<Mutex<Option<bool>>>,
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
            muted: Arc::default(),
            seen: Seen::default(),
            her: None,
        };
        (tx, t)
    }

    /// 她在念的時候不聽；30 秒沒人講話、滿 30 分鐘自己停
    pub fn start() -> Talk {
        let (tx, t) = Talk::with(Live::new(false), false);
        t.run(tx, None, Slips::default(), SYSTEM);
        t
    }

    /// 安靜也一直聽，什麼時候暫停、結束由 App 用 [`common_voice::stay::Stay`] 看；暫停就是丟掉這份。
    /// `her`：念她的話的那個 [`Speaker`]，給了就她在念時也聽，他開口就停。喇叭的聲音由系統的通話收音減掉
    /// （[`input::call`]，跟手機一樣）；這台沒有就念完才聽（[`Talk::why`]）。一直停錯的記在 `slips`，同一次聊天
    /// 每次都給同一份：已經說好整次念完才聽的，不再開通話收音。
    /// 測試用檔案當麥克風時沒有系統可用，用 [`Echo`] 減
    pub fn lasting(her: Option<&Speaker>, slips: &Slips) -> Talk {
        let her = Talk::over(her, slips);
        let (tx, mut t) = Talk::with(Live::open(her.is_some(), slips), false);
        t.her = her.map(|s| s.queue.clone());
        t.run(
            tx,
            her.map(|s| (Echo::default(), Tap::new(s))),
            slips.clone(),
            SYSTEM,
        );
        t
    }

    /// 這次開麥克風，她在念時要不要聽
    fn over<'a>(her: Option<&'a Speaker>, slips: &Slips) -> Option<&'a Speaker> {
        her.inspect(|_| slips.again()).filter(|_| !slips.for_good())
    }

    fn run(
        &self,
        tx: mpsc::Sender<Mic>,
        mut echo: Option<(Echo, Tap)>,
        slips: Slips,
        System {
            call,
            plain,
            sound,
            muted,
        }: System,
    ) {
        let (live, hers) = (self.live.clone(), self.hers.clone());
        let (level, talking) = (self.level.clone(), self.talking.clone());
        let (barge, mic) = (self.barge.clone(), self.name.clone());
        let (still, raw) = (self.dead.clone(), self.raw.clone());
        let (why, mute) = (self.why.clone(), self.muted.clone());
        let soft = self.her.clone().map(Soft);
        std::thread::spawn(move || {
            let mut lost = Arc::new(AtomicBool::new(false));
            let mut buf = Arc::new(Mutex::new(Vec::new()));
            let gone = Arc::new(AtomicBool::new(false));
            // 通話收音要有聲音進來過才算好的；開不成就開一般的
            let open = |by_call: bool, buf: &Arc<Mutex<Vec<f32>>>, lost: &Arc<AtomicBool>| {
                if by_call {
                    match call(buf.clone(), Arc::default(), lost.clone(), gone.clone()) {
                        Ok(o) => return (Ok(o), Some(Fresh::new(false))),
                        Err(e) => {
                            let _ = why.set(e);
                            slips.broke();
                        }
                    }
                }
                (plain(buf.clone(), Arc::default(), lost.clone()), None)
            };
            let by_call = echo.is_some() && fake_mic().is_none();
            if by_call {
                echo = None;
            }
            let (got, mut fresh) = open(by_call, &buf, &lost);
            // 現在用的是通話收音
            let mut by_call = fresh.is_some();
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
            let was = sound();
            // 有一個分不出是哪個（測試用檔案當麥克風也是）就不說：每次開都重量
            if let [Some(mic), Some(out)] = &was {
                live.device(&format!("{mic:?} {out:?}"));
            }
            let (born, mut look) = (SystemTime::now(), Instant::now());
            let mut came = Instant::now();
            // 中途沒聲音重開過幾次；再對照要等到什麼時候
            let (mut tries, mut again) = (Tries::default(), Instant::now());
            // 上次問系統有沒有靜音
            let mut asked = None::<Instant>;
            loop {
                // 她自己的回音要在 0.1 秒內小下去才不會停：不多等
                std::thread::sleep(Duration::from_millis(20));
                let mut new = whole(&buf, rate, ch);
                if let Some(f) = &mut fresh {
                    f.came |= !new.is_empty();
                    f.n += new.iter().filter(|s| s.abs() > NONE).count();
                    if f.n as f32 >= rate as f32 * ch as f32 * SOUND {
                        fresh = None;
                        dead.alive();
                    } else if !f.came && f.since.elapsed() > MUTE {
                        (fresh, by_call) = (None, false);
                        let _ = why.set(STALLED.into());
                        slips.stalled();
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
                    } else if f.came && (f.mid || f.since.elapsed() > DOUBT) {
                        if !std::mem::replace(&mut f.tried, true) {
                            f.side = Side::open(plain);
                        }
                        let hers = hers.load(Ordering::Relaxed) == 2;
                        let talked = f.side.as_mut().is_some_and(|s| s.hear(hers));
                        // 一般的有底噪：麥克風是好的，不要說它沒聲音
                        if f.side.as_ref().is_some_and(|s| s.heard) {
                            dead.alive();
                            again = Instant::now() + AGAIN;
                        }
                        dead.floor.has |= f.side.as_ref().is_some_and(|s| s.quiet.has);
                        // 聊到一半的先重開試試，還是這樣、剛重開過又這樣才換
                        let first = f.mid && tries.worth();
                        if talked && first {
                            dead.gone();
                        } else if let Some(s) = f.side.take_if(|_| talked) {
                            (fresh, by_call) = (None, false);
                            let _ = why.set(MUTED.into());
                            // 也可能是別的 App 在放聲音，被減光了：下次開麥克風再試
                            slips.stalled();
                            (stream, rate, ch) = (s.stream, s.rate, s.ch);
                            (buf, lost, new) = (s.buf, s.lost, s.kept);
                        }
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
                dead.hear(&pcm);
                if dead.heard && dead.n == 0 && !pcm.is_empty() {
                    tries.heard();
                }
                // 聊到一半變成全 0：通話收音可能只是減光了，對照一般的；一般的也是就是沒聲音。
                // 沒聽過底噪的（安靜就送全 0 的耳機）分不出來，不說也不重開
                match &fresh {
                    Some(f) => {
                        let since = match &f.side {
                            Some(s) => s.last,
                            None if f.mid => f.since,
                            None => Instant::now(),
                        };
                        // 這支剛有聲音回來的不算：對照的可能慢一點才有
                        if since.elapsed() > BOTH && dead.still(BOTH) {
                            if dead.floor.has {
                                dead.gone();
                            } else if f.mid {
                                fresh = None;
                                again = Instant::now() + AGAIN;
                            }
                        }
                    }
                    None if by_call => {
                        if dead.still(DOUBT) && Instant::now() > again {
                            fresh = Some(Fresh::new(true));
                        }
                    }
                    None if dead.floor.has && dead.still(Dead::S) => dead.gone(),
                    None => {}
                }
                // 先問好再說沒聲音，畫面不會先寫一種又換一種
                if !dead.said && !dead.still(Dead::S) {
                    asked = None;
                } else if asked.is_none_or(|t| t.elapsed() > ASK) {
                    asked = Some(Instant::now());
                    let off = muted();
                    if off == Some(true) {
                        dead.gone();
                    }
                    *lock(&mute) = off;
                }
                still.store(dead.said, Ordering::Relaxed);
                // 重開一次：有的 USB 麥克風重開就好
                let off = *lock(&mute) == Some(true);
                if dead.retry(off, &tries) {
                    if live.over() {
                        break;
                    }
                    tries.again();
                    // 又沒聲音就馬上再對照
                    again = Instant::now();
                    // 先關掉（對照的也是），不要兩支一起開
                    drop((std::mem::replace(&mut stream, Box::new(())), fresh.take()));
                    (buf, lost) = Default::default();
                    let got;
                    (got, fresh) = open(by_call, &buf, &lost);
                    by_call = fresh.is_some();
                    match got {
                        Ok(o) => (stream, rate, ch, _) = o,
                        Err(e) => {
                            live.end();
                            let _ = tx.send(Mic::Stopped(e));
                            break;
                        }
                    }
                    came = Instant::now();
                    continue;
                }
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

    /// 沒聲音時（[`Talk::dead`]）系統說它有沒有被按成靜音；不知道是 `None`
    pub fn muted(&self) -> Option<bool> {
        *lock(&self.muted)
    }

    /// 沒聲音時跟他說的：哪一支、是不是按到靜音、去哪裡看
    pub fn dead_note(&self) -> String {
        why_dead(self.name(), self.muted())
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

    // mutation：不記 heard → 聽到過的沒對照就算壞掉；門檻拿掉 → 剛開 0.1 秒就說沒聲音；alive 不清 said → 有聲音了還說沒有
    #[test]
    fn 一直是零才算沒聲音_聽到過的另外對照() {
        let (zero, one) = (vec![0i16; 1600], [0, -3]);
        let mut d = Dead::default();
        assert!((0..19).all(|_| !d.hear(&zero)));
        assert!(d.hear(&zero));
        assert!(!d.hear(&one));
        assert!((0..50).all(|_| !d.hear(&zero)));
        assert!(d.still(Dead::S));
        d.gone();
        assert!(d.retry(false, &Tries::default()) && !d.retry(true, &Tries::default()));
        assert!(d.hear(&zero) && !d.hear(&one) && !d.still(DOUBT));
        for m in [None, Some(false)] {
            assert_eq!(why_dead("Yeti", m), dead_note("Yeti"));
        }
        assert!(dead_note("Yeti").starts_with("「Yeti」沒有聲音進來"));
        assert!(why_dead("Yeti", Some(true)).starts_with("「Yeti」被按成靜音了"));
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
        feed_by(buf, move |at| if at < n { 0.003 } else { 0.0 })
    }

    /// 假的麥克風現在開著幾支
    static FED: AtomicUsize = AtomicUsize::new(0);

    struct Fed;
    impl Drop for Fed {
        fn drop(&mut self) {
            FED.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// `v`：第幾段多大聲
    fn feed_by(
        buf: Arc<Mutex<Vec<f32>>>,
        v: impl Fn(usize) -> f32 + Send + 'static,
    ) -> Result<Opened, String> {
        FED.fetch_add(1, Ordering::SeqCst);
        let open = Arc::new(Fed);
        let on = Arc::downgrade(&open);
        std::thread::spawn(move || {
            for at in 0.. {
                if on.upgrade().is_none() {
                    break;
                }
                let loud = v(at);
                lock(&buf).extend((0..320).map(|i| if i % 2 == 0 { loud } else { -loud }));
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Ok((Box::new(open), speech::LISTEN_RATE, 1, "測試".into()))
    }

    fn run_with(call: Call, plain: Plain, hers: Hers) -> (Talk, Slips) {
        let her = Speaker::new(Box::new(|_, _| Err(None)), true);
        let slips = Slips::default();
        let (tx, t) = Talk::with(Live::open(true, &slips), false);
        t.hers(hers);
        let echo = Some((Echo::default(), Tap::new(&her)));
        t.run(tx, echo, slips.clone(), fake(call, plain));
        (t, slips)
    }

    fn fake(call: Call, plain: Plain) -> System {
        System {
            call,
            plain,
            sound: || [None, None],
            muted: || None,
        }
    }

    /// 通話收音一格都沒送來，或他在講話它還是全 0：改用一般的麥克風接著聊，她念完才聽、寫得出為什麼。
    /// 只是安靜（兩支都很小聲）、她在念的時候減光了、有聲音的：都不動，也不說麥克風沒聲音（#1309）
    // mutation：安靜也換 → 1、2 紅；她在念也算 → 3 紅；拿掉對照 → 4 永遠聽不到；拿掉 MUTE → 0 的 5 秒後整個結束
    #[test]
    fn 通話收音壞了才換一般麥克風_安靜不算() {
        let _one = lock(&ONE);
        closed();
        let still: Plain = |buf, _, _| feed(buf, usize::MAX);
        let voice: Plain = |buf, _, _| feed_by(buf, |_| 0.05);
        let (quiet, she) = (Hers::Quiet, Hers::Speaking);
        let all = [
            (
                run_with(
                    |_, _, _, _| Ok((Box::new(()), 48_000, 1, "測試".into())),
                    still,
                    quiet,
                ),
                STALLED,
            ),
            (run_with(|buf, _, _, _| feed(buf, 0), still, quiet), ""),
            (run_with(|buf, _, _, _| feed(buf, 2), still, quiet), ""),
            (run_with(|buf, _, _, _| feed(buf, 0), voice, she), ""),
            (run_with(|buf, _, _, _| feed(buf, 0), voice, quiet), MUTED),
            (
                run_with(|buf, _, _, _| feed(buf, usize::MAX), voice, quiet),
                "",
            ),
        ];
        std::thread::sleep(SILENT + Duration::from_secs(1));
        for (i, ((t, slips), why)) in all.iter().enumerate() {
            let next = t.next();
            assert!(!matches!(next, Some(Mic::Stopped(_))), "{i}：{next:?}");
            assert!(!t.dead(), "{i}：說麥克風沒聲音");
            assert_eq!(t.why(), *why, "{i}");
            let bad = !why.is_empty();
            assert_eq!((slips.for_good(), t.barge()), (bad, !bad), "{i}");
            // 換過去的真的收得到
            assert_eq!(t.level() > 0.0025, bad || i == 5, "{i}：{}", t.level());
        }
        // 換過去的只剩一般的那支；還在對照的兩支（第 0 個的通話收音是假的，不算）
        assert_eq!(
            FED.load(Ordering::SeqCst),
            1 + 2 + 2 + 2 + 1 + 1,
            "舊的沒關"
        );
        // 下次開麥克風再試一次：可能只是沒啟動，或那時別的 App 在放聲音
        let her = Speaker::new(Box::new(|_, _| Err(None)), true);
        for i in [0, 4] {
            let slips = &all[i].0 .1;
            assert!(Talk::over(Some(&her), slips).is_some(), "{i}");
            slips.stalled();
            assert!(Talk::over(Some(&her), slips).is_none(), "{i}：只多試一次");
        }
        drop(all);
        closed();
    }

    /// 聊到一半麥克風全是 0（#1318，Air 上的 USB 麥克風靜音了 85 秒，畫面還寫「開口就能插話」）：
    /// 重開一次，還是沒有就說沒聲音；放開靜音又聽得到。只是安靜的不重開、不說
    /// 沒人講話就送全 0 的耳機（6、7）不重開、不說；重開就好、又一直壞的（8）最多重開 3 次
    // mutation：中途不查 → 1、2、4 不說沒聲音；不重開 → 0、3 一直沒聲音；不對照就說 → 5 紅；一直重開 → 1 開了好幾次；
    // 不看底噪 → 6、7 紅；不限次數 → 8 紅
    #[test]
    fn 聊到一半沒聲音_重開_還是沒有就說() {
        static OPENED: [AtomicUsize; 9] = [const { AtomicUsize::new(0) }; 9];
        /// 靜音了，過完通話收音剩這麼一點
        const GONE: f32 = 1e-6;
        fn nth(i: usize) -> usize {
            OPENED[i].fetch_add(1, Ordering::SeqCst)
        }
        /// 第一次開的 1 秒後沒聲音；重開的照 `then`
        fn first(
            i: usize,
            buf: Arc<Mutex<Vec<f32>>>,
            then: fn(usize) -> f32,
        ) -> Result<Opened, String> {
            match nth(i) {
                0 => feed_by(buf, |at| if at < 50 { 0.003 } else { GONE }),
                _ => feed_by(buf, then),
            }
        }
        /// 講 1 秒（收尾 0.2 秒小聲），停 3.3 秒全是 0；同一個人，兩支同時收到
        fn talk(_: usize) -> f32 {
            static T: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
            match T.get_or_init(Instant::now).elapsed().as_millis() % 4500 {
                0..1000 => 0.05,
                1000..1200 => 0.003,
                _ => 0.,
            }
        }
        fn gated(i: usize, buf: Arc<Mutex<Vec<f32>>>) -> Result<Opened, String> {
            nth(i);
            feed_by(buf, talk)
        }
        let _one = lock(&ONE);
        closed();
        OPENED.iter().for_each(|n| n.store(0, Ordering::SeqCst));
        let mute: Plain = |buf, _, _| feed(buf, 0);
        let still: Plain = |buf, _, _| feed(buf, usize::MAX);
        let voice: Plain = |buf, _, _| feed_by(buf, |_| 0.05);
        let no_call: Call = |_, _, _, _| Err("這台沒有".into());
        let she = Hers::Speaking;
        let all = [
            // 重開就好
            run_with(|b, _, _, _| first(0, b, |_| 0.003), mute, she),
            // 重開也沒有
            run_with(|b, _, _, _| first(1, b, |_| GONE), mute, she),
            // 重開也沒有，後來他放開靜音（重開快 3 秒後）
            run_with(
                |b, _, _, _| first(2, b, |at| if at < 130 { GONE } else { 0.003 }),
                mute,
                she,
            ),
            // 通話收音自己壞了，他在講：重開，照樣插得了話
            run_with(|b, _, _, _| first(3, b, |_| 0.003), voice, Hers::Quiet),
            // 一般的麥克風
            run_with(no_call, |b, _, _| first(4, b, |_| 0.0), she),
            // 只是安靜，減光了
            run_with(|b, _, _, _| first(5, b, |_| 0.003), still, she),
            // 沒人講話就送全 0 的耳機：講 1 秒停 3 秒多
            run_with(
                |b, _, _, _| gated(6, b),
                |b, _, _| feed_by(b, talk),
                Hers::Quiet,
            ),
            run_with(no_call, |b, _, _| gated(7, b), Hers::Quiet),
            // 重開就好，0.3 秒後又壞
            run_with(
                no_call,
                |b, _, _| first(8, b, |at| if at < 15 { 0.003 } else { 0. }),
                she,
            ),
        ];
        let dead = || all.each_ref().map(|(t, _)| t.dead());
        std::thread::sleep(Duration::from_millis(5500));
        assert_eq!(
            dead()[..6],
            [false, true, true, false, true, false],
            "重開之後"
        );
        // 安靜就全 0 的，每 0.1 秒看一次都沒說
        for _ in 0..80 {
            assert_eq!(dead()[6..8], [false, false]);
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(
            dead()[..6],
            [false, true, false, false, true, false],
            "最後"
        );
        assert!(dead()[8], "一直壞的");
        let opened = OPENED.each_ref().map(|n| n.load(Ordering::SeqCst));
        assert_eq!(opened, [2, 2, 2, 2, 2, 1, 1, 1, 1 + TIMES]);
        for (i, (t, slips)) in all.iter().enumerate() {
            assert!(!matches!(t.next(), Some(Mic::Stopped(_))), "{i}");
            let plain = [4, 7, 8].contains(&i);
            assert_eq!(t.why(), if plain { "這台沒有" } else { "" }, "{i}");
            assert_eq!(slips.for_good(), plain, "{i}");
        }
        drop(all);
        closed();
    }

    // mutation：剛重開過也算值得 → 紅；沒用也再重開 → 紅；不限次數 → 紅
    #[test]
    fn 重開幾次() {
        let mut t = Tries::default();
        t.heard();
        assert!(t.worth());
        t.again();
        assert!(!t.left(), "重開還沒用");
        t.heard();
        assert!(t.left() && !t.worth(), "剛重開過又壞：有別支就換");
        t.last = Instant::now().checked_sub(AGAIN + HELPED);
        assert!(t.worth(), "好了一陣子才又壞");
        t.again();
        t.last = Instant::now().checked_sub(HELPED);
        t.heard();
        assert!(!t.left(), "太久才有聲音，不是重開的功勞");
        t.again();
        t.heard();
        assert!(t.n == TIMES && !t.left());
    }

    /// 重開後他放開靜音，通話收音和對照的那支差一點才都有聲音：不要再開一次，剛講的那句會少一截
    // mutation：不看這支自己是不是一直 0 → 多開一次
    #[test]
    fn 放開靜音時兩支差一點回來_不再重開() {
        static OPENED: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
        /// 重開的那一刻
        static T: [OnceLock<Instant>; 4] = [const { OnceLock::new() }; 4];
        fn since(i: usize) -> u128 {
            T[i].get().map_or(0, |t| t.elapsed().as_millis())
        }
        /// 1 秒多起靜音，重開 `AT` 毫秒後才又有聲音
        fn call<const I: usize, const AT: u128>(
            buf: Arc<Mutex<Vec<f32>>>,
        ) -> Result<Opened, String> {
            if OPENED[I].fetch_add(1, Ordering::SeqCst) == 0 {
                return feed_by(buf, |at| if at < 75 { 0.003 } else { 0. });
            }
            T[I].get_or_init(Instant::now);
            feed_by(buf, |_| if since(I) >= AT { 0.003 } else { 0. })
        }
        fn side<const I: usize, const AT: u128>(
            buf: Arc<Mutex<Vec<f32>>>,
        ) -> Result<Opened, String> {
            feed_by(buf, |_| if since(I) >= AT { 0.003 } else { 0. })
        }
        let _one = lock(&ONE);
        closed();
        let she = Hers::Speaking;
        let all = [
            run_with(
                |b, _, _, _| call::<0, 2650>(b),
                |b, _, _| side::<0, 2710>(b),
                she,
            ),
            run_with(
                |b, _, _, _| call::<1, 2800>(b),
                |b, _, _| side::<1, 2860>(b),
                she,
            ),
            run_with(
                |b, _, _, _| call::<2, 2800>(b),
                |b, _, _| side::<2, 3200>(b),
                she,
            ),
            run_with(
                |b, _, _, _| call::<3, 2800>(b),
                |b, _, _| side::<3, 2800>(b),
                she,
            ),
        ];
        let until = Instant::now() + Duration::from_secs(10);
        while T.iter().any(|t| t.get().is_none()) {
            assert!(Instant::now() < until, "沒有重開");
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(1500));
        assert!(all.iter().all(|(t, _)| t.dead()), "靜音時");
        std::thread::sleep(Duration::from_millis(3500));
        assert!(all.iter().all(|(t, _)| !t.dead()), "放開之後");
        let opened = OPENED.each_ref().map(|n| n.load(Ordering::SeqCst));
        assert_eq!(opened, [2; 4]);
        drop(all);
        closed();
    }

    /// 通話收音重開後半秒又壞、他一直在講：馬上換一般的，不要再等 [`AGAIN`]
    // mutation：先重開試試不看剛重開過 → 開三次以上；重開時不把 again 拿掉 → 聽不到他
    #[test]
    fn 重開又壞_他在講就換一般麥克風() {
        static OPENED: AtomicUsize = AtomicUsize::new(0);
        let _one = lock(&ONE);
        closed();
        let (t, _) = run_with(
            |b, _, _, _| {
                let n = match OPENED.fetch_add(1, Ordering::SeqCst) {
                    0 => 50,
                    _ => 25,
                };
                feed_by(b, move |at| if at < n { 0.003 } else { 0. })
            },
            |b, _, _| feed_by(b, |_| 0.05),
            Hers::Quiet,
        );
        let until = Instant::now() + Duration::from_secs(10);
        while t.why() != MUTED {
            assert!(Instant::now() < until, "沒有換");
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(OPENED.load(Ordering::SeqCst), 2);
        assert!(t.level() > 0.0025 && !t.dead());
        drop(t);
        closed();
    }

    /// 只有對照的那支聽得到底噪，之後整支靜音：一樣要說、重開一次
    // mutation：對照的有過聲音就一直算好 → 不說；對照的底噪不算 → 不說
    #[test]
    fn 對照著的時候才靜音也要說() {
        static OPENED: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
        let _one = lock(&ONE);
        closed();
        let (t, _) = run_with(
            |b, _, _, _| {
                let first = OPENED[0].fetch_add(1, Ordering::SeqCst) == 0;
                // 一直很大聲，沒有連著 1 秒的底噪
                feed_by(b, move |at| if first && at < 50 { 0.05 } else { 0. })
            },
            |b, _, _| {
                let first = OPENED[1].fetch_add(1, Ordering::SeqCst) == 0;
                feed_by(b, move |at| if first && at < 100 { 0.003 } else { 0. })
            },
            Hers::Speaking,
        );
        let until = Instant::now() + Duration::from_secs(10);
        while !t.dead() {
            assert!(Instant::now() < until, "沒有說");
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(3000));
        assert!(t.dead());
        assert_eq!(OPENED[0].load(Ordering::SeqCst), 2);
        drop(t);
        closed();
    }

    /// 系統說按到靜音：沒聽過底噪也直接說、不重開。說沒聲音的同時他按了結束：不再開麥克風
    // mutation：不看系統說的 → 第一段等不到；重開前不看結束了沒 → 第二段開兩次
    #[test]
    fn 按了靜音直接說_按了結束不重開() {
        static OPENED: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
        static LIVE: Mutex<Option<Arc<Live>>> = Mutex::new(None);
        let _one = lock(&ONE);
        closed();
        let no_call: Call = |_, _, _, _| Err("這台沒有".into());
        let open = |plain: Plain, muted: fn() -> Option<bool>| {
            let (tx, t) = Talk::with(Live::open(false, &Slips::default()), false);
            *lock(&LIVE) = Some(t.live.clone());
            let os = System {
                muted,
                ..fake(no_call, plain)
            };
            t.run(tx, None, Slips::default(), os);
            t
        };
        let t = open(
            |b, _, _| {
                OPENED[0].fetch_add(1, Ordering::SeqCst);
                feed_by(b, |at| if at < 25 { 0.05 } else { 0. })
            },
            || Some(true),
        );
        std::thread::sleep(Duration::from_millis(4500));
        assert!(t.dead() && t.dead_note().contains("被按成靜音了"));
        assert_eq!(OPENED[0].load(Ordering::SeqCst), 1);
        drop(t);
        closed();
        let t = open(
            |b, _, _| {
                OPENED[1].fetch_add(1, Ordering::SeqCst);
                feed_by(b, |at| if at < 60 { 0.003 } else { 0. })
            },
            || {
                if let Some(l) = &*lock(&LIVE) {
                    l.end();
                }
                None
            },
        );
        // 等它開起來、自己關掉（`t` 還留著）
        std::thread::sleep(Duration::from_millis(500));
        closed();
        drop(t);
        assert_eq!(OPENED[1].load(Ordering::SeqCst), 1);
        *lock(&LIVE) = None;
    }

    /// 換過去時他正在講：換之前講的那段也要送去聽寫
    // mutation：換過去不接 kept → 只剩後半句
    #[test]
    fn 換麥克風時正在講的那句不少一截() {
        let _one = lock(&ONE);
        closed();
        // 對照的開了之後講 1 秒
        let voice: Plain = |buf, _, _| feed_by(buf, |at| if at < 50 { 0.05 } else { 0.001 });
        let (t, _) = run_with(|buf, _, _, _| feed(buf, 0), voice, Hers::Quiet);
        let until = Instant::now() + Duration::from_secs(8);
        let n = loop {
            match t.next() {
                Some(Mic::Event(Event::Send(n))) => break n,
                Some(Mic::Stopped(why)) => panic!("{why}"),
                _ => assert!(Instant::now() < until, "沒有送去聽寫"),
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let long = Mutex::new(0.);
        t.live.say(n, "", |wav| {
            let loud = (wav[44..].as_chunks::<2>().0.iter())
                .filter(|&&b| i16::from_le_bytes(b).unsigned_abs() > 1000)
                .count();
            *lock(&long) = loud as f32 / speech::LISTEN_RATE as f32;
            Ok(Some("好".into()))
        });
        assert!(*lock(&long) > 0.9, "只剩 {} 秒", lock(&long));
        drop(t);
        closed();
    }

    /// 換過去時他剛講的那段接得上，她念的不接
    #[test]
    fn 對照的麥克風_只留他剛講的() {
        let buf: Arc<Mutex<Vec<f32>>> = Arc::default();
        let mut s = Side {
            stream: Box::new(()),
            rate: 16_000,
            ch: 1,
            buf: buf.clone(),
            lost: Arc::default(),
            kept: Vec::new(),
            floor: LOUD,
            talked: 0.,
            heard: false,
            last: Instant::now(),
            quiet: Floor::default(),
        };
        let put = |s: &mut Side, v: f32, hers: bool| {
            lock(&buf).extend((0..1600).map(|i| if i % 2 == 0 { v } else { -v }));
            s.hear(hers)
        };
        assert!((0..20).all(|_| !put(&mut s, 0.2, true)));
        assert!(s.kept.is_empty(), "她念的不留");
        // 咳一聲、敲一下：斷斷續續的不算
        for _ in 0..20 {
            assert!(!put(&mut s, 0.05, false));
            assert!((0..3).all(|_| !put(&mut s, 0.001, false)));
        }
        assert_eq!(s.kept.len(), 32_000, "只留 2 秒");
        assert!((0..4).all(|_| !put(&mut s, 0.05, false)));
        assert!(put(&mut s, 0.05, false));
        // 講得小聲也算：跟這支安靜時（0.001）比
        s.talked = 0.;
        assert!((0..4).all(|_| !put(&mut s, 0.008, false)));
        assert!(put(&mut s, 0.008, false));
        // 吵的地方一直是這麼大聲：不是在講
        (s.floor, s.talked) = (0.008, 0.);
        assert!((0..20).all(|_| !put(&mut s, 0.008, false)));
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
        t.run(tx, echo, slips, fake(call, plain));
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
        t.run(tx, echo, slips, fake(call, plain));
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
            t.run(
                tx,
                None,
                slips,
                System {
                    plain,
                    sound,
                    ..SYSTEM
                },
            );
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
