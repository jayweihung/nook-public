//! 一直聊：麥克風開著，從 0.1 秒一塊的聲音切出一句一句，她在念的時候開口就是插話。
//! 切句、送不送、丟不丟在 [`Chat`]（不連網）；[`Live`] 是一次聊天，拿去聽寫、等他真的講完才把字交出去。
//! 播放、麥克風、畫面在各平台。聲音只在記憶體，作廢的、按結束後才回來的都不交出去。
//!
//! 一句的樣子：開口 → 安靜 0.36 秒先送去聽寫（搶時間）→ 安靜 0.7 秒算講完；
//! 中途又開口，先送的那次作廢、整句重送。聽到的字像沒講完（「然後…」）就等到 1.8 秒。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use crate::ear::{Floor, FRAME};
use crate::speech::{rms, wav};
use crate::Fail;

/// 一秒幾格（20 毫秒一格）
const SEC: usize = 50;
/// 安靜多久先送去聽寫、算講完、像沒講完時最多等多久
const EARLY: usize = 18;
const HUSH: usize = 35;
const MORE: usize = 90;
/// 開口前補 0.3 秒，字頭才不會被切掉；講完後留 0.2 秒
const HEAD: usize = 15;
const TAIL: usize = 10;
/// 沒人講話時手上只留最近 1 秒：插話要聽 0.6 秒才確定，句首在那之前
const KEEP: usize = SEC;
/// 一句最長 60 秒（後端的上限）
const LONG: usize = 59 * SEC;
/// 沒人講話多久自己結束、一次最長多久
const IDLE: usize = 30 * SEC;
const FULL: usize = 30 * 60 * SEC;
/// 她在念時停下來、結果不是他在講（空的、她自己的聲音），連續這麼多次就改成念完才聽：
/// 喇叭太大聲、回音消不掉時，不能讓她一直跟自己聊
const WRONG: u32 = 3;
/// 她念完後這段還不聽：沒有回音消除時喇叭的尾巴
const RING: usize = 20;
/// 她在念時看最近 0.1 秒最大聲的：字和字中間會小聲一下，那不是停
const HOLD: usize = 5;
/// 她剛停的這段時間裡開口的，還可能是她的聲音
const NEAR: usize = SEC;
/// 兩次小聲隔這麼近才算一直這樣（兩聲咳嗽不算）；她念了這麼久都沒什麼聲音漏進來，門檻就還原
const FLAP: usize = 60;
const CALM: usize = 3 * SEC;
/// 同時最多幾句在聽寫；一分鐘送超過這個數就不再搶先送（後端一分鐘 30 句）
const FLYING: usize = 2;
const RUSH: usize = 22;
/// 前面兩句還在聽：隔多久再送、最多幾次
const AGAIN: Duration = Duration::from_millis(400);
const TRIES: usize = 6;

/// 她現在在做什麼
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hers {
    Quiet,
    /// 在想、在寫，還沒出聲
    Thinking,
    Speaking,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// 他開口了（她沒在念）
    Talk,
    /// 她在念，好像有人講話：先小聲
    Duck,
    /// 只是一聲，音量還回去
    Back,
    /// 確定有人插話：停下來
    Cut,
    /// 第幾次的聲音要送去聽寫（[`Chat::take`]），結果用 [`Chat::settled`] 問算不算
    Send(u32),
    /// 太久沒人講話、滿 30 分鐘：結束（[`Live::lasting`] 沒有這兩件，由 [`crate::stay`] 看）
    Idle,
    Full,
}

pub struct Chat {
    /// 她在念的時候也聽（有回音消除或戴耳機）
    barge: bool,
    /// 回音消除還在學她的聲音怎麼繞回來：學會前照她念完才聽
    learning: bool,
    /// 本來邊念邊聽，後來改成念完才聽
    deafened: bool,
    /// 安靜也一直聽：什麼時候結束由 [`crate::stay`] 看
    lasting: bool,
    /// 連續幾次停下來都不是他在講（[`WRONG`]）
    wrong: u32,
    /// 不滿一格的、還沒看的先留著
    rest: Vec<i16>,
    /// 從第 `base` 格起的聲音
    buf: Vec<i16>,
    base: usize,
    at: usize,
    floor: Floor,
    /// 最近幾格大不大聲，新的在最低位
    loud: u32,
    /// 這一句開口、最後一次有聲音是第幾格
    first: Option<usize>,
    last: usize,
    ducked: bool,
    /// 她最後一次在念是第幾格、這一句是不是在她念的時候開口的、那樣開口的是哪幾次
    spoke: Option<usize>,
    over: bool,
    overs: BTreeSet<u32>,
    /// 聽過她自己的聲音多大聲（插話要比這大聲）、她在念時最近大聲的有多大聲、
    /// 連續幾次先小聲了又不是
    bar: f32,
    heat: f32,
    flaps: u32,
    flap: usize,
    peak: [f32; HOLD],
    /// 門檻調高後，她念了幾格、其中幾格有聲音漏進來
    hers: (usize, usize),
    /// 最後一次有事（他講話、她在想或在念）、最後一次因為她在念而不聽
    busy: usize,
    deaf: Option<usize>,
    /// 送了幾次、這一句先送的那次、它聽起來還沒講完
    sent: u32,
    early: Option<u32>,
    more: bool,
    /// 算數的，照講的順序；交出去就拿掉
    done: BTreeSet<u32>,
    /// 還沒拿走的聲音
    pcm: BTreeMap<u32, Vec<i16>>,
    /// 還在聽寫的有幾次、最近一分鐘每次送出是第幾格
    flying: usize,
    calls: VecDeque<usize>,
    /// 連續幾句聽寫失敗
    fails: u32,
}

