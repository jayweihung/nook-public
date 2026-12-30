//! 自己撥開關再跑（#1147）：板子上的開關照「第幾拍、第幾個輸入、撥成多少」記下來，送出去真的跑一次，回來換成新的波形。
//! 後端給的範例帶 `play` 才有；測試台由後端照寫死的樣板產生，這邊只送整數。電腦、手機同一份：
//! 撥（[`Play::flip`]）、要送什麼或讀什麼（[`Play::ask`]）、回來了（[`Play::got`]）、畫面上寫什麼（[`Play::view`]）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;

use crate::api::{check, lenient, ApiError, Client, Result};
use crate::board::Slot;
use crate::eda::{error_text, Run, Worker};
use crate::wave::{sig_at, Module};

pub const FLOW: &str = "play";
/// 後端的上限（eda_play.py）：最多撥幾次、最晚第幾拍；最後一次撥完再多跑 [`TAIL`] 拍
const MAX_POKES: usize = 64;
const MAX_BEAT: u32 = 255;
const TAIL: u32 = 8;
/// 送出去之後隔多久看一次；看了 [`QUICK`] 次還沒好就放慢
const LOOK_MS: (u64, u64) = (1000, 4000);
const QUICK: u32 = 20;
static TURN: AtomicU64 = AtomicU64::new(1);

/// 範例的 `play`：一拍幾個時間單位、有哪些輸入
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Spec {
    pub step: u64,
    #[serde(deserialize_with = "lenient")]
    pub inputs: Vec<Input>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Input {
    /// 完整路徑（`Top.en`），跟波形、板子的一樣
    pub sig: String,
    pub name: String,
    pub width: u32,
    pub init: u32,
}

impl Spec {
    /// 讀得懂才給撥
    pub fn ok(&self) -> bool {
        self.step > 0
            && !self.inputs.is_empty()
            && (self.inputs.iter()).all(|i| (1..=16).contains(&i.width) && i.init >> i.width == 0)
    }
}

/// 第幾拍、第幾個輸入、撥成多少
pub type Poke = [u32; 3];

#[derive(Clone, Debug)]
struct Live {
    /// 還沒送到是 None
    id: Option<String>,
    /// 送出去的
    pokes: Vec<Poke>,
    status: String,
    worker: Worker,
    looks: u32,
}

/// 要做的一步（連網，交給 [`Client::eda_play`]）
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    turn: u64,
    what: What,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    Send(String, Vec<Poke>),
    Look(String),
}

#[derive(Debug)]
pub enum Got {
    /// 送到了、還在排隊或在跑
    Run(Box<Run>),
    /// 跑完了，波形下載在這
    Wave(PathBuf),
    /// 沒跑成：為什麼
    Broken(String),
}

/// 畫面上寫的一句是哪種
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Calm,
    /// 改了還沒跑
    Stale,
    Busy,
    Bad,
}

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub tone: Tone,
    pub say: String,
    /// 撥過的，照拍數排；字是「第 3 拍 en 撥成 1」
    pub pokes: Vec<String>,
    /// 在送、在跑：「跑一次」換成「不等了」
    pub busy: bool,
    pub can_more: bool,
}

/// 一個範例撥到哪
#[derive(Clone, Debug)]
pub struct Play {
    pub ex: String,
    spec: Spec,
    pokes: Vec<Poke>,
    /// 看到第幾拍（「多跑幾拍」）；0 是撥完就好
    until: u32,
    /// 現在這個波形是照哪些撥法跑的、檔在哪
    shown: Option<(Vec<Poke>, PathBuf)>,
    live: Option<Live>,
    bad: Option<String>,
    /// 停掉、重送就換一個號碼（整個 App 不重複，換了範例也對不上）：晚回來的丟掉
    turn: u64,
    asking: bool,
}

impl Play {
    pub fn new(ex: &str, spec: Spec) -> Play {
        Play {
            ex: ex.into(),
            spec,
            pokes: vec![],
            until: 0,
            shown: None,
            live: None,
            bad: None,
            turn: 0,
            asking: false,
        }
    }

    /// 跑出來的波形；還沒跑過是 None
    pub fn wave(&self) -> Option<&Path> {
        self.shown.as_ref().map(|s| s.1.as_path())
    }

