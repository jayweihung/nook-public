//! 一直聊：麥克風開著，從 0.1 秒一塊的聲音切出一句一句，她在念的時候開口就是插話。
//! 切句、送不送、丟不丟在 [`Chat`]（不連網）；[`Live`] 是一次聊天，拿去聽寫、等他真的講完才把字交出去。
//! 播放、麥克風、畫面在各平台。聲音只在記憶體，作廢的、按結束後才回來的都不交出去。
//!
//! 一句的樣子：開口 → 安靜 0.36 秒先送去聽寫（搶時間）→ 看聽到的字（[`crate::ended`]）：
//! 是完整的一句就等到 0.7 秒，看不出來 1.5 秒，停在「然後…」這種地方 3.5 秒。
//! 中途又開口，先送的那次作廢、整句重送。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::alike::Trace;
use crate::ear::{Floor, FRAME};
use crate::ended::{ended, Ended};
use crate::silent::Dead;
use crate::speech::{rms, wav};
use crate::{stay, Fail};

/// 一秒幾格（20 毫秒一格）
const SEC: usize = 50;
/// 安靜多久先送去聽寫
const EARLY: usize = 18;
/// 安靜多久算講完：是完整的一句、看不出來（字還沒回來也是）、還在想。上限寫死，誰都不能讓麥克風等更久
const HUSH: usize = 35;
const PAUSE: usize = 75;
const THINK: usize = 175;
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
/// 她的聲音漏進麥克風幾成（[`Leak`]）：看最近這麼多格她大聲放的，聽到的（扣掉底噪）是放的幾成，由小排到大取
/// 第幾成那格。停下來之前這麼多格可能是他在講，聽寫說停錯了才算
const LEAK: usize = 20 * SEC;
const LEAK_RANK: f32 = 0.9;
const LEAK_HOLD: usize = SEC;
/// 聽過這麼多格才算知道、隔幾格重算一次
const KNOWN: usize = 2 * SEC;
const LEAK_EACH: usize = 10;
/// 放得比這小聲的不看；比算出來的多幾成還算她的
const LEAK_MIN: f32 = 0.01;
const LEAK_SPARE: f32 = 1.25;
/// 門檻到這麼高（現場很吵）就不用這個：他平常的音量只比門檻大一點，扣掉一點就停不到
const LEAK_LOUD: f32 = 0.035;
/// 沒大到那樣，但最近 16 格有這麼多格比平常（中間那格）多這麼多成：她自己不會一直剛好偏大聲，是他在小聲講
const LEAK_ODD: f32 = 1.6;
const ODD_HITS: u32 = 11;
/// 從放出去到聽到，沒量過一圈多久時看最近幾格；量過的多看這幾格
const LEAK_LATE: usize = 15;
const LEAK_NEAR: usize = 2;
/// 同時最多幾句在聽寫；一分鐘送超過這個數就不再搶先送（後端一分鐘 30 句）
const FLYING: usize = 2;
const RUSH: usize = 22;
/// 前面兩句還在聽：隔多久再送、最多幾次
const AGAIN: Duration = Duration::from_millis(400);
const TRIES: usize = 6;
/// 聽寫那邊一時沒接上（[`Fail::Lost`]）：同一段聲音隔 1、2、3、3… 個 [`RETRY`] 再試，最多試這麼久
/// （後端一分鐘只收 30 次，馬上回失敗時不能一秒一次）。
/// 上一句也沒接上就不等了，她才不會每次都停著
const PATIENT: Duration = Duration::from_secs(12);
const RETRY: Duration = Duration::from_secs(1);
/// 聽寫回空的那句，有聲音的滿這麼多格（1 秒）才跟他說沒聽清楚
const SPOKE: usize = SEC;
/// 同一句連幾次聽寫都沒有字，又有聲音就把前面那段丟掉（[`Chat::blank`]）
const BLANKS: u32 = 2;
/// 聽寫那邊沒接上，試過還是不行
pub const LOST: &str = "聽寫沒接上，這句沒聽到。麥克風還開著，再說一次或打字";
pub const UNCLEAR: &str = "這句沒聽清楚，再說一次";
/// 她在念、剛停、在想時聽到的短句（有聲音的不滿 2 秒），比他平常講話小聲到四分之一（12 dB）以下：多半是她漏進麥克風的、
/// 旁邊的電視，聽寫照樣編得出通順的句子。不當成他說的，但要跟他說。平常多大聲看他最近幾句
const FAINT: f32 = 0.25;
const FAINT_LONG: usize = 2 * SEC;
const USUAL: usize = 5;
pub const TOO_FAINT: &str = "這句很小聲，沒當成你說的；是你說的就大聲一點再說一次";
/// 她停下來聽到的短句，音量起伏跟她剛剛放的一樣（[`crate::alike`]）：不小聲也多半是她漏進麥克風的
pub const HER_SOUND: &str = "這句聽起來是喇叭裡她的聲音，沒當成你說的；是你說的就再說一次";
/// 在她聲音變小前幾格就開口了：停的那格是開口再加這麼多（確認才停的更前面）
const AHEAD: usize = 16;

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
    /// 回音消除這次沒啟動過（[`Slips::stalled`]），重開麥克風時再試過了沒
    stall: Stall,
    /// 還沒告訴他的那句
    note: Option<&'static str>,
    /// 他平常多大聲、是哪支麥克風量的（[`Live::device`]）：暫停再回來是同一支就接著用
    usual: Option<(String, VecDeque<f32>)>,
}

/// 只多試一次：每次都不啟動的那台，不要每次重開麥克風都白等
#[derive(Default, PartialEq, Eq)]
enum Stall {
    #[default]
    No,
    Once,
    Tried,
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

    /// 回音消除開成了卻一格都沒送來：這次念完才聽，下次開麥克風再試（[`Slips::again`]），第二次就同 [`Slips::broke`]
    pub fn stalled(&self) {
        let mut s = self.get();
        s.broken = true;
        if s.stall == Stall::No {
            s.stall = Stall::Once;
        }
    }

    /// 要開麥克風了：上次只是沒啟動，再試一次。停錯幾次照算，不歸零
    pub fn again(&self) {
        let mut s = self.get();
        if s.stall == Stall::Once {
            s.stall = Stall::Tried;
            s.broken = false;
        }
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
    /// 她在想，還沒出聲：他多半講完了
    Thinking,
    Quiet,
}

pub struct Chat {
    /// 她在念的時候也聽（有回音消除或戴耳機）
    barge: bool,
    /// 回音消除還在學她的聲音怎麼繞回來：學會前照她念完才聽
    learning: bool,
    /// 安靜也一直聽：什麼時候結束由 [`crate::stay`] 看
    lasting: bool,
    /// 麥克風有沒有聲音進來、系統說這個 App 收不到音（[`Live::silenced`]）
    mic: Dead,
    off: bool,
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
    /// 最近每格聽到多大聲、她放多大聲；送出去的每一次有多像、是不是她的
    trace: Trace,
    likes: BTreeMap<u32, (f32, bool)>,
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
    leak: Leak,
    /// 用哪組麥克風和喇叭（[`Live::device`]），空的是分不出來
    device: String,
    /// 門檻調高後，她念了幾格、其中幾格有聲音漏進來
    hers: (usize, usize),
    /// 最後一次有事（他講話、她在想或在念）、最後一次因為她在念而不聽
    busy: usize,
    deaf: Option<usize>,
    /// 送了幾次、這一句先送的那次、照它聽起來講完了沒要再等幾格
    sent: u32,
    early: Option<u32>,
    wait: usize,
    /// 最近送的那次：第幾次、那時這一句從第幾格起、最後有聲音是第幾格；這一句連幾次沒聽到字、丟掉過夠長的一段
    mark: (u32, usize, usize),
    blanks: u32,
    skipped: bool,
    /// 算數的，照講的順序；交出去就拿掉
    done: BTreeSet<u32>,
    /// 還沒拿走的聲音
    pcm: BTreeMap<u32, Vec<i16>>,
    /// 還在聽寫的有幾次、最近一分鐘每次送出是第幾格
    flying: usize,
    calls: VecDeque<usize>,
    /// 上一句聽寫沒接上
    lost: bool,
    /// 他最近幾句最大多大聲：只算她安靜時講的。這裡只留在記憶體，換裝置就重來（App 可以把 [`Live::sized`] 的數字記一行）；
    /// 同一次聊天重開麥克風接著用（[`Slip::usual`]），不然剛回來時她漏回來的小聲會當成他說的（#1488）
    usual: VecDeque<f32>,
    /// 每次送出去的多長、多大聲（[`Live::sized`]），App 還沒拿走的
    sizes: BTreeMap<u32, Size>,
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

/// 她放多大聲（[`Live::played`]）、平常漏進麥克風幾成：這麼大聲的就認得是她的，不用每次都變小聲來分。
/// 只在記憶體，換裝置、一直停錯就重來。沒給放多大聲的平台跟沒有這個一樣
#[derive(Default)]
struct Leak {
    /// 現在放多大聲（那一格看過了沒）、最近每格放多大聲（新的在後面）
    now: f32,
    used: bool,
    out: VecDeque<f32>,
    /// 她大聲放的那幾格，聽到的是幾成：先放旁邊的、算數的；算出來平常、最多漏幾成
    fresh: VecDeque<f32>,
    /// 停下來之前那幾格：聽寫說是停錯了才算數，他真的在講就丟
    held: VecDeque<f32>,
    seen: VecDeque<f32>,
    fed: usize,
    k: Option<(f32, f32)>,
    /// 最近每格是不是比平常大聲，新的在最低位
    odd: u16,
}

impl Leak {
    /// 這一格聽到這麼大聲，算得出來是她的嗎
    fn hers(&mut self, v: f32, floor: f32, low: f32, lap: Option<usize>) -> bool {
        let n = lap.map_or(LEAK_LATE, |l| l + LEAK_NEAR);
        let out = (self.out.iter().rev().take(n + 1)).fold(self.now, |a, &b| a.max(b));
        if out > LEAK_MIN {
            self.fresh
                .push_back((v * v - floor * floor).max(0.0).sqrt() / out);
            if self.fresh.len() > LEAK_HOLD {
                if let Some(x) = self.fresh.pop_front() {
                    self.learn(x);
                }
            }
        }
        let Some((mid, most)) = self.k else {
            return false;
        };
        let odd = v > low * EASE && v > ((mid * LEAK_ODD).min(most) * out).hypot(floor);
        self.odd = self.odd << 1 | u16::from(odd);
        v <= (most * out * LEAK_SPARE).hypot(floor) && self.odd.count_ones() < ODD_HITS
    }

