//! 手機和電腦寫同一塊板（#1300 丁）：每 [`BEAT`] 比一次「板上有的」和「對方知道的」，差多少送多少；
//! 收到的照這個套件的上限重查一次才放上板。連線由 App 做，這裡只有一則一則的 JSON 文字。
//!
//! 剛連上兩邊都說 hello、互給整塊，合成一塊。拿掉過的記著：斷線那台還留著的，回來時請它也拿掉。
//! 同一個名字換成另一塊 [`Pad`]，算剛打開，不算他擦掉。太大的板不送（[`Link::too_big`]），別塊照常。
//! 收到的一律當他自己寫的；她圈的、寫的不走這條。`Debug` 只印數量。

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    same_board, stroke_version, Mark, Op, Pad, Stroke, MAX_ID, MAX_POINTS, MAX_STROKES, MAX_TOTAL,
    MAX_Y,
};

/// 多久叫一次 [`Link::beat`]，一次最多送一則：後端平均每秒收 20 則
pub const BEAT: Duration = Duration::from_millis(80);
/// 一則的筆劃最多幾 byte（後端一則收 64 KB）、最多拿掉幾筆
const FULL: usize = 48 * 1024;
const REMOVES: usize = 500;
/// 一塊板最多幾 byte。後端一條連線送到 2 MB 就關，邊寫邊送的小段又多佔一些：留一段給連上之後寫的
const HEAVY: usize = 1_600_000;
/// 記著拿掉過的最多幾筆
const MAX_GONE: usize = 4 * MAX_STROKES;
/// 漏了幾則就再要一次整塊；一條連線最多要幾次，不會兩邊要個不停
const ASK_AGAIN: u8 = 3;
/// 送完之後幾次 [`Link::beat`] 還算在路上（4 秒）
const ON_THE_WAY: u8 = 50;
/// 兩塊不相干的板合在一起，中間空多少（板寬比例）
const GAP: f64 = 0.04;

/// 一塊一塊給：名字兩台要一樣（1–64 個英數、`-`、`_`，不是 [`Pad::id`]）
pub type Boards<'a> = &'a mut dyn FnMut(&mut dyn FnMut(&str, &mut Pad));

type Point = (f64, f64, u64);

#[derive(Deserialize)]
struct Piece {
    id: String,
    #[serde(default)]
    at: usize,
    pts: Vec<Point>,
}

