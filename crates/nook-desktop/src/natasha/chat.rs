//! 一直聊：跟 Natasha、跟正在上課的老師都是這一套（#1251），同時只跟一個聊。
//! 切句、等他講完、插話、安靜多久結束在 common-voice；這裡接麥克風、念稿和畫面。
//! 兩邊不一樣的只有：聽到的字送去哪、她的字從哪來、停下來的是什麼（老師還有講到一半的課）。

use super::*;
use nook_core::chat::{stay::FIRM, Slips};
use nook_core::natasha::HearAt;
use nook_core::open_mic::{self, By, Now, Start};
use nook_core::voices::MOUTH;

/// 別的聲音停多久才接著聽
const QUIET: Duration = Duration::from_secs(2);

/// 問老師的那句還在聽寫就翻頁了
pub(crate) const MOVED: &str = "翻到別張了，剛剛那句沒送";
/// 他說了「等一下」，她停著
const HELD: &str = "聽到了，停著等你。說「繼續」就接著";

/// 在跟誰聊
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum With {
    Natasha,
    Teacher,
}

#[cfg(test)]
thread_local! {
    /// 上一次問「要不要開始聽」時，他是怎麼問的
    pub(crate) static BY: std::cell::Cell<Option<By>> = const { std::cell::Cell::new(None) };
}

impl With {
    fn other(self) -> With {
        match self {
            With::Natasha => With::Teacher,
            With::Teacher => With::Natasha,
        }
    }

    fn thinking(self, wrote: bool, live: Option<&Live>) -> SharedString {
        if self == With::Natasha && !wrote {
            Live::waiting(live, 0).into()
        } else {
            format!("{}在想", self.she()).into()
        }
    }

    fn she(self) -> &'static str {
        match self {
            With::Natasha => "她",
            With::Teacher => "老師",
        }
    }
}

/// 一次聊天
pub(crate) struct Chatting {
    /// 暫停時是 None：麥克風真的關掉，不是開著不送
    mic: Option<Talk>,
    /// 多久沒講話、離開多久要結束
    stay: Stay,
    /// 「在聽」那一列還在不在畫面上；暫停時也要知道它回來了沒
    seen: voice::Seen,
    /// 開始時的金鑰、開麥克風時的耳機和喇叭：換了就不自己接著聽
    api: Arc<Client>,
    ears: Ears,
    /// 暫停時是哪一串：回來要同一串才接著聽（老師的離開那堂課就結束，用不到）
    topic: Option<String>,
    /// 接下來這句是按鈕替他問的（見 [`Chatting::asked`]）
    pub(super) ask: bool,
    /// 剛接著聽的時候：那一列寫一下「接著聽了」
    back: Option<Instant>,
    /// 她停錯幾次、還能不能邊念邊聽：暫停、重開麥克風都給同一份，不歸零
    slips: Slips,
    /// 為什麼她在念時聽不到他。重開麥克風後 [`Talk::why`] 是空的，留在這裡，聊天列一直看得到
    why: Option<SharedString>,
    since: Instant,
    /// 別的聲音最後一次在出聲：停滿 2 秒才接著聽，換段、緩衝時不會一開一關
    loud: Option<Instant>,
    /// 輪到誰、她是不是先停著、這句算不算打斷她
    turns: Turns,
    /// 她念到一半按了「換我說」的時刻：先停下來看著他，再聽
    cut: Option<Instant>,
    /// 聊天列左邊的聲波、上次走到哪
    wave: Wave,
    bars: [f32; BARS],
    at: Instant,
    /// 上次看的時候她念到一半等過幾次聲音（[`Speaker::gaps`]）
    gaps: Option<u32>,
}

impl Chatting {
    fn new(mic: Option<Talk>, slips: Slips, api: Arc<Client>) -> Chatting {
        let now = Instant::now();
        Chatting {
            mic,
            stay: Stay::new(Place::Desktop, SystemTime::now()),
            seen: voice::Seen::default(),
            api,
            ears: voice::ears(),
            topic: None,
            ask: false,
            back: None,
            slips,
            why: None,
            since: now,
            loud: None,
            turns: Turns::default(),
            cut: None,
            wave: Wave::default(),
            bars: [FLOOR; BARS],
            at: now,
            gaps: None,
        }
    }

    fn talking(&self) -> bool {
        self.mic.as_ref().is_some_and(Talk::talking)
    }

    /// 他這句還沒完：在講，或講完在聽寫
    pub(super) fn mid(&self) -> bool {
        self.talking() || self.turns.hearing()
    }

    /// 他開口了還沒講完，或暫停著：她先不出聲
    pub(crate) fn holds(&self) -> bool {
        self.turns.holds() || self.mic.is_none()
    }

    /// 暫停著（麥克風關了）
    pub(crate) fn paused(&self) -> bool {
        self.mic.is_none()
    }

    /// 送出一句：是按鈕替他問的就回 true，暫停著的改成在 `topic` 這一段接著聽
    pub(super) fn asked(&mut self, topic: Option<&str>) -> bool {
        let ask = std::mem::take(&mut self.ask);
        if ask && self.paused() {
            self.topic = topic.map(str::to_owned);
            self.stay.said(SystemTime::now());
        }
        ask
    }

    /// 測試的一步 `do:loud`：當作有別的聲音在播，會暫停
    #[cfg(debug_assertions)]
    pub(super) fn trace_loud(&mut self) {
        self.loud = Some(Instant::now());
    }

