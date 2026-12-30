//! 念稿播放、麥克風（cpal：Mac CoreAudio、Windows WASAPI）。音訊串流不能跨執行緒，各自一條執行緒擁有它。
//! 念稿一句一句拿 audio/L16，邊收邊播，播放中的音量（RMS）給人物的嘴。連後端由 App 給函式（[`Open`]），
//! 這裡不連網、沒有金鑰、不寫檔、不寫 log。麥克風（`mic`）要開 `mic` 這個 feature 才編。
//! 兩個 App 都不出 Linux 版：Linux 不連 cpal（要系統的 ALSA），只有不出聲的那條能跑，給測試用。
//! 2026-12-26 從 nook `5efe775` 的 nook-desktop voice.rs 搬來，之前的歷史在 nook。

use std::collections::VecDeque;
use std::io::Read;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(feature = "mic")]
pub mod echo;
#[cfg(feature = "mic")]
#[cfg_attr(target_os = "linux", path = "no_input.rs")]
mod input;
#[cfg(feature = "mic")]
pub mod mic;
#[cfg(feature = "mic")]
mod mic_busy;
#[cfg_attr(target_os = "linux", path = "no_out.rs")]
mod out;
#[cfg(feature = "mic")]
pub mod seat;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 換取樣率，一段一段接（上一段最後幾個樣本留著接下一段）。照頻率算，不用直線連：直線連 24kHz→48kHz 時，
/// ㄙ、ㄕ 這種高音會多出一份差不多大聲的雜音，聽起來沙沙的
struct Resample {
    step: f64,
    /// 下一個樣本在 `had` 的哪裡
    pos: f64,
    had: Vec<f32>,
    /// 落在兩個樣本中間的哪裡（[`PHASES`] 等分），前後各 [`SIDE`] 個樣本各占多少
    taps: Vec<[f32; SIDE * 2]>,
}

/// 前後各看幾個樣本、兩個樣本中間分幾份
const SIDE: usize = 16;
const PHASES: usize = 512;

impl Resample {
    fn new(from: u32, to: u32) -> Resample {
        use std::f64::consts::PI;
        // 變低時先濾掉放不下的高音
        let cut = (to as f64 / from as f64).min(1.0);
        let taps = (0..PHASES).map(|p| {
            let one = |i: usize| {
                let x = i as f64 - (SIDE - 1) as f64 - p as f64 / PHASES as f64;
                let a = PI * x * cut;
                let sinc = if a == 0.0 { 1.0 } else { a.sin() / a };
                sinc * (0.5 + 0.5 * (PI * x / (SIDE + 1) as f64).cos())
            };
            let all: f64 = (0..SIDE * 2).map(one).sum();
            std::array::from_fn(|i| (one(i) / all) as f32)
        });
        Resample {
            step: from as f64 / to as f64,
            pos: SIDE as f64,
            had: vec![0.0; SIDE],
            taps: taps.collect(),
        }
    }

    fn run(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.had.extend_from_slice(input);
        while self.pos as usize + SIDE < self.had.len() {
            let mid = self.pos as usize;
            let taps = &self.taps[((self.pos - mid as f64) * PHASES as f64) as usize];
            let near = &self.had[mid + 1 - SIDE..=mid + SIDE];
            out.push(near.iter().zip(taps).map(|(a, b)| a * b).sum());
            self.pos += self.step;
        }
        let old = (self.pos as usize - SIDE).min(self.had.len());
        self.had.drain(..old);
        self.pos -= old as f64;
    }

    /// 收完了：最後那幾個樣本也放出去
    fn end(&mut self, out: &mut Vec<f32>) {
        self.run(&[0.0; SIDE], out);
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
    /// 有人要聽喇叭真的放出去的（[`Tap`]）：暫停、沒在播都照放出去的記
    /// 只記給最後來聽的那份（號碼對得上的）
    tap: Option<(u64, Vec<f32>)>,
    /// 要小聲幾成（0 是平常，一直聊的麥克風給的）、放到這個樣本時小了幾成
    less: f32,
    soft: f32,
    /// 最後那句還在收；先存著，還沒開始放（[`LEAD_S`]）；念到一半沒聲音可放幾次
    more: bool,
    hold: bool,
    gaps: u32,
    /// 上一個真的放出去的樣本、停的地方還沒滑完的、開頭滑上來滑到幾成；上次問之後放了多少（[`Play::loud`]）
    last: f32,
    tail: f32,
    rise: f32,
    sum: (f32, usize),
}

/// 停住和再開始的地方用這麼久滑過去
const EDGE_S: f32 = 0.005;

/// 變小聲、放回來都用這麼久滑過去，不會喀一聲
const SLIDE_S: f32 = 0.01;

/// 一句剛開始、念到一半聲音晚到了：先存這麼久再放，不會一個字一個字斷；整句收完了就不等
const LEAD_S: f32 = 0.3;

/// [`Tap`] 最多積幾個（48kHz 約 2 秒）：沒人來拿就丟
const TAP_MAX: usize = 96_000;

impl Play {
    /// 排著的都不要（喇叭還是同一個，取樣率、現在多小聲留著）
    fn clear(&mut self) {
        *self = Play {
            rate: self.rate,
            tap: self.tap.take(),
            less: self.less,
            soft: self.soft,
            gaps: self.gaps,
            last: self.last,
            tail: self.tail,
            rise: self.rise,
            sum: self.sum,
            ..Play::default()
        };
    }

