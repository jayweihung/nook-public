//! 一直聊：麥克風開著，從 0.1 秒一塊的聲音切出一句一句，她在念的時候開口就是插話。
//! 切句、送不送、丟不丟在 [`Chat`]（不連網）；[`Live`] 是一次聊天，拿去聽寫、等他真的講完才把字交出去。
//! 播放、麥克風、畫面在各平台。聲音只在記憶體，作廢的、按結束後才回來的都不交出去。
//!
//! 一句的樣子：開口 → 安靜 0.36 秒先送去聽寫（搶時間）→ 安靜 0.7 秒算講完；
//! 中途又開口，先送的那次作廢、整句重送。聽到的字像沒講完（「然後…」）就等到 1.8 秒。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::ear::{Floor, FRAME};
use crate::speech::{rms, wav};
use crate::{stay, Fail};

/// 一秒幾格（20 毫秒一格）
const SEC: usize = 50;
/// 安靜多久先送去聽寫、算講完、像沒講完時最多等多久
const EARLY: usize = 18;
const HUSH: usize = 35;
const MORE: usize = 90;
/// 開口前補 0.3 秒，字頭才不會被切掉；講完後留 0.2 秒
const HEAD: usize = 15;
const TAIL: usize = 10;
/// 沒人講話時手上只留最近 1 秒：聽到幾格才算開口，句首在那之前
const KEEP: usize = SEC;
/// 一句最長 60 秒（後端的上限）
const LONG: usize = 59 * SEC;
/// 沒人講話多久自己結束、一次最長多久
const IDLE: usize = 30 * SEC;
const FULL: usize = 30 * 60 * SEC;
/// 她在念時停下來、結果不是他在講（空的、她自己的聲音），[`WHILE`] 內這麼多次，就先確認才停
/// （[`Slips::firm`]）；確認了還是一樣，剩下的才念完才聽：喇叭太大聲、回音消不掉時，不能讓她一直跟自己聊。
/// 念完才聽發生這麼多回，整次聊天都念完才聽
const WRONG: usize = 3;
/// 隔這麼久的停錯不算連續：她連講好幾分鐘、他都沒講話，偶爾停錯一次不會湊滿
const WHILE: Duration = Duration::from_secs(60);
/// 隔得再久，他都沒真的講話就停錯這麼多次也算：不能一直停下來、一直送去聽寫
const ALL: usize = 10;
const ROUNDS: u32 = 3;
/// 她念完後這段還不聽：沒有回音消除時喇叭的尾巴
const RING: usize = 20;
/// 她在念時看最近 0.1 秒最大聲的：字和字中間會小聲一下，那不是停
const HOLD: usize = 5;
/// 她剛停的這段時間裡開口的，還可能是她的聲音
const NEAR: usize = SEC;
/// 她念了這麼久都沒什麼聲音漏進來，門檻就還原
const CALM: usize = 3 * SEC;
/// 她在念時一有聲音就先變小聲，不等到要停（[`Heard::less`]；先量過夠快才會，見 [`Lap`]）：是她自己的回音就跟著小下去，撐不到要停。
/// 剩幾成、安靜多久才放回來
const SOFT: f32 = 0.15;
const SOFT_HOLD: usize = 10;
/// 幾格回到平常；剛放回來（這段時間裡）又有聲音的慢一點，不會一直忽大忽小
const RISE: f32 = 15.0;
const RISE_SLOW: f32 = 50.0;
const SOFT_AGAIN: usize = 2 * SEC;
/// 停錯太多次之後要確認才停（[`Slips::firm`]）：她小聲了這麼久，回音一定小下去了；之後 16 格有這麼多格還有聲音就是別人
const SURE: usize = 15;
const SURE_HITS: u32 = 8;
/// 從叫她小聲到麥克風裡的回音真的小下去，最多幾格（0.1 秒）：再久就來不及，不變小聲（[`Lap`]）
const FAST: usize = 6;
/// 量的時候放幾格小、大、小：中間那兩格大聲，[`HOLD`] 蓋得過去，停不停跟沒量一樣
const TAP: [bool; 6] = [true, true, false, false, true, true];
/// 連續幾次量出來一樣（差一格內）才算、最多量幾次、隔多久再量
const AGREE: u32 = 3;
const TAPS: u32 = 12;
const TAP_GAP: usize = 25;
/// 她小下去之後還一直有聲音，也停：小聲的「停」少了她的回音幫忙湊，不這樣會變難停。
/// 一直大過門檻的 `EASE`，第 `HIT` 格以後還有這段最大聲的 `LATE`：打字、敲桌子、放杯子是一開始最大聲、
/// 馬上小下去，講話不是。剛小下去時前面還混著她的回音，再多聽 `ALONE` 格
const EASE: f32 = 0.5;
const HIT: usize = 3;
const LATE: f32 = 0.85;
const ALONE: usize = 2;
/// 剩下的回音多抓幾成，她自己的不會又湊過門檻
const SPARE: f32 = 1.3;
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
    /// 她在念，有人講話：停下來。不是他在講的，聽寫回來由 App 接著念
    Cut,
    /// 第幾次的聲音要送去聽寫（[`Chat::take`]），結果用 [`Chat::settled`] 問算不算
    Send(u32),
    /// 太久沒人講話、滿 30 分鐘：結束（[`Live::open`] 沒有這兩件，由 [`crate::stay`] 看）
    Idle,
    Full,
}

/// 她停錯幾次、還要不要邊念邊聽，跟著一次聊天：App 的聊天留著一份，暫停再回來、換頁、麥克風重開都給
/// 同一份（[`Live::open`]），不會歸零
#[derive(Clone, Default)]
pub struct Slips(Arc<Mutex<Slip>>);

#[derive(Default)]
struct Slip {
    /// 他上次真的講話之後，停下來都不是他在講的，各在什麼時候（[`WRONG`]、[`WHILE`]、[`ALL`]）。
    /// 照時鐘，麥克風重開也接著算
    wrong: Vec<Instant>,
    /// 停錯太多次：先變小聲、確認不是她自己才停，等他真的講一句
    firm: bool,
    /// 這段先不聽，等她沒在念時他真的講一句
    rest: bool,
    /// 這樣發生幾回了（[`ROUNDS`]）
    rounds: u32,
    /// 回音消除開不了、中途壞了：整次不聽，他講了話也不恢復
    broken: bool,
    /// 還沒告訴他的那句
    note: Option<&'static str>,
}

impl Slip {
    fn for_good(&self) -> bool {
        self.broken || self.rounds >= ROUNDS
    }

    fn deaf(&self) -> bool {
        self.rest || self.for_good()
    }
}

impl Slips {
    fn get(&self) -> MutexGuard<'_, Slip> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 現在她念完才聽（這段，或整次）
    pub fn deaf(&self) -> bool {
        self.get().deaf()
    }

    /// 整次聊天都念完才聽，不會再恢復
    pub fn for_good(&self) -> bool {
        self.get().for_good()
    }

    /// 這台沒有回音消除、開不了、中途壞了。為什麼由 App 寫，不走 [`Slips::note`]
    pub fn broke(&self) {
        self.get().broken = true;
    }

    /// 一直停錯、改成念完才聽時要寫在畫面上的，只給一次：[`stay::RESTED`]、[`stay::DEAFENED`]
    pub fn note(&self) -> Option<&'static str> {
        self.get().note.take()
    }

    /// 要確認不是她自己的聲音才停
    pub fn firm(&self) -> bool {
        self.get().firm
    }

    /// 她在念時停下來，不是他在講。回停法有沒有因此換
    pub fn wrong(&self) -> bool {
        self.wrong_at(Instant::now())
    }

    /// `now`：她停下來那一刻
    fn wrong_at(&self, now: Instant) -> bool {
        let mut s = self.get();
        if s.deaf() {
            return false;
        }
        s.wrong.push(now);
        let near = (s.wrong.iter()).filter(|&&t| now.saturating_duration_since(t) < WHILE);
        if near.count() < WRONG && s.wrong.len() < ALL {
            return false;
        }
        s.wrong.clear();
        if s.firm {
            s.rest = true;
            s.rounds += 1;
            s.note = Some(if s.rounds >= ROUNDS {
                stay::DEAFENED
            } else {
                stay::RESTED
            });
        } else {
            s.note = Some(stay::FIRM);
        }
        s.firm = true;
        true
    }

    /// 他真的講了一句；`quiet`：開口時她沒在念，先不聽的可以恢復了
    pub fn right(&self, quiet: bool) {
        let mut s = self.get();
        s.wrong.clear();
        s.firm = false;
        s.rest &= !quiet;
    }
}