impl Chat {
    pub fn new(barge: bool) -> Self {
        Chat {
            barge,
            learning: false,
            deafened: false,
            lasting: false,
            wrong: 0,
            rest: Vec::new(),
            buf: Vec::new(),
            base: 0,
            at: 0,
            floor: Floor::default(),
            loud: 0,
            first: None,
            last: 0,
            ducked: false,
            spoke: None,
            over: false,
            overs: BTreeSet::new(),
            bar: 0.0,
            heat: 0.0,
            flaps: 0,
            flap: 0,
            peak: [0.0; HOLD],
            hers: (0, 0),
            busy: 0,
            deaf: None,
            sent: 0,
            early: None,
            more: false,
            done: BTreeSet::new(),
            pcm: BTreeMap::new(),
            flying: 0,
            calls: VecDeque::new(),
            fails: 0,
        }
    }

    /// 他正在講話
    pub fn talking(&self) -> bool {
        self.first.is_some()
    }

    /// 她在念時也聽得到插話嗎
    pub fn barge(&self) -> bool {
        self.barge && !self.learning
    }

    /// 聽到的是她自己的聲音（`level` 多大聲）：之後要比它大聲才算插話，不會因此不聽
    fn echoed(&mut self, level: f32) {
        self.bar = self.bar.max(level * 1.5).min(0.25);
        self.hers = (0, 0);
    }

    /// 改成她念完才聽
    fn deafen(&mut self) {
        self.deafened |= std::mem::take(&mut self.barge);
        self.loud = 0;
    }

    /// 她在念時停下來的那句聽寫回來了：`real` 真的是他講的
    fn judge(&mut self, real: bool) {
        self.wrong = if real { 0 } else { self.wrong + 1 };
        if self.lasting && self.wrong >= WRONG {
            self.deafen();
        }
    }

    /// 再收一段，一次最多回一件事（後面的留到下一段一起看）
    pub fn hear(&mut self, s: &[i16], hers: Hers) -> Option<Event> {
        self.rest.extend_from_slice(s);
        let all = std::mem::take(&mut self.rest);
        let mut used = 0;
        let mut out = None;
        for f in all.as_chunks::<FRAME>().0 {
            used += FRAME;
            out = self.frame(f, hers);
            if out.is_some() {
                break;
            }
        }
        self.rest = all[used..].to_vec();
        out
    }

    fn frame(&mut self, f: &[i16], hers: Hers) -> Option<Event> {
        self.at += 1;
        self.buf.extend_from_slice(f);
        let v = rms(f);
        let floor = self.floor.next(v);
        self.peak[self.at % HOLD] = v;
        if hers != Hers::Quiet || !self.done.is_empty() {
            self.busy = self.at;
        }
        if hers == Hers::Speaking {
            self.spoke = Some(self.at);
        }
        // 喇叭的尾巴還在響：門檻照她在念的時候
        let hot = hers == Hers::Speaking || (self.barge() && self.near(RING));
        let e = match self.first {
            None if hot => self.over_her(floor),
            None => self.quiet(v, floor),
            Some(first) => self.talk(first, v, floor),
        };
        if self.first.is_none() {
            self.trim(self.at.saturating_sub(KEEP));
        }
        e.or_else(|| {
            if self.lasting {
                None
            } else if self.at >= FULL {
                Some(Event::Full)
            } else {
                (self.first.is_none() && self.at - self.busy >= IDLE).then_some(Event::Idle)
            }
        })
    }

    /// 她在念，或停下來還不到 `n` 格
    fn near(&self, n: usize) -> bool {
        self.spoke.is_some_and(|s| self.at - s < n)
    }

    /// 最近 `n` 格有幾格大聲
    fn hits(&self, n: u32) -> u32 {
        (self.loud & ((1 << n) - 1)).count_ones()
    }