    /// 時間 `t` 是第幾拍
    pub fn beat(&self, t: u64) -> u32 {
        u32::try_from(t / self.spec.step).unwrap_or(u32::MAX)
    }

    /// 上一拍、下一拍的時間；到頭了是 None
    pub fn turn_beat(&self, t: u64, fwd: bool, end: u64) -> Option<u64> {
        let n = t / self.spec.step;
        let to = match fwd {
            true => (n + 1) * self.spec.step,
            false if !t.is_multiple_of(self.spec.step) => n * self.spec.step,
            false => n.checked_sub(1)? * self.spec.step,
        };
        (to <= end).then_some(to)
    }

    /// 第 `i` 個輸入在第 `beat` 拍是多少
    fn value(&self, i: usize, beat: u32) -> u32 {
        (self.pokes.iter().rev())
            .find(|p| p[1] as usize == i && p[0] <= beat)
            .map_or(self.spec.inputs[i].init, |p| p[2])
    }

    /// 這個零件是第幾個輸入；不是輸入（燈）是 None
    pub fn input(&self, tree: &[Module], s: &Slot) -> Option<usize> {
        let [id] = s.sigs[..] else { return None };
        (self.spec.inputs.iter()).position(|i| sig_at(tree, &i.sig) == Some(id))
    }

    /// 第 `i` 個輸入在 `t` 那一刻的位元（高位在前），畫開關用
    pub fn bits(&self, i: usize, t: u64) -> String {
        let w = self.spec.inputs[i].width as usize;
        format!("{:0w$b}", self.value(i, self.beat(t)))
    }

    /// 在 `t` 那一拍把第 `i` 個輸入的第 `bit` 位（0＝最低位）撥過去；撥回原樣就當沒撥過。後面拍數撥過的不動
    pub fn flip(&mut self, i: usize, bit: u32, t: u64) {
        let Some(w) = self.spec.inputs.get(i).map(|x| x.width) else {
            return;
        };
        let beat = self.beat(t);
        if beat > MAX_BEAT {
            self.bad = Some(format!("最晚撥到第 {MAX_BEAT} 拍，往前一點再撥"));
            return;
        }
        let v = self.value(i, beat) ^ (1 << bit.min(w - 1));
        let mut new = self.pokes.clone();
        new.retain(|p| (p[0], p[1]) != (beat, i as u32));
        std::mem::swap(&mut self.pokes, &mut new);
        if self.value(i, beat) != v {
            let at = self
                .pokes
                .partition_point(|p| (p[0], p[1]) < (beat, i as u32));
            self.pokes.insert(at, [beat, i as u32, v]);
        }
        self.bad = None;
        if self.wire().len() > MAX_POKES {
            self.pokes = new;
            self.bad = Some(format!("最多撥 {MAX_POKES} 次，先拿掉幾次再撥"));
        }
    }

    /// 拿掉第 `k` 次
    pub fn remove(&mut self, k: usize) {
        if k < self.pokes.len() {
            self.pokes.remove(k);
            self.bad = None;
        }
    }

    /// 撥過開關（只在記憶體裡），或正在跑
    pub fn half(&self) -> bool {
        !self.pokes.is_empty() || self.live.is_some()
    }

    pub fn clear(&mut self) {
        self.pokes.clear();
        (self.until, self.bad) = (0, None);
    }

    /// 送出去的：撥過的；要看得比最後一次撥還久，就在那一拍補一次「撥成原本的值」
    fn wire(&self) -> Vec<Poke> {
        let mut v = self.pokes.clone();
        if v.last().map_or(0, |p| p[0]) < self.until {
            v.push([self.until, 0, self.value(0, self.until)]);
        }
        v
    }

    fn last(&self) -> u32 {
        self.wire().last().map_or(0, |p| p[0])
    }

    /// 再往後多跑幾拍：回要不要送
    pub fn more(&mut self) -> bool {
        let to = (self.last() + TAIL).min(MAX_BEAT);
        if self.live.is_some() || to == self.last() {
            return false;
        }
        let was = std::mem::replace(&mut self.until, to);
        if self.wire().len() > MAX_POKES {
            self.until = was;
            self.bad = Some(format!("撥滿 {MAX_POKES} 次了，先拿掉一次才能多跑幾拍"));
            return false;
        }
        self.run()
    }

    /// 改過、還沒照這樣跑
    fn stale(&self) -> bool {
        self.shown.as_ref().is_none_or(|s| s.0 != self.wire())
    }

