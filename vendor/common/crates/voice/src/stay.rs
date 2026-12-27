//! 一次聊天從按下去到結束：安靜不用再按；離開畫面就暫停（App 把麥克風真的關掉），回來自己接著聽。
//! 多久算結束都在這裡，兩個 App、電腦和手機同一份；App 只說看不看得到、還是不是同一把金鑰。
//! 只在記憶體：App 重開就是關的。
//!
//! 時間用牆上的鐘（[`SystemTime`]）：`Instant` 在電腦睡著、手機深度休眠時不走，蓋上一晚回來會以為才幾分鐘。
//! 鐘被往回調就當過期。

use std::time::{Duration, SystemTime};

/// 他最後一次真的講話（或打字、按下去）之後多久自己結束；她在念、聽到雜音都不重算
const QUIET: Duration = Duration::from_secs(30 * 60);
/// 一次最長，暫停也算
const LONG: Duration = Duration::from_secs(2 * 60 * 60);
/// 兩次 [`Stay::tick`] 隔這麼久：中間電腦睡著了（蓋上筆電）、App 整個沒在跑，也算離開過
const GAP: Duration = Duration::from_secs(10);
/// 手機安靜這麼久就不再撐著螢幕：照手機自己的設定暗掉、鎖住（算暫停）
const DIM: Duration = Duration::from_secs(2 * 60);

pub const QUIET_END: &str = "半小時沒聽到你說話，先結束了";
pub const LONG_END: &str = "聊滿 2 小時了，要接著聊再按一次";
pub const AWAY_END: &str = "離開太久，先結束聊天了";
/// 暫停時畫面上那句、回來接著聽時那句
pub const PAUSED: &str = "暫停了，回來會接著聽";
pub const RESUMED: &str = "接著聽了";
/// 她一直停錯（[`crate::live::Slips::note`]）：先改成確認了才停，再錯就剩下的念完才聽，兩種他講一句都恢復；
/// 太多回就整次都念完才聽
pub const FIRM: &str = "一直聽到別的聲音，要打斷她請多講幾個字";
pub const RESTED: &str = "一直聽到她自己的聲音，這段她講完再聽你說";
pub const DEAFENED: &str = "一直聽到她自己的聲音，之後都等她講完再聽你說";

/// 在哪裡聊：離開多久還會自己接著聽。手機短，常在別人旁邊拿起來解鎖
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Desktop,
    Phone,
}

impl Place {
    fn away(self) -> Duration {
        Duration::from_secs(60 * if self == Place::Desktop { 30 } else { 5 })
    }
}

/// App 照著做
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    /// 關麥克風（不是開著不送）、正在錄的和還在聽寫的都丟掉，她先停著
    Pause,
    /// 重開麥克風，寫 [`RESUMED`]（手機震一下），她從停的地方接著念
    Resume,
    /// 整個結束，要再按；字是為什麼
    End(&'static str),
}

#[derive(Debug)]
pub struct Stay {
    place: Place,
    born: SystemTime,
    /// 他最後一次真的講話
    said: SystemTime,
    /// 什麼時候離開的
    left: Option<SystemTime>,
    /// 上次 [`Stay::tick`]
    last: SystemTime,
}

/// 從 `born` 到現在滿 2 小時了
pub fn long(born: SystemTime, now: SystemTime) -> bool {
    past(born, now) >= LONG
}

/// 過了多久；鐘往回調過就當很久。對時撥一點點、兩條執行緒差幾毫秒不算
fn past(since: SystemTime, now: SystemTime) -> Duration {
    match now.duration_since(since) {
        Ok(d) => d,
        Err(e) if e.duration() < GAP => Duration::ZERO,
        Err(_) => Duration::MAX,
    }
}

impl Stay {
    pub fn new(place: Place, now: SystemTime) -> Stay {
        Stay {
            place,
            born: now,
            said: now,
            left: None,
            last: now,
        }
    }

    /// 他真的講了一句（[`crate::live::Said::Text`]、`Hold`）、打字送出、按了「換我說」。
    /// 聽出來是空的、她自己的聲音不要叫
    pub fn said(&mut self, now: SystemTime) {
        self.said = now;
    }

    /// 每隔一下看一次，由計時器叫，不要靠畫面重畫。`here`：看得到「在聽」那一列、在最前面、是同一串；
    /// `same`：還登入著、同一把金鑰。[`Move::End`] 之後就不要再用這一份
    pub fn tick(&mut self, now: SystemTime, here: bool, same: bool) -> Option<Move> {
        let last = std::mem::replace(&mut self.last, now);
        let slept = self.left.is_none() && past(last, now) >= GAP;
        if slept {
            self.left = Some(last);
        }
        if !same || self.left.is_some_and(|l| past(l, now) >= self.place.away()) {
            return Some(Move::End(AWAY_END));
        }
        if long(self.born, now) {
            return Some(Move::End(LONG_END));
        }
        if past(self.said, now) >= QUIET {
            return Some(Move::End(QUIET_END));
        }
        if slept {
            return Some(Move::Pause);
        }
        match (here, self.left) {
            (false, None) => {
                self.left = Some(now);
                Some(Move::Pause)
            }
            (true, Some(_)) => {
                self.left = None;
                Some(Move::Resume)
            }
            _ => None,
        }
    }