/// 一句是在她做什麼時開口的
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum From {
    /// 她在念，停下來了
    Over,
    /// 她剛停，還可能是她的聲音
    Near,
    Quiet,
}

pub struct Chat {
    /// 她在念的時候也聽（有回音消除或戴耳機）
    barge: bool,
    /// 回音消除還在學她的聲音怎麼繞回來：學會前照她念完才聽
    learning: bool,
    /// 安靜也一直聽：什麼時候結束由 [`crate::stay`] 看
    lasting: bool,
    slips: Slips,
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
    /// 她最後一次在念是第幾格、這一句和送出去的每一次是什麼時候開口的
    spoke: Option<usize>,
    from: From,
    froms: BTreeMap<u32, From>,
    /// 聽過她自己的聲音多大聲：插話要比這大聲
    bar: f32,
    peak: [f32; HOLD],
    /// 她在念時最後一次有聲音是第幾格（變小聲）、是不是才放回來又有、現在放幾成
    dip: Option<usize>,
    again: bool,
    gain: f32,
    /// 這次從第幾格開始變小聲、回音小下去之前最大多大聲；連續幾格有聲音、最大多大聲、[`HIT`] 之後最大多大聲
    soft: usize,
    top: f32,
    run: (usize, f32, f32),
    lap: Lap,
    /// 用哪組麥克風和喇叭（[`Live::device`]），空的是分不出來
    device: String,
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

/// 從叫她小聲到麥克風裡的回音真的小下去要幾格。每台、每副耳機都不一樣，她念的時候自己量：
/// 有聲音就放小、大、小各兩格，麥克風晚幾格聽到一樣的小、大、小，就是那麼久。別的聲音不會跟著變。
/// 沒有回音就量不到，也不用變小聲。量完了只留那個數字在 [`KEPT`]，裝置沒換就不重量
#[derive(Clone, Default)]
struct Lap {
    /// 量到了、夠快：幾格
    fast: Option<usize>,
    /// 正在量的從第幾格開始、之後每格多大聲
    tap: Option<usize>,
    heard: Vec<f32>,
    /// 上次開始量是第幾格、量了幾次、前一次量出幾格、連續幾次一樣
    last: Option<usize>,
    taps: u32,
    was: usize,
    same: u32,
}

/// 最近那組麥克風和喇叭（[`Live::device`] 給的名字）、量到幾格：0 是太慢或沒有回音，還沒量完是 `None`。
/// 重開麥克風、下一次聊天接著用。只有一份、只在記憶體，不寫檔也不寫 log；停錯幾次、講完才聽、聊多久都不在這裡
static KEPT: Mutex<Option<(String, Option<usize>)>> = Mutex::new(None);

fn kept() -> MutexGuard<'static, Option<(String, Option<usize>)>> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}

/// 登出、裝置換了：丟掉。還開著的那支量到的也不放回來
pub fn forget() {
    *kept() = None;
}

impl Lap {
    /// 上次留的
    fn again(n: Option<usize>) -> Self {
        Lap {
            fast: n.filter(|&n| n > 0),
            taps: if n.is_some() { TAPS } else { 0 },
            ..Lap::default()
        }
    }

    /// 量完了：幾格，0 是不能用
    fn done(&self) -> Option<usize> {
        (self.fast).or((self.taps >= TAPS && self.tap.is_none()).then_some(0))
    }

    fn hear(&mut self, at: usize, now: f32, bar: f32) {
        if self.tap.is_none() {
            if now <= bar || self.taps >= TAPS || self.last.is_some_and(|l| at - l < TAP_GAP) {
                return;
            }
            (self.tap, self.last) = (Some(at), Some(at));
            self.taps += 1;
            self.heard.clear();
        }
        self.heard.push(now);
        if self.heard.len() < FAST + 5 {
            return;
        }
        self.tap = None;
        let Some(d) = self.found(bar) else {
            return;
        };
        self.same = if self.same > 0 && d.abs_diff(self.was) <= 1 {
            self.same + 1
        } else {
            1
        };
        self.was = d;
        if self.same >= AGREE {
            self.fast = Some(d);
        }
    }

    /// 晚幾格聽到小、大、小。一格可能一半大一半小，只看一定整格都小（或大）的
    fn found(&self, bar: f32) -> Option<usize> {
        let h = &self.heard;
        (1..=FAST).find(|&d| {
            let up = h[d - 1]
                .max(h[d.saturating_sub(2)])
                .min(h[d + 2].max(h[d + 3]));
            up > bar * 0.5 && h[d].max(h[d + 4]) < up * 0.4
        })
    }

