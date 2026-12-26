//! 一直聊時輪到誰：麥克風那邊來的事（[`Event`]）、聽寫的結果（[`Said`]）進來，回 App 要做什麼（[`Act`]）。
//! 他一開口她就先停著；真的是一句話才打斷她，咳嗽、聽不出字、聽到她自己就從停的地方接著念。
//! 電腦、手機同一份；播放、麥克風、畫面在各平台。照 nook `5efe775` 的 chatOn／chatGot（手機）搬來。

use crate::live::{Event, Heard, Hers, Said};

pub const IDLE: &str = "一陣子沒聽到你說話，先結束了";
pub const FULL: &str = "聊滿 30 分鐘了，要接著聊再按一次";
pub const DEAF: &str = "連續聽不到，先結束了，可以打字";
/// 切走、鎖屏、看不到「在聽」那一列
pub const AWAY: &str = "離開畫面，先結束聊天了";

/// App 照著做
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// 她停在這裡先不出聲（還沒念的也先不念）
    Hold,
    /// 從停的地方接著念
    GoOn,
    /// 她在念，好像有人講話：先小聲、音量還回去
    Low,
    Loud,
    /// 確定插話：停在這裡，音量還回去
    Cut,
    /// 第幾次的聲音拿去聽寫（[`crate::live::Live::say`]），結果交回 [`Turns::got`]
    Listen(u32),
    /// 他說的一句：正在念的丟掉，跟打字一樣送出去
    Say(String),
    /// 寫一句在畫面上
    Note(String),
    /// 結束聊天，關麥克風；字是為什麼
    End(String),
}

#[derive(Debug, Default)]
pub struct Turns {
    /// 他開口了，她先停著
    held: bool,
    /// 他說了「等一下」：停到他說下一句，咳嗽也不接著念
    stay: bool,
    /// 幾句在聽寫
    wait: usize,
}

impl Turns {
    pub fn on(&mut self, e: Event) -> Act {
        match e {
            Event::Talk => {
                self.held = true;
                Act::Hold
            }
            Event::Duck => Act::Low,
            Event::Back => Act::Loud,
            Event::Cut => {
                self.held = true;
                Act::Cut
            }
            Event::Send(n) => {
                self.wait += 1;
                Act::Listen(n)
            }
            Event::Idle => Act::End(IDLE.into()),
            Event::Full => Act::End(FULL.into()),
        }
    }

    /// [`Act::Listen`] 的結果；`talking` 他現在正在講
    pub fn got(&mut self, said: Said, talking: bool) -> Vec<Act> {
        self.wait = self.wait.saturating_sub(1);
        let mut out = Vec::new();
        match said {
            Said::Error {
                why, login: true, ..
            } => return vec![Act::End(why)],
            Said::Error { end: true, .. } => return vec![Act::End(DEAF.into())],
            Said::Error { why, .. } => out.push(Act::Note(why)),
            Said::Text(t) => {
                self.next();
                return vec![Act::Say(t)];
            }
            Said::Hold => {
                (self.held, self.stay) = (false, true);
                return vec![Act::Hold];
            }
            Said::Again | Said::Drop => {}
        }
        if self.held && !talking && self.wait == 0 {
            self.held = false;
            if !self.stay {
                out.push(Act::GoOn);
            }
        }
        out
    }

    /// 他送了一句（講的、打的），或按了「換我說」：前面停著的都不算了
    pub fn next(&mut self) {
        (self.held, self.stay) = (false, false);
    }

    /// 還在聽寫
    pub fn hearing(&self) -> bool {
        self.wait > 0
    }

    /// 畫面上那句：現在輪到誰。`barge` 她在念時也聽得到（有回音消除或戴耳機）
    pub fn word(&self, talking: bool, hers: Hers, barge: bool) -> &'static str {
        match hers {
            _ if talking => "在聽你說",
            _ if self.hearing() => "在聽寫",
            Hers::Speaking if barge => "開口就能插話",
            Hers::Speaking => "她講完再聽你說",
            Hers::Thinking => "她在想",
            Hers::Quiet => "換你說",
        }
    }
}