    /// 跑一次；在跑就不重送
    pub fn run(&mut self) -> bool {
        if self.live.is_some() {
            return false;
        }
        self.bad = None;
        self.turn = TURN.fetch_add(1, Ordering::Relaxed);
        self.asking = false;
        self.live = Some(Live {
            id: None,
            pokes: self.wire(),
            status: String::new(),
            worker: Worker::default(),
            looks: 0,
        });
        true
    }

    /// 不等了；回要取消哪一筆（還沒送到的是 None）
    pub fn stop(&mut self) -> Option<String> {
        self.turn = TURN.fetch_add(1, Ordering::Relaxed);
        self.live.take()?.id
    }

    /// 下一步要做什麼、先等多久（毫秒）；沒有在跑、上一步還沒回來是 None
    pub fn ask(&mut self) -> Option<(Want, u64)> {
        let l = self.live.as_ref().filter(|_| !self.asking)?;
        self.asking = true;
        let (what, ms) = match &l.id {
            None => (What::Send(self.ex.clone(), l.pokes.clone()), 0),
            Some(id) => {
                let ms = if l.looks < QUICK {
                    LOOK_MS.0
                } else {
                    LOOK_MS.1
                };
                (What::Look(id.clone()), ms)
            }
        };
        Some((
            Want {
                turn: self.turn,
                what,
            },
            ms,
        ))
    }

    /// 一步回來了；跑完是 true（[`Self::wave`] 換成新的）
    pub fn got(&mut self, want: &Want, got: Result<Got>) -> bool {
        if want.turn != self.turn {
            return false;
        }
        self.asking = false;
        let Some(l) = &mut self.live else {
            return false;
        };
        l.looks += 1;
        self.bad = None;
        match got {
            Ok(Got::Run(r)) => {
                l.id = Some(r.id);
                l.status = r.status;
                if let Some(w) = r.worker {
                    l.worker = w;
                }
            }
            Ok(Got::Wave(p)) => {
                self.shown = Some((std::mem::take(&mut l.pokes), p));
                self.live = None;
                return true;
            }
            Ok(Got::Broken(why)) => {
                self.live = None;
                self.bad = Some(why);
            }
            Err(e) if l.id.is_none() => {
                self.live = None;
                self.bad = Some(match e {
                    ApiError::Http(429) => "剛剛送太多次了，等一下再跑".into(),
                    e => format!("沒送成：{}", error_text(&e)),
                });
            }
            Err(e) => {
                l.looks = QUICK;
                self.bad = Some(format!("讀不到進度（{}），過幾秒自己再試", error_text(&e)));
            }
        }
        false
    }

    /// 給 Natasha 看的：在自己撥、撥了哪幾次、跑了沒有
    pub fn tell(&self) -> Vec<String> {
        let v = self.view();
        let mut out = vec![format!("他在「自己撥」：{}", v.say)];
        out.extend(v.pokes);
        out
    }

    pub fn view(&self) -> View {
        let (tone, say) = match (&self.bad, &self.live) {
            (Some(b), _) => (Tone::Bad, b.clone()),
            (_, Some(l)) => (
                Tone::Busy,
                match l.status.as_str() {
                    "running" => "在跑".into(),
                    "queued" if !l.worker.online || l.worker.busy => {
                        format!("排隊中。{}", l.worker.text())
                    }
                    "queued" => "排隊中".into(),
                    _ => "送出去跑".into(),
                },
            ),
            _ if self.stale() => (Tone::Stale, "改了還沒跑：燈還是上一次的".into()),
            _ if self.pokes.is_empty() => (Tone::Calm, "點開關就撥過去，再按「跑一次」".into()),
            _ => (Tone::Calm, "這是照你撥的跑出來的".into()),
        };
        let name = |i: u32| self.spec.inputs[i as usize].name.as_str();
        View {
            tone,
            say,
            pokes: (self.pokes.iter())
                .map(|p| match p[0] {
                    0 => format!("一開始 {} {}", name(p[1]), p[2]),
                    n => format!("第 {n} 拍 {} 撥成 {}", name(p[1]), p[2]),
                })
                .collect(),
            busy: self.live.is_some(),
            can_more: self.live.is_none() && self.last() < MAX_BEAT,
        }
    }
}