    fn low(&self, at: usize) -> bool {
        self.tap.is_some_and(|t| TAP.get(at - t) == Some(&true))
    }
}

impl Chat {
    pub fn new(barge: bool) -> Self {
        Chat {
            barge,
            learning: false,
            lasting: false,
            slips: Slips::default(),
            rest: Vec::new(),
            buf: Vec::new(),
            base: 0,
            at: 0,
            floor: Floor::default(),
            loud: 0,
            first: None,
            last: 0,
            spoke: None,
            from: From::Quiet,
            froms: BTreeMap::new(),
            bar: 0.0,
            peak: [0.0; HOLD],
            dip: None,
            again: false,
            gain: 1.0,
            soft: 0,
            top: 0.0,
            run: (0, 0.0, 0.0),
            lap: Lap::default(),
            device: String::new(),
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
        self.barge && !self.learning && !self.slips.deaf()
    }

    /// 聽到的是她自己的聲音（`level` 多大聲）：之後要比它大聲才算插話，不會因此不聽
    fn echoed(&mut self, level: f32) {
        self.bar = self.bar.max(level * 1.5).min(0.25);
        self.hers = (0, 0);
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
        self.volume();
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

    /// 她在念：門檻高一點（回音消不乾淨），0.24 秒有聲音就停（她小聲後還一直有聲音的更早，見 [`EASE`]）。只說「停」「欸」也要停，所以不多等：
    /// 停錯的（咳嗽、她自己的聲音）聽寫回來會接著念
    fn over_her(&mut self, floor: f32) -> Option<Event> {
        if !self.barge() {
            self.deaf = Some(self.at);
            self.loud = 0;
            return None;
        }
        let v = self.peak.iter().copied().fold(0.0, f32::max);
        let low = (floor * 4.0).clamp(0.02, 0.08);
        let bar = low.max(self.bar);
        let firm = self.slips.firm();
        let loud = if firm { self.sure(bar, floor) } else { v > bar };
        let his = !firm && self.still(bar, floor);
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
        if self.hits(16) < if firm { SURE_HITS } else { 12 } && !his {
            return None;
        }
        self.lap.tap = None;
        // 確認才停的晚一點才停，句首在更前面
        self.begin(if firm { SURE + 16 } else { 16 }, From::Over);
        Some(Event::Cut)
    }

    /// 量過她的回音小得夠快：這一格過了門檻就叫她小聲。她該小下去了還一直有聲音，就是別的：回要不要停。
    /// 還沒量到、小得不夠快：只量，停不停照舊
    fn still(&mut self, bar: f32, floor: f32) -> bool {
        let now = self.peak[self.at % HOLD];
        let Some(lap) = self.lap.fast else {
            self.lap.hear(self.at, now, bar);
            if self.lap.done().is_some() {
                self.keep();
            }
            return false;
        };
        if now > bar {
            self.dip();
        }
        let gone = self.gain <= SOFT && self.at - self.soft >= lap;
        if !gone {
            self.top = self.top.max(now);
        }
        let left = if gone {
            self.top * SOFT * SPARE + floor
        } else {
            0.0
        };
        let (n, top, late) = self.run;
        self.run = if now > left.max(bar * EASE) {
            let late = if n < HIT { late } else { late.max(now) };
            (n + 1, top.max(now), late)
        } else {
            (0, 0.0, 0.0)
        };
        gone && self.at - self.soft >= lap + ALONE && self.run.2 > self.run.1 * LATE
    }

    /// 確認才停：有聲音就叫她小聲，等久一點（不用知道一圈多久），她那份該小下去了，這一格還有聲音嗎
    fn sure(&mut self, bar: f32, floor: f32) -> bool {
        let now = self.peak[self.at % HOLD];
        if now > bar {
            self.dip();
        }
        if self.gain > SOFT || self.at - self.soft < SURE {
            self.top = self.top.max(now);
            return false;
        }
        now > (self.top * SOFT * SPARE + floor).max(bar * EASE)
    }

    /// 留著給下一支麥克風：還是這組裝置、沒被 [`forget`] 才留
    fn keep(&self) {
        if let Some((_, n)) = kept().as_mut().filter(|k| k.0 == self.device) {
            *n = self.lap.done();
        }
    }

    /// 她在念，有聲音：先變小聲
    fn dip(&mut self) {
        let last = self.dip.replace(self.at);
        if !self.soft_since(last, SOFT_HOLD) {
            self.again = self.soft_since(last, SOFT_AGAIN);
            (self.soft, self.top, self.run) = (self.at, self.peak[self.at % HOLD], (0, 0.0, 0.0));
        }
    }

    fn soft_since(&self, dip: Option<usize>, n: usize) -> bool {
        dip.is_some_and(|d| self.at - d < n)
    }

    /// 這一格她放幾成。停下來聽他講的時候也留著小聲：App 真的停住之前還有一小段
    fn volume(&mut self) {
        if self.lap.fast.is_none() && !self.slips.firm() {
            self.gain = if self.lap.low(self.at) { SOFT } else { 1.0 };
            return;
        }
        let his = self.first.is_some() && self.from == From::Over;
        self.gain = if his || self.soft_since(self.dip, SOFT_HOLD) {
            SOFT
        } else {
            (self.gain + 1.0 / if self.again { RISE_SLOW } else { RISE }).min(1.0)
        };
    }

    /// 她的聲音要小百分之幾（[`Heard::less`]）
    fn less(&self) -> u8 {
        ((1.0 - self.gain) * 100.0).round() as u8
    }

    fn quiet(&mut self, v: f32, floor: f32) -> Option<Event> {
        if self.deaf.is_some_and(|d| self.at - d < RING) {
            return None;
        }
        self.loud = self.loud << 1 | u32::from(v > (floor * 3.0).clamp(0.008, 0.06));
        if self.hits(10) >= 6 {
            let near = self.near(NEAR);
            self.begin(10, if near { From::Near } else { From::Quiet });
            return Some(Event::Talk);
        }
        None
    }

    fn begin(&mut self, back: usize, from: From) {
        self.first = Some(self.at.saturating_sub(back));
        self.last = self.at;
        self.more = false;
        self.from = from;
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
        self.froms.insert(self.sent, self.from);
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
    /// 她的聲音現在要小百分之幾（0 是平常）：[`crate::turns::code`] 帶給手機，電腦版 voice-cpal 自己照做
    pub less: u8,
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
    /// 她在念時一直停錯就改成念完才聽（[`Heard::barge`] 變 false），記在 `slips`：同一次聊天每次都給同一份
    pub fn open(barge: bool, slips: &Slips) -> Self {
        let mut c = Chat::new(barge);
        c.lasting = true;
        c.slips = slips.clone();
        Live(Mutex::new(Some(c)))
    }

    /// 回音消除還在學（剛開始念的那幾秒）：先照她念完才聽，學會了再給 `false`
    pub fn learning(&self, still: bool) {
        self.with(|c| c.learning = still);
    }

    /// 現在用哪支麥克風、哪副喇叭（App 取的名字，換了就要不一樣）。開好麥克風、聊到一半換了都叫：
    /// 跟上次一樣就用上次量的一圈，她的聲音不用再忽大忽小量一輪；不一樣就丟掉重量。
    /// 分不出來的平台不叫、或給空的：每次開麥克風都重量，也不留
    pub fn device(&self, name: &str) {
        self.with(|c| {
            if c.device == name {
                return;
            }
            c.device = name.to_owned();
            c.lap = Lap::default();
            if name.is_empty() {
                return;
            }
            let mut k = kept();
            match k.as_ref().filter(|k| k.0 == name) {
                Some((_, n)) => c.lap = Lap::again(*n),
                None => *k = Some((name.to_owned(), None)),
            }
        });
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
            less: c.less(),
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
        let Some((Some(pcm), Some(from))) = self.with(|c| (c.take(n), c.froms.remove(&n))) else {
            return Said::Drop;
        };
        let over = from != From::Quiet;
        // 她是在這段聲音開頭停下來的，不是聽寫回來的時候
        let long = Duration::from_millis(20) * (pcm.len() / FRAME) as u32;
        let cut = Instant::now().checked_sub(long);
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
                Said::Text(_) | Said::Hold => c.slips.right(from != From::Over),
                // 真的停了她才算；她剛念完那一聲沒停到，沒開邊念邊聽的更不會停
                Said::Again if from == From::Over && c.lasting => {
                    // 一直停錯：可能只換了喇叭，久了也不準，重量
                    if c.slips.wrong_at(cut.unwrap_or_else(Instant::now)) {
                        c.lap = Lap::default();
                        c.keep();
                    }
                }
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
    fn 她在念時插話_馬上停_句首沒被切掉() {
        let mut c = Chat::new(true);
        let e = run(
            &mut c,
            &sound(&[(1.0, 0.0), (1.5, 0.3), (1.0, 0.0)]),
            SPEAKING,
        );
        assert_eq!(kinds(&e), [Event::Cut, Event::Send(1)]);
        assert!(e[0].0 <= 1.3, "{e:?}");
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

    const HERS: &str = "上升邊來的時候，計數器把 q 加一。";

    /// 有一聲：`over` 她正在念，不然是她念完三秒後。聽寫成 `text`。回聽到了沒、現在能不能插話
    fn once(live: &Live, over: bool, text: &str) -> (bool, bool) {
        let s = sound(&[(3.0, 0.0), (1.0, 0.4), (1.0, 0.0)]);
        let mut n = None;
        for (i, b) in s.chunks(1600).enumerate() {
            let now = if i < 40 && over {
                Hers::Speaking
            } else {
                Hers::Quiet
            };
            if let Some(Event::Send(k)) = live.hear(b, now).unwrap().event {
                n = Some(k);
            }
        }
        if let Some(n) = n {
            // 她的聲音會把門檻調高，這裡每次都一樣大聲：還回去
            live.say(n, HERS, |_| Ok(Some(text.to_owned())));
            live.with(|c| c.bar = 0.0);
        }
        (n.is_some(), live.hear(&[], Hers::Quiet).unwrap().barge)
    }

    // mutation：wrong 不看 WRONG → 一直停在自己的聲音上；right 不歸零 → 早就停錯過兩次的，再錯一次就要確認；
    // rest 不記 → 還是插得了話；right 不看 quiet → 她在念時的也恢復；firm 不看 → 三次就不聽
    #[test]
    fn 連續三次停錯_剩下的念完才聽_她沒在念時他講一句就恢復() {
        let slips = Slips::default();
        let live = Live::open(true, &slips);
        assert_eq!(once(&live, true, ""), (true, true));
        assert_eq!(once(&live, true, ""), (true, true));
        assert_eq!(once(&live, true, "那為什麼要等"), (true, true), "真的是他");
        assert_eq!(once(&live, true, "謝謝觀看"), (true, true));
        assert_eq!(once(&live, true, ""), (true, true));
        assert!(!slips.firm());
        assert_eq!(once(&live, true, "計數器把 q 加一"), (true, true));
        assert!(slips.firm(), "先改成確認才停");
        assert_eq!(once(&live, true, ""), (true, true));
        assert_eq!(once(&live, true, ""), (true, true));
        assert_eq!(slips.note(), Some(stay::FIRM));
        assert_eq!(once(&live, true, "計數器把 q 加一"), (true, false));
        assert_eq!((slips.note(), slips.note()), (Some(stay::RESTED), None));
        assert_eq!(once(&live, true, "那為什麼要等"), (false, false), "不聽了");
        // 不是他講的都不恢復
        for text in ["", "謝謝觀看"] {
            assert_eq!(once(&live, false, text), (true, false), "{text}");
        }
        assert_eq!(once(&live, false, "那為什麼要等"), (true, true));
        assert!(!slips.firm());
        assert_eq!(once(&live, true, ""), (true, true), "從頭數");
    }

    /// 停錯到剩下的念完才聽
    fn rested(slips: &Slips) {
        (0..2 * WRONG).for_each(|_| _ = slips.wrong());
        assert!(slips.deaf());
    }

    // mutation：不看 WHILE → 隔 61 秒的也湊滿；不看 ALL → 每 30 秒停一次永遠不管；right 不清 → 他講過話還接著算
    #[test]
    fn 停錯只算最近一分鐘的_總共太多次也算() {
        let sec = |n: u64| Duration::from_secs(n);
        let (slips, t) = (Slips::default(), Instant::now());
        assert!(!slips.wrong_at(t) && !slips.wrong_at(t + sec(1)));
        assert!(!slips.wrong_at(t + sec(61)), "隔太久");
        assert!(!slips.wrong_at(t + sec(62)) && slips.wrong_at(t + sec(63)));
        assert!(slips.firm() && !slips.deaf());

        let slips = Slips::default();
        let every = |from: u64| {
            (0..ALL as u64)
                .map(|i| slips.wrong_at(t + sec(from + 30 * i)))
                .collect::<Vec<_>>()
        };
        slips.wrong_at(t);
        slips.right(false);
        let mut want = [false; ALL];
        want[ALL - 1] = true;
        assert_eq!(every(30), want, "平常");
        assert!(slips.firm() && !slips.deaf());
        assert_eq!(every(900), want, "確認才停");
        assert!(slips.deaf());
    }

    /// 站長 12/27：按了講解，她一個人念了一分多鐘，他開口她不停。她自己的聲音一直漏進來（不管一圈多久、量不量得到），
    /// 念 5 分鐘裡他隨時開口都要停，她自己停錯的愈少愈好
    // mutation：WRONG 滿了就 rest（以前的做法）→ 後面都插不了話；sure 不等 SURE → 160、250 毫秒的照樣一直停錯
    #[test]
    fn 她連講五分鐘_他隨時開口都會停() {
        for late in [2, 5, 8, 12] {
            let (c, said, heard, wrong) = long(late, 1.0, 0.1);
            assert_eq!((said, heard), (10, 10), "晚 {late} 格");
            assert!(c.barge() && wrong <= WRONG, "晚 {late} 格：停錯 {wrong} 次");
        }
    }

    /// 藍牙喇叭晚半秒以上：小聲 0.3 秒後聽到的還是她。確認才停也會停錯，三次內就要退到念完才聽
    // mutation：firm 時不記停錯 → 一直停
    #[test]
    fn 回音晚半秒的_三次內就念完才聽() {
        for late in [25, 35] {
            let (c, _, _, wrong) = long(late, 3.0, 0.0);
            assert!(
                c.slips.deaf() && wrong == 2 * WRONG,
                "晚 {late} 格：{wrong} 次"
            );
        }
    }

    /// 她連念 5 分鐘，回音晚 `late` 格、放大 `times` 倍；每 30 秒他講一秒，`v` 那麼大聲。聽寫一律回空
    /// （最壞的情況，不會幫忙歸零）。回他講了幾次、停了幾次、她自己停錯幾次
    fn long(late: usize, times: f32, v: f32) -> (Chat, usize, usize, usize) {
        let mut c = Chat::new(true);
        let start = Instant::now();
        let (mut less, mut quiet) = (Vec::new(), 0);
        let (mut said, mut heard, mut wrong) = (0, 0, 0);
        for (i, &l) in leaks(127).iter().enumerate() {
            let his = i % (30 * SEC) >= 29 * SEC && v > 0.0;
            said += usize::from(his && i % (30 * SEC) == 29 * SEC);
            let was = i.checked_sub(late).map_or(0, |i| less[i]);
            let hers = l * times * (1.0 - f32::from(was) / 100.0);
            let v = 0.004 + hers.hypot(if his { v } else { 0.0 });
            let f: Vec<i16> = (0..FRAME)
                .map(|k| ((if k % 2 == 0 { v } else { -v }) * 32767.0) as i16)
                .collect();
            if i >= quiet && c.hear(&f, Hers::Speaking) == Some(Event::Cut) {
                if his {
                    heard += 1;
                    let after = i % (30 * SEC) - 29 * SEC;
                    assert!(after <= 35, "晚 {late} 格：{after} 格才停");
                } else {
                    wrong += 1;
                    if c.slips
                        .wrong_at(start + Duration::from_millis(20) * i as u32)
                    {
                        c.lap = Lap::default();
                    }
                }
                quiet = i + SEC;
                (c.first, c.loud, c.peak, c.dip) = (None, 0, [0.0; HOLD], None);
            }
            less.push(c.less());
        }
        (c, said, heard, wrong)
    }

    /// 停錯是她停下來那一刻，不是聽寫回來那一刻：後端慢，隔很久的兩次不能擠在一起
    // mutation：say 用聽寫回來的時間 → 紅
    #[test]
    fn 停錯的時間照她停下來那一刻() {
        let slips = Slips::default();
        let live = Live::open(true, &slips);
        let t = Instant::now();
        once(&live, true, "");
        assert!(slips.get().wrong[0] < t);
    }

    /// 確認才停：只有她自己的回音，念 5 分鐘一次都不停，也沒有東西送去聽寫
    // mutation：sure 不看 top（剩下的也算）→ 大聲的會停；volume 不看 firm → 她沒變小聲，一直停
    #[test]
    fn 確認才停_只有她自己的回音_五分鐘一次都不停() {
        for times in [1.0, 3.0] {
            for late in [2, 5, 8, 12] {
                let mut c = Chat::new(true);
                (0..WRONG).for_each(|_| _ = c.slips.wrong());
                let leak: Vec<f32> = leaks(120).iter().map(|v| v * times).collect();
                assert!(leak.len() > 290 * SEC);
                let (cuts, soft) = talk_on(&mut c, &leak, &[], late);
                assert_eq!((cuts, c.sent), (vec![], 0), "{times} 倍、晚 {late} 格");
                assert!(soft > 0 && c.barge());
            }
        }
    }

    /// 確認才停的時候：打字、敲桌子不停，講兩三個字會停，句首留得住
    // mutation：SURE_HITS 改成 1 → 打字會停；begin 照舊 16 格 → 句首不見
    #[test]
    fn 確認才停_打字敲桌子不停_講話會停_句首還在() {
        let hear = |other: &[f32]| {
            let mut c = Chat::new(true);
            (0..WRONG).for_each(|_| _ = c.slips.wrong());
            other
                .iter()
                .position(|v| {
                    let v = 0.004 + v;
                    let f: Vec<i16> = (0..FRAME)
                        .map(|k| ((if k % 2 == 0 { v } else { -v }) * 32767.0) as i16)
                        .collect();
                    c.hear(&f, Hers::Speaking) == Some(Event::Cut)
                })
                .map(|i| (i, c.first.unwrap()))
        };
        let keys: Vec<f32> = (0..200)
            .map(|i| 0.06 * (-((i % 9) as f32) / 0.6).exp())
            .collect();
        for (what, other) in [
            ("打字", keys),
            ("敲桌子", burst(3, 0.4)),
            ("咳一聲", burst(15, 0.3)),
        ] {
            assert_eq!(hear(&other), None, "{what}");
        }
        // 字和字中間有空檔
        let words = [
            vec![0.0; SEC],
            [vec![0.1; 8], vec![0.0; 5]].concat().repeat(4),
        ]
        .concat();
        assert!(hear(&words).is_some(), "一整句");
        for v in [0.03, 0.1, 0.4] {
            let (at, first) = hear(&burst(40, v)).expect("沒停");
            assert!(at - SEC <= 30, "{v}：{} 格才停", at - SEC);
            assert!(first <= SEC + 5, "{v}：句首在 {first}");
        }
    }

    // mutation：wrong 看 over（含她剛念完的 Near）→ 兩種都說「一直聽到她自己」；不看 → 也是
    #[test]
    fn 沒停到她的雜音不算停錯_沒開邊念邊聽的都不算() {
        for (barge, after) in [(false, 0.5), (true, 0.5), (false, 2.0), (true, 2.0)] {
            let slips = Slips::default();
            let live = Live::open(barge, &slips);
            for _ in 0..9 {
                let s = sound(&[(1.0 + after, 0.0), (0.4, 0.3), (1.0, 0.0)]);
                let mut sent = None;
                for (i, b) in s.chunks(FRAME).enumerate() {
                    let now = if i < SEC { Hers::Speaking } else { Hers::Quiet };
                    match live.hear(b, now).unwrap().event {
                        Some(Event::Send(n)) => sent = Some(n),
                        e => assert_ne!(e, Some(Event::Cut)),
                    }
                }
                let said = live.say(sent.unwrap(), HERS, |_| Ok(Some(String::new())));
                assert_eq!(said, Said::Again);
            }
            assert!(!slips.deaf() && slips.note().is_none(), "{barge} {after}");
        }
    }

    /// 她剛念完 1 秒內他接話，也算她沒在念時講的（多半落在這裡）
    // mutation：say 只認 From::Quiet → 他接了話還是不恢復
    #[test]
    fn 她剛念完他馬上接話_也恢復() {
        let slips = Slips::default();
        let live = Live::open(true, &slips);
        rested(&slips);
        let s = sound(&[(1.5, 0.0), (1.0, 0.4), (1.0, 0.0)]);
        let mut sent = None;
        for (i, b) in s.chunks(FRAME).enumerate() {
            let now = if i < SEC { Hers::Speaking } else { Hers::Quiet };
            if let Some(Event::Send(n)) = live.hear(b, now).unwrap().event {
                sent = Some(n);
            }
        }
        live.say(sent.unwrap(), HERS, |_| Ok(Some("那為什麼要等".into())));
        assert!(!slips.deaf());
    }

    // mutation：say 一律 right(true) → 她在念時插的那句晚回來也恢復；Again 不看 from → 旁邊的雜音也算停錯
    #[test]
    fn 晚回來的插話不恢復_她沒在念時的雜音不算停錯() {
        let slips = Slips::default();
        let live = Live::open(true, &slips);
        for _ in 0..4 {
            assert_eq!(once(&live, false, ""), (true, true));
        }
        let s = sound(&[(1.0, 0.0), (1.0, 0.4), (1.0, 0.0)]);
        let n = s.chunks(1600).find_map(|b| {
            let e = live.hear(b, Hers::Speaking).unwrap().event;
            matches!(e, Some(Event::Send(_))).then_some(e)
        });
        let Some(Some(Event::Send(n))) = n else {
            panic!("沒停")
        };
        live.hear(&s[32_000..], Hers::Speaking);
        rested(&slips);
        let said = live.say(n, HERS, |_| Ok(Some("那為什麼要等".into())));
        assert_eq!(said, Said::Text("那為什麼要等".into()));
        assert!(slips.deaf());
    }

    // mutation：Live::open 不收 slips → 重開麥克風就歸零；ROUNDS 不看 → 第三回還恢復
    #[test]
    fn 停錯幾次跟著整次聊天_麥克風重開不歸零_三回就整次不聽() {
        let slips = Slips::default();
        for round in 1..=3 {
            for i in 1..=6 {
                // 每次都是新開的麥克風
                let live = Live::open(true, &slips);
                assert_eq!(once(&live, true, ""), (true, i < 6), "{round} 回 {i} 次");
            }
            let live = Live::open(true, &slips);
            assert_eq!(slips.for_good(), round == 3);
            assert_eq!(once(&live, false, "好了沒"), (true, round < 3), "{round}");
        }
        assert_eq!(slips.note(), Some(stay::DEAFENED));
        let new = Live::open(true, &Slips::default());
        assert!(once(&new, false, "好了沒").1, "下一次聊天是新的");
    }

    // mutation：right 把 broken 也清掉 → 沒有回音消除還邊念邊聽
    #[test]
    fn 回音消除壞了就整次不聽_他講話也不恢復() {
        let slips = Slips::default();
        let live = Live::open(true, &slips);
        slips.broke();
        assert_eq!(once(&live, false, "好了沒"), (true, false));
        assert!(slips.for_good() && slips.note().is_none(), "原因由 App 寫");
        assert!(
            !Live::open(true, &slips)
                .hear(&[], Hers::Quiet)
                .unwrap()
                .barge
        );
    }

    // mutation：barge() 不看 learning → 第一秒就停；learning 記進 slips → 畫面說壞了
    #[test]
    fn 回音消除還在學時她念完才聽_學會了就能插話_不算壞了() {
        let slips = Slips::default();
        let live = Live::open(true, &slips);
        let cut = || {
            let s = sound(&[(0.5, 0.0), (1.0, 0.3)]);
            (s.chunks(640)).any(|b| {
                let h = live.hear(b, Hers::Speaking).unwrap();
                h.event == Some(Event::Cut)
            })
        };
        live.learning(true);
        assert!(!cut() && !slips.deaf());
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
    fn 她在念時_只說一個字也停_字和字中間小聲也停() {
        for long in [0.2, 0.3, 0.4] {
            let mut c = Chat::new(true);
            let s = sound(&[(1.0, 0.0), (long, 0.3), (1.0, 0.0)]);
            let e = run(&mut c, &s, SPEAKING);
            assert_eq!(kinds(&e), [Event::Cut, Event::Send(1)], "{long} 秒");
        }
        // 敲一下桌子不算
        let mut c = Chat::new(true);
        let s = sound(&[(1.0, 0.0), (0.1, 0.3), (1.0, 0.0)]);
        assert!(run(&mut c, &s, SPEAKING).is_empty());
        // 她的聲音漏進來過，門檻調高了：每個字中間都掉到門檻以下
        let mut c = Chat::new(true);
        c.echoed(0.1);
        let mut s = vec![(1.0, 0.0)];
        s.extend((0..8).flat_map(|_| [(0.08, 0.4), (0.06, 0.1)]));
        let e = run(&mut c, &sound(&s), SPEAKING);
        assert_eq!(kinds(&e), [Event::Cut]);
        assert!(e[0].0 <= 1.5, "{e:?}");
    }

    /// 每格多大聲：她自己漏進來的（`leak`，跟著她變小聲，`late` 格後才聽得到）加別的聲音（`other`，不跟著）。
    /// 回第一次停是第幾格、到那時（或最後）每格叫她小百分之幾
    fn room(leak: &[f32], other: &[f32], late: usize) -> (Option<usize>, Vec<u8>) {
        let mut c = Chat::new(true);
        // 已經量過了；0.1 秒以上的當成量不到
        (c.lap.fast, c.lap.taps) = ((late <= FAST).then_some(late), TAPS);
        let mut less = Vec::new();
        for i in 0..leak.len().max(other.len()) {
            let at = |v: &[f32]| v.get(i).copied().unwrap_or(0.0);
            let was = i.checked_sub(late).map_or(0, |i| less[i]);
            let v = 0.004 + (at(leak) * (1.0 - f32::from(was) / 100.0)).hypot(at(other));
            // 有正有負、每個一樣大：這一格的音量就是 v
            let f: Vec<i16> = (0..FRAME)
                .map(|k| ((if k % 2 == 0 { v } else { -v }) * 32767.0) as i16)
                .collect();
            let e = c.hear(&f, Hers::Speaking);
            less.push(c.less());
            if e == Some(Event::Cut) {
                return (Some(i), less);
            }
        }
        (None, less)
    }

    /// 前面安靜 1 秒，再來 `n` 格這麼大聲，後面安靜 1 秒
    fn burst(n: usize, v: f32) -> Vec<f32> {
        [vec![0.0; SEC], vec![v; n], vec![0.0; SEC]].concat()
    }

    /// 開口後幾秒停
    fn stops(other: &[f32]) -> Option<f32> {
        room(&[], other, 5)
            .0
            .map(|i| (i + 1 - SEC) as f32 / SEC as f32)
    }

    // mutation：volume 不變小聲（gain 一律 1）、或 over_her 不叫 dip → 第一段就停了
    #[test]
    fn 她自己的回音忽大忽小_變小聲一下_不會停() {
        // 平常只漏一點點，每兩秒大聲 0.2–0.4 秒，大聲到過門檻一倍多
        let mut leak = Vec::new();
        for i in 0..30 {
            leak.extend(vec![0.001; 2 * SEC]);
            leak.extend(vec![[0.03, 0.05, 0.04][i % 3]; 10 + i % 3 * 5]);
        }
        leak.extend(vec![0.001; 2 * SEC]);
        // 從變小聲到麥克風聽到變小聲：0.1 秒內
        for late in 1..=FAST {
            let (cut, less) = room(&leak, &[], late);
            assert_eq!(cut, None, "晚 {late} 格");
            assert!(less.contains(&85) && less.last() == Some(&0));
        }
        // 繞一圈太久來不及：照舊停，聽寫是空的才接著念，她也不忽大忽小
        let (cut, less) = room(&leak, &[], 15);
        assert!(cut.is_some() && less.iter().all(|&n| n == 0));
    }

    /// 她的聲音一直漏一點點、小聲說「停」：現在是兩個加起來才過門檻。變小聲後少了她那份，照樣要停
    // mutation：still 一律回 false、EASE 改成 1、ALONE 改成 8 → 停不住
    #[test]
    fn 她一直漏一點點_變小聲後小聲說停照樣停() {
        // 她的音量忽有忽無，跟真的講話一樣
        let leak: Vec<f32> = (0..3 * SEC)
            .map(|i| [0.016, 0.016, 0.0, 0.016, 0.002][i % 5])
            .collect();
        // 兩個字，中間小聲：加上她漏的才一直過門檻
        let mut stop = vec![0.0; 3 * SEC];
        stop[2 * SEC..2 * SEC + 14].fill(0.012);
        (stop[2 * SEC], stop[2 * SEC + 9]) = (0.03, 0.03);
        let old = room(&leak, &stop, 15).0;
        assert!(old.is_some_and(|i| i < 2 * SEC + 13), "以前：{old:?}");
        for late in 1..=FAST {
            assert_eq!(room(&leak, &[], late).0, None, "沒人講話不停");
            let at = room(&leak, &stop, late).0;
            assert!(at.is_some_and(|i| i <= 2 * SEC + 9), "晚 {late} 格：{at:?}");
        }
    }

    /// 很大聲的回音，變小聲之後還剩一點：不能又湊過放低的門檻
    // mutation：不看 left → 剩下的當成他在講，停了
    #[test]
    fn 變小聲後剩下的回音不算他在講() {
        let leak: Vec<f32> = [vec![0.001; SEC], vec![0.1; 20], vec![0.001; SEC]].concat();
        for late in 1..=5 {
            assert_eq!(room(&leak, &[], late).0, None, "晚 {late} 格");
        }
    }

    // mutation：門檻或要幾格改高了 → 比 0.24 秒慢；變小聲那幾格不算 → 短的「停」停不住
    #[test]
    fn 變小聲不影響停不停_不會比較慢() {
        assert_eq!(stops(&burst(2, 0.4)), None, "敲一下桌子");
        assert_eq!(stops(&burst(3, 0.4)), None, "敲一下桌子");
        for (n, v, what) in [
            (15, 0.4, "關門"),
            (15, 0.25, "咳嗽"),
            (8, 0.1, "很快的「停」"),
            (12, 0.03, "小聲說停"),
            (25, 0.12, "平常聲說等一下"),
            (250, 0.4, "大聲講一長句"),
        ] {
            let at = stops(&burst(n, v));
            assert!(at.is_some_and(|t| t <= 0.24), "{what}：{at:?}");
        }
        // 一開口很大聲、後面小下去：小到跟她剩下的回音分不出來，也照原本的 0.24 秒停
        let fade = [vec![0.0; SEC], vec![0.4; 4], vec![0.06; 20], vec![0.0; SEC]].concat();
        assert_eq!(stops(&fade), Some(0.24), "講得越來越小聲");
    }

    /// 每格多大聲：從還沒量過開始連著聊，停了就安靜 1 秒再接著念。`tap`：量不量（不量就是照以前的做法）。
    /// 回停在哪幾格、量出來幾格、她一共小聲幾格
    fn talk(
        leak: &[f32],
        other: &[f32],
        late: usize,
        tap: bool,
    ) -> (Vec<usize>, Option<usize>, usize) {
        let mut c = Chat::new(true);
        if !tap {
            c.lap.taps = TAPS;
        }
        let (cuts, soft) = talk_on(&mut c, leak, other, late);
        (cuts, c.lap.fast, soft)
    }

    fn talk_on(c: &mut Chat, leak: &[f32], other: &[f32], late: usize) -> (Vec<usize>, usize) {
        let (mut cuts, mut less, mut quiet) = (Vec::new(), Vec::new(), 0);
        for (i, &hers) in leak.iter().enumerate() {
            let was = i.checked_sub(late).map_or(0, |i| less[i]);
            let hers = if i < quiet {
                0.0
            } else {
                hers * (1.0 - f32::from(was) / 100.0)
            };
            let v = 0.004 + hers.hypot(other.get(i).copied().unwrap_or(0.0));
            let f: Vec<i16> = (0..FRAME)
                .map(|k| ((if k % 2 == 0 { v } else { -v }) * 32767.0) as i16)
                .collect();
            if i >= quiet && c.hear(&f, Hers::Speaking) == Some(Event::Cut) {
                cuts.push(i);
                quiet = i + SEC;
                // 聽寫是空的，接著念
                (c.first, c.loud, c.peak, c.dip) = (None, 0, [0.0; HOLD], None);
            }
            less.push(c.less());
        }
        let soft = less.iter().filter(|&&n| n > 0).count();
        (cuts, soft)
    }

    /// 平常只漏一點，每 2 秒左右大聲 0.3–0.5 秒，忽大忽小
    fn leaks(n: usize) -> Vec<f32> {
        let mut v = Vec::new();
        for i in 0..n {
            v.extend(vec![0.001; 2 * SEC + i % 7]);
            v.extend((0..15 + i % 3 * 5).map(|k| [0.05, 0.08, 0.06, 0.07][(i + k) % 4]));
        }
        v
    }

    // mutation：FAST 放到 15 → 160 毫秒也變小聲；AGREE 改成 1000 → 40、100 毫秒量不到，一直停；改成 1 → 量一次就信；TAPS 改成 1000 → 太久的一直量；
    // TAP 的大聲那兩格也小聲 → 量不到
    #[test]
    fn 一圈多久自己量_零點一秒內才變小聲_太久就跟以前每一格都一樣() {
        let leak = leaks(40);
        for ms in [40, 100, 160, 250] {
            let late = ms / 20;
            let (was, _, _) = talk(&leak, &[], late, false);
            let (now, lap, soft) = talk(&leak, &[], late, true);
            assert_eq!(was.len(), 40, "以前每次都停");
            if ms <= 100 {
                assert_eq!(lap, Some(late), "{ms} 毫秒");
                assert_eq!(now, was[..3], "{ms} 毫秒：量到之後都不停");
            } else {
                assert_eq!((lap, now), (None, was), "{ms} 毫秒");
                assert!(soft <= 12 * 4, "只有量的那幾次小聲：{soft}");
            }
        }
    }

    // mutation：hear 不看有沒有聲音就量、found 一律回 1 → 沒有回音也變小聲
    #[test]
    fn 沒有回音就量不到_跟以前每一格都一樣() {
        // 他一直插話，她的聲音沒有漏進來
        let other: Vec<f32> = (leaks(40).iter().map(|v| v * 3.0)).collect();
        let none = vec![0.0; other.len()];
        let (was, _, _) = talk(&none, &other, 2, false);
        assert_eq!(was.len(), 40);
        for late in [2, 5, 8] {
            let (now, lap, _) = talk(&none, &other, late, true);
            assert_eq!((now, lap), (was.clone(), None));
        }
    }

    /// 量到一半停下來：這次不算，等她再念才重新量。留著的話，停下來前後的聲音會接成同一次
    // mutation：over_her 停的時候不清 tap → 還在量
    #[test]
    fn 量到一半停下來_這次不算() {
        let mut c = Chat::new(true);
        // 先一聲短的開始量第一次；第二次要隔 TAP_GAP 才量，量到一半剛好停
        let mut cut = false;
        for i in 0..TAP_GAP + 40 {
            let v = if i < 10 || (13..30).contains(&i) {
                0.001
            } else {
                0.4
            };
            let f: Vec<i16> = (0..FRAME)
                .map(|k| ((if k % 2 == 0 { v } else { -v }) * 32767.0) as i16)
                .collect();
            let tapping = c.lap.tap.is_some();
            if c.hear(&f, Hers::Speaking) == Some(Event::Cut) {
                assert!(tapping, "停在量到一半的時候，這題才有用");
                assert_eq!(c.lap.tap, None);
                cut = true;
                break;
            }
        }
        assert!(cut, "沒有停");
    }

    // mutation：found 只看一次小（不看又大、又小）→ 她剛好講完也算量到；最後一格沒到齊就看 → 越界
    #[test]
    fn 量到的要跟放的一樣小大小_剛好講完不算() {
        let found = |heard: &[f32]| {
            Lap {
                heard: heard.to_vec(),
                ..Lap::default()
            }
            .found(0.02)
        };
        let (h, l) = (0.05, 0.008);
        assert_eq!(found(&[h, h, h, l, l, h, h, l, l, h, h]), Some(3));
        // 晚 2.5 格：頭尾那格一半大一半小
        let m = 0.036;
        assert_eq!(found(&[h, h, h, m, l, m, h, m, l, m, h]), Some(4));
        assert_eq!(found(&[h, h, h, h, l, l, l, l, l, l, l]), None, "剛好講完");
        assert_eq!(found(&[h, h, h, h, h, h, h, h, h, l, l]), None, "晚太久");
        let once = [h, h, h, l, l, h, h, h, h, h, h];
        assert_eq!(found(&once), None, "只小一下，剛好講到中間");
        assert_eq!(found(&[h; 11]), None, "別人的聲音不會跟著變");
    }

    /// 打字、敲桌子、放杯子：現在不停的，變小聲之後也不能停
    // mutation：不看 LATE → 放杯子（響得久的）就停
    #[test]
    fn 打字_敲桌子_放杯子_不會停() {
        let ring = |v: f32, tau: f32, n: usize| -> Vec<f32> {
            (0..n).map(|i| v * (-(i as f32) / tau).exp()).collect()
        };
        let keys = |n: usize| ring(0.06, 0.6, n).repeat(12);
        for (what, other) in [
            ("打字慢", keys(12)),
            ("打字快", keys(9)),
            ("敲桌子", ring(0.3, 1.0, 20)),
            ("放杯子", ring(0.05, 3.5, 30)),
            ("放杯子，響得久", ring(0.04, 4.5, 30)),
        ] {
            let other = [vec![0.0; SEC], other, vec![0.0; SEC]].concat();
            for leak in [0.0, 0.004, 0.008] {
                let leak = vec![leak; other.len()];
                let was = room(&leak, &other, 15).0;
                assert_eq!(was, None, "{what}：以前");
                for late in 1..=FAST {
                    assert_eq!(room(&leak, &other, late).0, None, "{what}，晚 {late} 格");
                }
            }
        }
    }

    /// 她漏的一聲先過了門檻，剛小下去那一刻有人敲一下：前面是她的、後面是敲的，兩個接起來不能當成在講話
    // mutation：ALONE 改成 0 → 停了
    #[test]
    fn 她漏的一聲接著敲一下_不會停() {
        for late in 3..=FAST {
            let mut leak = vec![0.0; 3 * SEC];
            leak[SEC..SEC + 10].fill(0.008);
            leak[SEC] = 0.018;
            let mut knock = vec![0.0; 3 * SEC];
            (knock[SEC + late], knock[SEC + late + 1]) = (0.03, 0.01);
            assert_eq!(room(&leak, &knock, 15).0, None, "以前，晚 {late} 格");
            assert_eq!(room(&leak, &knock, late).0, None, "晚 {late} 格");
        }
    }

    /// 只換了喇叭、麥克風沒重開：量的不準了，一直停錯就重量
    // mutation：say 不清 lap → 還是舊的；清了不 keep → 重開麥克風又拿到舊的
    #[test]
    fn 一直停錯就重新量() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        reads(&again("甲"), 3);
        let live = again("甲");
        for i in 0..WRONG {
            assert_eq!(live.with(|c| c.lap.fast), Some(Some(3)), "停錯 {i} 次");
            wrong(&live);
        }
        assert_eq!(live.with(|c| c.lap.fast), Some(None), "確認才停不用它");
        assert!(!live.with(|c| c.slips.deaf()).unwrap());
        assert_eq!(lap(&again("甲")), (None, 0), "留著的也丟了");
    }

    /// 她在念時停錯一次：停了、聽寫是空的
    fn wrong(live: &Live) {
        let n = live.with(|c| {
            c.first = Some(0);
            c.from = From::Over;
            let n = c.send(0);
            c.done.insert(n);
            c.first = None;
            n
        });
        let n = n.unwrap();
        assert_eq!(live.say(n, "", |_| Ok(Some(String::new()))), Said::Again);
    }

    /// 會動到 [`KEPT`] 的一次跑一題
    static ONE: Mutex<()> = Mutex::new(());

    /// 重開一支麥克風
    fn again(name: &str) -> Live {
        let live = Live::open(true, &Slips::default());
        live.device(name);
        live
    }

    /// 她念一陣子，回音晚 `late` 格。回有幾格小聲
    fn reads(live: &Live, late: usize) -> usize {
        live.with(|c| talk_on(c, &leaks(20), &[], late).1).unwrap()
    }

    fn lap(live: &Live) -> (Option<usize>, u32) {
        live.with(|c| (c.lap.fast, c.lap.taps)).unwrap()
    }

    // mutation：keep 不寫 → 重開又重量；device 不比名字 → 換了還用舊的；留著 None 那條 → 換回來還是舊的
    #[test]
    fn 重開麥克風_裝置沒變就用上次量的_換了就重量() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        let a = again("甲");
        reads(&a, 3);
        assert_eq!(lap(&a).0, Some(3));
        a.end();
        let b = again("甲");
        assert_eq!(lap(&b), (Some(3), TAPS), "直接用，不量");
        b.device("甲");
        assert_eq!(lap(&b).0, Some(3));
        // 聊到一半插了耳機；拔掉換回來也重量
        b.device("乙");
        assert_eq!(lap(&b), (None, 0), "換了");
        b.device("甲");
        assert_eq!(lap(&b), (None, 0), "換回來");
        // 還沒量完的不留
        b.with(|c| c.lap.taps = 5);
        b.device("甲");
        assert_eq!(lap(&b), (None, 5), "名字一樣不打斷正在量的");
        assert_eq!(lap(&again("甲")), (None, 0));
    }

    // mutation：done 只回 fast → 每次重開都再試 12 次，她的聲音忽大忽小
    #[test]
    fn 太慢_沒有回音也記著_不再試() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        for (why, late, other) in [("太慢", 9, 0.0), ("沒有回音", 2, 1.0)] {
            forget();
            let live = again("甲");
            let l = leaks(40);
            let (mine, his): (Vec<f32>, Vec<f32>) =
                l.iter().map(|v| (v * (1.0 - other), v * other)).unzip();
            let soft = live.with(|c| talk_on(c, &mine, &his, late).1).unwrap();
            assert!(soft > 0, "{why}：量過");
            assert_eq!(lap(&live), (None, TAPS), "{why}");
            live.end();
            let live = again("甲");
            assert_eq!(lap(&live), (None, TAPS), "{why}");
            assert_eq!(reads(&live, late), 0, "{why}：沒有再小聲");
        }
    }

    // mutation：device 收到空的也留 → 分不出裝置的平台換了耳機還用舊的
    #[test]
    fn 分不出裝置_每次都重量_也不留() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        for _ in 0..2 {
            let live = again("");
            assert_eq!(lap(&live), (None, 0));
            reads(&live, 3);
            assert_eq!(lap(&live).0, Some(3));
            assert_eq!(*kept(), None);
        }
        // 聊到一半變成分不出來
        let live = again("甲");
        reads(&live, 3);
        live.device("");
        assert_eq!(lap(&live), (None, 0));
        live.with(|c| c.lap.taps = TAPS);
        reads(&live, 3);
        assert_eq!(*kept(), Some(("甲".to_owned(), Some(3))), "沒有蓋掉");
    }

    // mutation：forget 不清 → 換了人還在；keep 不看還在不在 → 還開著的那支又放回來
    #[test]
    fn 登出就丟掉_還開著的也不放回來() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        let live = again("甲");
        reads(&live, 3);
        assert_eq!(*kept(), Some(("甲".to_owned(), Some(3))));
        forget();
        assert_eq!(*kept(), None);
        live.with(|c| c.lap = Lap::default());
        reads(&live, 3);
        assert_eq!((lap(&live).0, kept().clone()), (Some(3), None));
        assert_eq!(lap(&again("甲")), (None, 0));
    }

    /// 停錯幾次、講完才聽、多久沒人講話就結束：有沒有留著上次量的都一樣
    // mutation：device 裡換一份新的 Slips、或整個 Chat 重來 → 又開始邊念邊聽、晚結束
    #[test]
    fn 用上次量的_停錯次數和時間不歸零() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        for keep in [false, true] {
            forget();
            if keep {
                reads(&again("甲"), 3);
            }
            let slips = Slips::default();
            let open = || {
                let live = Live::open(true, &slips);
                live.device("甲");
                live
            };
            // 每停錯一次就重開一次麥克風：次數照樣累積
            for i in 0..2 * WRONG {
                assert_eq!(
                    (slips.deaf(), slips.firm()),
                    (false, i >= WRONG),
                    "{keep}：停錯 {i} 次"
                );
                let live = open();
                assert_eq!(live.with(|c| c.barge()), Some(true));
                wrong(&live);
            }
            assert!(slips.deaf(), "{keep}");
            assert_eq!(open().with(|c| c.barge()), Some(false), "{keep}");
            slips.broke();
            assert!(slips.for_good());
            assert_eq!(open().with(|c| c.barge()), Some(false), "{keep}");
            // 沒人講話自己結束的那種：聽到一半給裝置，不會重新算
            let ends = |name: &str| {
                let live = Live::new(false);
                (0..200 * SEC).find(|&i| {
                    if i == 20 * SEC {
                        live.device(name);
                    }
                    let h = live.hear(&[0; FRAME], Hers::Quiet).unwrap();
                    h.event == Some(Event::Idle)
                })
            };
            assert!(ends("").is_some());
            assert_eq!(ends("甲"), ends(""), "{keep}");
        }
    }