    /// 她在念：門檻高一點（回音消不乾淨），0.2 秒先小聲、0.35 秒算插話
    fn over_her(&mut self, floor: f32) -> Option<Event> {
        if !self.barge() {
            self.deaf = Some(self.at);
            self.loud = 0;
            // 剛改成不聽時正小聲著：還回去
            return std::mem::take(&mut self.ducked).then_some(Event::Back);
        }
        let v = self.peak.iter().copied().fold(0.0, f32::max);
        let low = (floor * 4.0).clamp(0.02, 0.08);
        let loud = v > low.max(self.bar);
        self.hers.0 += 1;
        self.hers.1 += usize::from(v > low);
        if self.hers.0 >= CALM {
            // 她的聲音漏進來是一直有的；只有幾聲就是認錯了（他重複她的詞、咳嗽），不能整場都難插話
            if self.hers.1 * 5 < CALM * 2 {
                self.bar = 0.0;
            }
            self.hers = (0, 0);
        }
        self.loud = self.loud << 1 | u32::from(loud);
        if loud {
            self.heat += (v - self.heat) * 0.2;
        }
        if !self.ducked {
            self.ducked = self.hits(16) >= 12;
            return self.ducked.then_some(Event::Duck);
        }
        if self.hits(30) >= 20 {
            self.begin(30);
            return Some(Event::Cut);
        }
        self.ducked = self.hits(12) > 2;
        if self.ducked {
            return None;
        }
        // 一小聲就沒了、又一直這樣：是她自己的聲音，不是一聲咳嗽。不然音量會忽大忽小
        self.flaps = if self.at - self.flap < FLAP {
            self.flaps + 1
        } else {
            1
        };
        self.flap = self.at;
        if self.flaps >= 2 {
            self.echoed(self.heat);
        }
        Some(Event::Back)
    }

    fn quiet(&mut self, v: f32, floor: f32) -> Option<Event> {
        if self.deaf.is_some_and(|d| self.at - d < RING) {
            return None;
        }
        self.loud = self.loud << 1 | u32::from(v > (floor * 3.0).clamp(0.008, 0.06));
        if self.hits(10) >= 6 {
            self.begin(10);
            return Some(Event::Talk);
        }
        std::mem::take(&mut self.ducked).then_some(Event::Back)
    }

    fn begin(&mut self, back: usize) {
        self.first = Some(self.at.saturating_sub(back));
        self.last = self.at;
        self.ducked = false;
        self.more = false;
        self.over = self.near(NEAR);
        self.flaps = 0;
    }

    fn talk(&mut self, first: usize, v: f32, floor: f32) -> Option<Event> {
        self.busy = self.at;
        self.loud = self.loud << 1 | u32::from(v > (floor * 2.0).max(0.005));
        if self.hits(5) >= 3 {
            self.last = self.at;
            // 又開口：先送的那次作廢
            self.early = None;
            self.more = false;
        }
        let hush = self.at - self.last;
        let long = self.at - first >= LONG;
        if long || hush >= if self.more { MORE } else { HUSH } {
            let (n, new) = match self.early.take() {
                Some(n) => (n, false),
                None => (self.send(first), true),
            };
            self.done.insert(n);
            self.first = None;
            self.loud = 0;
            return new.then_some(Event::Send(n));
        }
        // 剛好在這一格送：同一句安靜著只送一次，太密、已經有兩句在聽寫就等講完
        if hush == EARLY && self.flying < FLYING && self.recent() < RUSH {
            let n = self.send(first);
            self.early = Some(n);
            return Some(Event::Send(n));
        }
        None
    }

    fn recent(&mut self) -> usize {
        while self.calls.front().is_some_and(|c| self.at - c > 60 * SEC) {
            self.calls.pop_front();
        }
        self.calls.len()
    }

    fn send(&mut self, first: usize) -> u32 {
        let at = |i: usize| (i.saturating_sub(self.base) * FRAME).min(self.buf.len());
        let s = self.buf[at(first.saturating_sub(HEAD))..at(self.last + TAIL)].to_vec();
        self.sent += 1;
        self.flying += 1;
        self.calls.push_back(self.at);
        self.pcm.insert(self.sent, s);
        if self.over {
            self.overs.insert(self.sent);
        }
        self.sent
    }

    fn trim(&mut self, to: usize) {
        if to > self.base {
            self.buf
                .drain(..((to - self.base) * FRAME).min(self.buf.len()));
            self.base = to;
        }
    }

    /// 第 `n` 次的聲音，拿走就不留
    pub fn take(&mut self, n: u32) -> Option<Vec<i16>> {
        self.pcm.remove(&n)
    }

    /// 第 `n` 次聽寫回來了（拿不到是 `None`）。回連續失敗幾句
    pub fn got(&mut self, n: u32, text: Option<&str>) -> u32 {
        self.flying = self.flying.saturating_sub(1);
        if self.early == Some(n) {
            self.more = text.is_some_and(unfinished);
        }
        // 作廢的那次失敗不算
        if self.settled(n) != Some(false) {
            self.fails = if text.is_some() { 0 } else { self.fails + 1 };
        }
        self.fails
    }

    /// 第 `n` 次算不算數：還不知道（他可能還要講、前一句還沒交）是 `None`，作廢是 `false`
    pub fn settled(&self, n: u32) -> Option<bool> {
        if self.done.contains(&n) {
            return (self.done.first() == Some(&n)).then_some(true);
        }
        (self.early != Some(n)).then_some(false)
    }

    /// 第 `n` 次交出去了，換下一句
    pub fn close(&mut self, n: u32) {
        self.done.remove(&n);
    }
}