    /// 停著的是不是 `topic` 這一串
    pub(super) fn on_topic(&self, topic: Option<&str>) -> bool {
        self.topic.as_deref() == topic
    }

    /// 有別的聲音在播，或停了還沒滿 2 秒：不聽。開始時才叫它們停的，要一下子才真的停下來
    fn loud(&self) -> bool {
        self.loud.is_some_and(|t| t.elapsed() < QUIET)
    }
}

impl Root {
    pub(super) fn chat_with(&self, w: With) -> Option<&Chatting> {
        match w {
            With::Natasha => self.natasha.chat.as_ref(),
            With::Teacher => self.classroom.chat.as_ref(),
        }
    }

    fn chat_slot(&mut self, w: With) -> &mut Option<Chatting> {
        match w {
            With::Natasha => &mut self.natasha.chat,
            With::Teacher => &mut self.classroom.chat,
        }
    }

    fn chat_speaker(&self, w: With) -> Option<&Speaker> {
        match w {
            With::Natasha => self.natasha.speaker.as_ref(),
            With::Teacher => self.classroom.speaker.as_ref(),
        }
    }

    /// 能不能聊：登入了；Natasha 那頁是送得出去的，老師的在上課
    fn chat_api(&self, w: With) -> Option<Arc<Client>> {
        match w {
            With::Natasha => self.natasha_api(),
            With::Teacher => (self.api.clone()).filter(|_| self.classroom.seat.is_some()),
        }
    }

    fn chat_noted(&self, w: With) -> Option<&str> {
        match w {
            With::Natasha => self.natasha.note.as_deref(),
            With::Teacher => self.classroom.seat.as_ref()?.hand.note.as_deref(),
        }
    }

    fn chat_note(&mut self, w: With, note: Option<String>) {
        match (w, self.classroom.seat.as_mut()) {
            (With::Natasha, _) => self.natasha.note = note.map(Into::into),
            (With::Teacher, Some(s)) => s.hand.note = note,
            (With::Teacher, None) => {}
        }
    }

    /// 一直聊時（跟誰都算）他正在說、說完在聽寫，或她停下來聽他說
    pub(crate) fn chat_hearing(&self) -> bool {
        ([With::Teacher, With::Natasha].into_iter())
            .filter_map(|w| self.chat_with(w))
            .any(|c| c.mid() || c.turns.holds())
    }

    /// 他說了「等一下」，還沒說別的
    fn chat_waits(&self, w: With) -> bool {
        match w {
            With::Natasha => self.natasha.wait,
            With::Teacher => self.classroom.seat.as_ref().is_some_and(|s| s.wait),
        }
    }

    /// 開麥克風
    fn chat_mic(&self, w: With, slips: &Slips) -> Talk {
        Talk::lasting(over(voice::can_barge(), self.chat_speaker(w)), slips)
    }

    /// 測試用：一直聊時現在開口插不插得進去、她是不是停著（變了就印，見 [`trace`]）
    #[cfg(debug_assertions)]
    pub(super) fn trace_barge(&self, w: With) -> String {
        let Some(c) = self.chat_with(w) else {
            return String::new();
        };
        let can = c.mic.as_ref().is_some_and(Talk::barge);
        let held = self.chat_speaker(w).is_some_and(Speaker::paused);
        let on = self.chat_hers(w) == Hers::Speaking;
        let (firm, open) = (c.slips.firm(), !c.paused());
        let (she, word) = (w.she(), self.chat_word(w, c).0);
        format!("插話 {she} 能={can} 停={held} 在念={on} 寫={word} 確認={firm} 聽={open}")
    }

    /// 開始跟這一位說話（按說話鍵、一直聊）：跟另一位聊的結束、正在錄的不要，一句話不會送給兩個人
    pub(crate) fn talk_to(&mut self, w: With, cx: &mut Context<Self>) {
        self.chat_end(w.other(), None, cx);
        match (w, self.classroom.seat.as_mut()) {
            (With::Teacher, _) => self.natasha.rec = None,
            (With::Natasha, Some(s)) => s.hand_rec = None,
            (With::Natasha, None) => {}
        }
        self.others_hold(w, cx);
    }

    /// 跟她說話時別的先停，不跟她的聲音疊在一起、也不會錄進去
    pub(crate) fn others_hold(&mut self, w: With, cx: &mut Context<Self>) {
        match w {
            With::Natasha => {
                self.lecture_hold(cx);
                self.hand_unread();
            }
            With::Teacher => {
                if let Some(s) = &self.natasha.speaker {
                    s.stop();
                }
                // 還在寫的照樣寫完，不念；下一句再念
                self.natasha.mute = true;
            }
        }
        self.media_pause();
        if let Some(s) = &self.wiki.speaker {
            s.stop();
        }
    }

    /// 別的聲音在播：影音、另一個人、Wiki
    fn others_loud(&self, w: With) -> bool {
        self.media_loud()
            || [self.chat_speaker(w.other()), self.wiki.speaker.as_ref()]
                .into_iter()
                .flatten()
                .any(|s| s.speaking() && !s.paused())
    }