    /// 只在記憶體：這裡、開麥克風的兩邊都不把裝置名字和量到的寫檔、寫 log
    // mutation：device 裡加一行 eprintln!、Voice.kt 把 dev 放進 note → 找得到
    #[test]
    fn 裝置名字和量到的不寫檔_不寫_log() {
        let code = include_str!("live.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        for bad in ["fs::", "File", "print", "log::", "tracing", "dbg!"] {
            assert!(!code.contains(bad), "live.rs：{bad}");
        }
        for (file, all) in [
            ("mic.rs", include_str!("../../voice-cpal/src/mic.rs")),
            (
                "Voice.kt",
                include_str!("../../../android/voice/src/main/java/org/quarktech/voice/Voice.kt"),
            ),
        ] {
            assert!(all.contains(".device("), "{file} 有給裝置");
            for bad in [
                "println!", "print!", "log::", "tracing", "dbg!", "println(", "Log.",
            ] {
                assert!(!all.contains(bad), "{file}：{bad}");
            }
            for l in all.lines().filter(|l| l.contains("note(")) {
                assert!(!l.contains("dev") && !l.contains("route"), "{file}：{l}");
            }
        }
    }

    // mutation：放回來那步拿掉（gain 不加）→ 她從此都小聲；一下就回到 1 → 有一格跳太多
    #[test]
    fn 變小聲馬上就小_沒聲音了慢慢放回來_停下來聽他講時也小聲() {
        let (cut, less) = room(&[], &burst(3, 0.4), 1);
        assert_eq!(cut, None);
        assert_eq!((less[SEC - 1], less[SEC]), (0, 85), "第一格就變小聲");
        let back = less[SEC..].iter().position(|&n| n == 0).unwrap();
        assert!((15..35).contains(&back), "半秒左右回到平常：{back}");
        let mut steps = less[SEC..].windows(2);
        assert!(
            steps.all(|w| w[0].saturating_sub(w[1]) < 8),
            "沒有一下跳回來"
        );
        // 停了之後、App 真的停住之前
        let live = Live::open(true, &Slips::default());
        live.with(|c| c.lap.fast = Some(3));
        let s = sound(&[(0.5, 0.0), (1.0, 0.3)]);
        let less: Vec<u8> = (s.chunks(FRAME))
            .map(|b| live.hear(b, Hers::Speaking).unwrap().less)
            .collect();
        assert_eq!(*less.last().unwrap(), 85);
    }