/// 一次聊天：麥克風那邊一直 [`Live::hear`]，要聽寫的那句在別的執行緒 [`Live::say`]；結束了兩邊都收手
pub struct Live(Mutex<Option<Chat>>);

/// 收了一段之後
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heard {
    pub event: Option<Event>,
    /// 他正在講、她在念時也聽得到插話
    pub talking: bool,
    pub barge: bool,
}

/// 一句聽寫的結果
#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    /// 作廢或結束了：不顯示、不送、不留
    Drop,
    Text(String),
    /// 只說了「等一下」這類（[`common_chat::hold_only`]）：她停下來安靜等，這句不送、不顯示、她不回
    Hold,
    /// 沒聽到字，或聽到的是她自己
    Again,
    /// `end`：連續失敗，不聊了
    Error {
        why: String,
        login: bool,
        end: bool,
    },
}

impl Live {
    pub fn new(barge: bool) -> Self {
        Live(Mutex::new(Some(Chat::new(barge))))
    }

    /// 安靜也一直聽，不自己結束：App 要用 [`crate::stay::Stay`] 看什麼時候暫停、結束。
    /// 她在念時連續 [`WRONG`] 次停錯，就改成念完才聽（[`Heard::barge`] 變 false）
    pub fn lasting(barge: bool) -> Self {
        let mut c = Chat::new(barge);
        c.lasting = true;
        Live(Mutex::new(Some(c)))
    }

    /// 回音消除還在學（剛開始念的那幾秒）：先照她念完才聽，學會了再給 `false`
    pub fn learning(&self, still: bool) {
        self.with(|c| c.learning = still);
    }

    /// 回音消除壞了：改成她念完才聽
    pub fn deafen(&self) {
        self.with(Chat::deafen);
    }

    /// 本來邊念邊聽，壞了或一直停錯，改成她念完才聽了：畫面說一次 [`crate::stay::DEAFENED`]
    pub fn deafened(&self) -> bool {
        self.with(|c| c.deafened).unwrap_or(false)
    }

    fn chat(&self) -> MutexGuard<'_, Option<Chat>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn with<T>(&self, f: impl FnOnce(&mut Chat) -> T) -> Option<T> {
        self.chat().as_mut().map(f)
    }

    /// 結束：手上的聲音丟掉，還在聽寫的回來也不算
    pub fn end(&self) {
        *self.chat() = None;
    }

    /// 收一段；結束了是 `None`
    pub fn hear(&self, pcm: &[i16], hers: Hers) -> Option<Heard> {
        self.with(|c| Heard {
            event: c.hear(pcm, hers),
            talking: c.talking(),
            barge: c.barge(),
        })
    }

    /// 第 `n` 次的聲音拿去聽寫，等到他真的講完才回。`hers`：她正在念的那兩句；
    /// `listen`：App 拿去聽寫的函式，要送時才拿連線；`Ok(None)` 是前面兩句還在聽，等一下再試
    pub fn say(
        &self,
        n: u32,
        hers: &str,
        listen: impl Fn(&[u8]) -> Result<Option<String>, Fail>,
    ) -> Said {
        let Some((Some(pcm), over)) = self.with(|c| (c.take(n), c.overs.remove(&n))) else {
            return Said::Drop;
        };
        let wav = wav(&pcm);
        let mut got = Err(Fail::Busy);
        for i in 0..TRIES {
            if i > 0 {
                std::thread::sleep(AGAIN);
                if self.with(|c| c.settled(n) == Some(false)) != Some(false) {
                    break;
                }
            }
            match listen(&wav) {
                Ok(None) => continue,
                Ok(Some(t)) => got = Ok(t),
                Err(e) => got = Err(e),
            }
            break;
        }
        let Some(fails) = self.with(|c| c.got(n, got.as_deref().ok())) else {
            return Said::Drop;
        };
        loop {
            match self.with(|c| c.settled(n)) {
                Some(Some(true)) => break,
                Some(None) => std::thread::sleep(Duration::from_millis(20)),
                Some(Some(false)) | None => return Said::Drop,
            }
        }
        let out = match got {
            Ok(t) if t.trim().is_empty() || made_up(&t) => Said::Again,
            // 她念完之後才講的，照著她的話說一遍也是他說的
            Ok(t) if over && echo(&t, hers) => {
                self.with(|c| c.echoed(loudness(&pcm)));
                Said::Again
            }
            Ok(t) if common_chat::hold_only(&t) => Said::Hold,
            Ok(t) => Said::Text(t.trim().to_owned()),
            Err(e) => Said::Error {
                why: match &e {
                    Fail::Busy => "講得太快，這句沒聽到".to_owned(),
                    Fail::Lost => "這句沒聽到，再說一次".to_owned(),
                    Fail::Login(w) | Fail::Other(w) => w.clone(),
                },
                login: matches!(e, Fail::Login(_)),
                end: fails >= 2,
            },
        };
        self.with(|c| {
            match out {
                Said::Text(_) | Said::Hold => c.judge(true),
                Said::Again if over => c.judge(false),
                _ => {}
            }
            c.close(n);
        });
        out
    }
}