    /// 停下來是停錯了嗎
    fn judged(&mut self, wrong: bool) {
        let held = std::mem::take(&mut self.held);
        if wrong {
            held.into_iter().for_each(|x| self.learn(x));
        }
    }

    fn learn(&mut self, x: f32) {
        if self.seen.len() == LEAK {
            self.seen.pop_front();
        }
        self.seen.push_back(x);
        self.fed += 1;
        if self.seen.len() >= KNOWN && self.fed.is_multiple_of(LEAK_EACH) {
            let mut s: Vec<f32> = self.seen.iter().copied().collect();
            s.sort_by(f32::total_cmp);
            self.k = Some((s[s.len() / 2], s[(s.len() as f32 * LEAK_RANK) as usize]));
        }
    }

    /// 放了多大聲：這一格還沒看就又問，取大的（麥克風一次給好幾格時）
    fn played(&mut self, v: f32) {
        self.now = if self.used { v } else { self.now.max(v) };
        self.used = false;
    }

    fn next(&mut self) {
        if self.out.len() > LEAK_LATE {
            self.out.pop_front();
        }
        self.out.push_back(self.now);
        self.used = true;
    }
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
            mic: Dead::default(),
            off: false,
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
            trace: Trace::default(),
            likes: BTreeMap::new(),
            bar: 0.0,
            peak: [0.0; HOLD],
            dip: None,
            again: false,
            gain: 1.0,
            soft: 0,
            top: 0.0,
            run: (0, 0.0, 0.0),
            lap: Lap::default(),
            leak: Leak::default(),
            device: String::new(),
            hers: (0, 0),
            busy: 0,
            deaf: None,
            sent: 0,
            early: None,
            wait: PAUSE,
            mark: (0, 0, 0),
            blanks: 0,
            skipped: false,
            done: BTreeSet::new(),
            pcm: BTreeMap::new(),
            flying: 0,
            calls: VecDeque::new(),
            lost: false,
            usual: VecDeque::new(),
            sizes: BTreeMap::new(),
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
        self.leak.next();
        self.trace.push(v, self.leak.now);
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
            None => self.quiet(v, floor, hers),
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
        let low = (floor * 4.0).clamp(0.02, 0.08);
        // 算得出來是她自己的：當成沒聽到。確認才停的本來就不會被她自己的聲音停掉，只說「停一下」也剛好湊滿，不用這個
        let all = self.peak[self.at % HOLD];
        let firm = self.slips.firm();
        if self.leak.hers(all, floor, low, self.lap.fast) && !firm && low < LEAK_LOUD {
            self.peak[self.at % HOLD] = floor;
        }
        let v = self.peak.iter().copied().fold(0.0, f32::max);
        let bar = low.max(self.bar);
        let loud = if firm { self.sure(bar, floor) } else { v > bar };
        let his = !firm && self.still(all, bar, floor);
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
        self.leak.held = std::mem::take(&mut self.leak.fresh);
        // 確認才停的晚一點才停，句首在更前面
        self.begin(if firm { SURE + AHEAD } else { AHEAD }, From::Over);
        // 確認才停的本來就不會被她自己的聲音停掉，不判
        if !firm {
            self.trace.cut();
        }
        Some(Event::Cut)
    }