    /// 還在收的那句又來一塊
    fn feed(&mut self, tag: u64, s: &[f32]) {
        if !self.more {
            (self.more, self.hold) = (true, self.is_empty());
        }
        self.push(tag, s);
    }

    /// 那句收完了（或不收了）
    fn fed(&mut self) {
        (self.more, self.hold) = (false, false);
    }

    /// 真的放出去的那個樣本：停住、晚到、停掉的地方滑下去，再開始滑上來，不會喀一聲
    fn sound(&mut self) -> f32 {
        let step = 1.0 / (self.rate.max(8000) as f32 * EDGE_S);
        let s = self.pop();
        if s.is_none() && self.rise > 0.0 {
            (self.tail, self.rise) = (self.last, 0.0);
        }
        self.tail *= 1.0 - step * 4.0;
        if self.tail.abs() < 1e-4 {
            self.tail = 0.0;
        }
        self.last = self.tail;
        if let Some(s) = s {
            self.rise = (self.rise + step).min(1.0);
            self.last += s * self.rise;
        }
        self.last = self.last.clamp(-1.0, 1.0);
        self.sum = (self.sum.0 + self.last * self.last, self.sum.1 + 1);
        self.last
    }

    /// 上次問之後放了多大聲（RMS）
    #[cfg(feature = "mic")]
    fn loud(&mut self) -> f32 {
        let (sum, n) = std::mem::take(&mut self.sum);
        (sum / n.max(1) as f32).sqrt()
    }

    fn push(&mut self, tag: u64, s: &[f32]) {
        match self.parts.back_mut() {
            Some((t, b)) if *t == tag => b.extend(s.iter().copied()),
            _ => self.parts.push_back((tag, s.iter().copied().collect())),
        }
    }

    /// 喇叭要下一個樣本；沒得放是 `None`（放靜音）
    fn pop(&mut self) -> Option<f32> {
        let step = 1.0 / (self.rate.max(8000) as f32 * SLIDE_S);
        self.soft += (self.less - self.soft).clamp(-step, step);
        let s = self.take().map(|s| s * (1.0 - self.soft));
        if let Some((_, t)) = &mut self.tap {
            if t.len() >= TAP_MAX {
                t.clear();
            }
            t.push(s.unwrap_or(0.0));
        }
        s
    }