    /// 他做了一件事（問了一句、按開她那欄…），要不要自己開始一直聊（#1260，規則都在 [`open_mic`]）。
    /// 暫停在另一段的，也換到這一段接著聽
    pub(crate) fn chat_auto(&mut self, w: With, by: By, cx: &mut Context<Self>) {
        #[cfg(test)]
        BY.set(Some(by));
        // 真的在聽才算；暫停著的可能是去開會了，要再查一次
        let on = self.chat_with(w).is_some_and(|c| !c.paused());
        let now = Now {
            never: self.chat_api(w).is_none() || voice::no_mic(),
            ended: self.chat_ended,
            voice: theme::look().voice,
            // 自己已經在聽就不用問
            busy: !on && common_voice_cpal::mic::others_listening(),
            playing: self.others_loud(w) || w == With::Natasha && self.lecture_voiced(),
            other: self.chat_with(w.other()).is_some_and(|c| !c.paused()),
        };
        // 上次沒開始聽的原因過時了
        if self.chat_noted(w) == Some(open_mic::BUSY) {
            self.chat_note(w, None);
        }
        match open_mic::start(by, now) {
            Start::No => {}
            Start::Busy => {
                // 暫停著的也結束，不然換過耳機時會當場重開麥克風
                self.chat_end(w, None, cx);
                self.chat_note(w, Some(open_mic::BUSY.to_owned()));
                cx.notify();
            }
            Start::Yes => {
                // 他自己按了聊：之前按的「結束」不算了
                self.chat_ended = false;
                // 她在念的不用停：接著要問的那句自己會停，只是打開來看的照念
                self.chat_begin(w, cx);
                let topic = self.natasha.lines.topic().map(str::to_owned);
                if let Some(c) = self.chat_slot(w) {
                    c.ask = true;
                    if by == By::Open {
                        c.asked(topic.as_deref());
                    }
                }
            }
        }
    }

    /// 按「一直聊」：馬上聽他說，她在念的停下來
    pub(crate) fn chat_press(&mut self, w: With, cx: &mut Context<Self>) {
        self.chat_ended = false;
        self.chat_start(w, cx);
    }

    /// 他按了「結束」：這次開著 App 不再自己開始聽
    pub(super) fn chat_stop(&mut self, w: With, cx: &mut Context<Self>) {
        self.chat_ended = true;
        self.chat_end(w, None, cx);
    }

    /// 開始一直聊：麥克風開到按「結束」，安靜也一直聽。看不到這一列、切到別的視窗、有別的聲音在播就暫停
    /// （麥克風關掉），回來自己接著聽；換了耳機、登出、太久沒講話或離開太久才結束（[`stay`]）
    pub(crate) fn chat_start(&mut self, w: With, cx: &mut Context<Self>) {
        if w == With::Natasha && self.natasha.chat.is_none() && self.natasha_api().is_some() {
            self.natasha_hush();
        }
        self.chat_begin(w, cx);
    }