impl Play {
    /// 板子上有輸出是 x（電路還沒被重設，自己撥一打開最常見）：補一句，免得以為壞了。沒有就是 None
    pub fn unknown(&self, tree: &[Module], slots: &[Slot], lit: &[String]) -> Option<String> {
        let (out, _) = (slots.iter().zip(lit))
            .find(|(s, v)| self.input(tree, s).is_none() && v.contains('x'))?;
        let reset = (self.spec.inputs.iter().enumerate())
            .find_map(|(i, x)| reset_level(&x.sig).map(|on| (i, x, on)));
        let out = &out.name;
        Some(match reset {
            Some((i, x, on)) => {
                // 第幾拍按下重設的（撥的照拍數排）；一開始就按著的算第 0 拍
                let hit = (self.pokes.iter()).find(|p| p[1] as usize == i && p[2] == on);
                match hit.map(|p| p[0]).or((x.init == on).then_some(0)) {
                    Some(n) => {
                        format!("{out} 是 x：重設是第 {n} 拍撥的，要看到第 {n} 拍之後才有值")
                    }
                    None => format!(
                        "{out} 是 x：還不知道是多少。先把「{}」撥成 {on}、跑一次，它就有值了",
                        x.name
                    ),
                }
            }
            None => {
                format!("{out} 是 x：還不知道是多少，往後看一拍；看到最後還是 x 就按「多跑幾拍」")
            }
        })
    }

    /// 在撥的時候畫面上那句：平常的那句後面，輸出是 x 就再補 [`Play::unknown`]
    pub fn view_at(&self, tree: &[Module], slots: &[Slot], lit: &[String]) -> View {
        let mut v = self.view();
        if let (Tone::Calm, Some(more)) = (v.tone, self.unknown(tree, slots, lit)) {
            v.say = format!("{}。{more}", v.say);
        }
        v
    }
}

/// 訊號是不是重設，是的話撥成多少算按下去（rst_n、mr_n、reset_b、rstn 這種低電位的是 0）
fn reset_level(sig: &str) -> Option<u32> {
    let name = sig.rsplit('.').next().unwrap_or(sig).to_ascii_lowercase();
    match ["_n", "_bar", "_b"]
        .iter()
        .find_map(|k| name.strip_suffix(k))
    {
        Some(b) => ["rst", "reset", "clr", "clear", "mr"]
            .contains(&b)
            .then_some(0),
        None if ["rstn", "resetn"].contains(&name.as_str()) => Some(0),
        None => ["rst", "reset", "clr", "clear", "mr"]
            .contains(&name.as_str())
            .then_some(1),
    }
}