    fn take(&mut self) -> Option<f32> {
        if self.paused {
            return None;
        }
        if self.hold {
            let have: usize = self.parts.iter().map(|p| p.1.len()).sum();
            if (have as f32) < self.rate as f32 * LEAD_S {
                return None;
            }
            self.hold = false;
        }
        loop {
            let Some((_, b)) = self.parts.front_mut() else {
                if self.more {
                    self.hold = true;
                    self.gaps += 1;
                }
                return None;
            };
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
    /// 已經解好的單聲道 s16（Wiki 朗讀）
    Pcm(u64, u32, Vec<u8>),
}

/// 跟後端拿一句的聲音（哪位老師、那一句）：取樣率和 s16le 單聲道，一路收一路放。每次要念才叫，連線那時才拿。
/// 錯誤是給人看的原因；`None` 是 401，要走登入過期
/// 每句在自己的執行緒叫（前一句卡著也叫得到下一句），所以要 `Sync`
pub type Open = Box<dyn Fn(Option<&str>, &str) -> Got + Send + Sync>;
pub type Got = Result<(u32, Box<dyn Read + Send>), Option<String>>;

/// 一句的聲音一塊一塊來：取樣率先到，再來是 s16le；送的那頭放掉就是收完了
enum Piece {
    Rate(u32),
    Bytes(Vec<u8>),
    Fail(Option<String>),
}

/// 等下一塊時多久看一次「停了沒」
const LOOK: Duration = Duration::from_millis(20);

/// 聲音來到一半這麼久沒有下一塊，就當它斷了
const STALL: Duration = Duration::from_secs(15);
/// 停掉的那句這麼久沒有下一塊，就不等它了：要重聽的重新拿
const STALE: Duration = Duration::from_secs(3);

/// 在自己的執行緒拿一句的聲音。沒人收了（這頭放掉）就在下一塊停；後端卡住時卡的是這條，不是念稿那條
fn fetch(get: impl FnOnce() -> Got + Send + 'static) -> mpsc::Receiver<Piece> {
    let (tx, rx) = mpsc::sync_channel(64);
    std::thread::spawn(move || {
        let mut body = match get() {
            Ok((rate, body)) => {
                if tx.send(Piece::Rate(rate)).is_err() {
                    return;
                }
                body
            }
            Err(e) => {
                let _ = tx.send(Piece::Fail(e));
                return;
            }
        };
        let mut raw = [0u8; 8192];
        loop {
            let piece = match body.read(&mut raw) {
                Ok(0) => return,
                Ok(n) => Piece::Bytes(raw[..n].to_vec()),
                Err(e) => Piece::Fail(Some(format!("念稿斷了：{e}"))),
            };
            let end = matches!(piece, Piece::Fail(_));
            if tx.send(piece).is_err() || end {
                return;
            }
        }
    });
    rx
}

/// 第幾輪、那時的喇叭
type Began = (u64, Option<out::DeviceId>);

/// 這一輪排著還沒拿完的句數；停掉的那一輪不算（那句可能還卡在後端）
#[derive(Default)]
struct Waiting(u64, usize);

impl Waiting {
    fn add(&mut self, round: u64) {
        if self.0 != round {
            *self = Waiting(round, 0);
        }
        self.1 += 1;
    }

    fn done(&mut self, round: u64) {
        if self.0 == round {
            self.1 = self.1.saturating_sub(1);
        }
    }
}

/// 念稿：`say` 排一句，`stop` 全部停（插話）。`level` 是正在播的音量
pub struct Speaker {
    tx: mpsc::Sender<Cmd>,
    /// 每 stop 一次加一，舊的句子不念
    round: Arc<AtomicU64>,
    queue: Arc<Mutex<Play>>,
    level: Arc<AtomicU32>,
    waiting: Arc<Mutex<Waiting>>,
    /// 念不出來的原因（503 這類），畫面拿走就清；裡面是 None 表示 401（要走登入過期）
    error: Arc<Mutex<Option<Option<String>>>>,
    /// 這一輪（[`Speaker::stop`] 之後算新的）的喇叭：[`Speaker::expect`] 那時的，沒叫就是排第一句時的
    began: Mutex<Option<Began>>,
    /// 換過喇叭的那一輪：插回去也算換過
    left: AtomicU64,
    silent: bool,
}

impl Speaker {
    /// `silent`：測試用，不開喇叭，照時間把聲音丟掉
    pub fn new(open: Open, silent: bool) -> Speaker {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let s = Speaker {
            tx,
            round: Arc::default(),
            queue: Arc::default(),
            level: Arc::default(),
            waiting: Arc::default(),
            error: Arc::default(),
            began: Mutex::default(),
            left: AtomicU64::new(u64::MAX),
            silent,
        };
        let (round, queue, level, waiting, error) = (
            s.round.clone(),
            s.queue.clone(),
            s.level.clone(),
            s.waiting.clone(),
            s.error.clone(),
        );
        let open = Arc::new(open);
        std::thread::spawn(move || {
            let mut out: Option<(Option<out::Stream>, u32)> = None;
            // 開著的是哪個喇叭
            let mut device = None;
            // 最近念過的幾句（已換成輸出取樣率）：暫停後繼續、重聽這句不用再叫一次念稿
            let mut said = Said::new();
            // 讀停掉那句時先拿出來看的下一個命令
            let mut next: Option<Cmd> = None;
            // 停掉的不排：拿著鎖看，不然 stop 剛清掉又排進去，會再放出一段
            let put = |r: u64, tag: u64, s: &[f32]| {
                let mut q = lock(&queue);
                if r == round.load(Ordering::SeqCst) {
                    q.push(tag, s);
                }
            };
            let feed = |r: u64, tag: u64, s: &[f32]| {
                let mut q = lock(&queue);
                if r == round.load(Ordering::SeqCst) {
                    q.feed(tag, s);
                }
            };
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
                    // 換了喇叭（插拔耳機）：沒在播的時候重開一次
                    let now = if silent { None } else { out::now() };
                    let moved = device != now;
                    if out.is_none() || (moved && lock(&queue).is_empty()) {
                        out = None;
                        let got = output_stream(queue.clone(), level.clone(), silent);
                        out = Some(got.map_err(Some)?);
                        device = now;
                    }
                    let rate_out = out.as_ref().map_or(48_000, |o| o.1);
                    lock(&queue).rate = rate_out;
                    let key = match &cmd {
                        Cmd::Say(_, who, text, _) => Some((who.clone(), text.clone())),
                        Cmd::Pcm(..) => None,
                    };
                    if let Some(hit) = key.as_ref().and_then(|k| said.iter().find(|(x, _)| x == k))
                    {
                        put(r, tag, &hit.1);
                        return Ok(());
                    }
                    let pieces = match cmd {
                        Cmd::Say(_, who, text, _) => {
                            let open = open.clone();
                            fetch(move || open(who.as_deref(), &text))
                        }
                        Cmd::Pcm(_, rate, pcm) => {
                            fetch(move || Ok((rate, Box::new(std::io::Cursor::new(pcm)))))
                        }
                    };
                    // 取樣率到了才有
                    let mut rs: Option<Resample> = None;
                    let mut fed = Instant::now();
                    let mut odd: Option<u8> = None;
                    let mut pcm = Vec::new();
                    let mut buf = Vec::new();
                    // 存起來的聲音；超過 SAID_SECS 秒就不存
                    let mut all = Some(Vec::new());
                    loop {
                        let got = pieces.recv_timeout(LOOK);
                        let live = r == round.load(Ordering::SeqCst);
                        if live && rs.is_some() && got.is_err() && fed.elapsed() > STALL {
                            return Err(Some("念稿停住了，先看字".into()));
                        }
                        // 被停掉的：還沒有下一個命令（暫停中）或下一個是同一句（繼續），就收完存起來給它播，
                        // 後端反正在算；換了別句、Wiki 的聲音、太長存不了、它自己卡住了，就丟掉
                        if !live {
                            if next.is_none() {
                                next = rx.try_recv().ok();
                            }
                            let same = match (&next, &key) {
                                (None, Some(_)) => true,
                                (Some(Cmd::Say(_, w, t, _)), Some((kw, kt))) => {
                                    w == kw && t == kt && fed.elapsed() < STALE
                                }
                                _ => false,
                            };
                            if !same || all.is_none() {
                                return Ok(());
                            }
                        }
                        let raw = match got {
                            Ok(Piece::Bytes(b)) => b,
                            Ok(Piece::Rate(rate)) => {
                                rs = Some(Resample::new(rate, rate_out));
                                fed = Instant::now();
                                continue;
                            }
                            Ok(Piece::Fail(e)) => return Err(e),
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => {
                                if let Some(rs) = &mut rs {
                                    buf.clear();
                                    rs.end(&mut buf);
                                    if let Some(a) = all.as_mut() {
                                        a.extend_from_slice(&buf);
                                    }
                                    feed(r, tag, &buf);
                                }
                                if let (Some(k), Some(all)) = (key, all) {
                                    if said.len() >= SAID_MAX {
                                        said.pop_front();
                                    }
                                    said.push_back((k, all));
                                }
                                return Ok(());
                            }
                        };
                        fed = Instant::now();
                        let Some(rs) = &mut rs else { continue };
                        let mut bytes: Vec<u8> = odd.take().into_iter().collect();
                        bytes.extend_from_slice(&raw);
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
                        feed(r, tag, &buf);
                    }
                })();
                lock(&queue).fed();
                // 已經停掉的那句出錯不算：不然它會把接著排的句子（暫停後繼續）一起取消
                // （拿著鎖看：跟 stop 清掉它的那下不會錯過）
                let mut error = lock(&error);
                if let (Err(e), true) = (res, r == round.load(Ordering::SeqCst)) {
                    *error = Some(e);
                    // 一句念不出來，後面的也不念了（多半 GPU 掛了），字照常看
                    round.fetch_add(1, Ordering::SeqCst);
                }
                drop(error);
                // 原因放好了才算念完：看到不在念了才來拿原因的，不會撲空
                lock(&waiting).done(r);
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

    /// 他剛問了一句，等一下要念：記下現在的喇叭。等她開口前耳機拔掉的，第一句也不能從喇叭放出來
    /// （[`Speaker::moved`]）。這一輪記過了就不動
    pub fn expect(&self) {
        let round = self.round.load(Ordering::SeqCst);
        let mut b = lock(&self.began);
        if b.as_ref().is_none_or(|b| b.0 != round) {
            *b = Some((round, if self.silent { None } else { out::now() }));
        }
    }

    fn say_tagged(&self, tutor: Option<String>, text: String, tag: u64) {
        self.expect();
        // 上課的一句可能超過念稿上限：切開排著念
        for part in common_voice::speech::chunks(&text) {
            self.send(|r| Cmd::Say(r, tutor.clone(), part, tag));
        }
    }

    /// 播一段解好的聲音（單聲道 s16le 位元組）；跟念稿排同一條
    pub fn play(&self, rate: u32, pcm: Vec<u8>) {
        self.expect();
        self.send(|r| Cmd::Pcm(r, rate, pcm));
    }

    fn send(&self, cmd: impl FnOnce(u64) -> Cmd) {
        let r = self.round.load(Ordering::SeqCst);
        lock(&self.waiting).add(r);
        if self.tx.send(cmd(r)).is_err() {
            lock(&self.waiting).done(r);
        }
    }

    /// 插話、登出：排著的不念，正在播的馬上停；停之前念不出來、還沒拿走的原因也不說了
    pub fn stop(&self) {
        {
            let mut error = lock(&self.error);
            self.round.fetch_add(1, Ordering::SeqCst);
            *error = None;
        }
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
        let round = self.round.load(Ordering::SeqCst);
        let more = matches!(*lock(&self.waiting), Waiting(r, n) if r == round && n > 0);
        more || !lock(&self.queue).is_empty()
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// 這一輪他問了（[`Speaker::expect`]）、或開始念之後喇叭換了（耳機拔掉、藍牙斷了）：接著念會從喇叭放出來，App 要停。
    /// 兩句中間的空檔拔掉也算；[`Speaker::stop`] 之後重新算。排下一句之前也要先看，不然那句會放出來
    pub fn moved(&self) -> bool {
        let round = self.round.load(Ordering::SeqCst);
        if self.left.load(Ordering::SeqCst) == round {
            return true;
        }
        if self.silent {
            return false;
        }
        let began = lock(&self.began).clone();
        let moved = matches!(began, Some((r, d)) if r == round && d != out::now());
        if moved {
            self.left.store(round, Ordering::SeqCst);
        }
        moved
    }

    /// 測試用：當作耳機拔掉了；這一輪還沒記下喇叭就看不出來，跟真的一樣
    pub fn unplug(&self) {
        let round = self.round.load(Ordering::SeqCst);
        if lock(&self.began).as_ref().is_some_and(|b| b.0 == round) {
            self.left.store(round, Ordering::SeqCst);
        }
    }

    /// 念到一半聲音晚到、停下來等的，到現在幾次：0 才是從頭到尾順的
    pub fn gaps(&self) -> u32 {
        lock(&self.queue).gaps
    }

    pub fn take_error(&self) -> Option<Option<String>> {
        lock(&self.error).take()
    }
}

/// 聽 [`Speaker`] 真的交給喇叭的聲音（給回音消除）；丟掉就不再記
#[cfg(feature = "mic")]
struct Tap(Arc<Mutex<Play>>, u64);

#[cfg(feature = "mic")]
impl Tap {
    fn new(s: &Speaker) -> Tap {
        static N: AtomicU64 = AtomicU64::new(0);
        let id = N.fetch_add(1, Ordering::Relaxed);
        lock(&s.queue).tap = Some((id, Vec::new()));
        Tap(s.queue.clone(), id)
    }

    /// 上次之後放出去的、喇叭的取樣率（還沒開過是 0）
    fn take(&self) -> (Vec<f32>, u32) {
        let mut q = lock(&self.0);
        let mine = q.tap.as_mut().filter(|t| t.0 == self.1);
        let s = mine.map(|t| std::mem::take(&mut t.1));
        (s.unwrap_or_default(), q.rate)
    }
}

#[cfg(feature = "mic")]
impl Drop for Tap {
    fn drop(&mut self) {
        // 前一份聊天收尾得晚：新的那份已經在聽，不能關掉它的
        lock(&self.0).tap.take_if(|t| t.0 == self.1);
    }
}

/// 一直聊的那支麥克風叫 [`Speaker`] 小聲一點；丟掉（聊完、麥克風壞了）就還原
#[cfg(feature = "mic")]
struct Soft(Arc<Mutex<Play>>);

#[cfg(feature = "mic")]
impl Soft {
    /// `less` 見 [`common_voice::live::Heard::less`]
    fn set(&self, less: u8) {
        lock(&self.0).less = f32::from(less.min(100)) / 100.0;
    }

    /// 上次問之後喇叭放了多大聲（給 [`common_voice::live::Live::played`]）
    fn loud(&self) -> f32 {
        lock(&self.0).loud()
    }
}

#[cfg(feature = "mic")]
impl Drop for Soft {
    fn drop(&mut self) {
        self.set(0);
    }
}

/// 喇叭：從 queue 拿單聲道 f32，每個聲道放一樣的；這一段的 RMS 放進 level
fn output_stream(
    queue: Arc<Mutex<Play>>,
    level: Arc<AtomicU32>,
    silent: bool,
) -> Result<(Option<out::Stream>, u32), String> {
    if silent {
        let queue = Arc::downgrade(&queue);
        std::thread::spawn(move || {
            // 照鐘算放到哪：每圈固定放 20 毫秒的話，睡過頭就比真的喇叭慢，跟麥克風越差越多
            let (since, mut played) = (Instant::now(), 0);
            while let Some(q) = queue.upgrade() {
                {
                    let mut q = lock(&q);
                    let to = (since.elapsed().as_secs_f64() * 48_000.0) as usize;
                    for _ in played..to {
                        q.sound();
                    }
                    played = to;
                }
                drop(q);
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        return Ok((None, 48_000));
    }
    out::open(queue, level).map(|(s, rate)| (Some(s), rate))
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
        // 24k → 48k 兩倍，收完了一個都不少
        r.end(&mut parts);
        assert_eq!(parts.len(), 480);
    }

    // mutation：換成兩點連直線 → 多出來的那份跟原本差不多大聲
    #[test]
    fn 高音換取樣率後不會多出雜音() {
        use std::f64::consts::PI;
        for (to, hz, ghost) in [(48_000, 8000.0, 16_000.0), (44_100, 9000.0, 15_000.0)] {
            let x: Vec<f32> = (0..24_000)
                .map(|i| (i as f64 / 24_000.0 * hz * 2.0 * PI).sin() as f32 * 0.5)
                .collect();
            let mut y = Vec::new();
            Resample::new(24_000, to).run(&x, &mut y);
            let y = &y[1000..];
            let loud = |hz: f64| {
                let (mut c, mut s) = (0.0, 0.0);
                for (i, &v) in y.iter().enumerate() {
                    let a = i as f64 / to as f64 * hz * 2.0 * PI;
                    (c, s) = (c + v as f64 * a.cos(), s + v as f64 * a.sin());
                }
                c.hypot(s) * 2.0 / y.len() as f64
            };
            assert!((loud(hz) - 0.5).abs() < 0.02, "{to}：原本的 {}", loud(hz));
            assert!(loud(ghost) < 0.005, "{to}：多出來的 {}", loud(ghost));
        }
    }

    /// 一塊一塊來（每塊幾秒、隔幾毫秒到），整句放出去的
    fn heard(parts: &[(f32, usize)]) -> (Vec<f32>, u32) {
        let mut q = Play {
            rate: 48_000,
            ..Play::default()
        };
        let wave = |at: usize, n: usize| -> Vec<f32> {
            (at..at + n)
                .map(|i| (i as f32 * 0.03).cos() * 0.8)
                .collect()
        };
        let (mut out, mut at) = (Vec::new(), 0);
        for &(secs, wait) in parts {
            (0..wait * 48).for_each(|_| out.push(q.sound()));
            let n = (secs * 48_000.0) as usize;
            q.feed(1, &wave(at, n));
            at += n;
        }
        q.fed();
        while !q.is_empty() {
            out.push(q.sound());
        }
        (0..2000).for_each(|_| out.push(q.sound()));
        (out, q.gaps)
    }

    fn jump(s: &[f32]) -> f32 {
        s.windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max)
    }

    // mutation：feed 不設 hold（一來就放）→ 斷一次；sound 直接回 pop → 喀一聲
    #[test]
    fn 第二塊晚一點到也不斷_真的晚到就滑下去_不喀一聲() {
        // 量到的：第一塊 0.17 秒，第二塊晚到 0.25 秒
        let (s, gaps) = heard(&[(0.17, 0), (0.4, 250), (0.4, 100), (0.4, 100)]);
        assert_eq!(gaps, 0);
        assert!(jump(&s) < 0.03, "{}", jump(&s));
        // 真的停了 1 秒：斷一次，接回來前先存一段
        let (s, gaps) = heard(&[(0.4, 0), (0.1, 1000), (0.1, 90), (0.4, 90)]);
        assert_eq!(gaps, 1);
        assert!(jump(&s) < 0.03, "{}", jump(&s));
        assert_eq!(s[s.len() - 1], 0.0);
    }

    // 短句不到 0.3 秒，收完了就放
    #[test]
    fn 很短的一句收完就放() {
        let (s, gaps) = heard(&[(0.1, 0)]);
        assert!(gaps == 0 && s.len() < 4800 + 2001);
    }

    // mutation：clear 不留 last、rise → 停的時候喀一聲
    #[test]
    fn 停和暫停和接下一句都不喀一聲() {
        let mut q = Play {
            rate: 48_000,
            ..Play::default()
        };
        let mut out = Vec::new();
        let mut run = |q: &mut Play, n: usize| (0..n).for_each(|_| out.push(q.sound()));
        q.push(1, &[0.8; 9600]);
        run(&mut q, 2000);
        q.paused = true;
        run(&mut q, 50);
        q.paused = false;
        run(&mut q, 2000);
        q.clear();
        run(&mut q, 20);
        q.push(2, &[-0.8; 2000]);
        run(&mut q, 1500);
        q.paused = true;
        run(&mut q, 5);
        q.clear();
        run(&mut q, 4000);
        assert!(jump(&out) < 0.03, "{}", jump(&out));
        assert!(out.iter().all(|v| v.abs() <= 1.0) && out[out.len() - 1].abs() < 1e-4);
    }

    // mutation：Drop 不看號碼 → 新的那份拿不到她的聲音，整場不能插話
    #[cfg(feature = "mic")]
    #[test]
    fn 前一份晚收尾_不會關掉新的那份() {
        let s = Speaker::new(Box::new(|_, _| Err(None)), true);
        let old = Tap::new(&s);
        let new = Tap::new(&s);
        let put = |v: f32| {
            let mut q = lock(&s.queue);
            q.push(1, &[v]);
            q.pop();
        };
        put(0.5);
        assert!(old.take().0.is_empty());
        drop(old);
        put(0.25);
        assert_eq!(new.take().0, [0.5, 0.25]);
        drop(new);
        assert!(lock(&s.queue).tap.is_none());
    }

    // mutation：pop 不乘 → 沒變小聲；不滑過去（soft = less）→ 相鄰兩個樣本跳太多；tap 記乘之前的 → 回音對不上；
    // clear 不留 → 換一句就突然大聲；Soft 沒有 Drop → 聊完了還是小聲
    #[cfg(feature = "mic")]
    #[test]
    fn 變小聲和放回來都是滑過去的_聊完就還原() {
        let s = Speaker::new(Box::new(|_, _| Err(None)), true);
        let tap = Tap::new(&s);
        let soft = Soft(s.queue.clone());
        let pops = |n: usize| {
            let mut q = lock(&s.queue);
            q.rate = 48_000;
            q.push(1, &vec![1.0; n]);
            (0..n).map(|_| q.pop().unwrap()).collect::<Vec<_>>()
        };
        let mut all = pops(100);
        assert!(all.iter().all(|&v| v == 1.0));
        soft.set(85);
        all.extend(pops(480));
        assert!((all[579] - 0.15).abs() < 1e-3, "10 毫秒就小下來");
        lock(&s.queue).clear();
        all.extend(pops(100));
        assert!((all[679] - 0.15).abs() < 1e-3, "換一句還是小聲");
        drop(soft);
        all.extend(pops(480));
        assert!((all[1159] - 1.0).abs() < 1e-3, "聊完就還原");
        assert!(all.windows(2).all(|w| (w[1] - w[0]).abs() < 0.0025));
        assert_eq!(tap.take().0, all, "給回音消除的是真的放出去的");
    }

    /// 一塊一塊來的聲音：先給第一塊，隔一下再給第二塊
    struct Late(Vec<Vec<u8>>, Duration);

    impl Read for Late {
        fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            std::thread::sleep(self.1);
            let b = self.0.remove(0);
            to[..b.len()].copy_from_slice(&b);
            Ok(b.len())
        }
    }

    /// 經過 [`Speaker`] 念的：`secs` 秒的聲音分兩塊、隔 0.15 秒來。回放出去幾個樣本、斷幾次、第一塊到了有沒有先等
    fn said(secs: f32) -> (usize, u32, bool) {
        let one = vec![0u8; (24_000.0 * secs / 2.0) as usize * 2];
        let wait = Duration::from_millis(150);
        let open = move |_: Option<&str>, _: &str| -> Got {
            Ok((24_000, Box::new(Late(vec![one.clone(); 2], wait))))
        };
        let s = Speaker::new(Box::new(open), true);
        s.say_tag(1, "一".into());
        let until = Instant::now() + Duration::from_secs(5);
        while s.now().is_none() {
            assert!(Instant::now() < until, "沒有收到");
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(60));
        let held = lock(&s.queue).played == 0;
        while s.speaking() {
            assert!(Instant::now() < until, "一直沒放完");
            std::thread::sleep(Duration::from_millis(5));
        }
        let n = lock(&s.queue).played;
        (n, s.gaps(), held)
    }

    // mutation：念完不叫 fed → 短的那句一直沒放完；feed 換成 put（沒先存）→ 沒有等、中間斷一次；收完不叫 rs.end → 少幾個樣本
    #[test]
    fn 念出來的先存一下_短的一句也放得完_一個樣本都不少() {
        assert_eq!(said(0.1), (4_800, 0, true));
        assert_eq!(said(0.2), (9_600, 0, true));
    }

    // mutation：put 不看 round → 停了又排進去一段，還在念
    #[test]
    fn 停掉就不會再放出一段() {
        let open = |_: Option<&str>, _: &str| {
            let pcm = std::io::repeat(1).take(24_000 * 2 * 20);
            Ok((24_000, Box::new(pcm) as Box<dyn Read + Send>))
        };
        let s = Speaker::new(Box::new(open), true);
        for i in 0..100 {
            s.say_tag(1, format!("第 {i} 句"));
            while s.now().is_none() {
                std::thread::yield_now();
            }
            s.stop();
            // 等這句整個收完：停掉那下正在排的也排完了
            while lock(&s.waiting).1 > 0 {
                std::thread::yield_now();
            }
            assert_eq!(s.now(), None, "第 {i} 次");
        }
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

    // mutation：沒在播時不記 → 長度少，回音對不上
    #[test]
    fn 給回音消除的是喇叭真的放出去的() {
        let mut p = Play {
            tap: Some((0, Vec::new())),
            ..Play::default()
        };
        p.push(1, &[0.5; 3000]);
        p.pop();
        p.paused = true;
        p.pop();
        let t = p.tap.clone().unwrap().1;
        assert_eq!(t, [0.5, 0.0]);
        p.clear();
        assert!(p.tap.is_some(), "停掉照樣記");
        for _ in 0..TAP_MAX * 2 {
            p.pop();
        }
        assert!(p.tap.unwrap().1.len() <= TAP_MAX);
    }

    fn until(f: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while !f() {
            assert!(t.elapsed().as_secs() < 5, "等不到");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn 換過喇叭只算在那一輪_停下之後重新算() {
        let s = Speaker::new(
            Box::new(|_, _| Ok((24_000, Box::new(std::io::empty())))),
            true,
        );
        s.say_tag(1, "一".into());
        until(|| !s.speaking());
        assert!(!s.moved());
        s.unplug();
        assert!(s.moved(), "念完了的空檔也算");
        s.stop();
        assert!(!s.moved());
        // 他問了、她還沒開口：耳機拔掉也要知道。mutation：say 自己重記 → 第一句從喇叭放出來
        s.expect();
        s.unplug();
        s.say_tag(2, "一".into());
        assert!(s.moved());
    }

    // mutation：stop 不清 → 停了之後才冒出「念不出來」，蓋掉為什麼停
    #[test]
    fn 停之前念不出來的_停了就不說() {
        let s = Speaker::new(Box::new(|_, _| Err(Some("壞".into()))), true);
        s.say_tag(1, "一".into());
        until(|| !s.speaking());
        s.stop();
        assert_eq!(s.take_error(), None);
        s.say_tag(2, "一".into());
        until(|| !s.speaking());
        assert_eq!(s.take_error(), Some(Some("壞".into())));
    }

    /// 先給一塊聲音、再也不來下一塊的後端
    struct Stuck(bool);
    impl Read for Stuck {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            if std::mem::replace(&mut self.0, true) {
                std::thread::sleep(Duration::from_secs(60));
            }
            b[..64].fill(9);
            Ok(64)
        }
    }

    // mutation：speaking 算到停掉那輪的句子 → 第一個等不到（App 就不跟下一題，字最後一次出來）；
    // 念稿那條自己讀聲音 → 第二個等不到（新的一句沒聲音）
    #[test]
    fn 停掉的那句卡在後端_馬上算停了_下一句照念() {
        for open_stuck in [false, true] {
            let s = Speaker::new(
                Box::new(move |_, t| match t {
                    "卡住" if open_stuck => {
                        std::thread::sleep(Duration::from_secs(60));
                        Err(None)
                    }
                    "卡住" => Ok((48_000, Box::new(Stuck(false)))),
                    _ => Ok((48_000, Box::new(std::io::Cursor::new(vec![9; 48_000])))),
                }),
                true,
            );
            s.say_tag(1, "卡住".into());
            std::thread::sleep(Duration::from_millis(100));
            assert!(s.speaking());
            s.stop();
            assert!(!s.speaking());
            s.say_tag(2, "下一句".into());
            until(|| s.now() == Some(2));
            until(|| !s.speaking());
            assert_eq!(s.take_error(), None);
        }
    }

    // 暫停按繼續（停掉再念同一句）：還在來的那份接著收，不再問一次後端
    #[test]
    fn 停了又念同一句_接著收那一份() {
        struct Slow(usize);
        impl Read for Slow {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                std::thread::sleep(Duration::from_millis(30));
                self.0 += 1;
                // 一塊約 0.04 秒
                let n = if self.0 > 10 { 0 } else { 4096.min(b.len()) };
                b[..n].fill(9);
                Ok(n)
            }
        }
        let asked = Arc::new(AtomicU64::new(0));
        let n = asked.clone();
        let s = Speaker::new(
            Box::new(move |_, _| {
                n.fetch_add(1, Ordering::SeqCst);
                Ok((48_000, Box::new(Slow(0))))
            }),
            true,
        );
        s.say_tag(1, "同一句".into());
        std::thread::sleep(Duration::from_millis(100));
        s.stop();
        s.say_tag(1, "同一句".into());
        until(|| s.now() == Some(1));
        until(|| !s.speaking());
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn 念一句標得出是哪句_停了後面的不去拿_念不出來說原因() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        // 「後面」排進去了才讓「壞」失敗：不然機器快的時候，「後面」算在新的一輪
        let (queued, wait) = std::sync::mpsc::channel();
        let wait = Mutex::new(wait);
        let s = Speaker::new(
            Box::new(move |_, t| {
                lock(&log).push(t.to_string());
                match t {
                    "壞" => {
                        let _ = lock(&wait).recv_timeout(Duration::from_secs(5));
                        Err(Some("現在念不出來".into()))
                    }
                    // 半秒
                    _ => Ok((48_000, Box::new(std::io::Cursor::new(vec![9; 48_000])))),
                }
            }),
            true,
        );
        s.say_tag(7, "第一句".into());
        until(|| s.now() == Some(7));
        assert!(s.speaking() && !s.moved());
        s.stop();
        s.say_tag(8, "壞".into());
        s.say_tag(9, "後面".into());
        queued.send(()).unwrap();
        until(|| !s.speaking());
        assert_eq!(s.take_error(), Some(Some("現在念不出來".into())));
        assert_eq!(*lock(&asked), ["第一句", "壞"]);
    }

    /// 念一段，喇叭真的放出去的（48kHz）；`bodies` 是每一句後端回的 24kHz 聲音
    #[cfg(feature = "mic")]
    fn whole(bodies: Vec<Vec<u8>>) -> (Vec<f32>, u32, Option<Option<String>>) {
        let n = bodies.len() as u64;
        let open: Open = Box::new(move |_, t| {
            let b = bodies[t.trim_end_matches('。').parse::<usize>().unwrap() - 1].clone();
            Ok((24_000, Box::new(std::io::Cursor::new(b))))
        });
        let s = Speaker::new(open, true);
        let tap = Tap::new(&s);
        (1..=n).for_each(|i| s.say_tag(i, format!("{i}。")));
        let mut out = Vec::new();
        while s.speaking() {
            std::thread::sleep(Duration::from_millis(50));
            out.extend(tap.take().0);
        }
        (out, s.gaps(), s.take_error())
    }

    // 念稿偶爾一句回 0 個位元組（#1314）。mutation：空的當成念不出來 → 後面都不念
    #[cfg(feature = "mic")]
    #[test]
    fn 一句沒有聲音_接著念下一句_中間不多停() {
        let tone = |v: i16| -> Vec<u8> { v.to_le_bytes().repeat(4800) };
        let (out, gaps, error) = whole(vec![tone(8000), vec![], tone(-8000)]);
        assert!(error.is_none() && gaps == 0);
        let first = out.iter().rposition(|&v| v > 0.2).unwrap();
        let third = out.iter().position(|&v| v < -0.2).unwrap();
        assert!(
            third > first && third - first < 4800,
            "停了 {} 個樣本",
            third - first
        );
    }
}
