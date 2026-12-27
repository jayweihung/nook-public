//! 一直聊時輪到誰：麥克風那邊來的事（[`Event`]）、聽寫的結果（[`Said`]）進來，回 App 要做什麼（[`Act`]）。
//! 他一開口她就先停著；真的是一句話才打斷她，咳嗽、聽不出字、聽到她自己就從停的地方接著念。
//! 電腦、手機同一份；播放、麥克風、畫面在各平台。照 nook `5efe775` 的 chatOn／chatGot（手機）搬來。

use common_chat::go_on_only;

use crate::live::{Event, Heard, Hers, Said};

pub const IDLE: &str = "一陣子沒聽到你說話，先結束了";
pub const FULL: &str = "聊滿 30 分鐘了，要接著聊再按一次";
/// 切走、鎖屏、看不到「在聽」那一列
pub const AWAY: &str = "離開畫面，先結束聊天了";

/// 他說了「等一下」、她還有沒念完的（[`Turns::staying`]）：怎麼讓她接著念
pub const STAYING: &str = "停在這裡，說「繼續」就接著念";

/// App 照著做
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// 她停在這裡先不出聲（還沒念的也先不念）
    Hold,
    /// 從停的地方接著念
    GoOn,
    /// 他蓋過她講：停在這裡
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
    /// 他正在講的這句是不是蓋過她講的；剛送出去的那句是不是
    over: bool,
    sent: bool,
}

impl Turns {
    pub fn on(&mut self, e: Event) -> Act {
        self.on_while(e, false)
    }