/// 聽起來還沒講完：停在連接詞、「嗯」上
fn unfinished(text: &str) -> bool {
    const ZH: [&str; 22] = [
        "嗯",
        "呃",
        "然後",
        "因為",
        "所以",
        "但是",
        "可是",
        "還有",
        "而且",
        "或是",
        "或者",
        "以及",
        "如果",
        "比如",
        "例如",
        "就是",
        "的話",
        "えっと",
        "それで",
        "でも",
        "그리고",
        "그래서",
    ];
    const EN: [&str; 14] = [
        "and", "but", "because", "so", "if", "or", "um", "uh", "the", "a", "to", "of", "with",
        "like",
    ];
    let t = text.trim();
    if t.ends_with(['？', '?', '！', '!']) {
        return false;
    }
    let t = t
        .trim_end_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    ZH.iter().any(|w| t.ends_with(w))
        || (t.rsplit(' ').next()).is_some_and(|last| EN.contains(&last))
}

/// 這段聲音多大聲：大聲的那兩成從哪裡起
fn loudness(pcm: &[i16]) -> f32 {
    let mut v: Vec<f32> = pcm.chunks(FRAME).map(rms).collect();
    v.sort_by(f32::total_cmp);
    v.get(v.len() * 4 / 5).copied().unwrap_or(0.0)
}

/// 沒人講話時聽寫模型自己編出來的那幾句
pub fn made_up(text: &str) -> bool {
    let t: String = letters(text).collect();
    [
        "謝謝觀看",
        "謝謝大家觀看",
        "感謝觀看",
        "thankyouforwatching",
    ]
    .contains(&t.as_str())
        || t.starts_with("請不吝點贊")
        || t.starts_with("字幕by")
}

fn letters(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
}