impl Client {
    /// 送出去跑，或看跑到哪；跑完就把波形下載到 `dir`
    pub fn eda_play(&self, want: &Want, dir: &Path) -> Result<Got> {
        let r: Run = match &want.what {
            What::Send(ex, pokes) => {
                let body = serde_json::json!({ "design": ex, "flow": FLOW, "pokes": pokes });
                (check(self.post("/api/v1/eda/runs", &body)?)?.body_mut()).read_json()?
            }
            What::Look(id) => self.eda_run(id)?,
        };
        if r.active() {
            return Ok(Got::Run(Box::new(r)));
        }
        Ok(match r.wave() {
            Some(name) => match self.eda_artifact(&r, name, dir) {
                Ok(p) => Got::Wave(p),
                Err(e) => Got::Broken(format!("跑好了，可是拿不到波形：{e}")),
            },
            None => {
                let log = r.log_tail.as_deref().unwrap_or_default();
                let last = log.lines().rev().find(|l| !l.trim().is_empty());
                let why = last.map(|l| format!("。最後一行：{}", l.trim()));
                Got::Broken(format!(
                    "沒跑成（{}）{}",
                    r.status_text(),
                    why.unwrap_or_default()
                ))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{client, reply, serve_many};

    fn counter() -> Play {
        let spec: Spec = serde_json::from_str(
            r#"{"design":"counter","step":2,"inputs":[
                {"sig":"Top.en","name":"允許 en","width":1,"init":0},
                {"sig":"Top.d","name":"資料 d","width":4,"init":5}]}"#,
        )
        .unwrap();
        assert!(spec.ok());
        Play::new("counter-4bit", spec)
    }

    fn run(json: &str) -> Got {
        Got::Run(Box::new(serde_json::from_str(json).unwrap()))
    }

    /// 跑完一次
    fn ran(p: &mut Play) -> Vec<Poke> {
        let (w, ms) = p.ask().unwrap();
        assert_eq!(ms, 0);
        let What::Send(ex, pokes) = w.what.clone() else {
            panic!("還沒送就看進度")
        };
        assert_eq!(ex, "counter-4bit");
        assert!(!p.got(&w, Ok(run(r#"{"id":"r1","status":"queued"}"#))));
        let (w, ms) = p.ask().unwrap();
        assert_eq!((&w.what, ms), (&What::Look("r1".into()), LOOK_MS.0));
        assert!(p.got(&w, Ok(Got::Wave("/x/wave.fst".into()))));
        pokes
    }

    fn sigs(names: &[&str]) -> Vec<Module> {
        vec![Module {
            path: "Top".into(),
            signals: (names.iter().enumerate())
                .map(|(id, n)| crate::wave::SigInfo {
                    id,
                    name: n.to_string(),
                    width: 4,
                })
                .collect(),
        }]
    }

    fn slot(name: &str, id: usize) -> Slot {
        Slot {
            kind: crate::board::Kind::Leds,
            name: name.into(),
            sigs: vec![id],
            take: None,
        }
    }

    #[test]
    fn 輸出是x_叫他先撥重設_撥過就說等下一拍() {
        let spec: Spec = serde_json::from_str(
            r#"{"step":2,"inputs":[
                {"sig":"Top.en","name":"允許 en","width":1,"init":0},
                {"sig":"Top.rst","name":"重設 rst","width":1,"init":0}]}"#,
        )
        .unwrap();
        let mut p = Play::new("counter-4bit", spec);
        let tree = sigs(&["en", "rst", "count"]);
        let slots = [
            slot("允許 en", 0),
            slot("重設 rst", 1),
            slot("計數 count", 2),
        ];
        let lit = |c: &str| vec!["0".to_string(), "0".into(), c.into()];
        // 一打開就照預設跑一次（還沒撥）
        assert!(p.run());
        ran(&mut p);
        let v = p.view_at(&tree, &slots, &lit("xxxx"));
        assert_eq!(
            v.say,
            "點開關就撥過去，再按「跑一次」。計數 count 是 x：還不知道是多少。先把「重設 rst」撥成 1、跑一次，它就有值了"
        );
        assert_eq!(
            p.view_at(&tree, &slots, &lit("0011")).say,
            p.view().say,
            "有值就不補"
        );
        // 輸入是 x 不算（開關是他撥的）
        let x_in = vec!["x".to_string(), "0".into(), "0011".into()];
        assert_eq!(p.unknown(&tree, &slots, &x_in), None);
        p.flip(1, 0, 0);
        assert_eq!(
            p.view_at(&tree, &slots, &lit("xxxx")).say,
            p.view().say,
            "改了還沒跑：不補"
        );
        assert!(p.run());
        ran(&mut p);
        let v = p.view_at(&tree, &slots, &lit("xxxx"));
        assert!(
            v.say
                .ends_with("計數 count 是 x：重設是第 0 拍撥的，要看到第 0 拍之後才有值"),
            "{}",
            v.say
        );
        // 第 3 拍才撥重設：回頭看前面還是 x，叫他看到第 3 拍之後
        let mut q = p.clone();
        q.clear();
        q.flip(1, 0, 7);
        let say = q.unknown(&tree, &slots, &lit("xxxx")).unwrap();
        assert!(say.contains("第 3 拍撥的，要看到第 3 拍之後"), "{say}");
        // 沒有重設的（D 正反器）：往後看一拍就有
        let spec: Spec = serde_json::from_str(
            r#"{"step":2,"inputs":[{"sig":"Top.en","name":"資料 data","width":1,"init":0}]}"#,
        )
        .unwrap();
        let d = Play::new("d-flip-flop", spec);
        let say = d.unknown(&tree, &slots, &lit("xxxx")).unwrap();
        assert!(say.contains("往後看一拍；"), "{say}");
        // 在跑、出錯不補
        p.run();
        assert_eq!(p.view_at(&tree, &slots, &lit("xxxx")).tone, Tone::Busy);
    }

    #[test]
    fn 重設的名字_低電位的撥成0() {
        assert_eq!(reset_level("Top.rst"), Some(1));
        assert_eq!(reset_level("Top.u.reset"), Some(1));
        assert_eq!(reset_level("Top.mr_n"), Some(0));
        assert_eq!(reset_level("Top.rst_n"), Some(0));
        assert_eq!(reset_level("Top.rstn"), Some(0));
        assert_eq!(reset_level("Top.reset_b"), Some(0));
        assert_eq!(reset_level("Top.en"), None);
        assert_eq!(reset_level("Top.first"), None);
    }

    #[test]
    fn 撥在哪一拍就從那一拍起變_撥回去當沒撥過() {
        let mut p = counter();
        p.flip(0, 0, 7); // 第 3 拍的中間
        p.flip(1, 1, 2); // 第 1 拍：0101 → 0111
        assert_eq!(p.wire(), [[1, 1, 7], [3, 0, 1]], "照拍數排");
        assert_eq!((p.bits(0, 5).as_str(), p.bits(0, 6).as_str()), ("0", "1"));
        assert_eq!(
            (p.bits(1, 0).as_str(), p.bits(1, 2).as_str()),
            ("0101", "0111")
        );
        p.flip(1, 0, 2); // 同一拍再撥另一位：一筆，不是兩筆
        assert_eq!(p.wire(), [[1, 1, 6], [3, 0, 1]]);
        p.flip(1, 0, 2);
        p.flip(1, 1, 2);
        assert_eq!(p.wire(), [[3, 0, 1]], "撥回原樣");
        assert_eq!(p.view().pokes, ["第 3 拍 允許 en 撥成 1"]);
        assert_eq!(
            p.tell(),
            [
                "他在「自己撥」：改了還沒跑：燈還是上一次的",
                "第 3 拍 允許 en 撥成 1"
            ]
        );
        // 前面撥了，後面那次還是撥成它說的值
        p.flip(0, 0, 2);
        assert_eq!(p.wire(), [[1, 0, 1], [3, 0, 1]]);
        p.remove(0);
        p.remove(9);
        assert_eq!(p.wire(), [[3, 0, 1]]);
    }

    #[test]
    fn 改了才說還沒跑_照撥的跑完就不說() {
        let mut p = counter();
        assert!(p.run() && !p.run(), "在跑不重送");
        assert_eq!(p.view().tone, Tone::Busy);
        assert_eq!(ran(&mut p), [] as [Poke; 0]);
        assert_eq!(p.wave(), Some(Path::new("/x/wave.fst")));
        assert_eq!(p.view().tone, Tone::Calm);
        p.flip(0, 0, 2);
        assert_eq!(p.view().tone, Tone::Stale);
        p.run();
        p.flip(0, 0, 8); // 跑的時候又撥了：回來的是舊的撥法
        assert_eq!(ran(&mut p), [[1, 0, 1]]);
        assert_eq!(p.view().tone, Tone::Stale);
        p.clear();
        assert_eq!(p.view().pokes, [] as [&str; 0]);
    }

    #[test]
    fn 多跑幾拍_補一次原本的值() {
        let mut p = counter();
        p.flip(0, 0, 4);
        assert!(p.more());
        assert!(!p.more(), "在跑");
        assert_eq!(ran(&mut p), [[2, 0, 1], [10, 0, 1]]);
        assert_eq!(p.view().tone, Tone::Calm);
        assert_eq!(p.view().pokes.len(), 1, "補的那次不列");
        for _ in 0..40 {
            p.more();
            p.stop();
        }
        assert_eq!(p.last(), MAX_BEAT);
        assert!(!p.view().can_more);
        // 最後一拍之後還有幾拍的波形：看得到第幾拍，撥不了
        p.bad = None;
        let was = p.wire();
        p.flip(0, 0, 260 * 2);
        assert_eq!((p.beat(260 * 2), p.wire()), (260, was));
        assert!(p.view().say.contains("第 255 拍"), "{}", p.view().say);
        p.clear();
        assert_eq!(p.last(), 0);
    }

    #[test]
    fn 撥太多次就擋下_送出去的一定收() {
        let mut p = counter();
        for i in 0..100 {
            p.flip(0, 0, i * 2);
        }
        assert_eq!(p.wire().len(), MAX_POKES);
        assert!(p.view().say.contains("最多撥 64 次"), "{}", p.view().say);
        assert!(!p.more(), "再補一次就超過了");
        assert_eq!((p.wire().len(), p.live.is_none()), (MAX_POKES, true));
        assert!(p.view().say.contains("才能多跑幾拍"), "{}", p.view().say);
        assert!(p.run(), "照撥的還是能跑");
        p.stop();
        p.remove(0);
        assert_eq!(p.view().tone, Tone::Stale);
        assert!(p.more());
        assert_eq!(p.wire().len(), MAX_POKES);
        p.stop();
        // 後端的規則：拍數不倒退、同一拍同一個輸入一次
        let w = p.wire();
        assert!(w
            .windows(2)
            .all(|x| (x[0][0], x[0][1]) < (x[1][0], x[1][1])));
    }

    #[test]
    fn 上一拍下一拍() {
        let p = counter();
        assert_eq!(p.turn_beat(0, false, 16), None);
        assert_eq!(p.turn_beat(3, false, 16), Some(2));
        assert_eq!(p.turn_beat(4, false, 16), Some(2));
        assert_eq!(p.turn_beat(3, true, 16), Some(4));
        assert_eq!(p.turn_beat(16, true, 16), None);
    }

    #[test]
    fn 停掉之後晚回來的不算_讀不到會再試_送不出去會說() {
        let mut p = counter();
        p.run();
        let (old, _) = p.ask().unwrap();
        assert!(p.ask().is_none(), "一次只問一件");
        assert_eq!(p.stop(), None);
        assert!(!p.got(&old, Ok(Got::Wave("/old".into()))));
        assert_eq!(p.wave(), None);
        p.run();
        let (w, _) = p.ask().unwrap();
        p.got(&old, Ok(Got::Wave("/old".into())));
        assert_eq!(p.wave(), None);
        p.got(
            &w,
            Ok(run(
                r#"{"id":"r2","status":"queued","worker":{"online":false}}"#,
            )),
        );
        assert!(p.view().say.contains("離線"), "{}", p.view().say);
        let (w, _) = p.ask().unwrap();
        p.got(&w, Err(ApiError::Http(502)));
        assert_eq!(p.view().tone, Tone::Bad);
        assert!(p.view().busy);
        let (w, ms) = p.ask().unwrap();
        assert_eq!(ms, LOOK_MS.1);
        p.got(&w, Ok(run(r#"{"id":"r2","status":"running"}"#)));
        assert_eq!(p.view().say, "在跑");
        assert_eq!(p.stop().as_deref(), Some("r2"));
        p.run();
        let (w, _) = p.ask().unwrap();
        p.got(&w, Err(ApiError::Http(429)));
        assert_eq!(p.view().say, "剛剛送太多次了，等一下再跑");
        assert!(!p.view().busy);
    }

    #[test]
    fn 送的是範例和撥法_沒跑成說最後一行() {
        let dir = std::env::temp_dir();
        let mut p = counter();
        p.flip(0, 0, 2);
        p.run();
        let (w, _) = p.ask().unwrap();
        let body =
            r#"{"id":"r1","status":"failed","flow":"play","log_tail":"編譯\n第 3 行不對\n\n"}"#;
        let (base, asked) = serve_many(vec![reply("200 OK", "", body.as_bytes())]);
        let c = client(&base);
        let Ok(Got::Broken(why)) = c.eda_play(&w, &dir) else {
            panic!("失敗的要說")
        };
        assert_eq!(why, "沒跑成（失敗）。最後一行：第 3 行不對");
        let sent = asked.join().unwrap().remove(0);
        let sent: String = sent.split_whitespace().collect();
        assert!(sent.starts_with("post/api/v1/eda/runshttp"), "{sent}");
        let body = r#"{"design":"counter-4bit","flow":"play","pokes":[[1,0,1]]}"#;
        assert!(sent.ends_with(body), "{sent}");
    }

    #[test]
    fn 讀不懂的_play_當沒有() {
        let bad = |s: &str| !serde_json::from_str::<Spec>(s).unwrap().ok();
        assert!(bad("{}"));
        assert!(bad(r#"{"step":0,"inputs":[{"sig":"a","width":1}]}"#));
        assert!(bad(r#"{"step":2,"inputs":[{"sig":"a","width":0}]}"#));
        assert!(bad(
            r#"{"step":2,"inputs":[{"sig":"a","width":2,"init":4}]}"#
        ));
    }
}