    fn chat_begin(&mut self, w: With, cx: &mut Context<Self>) {
        // 暫停時換了麥克風或耳機：這次又按了，就用現在這副重新開始
        if (self.chat_with(w)).is_some_and(|c| c.paused() && c.ears != voice::ears()) {
            self.chat_end(w, None, cx);
        }
        let Some(api) = (self.chat_api(w)).filter(|_| self.chat_with(w).is_none()) else {
            return;
        };
        match w {
            With::Natasha => {
                self.natasha_open(cx);
                self.natasha_wake();
            }
            // 在講的課照樣講，他開口才停
            With::Teacher => self.hand_chat(),
        }
        self.talk_to(w, cx);
        if w == With::Natasha {
            let n = &mut self.natasha;
            (n.rec, n.hearing, n.note) = (None, false, None);
            // 剛按結束又開：她還在想的那一輪照樣念
            n.mute = false;
            n.hears += 1;
        }
        let slips = Slips::default();
        let mic = self.chat_mic(w, &slips);
        *self.chat_slot(w) = Some(Chatting::new(Some(mic), slips, api));
        cx.notify();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            if !(this.update(cx, |r, cx| r.chat_tick(w, cx))).unwrap_or(false) {
                return;
            }
        })
        .detach();
    }

    /// 結束；`why` 是為什麼（按「結束」的不用說）。念到一半的停下來，還在寫的字照樣寫完
    pub(crate) fn chat_end(&mut self, w: With, why: Option<&str>, cx: &mut Context<Self>) {
        self.chat_log(w, "結束，關麥克風");
        // 拔了耳機才結束的：還沒開口的也不念
        self.ears_check(cx);
        // 丟掉就關麥克風
        let Some(c) = self.chat_slot(w).take() else {
            return;
        };
        match w {
            With::Natasha => {
                let n = &mut self.natasha;
                n.wait = false;
                if let Some(s) = &n.speaker {
                    // 念到一半才算叫她別念了。還沒開口的照樣念（#1253）
                    n.mute |= s.speaking();
                    s.stop();
                }
            }
            // 他自己按的：在講的課接著講。停著的、不是他按的：課停在這句，不會突然出聲
            With::Teacher => self.hand_chat_end(why.is_some() || c.paused(), cx),
        }
        if let Some(s) = self.chat_speaker(w) {
            s.pause(false);
        }
        if let Some(why) = why {
            self.chat_note(w, Some(why.to_owned()));
        }
        cx.notify();
    }

    /// 她在念、已經寫出字的時候按「換我說」：停下來、馬上聽
    fn chat_cut(&mut self, w: With, cx: &mut Context<Self>) {
        let on = self.chat_hers(w) == Hers::Speaking;
        match w {
            With::Natasha => self.natasha_hush(),
            With::Teacher => self.hand_stop(cx),
        }
        if let Some(c) = self.chat_slot(w) {
            c.turns.next();
            c.cut = on.then(Instant::now);
            c.stay.said(SystemTime::now());
        }
        cx.notify();
    }

    /// 說話鍵：正在一直聊就是「換我說」，回有沒有在聊
    pub(crate) fn chat_talk_key(&mut self, w: With, cx: &mut Context<Self>) -> bool {
        let on = self.chat_with(w).is_some();
        if on {
            self.chat_cut(w, cx);
        }
        on
    }

    /// 她現在在做什麼
    pub(crate) fn chat_hers(&self, w: With) -> Hers {
        let on = |s: &Speaker| s.speaking() && !s.paused();
        if self.chat_speaker(w).is_some_and(on) || w == With::Teacher && self.lecture_voiced() {
            return Hers::Speaking;
        }
        let waiting = match w {
            With::Natasha => self.natasha.waiting(),
            With::Teacher => self.classroom.seat.as_ref().is_some_and(|s| s.hand.asking),
        };
        if waiting {
            Hers::Thinking
        } else {
            Hers::Quiet
        }
    }

    /// 她在聽、想、講還是被插話：人物和聲波照同一個
    pub(crate) fn chat_state(&self, w: With) -> AvatarState {
        let (rec, hearing) = match (w, self.classroom.seat.as_ref()) {
            (With::Natasha, _) => (self.natasha.rec.is_some(), self.natasha.hearing),
            (With::Teacher, s) => {
                s.map_or((false, false), |s| (s.hand_rec.is_some(), s.hand_hearing))
            }
        };
        let chat = self.chat_with(w);
        let cut = |c: &Chatting| {
            c.cut
                .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
        };
        if chat.is_some_and(cut) {
            return AvatarState::Interrupted;
        }
        if rec || chat.is_some_and(Chatting::talking) {
            return AvatarState::Listening;
        }
        match self.chat_hers(w) {
            Hers::Speaking => AvatarState::Speaking,
            Hers::Thinking => AvatarState::Thinking,
            Hers::Quiet if hearing || chat.is_some_and(|c| c.turns.hearing()) => {
                AvatarState::Thinking
            }
            Hers::Quiet if chat.is_some_and(|c| c.mic.is_some()) => AvatarState::Listening,
            Hers::Quiet => AvatarState::Idle,
        }
    }

    /// 正在出聲的多大聲：她在念是她的，其他是麥克風
    pub(crate) fn chat_level(&self, w: With) -> f32 {
        if self.chat_hers(w) == Hers::Speaking {
            let k = if w == With::Natasha { MOUTH } else { 1. };
            return self.chat_speaker(w).map_or(0., Speaker::level) * k;
        }
        let rec = match w {
            With::Natasha => self.natasha.rec.as_ref(),
            With::Teacher => (self.classroom.seat.as_ref()).and_then(|s| s.hand_rec.as_ref()),
        };
        let chat = (self.chat_with(w)).and_then(|c| Some(c.mic.as_ref()?.level()));
        (rec.map(Recorder::level)).or(chat).unwrap_or(0.)
    }

    /// 人物背後的光：按著說話時全亮，他在講照麥克風，其他照她的聲音
    pub(crate) fn chat_glow(&self, w: With) -> f32 {
        let rec = match w {
            With::Natasha => self.natasha.rec.is_some(),
            With::Teacher => (self.classroom.seat.as_ref()).is_some_and(|s| s.hand_rec.is_some()),
        };
        let mic = (self.chat_with(w)).and_then(|c| c.mic.as_ref().filter(|m| m.talking()));
        if rec {
            1.
        } else if let Some(m) = mic {
            (m.level() * 6.).min(1.)
        } else {
            (self.chat_speaker(w).map_or(0., Speaker::level) * 6.).min(1.)
        }
    }

    /// 每 0.05 秒看一次麥克風那邊說什麼、該不該暫停；回 false 是結束了
    fn chat_tick(&mut self, w: With, cx: &mut Context<Self>) -> bool {
        let loud = self.others_loud(w);
        if let Some(c) = (self.chat_slot(w).as_mut()).filter(|c| loud && c.since.elapsed() > QUIET)
        {
            c.loud = Some(Instant::now());
        }
        let other = w == With::Natasha && self.natasha.elsewhere();
        // 切到自己電腦上的東西（natasha_api 是 None）、登出也不聽
        let there = !other && self.chat_api(w).is_some() && !voice::away(cx);
        let api = self.api.clone();
        let Some(c) = self.chat_slot(w) else {
            return false;
        };
        let there = there && !c.loud() && !c.seen.hidden();
        let same = api.is_some_and(|a| Arc::ptr_eq(&a, &c.api));
        match (c.stay).tick(SystemTime::now(), there, same) {
            Some(Move::End(why)) => self.chat_end(w, Some(why), cx),
            Some(Move::Pause) => self.chat_pause(w, cx),
            Some(Move::Resume) => self.chat_resume(w, cx),
            None => {}
        }
        let hers = self.chat_hers(w);
        let Some(c) = self.chat_with(w) else {
            return false;
        };
        let Some(mic) = &c.mic else { return true };
        mic.hers(hers);
        while let Some(said) = (self.chat_with(w))
            .and_then(|c| c.mic.as_ref())
            .and_then(Talk::next)
        {
            match said {
                Mic::Event(e) => self.chat_on(w, e, cx),
                Mic::Stopped(why) => {
                    // 一開就停的是這台沒麥克風、沒給權限：不要每問一句就再試一次、再說一次
                    self.chat_ended |=
                        (self.chat_with(w)).is_some_and(|c| c.since.elapsed() < QUIET);
                    self.chat_end(w, Some(&why), cx)
                }
            }
        }
        self.chat_mic_note(w);
        let (now, loud) = (self.chat_state(w), self.chat_level(w));
        // 斷斷續續、爆音是不是聲音來得慢，之後查得出來
        let gaps = self.chat_speaker(w).map_or(0, Speaker::gaps);
        if (self.chat_with(w)).is_some_and(|c| c.gaps.is_some_and(|n| gaps > n)) {
            self.chat_log(w, "念到一半等聲音");
        }
        let Some(c) = self.chat_slot(w) else {
            return false;
        };
        c.gaps = Some(gaps);
        let dt = c.at.elapsed().as_secs_f64();
        c.at = Instant::now();
        c.bars = *c.wave.step(now, loud, dt);
        cx.notify();
        true
    }

    /// 麥克風沒聲音就說是哪一支；插話關掉了也說一聲
    fn chat_mic_note(&mut self, w: With) {
        let Some(mic) = self.chat_with(w).and_then(|c| c.mic.as_ref()) else {
            return;
        };
        let (cannot, why, dead) = (mic.why().to_owned(), mic.dead_note(), mic.dead());
        // 系統說有沒有按到靜音：分得出是他按的，還是麥克風自己沒聲音
        let gone = match mic.muted() {
            Some(true) => "麥克風沒有聲音（按了靜音）",
            Some(false) => "麥克風沒有聲音（沒按靜音）",
            None => "麥克風沒有聲音",
        };
        if dead != (self.chat_noted(w) == Some(why.as_str())) {
            let now = ["麥克風又有聲音了", gone][usize::from(dead)];
            self.chat_log(w, now);
            self.chat_note(w, dead.then_some(why));
        }
        if let Some(say) = self.chat_with(w).and_then(|c| c.slips.note()) {
            self.chat_log(w, say);
            // 要多講幾個字才停的還插得了話，不算聽不到
            if say == FIRM {
                self.chat_note(w, Some(say.to_owned()));
            } else {
                self.chat_deaf(w, say.to_owned());
            }
        }
        // 這台減不掉喇叭的聲音：記一行說一次，聊天列留著
        if !cannot.is_empty()
            && (self.chat_with(w)).is_some_and(|c| c.why.as_deref() != Some(cannot.as_str()))
        {
            self.chat_log(w, &cannot);
            self.chat_deaf(w, cannot);
        }
    }

    /// 她停下來、接著念、改了停法時記一行（見 [`stops`]）
    fn chat_log(&self, w: With, what: &str) {
        let Some(c) = self.chat_with(w) else { return };
        let layer = match (c.slips.deaf(), c.slips.firm()) {
            (true, _) => "講完才聽",
            (_, true) => "確認才停",
            _ => "平常",
        };
        let (now, raw) = (c.mic.as_ref()).map_or((0., 0.), |m| (m.level(), m.raw()));
        stops::note(what, layer, now, raw);
    }

    /// 改成她講完才聽了，為什麼
    fn chat_deaf(&mut self, w: With, why: String) {
        if let Some(c) = self.chat_slot(w) {
            c.why = Some(why.clone().into());
        }
        self.chat_note(w, Some(why));
    }

    /// 暫停：麥克風關掉，錄到一半的、還在聽寫的都不要，她停在念到的地方
    fn chat_pause(&mut self, w: With, cx: &mut Context<Self>) {
        self.chat_log(w, "暫停，關麥克風");
        let topic = self.natasha.lines.topic().map(str::to_owned);
        let Some(c) = self.chat_slot(w) else { return };
        c.mic = None;
        c.topic = topic;
        c.turns.away();
        c.back = None;
        c.bars = [FLOOR; BARS];
        if let Some(s) = self.chat_speaker(w) {
            s.pause(true);
        }
        cx.notify();
    }

    /// 回來了：接著聽，她從停的地方接著念（他說過「等一下」的照樣停著）
    fn chat_resume(&mut self, w: With, cx: &mut Context<Self>) {
        let Some(c) = self.chat_with(w) else { return };
        if voice::ears() != c.ears {
            let why = "麥克風、耳機或喇叭換了，先結束了，要接著聊再按一次";
            return self.chat_end(w, Some(why), cx);
        }
        // 暫停時他去開會了：不自己把麥克風打開
        if common_voice_cpal::mic::others_listening() {
            return self.chat_end(w, Some(open_mic::BUSY_BACK), cx);
        }
        let mic = self.chat_mic(w, &c.slips);
        if let Some(c) = self.chat_slot(w) {
            c.back = Some(Instant::now());
            c.at = Instant::now();
            c.mic = Some(mic);
        }
        self.chat_log(w, "回來，開麥克風");
        self.chat_unhold(w);
        cx.notify();
    }

    /// 停著的從那裡接著念；他說過「等一下」的照樣停著
    fn chat_unhold(&self, w: With) {
        if let Some(s) = self.chat_speaker(w).filter(|_| !self.chat_waits(w)) {
            s.pause(false);
        }
    }

    /// 她這則已經寫出字了
    fn chat_wrote(&self, w: With) -> bool {
        match w {
            With::Natasha => !self.natasha.partial.is_empty(),
            With::Teacher => (self.classroom.seat.as_ref()).is_some_and(|s| s.hand.writing()),
        }
    }

    fn chat_on(&mut self, w: With, e: Event, cx: &mut Context<Self>) {
        let wrote = self.chat_wrote(w);
        let Some(c) = self.chat_slot(w) else { return };
        match c.turns.on_while(e, wrote) {
            Act::Listen(i) => self.chat_say(w, i, cx),
            Act::End(why) => self.chat_end(w, Some(&why), cx),
            // 他開口了：在念的馬上停，還沒念的先不念
            act => {
                if act == Act::Cut {
                    c.cut = Some(Instant::now());
                    self.chat_log(w, "停");
                }
                if let Some(s) = self.chat_speaker(w) {
                    s.pause(true);
                }
            }
        }
    }

    /// 第 `i` 次的聲音拿去聽寫，等他真的講完了才跟她說
    fn chat_say(&mut self, w: With, i: u32, cx: &mut Context<Self>) {
        let Some(api) = self.chat_api(w) else {
            return;
        };
        // 她剛念的兩句：聽到的是她自己就不要
        let hers = match w {
            With::Natasha => {
                let n = &self.natasha;
                last_two(&n.script, n.at.unwrap_or(0))
            }
            With::Teacher => self.teacher_words(),
        };
        let Some(c) = self.chat_slot(w) else { return };
        let Some(live) = c.mic.as_ref().map(|m| m.live.clone()) else {
            return;
        };
        // 問老師的是這張：聽寫回來前翻走了就不送（同按住說話）
        let page = move |r: &Root| {
            let s = (r.classroom.seat.as_ref()).filter(|_| w == With::Teacher);
            s.map(|s| s.hand.key.clone())
        };
        let key = page(self);
        let at = match w {
            With::Natasha => HearAt::natasha(self.seeing_of(false, cx)),
            With::Teacher => {
                HearAt::teacher((self.classroom.seat.as_ref()).and_then(|s| s.seen(None)))
            }
        };
        // 板子也是講完這一刻的，聽寫回來前又寫的不算
        let ink = self.ink_now(w, cx);
        cx.spawn(async move |this, cx| {
            let (a, l) = (api.clone(), live.clone());
            let got = (cx.background_executor())
                .spawn(async move { l.say_heard(i, &hers, |w| Ok(a.listen_live(w, &at)?)) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let moved = page(r) != key;
                // 暫停過、又開了一次的不是同一支：晚回來的不要
                let mine = |c: &&mut Chatting| {
                    (c.mic.as_ref()).is_some_and(|m| Arc::ptr_eq(&m.live, &live))
                };
                if r.chat_slot(w).as_mut().filter(mine).is_none() {
                    return;
                }
                if let Some(s) = live.sized(i) {
                    stops::heard(&s, &got);
                }
                r.ink_with(w, ink, cx, |r, cx| r.chat_got(w, got, moved, cx));
                cx.notify();
            });
        })
        .detach();
    }

    /// 聽寫回來了：停著的要接著念、送出去還是結束，由 [`Turns`] 說
    fn chat_got(&mut self, w: With, got: Said, moved: bool, cx: &mut Context<Self>) {
        if matches!(got, Said::Error { login: true, .. }) {
            return self.expired();
        }
        let waits = self.chat_waits(w);
        let moved = moved && matches!(got, Said::Text(_));
        if moved {
            self.chat_note(w, Some(MOVED.into()));
        }
        let Some(c) = self.chat_slot(w) else { return };
        if matches!(got, Said::Text(_) | Said::Hold) {
            c.stay.said(SystemTime::now());
        }
        let talking = c.talking();
        c.turns.keep(waits);
        for act in c.turns.got(if moved { Said::Drop } else { got }, talking) {
            match act {
                // 只是叫她等：一直停著（不從停的地方接著念），他下一句再接
                Act::Hold => match w {
                    With::Natasha => self.natasha_wait(cx),
                    With::Teacher => self.teacher_wait(cx),
                },
                // 不是在問她（一聲咳嗽、聽不出字）：從停的地方接著念
                Act::GoOn => {
                    self.chat_log(w, "接著念");
                    self.chat_unhold(w)
                }
                Act::Say(said) => self.chat_tell(w, said, cx),
                Act::Note(why) => self.chat_note(w, Some(why)),
                Act::End(why) => return self.chat_end(w, Some(&why), cx),
                // 停住和拿去聽寫在開口那邊做；沒列到的不用做事
                _ => {}
            }
        }
    }

    /// 用講的就是一句話，跟打字一樣；會改資料的照舊要在畫面上按
    fn chat_tell(&mut self, w: With, said: String, cx: &mut Context<Self>) {
        let Some(c) = self.chat_with(w) else { return };
        let (held, hearing) = (c.turns.holds(), c.turns.hearing());
        let told = match w {
            With::Natasha => self.natasha_tell(said.clone(), true, By::Button, cx),
            With::Teacher => self.hand_tell(said.clone(), true, By::Button, cx),
        };
        if told {
            return;
        }
        // 沒送成的留到輸入框，不用再說一次
        match w {
            With::Natasha => self.natasha.unsaid = Some(said),
            With::Teacher => self.classroom.unsaid = Some(said),
        }
        if !held && !hearing {
            self.chat_unhold(w);
        }
    }

    /// 那一列寫什麼、要不要出「換我說」
    fn chat_word(&self, w: With, c: &Chatting) -> (SharedString, bool) {
        let hers = self.chat_hers(w);
        let dead = c.mic.as_ref().is_some_and(Talk::dead);
        let other = w == With::Natasha && self.natasha.elsewhere();
        let wrote = self.chat_wrote(w);
        let she = w.she();
        match (&c.mic, hers) {
            (None, _) if other => ("暫停中".into(), false),
            (None, _) if c.loud() => ("有別的聲音在播，停了再聽".into(), false),
            (None, _) => (stay::PAUSED.into(), false),
            // 她在念也不能寫「開口就能插話」：開口她聽不到，給「換我說」（#1318）
            _ if dead => ("麥克風沒有聲音".into(), hers == Hers::Speaking),
            (Some(m), _) if m.talking() => ("在聽你說".into(), false),
            _ if c.turns.hearing() => ("在聽寫".into(), false),
            // 聽到「等一下」不回話：不寫出來就像沒聽到他（#1552）
            _ if self.chat_waits(w) => (HELD.into(), false),
            (Some(m), Hers::Speaking) if m.barge() && c.slips.firm() => {
                ("多講幾個字就能插話".into(), true)
            }
            (Some(m), Hers::Speaking) if m.barge() => (cut_word(m.unsure()).into(), true),
            (_, Hers::Speaking) => (format!("{she}講完再聽你說").into(), true),
            // 還沒寫出字時他直接講就好（兩句一起回），沒有可以停的，不出「換我說」
            (_, Hers::Thinking) => (w.thinking(wrote, self.natasha.live.as_ref()), wrote),
            _ if (c.back).is_some_and(|t| t.elapsed() < Duration::from_secs(3)) => {
                (stay::RESUMED.into(), false)
            }
            _ if (self.classroom.seat.as_ref()).is_some_and(|s| s.go_on.waiting()) => {
                ("換你說，沒有要問就接著講課".into(), false)
            }
            _ => ("換你說".into(), false),
        }
    }

    /// 一直聊的那一列（在輸入框上面，打字時也看得到）：現在輪到誰、換我說、結束
    pub(crate) fn chat_bar(
        &self,
        w: With,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let she = w.she();
        let c = self.chat_with(w)?;
        c.seen.mark();
        let hers = self.chat_hers(w);
        let dead = c.mic.as_ref().is_some_and(Talk::dead);
        let name = c.mic.as_ref().map_or("", Talk::name).to_owned();
        let other = w == With::Natasha && self.natasha.elsewhere();
        let (word, busy) = self.chat_word(w, c);
        let deaf = (c.why.clone())
            .filter(|_| hers == Hers::Speaking && c.mic.as_ref().is_some_and(|m| !m.barge()))
            // 上面那行正寫著同一句：一句話只寫一處
            .filter(|why| self.chat_noted(w) != Some(why.as_ref()));
        let live = matches!(
            self.chat_state(w),
            AvatarState::Listening | AvatarState::Speaking
        );
        let (bars, ink) = (c.bars, rgb(if live { t.accent } else { t.muted }));
        Some(
            (div().flex_1().min_w_0().flex().items_center().gap(px(6.)))
                .child(
                    (div().flex_none().w(px(63.)).h(px(24.)).flex())
                        .items_center()
                        .justify_between()
                        .children(bars.map(|b| {
                            (div().w(px(2.)).h(px((b * 24.).max(2.))))
                                .rounded(px(1.))
                                .bg(ink)
                        })),
                )
                .child(if c.mic.is_none() {
                    // 為什麼暫停要整句看得到：窄欄放不下就折成兩行
                    (div().min_w_0().line_clamp(2).text_size(tx(12.))).child(word)
                } else {
                    div().min_w_0().truncate().text_size(tx(14.)).child(word)
                })
                .child(
                    // 換你說的時候看得到是哪支麥克風在聽；她在念又不能插話，寫為什麼
                    (div().id("chat-mic").flex_1().min_w_0().truncate())
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .when(hers == Hers::Quiet && !dead, |d| {
                            let tip = format!("在用的麥克風：{name}");
                            d.child(name)
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        })
                        .when_some(deaf, |d, why| {
                            d.child(why.clone())
                                .tooltip(move |w, cx| Tooltip::new(why.clone()).build(w, cx))
                        }),
                )
                .when(dead, |d| {
                    d.children(voice::SOUND_SETTINGS.map(|u| {
                        (Button::new("chat-sound").small().ghost())
                            .label("聲音設定")
                            .tooltip("打開系統的聲音設定，換一支麥克風")
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(u)))
                    }))
                })
                .when(other, |d| {
                    d.child(
                        Button::new("chat-here")
                            .small()
                            .ghost()
                            .label("在這段接著聽")
                            .on_click(cx.listener(|r, _, _, _| {
                                let n = &mut r.natasha;
                                // 停著的是原本那串念到一半的：換了一段就不接著念
                                if let Some(s) = n.speaker.as_ref().filter(|s| s.paused()) {
                                    s.stop();
                                    s.pause(false);
                                    n.mute = true;
                                }
                                if let Some(c) = &mut n.chat {
                                    c.topic = n.lines.topic().map(str::to_owned);
                                    c.stay.said(SystemTime::now());
                                }
                            })),
                    )
                })
                .when(busy, |d| {
                    d.child(
                        Button::new("chat-cut")
                            .small()
                            .ghost()
                            .label("換我說")
                            .tooltip(format!("{she}先停下來，馬上聽你說"))
                            .on_click(cx.listener(move |r, _, _, cx| r.chat_cut(w, cx))),
                    )
                })
                .child(
                    Button::new("chat-end")
                        .small()
                        .primary()
                        .rounded(ButtonRounded::Size(px(16.)))
                        .label("結束")
                        .on_click(cx.listener(move |r, _, _, cx| r.chat_stop(w, cx))),
                )
                .into_any_element(),
        )
    }
}