/// 給 `android/voice` 的 `Line.hear`：最低 4 位是什麼事（0 沒事、1 開口、2 先小聲、3 還回去、4 插話、5 要聽寫、
/// 6 太久沒人、7 滿 30 分鐘），第 5 位他正在講，第 6 位她在念時也聽得到，8 位以上是第幾次聽寫；結束了是 -1
pub fn code(h: Option<Heard>) -> i64 {
    let Some(h) = h else { return -1 };
    let (kind, n) = match h.event {
        None => (0, 0),
        Some(Event::Talk) => (1, 0),
        Some(Event::Duck) => (2, 0),
        Some(Event::Back) => (3, 0),
        Some(Event::Cut) => (4, 0),
        Some(Event::Send(n)) => (5, n),
        Some(Event::Idle) => (6, 0),
        Some(Event::Full) => (7, 0),
    };
    kind | i64::from(h.talking) << 4 | i64::from(h.barge) << 5 | i64::from(n) << 8
}

/// `Talk` 的 `on` 給的（什麼事、第幾次）換回來；不是麥克風聽到的事（裝置壞了）是 `None`
pub fn event(kind: i32, n: u32) -> Option<Event> {
    Some(match kind {
        1 => Event::Talk,
        2 => Event::Duck,
        3 => Event::Back,
        4 => Event::Cut,
        5 => Event::Send(n),
        6 => Event::Idle,
        7 => Event::Full,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Said {
        Said::Text(t.into())
    }

    #[test]
    fn a_cough_lets_her_go_on_and_a_sentence_cuts_her() {
        let mut t = Turns::default();
        assert_eq!(t.on(Event::Cut), Act::Cut);
        assert_eq!(t.on(Event::Send(1)), Act::Listen(1));
        assert_eq!(t.word(false, Hers::Quiet, true), "在聽寫");
        assert_eq!(t.got(Said::Again, false), [Act::GoOn]);
        // 又開口、第一次送的作廢：還有一次在聽寫，先不接著念
        t.on(Event::Talk);
        t.on(Event::Send(2));
        t.on(Event::Send(3));
        assert_eq!(t.got(Said::Drop, false), []);
        assert_eq!(
            t.got(text("還有外資呢"), false),
            [Act::Say("還有外資呢".into())]
        );
        // 沒停著就沒有要接的
        t.on(Event::Send(4));
        assert_eq!(t.got(Said::Drop, false), []);
        // 還在講：不能這時候接著念
        t.on(Event::Talk);
        t.on(Event::Send(5));
        assert_eq!(t.got(Said::Again, true), []);
    }

    #[test]
    fn wait_keeps_her_quiet_until_he_says_something() {
        let mut t = Turns::default();
        t.on(Event::Talk);
        t.on(Event::Send(1));
        assert_eq!(t.got(Said::Hold, false), [Act::Hold]);
        t.on(Event::Talk);
        t.on(Event::Send(2));
        assert_eq!(t.got(Said::Again, false), [], "說過等一下：咳嗽不接著念");
        t.on(Event::Send(3));
        t.got(text("繼續"), false);
        t.on(Event::Talk);
        t.on(Event::Send(4));
        assert_eq!(t.got(Said::Again, false), [Act::GoOn]);
    }

    #[test]
    fn it_ends_when_nothing_can_be_heard() {
        let bad = |login, end| Said::Error {
            why: "壞".into(),
            login,
            end,
        };
        let mut t = Turns::default();
        t.on(Event::Talk);
        t.on(Event::Send(1));
        assert_eq!(
            t.got(bad(false, false), false),
            [Act::Note("壞".into()), Act::GoOn]
        );
        assert_eq!(t.got(bad(true, false), false), [Act::End("壞".into())]);
        assert_eq!(t.got(bad(false, true), false), [Act::End(DEAF.into())]);
        assert_eq!(t.on(Event::Idle), Act::End(IDLE.into()));
        assert_eq!(t.on(Event::Full), Act::End(FULL.into()));
    }

    #[test]
    fn events_survive_the_trip_to_kotlin() {
        for e in [
            Event::Talk,
            Event::Duck,
            Event::Back,
            Event::Cut,
            Event::Send(300),
            Event::Idle,
            Event::Full,
        ] {
            let c = code(Some(Heard {
                event: Some(e),
                talking: true,
                barge: false,
            }));
            assert_eq!(event((c & 15) as i32, (c >> 8) as u32), Some(e));
            assert_eq!(c >> 4 & 3, 1);
        }
        assert_eq!(code(None), -1);
        assert_eq!(event(8, 0), None);
    }
}