/// 聽到的其實是她正在念的（`hers`：這句和前一句）：兩個字兩個字比，六成以上都在裡面（回音常聽錯幾個字）。
/// 她沒在問、聽到的卻是問句，是他拿她的詞來問
pub fn echo(said: &str, hers: &str) -> bool {
    let pairs = |s: &str| {
        let c: Vec<char> = letters(s).collect();
        c.windows(2).map(|w| (w[0], w[1])).collect::<Vec<_>>()
    };
    let (a, b) = (
        pairs(said),
        pairs(hers).into_iter().collect::<BTreeSet<_>>(),
    );
    let asks = |s: &str| s.contains(['？', '?']);
    let his = asks(said) && !asks(hers);
    !his && a.len() >= 2 && a.iter().filter(|p| b.contains(p)).count() * 5 >= a.len() * 3
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ear::tests::{noise, voice};

    /// 一段一段餵進去，記下第幾秒發生什麼；`hers` 照秒數給她在做什麼
    fn run(c: &mut Chat, s: &[i16], hers: impl Fn(f32) -> Hers) -> Vec<(f32, Event)> {
        let mut out = Vec::new();
        for (i, b) in s.chunks(1600).enumerate() {
            let t = i as f32 / 10.0;
            if let Some(e) = c.hear(b, hers(t)) {
                out.push((t, e));
            }
        }
        out
    }

    /// 依序是（幾秒、多大聲），0 是安靜；底噪 0.004
    fn sound(parts: &[(f32, f32)]) -> Vec<i16> {
        let mut s = Vec::new();
        for &(secs, amp) in parts {
            voice(&mut s, secs, amp);
        }
        noise(&mut s, 0.004);
        s
    }

    const QUIET: fn(f32) -> Hers = |_| Hers::Quiet;
    const SPEAKING: fn(f32) -> Hers = |_| Hers::Speaking;

    fn kinds(e: &[(f32, Event)]) -> Vec<Event> {
        e.iter().map(|x| x.1).collect()
    }

    #[test]
    fn 講完先送_安靜夠久才算數() {
        let mut c = Chat::new(true);
        let e = run(&mut c, &sound(&[(1.0, 0.0), (1.5, 0.3), (0.5, 0.0)]), QUIET);
        assert_eq!(kinds(&e), [Event::Talk, Event::Send(1)]);
        assert!((2.8..3.0).contains(&e[1].0), "{e:?}");
        assert_eq!(c.settled(1), None, "還不知道他要不要接著講");
        let pcm = c.take(1).unwrap().len() as f32 / 16_000.0;
        assert!((1.7..2.2).contains(&pcm), "前後只留一點：{pcm}");
        assert!(c.take(1).is_none(), "拿走就不留");
        assert!(run(&mut c, &sound(&[(0.5, 0.0)]), QUIET).is_empty());
        assert_eq!(c.settled(1), Some(true));
        assert_eq!(c.got(1, Some("這是什麼")), 0);
        c.close(1);
        assert!(!c.talking());
    }

    #[test]
    fn 中途又開口_先送的作廢_整句重送() {
        let mut c = Chat::new(true);
        let s = sound(&[(1.0, 0.0), (1.0, 0.3), (0.5, 0.0), (1.0, 0.3), (1.0, 0.0)]);
        let e = run(&mut c, &s, QUIET);
        assert_eq!(kinds(&e), [Event::Talk, Event::Send(1), Event::Send(2)]);
        assert_eq!((c.settled(1), c.settled(2)), (Some(false), Some(true)));
        assert!(c.take(2).unwrap().len() > 16_000 * 5 / 2, "從頭整句");
        assert_eq!(c.got(1, None), 0, "作廢的失敗不算");
        assert_eq!(c.got(2, None), 1);
    }

    #[test]
    fn 停在連接詞上就多等一下() {
        let mut c = Chat::new(true);
        run(&mut c, &sound(&[(1.0, 0.0), (1.0, 0.3), (0.5, 0.0)]), QUIET);
        c.got(1, Some("我想問計數器，然後…"));
        run(&mut c, &sound(&[(0.8, 0.0)]), QUIET);
        assert_eq!(c.settled(1), None, "1.3 秒還在等");
        run(&mut c, &sound(&[(0.7, 0.0)]), QUIET);
        assert_eq!(c.settled(1), Some(true), "滿 1.8 秒一律送");
        for t in ["What is this and", "그리고", "嗯…", "如果的話，"] {
            assert!(unfinished(t), "{t}");
        }
        for t in ["這是什麼？", "講完了", "What is sand", "然後呢？", ""] {
            assert!(!unfinished(t), "{t}");
        }
    }

    #[test]
    fn 她在念時插話_先小聲再停_一聲咳嗽就還回去() {
        let mut c = Chat::new(true);
        let e = run(
            &mut c,
            &sound(&[(1.0, 0.0), (0.25, 0.3), (1.0, 0.0)]),
            SPEAKING,
        );
        assert_eq!(kinds(&e), [Event::Duck, Event::Back]);
        let e = run(
            &mut c,
            &sound(&[(1.0, 0.0), (1.5, 0.3), (1.0, 0.0)]),
            SPEAKING,
        );
        assert_eq!(kinds(&e), [Event::Duck, Event::Cut, Event::Send(1)]);
        assert!(e[0].0 < 1.5 && e[1].0 < 1.9, "{e:?}");
        let pcm = c.take(1).unwrap().len() as f32 / 16_000.0;
        assert!(pcm > 1.6, "句首沒被切掉：{pcm}");
    }

    #[test]
    fn 回音消剩的小聲不算插話_沒有回音消除就念完才聽() {
        let mut c = Chat::new(true);
        assert!(run(&mut c, &sound(&[(5.0, 0.02)]), SPEAKING).is_empty());
        let mut c = Chat::new(false);
        let s = sound(&[(5.0, 0.3), (0.3, 0.2), (1.0, 0.0), (1.0, 0.3), (0.5, 0.0)]);
        let e = run(&mut c, &s, |t| {
            if t < 5.0 {
                Hers::Speaking
            } else {
                Hers::Quiet
            }
        });
        assert_eq!(kinds(&e), [Event::Talk, Event::Send(1)]);
        assert!(e[0].0 > 6.2, "喇叭的尾巴不算：{e:?}");
    }

    #[test]
    fn 聽到她自己就要更大聲才算_不會因此不聽() {
        let live = Live::new(true);
        let hers = "上升邊來的時候，計數器把 q 加一。";
        // 她在念時聽到 `amp` 大聲的 1 秒，聽寫成 `text`
        let hear = |amp: f32, text: &str| {
            let mut n = None;
            for (i, b) in sound(&[(1.0, 0.0), (1.0, amp), (1.0, 0.0)])
                .chunks(1600)
                .enumerate()
            {
                let now = if i < 20 { Hers::Speaking } else { Hers::Quiet };
                if let Some(Event::Send(k)) = live.hear(b, now).unwrap().event {
                    n = Some(k);
                }
            }
            let said = live.say(n?, hers, |_| Ok(Some(text.to_owned())));
            Some((said, live.hear(&[], Hers::Quiet).unwrap().barge))
        };
        assert_eq!(hear(0.1, "計數器把 q 加一"), Some((Said::Again, true)));
        assert_eq!(hear(0.1, "計數器把 q 加一"), None, "一樣大聲的不算插話了");
        let real = Said::Hold;
        assert_eq!(hear(0.4, "等一下"), Some((real, true)), "他講得比較大聲");
        for _ in 0..5 {
            hear(0.4, "計數器八 q 加一");
        }
        assert!(
            live.hear(&[], Hers::Quiet).unwrap().barge,
            "聽到幾次都還在聽"
        );
        let real = Said::Hold;
        assert_eq!(hear(0.8, "等一下"), Some((real, true)));
    }

    // mutation：judge 不看 WRONG → 一直停在自己的聲音上；真的講了不歸零 → 早就停錯過兩次的，再錯一次就不聽
    #[test]
    fn 連續三次停錯就念完才聽_中間真的講過就重算() {
        let live = Live::lasting(true);
        let hers = "上升邊來的時候，計數器把 q 加一。";
        // 一次比一次大聲：不然第二次起會因為門檻調高而不停
        let hear = |amp: f32, text: &str| {
            let mut n = None;
            let s = sound(&[(1.0, 0.0), (1.0, amp), (1.0, 0.0)]);
            for (i, b) in s.chunks(1600).enumerate() {
                let now = if i < 20 { Hers::Speaking } else { Hers::Quiet };
                if let Some(Event::Send(k)) = live.hear(b, now).unwrap().event {
                    n = Some(k);
                }
            }
            if let Some(n) = n {
                live.say(n, hers, |_| Ok(Some(text.to_owned())));
            }
            (n.is_some(), live.hear(&[], Hers::Quiet).unwrap().barge)
        };
        assert_eq!(hear(0.4, ""), (true, true));
        assert_eq!(hear(0.4, ""), (true, true));
        assert_eq!(hear(0.4, "那為什麼要等"), (true, true), "真的是他");
        assert_eq!(hear(0.4, "謝謝觀看"), (true, true));
        assert_eq!(hear(0.4, ""), (true, true));
        assert_eq!(hear(0.4, "計數器把 q 加一"), (true, false));
        assert_eq!(hear(0.4, "那為什麼要等"), (false, false), "她在念時不聽了");
        assert!(live.deafened());
    }

    // mutation：barge() 不看 learning → 第一秒就停；deafened 跟著 learning 走 → 畫面說壞了
    #[test]
    fn 回音消除還在學時她念完才聽_學會了就能插話_不算壞了() {
        let live = Live::lasting(true);
        let cut = || {
            let s = sound(&[(0.5, 0.0), (1.0, 0.3)]);
            (s.chunks(640)).any(|b| {
                let h = live.hear(b, Hers::Speaking).unwrap();
                h.event == Some(Event::Cut)
            })
        };
        live.learning(true);
        assert!(!cut() && !live.deafened());
        live.learning(false);
        assert!(cut());
    }

    #[test]
    fn 一直聽的那種_安靜半小時不會自己結束() {
        let mut c = Chat::new(true);
        c.lasting = true;
        (c.at, c.busy) = (FULL + 5, 0);
        assert!(run(&mut c, &sound(&[(1.0, 0.0)]), QUIET).is_empty());
    }

    #[test]
    fn 她在念時_只說三個字也停_字和字中間小聲也停() {
        let mut c = Chat::new(true);
        let e = run(
            &mut c,
            &sound(&[(1.0, 0.0), (0.4, 0.3), (1.0, 0.0)]),
            SPEAKING,
        );
        assert_eq!(kinds(&e), [Event::Duck, Event::Cut, Event::Send(1)]);
        // 她的聲音漏進來過，門檻調高了：每個字中間都掉到門檻以下
        let mut c = Chat::new(true);
        c.echoed(0.1);
        let mut s = vec![(1.0, 0.0)];
        s.extend((0..8).flat_map(|_| [(0.08, 0.4), (0.06, 0.1)]));
        let e = run(&mut c, &sound(&s), SPEAKING);
        assert_eq!(kinds(&e), [Event::Duck, Event::Cut]);
        assert!(e[1].0 <= 1.6, "{e:?}");
    }

    #[test]
    fn 認錯成她的聲音_不會整場都難插話() {
        // 隔兩秒各咳一聲：不算她的聲音，接著照樣停
        let mut c = Chat::new(true);
        let cough = [(2.0, 0.0), (0.25, 0.4), (2.0, 0.0), (0.25, 0.4), (1.0, 0.0)];
        let e = run(&mut c, &sound(&cough), SPEAKING);
        use Event::{Back, Cut, Duck};
        assert_eq!(kinds(&e), [Duck, Back, Duck, Back]);
        let e = run(&mut c, &sound(&[(0.6, 0.15)]), SPEAKING);
        assert_eq!(kinds(&e), [Duck, Cut]);
        // 他重複她的詞，當成她的了：她再念三秒多、沒有聲音漏進來，門檻就還原
        let mut c = Chat::new(true);
        c.echoed(0.12);
        let e = run(&mut c, &sound(&[(0.5, 0.0), (0.6, 0.15)]), SPEAKING);
        assert_eq!(kinds(&e), [], "剛認錯，要大聲一點");
        let e = run(&mut c, &sound(&[(3.5, 0.0), (0.6, 0.15)]), SPEAKING);
        assert_eq!(kinds(&e), [Duck, Cut]);
        // 真的一直漏進來：門檻留著，不會每幾秒又小聲一次
        let mut c = Chat::new(true);
        c.echoed(0.12);
        let e = run(&mut c, &sound(&[(0.5, 0.0), (12.0, 0.12)]), SPEAKING);
        assert_eq!(kinds(&e), []);
    }

    #[test]
    fn 她的聲音漏進來_忽大忽小兩次就認得_他開口照樣停() {
        let mut c = Chat::new(true);
        let (mut low, mut all) = (false, Vec::new());
        // 她小聲時漏進來的也小聲
        for i in 0..80 {
            let mine = if (60..70).contains(&i) { 0.3 } else { 0.0 };
            let amp = [0.12, 0.02, 0.0][if i < 10 { 2 } else { usize::from(low) }];
            let e = c.hear(&sound(&[(0.1, f32::max(mine, amp))]), Hers::Speaking);
            low = match e {
                Some(Event::Duck) => true,
                Some(Event::Back) => false,
                _ => low,
            };
            all.extend(e.map(|e| (i, e)));
            if e == Some(Event::Cut) {
                break;
            }
        }
        let k: Vec<_> = all.iter().map(|x| x.1).collect();
        use Event::{Back, Cut, Duck};
        assert_eq!(k, [Duck, Back, Duck, Back, Duck, Cut], "{all:?}");
        assert!(all[4].0 >= 60 && all[5].0 <= 66, "{all:?}");
    }

    #[test]
    fn 她念完才照著說一遍_是他說的() {
        let live = Live::new(true);
        let mut n = None;
        for (i, b) in sound(&[(3.0, 0.0), (1.0, 0.3), (1.0, 0.0)])
            .chunks(1600)
            .enumerate()
        {
            let now = if i < 10 { Hers::Speaking } else { Hers::Quiet };
            if let Some(Event::Send(k)) = live.hear(b, now).unwrap().event {
                n = Some(k);
            }
        }
        let hers = "第一屆 Big Brother 冠軍那邊";
        let said = live.say(n.unwrap(), hers, |_| {
            Ok(Some("Big Brother 冠軍那邊".into()))
        });
        assert_eq!(said, Said::Text("Big Brother 冠軍那邊".into()));
    }

    #[test]
    fn 三十秒沒人講話就結束_她在念在想不算() {
        let mut c = Chat::new(true);
        let e = run(&mut c, &sound(&[(45.0, 0.0)]), |t| {
            if t < 10.0 {
                Hers::Thinking
            } else {
                Hers::Quiet
            }
        });
        assert_eq!(e[0].1, Event::Idle);
        assert!((39.5..40.5).contains(&e[0].0), "{:?}", e[0]);
        assert!(c.buf.len() <= (KEEP + 1) * FRAME, "沒人講話只留 1 秒");
    }

    #[test]
    fn 一次最長三十分鐘_一句最長一分鐘() {
        let mut c = Chat::new(true);
        let e = run(&mut c, &sound(&[(1.0, 0.0), (61.0, 0.3)]), QUIET);
        assert!(kinds(&e).contains(&Event::Send(1)), "{e:?}");
        assert!(c.take(1).unwrap().len() <= 16_000 * 60);
        let mut c = Chat::new(true);
        c.at = FULL - 5;
        c.busy = c.at;
        let e = run(&mut c, &sound(&[(0.2, 0.0)]), QUIET);
        assert_eq!(e[0].1, Event::Full);
    }

    #[test]
    fn 已經兩句在聽寫就不搶先送_先講的先交() {
        let mut c = Chat::new(true);
        let one = [(0.5, 0.0), (0.8, 0.3), (1.0, 0.0)];
        run(&mut c, &sound(&one), QUIET);
        run(&mut c, &sound(&one), QUIET);
        assert_eq!((c.settled(1), c.settled(2)), (Some(true), None));
        let e = run(&mut c, &sound(&[(0.5, 0.0), (0.8, 0.3), (0.5, 0.0)]), QUIET);
        assert_eq!(kinds(&e), [Event::Talk], "兩句還沒回來");
        let e = run(&mut c, &sound(&[(0.5, 0.0)]), QUIET);
        assert_eq!(kinds(&e), [Event::Send(3)], "講完還是要送");
        c.close(1);
        assert_eq!(c.settled(2), Some(true));
    }

    #[test]
    fn 不能再搶先送時又開口_先送的照樣作廢() {
        let mut c = Chat::new(true);
        run(&mut c, &sound(&[(0.5, 0.0), (0.8, 0.3), (1.0, 0.0)]), QUIET);
        let s = [(0.5, 0.0), (0.8, 0.3), (0.5, 0.0), (0.8, 0.3), (1.0, 0.0)];
        let e = run(&mut c, &sound(&s), QUIET);
        assert_eq!(kinds(&e), [Event::Talk, Event::Send(2), Event::Send(3)]);
        assert_eq!(c.settled(2), Some(false), "只有前半句");
    }

    #[test]
    fn 認得出她自己的聲音和編出來的字() {
        let hers = "上升邊來的時候，計數器把 q 加一。放開 rst 之後才開始數。";
        assert!(echo("計數器把Q加一，放開", hers));
        assert!(!echo("那為什麼要等上升邊才加", hers));
        assert!(!echo("好", hers), "太短的不猜");
        assert!(!echo("計數器？", hers), "拿她的詞來問");
        assert!(made_up("謝謝觀看！"));
        assert!(!made_up("謝謝"));
    }

    #[test]
    fn 她自己在問時_聽到同樣的問句還是她的() {
        let hers = "懂了嗎？要不要我再講一次上升邊那段？";
        assert!(echo("要不要我再講一次上升邊那段？", hers));
        assert!(echo("要不要我再講一次上升邊那段", hers));
        // 她在問，他拿別的事來問：還是他的
        assert!(!echo("那為什麼要等上升邊才加？", hers));
    }
}