/// 她在念時也聽的才把喇叭給麥克風那邊；這台還沒開就不給，她念完才聽
fn over(can: bool, her: Option<&Speaker>) -> Option<&Speaker> {
    her.filter(|_| can)
}

/// 念到第 `at` 句：那句和前一句
pub(crate) fn last_two(script: &[String], at: usize) -> String {
    let at = at.min(script.len());
    (script[at.saturating_sub(1)..].iter().take(2))
        .map(String::as_str)
        .collect()
}

/// 輸入列那條膠囊裡打字的一排；放什麼由呼叫端給
pub(crate) fn composer_row() -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .h(px(42.))
        .flex()
        .items_center()
        .gap(px(4.))
}

/// 輸入列那條膠囊（Natasha、上課共用）：在聊的時候上面多一排 `bar`（[`Root::chat_bar`]）；外面留多少邊由呼叫端給
pub(crate) fn composer(focused: bool, bar: Option<AnyElement>, row: Div, t: &Tokens) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_col()
        .children(bar.map(|b| {
            (div()
                .flex_none()
                .h(px(36.))
                .pl(px(14.))
                .pr(px(6.))
                .pt(px(4.)))
            .flex()
            .items_center()
            .child(b)
        }))
        .child(row)
        .rounded(px(22.))
        .bg(ui::tint(t.card, 0xf2))
        .border_1()
        .border_color(if focused {
            ui::tint(t.accent, 0x99)
        } else {
            ui::tint(t.fg, 0x14)
        })
        .shadow_md()
}