    /// 同 [`Turns::on`]，多記這句算不算蓋過她（[`Turns::cuts`]）。`wrote`：她這則已經寫出字了。
    /// 只看他剛開口那一刻：她還沒出聲、沒出字就不算；他還在講時她才寫出字的不改，才開口念就被停下來（[`Event::Cut`]）的照樣算
    pub fn on_while(&mut self, e: Event, wrote: bool) -> Act {
        if matches!(e, Event::Talk | Event::Cut) {
            self.over = e == Event::Cut || if self.held { self.over } else { wrote };
        }
        match e {
            Event::Talk => {
                self.held = true;
                Act::Hold
            }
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
            Said::Error { why, .. } => out.push(Act::Note(why)),
            Said::Text(t) => {
                self.next();
                // 送出這句時他已經在講下一句：她的回答一樣先等他講完，那句算不算打斷重新看
                self.held = talking;
                self.sent = std::mem::take(&mut self.over);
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

    /// 同 [`Turns::got`]，多認一句：說了「等一下」停著時講「繼續」，她從停的地方接著念，不拿去問她。
    /// `more`：還有沒念完的、或她還在想、在寫；沒有的話那句可能是要她多講一點，照樣送
    pub fn heard(&mut self, said: Said, talking: bool, more: bool) -> Vec<Act> {
        let go = |t: &String| self.staying() && more && go_on_only(t);
        if !matches!(&said, Said::Text(t) if go(t)) {
            return self.got(said, talking);
        }
        // 他還在講、還有一句在聽寫：等那句完了才念
        (self.held, self.stay) = (true, false);
        self.got(Said::Drop, talking)
    }

    /// 剛交出去的那句（[`Act::Say`]）是蓋過她講的：她那則不要了。不是的話，她照順序先講完再回這句
    pub fn cuts(&self) -> bool {
        self.sent
    }

    /// 他開口了，她先停著
    pub fn holds(&self) -> bool {
        self.held
    }

    /// 「等一下」也能用打的說、按繼續鈕解掉：App 自己記的，叫 [`Turns::got`] 之前對齊一次。
    /// 沒對齊的話，按了繼續再咳一聲，她會一直停著
    pub fn keep(&mut self, stay: bool) {
        self.stay = stay;
    }

    /// 他說了「等一下」，她停到他說下一句
    pub fn staying(&self) -> bool {
        self.stay
    }

    /// 他送了一句（講的、打的），或按了「換我說」：前面停著的都不算了
    pub fn next(&mut self) {
        (self.held, self.stay) = (false, false);
    }

    /// 暫停了（切走、鎖螢幕）：正在講的、還在聽寫的都不算；他說過「等一下」的照樣停著，回來等他說
    pub fn away(&mut self) {
        (self.held, self.wait) = (false, 0);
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

/// 給 `android/voice` 的 `Line.hear`：最低 4 位是什麼事（0 沒事、1 開口、4 插話、5 要聽寫、
/// 6 太久沒人、7 滿 30 分鐘），第 5 位他正在講，第 6 位她在念時也聽得到，第 7 位麥克風沒有聲音，
/// 第 8 位全是 0 還不能說壞了，第 9 位起 32 位是第幾次聽寫，第 41 位起 7 位是她的聲音要小百分之幾（[`Heard::less`]）；結束了是 -1
pub fn code(h: Option<Heard>) -> i64 {
    let Some(h) = h else { return -1 };
    let (kind, n) = match h.event {
        None => (0, 0),
        Some(Event::Talk) => (1, 0),
        Some(Event::Cut) => (4, 0),
        Some(Event::Send(n)) => (5, n),
        Some(Event::Idle) => (6, 0),
        Some(Event::Full) => (7, 0),
    };
    kind | i64::from(h.talking) << 4
        | i64::from(h.barge) << 5
        | i64::from(h.dead) << 6
        | i64::from(h.unsure) << 7
        | i64::from(n) << 8
        | i64::from(h.less) << 40
}

/// `Talk` 的 `on` 給的（什麼事、第幾次）換回來；不是麥克風聽到的事（裝置壞了）是 `None`
pub fn event(kind: i32, n: u32) -> Option<Event> {
    Some(match kind {
        1 => Event::Talk,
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

    /// 「等一下」停著，說「繼續」：從停的地方接著念，不變成一句問話
    #[test]
    fn go_on_picks_up_where_she_stopped() {
        let hold = || {
            let mut t = Turns::default();
            t.on(Event::Talk);
            t.on(Event::Send(1));
            t.heard(Said::Hold, false, true);
            assert!(t.staying());
            t.on(Event::Talk);
            t.on(Event::Send(2));
            t
        };
        let mut t = hold();
        assert_eq!(t.heard(text("繼續。"), false, true), [Act::GoOn]);
        assert!(!t.staying() && !t.hearing());
        // 接著念之後，咳嗽照舊接得回來
        t.on(Event::Talk);
        t.on(Event::Send(3));
        assert_eq!(t.heard(Said::Again, false, true), [Act::GoOn]);
        // 沒停著、已經念完了、後面還有別的：都是在問她
        let ask = |t: &str| [Act::Say(t.into())];
        assert_eq!(t.heard(text("繼續"), false, true), ask("繼續"));
        assert_eq!(hold().heard(text("繼續"), false, false), ask("繼續"));
        let more = "繼續講外資";
        assert_eq!(hold().heard(text(more), false, true), ask(more));
        // 切走再回來：還是停著
        let mut t = hold();
        t.away();
        assert!(t.staying() && !t.hearing());
        assert_eq!(t.heard(text("繼續"), false, true), [Act::GoOn]);
        // 說完「繼續」又開口：等那句
        let mut t = hold();
        t.on(Event::Send(3));
        assert_eq!(t.heard(text("繼續"), true, true), []);
        assert_eq!(t.heard(Said::Drop, false, true), [Act::GoOn]);
    }

    // mutation：拿掉 `if self.held { self.over }`（每次都看 wrote）→ 他還在講她才寫出字，也變成打斷
    #[test]
    fn talking_before_she_starts_is_not_talking_over_her() {
        let say = |es: &[(Event, bool)]| {
            let mut t = Turns::default();
            es.iter()
                .for_each(|(e, wrote)| drop(t.on_while(*e, *wrote)));
            assert!(t.holds());
            t.on(Event::Send(1));
            assert_eq!(t.got(text("好"), false), [Act::Say("好".into())]);
            assert!(!t.holds());
            t.cuts()
        };
        assert!(!say(&[(Event::Talk, false)]));
        assert!(say(&[(Event::Talk, true)]) && say(&[(Event::Cut, false)]));
        // 他還在講時她才寫出字：不改；已經算了的不會變回不算；講到一半她才開口念、被停下來的算
        assert!(!say(&[(Event::Talk, false), (Event::Talk, true)]));
        assert!(say(&[(Event::Talk, true), (Event::Talk, false)]));
        assert!(say(&[(Event::Talk, false), (Event::Cut, false)]));
        // 上一句的不留到下一句
        let mut t = Turns::default();
        t.on(Event::Cut);
        t.on(Event::Send(1));
        t.got(Said::Again, false);
        t.on(Event::Talk);
        t.on(Event::Send(2));
        t.got(text("好"), false);
        assert!(!t.cuts());
    }

    // mutation：送出時不留 held → 她的回答蓋過他正在講的下一句；over 不拿掉 → 下一句變成打斷剛問的
    #[test]
    fn a_sentence_sent_while_he_goes_on_talking() {
        let mut t = Turns::default();
        t.on(Event::Cut);
        t.on(Event::Send(1));
        t.on(Event::Talk);
        t.got(text("第一句"), true);
        assert!(t.cuts() && t.holds());
        t.on(Event::Send(2));
        t.got(text("第二句"), false);
        assert!(!t.cuts() && !t.holds());
    }

    // mutation：keep 不做事 → 按了繼續之後咳一聲，她不接著念
    #[test]
    fn a_wait_that_was_undone_on_screen_does_not_stick() {
        let mut t = Turns::default();
        t.on(Event::Talk);
        t.on(Event::Send(1));
        t.got(Said::Hold, false);
        let cough = |t: &mut Turns, stay| {
            t.on(Event::Talk);
            t.on(Event::Send(2));
            t.keep(stay);
            t.got(Said::Again, false)
        };
        assert_eq!(cough(&mut t, true), []);
        assert_eq!(cough(&mut t, false), [Act::GoOn]);
        // 用打的說「等一下」
        assert_eq!(cough(&mut t, true), []);
    }

    #[test]
    fn 聽寫沒接上不結束_登入失效才結束() {
        let bad = |login| Said::Error {
            why: "壞".into(),
            login,
        };
        let mut t = Turns::default();
        t.on(Event::Talk);
        t.on(Event::Send(1));
        // 聽寫一直沒接上也不結束（#1311）
        assert_eq!(
            t.got(bad(false), false),
            [Act::Note("壞".into()), Act::GoOn]
        );
        for _ in 0..5 {
            assert_eq!(t.got(bad(false), false), [Act::Note("壞".into())]);
        }
        assert_eq!(t.got(bad(true), false), [Act::End("壞".into())]);
        assert_eq!(t.on(Event::Idle), Act::End(IDLE.into()));
        assert_eq!(t.on(Event::Full), Act::End(FULL.into()));
    }

    #[test]
    fn events_survive_the_trip_to_kotlin() {
        for e in [
            Event::Talk,
            Event::Cut,
            Event::Send(300),
            Event::Idle,
            Event::Full,
        ] {
            let c = code(Some(Heard {
                event: Some(e),
                talking: true,
                barge: false,
                less: 85,
                dead: true,
                unsure: true,
            }));
            // 舊的 Kotlin 只拿低 32 位，看不到 less
            assert_eq!(event((c & 15) as i32, (c >> 8) as u32), Some(e));
            assert_eq!((c >> 40, c > 0), (85, true));
            assert_eq!(c >> 4 & 15, 13);
        }
        assert_eq!(code(None), -1);
        assert_eq!(event(8, 0), None);
    }
}