    // mutation：dip 放在 barge() 前面 → 念完才聽的，她也忽大忽小
    #[test]
    fn 念完才聽的_和她沒在念的_都不變小聲() {
        let s = sound(&[(0.5, 0.0), (1.0, 0.3), (0.5, 0.0)]);
        for (barge, hers) in [(false, Hers::Speaking), (true, Hers::Quiet)] {
            let live = Live::open(barge, &Slips::default());
            let mut all = s.chunks(FRAME).map(|b| live.hear(b, hers).unwrap().less);
            assert!(all.all(|n| n == 0), "{barge}");
        }
    }

    #[test]
    fn 認錯成她的聲音_不會整場都難插話() {
        // 他重複她的詞，當成她的了：她再念三秒多、沒有聲音漏進來，門檻就還原
        let mut c = Chat::new(true);
        c.echoed(0.12);
        let e = run(&mut c, &sound(&[(0.5, 0.0), (0.6, 0.15)]), SPEAKING);
        assert_eq!(kinds(&e), [], "剛認錯，要大聲一點");
        let e = run(&mut c, &sound(&[(3.5, 0.0), (0.6, 0.15)]), SPEAKING);
        assert_eq!(kinds(&e), [Event::Cut]);
        // 真的一直漏進來：門檻留著，不會每幾秒又停一次
        let mut c = Chat::new(true);
        c.echoed(0.12);
        let e = run(&mut c, &sound(&[(0.5, 0.0), (12.0, 0.12)]), SPEAKING);
        assert_eq!(kinds(&e), []);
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