    pub fn paused(&self) -> bool {
        self.left.is_some()
    }

    /// 手機：還要不要撐著螢幕不暗
    pub fn bright(&self, now: SystemTime) -> bool {
        !self.paused() && past(self.said, now) < DIM
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(min: f64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs_f64(1e9 + min * 60.0)
    }

    /// 每 5 秒看一次，看到 `to`；回最後那次說什麼（中間說了要停就停在那裡）
    fn run(s: &mut Stay, from: f64, to: f64, here: bool) -> Option<Move> {
        let n = ((to - from) * 12.0).round() as i32;
        (1..=n).find_map(|i| s.tick(at(from + f64::from(i) / 12.0), here, true))
    }

    // mutation：QUIET 改成從 born 算 → 第二段紅
    #[test]
    fn 安靜半小時才結束_真的講過才重算() {
        let mut s = Stay::new(Place::Desktop, at(0.0));
        assert_eq!(run(&mut s, 0.0, 29.9, true), None);
        s.said(at(29.9));
        assert_eq!(run(&mut s, 29.9, 59.8, true), None);
        assert_eq!(run(&mut s, 59.8, 60.0, true), Some(Move::End(QUIET_END)));
    }

    #[test]
    fn 離開就暫停_回來接著聽_電腦半小時手機五分鐘() {
        for (place, ok, late) in [(Place::Desktop, 29.0, 30.0), (Place::Phone, 4.9, 5.0)] {
            let mut s = Stay::new(place, at(0.0));
            assert_eq!(s.tick(at(0.0), false, true), Some(Move::Pause));
            assert_eq!(s.tick(at(0.1), false, true), None, "只說一次");
            assert!(s.paused() && !s.bright(at(0.1)));
            assert_eq!(s.tick(at(ok), true, true), Some(Move::Resume));
            assert!(!s.paused());
            let mut s = Stay::new(place, at(0.0));
            s.tick(at(0.0), false, true);
            s.said(at(0.0));
            assert_eq!(s.tick(at(late), true, true), Some(Move::End(AWAY_END)));
        }
    }

    // mutation：不看 GAP → 蓋上 10 分鐘回來麥克風沒重開過、裝置也沒比
    #[test]
    fn 蓋上筆電也算離開_從蓋上那時候算() {
        let mut s = Stay::new(Place::Desktop, at(0.0));
        run(&mut s, 0.0, 1.0, true);
        assert_eq!(s.tick(at(11.0), true, true), Some(Move::Pause));
        assert_eq!(s.tick(at(11.01), true, true), Some(Move::Resume));
        let mut s = Stay::new(Place::Phone, at(0.0));
        run(&mut s, 0.0, 1.0, true);
        assert_eq!(s.tick(at(6.0), true, true), Some(Move::End(AWAY_END)));
    }

    #[test]
    fn 最長兩小時_暫停也算() {
        let mut s = Stay::new(Place::Desktop, at(0.0));
        for i in 0..5 {
            let m = f64::from(i) * 20.0;
            assert_eq!(run(&mut s, m, m + 20.0, true), None);
            s.said(at(m + 20.0));
        }
        assert_eq!(s.tick(at(100.0), false, true), Some(Move::Pause));
        assert_eq!(s.tick(at(119.0), true, true), Some(Move::Resume));
        s.said(at(119.0));
        assert_eq!(run(&mut s, 119.0, 120.0, true), Some(Move::End(LONG_END)));
    }

    #[test]
    fn 換了金鑰或鐘往回調_不會自己接著聽() {
        let mut s = Stay::new(Place::Desktop, at(10.0));
        s.tick(at(10.0), false, true);
        assert_eq!(s.tick(at(11.0), true, false), Some(Move::End(AWAY_END)));
        let mut s = Stay::new(Place::Phone, at(10.0));
        s.tick(at(10.0), false, true);
        assert_eq!(s.tick(at(9.0), true, true), Some(Move::End(AWAY_END)));
        // 對時往回撥一點點不算
        let mut s = Stay::new(Place::Phone, at(10.0));
        run(&mut s, 10.0, 11.0, true);
        s.said(at(11.0));
        assert_eq!(s.tick(at(10.99), true, true), None);
    }

    #[test]
    fn 手機安靜兩分鐘就讓螢幕暗掉_再講話就撐著() {
        let mut s = Stay::new(Place::Phone, at(0.0));
        assert!(s.bright(at(1.9)) && !s.bright(at(2.0)));
        s.said(at(3.0));
        assert!(s.bright(at(4.0)));
    }
}