    /// 量過她的回音小得夠快：這一格過了門檻就叫她小聲。她該小下去了還一直有聲音，就是別的：回要不要停。
    /// 還沒量到、小得不夠快：只量，停不停照舊
    fn still(&mut self, all: f32, bar: f32, floor: f32) -> bool {
        let now = self.peak[self.at % HOLD];
        let Some(lap) = self.lap.fast else {
            self.lap.hear(self.at, all, bar);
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

    fn quiet(&mut self, v: f32, floor: f32, hers: Hers) -> Option<Event> {
        if self.deaf.is_some_and(|d| self.at - d < RING) {
            return None;
        }
        self.loud = self.loud << 1 | u32::from(v > (floor * 3.0).clamp(0.008, 0.06));
        if self.hits(10) >= 6 {
            let from = match hers {
                _ if self.near(NEAR) => From::Near,
                Hers::Thinking => From::Thinking,
                _ => From::Quiet,
            };
            self.begin(10, from);
            return Some(Event::Talk);
        }
        None
    }

    fn begin(&mut self, back: usize, from: From) {
        self.first = Some(self.at.saturating_sub(back));
        self.last = self.at;
        self.wait = PAUSE;
        self.from = from;
        (self.blanks, self.skipped) = (0, false);
    }

    fn talk(&mut self, first: usize, v: f32, floor: f32) -> Option<Event> {
        self.busy = self.at;
        self.loud = self.loud << 1 | u32::from(v > (floor * 2.0).max(0.005));
        if self.hits(5) >= 3 {
            self.last = self.at;
            // 又開口：先送的那次作廢
            self.early = None;
            self.wait = PAUSE;
        }
        let hush = self.at - self.last;
        let long = self.at - first >= LONG;
        if long || hush >= self.wait {
            let (n, new) = match self.early.take() {
                Some(n) => (n, false),
                None => (self.send(first), true),
            };
            self.done.insert(n);
            self.first = None;
            self.trace.done();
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
        self.mark = (self.sent, first, self.last);
        self.flying += 1;
        self.calls.push_back(self.at);
        self.pcm.insert(self.sent, s);
        self.froms.insert(self.sent, self.from);
        if let Some(l) = self.trace.alike(self.last.saturating_sub(first + AHEAD)) {
            self.likes.insert(self.sent, l);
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

    /// 第 `n` 次聽寫回來了（拿不到是 `None`）；`lost` 是聽寫那邊沒接上
    /// `end`：聽到的像不像講完了，沒聽到字是 `None`
    pub fn got(&mut self, n: u32, end: Option<Ended>, lost: bool) {
        self.flying = self.flying.saturating_sub(1);
        if self.early == Some(n) {
            self.wait = match end {
                Some(Ended::Yes) => HUSH,
                Some(Ended::No) => THINK,
                Some(Ended::Unsure) | None => PAUSE,
            };
        }
        // 作廢的那次失敗不算
        if self.settled(n) != Some(false) {
            self.lost = lost;
        }
    }

    /// 第 `n` 次有沒有聽到字。旁邊的聲音會讓同一句一直接下去：越接越長、每停一下整段重送，他真的開口時前面還黏著十幾秒。
    /// 連 [`BLANKS`] 次都沒有字、又有聲音了，就把聽過是空的那段丟掉，從它後面接著聽；聽到過字的不丟。
    /// `long`：那段聲音夠長。回這一句有沒有丟掉過夠長的，講完還是沒有字時照樣要跟他說沒聽清楚
    fn blank(&mut self, n: u32, none: bool, long: bool) -> bool {
        let (sent, first, last) = self.mark;
        if sent != n {
            return false;
        }
        self.blanks = if none { self.blanks + 1 } else { 0 };
        if self.blanks >= BLANKS && self.early != Some(n) && self.first == Some(first) {
            self.first = Some(last);
            self.trim(last.saturating_sub(HEAD));
            self.skipped |= long;
        }
        none && self.skipped
    }

    /// 第 `n` 次算不算數：還不知道（他可能還要講、前一句還沒交）是 `None`，作廢是 `false`
    pub fn settled(&self, n: u32) -> Option<bool> {
        if self.done.contains(&n) {
            return (self.done.first() == Some(&n)).then_some(true);
        }
        (self.early != Some(n)).then_some(false)
    }

    /// 她安靜時他講了一句
    fn spoken(&mut self, v: f32) {
        self.usual.push_back(v);
        if self.usual.len() > USUAL {
            self.usual.pop_front();
        }
        if !self.device.is_empty() {
            self.slips.get().usual = Some((self.device.clone(), self.usual.clone()));
        }
    }

    /// 他平常多大聲；還沒聽過他在她安靜時講話是 `None`
    fn normal(&self) -> Option<f32> {
        let mut u: Vec<f32> = self.usual.iter().copied().collect();
        u.sort_by(f32::total_cmp);
        (!u.is_empty()).then(|| u[(u.len() - 1) / 2])
    }

    /// 比他平常小聲很多；還不知道他平常多大聲就不擋
    fn faint(&self, v: f32) -> bool {
        self.normal().is_some_and(|u| v < u * FAINT)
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
    /// 麥克風沒有聲音進來（手機；電腦版 voice-cpal 另外對照）
    pub dead: bool,
    /// 全是 0，還不能說壞了：不要寫「開口就能插話」，要給他按得到的
    pub unsure: bool,
}

/// 送去聽寫的那一段，只有數字
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    /// 開口時她在念（或剛停）
    pub over: bool,
    pub secs: f32,
    /// 最大多大聲、他平常多大聲（還不知道是 `None`）
    pub level: f32,
    pub usual: Option<f32>,
    /// 跟她正在放的有多像（1 是一模一樣），沒判的是 `None`
    pub alike: Option<f32>,
    /// 麥克風開了幾秒
    pub open: f32,
    /// 聽寫回了幾個字（空白、標點不算），只有數字；沒有字、沒接上、太小聲的是 `None`
    pub words: Option<usize>,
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
    /// 只有 `login`（登入失效）才結束聊天。聽寫沒接上不結束：那不是他按的，麥克風照開，好了就接著聽得到
    Error {
        why: String,
        login: bool,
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
            (c.lap, c.leak) = (Lap::default(), Leak::default());
            // 先拿出來再放手：同一支就接著用，不同支的不留
            let was = c.slips.get().usual.take();
            c.usual = (was.filter(|(d, _)| !name.is_empty() && d == name))
                .map(|(_, u)| u)
                .unwrap_or_default();
            if !c.usual.is_empty() {
                c.slips.get().usual = Some((name.to_owned(), c.usual.clone()));
            }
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

    /// 結束了沒有
    pub fn over(&self) -> bool {
        self.chat().is_none()
    }

    /// 她的聲音上次叫之後最大放多大聲（RMS，已經照 [`Heard::less`] 小聲過的）；每次 [`Live::hear`] 之前叫。
    /// 不叫也能用，只是她漏進麥克風時每次都要變小聲才分得出來
    pub fn played(&self, v: f32) {
        self.with(|c| c.leak.played(v));
    }

    /// 已經知道她平常漏進麥克風多少了（測試看 [`Live::played`] 有沒有接上）
    pub fn knows(&self) -> bool {
        self.with(|c| c.leak.k.is_some()) == Some(true)
    }

    /// 手機的系統說這個 App 現在收不到音（按了靜音、麥克風被關掉、別的 App 占著）
    pub fn silenced(&self, off: bool) {
        self.with(|c| c.off = off);
    }

    /// 收一段；結束了是 `None`
    pub fn hear(&self, pcm: &[i16], hers: Hers) -> Option<Heard> {
        self.with(|c| Heard {
            event: c.hear(pcm, hers),
            dead: c.mic.alone(pcm, c.off),
            unsure: c.mic.unsure(),
            talking: c.talking(),
            barge: c.barge(),
            less: c.less(),
        })
    }

    /// 第 `n` 次送出去的那段多長、多大聲，給 App 記一行數字；拿走就不留，作廢的沒有
    pub fn sized(&self, n: u32) -> Option<Size> {
        self.with(|c| c.sizes.remove(&n)).flatten()
    }

    /// 同 [`Live::say_heard`]，聽寫只回字
    pub fn say(
        &self,
        n: u32,
        hers: &str,
        listen: impl Fn(&[u8]) -> Result<Option<String>, Fail>,
    ) -> Said {
        self.say_heard(n, hers, |wav| Ok(listen(wav)?.map(|t| (t, None))))
    }

    /// 第 `n` 次的聲音拿去聽寫，等到他真的講完才回。`hers`：她正在念的那兩句；
    /// `listen`：App 拿去聽寫的函式，回字和語調分數（[`ended`] 的 `turn`，沒有就 `None`），要送時才拿連線；
    /// `Ok(None)` 是前面兩句還在聽，等一下再試
    pub fn say_heard(
        &self,
        n: u32,
        hers: &str,
        listen: impl Fn(&[u8]) -> Result<Option<(String, Option<f32>)>, Fail>,
    ) -> Said {
        let Some((Some(pcm), Some(from))) = self.with(|c| (c.take(n), c.froms.remove(&n))) else {
            return Said::Drop;
        };
        let over = matches!(from, From::Over | From::Near);
        let like = self.with(|c| c.likes.remove(&n)).flatten();
        let her_sound = |t: &str| like.is_some_and(|l| l.1) && !replies(t);
        // 她是在這段聲音開頭停下來的，不是聽寫回來的時候
        let long = Duration::from_millis(20) * (pcm.len() / FRAME) as u32;
        let cut = Instant::now().checked_sub(long);
        let wav = wav(&pcm);
        let (start, patient) = (Instant::now(), self.with(|c| !c.lost) == Some(true));
        let mut tries = 0;
        let got = loop {
            tries += 1;
            let (got, rest) = match listen(&wav) {
                Ok(Some(t)) => break Ok(t),
                Ok(None) if tries < TRIES => (Fail::Busy, AGAIN),
                Err(Fail::Lost) if patient && start.elapsed() + RETRY < PATIENT => {
                    let left = PATIENT - RETRY - start.elapsed().min(PATIENT - RETRY);
                    (Fail::Lost, left.min(RETRY * tries.min(3) as u32))
                }
                Ok(None) => break Err(Fail::Busy),
                Err(e) => break Err(e),
            };
            std::thread::sleep(rest);
            if self.with(|c| c.settled(n) == Some(false)) != Some(false) {
                break Err(got);
            }
        };
        let lost = matches!(got, Err(Fail::Lost));
        // 聽到的是她自己：不用等他，早點接著念
        let hers_own =
            |t: &str| made_up(t) || her_sound(t) || over && (echo(t, hers) || word_echo(t, hers));
        let end = got.as_ref().ok().map(|(t, turn)| {
            if hers_own(t) {
                Ended::Yes
            } else {
                ended(t, *turn)
            }
        });
        let none = matches!(&got, Ok((t, _)) if t.trim().is_empty() || made_up(t));
        let long_enough = sounding(&pcm) >= SPOKE;
        let Some(skipped) = self.with(|c| {
            c.got(n, end, lost);
            got.is_ok() && c.blank(n, none, long_enough)
        }) else {
            return Said::Drop;
        };
        let got = got.map(|(t, _)| t);
        // 「等一下」那種結果不帶字，要在判斷之前數
        let words = got.as_ref().map_or(0, |t| letters(t).count());
        loop {
            match self.with(|c| c.settled(n)) {
                Some(Some(true)) => break,
                Some(None) => std::thread::sleep(Duration::from_millis(20)),
                Some(Some(false)) | None => return Said::Drop,
            }
        }
        // 只憑兩個字猜是她的：照算一次停錯，但那段多大聲不當成她漏回來的學
        let mut sure = true;
        let out = match got {
            // 真的講了一段卻聽不出字：要說，不然看起來像她不理人。咳一聲、碰到桌子不說
            Ok(t) if t.trim().is_empty() && (long_enough || skipped) => Said::Error {
                why: UNCLEAR.to_owned(),
                login: false,
            },
            Ok(t) if t.trim().is_empty() || made_up(&t) => Said::Again,
            // 她念完之後才講的，照著她的話說一遍也是他說的
            Ok(t) if over && echo(&t, hers) => {
                self.with(|c| c.echoed(loudness(&pcm)));
                Said::Again
            }
            Ok(t) if over && word_echo(&t, hers) => {
                sure = false;
                Said::Again
            }
            Ok(t) if common_chat::hold_only(&t) => Said::Hold,
            Ok(_)
                if from != From::Quiet
                    && sounding(&pcm) < FAINT_LONG
                    && self.with(|c| c.faint(loudest(&pcm))) == Some(true) =>
            {
                Said::Error {
                    why: TOO_FAINT.to_owned(),
                    login: false,
                }
            }
            Ok(t) if her_sound(&t) => Said::Error {
                why: HER_SOUND.to_owned(),
                login: false,
            },
            Ok(t) => Said::Text(t.trim().to_owned()),
            Err(e) => Said::Error {
                why: match &e {
                    Fail::Busy => "講得太快，這句沒聽到".to_owned(),
                    Fail::Lost => LOST.to_owned(),
                    Fail::Login(w) | Fail::Other(w) => w.clone(),
                },
                login: matches!(e, Fail::Login(_)),
            },
        };
        let none = match &out {
            Said::Again => true,
            Said::Error { why, .. } => [UNCLEAR, TOO_FAINT, HER_SOUND].contains(&why.as_str()),
            _ => false,
        };
        let faint = matches!(&out, Said::Error { why, .. } if why == TOO_FAINT);
        self.with(|c| {
            c.sizes.insert(
                n,
                Size {
                    over,
                    secs: long.as_secs_f32(),
                    level: loudest(&pcm),
                    usual: c.normal(),
                    alike: like.map(|l| l.0),
                    open: c.at as f32 / SEC as f32,
                    words: (words > 0 && !faint).then_some(words),
                },
            );
            while c.sizes.len() > FLYING {
                c.sizes.pop_first();
            }
            if from == From::Over && !matches!(out, Said::Error { .. }) {
                c.leak.judged(sure && out == Said::Again);
            }
            if from == From::Quiet && matches!(out, Said::Text(_)) {
                c.spoken(loudest(&pcm));
            }
            match out {
                Said::Text(_) | Said::Hold => c.slips.right(from != From::Over),
                // 真的停了她才算；她剛念完那一聲沒停到，沒開邊念邊聽的更不會停
                _ if none && from == From::Over && c.lasting => {
                    // 一直停錯：可能只換了喇叭，久了也不準，重量
                    if c.slips.wrong_at(cut.unwrap_or_else(Instant::now)) {
                        (c.lap, c.leak) = (Lap::default(), Leak::default());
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

/// 這段聲音多大聲：大聲的那兩成從哪裡起
fn loudness(pcm: &[i16]) -> f32 {
    let mut v: Vec<f32> = pcm.chunks(FRAME).map(rms).collect();
    v.sort_by(f32::total_cmp);
    v.get(v.len() * 4 / 5).copied().unwrap_or(0.0)
}

/// 這段最大聲的那一格
fn loudest(pcm: &[i16]) -> f32 {
    pcm.chunks(FRAME).map(rms).fold(0.0, f32::max)
}

/// 這段裡有聲音的有幾格：比最安靜的那一成大聲一截才算，中間換氣的不算
fn sounding(pcm: &[i16]) -> usize {
    let v: Vec<f32> = pcm.chunks(FRAME).map(rms).collect();
    let mut low = v.clone();
    low.sort_by(f32::total_cmp);
    let floor = low.get(v.len() / 10).copied().unwrap_or(0.0);
    let over = (floor * 3.0).clamp(0.008, 0.06);
    v.iter().filter(|&&x| x > over).count()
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

/// 反對、叫停、催她、應聲的兩個字，不是東西的名字；「不…」「停…」這類看第一個字就知道
const REPLIES: &[&str] = &[
    "夠了", "繼續", "下一", "上一", "可以", "是的", "是啊", "安靜", "閉嘴", "結束", "取消", "錯了",
    "懂了", "知道", "什麼", "怎麼", "為何", "重來", "再來", "再講", "再說", "快點", "慢點", "跳過",
    "暫停", "謝謝",
];

/// 回她的話：叫停、反對、催她、應聲，照送
fn replies(said: &str) -> bool {
    let t: String = letters(said).collect();
    common_chat::hold_only(said)
        || t.starts_with(['不', '別', '沒', '停', '太', '好', '對'])
        || REPLIES.contains(&t.as_str())
        || [
            "no",
            "yes",
            "ok",
            "okay",
            "stop",
            "stopit",
            "shutup",
            "quiet",
            "wait",
            "goon",
            "やめて",
            "いや",
            "違う",
            "はい",
            "그만",
            "아니",
            "아니요",
            "네",
        ]
        .contains(&t.as_str())
}

/// 只聽到兩個字、她這兩句裡正好有（「輸入。」）：[`echo`] 說太短不猜的這種。
/// 她在問的時候不算：他多半是在回答；照她的詞來問的、「等等」「不是」這類回她的話也不算，
/// 寧可多送一句，不要把他的話默默丟掉
fn word_echo(said: &str, hers: &str) -> bool {
    let word: String = letters(said).collect();
    let asks = |s: &str| s.contains(['？', '?']);
    word.chars().count() == 2
        && !word.is_ascii()
        && !asks(said)
        && !asks(hers)
        && !replies(said)
        && letters(hers).collect::<String>().contains(&word)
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
        c.got(1, Some(Ended::Yes), false);
        assert!(run(&mut c, &sound(&[(0.5, 0.0)]), QUIET).is_empty());
        assert_eq!(c.settled(1), Some(true));
        c.close(1);
        assert!(!c.talking());
    }

    #[test]
    fn 中途又開口_先送的作廢_整句重送() {
        let mut c = Chat::new(true);
        let s = sound(&[(1.0, 0.0), (1.0, 0.3), (0.5, 0.0), (1.0, 0.3), (2.0, 0.0)]);
        let e = run(&mut c, &s, QUIET);
        assert_eq!(kinds(&e), [Event::Talk, Event::Send(1), Event::Send(2)]);
        assert_eq!((c.settled(1), c.settled(2)), (Some(false), Some(true)));
        assert!(c.take(2).unwrap().len() > 16_000 * 5 / 2, "從頭整句");
        c.got(1, None, true);
        assert!(!c.lost, "作廢的失敗不算");
        c.got(2, None, true);
        assert!(c.lost);
    }

    /// 還在想就等：看不出來 1.5 秒，停在「然後」3.5 秒，再久也不等；講完的照樣 0.7 秒。等的時候一直是在聽他說
    #[test]
    fn 等多久看聽到的字_接著講就是同一句() {
        let ms = |end: Option<Ended>| {
            let mut c = Chat::new(true);
            run(&mut c, &sound(&[(1.0, 0.0), (1.0, 0.3), (0.5, 0.0)]), QUIET);
            c.got(1, end, false);
            let mut ms = 500;
            while c.settled(1).is_none() {
                assert!(c.talking(), "還在等就是還在聽");
                run(&mut c, &sound(&[(0.1, 0.0)]), QUIET);
                ms += 100;
                assert!(ms < 5_000);
            }
            ms
        };
        let near = |got: i32, want: i32| assert!((got - want).abs() <= 100, "{got} 要 {want}");
        near(ms(Some(Ended::Yes)), 700);
        near(ms(Some(Ended::Unsure)), 1_500);
        near(ms(None), 1_500);
        near(ms(Some(Ended::No)), 3_500);
        // 想了 2 秒又接著講：先送的作廢，整句一起
        let mut c = Chat::new(true);
        run(&mut c, &sound(&[(1.0, 0.0), (1.0, 0.3), (0.5, 0.0)]), QUIET);
        c.got(1, Some(Ended::No), false);
        let e = run(&mut c, &sound(&[(1.5, 0.0), (1.0, 0.3), (0.5, 0.0)]), QUIET);
        assert_eq!(kinds(&e), [Event::Send(2)]);
        assert_eq!(c.settled(1), Some(false));
        assert!(c.take(2).unwrap().len() > 16_000 * 3, "從頭整句");
        assert_eq!(c.wait, PAUSE, "上一次的級數不留到後面");
    }

    /// 旁邊的聲音一陣一陣、每次都聽到空的：不能越接越長；他真的開口時前面不黏著一長串雜音，字一個都不少
    #[test]
    fn 連兩次聽到空的_前面那段丟掉() {
        let secs = |c: &mut Chat, n| c.take(n).unwrap().len() as f32 / 16_000.0;
        let burst = sound(&[(0.6, 0.0), (0.5, 0.3)]);
        let go = |none: &dyn Fn(u32) -> bool| {
            let mut c = Chat::new(true);
            run(&mut c, &sound(&[(1.0, 0.0), (0.5, 0.3)]), QUIET);
            let (mut n, mut got) = (0, Vec::new());
            for _ in 0..12 {
                // 停一下就先送；回來時旁邊又有聲音了
                for (_, e) in run(&mut c, &burst, QUIET) {
                    let Event::Send(k) = e else { continue };
                    n = k;
                    got.push(secs(&mut c, k));
                }
                c.got(n, Some(Ended::Unsure), false);
                c.blank(n, none(n), true);
            }
            assert!(c.talking(), "一直是同一句");
            // 丟掉的真的從記憶體拿掉，不是只跳過（t9）
            let held = c.buf.len() as f32 / 16_000.0;
            assert!(
                held < got.last().unwrap() + 1.5,
                "還留著 {held} 秒：{got:?}"
            );
            (got, c.skipped)
        };
        let (got, skipped) = go(&|_| true);
        assert!(got.len() >= 10 && skipped, "{got:?}");
        assert!(got.iter().all(|s| *s < 3.5), "越接越長：{got:?}");
        // 第一次有字就全部留著；中間只空一次也留著
        let (got, skipped) = go(&|_| false);
        assert!(got.last().unwrap() > &10.0 && !skipped, "{got:?}");
        let (got, skipped) = go(&|n| n % 2 == 0);
        assert!(got.last().unwrap() > &10.0 && !skipped, "{got:?}");
    }

    /// 丟過夠長的一段、最後還是沒有字：剩下那聲再短也要跟他說沒聽清楚，不能默默不理
    #[test]
    fn 丟過一長段_最後還是沒有字要說() {
        let live = Arc::new(Live::open(true, &Slips::default()));
        let mut said = Vec::new();
        let long = (0.3, 0.0);
        let s = sound(&[
            (1.0, 0.0),
            (1.5, 0.3),
            (0.6, 0.0),
            (1.5, 0.3),
            (0.6, 0.0),
            (0.3, 0.3),
            long,
            long,
            (2.0, 0.0),
        ]);
        for b in s.chunks(1600) {
            if let Some(Event::Send(n)) = live.hear(b, Hers::Quiet).unwrap().event {
                let l = live.clone();
                said.push(std::thread::spawn(move || {
                    l.say(n, "", |_| {
                        // 回來時旁邊又有聲音了
                        std::thread::sleep(Duration::from_millis(80));
                        Ok(Some(String::new()))
                    })
                }));
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let said: Vec<_> = said.into_iter().map(|t| t.join().unwrap()).collect();
        let (last, before) = said.split_last().unwrap();
        assert!(before.iter().all(|s| *s == Said::Drop), "{said:?}");
        let why = UNCLEAR.to_owned();
        assert_eq!(*last, Said::Error { why, login: false }, "{said:?}");
    }

    /// 丟掉的是聽過是空的那段：之後開口的從頭都在。下一句重新算；作廢很久的、別句的不影響這句
    #[test]
    fn 丟掉雜音_之後講的從頭都在() {
        let mut c = Chat::new(true);
        run(&mut c, &sound(&[(1.0, 0.0), (0.6, 0.3), (0.5, 0.0)]), QUIET);
        c.got(1, Some(Ended::Unsure), false);
        assert!(!c.blank(1, true, true), "才一次");
        run(&mut c, &sound(&[(0.3, 0.0), (0.6, 0.3), (0.5, 0.0)]), QUIET);
        // 還沒再出聲就不丟：先送的那次講完了要算數
        c.got(2, Some(Ended::Unsure), false);
        assert!(!c.blank(2, true, true));
        run(&mut c, &sound(&[(0.3, 0.0), (0.6, 0.3), (0.5, 0.0)]), QUIET);
        run(&mut c, &sound(&[(0.3, 0.0), (0.3, 0.3)]), QUIET);
        c.got(3, Some(Ended::Unsure), false);
        c.blank(1, false, true);
        assert!(c.blank(3, true, true), "舊的那次不算數，這次丟");
        let at = c.first.unwrap();
        assert_eq!(at, c.mark.2, "從聽過的那段後面接");
        let e = run(&mut c, &sound(&[(1.5, 0.3), (2.0, 0.0)]), QUIET);
        let Some((_, Event::Send(n))) = e.last() else {
            panic!("{e:?}")
        };
        let s = c.take(*n).unwrap().len() as f32 / 16_000.0;
        assert!(
            (1.8..3.2).contains(&s),
            "他講的 1.8 秒都在，前面的不在：{s}"
        );
        c.close(*n);
        run(&mut c, &sound(&[(0.5, 0.0), (1.0, 0.3)]), QUIET);
        assert_eq!((c.blanks, c.skipped), (0, false), "下一句重新算");
    }

    /// 等他想的那 3.5 秒裡按了結束、換到本機檔：馬上停，聽到一半的不交出去
    #[test]
    fn 等他想的時候結束了_馬上丟掉() {
        let live = Arc::new(Live::open(true, &Slips::default()));
        let mut n = None;
        for b in sound(&[(1.0, 0.0), (1.0, 0.3), (0.5, 0.0)]).chunks(1600) {
            if let Some(Event::Send(k)) = live.hear(b, Hers::Quiet).unwrap().event {
                n = Some(k);
            }
        }
        let l = live.clone();
        let said = std::thread::spawn(move || {
            l.say_heard(n.unwrap(), "", |_| {
                Ok(Some(("我想問，然後".into(), Some(0.9))))
            })
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(!said.is_finished(), "還在等他");
        live.end();
        assert_eq!(said.join().unwrap(), Said::Drop);
    }

    #[test]
    fn 她在念時插話_馬上停_句首沒被切掉() {
        let mut c = Chat::new(true);
        let e = run(
            &mut c,
            &sound(&[(1.0, 0.0), (1.5, 0.3), (2.0, 0.0)]),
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
    fn 講了一段卻聽不出字要說_咳一聲不說() {
        let said = |secs: f32, amp: f32| {
            let live = Live::new(true);
            let mut n = None;
            for b in sound(&[(1.0, 0.0), (secs, amp), (2.0, 0.0)]).chunks(1600) {
                if let Some(Event::Send(k)) = live.hear(b, Hers::Quiet).unwrap().event {
                    n = Some(k);
                }
            }
            live.say(n.unwrap(), "", |_| Ok(Some(" ".to_owned())))
        };
        for amp in [0.05, 0.3] {
            let Said::Error { why, login } = said(3.0, amp) else {
                panic!("{amp}：講了 3 秒什麼都沒說");
            };
            assert_eq!((why.as_str(), login), (UNCLEAR, false));
        }
        assert_eq!(said(0.4, 0.3), Said::Again);
    }

    /// 前後安靜、中間 `secs` 秒 `amp` 大聲的一句，聽寫回 `words`
    fn speak(live: &Live, hers: Hers, secs: f32, amp: f32, words: &str) -> Said {
        let mut n = None;
        for b in sound(&[(1.2, 0.0), (secs, amp), (2.0, 0.0)]).chunks(1600) {
            if let Some(Event::Send(k)) = live.hear(b, hers).unwrap().event {
                n = Some(k);
            }
        }
        let n = n.expect("沒送去聽寫");
        live.say(n, "計數器加一", |_| Ok(Some(words.to_owned())))
    }

    /// #1318：手機也要說得出麥克風沒有聲音
    #[test]
    fn 麥克風沒有聲音_系統說的馬上知道_不然先說不確定() {
        let live = Live::open(true, &Slips::default());
        let hear = |n: usize, s: i16| {
            let h = (0..n).map(|_| live.hear(&[s; 1600], Hers::Quiet).unwrap());
            h.last().map(|h| (h.dead, h.unsure)).unwrap()
        };
        assert_eq!(hear(15, 20), (false, false));
        assert_eq!(hear(25, 0), (false, true));
        live.silenced(true);
        assert_eq!(hear(1, 0), (true, false));
        live.silenced(false);
        assert_eq!(hear(1, 20), (false, false));
    }

    /// #1311：聽寫斷了十幾秒，整段聊天被自己關掉
    #[test]
    fn 聽寫一時沒接上_同一句自己再試_一直不行也不結束() {
        let live = Live::open(true, &Slips::default());
        let say = |down: u32| {
            let mut n = None;
            for b in sound(&[(1.2, 0.0), (1.0, 0.3), (2.0, 0.0)]).chunks(1600) {
                let h = live.hear(b, Hers::Quiet).expect("聊天自己結束了");
                if let Some(Event::Send(k)) = h.event {
                    n = Some(k);
                }
            }
            let tries = std::cell::Cell::new(0);
            let said = live.say(n.unwrap(), "", |_| {
                tries.set(tries.get() + 1);
                if tries.get() <= down {
                    return Err(Fail::Lost);
                }
                Ok(Some("這個怎麼做".to_owned()))
            });
            (said, tries.get())
        };
        let ok = || Said::Text("這個怎麼做".into());
        let lost = || Said::Error {
            why: LOST.into(),
            login: false,
        };
        assert_eq!(say(2), (ok(), 3), "他不用再說一次");
        let t = Instant::now();
        let (said, tries) = say(u32::MAX);
        assert_eq!(said, lost());
        assert!(
            tries == 6 && t.elapsed() > PATIENT - RETRY * 2 && t.elapsed() <= PATIENT,
            "{tries}"
        );
        // 還是不行：馬上說，她不會每次都停著等
        for _ in 0..4 {
            assert_eq!(say(u32::MAX), (lost(), 1));
        }
        assert_eq!(say(0), (ok(), 1), "好了就接著聽得到");
        assert_eq!(say(2), (ok(), 3));
    }

    #[test]
    fn 再試的時候按了結束_不再送() {
        let live = Live::open(true, &Slips::default());
        let mut n = None;
        for b in sound(&[(1.2, 0.0), (1.0, 0.3), (2.0, 0.0)]).chunks(1600) {
            if let Some(Event::Send(k)) = live.hear(b, Hers::Quiet).unwrap().event {
                n = Some(k);
            }
        }
        let tries = std::cell::Cell::new(0);
        let said = live.say(n.unwrap(), "", |_| {
            tries.set(tries.get() + 1);
            live.end();
            Err(Fail::Lost)
        });
        assert_eq!((said, tries.get()), (Said::Drop, 1));
    }

    /// 他平常這麼大聲講過一句
    fn usual(amp: f32) -> Live {
        let live = Live::open(true, &Slips::default());
        let said = speak(&live, Hers::Quiet, 2.0, amp, "這個怎麼做");
        assert_eq!(said, Said::Text("這個怎麼做".into()));
        live
    }

    fn too_faint(s: &Said) -> bool {
        matches!(s, Said::Error { why, login: false } if why == TOO_FAINT)
    }

    #[test]
    fn 她在念在想時很小聲的短句不當成他說的_但要說一聲() {
        let text = |t: &str| Said::Text(t.into());
        for hers in [Hers::Speaking, Hers::Thinking] {
            let v = speak(&usual(0.5), hers, 1.0, 0.08, "大家好");
            assert!(too_faint(&v), "{hers:?}：{v:?}");
            // 平常大聲、只是短；小聲但是長；叫她等一下；他平常就小聲；不知道他平常多大聲：都照收
            let v = speak(&usual(0.5), hers, 1.0, 0.3, "為什麼");
            assert_eq!(v, text("為什麼"));
            let v = speak(&usual(0.5), hers, 3.0, 0.08, "為什麼要這樣");
            assert_eq!(v, text("為什麼要這樣"));
            assert_eq!(speak(&usual(0.5), hers, 1.0, 0.08, "等一下"), Said::Hold);
            let v = speak(&usual(0.1), hers, 1.0, 0.08, "為什麼");
            assert_eq!(v, text("為什麼"));
            let v = speak(&Live::new(true), hers, 1.0, 0.08, "為什麼");
            assert_eq!(v, text("為什麼"));
        }
        // 換他說的時候照收
        let v = speak(&usual(0.5), Hers::Quiet, 1.0, 0.08, "為什麼");
        assert_eq!(v, text("為什麼"));
    }

    /// 照每格的音量放一段、她同時放 `played`，聽寫回 `words`；回說了什麼、記的數字
    fn with_her(c: &crate::alike::tests::Case, words: &str, tell: bool) -> (Said, Size) {
        with_her_on(&Live::new(true), c, words, tell)
    }

    fn with_her_on(
        live: &Live,
        c: &crate::alike::tests::Case,
        words: &str,
        tell: bool,
    ) -> (Said, Size) {
        with_her_from(live, 2 * SEC, 0, c, words, tell)
    }

    /// 前面先安靜 `lead` 格，這一組從第 `skip` 格放起
    fn with_her_from(
        live: &Live,
        lead: usize,
        skip: usize,
        c: &crate::alike::tests::Case,
        words: &str,
        tell: bool,
    ) -> (Said, Size) {
        let (mut n, mut k) = (None, 0);
        let quiet = [(0.002, 0.0); 2 * SEC];
        let parts = c.heard.iter().copied().zip(c.played.iter().copied());
        let lead_in = std::iter::repeat_n((0.002, 0.0), lead);
        for (v, p) in lead_in.chain(parts.skip(skip)).chain(quiet) {
            if tell {
                live.played(p);
            }
            // 測試組的停在哪格是照那邊的底噪算的：這裡直接在那一格停
            let at = lead + c.cut - skip;
            if k <= at {
                live.with(|c| {
                    c.loud = if k == at { u32::MAX } else { 0 };
                    c.slips.get().broken = k < at;
                })
                .unwrap();
            }
            let hers = if k <= at { Hers::Speaking } else { Hers::Quiet };
            let f: Vec<i16> = (0..FRAME)
                .map(|i| ((if i % 2 == 0 { v } else { -v }) * 32767.0) as i16)
                .collect();
            if let Some(Event::Send(m)) = live.hear(&f, hers).unwrap().event {
                n = Some(m);
            }
            k += 1;
        }
        let n = n.expect("沒送去聽寫");
        let said = live.say(n, "計數器加一", |_| Ok(Some(words.to_owned())));
        (said, live.sized(n).unwrap())
    }

    /// 站長 12/31 15:16、15:17：她念到一半停下來，冒出「那麼快點。」「實際。」，都不是他說的
    #[test]
    fn 聽到的跟她放的一起大一起小_不當成他說的_但要說一聲() {
        let all = crate::alike::tests::cases();
        let (mut hers, mut his) = (0, 0);
        for c in &all {
            let (said, size) = with_her(c, "實際。", true);
            // 這裡的底噪跟量的時候不同，最後有聲音那格會差幾格：是其中一格算出來的就對
            let (mut h, mut p) = (c.heard.clone(), c.played.clone());
            h.resize(h.len() + SEC, 0.002);
            p.resize(h.len(), 0.0);
            let near = size.alike.unwrap();
            let same = |last| (crate::alike::judge(&h, &p, c.cut, last).0 - near).abs() < 0.002;
            assert!(size.over && (c.last - 2..c.last + 15).any(same), "{near}");
            match said {
                Said::Error { why, login: false } if why == HER_SOUND => {
                    hers += usize::from(c.hers)
                }
                Said::Text(t) if t == "實際。" => his += usize::from(!c.hers),
                x => panic!("{x:?}"),
            }
            // 回她的話照送；沒說她放多大聲的平台（手機）跟以前一樣
            let stop = ["Stop it!", "Shut up.", "Quiet.", "그만.", "やめて。"];
            for t in ["不對。", "不然我聽不懂", "go on"].into_iter().chain(stop) {
                let v = with_her(c, t, true).0;
                assert!(v == Said::Text(t.into()) || v == Said::Hold, "{t}：{v:?}");
            }
            assert_eq!(with_her(c, "停", true).0, Said::Hold);
            assert_eq!(with_her(c, "實際。", false).0, Said::Text("實際。".into()));
        }
        assert_eq!((hers, his), (12, 12));
        // 同一次聊天裡一句接一句都要判得出來；每一句都算停錯，三次就先確認才停
        let slips = Slips::default();
        let live = Live::open(true, &slips);
        for c in all.iter().filter(|c| c.hers).take(3) {
            assert!(!slips.firm());
            let (said, size) = with_her_on(&live, c, "那麼快點。", true);
            let alone = with_her(c, "", true).1.alike.unwrap();
            assert!(
                (size.alike.unwrap() - alone).abs() < 0.001,
                "前一句留著的混進來"
            );
            assert!(matches!(said, Said::Error { why, .. } if why == HER_SOUND));
        }
        assert!(slips.firm());
    }

    /// 算的是這支 [`Live`] 收到幾格聲音，不是麥克風哪時候開好：開了 1.12 秒（56 格）起才比，
    /// 中間換裝置、重開收音不重算（重開那段沒聲音進來，本來就不算格數）
    #[test]
    fn 剛開不夠久的不比_中間重開收音不重算() {
        let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let all = crate::alike::tests::cases();
        let c = all.iter().find(|c| c.hers && c.cut >= 56).unwrap();
        let hear = |frames: usize| {
            let live = Live::new(true);
            live.device("喇叭");
            with_her_from(&live, 0, c.cut - frames, c, "實際。", true)
        };
        let (said, size) = hear(55);
        assert_eq!((said, size.alike), (Said::Text("實際。".into()), None));
        let (said, size) = hear(56);
        assert!(size.alike.is_some());
        assert!(matches!(said, Said::Error { why, .. } if why == HER_SOUND));
        // 開了 0.7 秒時系統重開收音，再 0.42 秒停下來：從第一格算起是 56 格，照樣比
        let live = Live::new(true);
        for _ in 0..35 {
            live.played(0.0);
            live.hear(&[0; FRAME], Hers::Speaking).unwrap();
        }
        live.device("喇叭");
        let (_, size) = with_her_from(&live, 0, c.cut - 21, c, "實際。", true);
        assert!(size.alike.is_some(), "重開收音就重算了");
    }

    #[test]
    fn 平常多大聲只看換他說時講的最近幾句() {
        let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
        // 她在想、在念時聽到的都不算：擋掉的、照收的都一樣，之後同樣小聲的照擋
        for hers in [Hers::Speaking, Hers::Thinking] {
            let live = usual(0.5);
            for _ in 0..3 {
                assert!(too_faint(&speak(&live, hers, 1.0, 0.08, "大家好")));
            }
            for _ in 0..3 {
                let v = speak(&live, hers, 3.0, 0.08, "為什麼要這樣");
                assert_eq!(v, Said::Text("為什麼要這樣".into()));
            }
            let v = speak(&live, hers, 1.0, 0.08, "大家好");
            assert!(too_faint(&v), "{hers:?}：{v:?}");
        }
        // 換了裝置，之前多大聲不能拿來比
        let live = usual(0.5);
        live.device("耳機");
        let v = speak(&live, Hers::Speaking, 1.0, 0.08, "為什麼");
        assert_eq!(v, Said::Text("為什麼".into()));
        // 暫停再回來是同一支：還記得，剛回來時漏回來的小聲不當成他說的（#1488）；大聲的照收
        let back = |name: &str| {
            let slips = Slips::default();
            let live = Live::open(true, &slips);
            live.device("耳機");
            drop(speak(&live, Hers::Quiet, 2.0, 0.5, "這個怎麼做"));
            drop(live);
            let live = Live::open(true, &slips);
            live.device(name);
            live
        };
        let live = back("耳機");
        let v = speak(&live, Hers::Speaking, 1.0, 0.08, "那麼快點");
        assert!(too_faint(&v), "{v:?}");
        let size = live.sized(1).unwrap();
        assert!(
            size.over && size.level < size.usual.unwrap() * FAINT,
            "{size:?}"
        );
        assert_eq!(live.sized(1), None, "拿走就不留");
        let v = speak(&back("耳機"), Hers::Speaking, 1.0, 0.3, "太快了");
        assert_eq!(v, Said::Text("太快了".into()));
        // 回來時換了一支、分不出是哪支：不拿來比
        for name in ["喇叭", ""] {
            let v = speak(&back(name), Hers::Speaking, 1.0, 0.08, "為什麼");
            assert_eq!(v, Said::Text("為什麼".into()), "{name}");
        }
        // 他後來都小聲講，舊的不留
        let live = usual(0.5);
        (0..5).for_each(|_| drop(speak(&live, Hers::Quiet, 2.0, 0.5, "這個怎麼做")));
        (0..3).for_each(|_| drop(speak(&live, Hers::Quiet, 2.0, 0.08, "這個怎麼做")));
        let v = speak(&live, Hers::Speaking, 1.0, 0.08, "為什麼");
        assert_eq!(v, Said::Text("為什麼".into()));
    }

    #[test]
    fn 太小聲的停錯幾次_換成確認才停() {
        let slips = Slips::default();
        let live = Live::open(true, &slips);
        speak(&live, Hers::Quiet, 2.0, 0.5, "這個怎麼做");
        for i in 0..3 {
            assert!(!slips.firm(), "第 {i} 次前");
            assert!(too_faint(&speak(
                &live,
                Hers::Speaking,
                1.0,
                0.08,
                "大家好"
            )));
        }
        assert!(slips.firm(), "停錯三次還是一有聲音就停");
    }

    #[test]
    fn 聽到她自己就要更大聲才算_不會因此不聽() {
        let live = Live::new(true);
        let hers = "上升邊來的時候，計數器把 q 加一。";
        // 她在念時聽到 `amp` 大聲的 1 秒，聽寫成 `text`
        let hear = |amp: f32, text: &str| {
            let mut n = None;
            for (i, b) in sound(&[(1.0, 0.0), (1.0, amp), (2.0, 0.0)])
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
        let s = sound(&[(3.0, 0.0), (1.0, 0.4), (2.0, 0.0)]);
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
                let s = sound(&[(1.0 + after, 0.0), (0.4, 0.3), (2.0, 0.0)]);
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
        let s = sound(&[(1.5, 0.0), (1.0, 0.4), (2.0, 0.0)]);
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
        let s = sound(&[(1.0, 0.0), (1.0, 0.4), (2.0, 0.0)]);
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

    // mutation：again 不看 stall → 真的壞掉的也一直重試；stalled 不記試過了 → 每次重開都再試
    #[test]
    fn 回音消除沒啟動_下次再試一次_停錯的照算() {
        let slips = Slips::default();
        slips.wrong();
        let before = slips.get().wrong.len();
        slips.stalled();
        assert!(slips.for_good() && slips.note().is_none());
        slips.again();
        assert!(!slips.for_good());
        assert_eq!(slips.get().wrong.len(), before, "停錯的不歸零");
        slips.stalled();
        slips.again();
        assert!(slips.for_good(), "第二次就不再試");

        let slips = Slips::default();
        slips.broke();
        slips.again();
        assert!(slips.for_good(), "真的壞掉的不試");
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
        assert!(run(&mut c, &sound(&[(2.0, 0.0)]), QUIET).is_empty());
    }

    #[test]
    fn 她在念時_只說一個字也停_字和字中間小聲也停() {
        for long in [0.2, 0.3, 0.4] {
            let mut c = Chat::new(true);
            let s = sound(&[(1.0, 0.0), (long, 0.3), (2.0, 0.0)]);
            let e = run(&mut c, &s, SPEAKING);
            assert_eq!(kinds(&e), [Event::Cut, Event::Send(1)], "{long} 秒");
        }
        // 敲一下桌子不算
        let mut c = Chat::new(true);
        let s = sound(&[(1.0, 0.0), (0.1, 0.3), (2.0, 0.0)]);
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
    // mutation：say 不清 lap、不清 leak → 還是舊的；清了不 keep → 重開麥克風又拿到舊的
    #[test]
    fn 一直停錯就重新量() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        reads(&again("甲"), 3);
        let live = again("甲");
        live.with(|c| c.leak.k = Some((0.1, 0.2)));
        for i in 0..WRONG {
            assert_eq!(live.with(|c| c.lap.fast), Some(Some(3)), "停錯 {i} 次");
            assert!(live.knows(), "停錯 {i} 次");
            wrong(&live);
        }
        assert_eq!(live.with(|c| c.lap.fast), Some(None), "確認才停不用它");
        assert!(!live.knows(), "漏幾成也重來");
        assert!(!live.with(|c| c.slips.deaf()).unwrap());
        assert_eq!(lap(&again("甲")), (None, 0), "留著的也丟了");
    }

    /// 停下來之前那幾格：停錯了才算她漏的，他真的講了就丟
    // mutation：say 不叫 judged、或一律當停錯、LEAK_HOLD 改成 0 → 紅
    #[test]
    fn 停錯了才把那幾格算成她漏的() {
        let live = Live::open(true, &Slips::default());
        // 還沒停也先不算
        let mut l = Leak {
            now: 0.2,
            ..Leak::default()
        };
        (0..SEC + 5).for_each(|_| _ = l.hers(0.04, 0.0, 0.02, None));
        assert_eq!((l.fresh.len(), l.seen.len()), (SEC, 5));
        let held = |live: &Live| live.with(|c| (c.leak.held.len(), c.leak.seen.len()));
        live.with(|c| c.leak.held = vec![0.2; 5].into());
        said(&live, "等上升邊");
        assert_eq!(held(&live), Some((0, 0)));
        live.with(|c| c.leak.held = vec![0.2; 5].into());
        wrong(&live);
        assert_eq!(held(&live), Some((0, 5)));
    }

    /// 她在念時停錯一次：停了、聽寫是空的
    fn wrong(live: &Live) {
        assert_eq!(said(live, ""), Said::Again);
    }

    /// 她在念時停了一次，聽寫是 `text`
    fn said(live: &Live, text: &str) -> Said {
        let n = live.with(|c| {
            c.first = Some(0);
            c.from = From::Over;
            let n = c.send(0);
            c.done.insert(n);
            c.first = None;
            n
        });
        let n = n.unwrap();
        live.say(n, "", |_| Ok(Some(text.to_owned())))
    }

    #[test]
    fn 字數在判斷之前就數好_等一下也有_沒字的沒有() {
        let words = |text: &str| {
            let live = Live::new(true);
            let out = said(&live, text);
            (out, live.sized(1).unwrap().words)
        };
        assert_eq!(words("等一下，等 一下。"), (Said::Hold, Some(6)));
        let long = "那為什麼 RC 要等？";
        assert_eq!(words(long), (Said::Text(long.into()), Some(8)));
        assert_eq!(words("。 "), (Said::Text("。".into()), None));
        assert_eq!(words(""), (Said::Again, None));
        let live = Live::new(true);
        let n = live.with(|c| {
            c.first = Some(0);
            let n = c.send(0);
            c.done.insert(n);
            n
        });
        let out = live.say(n.unwrap(), "", |_| Err(Fail::Other("連不上伺服器".into())));
        assert!(matches!(out, Said::Error { .. }));
        assert_eq!(live.sized(n.unwrap()).unwrap().words, None);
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
        for (i, b) in sound(&[(3.0, 0.0), (1.0, 0.3), (2.0, 0.0)])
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
        let one = [(0.5, 0.0), (0.8, 0.3), (2.0, 0.0)];
        run(&mut c, &sound(&one), QUIET);
        run(&mut c, &sound(&one), QUIET);
        assert_eq!((c.settled(1), c.settled(2)), (Some(true), None));
        let e = run(&mut c, &sound(&[(0.5, 0.0), (0.8, 0.3), (0.5, 0.0)]), QUIET);
        assert_eq!(kinds(&e), [Event::Talk], "兩句還沒回來");
        let e = run(&mut c, &sound(&[(1.5, 0.0)]), QUIET);
        assert_eq!(kinds(&e), [Event::Send(3)], "講完還是要送");
        c.close(1);
        assert_eq!(c.settled(2), Some(true));
    }

    #[test]
    fn 不能再搶先送時又開口_先送的照樣作廢() {
        let mut c = Chat::new(true);
        run(&mut c, &sound(&[(0.5, 0.0), (0.8, 0.3), (2.0, 0.0)]), QUIET);
        let s = [(0.5, 0.0), (0.8, 0.3), (0.5, 0.0), (0.8, 0.3), (2.0, 0.0)];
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

    /// 站長 12/28 02:11 的「輸入。」：她在講輸入，漏回來 0.6 秒，被當成他問的
    #[test]
    fn 只有兩個字_她剛好在講就是她的() {
        let hers = "剛剛那個 NAND 有兩個輸入，叫 A 和 B。等等再看輸出。";
        assert!(word_echo("輸入。", hers));
        assert!(!word_echo("不對。", hers), "她沒講過");
        assert!(!word_echo("輸入？", hers), "拿她的詞來問");
        assert!(!word_echo("等等", hers), "要她停的一定停");
        assert!(!word_echo("入", hers), "一個字不猜");
        assert!(!word_echo("OK", "這樣就 OK 了。"), "英文的不猜");
        for t in [
            "不要", "不是", "不對", "好了", "夠了", "停止", "停下", "繼續", "下一", "太快", "可以",
            "對啊", "閉嘴", "不懂", "安靜", "別講",
        ] {
            let hers = format!("我剛剛說{t}那一段，接著看圖。");
            assert!(!word_echo(&format!("{t}。"), &hers), "{t}：回她的話要照送");
        }
        let asks = "這一點是輸入，還是輸出？";
        assert!(!word_echo("輸入。", asks), "他在回答");

        // 她念的是「計數器加一」
        let live = Live::new(true);
        let hear = |hers, amp, text| speak(&live, hers, 0.6, amp, text);
        assert_eq!(hear(Hers::Speaking, 0.2, "加一。"), Said::Again);
        // 停下來前那幾格多大聲：整句都是她的才當成她漏回來的學，只憑兩個字猜的不學
        let learned = |text: &str| {
            let live = Live::new(true);
            live.with(|c| c.leak.held = vec![0.2; 5].into());
            live.with(|c| c.leak.fresh = vec![0.2; 5].into());
            let said = speak(&live, Hers::Speaking, 0.6, 0.2, text);
            assert_eq!(said, Said::Again);
            live.with(|c| c.leak.seen.len())
        };
        assert_eq!(learned("加一。"), Some(0), "可能是他");
        assert_ne!(learned("計數器加一"), Some(0));
        let text = |t: &str| Said::Text(t.into());
        assert_eq!(hear(Hers::Speaking, 0.2, "不對。"), text("不對。"));
        assert_eq!(hear(Hers::Quiet, 0.2, "加一。"), text("加一。"));
    }

    #[test]
    fn 她自己在問時_聽到同樣的問句還是她的() {
        let hers = "懂了嗎？要不要我再講一次上升邊那段？";
        assert!(echo("要不要我再講一次上升邊那段？", hers));
        assert!(echo("要不要我再講一次上升邊那段", hers));
        // 她在問，他拿別的事來問：還是他的
        assert!(!echo("那為什麼要等上升邊才加？", hers));
    }

    /// 像講話一樣忽大忽小的 `n` 格：一個字 0.16–0.3 秒，每 6–11 個字停 0.3 秒
    fn speech(n: usize, loud: f32, seed: &mut u64) -> Vec<f32> {
        let mut v = Vec::new();
        while v.len() < n {
            for _ in 0..6 + (dice(seed) * 6.0) as usize {
                let (len, top) = (8 + (dice(seed) * 8.0) as usize, 0.5 + dice(seed) * 0.5);
                v.extend((0..len).map(|k| {
                    let at = (k as f32 + 0.5) / len as f32;
                    loud * top * (at * std::f32::consts::PI).sin().max(0.05)
                }));
            }
            v.extend(vec![0.0; 15]);
        }
        v.truncate(n);
        v
    }

    fn dice(seed: &mut u64) -> f32 {
        *seed = (seed.wrapping_mul(6_364_136_223_846_793_005)).wrapping_add(1_442_695_040_888_963);
        (*seed >> 40) as f32 / 16_777_216.0
    }

    /// 模擬一次聊天：漏幾成（一直在變）、`late` 格後才聽到、底噪；她每講 `gap` 格，他開口 `len` 格、`his` 這麼大聲
    #[derive(Clone, Copy, Debug)]
    struct Sim {
        firm: bool,
        late: usize,
        leak: f32,
        noise: f32,
        gap: usize,
        len: usize,
        his: f32,
        /// 兩個人都一樣大聲，沒有字和字中間
        flat: bool,
    }

    const SIM: Sim = Sim {
        firm: false,
        late: 5,
        leak: 0.2,
        noise: 0.002,
        gap: 10 * SEC,
        len: 75,
        his: 0.0,
        flat: false,
    };

    /// 她連講 `secs` 秒。`played`：告不告訴它她放多大聲。回停錯幾次、變小聲幾次、開口幾次、停到幾次
    fn leaking(s: Sim, secs: usize, played: bool) -> [usize; 4] {
        let mut c = Chat::new(true);
        if s.firm {
            (0..WRONG).for_each(|_| _ = c.slips.wrong());
        }
        let mut seed = 5;
        let voice = |n, loud, seed: &mut u64| match s.flat {
            true => vec![loud; n],
            false => speech(n, loud, seed),
        };
        let her = voice(secs * SEC, 0.25, &mut seed);
        let (mut out, mut less) = (Vec::<f32>::new(), vec![0u8]);
        let (mut quiet, mut sway, mut got, mut on) = (0, 0.0f32, true, 0..0);
        let [mut wrong, mut dips, mut said, mut heard] = [0; 4];
        let mut him = Vec::new();
        let mut next = s.gap;
        for (i, &h) in her.iter().enumerate() {
            if i == next && s.his > 0.0 {
                him = voice(s.len, s.his, &mut seed);
                (got, said, on) = (false, said + 1, i..i + s.len);
                next = i + s.len + s.gap;
            }
            let him = on.contains(&i).then(|| him[i - on.start]);
            let gain = 1.0 - f32::from(*less.last().unwrap()) / 100.0;
            out.push(if i < quiet { 0.0 } else { h * gain });
            sway = sway * 0.93 + (dice(&mut seed) - 0.5) * 0.5;
            let leak = i.checked_sub(s.late).map_or(0.0, |j| out[j]) * s.leak * sway.exp();
            let hum = s.noise * (0.9 + dice(&mut seed) * 0.2);
            let v = hum.hypot(leak).hypot(him.unwrap_or(0.0));
            let f: Vec<i16> = (0..FRAME)
                .map(|k| ((if k % 2 == 0 { v } else { -v }) * 32767.0) as i16)
                .collect();
            if i < quiet {
                less.push(0);
                continue;
            }
            if played {
                c.leak.played(out[i]);
            }
            if c.hear(&f, Hers::Speaking) == Some(Event::Cut) {
                // 剛講完那幾格才停的，也算停到
                let his = him.is_some() || (!got && i < on.end + 5);
                heard += usize::from(his && !got);
                wrong += usize::from(!his);
                got |= his;
                c.leak.judged(!his);
                quiet = i + 75;
                if his || next < quiet {
                    next = quiet + s.gap;
                }
                (c.first, c.loud, c.peak, c.dip) = (None, 0, [0.0; HOLD], None);
            }
            dips += usize::from(c.less() >= less.last().unwrap() + 40);
            less.push(c.less());
        }
        [wrong, dips, said, heard]
    }

    // mutation：hers 一律回 false → 跟沒告訴它一樣；judged 不看 wrong 都丟 → 停錯不會少這麼多；
    // lap.hear 給蓋掉的那個 → 量不到一圈，停錯不會少
    #[test]
    fn 知道她放多大聲_自己的聲音少變小聲少停錯_他開口照樣停() {
        for late in [3, 5, 12] {
            let s = Sim { late, ..SIM };
            let [was, loud, ..] = leaking(s, 180, false);
            let [wrong, dips, ..] = leaking(s, 180, true);
            assert!(wrong * 10 <= was * 7, "晚 {late} 格停錯：{was} → {wrong}");
            // 晚 12 格的來不及，本來就不變小聲
            assert!(
                late > FAST || dips * 10 <= loud * 6,
                "晚 {late} 格變小聲：{loud} → {dips}"
            );
            // 比漏進來的還小聲的，最多漏聽一次；平常音量每次都停
            for (his, miss) in [(0.06, 1), (0.1, 0), (0.2, 0)] {
                for firm in [false, true] {
                    let [_, _, said, heard] = leaking(Sim { firm, his, ..s }, 180, true);
                    assert!(
                        said >= 5 && heard + miss >= said,
                        "{his} 確認 {firm} 晚 {late} 格：{heard}/{said}"
                    );
                }
            }
        }
    }

    // mutation：LEAK_HOLD 改成 0、不扣底噪、LEAK_SPARE 改成 1.8、ODD_HITS 改成 99、
    // 確認才停也用、LEAK_LOUD 改成 1 → 少停到
    #[test]
    fn 只說半秒_她剛講一兩秒_旁邊吵_都不比沒告訴它難停() {
        const HER: [(usize, f32, usize); 6] = [
            (3, 0.2, 75),
            (3, 0.2, 125),
            (5, 0.2, 75),
            (5, 0.2, 200),
            (5, 0.2, 500),
            (5, 0.02, 75),
        ];
        let (mut bad, mut all) = (Vec::new(), [0; 4]);
        for (firm, noise, his) in [
            (false, 0.002, 0.1),
            (false, 0.002, 0.2),
            (false, 0.009, 0.1),
            (false, 0.009, 0.08),
            (false, 0.018, 0.08),
            (true, 0.002, 0.1),
        ] {
            for (late, leak, gap) in HER {
                for flat in [false, true] {
                    let s = Sim {
                        firm,
                        late,
                        leak,
                        noise,
                        gap,
                        len: 25,
                        his,
                        flat,
                    };
                    let secs = (gap + 25 + 80) * 25 / SEC;
                    let [_, _, n0, was] = leaking(s, secs, false);
                    let [_, _, n1, now] = leaking(s, secs, true);
                    let one = [was, n0, now, n1];
                    all = std::array::from_fn(|i| all[i] + one[i]);
                    // 停錯的次數不一樣，開口的次數也不一樣：比幾成，一種裡差一兩次不算，全部加起來差不到 1%
                    if now * n0 + n0 * n1 / 8 < was * n1 {
                        bad.push(format!("{s:?}：{was}/{n0} → {now}/{n1}"));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
        let [was, n0, now, n1] = all;
        assert!(now * n0 * 100 >= was * n1 * 99, "{was}/{n0} → {now}/{n1}");
    }

    // mutation：played 直接換掉 → 大的那次不見；next 不記 used → 上一格的一直留著
    #[test]
    fn 一格還沒看就問了兩次_放多大聲取大的() {
        let mut l = Leak::default();
        l.next();
        l.played(0.3);
        l.played(0.1);
        assert_eq!(l.now, 0.3);
        l.next();
        l.played(0.05);
        assert_eq!(l.now, 0.05);
    }

    // mutation：next 不留、hers 不看 KNOWN → 一開始就把他當成她
    #[test]
    fn 沒告訴它她放多大聲_跟以前一樣_剛開始也不會把他當成她() {
        let mut l = Leak::default();
        for _ in 0..LEAK {
            assert!(!l.hers(0.1, 0.0, 0.02, None), "不知道放多大聲");
            l.next();
        }
        l.now = 0.2;
        for i in 0..KNOWN + LEAK_HOLD {
            assert_eq!(l.hers(0.04, 0.0, 0.02, None), i + 1 == KNOWN + LEAK_HOLD);
            l.next();
        }
        assert!(l.hers(0.045, 0.0, 0.02, None) && !l.hers(0.2, 0.0, 0.02, None));
        // 她停下來很久了，同樣大聲就不是她
        l.now = 0.0;
        (0..=LEAK_LATE + 1).for_each(|_| l.next());
        assert!(!l.hers(0.04, 0.0, 0.02, None));
    }

    #[test]
    fn 換裝置就忘記漏幾成() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        let live = Live::open(true, &Slips::default());
        live.device("甲");
        live.with(|c| c.leak.k = Some((0.1, 0.2)));
        live.device("甲");
        assert!(live.with(|c| c.leak.k.is_some()).unwrap());
        live.device("乙");
        assert!(live.with(|c| c.leak.k.is_none()).unwrap());
    }
}