/// 膠囊最右邊那顆：有字是送出，空的是一直聊。按了做什麼由呼叫端接
pub(crate) fn composer_go(id: &'static str, send: bool, w: With) -> Button {
    let b = Button::new(id)
        .primary()
        .small()
        .rounded(ButtonRounded::Size(px(16.)))
        .size(px(32.));
    if send {
        b.icon(IconName::ArrowUp).tooltip("送出（Enter）")
    } else {
        b.icon(Lucide::AudioLines)
            .tooltip(format!("一直聊：不用按，講完{}就回", w.she()))
    }
}

/// 她在念、開口就停時寫的；麥克風全是 0（可能壞了，`unsure`）不能保證開口有用（#1318）
fn cut_word(unsure: bool) -> &'static str {
    match unsure {
        true => "開口沒停就按「換我說」",
        false => "開口就能插話",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{offline, root, what};

    #[test]
    fn voice_bar_follows_claim() {
        let mut l: Live = serde_json::from_str(r#"{"status":"pending"}"#).unwrap();
        let voice = |live| With::Natasha.thinking(false, live);
        assert_eq!(voice(Some(&l)).as_ref(), "在叫她…");
        assert_eq!(voice(None).as_ref(), "送出中…");
        assert_eq!(With::Teacher.thinking(false, Some(&l)).as_ref(), "老師在想");
        assert_eq!(With::Natasha.thinking(true, Some(&l)).as_ref(), "她在想");
        l.status = "running".into();
        assert_eq!(With::Natasha.thinking(false, Some(&l)).as_ref(), "她在想…");
        for status in ["missing", "cancelled", "failed", "done"] {
            l.status = status.into();
            assert!(!With::Natasha.thinking(false, Some(&l)).contains("在想"));
        }
    }

    /// 一直聊著（麥克風關著的暫停也算），跟 Natasha 或跟老師：不自己重開；按了結束就不擋
    #[gpui_kit::test]
    fn an_open_chat_keeps_it_open(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        offline(&r, cx);
        for (w, why) in [
            (With::Natasha, "Natasha 在聊、在回或在念"),
            (With::Teacher, "老師在講、在答或在聽"),
        ] {
            r.update(cx, |r, _| {
                let api = r.api.clone().unwrap();
                *r.chat_slot(w) = Some(Chatting::new(None, Slips::default(), api));
            });
            assert_eq!(what(&r, cx), Some(why));
            r.update(cx, |r, _| *r.chat_slot(w) = None);
            assert_eq!(what(&r, cx), None, "{w:?}：結束了");
        }
    }

    // mutation：unsure 不看 → 麥克風可能壞了還保證「開口就能插話」
    #[test]
    fn 麥克風全是零時不保證開口就能插話() {
        assert_ne!(cut_word(true), cut_word(false));
        assert!(!cut_word(true).contains("就能插話") && cut_word(true).contains("換我說"));
    }

    // mutation：over 不看 can → 沒量過的系統也邊念邊聽，會被自己的聲音打斷
    #[test]
    fn 沒開插話的系統不把喇叭給麥克風() {
        let her = Speaker::new(Box::new(|_, _| Err(None)), true);
        assert!(over(false, Some(&her)).is_none());
        assert!(over(true, Some(&her)).is_some());
        assert_eq!(voice::can_barge(), cfg!(target_os = "macos"));
    }

    #[test]
    fn 她剛念的兩句() {
        let s = ["一。".to_owned(), "二。".to_owned(), "三。".to_owned()];
        assert_eq!(last_two(&s, 0), "一。二。");
        assert_eq!(last_two(&s, 2), "二。三。");
        assert_eq!(last_two(&s, 9), "三。");
        assert_eq!(last_two(&[], 3), "");
    }
}