impl Piece {
    fn good(&self) -> bool {
        let inside = |p: &Point| (0.0..=1.0).contains(&p.0) && (0.0..=MAX_Y).contains(&p.1);
        named(&self.id)
            && (self.at.checked_add(self.pts.len())).is_some_and(|n| n <= MAX_POINTS)
            && self.pts.iter().all(inside)
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Told {
    AuthOk {
        conn: String,
    },
    Peers {
        others: usize,
    },
    Bad,
    Board {
        from: String,
        n: u64,
        #[serde(flatten)]
        what: What,
    },
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum What {
    Add {
        id: String,
        strokes: Vec<Piece>,
    },
    Remove {
        id: String,
        strokes: Vec<String>,
    },
    Clear {
        id: String,
    },
    Hello,
    Snapshot {
        id: String,
        part: usize,
        parts: usize,
        strokes: Vec<Piece>,
    },
}

/// 對方知道的這塊板
#[derive(Default)]
struct Known {
    /// 每一筆知道到第幾點
    sent: HashMap<String, usize>,
    /// 剛送出去的：這時別台說拿掉，那台會先拿掉再收到，要再跟它說一次
    fresh: HashSet<String>,
    clears: u64,
    /// 上次比到哪一版
    rev: Option<u64>,
    /// 跟別台合過了：之後再連上不搬位置
    met: bool,
    /// 每一筆量到第幾點、共幾 byte
    size: HashMap<String, (usize, usize)>,
    /// 太大，先不送
    heavy: bool,
    /// 合板曾經放不下。騰出筆數或點數才再要一次，不存放不下的筆。
    full: Option<(usize, usize)>,
    /// 對端移除時尚未送達的筆尾，只給同一筆的明確復原使用。
    tails: HashMap<String, Stroke>,
    /// 要過整塊、還沒給的
    owed: BTreeSet<String>,
}

impl Known {
    fn forget(&mut self, pad: &mut Pad, id: &str) {
        self.sent.remove(id);
        if pad.deleted.len() >= MAX_GONE {
            pad.deleted.clear();
        }
        let (root, n) = stroke_version(id);
        let last = pad.deleted.entry(root.into_owned()).or_default();
        *last = (*last).max(n);
    }

    fn deleted(pad: &Pad, id: &str) -> bool {
        let (root, n) = stroke_version(id);
        pad.deleted.get(root.as_ref()).is_some_and(|old| *old >= n)
    }

    // 超過傳輸上限的板也可能分批移除。保留未送達的尾點，但不超過一板。
    fn remember_tails(&mut self, pad: &Pad, out: impl Fn(&Stroke) -> bool) {
        let mut points = self.tails.values().map(|s| s.pts.len()).sum::<usize>();
        for s in pad.strokes.iter().filter(|s| out(s)) {
            if self.sent.get(&s.id).copied().unwrap_or(0) >= s.pts.len()
                && !self.fresh.contains(&s.id)
            {
                continue;
            }
            if self.tails.len() >= MAX_STROKES || points + s.pts.len() > MAX_TOTAL {
                self.tails.clear();
                points = 0;
            }
            points += s.pts.len();
            self.tails
                .insert(stroke_version(&s.id).0.into_owned(), s.clone());
        }
    }

    /// 別台拿掉的
    fn told_gone(&mut self, pad: &mut Pad, key: &str, ids: Vec<String>, wire: &mut Wire) {
        let mut again = Vec::new();
        for id in ids.into_iter().filter(|id| named(id)) {
            self.forget(pad, &id);
            if self.fresh.remove(&id) {
                again.push(id);
            }
        }
        wire.remove(key, pad, again);
    }

    /// 送出去會不會太大；只量新的點
    fn weigh(&mut self, pad: &Pad) {
        let mut was = std::mem::take(&mut self.size);
        for s in &pad.strokes {
            let (n, bytes) = was.remove(&s.id).unwrap_or((0, s.id.len() + 40));
            let more = s.pts.get(n..).unwrap_or_default().iter();
            let more: usize = more.map(|p| short(s, p).to_string().len() + 1).sum();
            let now = (s.pts.len(), bytes + more);
            self.size.insert(s.id.clone(), now);
        }
        self.heavy = self.size.values().map(|(_, b)| b).sum::<usize>() > HEAVY;
    }

    /// 不是上次那塊板了：重新來過
    fn swapped(&mut self, pad: &mut Pad) -> bool {
        pad.linked = true;
        let other = self.rev.is_some_and(|r| !same_board(r, pad.revision));
        if other {
            *self = Self::default();
        }
        other
    }

    /// 他清掉、擦掉、退掉的
    fn missing(&self, pad: &Pad) -> Vec<String> {
        let here: HashSet<&str> = pad.strokes.iter().map(|s| s.id.as_str()).collect();
        let gone = self.sent.keys().filter(|id| !here.contains(id.as_str()));
        gone.cloned().collect()
    }

    /// 整塊會另外給：只記下來，不一筆一筆送
    fn quiet(&mut self, pad: &mut Pad) {
        for id in self.missing(pad) {
            self.forget(pad, &id);
        }
        self.catch_up(pad);
    }

    fn catch_up(&mut self, pad: &Pad) {
        for s in &pad.strokes {
            self.sent.insert(s.id.clone(), s.pts.len());
        }
        (self.clears, self.rev) = (pad.clears, Some(pad.revision));
    }
}

/// 要送的，和後端這條連線送完之後記得的：它只記最近一塊板的每一筆到第幾點，接不上的不收
#[derive(Default)]
struct Wire {
    out: VecDeque<String>,
    board: String,
    points: HashMap<String, usize>,
}

impl Wire {
    fn say(&mut self, what: &Value) {
        self.out.push_back(what.to_string());
    }

    fn turn_to(&mut self, key: &str) {
        if self.board != key {
            self.board = key.into();
            self.points.clear();
        }
    }

    fn remove(&mut self, key: &str, pad: &Pad, mut ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        // 換輪用新筆號取代。先刪舊筆會把對端還沒傳來的筆尾一起刪掉。
        let present: HashSet<_> = pad
            .strokes
            .iter()
            .map(|s| stroke_version(&s.id).0)
            .collect();
        ids.retain(|id| !present.contains(&stroke_version(id).0));
        self.remove_ids(key, &ids);
    }

    fn remove_ids(&mut self, key: &str, ids: &[String]) {
        if self.board == key {
            for id in ids {
                self.points.remove(id);
            }
        }
        for some in ids.chunks(REMOVES) {
            self.say(&json!({"op": "remove", "id": key, "strokes": some}));
        }
    }
}

enum Batch {
    Collecting {
        at: usize,
        parts: usize,
        strokes: Vec<Piece>,
    },
    Requested {
        at: usize,
        parts: usize,
    },
}

/// 一個人的這一台：斷線重連用同一個；登出、換帳號要丟掉
#[derive(Default)]
pub struct Link {
    known: HashMap<String, Known>,
    wire: Wire,
    /// 等著要整塊的
    asks: BTreeSet<String>,
    me: String,
    others: usize,
    /// 每台上一則是第幾則
    seen: HashMap<String, u64>,
    again: u8,
    /// 後端說不收、整個重送過幾次
    refused: u8,
    /// 幾次沒東西送了
    calm: u8,
    /// 正在收的整塊：誰的、哪一塊、收到第幾則
    whole: HashMap<(String, String), Batch>,
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (n, o) = (self.known.len(), self.others);
        write!(f, "Link({n} boards, {o} others)")
    }
}

impl Link {
    /// 另外開著幾台；0 就什麼都不送
    pub fn others(&self) -> usize {
        self.others
    }

    /// 這塊太大，沒在送（別台寫的還是收）；擦掉一些就接著送
    pub fn too_big(&self, key: &str) -> bool {
        self.known.get(key).is_some_and(|k| k.heavy)
    }

    /// 斷線了：對方知道到哪留著，重連再合一次
    pub fn down(&mut self) {
        self.wire = Wire::default();
        self.asks.clear();
        // 超大板延後補給的也是本次連線的對象。
        for k in self.known.values_mut() {
            k.owed.clear();
        }
        self.seen.clear();
        self.whole.clear();
        (self.others, self.again, self.refused) = (0, 0, 0);
    }

    /// 收到一則。回 true＝板子變了要重畫；看不懂的丟掉
    pub fn take(&mut self, text: &str, boards: Boards) -> bool {
        match serde_json::from_str(text) {
            Ok(Told::AuthOk { conn }) => self.me = conn,
            Ok(Told::Peers { others }) => {
                let was = std::mem::replace(&mut self.others, others);
                if was == 0 && others > 0 {
                    // 中間寫的、拿掉的跟著整塊給
                    boards(&mut |key, pad| {
                        let k = self.known.entry(key.into()).or_default();
                        k.swapped(pad);
                        k.quiet(pad);
                    });
                }
                if others > was {
                    self.hello();
                } else if others == 0 {
                    // 還沒送的沒有人要了，下次給整塊
                    self.down();
                }
            }
            // 有一則後端沒收，不知道是哪一則：每一筆都從頭送
            Ok(Told::Bad) if self.refused < ASK_AGAIN => {
                self.refused += 1;
                self.wire.points.clear();
                for k in self.known.values_mut() {
                    k.sent.values_mut().for_each(|n| *n = 0);
                    // 換一個版數，下次一定再比；高位是哪塊板，要留著
                    k.rev = k.rev.map(|r| r ^ 1);
                }
            }
            Ok(Told::Bad) => {}
            Ok(Told::Board { from, n, what }) => return self.told(from, n, what, boards),
            Err(_) => {}
        }
        false
    }

    fn hello(&mut self) {
        self.wire.say(&json!({"op": "hello"}));
    }

    fn told(&mut self, from: String, n: u64, what: What, boards: Boards) -> bool {
        let last = self.seen.insert(from.clone(), n);
        // 整塊只給一台，不佔號
        let step = u64::from(!matches!(what, What::Snapshot { .. }));
        let mut lost = last.is_some_and(|l| n != l + step);
        // 同一來源的補板各段會連著送。換板或普通訊息都結束前批，
        // 還沒收完就是漏尾。整批未到，或同板跨批段號恰好連續，沒有序號可辨，靠重連。
        self.whole.retain(|(peer, board), batch| {
            if peer != &from || matches!(&what, What::Snapshot { id, .. } if id == board) {
                return true;
            }
            lost |= matches!(batch, Batch::Collecting { .. });
            false
        });
        let mut changed = false;
        match what {
            What::Hello => {
                self.asks.insert(from);
            }
            What::Add { id, strokes } => {
                changed = self.merge(None, &id, strokes, boards, &mut lost);
            }
            What::Remove { id, strokes } => self.on(&id, boards, |k, pad, wire| {
                let gone: HashSet<_> = strokes.iter().collect();
                k.remember_tails(pad, |s| gone.contains(&s.id));
                changed = drop_strokes(pad, |s| gone.contains(&s.id));
                k.told_gone(pad, &id, strokes, wire);
            }),
            What::Clear { id } => self.on(&id, boards, |k, pad, wire| {
                let all = pad.strokes.iter().map(|s| s.id.clone()).collect();
                k.tails.clear();
                k.remember_tails(pad, |_| true);
                changed = drop_strokes(pad, |_| true) || !pad.marks.is_empty();
                k.told_gone(pad, &id, all, wire);
                pad.clear_marks();
            }),
            What::Snapshot {
                id,
                part,
                parts,
                strokes,
            } => {
                let key = (from, id);
                if part == 0 || part > parts {
                    return false;
                }
                let prev = self.whole.remove(&key);
                let got = match prev {
                    _ if part == 1 => Some(Vec::new()),
                    Some(Batch::Collecting {
                        at,
                        parts: total,
                        strokes,
                    }) if total == parts && at == part - 1 => Some(strokes),
                    // 只略過同批後續片段。段號重來或總段數改變，是下一批。
                    Some(Batch::Requested { at, parts: total }) if total == parts && at < part => {
                        None
                    }
                    _ => {
                        lost = true;
                        None
                    }
                };
                if let Some(mut all) = got {
                    all.extend(strokes);
                    if all.iter().map(|p| p.pts.len()).sum::<usize>() <= MAX_TOTAL {
                        if part == parts {
                            changed = self.merge(Some(&key.0), &key.1, all, boards, &mut lost);
                        } else {
                            self.whole.insert(
                                key,
                                Batch::Collecting {
                                    at: part,
                                    parts,
                                    strokes: all,
                                },
                            );
                        }
                    }
                } else if part < parts {
                    self.whole.insert(key, Batch::Requested { at: part, parts });
                }
            }
        }
        if lost && self.again < ASK_AGAIN {
            self.again += 1;
            self.hello();
        }
        changed
    }

    /// 動名字是 `id` 的那塊；這台沒開過就不管，開了會再要整塊
    fn on(&mut self, id: &str, boards: Boards, f: impl FnOnce(&mut Known, &mut Pad, &mut Wire)) {
        let mut f = Some(f);
        boards(&mut |key, pad| {
            if key == id {
                if let (Some(k), Some(f)) = (self.known.get_mut(key), f.take()) {
                    // 同名新板可能先收訊息才輪到 beat。不能拿舊板比擦除，也要向別台要整板。
                    if k.swapped(pad) {
                        self.wire.say(&json!({"op": "hello"}));
                    }
                    f(k, pad, &mut self.wire);
                }
            }
        });
    }

    /// 整板和增量都可能早於本機下一拍抵達，先處理本機擦除。
    fn merge(
        &mut self,
        from: Option<&str>,
        id: &str,
        all: Vec<Piece>,
        boards: Boards,
        lost: &mut bool,
    ) -> bool {
        let mut changed = false;
        // 同時初次合板的幾台已互傳 hello，按連線編號排出先後。
        let rank = self
            .seen
            .keys()
            .filter(|peer| *peer < &self.me)
            .count()
            .min(self.others);
        self.on(id, boards, |k, pad, wire| {
            let mut gone: BTreeSet<_> = k.missing(pad).into_iter().collect();
            for old in &gone {
                k.forget(pad, old);
            }
            // 兩台各寫各的、第一次合：一台的搬到另一台的下面，才不會疊在一起
            let new = |p: &Piece| {
                let root = stroke_version(&p.id).0;
                !Known::deleted(pad, &p.id)
                    && pad.strokes.iter().all(|s| stroke_version(&s.id).0 != root)
            };
            if from.is_some() && rank > 0 && !k.met && !all.is_empty() && all.iter().all(new) {
                changed |= below(pad, &all, rank);
            }
            k.met = true;
            for p in all {
                if Known::deleted(pad, &p.id) {
                    // 舊整筆可能是斷線期間沒收到移除，單獨晚到的筆尾直接略過。
                    if p.at == 0 {
                        gone.insert(p.id);
                    }
                } else {
                    match put(pad, k, p) {
                        Some(on) => changed |= on,
                        None => *lost = true,
                    }
                }
            }
            let gone: Vec<_> = gone.into_iter().collect();
            wire.remove(id, pad, gone);
        });
        changed
    }

    /// 每 [`BEAT`] 叫一次：要送的下一則，沒有是 None
    pub fn beat(&mut self, boards: Boards) -> Option<String> {
        if self.others == 0 {
            return None;
        }
        if self.wire.out.is_empty() {
            let asks = std::mem::take(&mut self.asks);
            let mut opened = false;
            boards(&mut |key, pad| {
                if !named(key) {
                    return;
                }
                let k = self.known.entry(key.into()).or_insert_with(|| {
                    opened = true;
                    Known::default()
                });
                opened |= k.swapped(pad);
                k.owed.extend(asks.iter().cloned());
                if k.rev != Some(pad.revision) || !asks.is_empty() {
                    k.weigh(pad);
                }
                if k.rev != Some(pad.revision) {
                    if k.full
                        .is_some_and(|(n, pts)| pad.strokes.len() < n || pad.points() < pts)
                    {
                        k.full = None;
                        opened = true;
                    }
                    diff(key, k, pad, &mut self.wire, &self.seen);
                }
                if !k.heavy {
                    for to in std::mem::take(&mut k.owed) {
                        whole(key, &to, k, pad, &mut self.wire);
                    }
                }
            });
            // 這塊剛打開：別台可能早就寫了
            if opened {
                self.hello();
            }
        }
        let next = self.wire.out.pop_front();
        self.calm = if next.is_some() {
            0
        } else {
            self.calm.saturating_add(1)
        };
        if self.calm == ON_THE_WAY {
            self.known.values_mut().for_each(|k| k.fresh.clear());
        }
        next
    }
}

fn named(id: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    !id.is_empty() && id.len() <= MAX_ID && id.bytes().all(ok)
}

/// 一段放上板。Some(true)＝有變；None＝接不上，中間漏了；格式不對、滿了的丟掉
fn put(pad: &mut Pad, k: &mut Known, p: Piece) -> Option<bool> {
    if !p.good() || p.pts.is_empty() {
        return Some(false);
    }
    // 同一筆在兩台各退了不同次，收到較新輪次只換筆號，較舊的不能再加一筆。
    let (root, round) = stroke_version(&p.id);
    let here = pad
        .strokes
        .iter()
        .position(|s| s.id == p.id || stroke_version(&s.id).0 == root);
    let have = here.map_or(0, |i| pad.strokes[i].pts.len());
    let end = p.at + p.pts.len();
    let tail = k.tails.get(root.as_ref()).filter(|s| {
        here.is_none() && p.at == 0 && round > stroke_version(&s.id).1 && s.pts.len() > end
    });
    let need = tail.map_or(end, |s| s.pts.len());
    let points = pad.points();
    if (here.is_none() && pad.strokes.len() >= MAX_STROKES)
        || points + need.saturating_sub(have) > MAX_TOTAL
    {
        k.full = Some((pad.strokes.len(), points));
        return Some(false);
    }
    if p.at > have {
        return None;
    }
    if let Some(i) = here {
        let renamed = pad.strokes[i].id != p.id;
        if renamed {
            if round <= stroke_version(&pad.strokes[i].id).1 || p.at != 0 {
                return Some(false);
            }
            let old = std::mem::replace(&mut pad.strokes[i].id, p.id.clone());
            k.forget(pad, &old);
            pad.rename_undo(&old, &p.id);
        }
        if have >= end {
            if renamed {
                // 同一筆在這台多寫了幾點，換成新號後還要補給對方。
                k.sent.insert(p.id, end);
                pad.revision += 1;
            }
            return Some(renamed);
        }
        let s = &mut pad.strokes[i];
        s.pts.truncate(p.at);
        s.pts.extend(p.pts);
    } else {
        // 正在寫的那一筆要留在最後
        let at = pad.written().len();
        let keep_tail = tail.is_some();
        let pts = k
            .tails
            .remove(root.as_ref())
            .filter(|_| keep_tail)
            .map_or(p.pts, |s| s.pts);
        pad.strokes.insert(
            at,
            Stroke {
                id: p.id.clone(),
                pts,
            },
        );
    }
    k.sent.insert(p.id, end);
    pad.revision += 1;
    Some(true)
}

/// 別台拿掉的：正在寫的也算，退一筆不會再退到它
fn drop_strokes(pad: &mut Pad, out: impl Fn(&Stroke) -> bool) -> bool {
    let writing = pad.strokes.get(pad.written().len());
    if writing.is_some_and(&out) {
        pad.held = None;
    }
    let before = pad.strokes.len();
    let gone: HashSet<String> = (pad.strokes.extract_if(.., |s| out(s)))
        .map(|s| s.id)
        .collect();
    (pad.undo).retain(|o| !matches!(o, Op::Add(id) if gone.contains(id)));
    let changed = pad.strokes.len() != before;
    pad.revision += u64::from(changed);
    changed
}

/// 整塊搬到 `all` 的下面，換新的 id（舊的位置別台可能已經拿到了，當成拿掉）
fn below(pad: &mut Pad, all: &[Piece], rank: usize) -> bool {
    let ys = |pts: &[Point]| pts.iter().map(|p| p.1).collect::<Vec<_>>();
    let held = match &pad.held {
        Some(crate::Held::Eraser(_, _, gone)) => Some(gone),
        _ => None,
    };
    let saved = pad
        .undo
        .iter()
        .filter_map(|op| match op {
            Op::Remove(gone) => Some(gone),
            _ => None,
        })
        .chain(held)
        .flatten()
        .map(|(_, s)| s);
    let mine = pad
        .strokes
        .iter()
        .chain(saved)
        .flat_map(|s| s.pts.iter().map(|p| p.1));
    let floor = (all.iter().filter(|p| p.good()))
        .flat_map(|p| ys(&p.pts))
        .fold(0.0, f64::max);
    let (top, end) = mine.fold((MAX_Y, 0.0f64), |(a, b), y| (a.min(y), b.max(y)));
    let by = floor + GAP - top + (rank - 1) as f64 * (end - top + GAP);
    if pad.strokes.is_empty() || by <= 0.0 || end + by > MAX_Y {
        return false;
    }
    pad.move_down(by);
    true
}

impl Pad {
    fn move_down(&mut self, by: f64) {
        // 還沒提筆時，後面的點也要跟著整筆搬，不能提早結束手勢。
        let shift = |gone: &mut Vec<(usize, Stroke)>| {
            for (_, s) in gone {
                for p in &mut s.pts {
                    p.1 += by;
                }
            }
        };
        match &mut self.held {
            Some(crate::Held::Pen(offset)) => *offset += by,
            Some(crate::Held::Eraser(_, _, gone)) => shift(gone),
            None => {}
        }
        let mut names = HashMap::new();
        for s in &mut self.strokes {
            let old = std::mem::replace(&mut s.id, format!("{}-{}", self.who, self.next));
            names.insert(old, s.id.clone());
            self.next += 1;
            s.pts.iter_mut().for_each(|p| p.1 += by);
        }
        for m in &mut self.marks {
            match m {
                Mark::Circle(a) => a.y += by,
                Mark::Tex(t, _) | Mark::Text(t) => t.y += by,
            }
        }
        for op in &mut self.undo {
            match op {
                Op::Add(id) => {
                    if let Some(new) = names.get(id) {
                        *id = new.clone();
                    }
                }
                Op::Remove(gone) => shift(gone),
            }
        }
        self.revision += 1;
    }
}

/// 上次之後變了什麼
fn diff(key: &str, k: &mut Known, pad: &mut Pad, wire: &mut Wire, peers: &HashMap<String, u64>) {
    let gone = k.missing(pad);
    gone.iter().for_each(|id| k.forget(pad, id));
    // 清板隨即復原並非全板清除，不能把另一台剛寫、還在路上的筆一起拿掉。
    let replaced = pad.strokes.iter().any(|s| stroke_version(&s.id).1 > 0);
    if pad.clears != k.clears && k.sent.is_empty() && !replaced {
        wire.say(&json!({"op": "clear", "id": key}));
        wire.turn_to(key);
        wire.points.clear();
    } else if k.heavy {
        wire.remove_ids(key, &gone);
    } else {
        wire.remove(key, pad, gone);
    }
    if k.heavy {
        // 沒送的不記成送過，變小了再送
        (k.clears, k.rev) = (pad.clears, Some(pad.revision));
        return;
    }
    let more = pad.strokes.iter().filter_map(|s| {
        let at = k.sent.get(&s.id).copied().unwrap_or(0);
        let goes_on = wire.points.get(&s.id) == Some(&at);
        (at < s.pts.len()).then_some((s, if goes_on { at } else { 0 }))
    });
    let more: Vec<_> = more.collect();
    if !more.is_empty() {
        wire.turn_to(key);
        k.met = true;
    }
    // 先用新筆號接手，對端還在寫的筆尾和退筆紀錄才會留下。若新舊筆同時
    // 計入會超額，沿用補板的分段傳輸（額度獨立），最後才回收舊筆號。
    let roots: HashMap<_, _> = more
        .iter()
        .filter_map(|(s, _)| {
            let (root, n) = stroke_version(&s.id);
            (n > 0).then_some((root, n))
        })
        .collect();
    let old: Vec<_> = if roots.is_empty() {
        Vec::new()
    } else {
        wire.points
            .keys()
            .filter(|id| {
                let (root, n) = stroke_version(id);
                roots.get(&root).is_some_and(|new| *new > n)
            })
            .cloned()
            .collect()
    };
    if !old.is_empty()
        && !peers.is_empty()
        && (wire.points.len() + more.len() > MAX_STROKES
            || wire.points.values().sum::<usize>() + pad.points() > MAX_TOTAL
            // 換號時新舊筆會同時計算，留同樣的分段餘量。
            || k.size.values().map(|(_, bytes)| bytes).sum::<usize>() > HEAVY / 2)
    {
        k.owed.extend(peers.keys().cloned());
        for to in std::mem::take(&mut k.owed) {
            whole(key, &to, k, pad, wire);
        }
    } else {
        for (s, _) in &more {
            k.fresh.insert(s.id.clone());
            wire.points.insert(s.id.clone(), s.pts.len());
        }
        for strokes in pack(more.into_iter()) {
            wire.say(&json!({"op": "add", "id": key, "strokes": strokes}));
        }
    }
    wire.remove_ids(key, &old);
    k.catch_up(pad);
}

fn whole(key: &str, to: &str, k: &mut Known, pad: &Pad, wire: &mut Wire) {
    // 空板也要告知離線那台已刪到哪一輪，否則它下一次復原會重用已刪的編號。
    // 第一輪以前的擦除照舊靠舊筆抵達時回 remove，只有復原過的筆才需補輪次。
    let removed: Vec<_> = pad
        .deleted
        .iter()
        .filter(|(_, n)| **n > 0)
        .map(|(root, n)| format!("r{n:016x}_{root}"))
        .collect();
    wire.remove(key, pad, removed);
    let all = pack(pad.strokes.iter().map(|s| (s, 0)));
    let parts = all.len();
    for (i, strokes) in all.into_iter().enumerate() {
        wire.say(&json!({"op": "snapshot", "id": key, "to": to, "part": i + 1, "parts": parts, "strokes": strokes}));
    }
    if parts > 0 {
        wire.turn_to(key);
    }
    for s in &pad.strokes {
        k.fresh.insert(s.id.clone());
        wire.points.insert(s.id.clone(), s.pts.len());
    }
}

/// 送出去的一點。時間從這一筆的第一點算：只拿來看寫多快，字也短
fn short(s: &Stroke, p: &Point) -> Value {
    let start = s.pts.first().map_or(0, |p| p.2);
    let cut = |v: f64| (v * 1e5).round() / 1e5;
    json!([cut(p.0), cut(p.1), p.2.saturating_sub(start)])
}

/// 每一筆從第幾點開始，切成一則一則放得下的
fn pack<'a>(strokes: impl Iterator<Item = (&'a Stroke, usize)>) -> Vec<Vec<Value>> {
    let (mut all, mut size) = (Vec::<Vec<Value>>::new(), FULL);
    for (s, mut at) in strokes {
        while at < s.pts.len() {
            if size >= FULL {
                all.push(Vec::new());
                size = 0;
            }
            let (mut pts, from) = (Vec::new(), at);
            size += s.id.len() + 32;
            while at < s.pts.len() && (pts.is_empty() || size < FULL) {
                let p = short(s, &s.pts[at]);
                size += p.to_string().len() + 1;
                pts.push(p);
                at += 1;
            }
            if let Some(last) = all.last_mut() {
                last.push(json!({"id": s.id, "at": from, "pts": pts}));
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tool;

    /// 後端的 board_ws.py：一條連線只記最近一塊板，每一筆幾點、幾 byte
    #[derive(Clone, Default)]
    struct Size(String, HashMap<String, (usize, usize)>);

    #[derive(Debug, PartialEq)]
    enum Says {
        Ok,
        Bad,
        TooBig,
    }

    impl Size {
        fn add(&mut self, v: &Value) -> Says {
            if self.0 != v["id"] {
                *self = Self(v["id"].as_str().unwrap().into(), HashMap::new());
            }
            for s in v["strokes"].as_array().unwrap() {
                let (id, at) = (
                    s["id"].as_str().unwrap(),
                    s["at"].as_u64().unwrap() as usize,
                );
                let was = self.1.get(id).copied().filter(|_| at > 0);
                let (points, size) = was.unwrap_or_default();
                if at != points {
                    return Says::Bad;
                }
                let n = points + s["pts"].as_array().unwrap().len();
                self.1.insert(id.into(), (n, size + s.to_string().len()));
            }
            let sum = |f: fn(&(usize, usize)) -> usize| self.1.values().map(f).sum::<usize>();
            if sum(|v| v.1) > 2 << 20 || sum(|v| v.0) > MAX_TOTAL || self.1.len() > MAX_STROKES {
                return Says::TooBig;
            }
            Says::Ok
        }

        fn take(&mut self, parts: &mut Self, v: &Value) -> Says {
            match v["op"].as_str().unwrap() {
                "add" => return self.add(v),
                "snapshot" => {
                    if v["part"] == 1 {
                        *parts = Self(v["id"].as_str().unwrap().into(), HashMap::new());
                    }
                    let says = parts.add(v);
                    if says == Says::Ok && v["part"] == v["parts"] {
                        if parts.0 != self.0 {
                            *self = Self(parts.0.clone(), HashMap::new());
                        }
                        for (id, n) in &parts.1 {
                            let was = self.1.entry(id.clone()).or_default();
                            *was = *n.max(was);
                        }
                    }
                    return says;
                }
                "remove" if self.0 == v["id"] => {
                    for id in v["strokes"].as_array().unwrap() {
                        self.1.remove(id.as_str().unwrap());
                    }
                }
                "clear" => *self = Self(v["id"].as_str().unwrap().into(), HashMap::new()),
                _ => {}
            }
            Says::Ok
        }
    }

    struct One {
        pad: Pad,
        /// 另一塊板
        math: Pad,
        link: Link,
        on: bool,
        n: u64,
        size: Size,
        parts: Size,
        said: Vec<Value>,
        /// 被關過幾次（1009）、被退過幾則
        shut: usize,
        bad: usize,
    }

    /// 照後端轉送
    struct Room(Vec<One>, VecDeque<(usize, Value)>);

    impl Room {
        fn new(n: usize) -> Self {
            let one = |i: usize| One {
                pad: Pad::new("x", &format!("w{i}")),
                math: Pad::new("y", &format!("m{i}")),
                link: Link::default(),
                on: false,
                n: 0,
                size: Size::default(),
                parts: Size::default(),
                said: Vec::new(),
                shut: 0,
                bad: 0,
            };
            Self((0..n).map(one).collect(), VecDeque::new())
        }

        fn give(&mut self, i: usize, v: &Value) {
            let One {
                pad, math, link, ..
            } = &mut self.0[i];
            link.take(&v.to_string(), &mut |f| {
                f("natasha", pad);
                f("math", math);
            });
        }

        fn count(&mut self) {
            let on = self.0.iter().filter(|o| o.on).count();
            for i in 0..self.0.len() {
                if self.0[i].on {
                    self.give(i, &json!({"type": "peers", "others": on - 1}));
                }
            }
        }

        fn up(&mut self, i: usize) {
            let o = &mut self.0[i];
            (o.on, o.n) = (true, 0);
            (o.size, o.parts) = Default::default();
            self.give(i, &json!({"type": "auth_ok", "conn": format!("c{i}")}));
            self.count();
        }

        fn down(&mut self, i: usize) {
            self.1.retain(|m| m.0 != i);
            self.0[i].on = false;
            self.0[i].link.down();
            self.count();
        }

        fn beat(&mut self, i: usize) -> bool {
            if !self.0[i].on {
                return false;
            }
            let o = &mut self.0[i];
            let Some(text) = o.link.beat(&mut |f| {
                f("natasha", &mut o.pad);
                f("math", &mut o.math);
            }) else {
                return false;
            };
            assert!(text.len() <= 64 * 1024, "一則 64 KB");
            let mut v: Value = serde_json::from_str(&text).unwrap();
            match o.size.take(&mut o.parts, &v) {
                Says::Ok => {}
                Says::Bad => {
                    o.bad += 1;
                    self.give(i, &json!({"type": "bad"}));
                    return true;
                }
                // 關掉，App 重連
                Says::TooBig => {
                    o.shut += 1;
                    self.down(i);
                    self.up(i);
                    return true;
                }
            }
            o.said.push(v.clone());
            // 整塊只給一台，不佔號
            o.n += u64::from(v["op"] != "snapshot");
            (v["type"], v["from"], v["n"]) = ("board".into(), format!("c{i}").into(), o.n.into());
            for j in 0..self.0.len() {
                if j != i && self.0[j].on && (v["to"].is_null() || v["to"] == format!("c{j}")) {
                    self.1.push_back((j, v.clone()));
                }
            }
            true
        }

        /// 路上的到一則
        fn land(&mut self) -> bool {
            let Some((j, v)) = self.1.pop_front() else {
                return false;
            };
            if self.0[j].on {
                self.give(j, &v);
            }
            true
        }

        fn settle(&mut self) {
            for _ in 0..3000 {
                let sent = (0..self.0.len()).filter(|i| self.beat(*i)).count();
                if self.land() | (sent > 0) {
                    continue;
                }
                return;
            }
            panic!("一直送個不停");
        }

        fn write(&mut self, i: usize, x: f64, y: f64) {
            let p = &mut self.0[i].pad;
            p.down(x, y, 5000, 400., Tool::Pen);
            p.drag(x + 9., y + 9., 5016, 400.);
            p.drag(x + 20., y, 5032, 400.);
            p.up();
        }

        /// 每一筆的 id 和點（四捨五入到送的位數）
        fn sees(&self, i: usize) -> Vec<String> {
            let r = |v: f64| (v * 1e5).round() as i64;
            let one = |s: &Stroke| {
                let pts: Vec<_> = s.pts.iter().map(|p| (r(p.0), r(p.1))).collect();
                format!("{} {pts:?}", s.id)
            };
            let (a, b) = (&self.0[i].pad.strokes, &self.0[i].math.strokes);
            let mut all: Vec<_> = a.iter().chain(b).map(one).collect();
            all.sort();
            all
        }

        fn same(&self) {
            for i in 1..self.0.len() {
                assert_eq!(self.sees(i), self.sees(0), "第 {i} 台");
            }
        }

        fn ops(&self, i: usize) -> Vec<&str> {
            let said = self.0[i].said.iter();
            said.map(|v| v["op"].as_str().unwrap()).collect()
        }
    }

    fn two() -> Room {
        let mut r = Room::new(2);
        r.up(0);
        r.up(1);
        r.settle();
        r
    }

    #[test]
    fn a_stroke_shows_while_it_is_being_written() {
        let mut r = two();
        let p = &mut r.0[0].pad;
        p.down(10., 10., 0, 400., Tool::Pen);
        p.drag(20., 20., 16, 400.);
        r.settle();
        assert_eq!(r.0[1].pad.strokes[0].pts.len(), 2, "還沒提筆");
        r.0[0].pad.drag(30., 20., 32, 400.);
        r.settle();
        r.same();
        let last = r.0[0].said.last().unwrap();
        assert_eq!(last["strokes"][0]["at"], 2, "只送新的點");
        assert_eq!(last["strokes"][0]["pts"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn nobody_else_there_sends_nothing() {
        let mut r = Room::new(2);
        r.up(0);
        r.write(0, 10., 10.);
        r.settle();
        assert!(r.0[0].said.is_empty(), "沒有另一台，筆劃不出去");
        r.up(1);
        r.settle();
        r.same();
        assert_eq!(r.0[1].pad.strokes.len(), 1, "開了就看得到之前寫的");
    }

    #[test]
    fn erasing_undoing_and_clearing_go_across() {
        let mut r = two();
        r.write(0, 10., 10.);
        r.write(1, 100., 100.);
        r.settle();
        r.same();
        r.0[1].pad.down(20., 20., 0, 400., Tool::Eraser);
        r.0[1].pad.up();
        r.settle();
        r.same();
        assert_eq!(r.0[0].pad.strokes.len(), 1, "在這台擦掉那台寫的");
        assert!(!r.0[0].pad.can_undo(), "已經擦掉的，那台不會退到空的");
        r.0[1].pad.undo();
        r.settle();
        r.same();
        assert_eq!(r.0[0].pad.strokes.len(), 2, "退回來");
        r.0[0]
            .pad
            .set_marks(&json!([{"kind": "circle", "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1}]));
        r.0[1].pad.clear();
        r.settle();
        assert!(
            r.0[0].pad.is_empty() && r.0[0].pad.marks.is_empty(),
            "清掉連她圈的"
        );
        r.0[1].pad.undo();
        r.settle();
        r.same();
        assert_eq!(r.0[0].pad.strokes.len(), 2);
    }

    /// 只退掉一筆不能當成清掉：另一台正在寫的會不見
    #[test]
    fn undoing_the_only_stroke_is_not_a_clear() {
        let mut r = two();
        r.write(0, 10., 10.);
        r.settle();
        r.0[0].pad.undo();
        r.settle();
        assert!(!r.ops(0).contains(&"clear"));
        r.same();
    }

    /// 斷線時各改各的，回來合在一起；拿掉的不會又冒出來
    #[test]
    fn a_break_in_the_line_mends() {
        let mut r = two();
        r.write(0, 10., 10.);
        r.write(0, 10., 60.);
        r.settle();
        r.down(1);
        r.0[0].pad.down(20., 20., 0, 400., Tool::Eraser);
        r.0[0].pad.up();
        r.write(1, 10., 120.);
        r.settle();
        r.up(1);
        r.settle();
        r.same();
        assert_eq!(r.0[0].pad.strokes.len(), 2);
        // 寫到一半斷線
        r.0[1].pad.down(200., 10., 0, 400., Tool::Pen);
        r.settle();
        r.down(1);
        r.0[1].pad.drag(220., 30., 16, 400.);
        r.up(1);
        r.settle();
        r.0[1].pad.drag(240., 30., 32, 400.);
        r.settle();
        r.same();
    }

    #[test]
    fn restore_long_ids_remain_valid_after_many_rounds() {
        let mut r = two();
        add(&mut r.0[0].pad, long(&"z".repeat(MAX_ID), 3));
        r.settle();
        for _ in 0..5 {
            r.0[0].pad.clear();
            r.settle();
            assert!(r.0[0].pad.undo());
            r.settle();
            r.same();
            let pad = &r.0[0].pad;
            assert_eq!(pad.strokes.len(), 1);
            assert!(named(&pad.strokes[0].id));
            assert!(Pad::load(&pad.save(), "w0").is_some());
        }
    }

    #[test]
    fn restore_in_different_rounds() {
        for offline in [true, false] {
            let mut r = two();
            r.write(0, 10., 10.);
            r.settle();
            for o in &mut r.0 {
                o.pad.clear();
            }
            r.settle();
            if offline {
                r.down(0);
                assert!(r.0[1].pad.undo());
            }
            for i in 0..2 {
                if i != 0 {
                    r.0[0].pad.clear();
                    r.settle();
                }
                assert!(r.0[0].pad.undo());
                r.settle();
            }
            if offline {
                r.up(0);
            } else {
                r.0[1].pad.undo();
            }
            r.settle();
            r.same();
            assert_eq!(r.sees(0).len(), 1, "離線 {offline}");
            assert!(r.0[0].pad.undo());
            r.settle();
            r.same();
            assert!(r.sees(0).is_empty());
        }
    }

    #[test]
    fn restore_preserves_the_draft_at_capacity() {
        let mut r = two();
        for _ in 0..MAX_STROKES {
            r.write(0, 10., 10.);
        }
        r.settle();
        assert_eq!(r.sees(1).len(), MAX_STROKES);
        r.0[0].pad.clear();
        r.settle();
        r.write(1, 20., 20.);
        r.settle();
        let p = &mut r.0[0].pad;
        assert!(!p.undo());
        assert!(p.can_undo());
        assert_eq!(p.strokes.len(), 1);
        assert!(Pad::load(&p.save(), "w0").is_some());
        r.0[1].pad.undo();
        r.settle();
        assert!(r.0[0].pad.undo());
        assert_eq!(r.sees(0).len(), MAX_STROKES);
    }

    #[test]
    fn restore_will_not_overflow_points() {
        let mut p = Pad::new("a", "w");
        for i in 0..MAX_TOTAL / MAX_POINTS {
            add(&mut p, long(&format!("a-{i}"), MAX_POINTS));
        }
        p.clear();
        add(&mut p, long("remote", 1));
        assert!(!p.undo());
        assert!(p.can_undo());
        assert_eq!(p.points(), 1);
    }

    #[test]
    fn restore_erase_before_snapshot_lands() {
        let mut r = two();
        r.write(0, 10., 10.);
        r.settle();
        r.0[0].pad.clear();
        r.settle();
        assert!(r.0[0].pad.undo());
        r.settle();
        r.down(0);
        r.down(1);
        r.up(1);
        r.up(0);
        while r.beat(0) || r.beat(1) {}
        while r.land() {}
        assert!(r.beat(1));
        assert_eq!(r.ops(1).last(), Some(&"snapshot"));
        r.0[0].pad.down(20., 20., 0, 400., Tool::Eraser);
        r.0[0].pad.up();
        assert!(r.0[0].pad.is_empty());
        assert!(r.land());
        r.settle();
        r.same();
        assert!(r.sees(0).is_empty());
    }

    #[test]
    fn reconnect_after_offline_undo() {
        for clear in [true, false] {
            let mut r = two();
            r.write(0, 10., 10.);
            r.settle();
            let before = r.0[0].pad.strokes[0].pts.clone();
            if clear {
                r.0[0].pad.clear();
            } else {
                r.0[0].pad.down(20., 20., 0, 400., Tool::Eraser);
                r.0[0].pad.up();
            }
            r.settle();
            assert!(r.0[1].pad.is_empty());
            r.down(0);
            assert!(r.0[0].pad.undo());
            assert_eq!(r.0[0].pad.strokes.len(), 1);
            assert_eq!(r.0[0].pad.strokes[0].pts, before);
            r.up(0);
            r.settle();
            r.same();
            assert_eq!(r.0[0].pad.strokes.len(), 1);
            assert_eq!(r.0[0].pad.strokes[0].pts, before);
            assert!(r.0[0].pad.undo());
            r.settle();
            r.same();
            assert!(r.sees(0).is_empty(), "原本那筆也能再退");
        }
    }

    #[test]
    fn reconnect_drops_the_restore_twice() {
        for offline in [true, false] {
            let mut r = two();
            r.write(0, 10., 10.);
            r.settle();
            r.0[0].pad.clear();
            r.settle();
            if offline {
                r.down(0);
            }
            assert!(r.0[0].pad.undo());
            let restored = r.sees(0);
            assert_eq!(restored.len(), 1);
            if offline {
                r.up(0);
            }
            for retry in 0..2 {
                if offline || retry > 0 {
                    // 先交換 hello，實際打包整板，送達前斷線。
                    while r.beat(0) || r.beat(1) {}
                    while r.land() {}
                    assert!(r.beat(0));
                    assert_eq!(r.ops(0).last(), Some(&"snapshot"));
                } else {
                    assert!(r.beat(0));
                    assert_eq!(r.ops(0).last(), Some(&"add"));
                }
                r.1.clear();
                r.down(0);
                r.up(0);
            }
            r.settle();
            r.same();
            assert_eq!(r.sees(0), restored);
            // 這時另一台又清掉了：不能把斷線時留的舊整板當成再按一次復原。
            r.down(0);
            r.0[1].pad.clear();
            r.up(0);
            r.settle();
            r.same();
            assert!(r.sees(0).is_empty());
        }
    }

    #[test]
    fn reconnect_both_restore_the_same_stroke() {
        let mut r = two();
        r.write(0, 10., 10.);
        r.settle();
        for o in &mut r.0 {
            o.pad.clear();
        }
        r.settle();
        r.down(0);
        for o in &mut r.0 {
            assert!(o.pad.undo());
        }
        r.up(0);
        r.settle();
        r.same();
        assert_eq!(r.sees(0).len(), 1);
    }

    #[test]
    fn reconnect_snapshot_during_a_stroke() {
        for y in [250., 10.] {
            let mut r = Room::new(2);
            r.write(0, 10., 10.);
            r.up(0);
            r.up(1);
            while r.beat(0) || r.beat(1) {}
            while r.land() {}
            assert!(r.beat(0));
            let pad = &mut r.0[1].pad;
            pad.down(100., y, 0, 400., Tool::Pen);
            assert!(pad.drag(110., y, 16, 400.));
            assert!(r.land());
            let pad = &mut r.0[1].pad;
            assert!(pad.drag(140., y, 32, 400.));
            pad.up();
            r.settle();
            r.same();
            let stroke = r.0[0]
                .pad
                .strokes
                .iter()
                .find(|s| s.id.starts_with("w1"))
                .unwrap();
            assert_eq!(stroke.pts.len(), 3);
            let top = stroke.pts[0].1;
            assert!(stroke.pts.iter().all(|p| p.1 == top), "筆尾一起移");
            assert_eq!(top > y / 400., y == 10.);
            assert!(r.0[1].pad.undo());
            r.settle();
            r.same();
            assert_eq!(r.sees(0).len(), 1);
        }
    }

    /// 兩台本來各寫各的：接起來上下排，不疊在一起
    #[test]
    fn two_boards_meet_one_under_the_other() {
        let mut r = Room::new(2);
        r.write(0, 10., 10.);
        r.write(1, 10., 10.);
        r.up(0);
        r.up(1);
        r.settle();
        r.same();
        let areas: Vec<_> = (r.0[0].pad.strokes.iter())
            .filter_map(Stroke::area)
            .collect();
        assert_eq!(areas.len(), 2);
        assert!((areas[0].y - areas[1].y).abs() > areas[0].h, "{areas:?}");
        // 合過了，再斷再連不會又搬
        let was = r.sees(0);
        r.down(0);
        r.up(0);
        r.settle();
        assert_eq!(r.sees(0), was);
    }

    #[test]
    fn long_writing_is_cut_to_fit() {
        let mut r = Room::new(2);
        for k in 0..3 {
            let pts = (0..MAX_POINTS).map(|i| (i as f64 / 4001.0, 1.0 / 3.0 + k as f64, i as u64));
            let id = format!("w0-{}", 90 + k);
            r.0[0].pad.strokes.push(Stroke {
                id,
                pts: pts.collect(),
            });
        }
        r.up(0);
        r.up(1);
        r.settle();
        r.same();
        assert!(r.ops(0).iter().filter(|o| **o == "snapshot").count() > 3);
    }

    #[test]
    fn what_comes_in_is_checked_again() {
        let mut r = two();
        let mut from = |strokes: Value| {
            let v = json!({"type": "board", "from": "z", "n": 1, "op": "add", "id": "natasha", "strokes": strokes});
            r.give(1, &v);
            r.0[1].link.again = 0;
            r.0[1].pad.strokes.len()
        };
        for bad in [
            json!([{"id": "z-1", "at": 0, "pts": [[1.5, 0.1, 0]]}]),
            json!([{"id": "z-1", "at": 0, "pts": [[0.5, 100.5, 0]]}]),
            json!([{"id": "z-1", "at": 0, "pts": [[0.5, -0.1, 0]]}]),
            json!([{"id": "z-1", "at": 0, "pts": [[0.5, 0.1, -1]]}]),
            json!([{"id": "z-1", "at": 0, "pts": []}]),
            json!([{"id": "z-1", "at": 3, "pts": [[0.5, 0.1, 0]]}]),
            json!([{"id": "z<1", "at": 0, "pts": [[0.5, 0.1, 0]]}]),
            json!([{"id": "z".repeat(65), "at": 0, "pts": [[0.5, 0.1, 0]]}]),
            json!([{"id": "z-1", "at": 0, "pts": vec![[0.5, 0.1, 0.0]; 1]}]),
            json!([{"id": "z-1", "at": 0, "pts": vec![json!([0.5, 0.1, 0]); MAX_POINTS + 1]}]),
            json!([{"id": "z-1", "at": usize::MAX, "pts": [[0.5, 0.1, 0]]}]),
        ] {
            assert_eq!(
                from(bad.clone()),
                0,
                "{}",
                &bad.to_string()[..60.min(bad.to_string().len())]
            );
        }
        assert_eq!(
            from(json!([{"id": "z-1", "at": 0, "pts": [[0.5, 0.1, 0]]}])),
            1
        );
        // 太多筆、太多點
        let many: Vec<_> = (0..MAX_STROKES + 5)
            .map(|i| json!({"id": format!("z-{i}"), "at": 0, "pts": [[0.5, 0.1, 0]]}))
            .collect();
        assert_eq!(from(many.into()), MAX_STROKES);
        r.0[1].pad.strokes.clear();
        for i in 0..60 {
            let pts = vec![json!([0.5, 0.1, 0]); MAX_POINTS];
            r.give(
                1,
                &json!({"type": "board", "from": "y", "n": i, "op": "add", "id": "natasha",
                "strokes": [{"id": format!("y-{i}"), "at": 0, "pts": pts}]}),
            );
        }
        assert_eq!(r.0[1].pad.points(), MAX_TOTAL);
    }

    /// 別塊板的、這台沒開過的不會放到別塊上
    #[test]
    fn another_board_is_left_alone() {
        let mut r = two();
        r.give(
            1,
            &json!({"type": "board", "from": "z", "n": 1, "op": "add", "id": "other",
            "strokes": [{"id": "z-1", "at": 0, "pts": [[0.5, 0.1, 0]]}]}),
        );
        assert!(r.0[1].pad.is_empty());
        r.write(1, 10., 10.);
        r.give(
            1,
            &json!({"type": "board", "from": "z", "n": 2, "op": "clear", "id": "other"}),
        );
        assert_eq!(r.0[1].pad.strokes.len(), 1);
    }

    /// 正在寫的那一筆被別台清掉：接著拖不會接到別筆上
    #[test]
    fn a_stroke_cleared_from_afar_stops() {
        let mut r = two();
        r.write(1, 100., 100.);
        r.settle();
        r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
        r.settle();
        let id = r.0[0].pad.strokes[1].id.clone();
        r.give(0, &json!({"type": "board", "from": "z", "n": 1, "op": "remove", "id": "natasha", "strokes": [id]}));
        let was = r.sees(0);
        r.0[0].pad.drag(200., 10., 16, 400.);
        r.0[0].pad.up();
        assert_eq!((r.sees(0), was.len()), (was, 1));
    }

    /// 合過的板子，對方重開、上面是新寫的：這台的不搬
    #[test]
    fn a_board_that_met_stays_put() {
        let mut r = two();
        r.write(1, 10., 10.);
        r.settle();
        r.down(0);
        (r.0[0].pad, r.0[0].link) = (Pad::new("y", "w9"), Link::default());
        r.write(0, 10., 10.);
        let was = r.sees(1);
        r.up(0);
        r.settle();
        r.same();
        assert!(r.sees(1).contains(&was[0]));
    }

    /// 連著的時候才打開這塊：別台早就寫的也拿得到；整塊少了前面幾則的不收
    #[test]
    fn a_board_opened_later_catches_up() {
        let mut link = Link::default();
        let mut pad = Pad::new("x", "a");
        link.take(r#"{"type":"peers","others":1}"#, &mut |_| {});
        assert!(link.beat(&mut |_| {}).unwrap().contains("hello"));
        assert_eq!(link.beat(&mut |_| {}), None);
        let asks = link.beat(&mut |f| f("math", &mut pad));
        assert!(asks.unwrap().contains("hello"));
        let part = |n: usize| {
            json!({"type": "board", "from": "z", "n": n, "op": "snapshot", "id": "math", "part": n,
                "parts": 3, "strokes": [{"id": "z-1", "at": n - 1, "pts": [[0.5, 0.1, 0]]}]})
            .to_string()
        };
        let mut take = |n| link.take(&part(n), &mut |f| f("math", &mut pad));
        assert!(!take(2), "沒頭的不收");
        assert!(!take(1) && !take(3), "少了中間那則，不算齊");
        assert!(!take(1) && !take(2) && take(3));
        assert_eq!(pad.strokes[0].pts.len(), 3);
    }

    /// 這台清掉的一筆，路上還有它的後半段：不會讓晚到的整塊把它放回來
    #[test]
    fn the_tail_of_a_wiped_stroke_does_not_revive_it() {
        let (mut link, mut pad) = (Link::default(), Pad::new("x", "a"));
        let mut n = 0;
        let mut take = |link: &mut Link, pad: &mut Pad, op: &str, at: usize| {
            n += 1;
            let t = json!({"type": "board", "from": "z", "n": n, "op": op, "id": "b", "part": 1, "parts": 1,
                "strokes": [{"id": "z-1", "at": at, "pts": [[0.5, 0.1, 0]]}]});
            link.take(&t.to_string(), &mut |f| f("b", &mut *pad))
        };
        link.take(r#"{"type":"peers","others":1}"#, &mut |f| f("b", &mut pad));
        assert!(take(&mut link, &mut pad, "add", 0));
        pad.clear();
        while link.beat(&mut |f| f("b", &mut pad)).is_some() {}
        take(&mut link, &mut pad, "add", 1);
        assert_eq!(
            link.beat(&mut |f| f("b", &mut pad)),
            None,
            "拿掉的那筆的後半段，不是漏了"
        );
        take(&mut link, &mut pad, "snapshot", 0);
        assert!(pad.strokes.is_empty());
    }

    /// 正在寫時別台的筆劃進來，手上這一筆照樣接著寫
    #[test]
    fn writing_on_both_at_once() {
        let mut r = two();
        r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
        r.write(1, 100., 100.);
        r.settle();
        r.0[0].pad.drag(50., 10., 16, 400.);
        r.0[0].pad.up();
        r.settle();
        r.same();
        let mine = |s: &&Stroke| s.id.starts_with("w0");
        assert_eq!(r.0[1].pad.strokes.iter().find(mine).unwrap().pts.len(), 2);
    }

    /// 後端說接不上：從頭送那一筆
    #[test]
    fn a_refused_piece_is_sent_from_the_start() {
        let mut r = two();
        r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
        r.settle();
        r.0[0].size = Size::default();
        r.0[0].pad.drag(50., 10., 16, 400.);
        // 被退的時候已經提筆了
        r.0[0].pad.up();
        r.settle();
        r.same();
        assert_eq!((r.0[1].pad.strokes[0].pts.len(), r.0[0].bad), (2, 1));
        // 一直說不收，也不會送個不停
        for _ in 0..20 {
            r.give(0, &json!({"type": "bad"}));
        }
        r.settle();
        let before = r.0[0].said.len();
        r.give(0, &json!({"type": "bad"}));
        r.settle();
        assert_eq!(r.0[0].said.len(), before);
    }

    fn long(id: &str, n: usize) -> Stroke {
        let at = |i: usize| ((i % 997) as f64 / 998.3, 1.0 / 3.0 + (i % 89) as f64 / 7.0);
        let pts = (0..n).map(|i| (at(i).0, at(i).1, i as u64 * 16));
        Stroke {
            id: id.into(),
            pts: pts.collect(),
        }
    }

    fn add(pad: &mut Pad, s: Stroke) {
        pad.strokes.push(s);
        pad.revision += 1;
    }

    /// 一塊太大：不送它，連線不斷，別塊照常；擦小了接著送，等著要整塊的也拿得到
    #[test]
    fn deferred_snapshot_forgets_departed_peer() {
        for disconnect in [false, true] {
            let mut r = Room::new(3);
            for k in 0..25 {
                add(&mut r.0[0].pad, long(&format!("w0-{k}"), MAX_POINTS));
            }
            r.up(0);
            r.up(1);
            r.settle();
            assert!(r.0[0].link.too_big("natasha"));
            if disconnect {
                r.down(0);
            }
            r.down(1);
            if disconnect {
                r.up(0);
            }
            r.up(2);
            r.settle();
            r.0[0].said.clear();
            r.0[0].pad.strokes.drain(..21);
            r.0[0].pad.revision += 1;
            r.settle();
            assert_eq!(r.0[2].pad.strokes.len(), 4);
            assert!(!r.0[0].said.iter().any(|v| v["to"] == "c1"));
        }
    }

    #[test]
    fn a_board_too_big_does_not_break_the_line() {
        let mut r = Room::new(2);
        for k in 0..25 {
            add(
                &mut r.0[0].pad,
                long(&format!("w0-{}", 100 + k), MAX_POINTS),
            );
        }
        r.up(0);
        r.up(1);
        r.settle();
        r.0[0].math.down(10., 10., 0, 400., Tool::Pen);
        r.0[0].math.up();
        r.settle();
        assert_eq!((r.0[0].shut, r.0[1].math.strokes.len()), (0, 1));
        assert!(r.0[0].link.too_big("natasha") && !r.0[0].link.too_big("math"));
        assert!(r.0[1].pad.is_empty());
        // 這時他在另一台寫的還是進得來
        r.write(1, 10., 10.);
        r.settle();
        assert_eq!(r.0[0].pad.strokes.len(), 26);
        r.0[0].pad.strokes.drain(..15);
        r.0[0].pad.revision += 1;
        r.settle();
        r.same();
        assert_eq!((r.0[0].shut, r.0[1].pad.strokes.len()), (0, 11));
        assert!(!r.0[0].link.too_big("natasha"));
    }

    /// 連著的時候一筆一筆寫到太大，也只停那一塊；後端照送過的算、比板子大，關了重連就好
    #[test]
    fn writing_until_it_is_too_big_stops_only_that_board() {
        let mut r = two();
        for k in 0..25 {
            add(
                &mut r.0[0].pad,
                long(&format!("w0-{}", 100 + k), MAX_POINTS),
            );
            r.settle();
        }
        assert_eq!(r.0[0].shut, 0);
        assert!(r.0[0].link.too_big("natasha"));
        // 太大的時候擦掉、退回來的，對方也跟得上
        r.0[0].pad.down(1., 1., 0, 400., Tool::Eraser);
        r.0[0].pad.up();
        r.0[0].pad.clear();
        r.0[0].pad.undo();
        r.settle();
        assert!(r.0[1].pad.is_empty(), "清掉有說，退回來的還是太大");
        r.0[0].pad.clear();
        r.settle();
        r.same();
        for k in 0..60 {
            add(
                &mut r.0[0].pad,
                long(&format!("w0-{}", 200 + k), MAX_POINTS),
            );
            r.settle();
            // 早就送到了，這台不會再說一次拿掉：後端就一直算著
            for _ in 0..=ON_THE_WAY {
                r.beat(0);
            }
            r.0[1].pad.clear();
            r.settle();
        }
        r.write(0, 10., 10.);
        r.settle();
        r.same();
        assert_eq!(r.0[1].pad.strokes.len(), 1);
        assert!((1..4).contains(&r.0[0].shut), "{}", r.0[0].shut);
    }

    /// 兩塊板，第三台連上來要整塊的時候正在寫：後端只記最後那塊，接著寫的不能少
    #[test]
    fn writing_while_two_boards_are_given_whole() {
        let mut r = Room::new(3);
        r.up(0);
        r.up(1);
        r.0[0].math.down(10., 10., 0, 400., Tool::Pen);
        r.0[0].math.up();
        r.settle();
        r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
        r.0[0].pad.drag(20., 10., 16, 400.);
        r.settle();
        r.up(2);
        while r.beat(2) {}
        while r.land() {}
        for k in 0..20 {
            r.0[0].pad.drag(30. + k as f64 * 5., 10., 32 + k * 16, 400.);
            r.beat(0);
        }
        assert!(r.ops(0).contains(&"snapshot"));
        r.0[0].pad.up();
        r.settle();
        r.same();
        let all: Vec<_> = r.0.iter().map(|o| o.pad.strokes[0].pts.len()).collect();
        assert_eq!((all, r.0[0].bad), (vec![22; 3], 0));
    }

    /// 正在寫的那一筆，後端不記得送到哪了：換了連線、別塊清掉、對方走了排著的沒送出去
    #[test]
    fn a_stroke_goes_on_when_the_line_forgot_it() {
        for how in 0..3 {
            let mut r = two();
            r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
            r.settle();
            match how {
                0 => {
                    r.down(0);
                    r.up(0);
                }
                1 => {
                    r.0[0]
                        .math
                        .set_marks(&json!([{"kind": "text", "x": 0.1, "y": 0.1, "text": "1"}]));
                    r.0[0].math.clear();
                    r.settle();
                }
                _ => {
                    let more = long("", MAX_POINTS - 2).pts;
                    r.0[0].pad.strokes[0].pts.extend(more);
                    r.0[0].pad.revision += 1;
                    r.beat(0);
                    r.down(1);
                    r.up(1);
                }
            }
            r.0[0].pad.drag(50., 10., 90_000, 400.);
            r.settle();
            r.same();
            assert_eq!(r.0[0].bad, 0, "第 {how} 種");
        }
    }

    /// 正常連上不用掉補要的次數；之後真的漏一則，補得回來
    #[test]
    fn a_whole_board_is_not_a_missed_message() {
        let mut r = Room::new(2);
        r.write(0, 10., 10.);
        r.write(1, 10., 100.);
        r.up(0);
        r.up(1);
        r.settle();
        r.same();
        assert_eq!((r.0[0].link.again, r.0[1].link.again), (0, 0));
        r.write(0, 10., 200.);
        while r.beat(0) {}
        r.1.clear();
        r.write(0, 10., 300.);
        r.settle();
        r.same();
        assert_eq!((r.0[1].pad.strokes.len(), r.0[1].link.again), (4, 1));
    }

    /// 同一個名字換成新的一塊：不是他擦掉，別台寫的拿回來
    #[test]
    fn a_new_board_under_the_same_name_is_not_a_wipe() {
        for between in [false, true] {
            let mut r = two();
            r.write(0, 10., 10.);
            r.settle();
            if between {
                r.down(0);
            }
            r.0[0].pad = Pad::new("z", "w7");
            if between {
                r.up(0);
            }
            r.settle();
            r.same();
            assert_eq!(r.0[0].pad.strokes.len(), 1, "斷線時換的 {between}");
        }
    }

    /// 兩台都擦了同一筆、都退回來：只有一筆
    #[test]
    fn both_undo_the_same_erasing() {
        let mut r = two();
        r.write(0, 10., 10.);
        r.settle();
        for o in &mut r.0 {
            o.pad.down(20., 20., 0, 400., Tool::Eraser);
            o.pad.up();
        }
        r.settle();
        r.0[0].pad.undo();
        r.settle();
        assert_eq!(r.0[1].pad.strokes.len(), 1);
        r.0[1].pad.undo();
        r.settle();
        r.same();
        assert_eq!(r.0[1].pad.strokes.len(), 1);
    }

    /// 跳號就再要整塊，但不會要個不停
    #[test]
    fn a_missed_message_asks_again_a_few_times() {
        let mut r = two();
        let before = r.ops(1).iter().filter(|o| **o == "hello").count();
        for n in 1..20 {
            r.give(
                1,
                &json!({"type": "board", "from": "z", "n": n * 5, "op": "clear", "id": "natasha"}),
            );
        }
        r.settle();
        let asked = r.ops(1).iter().filter(|o| **o == "hello").count() - before;
        assert_eq!(asked, usize::from(ASK_AGAIN));
    }

    #[test]
    fn nothing_written_is_printed() {
        let mut r = two();
        r.write(0, 10., 10.);
        r.settle();
        assert_eq!(format!("{:?}", r.0[1].link), "Link(2 boards, 1 others)");
    }

    /// 隨便寫、擦、退、清、斷線：都連上、送完後每一台一樣
    #[test]
    fn everyone_ends_up_the_same() {
        for seed in 1..600u64 {
            let mut z = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut dice = |n: u64| {
                z ^= z << 13;
                z ^= z >> 7;
                z ^= z << 17;
                (z >> 20) % n
            };
            let mut r = Room::new(2 + (seed % 2) as usize);
            let all = r.0.len();
            for i in 0..all {
                r.up(i);
            }
            r.settle();
            for _ in 0..60 {
                let i = dice(all as u64) as usize;
                let (x, y) = (dice(380) as f64, dice(500) as f64);
                // 一半的時候寫在另一塊
                let math = dice(2) == 0;
                let flip = |r: &mut Room| {
                    if math {
                        let o = &mut r.0[i];
                        std::mem::swap(&mut o.pad, &mut o.math);
                    }
                };
                flip(&mut r);
                let op = dice(16);
                match op {
                    0..=4 => r.write(i, x, y),
                    5 => r.0[i].pad.down(x, y, 0, 400., Tool::Pen),
                    6 => {
                        r.0[i].pad.drag(x, y, 0, 400.);
                    }
                    7 => r.0[i].pad.down(x, y, 0, 400., Tool::Eraser),
                    8 => {
                        r.0[i].pad.undo();
                    }
                    9 if dice(3) == 0 => r.0[i].pad.clear(),
                    11 => r.0[i].pad.cancel(),
                    _ => {}
                }
                flip(&mut r);
                match op {
                    10 if r.0[i].on => r.down(i),
                    10 => r.up(i),
                    12 => {
                        r.land();
                    }
                    13.. => {
                        r.beat(i);
                    }
                    _ => {}
                }
            }
            for i in 0..all {
                r.0[i].pad.up();
                r.0[i].math.up();
                if !r.0[i].on {
                    r.up(i);
                }
            }
            r.settle();
            for i in 0..all {
                assert_eq!(r.sees(i), r.sees(0), "seed {seed} 第 {i} 台");
                assert_eq!((r.0[i].bad, r.0[i].shut), (0, 0), "seed {seed} 第 {i} 台");
            }
        }
    }

    #[test]
    fn late_undo_by_original_writer() {
        let mut r = two();
        r.write(0, 10., 10.);
        r.settle();
        for o in &mut r.0 {
            o.pad.clear();
        }
        r.settle();
        assert!(r.0[1].pad.undo());
        r.settle();
        assert!(r.0[0].pad.undo());
        r.settle();
        r.same();
        assert_eq!(r.sees(0).len(), 1);
        assert!(r.0[0].pad.undo());
        r.settle();
        assert_eq!((r.sees(0).len(), r.sees(1).len()), (0, 0));
    }

    #[test]
    fn restore_partial_stroke() {
        let mut r = two();
        r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
        r.settle();
        assert_eq!(r.0[1].pad.strokes[0].pts.len(), 1);
        r.down(0);
        let a = &mut r.0[0].pad;
        a.drag(20., 20., 16, 400.);
        a.drag(30., 20., 32, 400.);
        a.up();
        r.0[1].pad.clear();
        assert!(r.0[1].pad.undo());
        r.up(0);
        r.settle();
        let lens: Vec<_> = r.0.iter().map(|o| o.pad.strokes[0].pts.len()).collect();
        assert_eq!(lens, vec![3, 3]);
        r.same();
    }

    #[test]
    fn restore_partial_stroke_a_second_time() {
        let mut r = two();
        r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
        r.settle();
        assert_eq!(r.0[1].pad.strokes[0].pts.len(), 1);
        r.down(0);
        r.0[1].pad.clear();
        assert!(r.0[1].pad.undo());
        r.up(0);
        r.settle();
        r.down(0);
        let a = &mut r.0[0].pad;
        a.drag(20., 20., 16, 400.);
        a.drag(30., 20., 32, 400.);
        a.up();
        assert_eq!(a.strokes[0].pts.len(), 3);
        r.0[1].pad.clear();
        assert!(r.0[1].pad.undo());
        r.up(0);
        r.settle();
        let lens: Vec<_> = r.0.iter().map(|o| o.pad.strokes[0].pts.len()).collect();
        assert_eq!(lens, vec![3, 3]);
        r.same();
    }

    #[test]
    fn restore_after_peer_reclears() {
        let mut r = two();
        r.write(0, 10., 10.);
        r.settle();
        for o in &mut r.0 {
            o.pad.clear();
        }
        r.settle();
        assert!(r.0[1].pad.undo());
        r.settle();
        r.0[1].pad.clear();
        r.settle();
        assert!(r.0[0].pad.undo());
        r.settle();
        assert_eq!((r.sees(0).len(), r.sees(1).len()), (1, 1));
        r.down(0);
        r.up(0);
        r.settle();
        assert_eq!((r.sees(0).len(), r.sees(1).len()), (1, 1));
    }

    #[test]
    fn erase_before_add_lands() {
        let mut r = two();
        r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
        r.settle();
        r.0[0].math.down(55., 55., 0, 400., Tool::Pen);
        r.0[0].math.up();
        r.settle();
        r.0[0].pad.drag(50., 10., 16, 400.);
        r.0[0].pad.up();
        assert!(r.beat(0));
        let v = r.0[0].said.last().unwrap();
        assert_eq!(v["op"], "add");
        assert_eq!(v["strokes"][0]["at"], 0);
        r.0[1].pad.down(10., 10., 0, 400., Tool::Eraser);
        r.0[1].pad.up();
        assert!(r.0[1].pad.is_empty());
        assert!(r.land());
        r.settle();
        assert_eq!(
            (r.0[0].math.strokes.len(), r.0[1].math.strokes.len()),
            (1, 1)
        );
        assert_eq!((r.0[0].pad.strokes.len(), r.0[1].pad.strokes.len()), (0, 0));
    }

    #[test]
    fn replace_pad_before_first_beat() {
        let mut r = two();
        r.write(0, 10., 10.);
        r.settle();
        r.0[0].pad = Pad::new("z", "w7");
        r.write(1, 90., 90.);
        assert!(r.beat(1));
        assert!(r.land());
        r.settle();
        assert_eq!((r.sees(0).len(), r.sees(1).len()), (2, 2));
        r.same();
    }

    #[test]
    fn restore_full_after_shorter_peer() {
        let mut r = two();
        r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
        r.settle();
        assert_eq!(r.0[1].pad.strokes[0].pts.len(), 1);
        r.down(0);
        let a = &mut r.0[0].pad;
        a.drag(20., 20., 16, 400.);
        a.drag(30., 20., 32, 400.);
        a.up();
        assert_eq!(a.strokes[0].pts.len(), 3);
        a.clear();
        r.0[1].pad.clear();
        assert!(r.0[1].pad.undo());
        r.up(0);
        r.settle();
        assert!(r.0[0].pad.undo());
        r.settle();
        let lens: Vec<_> = r.0.iter().map(|o| o.pad.strokes[0].pts.len()).collect();
        assert_eq!(lens, vec![3, 3]);
        r.same();
    }

    #[test]
    fn three_rejoin_after_peer_reclears() {
        let mut r = Room::new(3);
        for i in 0..3 {
            r.up(i);
        }
        r.settle();
        r.write(0, 10., 10.);
        r.settle();
        r.down(0);
        r.0[0].pad.clear();
        r.0[1].pad.clear();
        r.settle();
        assert!(r.0[1].pad.undo());
        r.settle();
        r.0[1].pad.clear();
        r.settle();
        r.up(0);
        r.settle();
        r.same();
        assert!(r.0[0].pad.undo());
        r.settle();
        assert_eq!(
            (r.sees(0).len(), r.sees(1).len(), r.sees(2).len()),
            (1, 1, 1)
        );
    }

    #[test]
    fn restoring_a_tail_checks_capacity_before_extending() {
        let mut p = Pad::new("a", "w");
        add(&mut p, long("a-0", 3));
        p.clear();
        add(&mut p, long("r0000000000000001_a-0", 1));
        for i in 0..MAX_TOTAL / MAX_POINTS {
            add(
                &mut p,
                long(&format!("b-{i}"), MAX_POINTS - usize::from(i == 0)),
            );
        }
        assert_eq!(p.points(), MAX_TOTAL);
        assert!(!p.undo());
        assert_eq!(p.strokes[0].pts.len(), 1);
        p.strokes.pop();
        assert!(p.undo());
        assert_eq!(p.strokes[0].pts.len(), 3);
    }

    #[test]
    fn restore_long_snapshot_arrives_first() {
        let mut r = two();
        r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
        r.settle();
        r.down(0);
        let a = &mut r.0[0].pad;
        a.drag(20., 20., 16, 400.);
        a.drag(30., 20., 32, 400.);
        a.up();
        r.0[1].pad.clear();
        assert!(r.0[1].pad.undo());
        r.up(0);
        while r.beat(0) || r.beat(1) {}
        while r.land() {}
        assert!(r.beat(0));
        assert_eq!(r.ops(0).last(), Some(&"snapshot"));
        assert!(r.land());
        r.settle();
        r.same();
        assert_eq!(r.0[0].pad.strokes[0].pts.len(), 3);
    }

    #[test]
    fn capacity_after_making_room() {
        let mut r = Room::new(2);
        for _ in 0..1001 {
            r.write(0, 10., 10.);
            r.write(1, 90., 90.);
        }
        r.up(0);
        r.up(1);
        r.settle();
        for _ in 0..3 {
            assert!(r.0[0].pad.undo());
        }
        r.settle();
        assert_eq!((r.sees(0).len(), r.sees(1).len()), (1999, 1999));
        r.same();
    }

    #[test]
    fn restore_erase_during_peer_write() {
        let mut r = two();
        r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
        r.settle();
        r.0[0].pad.drag(90., 90., 16, 400.);
        r.0[0].pad.up();
        r.0[1].pad.down(10., 10., 0, 400., Tool::Eraser);
        r.0[1].pad.up();
        assert!(r.0[1].pad.undo());
        r.settle();
        r.same();
        assert_eq!(r.0[0].pad.strokes[0].pts.len(), 2);
    }

    #[test]
    fn three_first_merge() {
        let mut r = Room::new(3);
        for i in 0..3 {
            r.write(i, 10., 10.);
            r.up(i);
        }
        r.settle();
        r.same();
        assert_eq!(r.sees(0).len(), 3);
        let mut y: Vec<_> = r.0[0]
            .pad
            .strokes
            .iter()
            .map(|s| (s.pts[0].1 * 100.).round() as i64)
            .collect();
        y.sort();
        y.dedup();
        assert_eq!(y.len(), 3);
    }

    #[test]
    fn point_capacity_retries_only_after_space_returns() {
        let mut r = two();
        let o = &mut r.0[0];
        for i in 0..MAX_TOTAL / MAX_POINTS {
            add(&mut o.pad, long(&format!("a-{i}"), MAX_POINTS));
        }
        r.settle();
        r.write(1, 10., 10.);
        r.settle();
        assert_eq!(r.0[0].pad.points(), MAX_TOTAL);
        let asks = |r: &Room| r.ops(0).into_iter().filter(|op| *op == "hello").count();
        let before = asks(&r);
        r.settle();
        assert_eq!(asks(&r), before);
        let p = &mut r.0[0].pad;
        p.strokes.pop();
        p.revision += 1;
        r.settle();
        assert_eq!(asks(&r), before + 1);
        assert_eq!(r.0[0].pad.points(), MAX_TOTAL - MAX_POINTS + 3);
    }

    #[test]
    fn clear_undo_before_new_stroke() {
        let mut r = two();
        r.write(0, 10., 10.);
        r.settle();
        r.0[1].pad.clear();
        assert!(r.0[1].pad.undo());
        r.0[0].pad.down(90., 90., 0, 400., Tool::Pen);
        assert!(r.beat(0));
        assert!(r.land());
        r.settle();
        assert!(r.0[0].pad.drag(100., 100., 16, 400.));
        r.0[0].pad.up();
        r.settle();
        let sizes = |r: &Room| r.0.iter().map(|o| o.pad.points()).collect::<Vec<_>>();
        let online = sizes(&r);
        r.down(0);
        r.up(0);
        r.settle();
        assert_eq!((online, sizes(&r)), (vec![5, 5], vec![5, 5]));
        r.same();
    }

    #[test]
    fn heavy_clear_restore() {
        let mut r = two();
        r.0[0].pad.down(10., 10., 0, 400., Tool::Pen);
        r.settle();
        for k in 0..25 {
            add(
                &mut r.0[1].pad,
                long(&format!("w1-{}", 100 + k), MAX_POINTS),
            );
        }
        r.settle();
        assert!(r.0[1].link.too_big("natasha"));
        assert!(r.0[0].pad.drag(20., 20., 16, 400.));
        r.0[0].pad.up();
        r.0[1].pad.clear();
        assert!(r.0[1].pad.undo());
        assert!(r.beat(1));
        assert!(r.land());
        r.settle();
        r.0[1].pad.down(1., 133., 80, 400., Tool::Eraser);
        r.0[1].pad.up();
        assert_eq!(r.0[1].pad.strokes.len(), 1);
        r.settle();
        assert_eq!((r.0[0].pad.points(), r.0[1].pad.points()), (2, 2));
        r.same();
    }

    #[test]
    fn move_undo() {
        let mut r = Room::new(2);
        for i in 0..2 {
            r.write(i, 10., 10.);
            r.up(i);
        }
        r.settle();
        r.same();
        assert!(r.0[1].pad.undo());
        r.settle();
        assert_eq!((r.sees(0).len(), r.sees(1).len()), (1, 1));
        r.same();
    }

    #[test]
    fn size_restore() {
        let mut r = two();
        for _ in 0..1001 {
            r.write(0, 10., 10.);
        }
        r.settle();
        r.0[0].pad.clear();
        assert!(r.0[0].pad.undo());
        r.settle();
        assert_eq!((r.sees(0).len(), r.sees(1).len()), (1001, 1001));
        assert!(r.sees(0) == r.sees(1));
        assert_eq!(r.0[0].shut, 0);
    }

    #[test]
    fn review_size_restore_concurrent_local() {
        let mut r = two();
        for _ in 0..1001 {
            r.write(0, 10., 10.);
        }
        r.settle();
        r.0[0].pad.clear();
        assert!(r.0[0].pad.undo());
        r.write(1, 90., 90.);
        assert!(r.beat(0));
        assert!(r.land());
        r.settle();
        r.same();
        let online = (r.sees(0).len(), r.sees(1).len());
        r.down(0);
        r.up(0);
        r.settle();
        assert_eq!(
            (online, r.sees(0).len(), r.sees(1).len()),
            ((1002, 1002), 1002, 1002)
        );
    }
    #[test]
    fn review_size_restore_concurrent_arrived() {
        let mut r = two();
        for _ in 0..1001 {
            r.write(0, 10., 10.);
        }
        r.settle();
        r.0[0].pad.clear();
        assert!(r.0[0].pad.undo());
        r.write(1, 90., 90.);
        assert!(r.beat(1));
        assert!(r.land());
        r.settle();
        assert_eq!((r.sees(0).len(), r.sees(1).len()), (1002, 1002));
        r.same();
        assert_eq!(r.0[0].shut, 0);
    }
    #[test]
    fn review_move_with_eraser_down() {
        let mut r = Room::new(2);
        r.write(0, 10., 10.);
        r.write(1, 10., 10.);
        r.write(1, 10., 100.);
        r.0[1].pad.down(10., 100., 6000, 400., Tool::Eraser);
        r.up(0);
        r.up(1);
        r.settle();
        r.0[1].pad.up();
        assert!(r.0[1].pad.undo());
        r.settle();
        r.same();
        let mut ys: Vec<_> = r.0[1]
            .pad
            .strokes
            .iter()
            .map(|s| (s.pts[0].1 * 400.).round() as i64)
            .collect();
        ys.sort();
        assert_eq!(ys, vec![10, 35, 125]);
    }

    #[test]
    fn review_big_bytes() {
        let mut r = two();
        for k in 0..12 {
            add(
                &mut r.0[0].pad,
                long(&format!("w0-{}", 100 + k), MAX_POINTS),
            );
        }
        r.settle();
        assert_eq!((r.0[0].shut, r.0[1].pad.strokes.len()), (0, 12));
        let bytes = r.0[0].size.1.values().map(|v| v.1).sum::<usize>();
        r.0[0].pad.clear();
        assert!(r.0[0].pad.undo());
        r.settle();
        assert_eq!(
            (r.0[0].shut, r.0[1].pad.strokes.len()),
            (0, 12),
            "first {bytes}"
        );
    }

    #[test]
    fn review_lost_snapshot() {
        let mut counts = vec![];
        for first in [true, false] {
            let mut r = two();
            for _ in 0..1001 {
                r.write(0, 10., 10.);
            }
            r.settle();
            r.0[0].pad.clear();
            assert!(r.0[0].pad.undo());
            while r.beat(0) {}
            let len = r.1.len();
            r.1.retain(|(_, v)| {
                !(v["op"] == "snapshot"
                    && if first {
                        v["part"] == 1
                    } else {
                        v["part"] == v["parts"]
                    })
            });
            assert_eq!(len - r.1.len(), 1);
            r.settle();
            r.write(1, 60., 60.);
            r.settle();
            counts.push((r.sees(0).len(), r.sees(1).len()));
        }
        assert_eq!(counts, vec![(1002, 1002), (1002, 1002)]);
    }

    #[test]
    fn review_move_edge() {
        let mut r = Room::new(2);
        r.write(0, 10., 10.);
        r.write(1, 10., 10.);
        r.write(1, 10., 39990.);
        r.0[1].pad.down(10., 39990., 6000, 400., Tool::Eraser);
        r.up(0);
        r.up(1);
        r.settle();
        r.0[1].pad.up();
        assert!(r.0[1].pad.undo());
        r.settle();
        r.same();
        let s = r.0[1]
            .pad
            .strokes
            .iter()
            .max_by_key(|s| (s.pts[0].1 * 400.).round() as i64)
            .unwrap();
        let ys: Vec<_> = s.pts.iter().map(|p| (p.1 * 400.).round() as i64).collect();
        assert_eq!(ys[1] - ys[0], 9, "{ys:?}");
    }
    #[test]
    fn review_snapshot_kept_middle_only() {
        let mut r = two();
        for _ in 0..1550 {
            r.write(0, 10., 10.);
        }
        r.settle();
        r.0[0].pad.clear();
        assert!(r.0[0].pad.undo());
        while r.beat(0) {}
        let count = r.1.len();
        let retries = r.0[1].link.again;
        r.1.retain(|(_, v)| {
            !(v["op"] == "snapshot" && (v["part"] == 1 || v["part"] == v["parts"]))
        });
        assert_eq!(count - r.1.len(), 2);
        assert!(r.1.iter().any(|(_, v)| v["op"] == "snapshot"));
        r.settle();
        assert_eq!(r.0[1].link.again, retries + 1);
        r.write(1, 65., 65.);
        r.settle();
        assert_eq!([r.sees(0).len(), r.sees(1).len()], [1551, 1551]);
    }
    #[test]
    fn repeated_snapshot_loss() {
        for drop_end in [false, true] {
            let mut r = two();
            r.down(1);
            for _ in 0..1550 {
                r.write(0, 10., 10.);
            }
            r.up(1);
            let mut lost = 0;
            let mut ends = 0;
            for _ in 0..3000 {
                let sent = r.beat(0) | r.beat(1);
                r.1.retain(|(j, v)| {
                    if *j == 1 && v["op"] == "snapshot" {
                        if v["part"] == v["parts"] {
                            ends += 1;
                            if drop_end && ends <= 2 {
                                return false;
                            }
                        }
                        if lost < 2 && v["part"] == 1 {
                            assert!(v["parts"].as_u64().unwrap() > 2);
                            lost += 1;
                            return false;
                        }
                    }
                    true
                });
                if !r.land() && !sent {
                    break;
                }
            }
            assert_eq!(lost, 2);
            assert!(ends >= 2);
            r.write(0, 65., 65.);
            r.settle();
            assert_eq!(
                [r.sees(0).len(), r.sees(1).len()],
                [1551, 1551],
                "ends={ends} again={}",
                r.0[1].link.again
            );
            r.same();
        }
    }
    #[test]
    fn changing_boards_ends_the_batch() {
        for once in [true, false] {
            let mut r = two();
            r.down(1);
            for _ in 0..1550 {
                r.write(0, 10., 10.);
            }
            r.0[0].math.down(12., 12., 0, 400., Tool::Pen);
            r.0[0].math.up();
            r.up(1);
            let mut batch = 0;
            let mut trace = Vec::new();
            for _ in 0..3000 {
                let sent = r.beat(0) | r.beat(1);
                r.1.retain(|(j, v)| {
                    if *j == 1 && v["op"] == "snapshot" {
                        if v["id"] == "natasha" {
                            if v["part"] == 1 {
                                assert!(v["parts"].as_u64().unwrap() > 2);
                                batch += 1;
                            }
                            if once && batch == 1 && v["part"] == v["parts"] {
                                return false;
                            }
                            if !once && batch == 1 && v["part"] != 2 {
                                return false;
                            }
                            if !once && batch == 2 && v["part"] != v["parts"] {
                                return false;
                            }
                        }
                        trace.push(format!("{} {}/{}", v["id"], v["part"], v["parts"]));
                    }
                    true
                });
                if !r.land() && !sent {
                    break;
                }
            }
            r.write(usize::from(once), 65., 65.);
            r.settle();
            assert_eq!(r.0[1].math.strokes.len(), 1);
            assert_eq!(
                [r.0[0].pad.strokes.len(), r.0[1].pad.strokes.len()],
                [1551, 1551],
                "{trace:?} again={}",
                r.0[1].link.again
            );
            r.same();
        }
    }
}
