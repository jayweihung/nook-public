//! 換頁接著聊（#1197、#1196）：剛才幾頁說的話照順序併成一條，換頁的地方插一行在看什麼。
//! 她記得多少是後端帶的；這裡只管畫面，不連網、不存檔。

use std::collections::HashMap;

use crate::{Ask, Do, Face, Fail, Got, Line, Next, Talk};

/// 多久以前在別頁說的不再接（跟後端帶給她的一樣長）
pub const KEEP_MS: i64 = 30 * 60_000;

/// 在哪頁：`topic` 是後端那串的名字，`title` 是給人看的「2330 K 線」。
/// `carry`：這頁說的話到別頁還看不看得到（持股、日報不行）
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub topic: String,
    pub title: String,
    pub carry: bool,
    /// 這頁也不接別頁的（日報）
    pub alone: bool,
}

#[derive(Debug, Clone)]
struct Said {
    at: Place,
    id: i64,
    when: i64,
}

/// 這次開 App 說過的每一句在哪頁
#[derive(Debug, Clone, Default)]
pub struct Trail {
    said: Vec<Said>,
}

/// 畫面上由上到下的一項
#[derive(Debug, PartialEq)]
pub enum Item<'a> {
    /// 換了一頁：「現在在看：…」
    Mark(&'a str),
    Line(&'a Line),
    /// 他剛按送出、還在路上的
    Sending(&'a Ask),
    /// 她正在寫的：寫到的字、下面那行小字
    Writing(String, String),
}

/// 這次開 App 的每一串。畫面每次畫叫 [`Chats::look`]，回來的每一串跑一個迴圈：`next` 說做什麼、在背景跑、
/// 結果交回 `got`；跑的時候迴圈不停下來等（送出、停下才插得進去），每 [`crate::typing::TICK_MS`] 叫一次 `grow`。
/// 登出、換帳號整個換成新的
#[derive(Debug, Clone, Default)]
pub struct Chats {
    talks: HashMap<String, Talk>,
    trail: Trail,
    /// 每一串最後那句是在哪頁說的
    asked: HashMap<String, Place>,
    /// 最後送成功的那句（id、字）
    sent: (i64, String),
}

impl Chats {
    fn topics(&self, here: &Place, now: i64) -> Vec<String> {
        let mut on = self.trail.topics(here, now);
        on.push(here.topic.clone());
        on
    }

    /// 畫面在 `here`、開著：回要跑迴圈的那幾串。其他頁的收起來（她在寫的照樣收完尾）
    pub fn look(&mut self, here: &Place, now: i64) -> Vec<String> {
        let mut on = self.topics(here, now);
        for (t, c) in &mut self.talks {
            if !on.contains(t) {
                c.close();
            }
        }
        on.retain(|t| {
            let c = self.talks.entry(t.clone()).or_default();
            c.look(now) || c.sending().is_some()
        });
        on
    }

    pub fn close(&mut self) {
        self.talks.values_mut().for_each(Talk::close);
    }

    /// 在 `here` 送一句；上一句還在送就不收。只是叫她等一下的（[`crate::hold_only`]）不送：她停下，輸入框照樣清掉
    pub fn say(&mut self, here: &Place, a: Ask) -> bool {
        if crate::hold_only(a.text()) {
            self.stop();
            // 沒有後端給的 id：用負的，跟上一次的不一樣就好
            self.sent = (-self.sent.0.abs() - 1, a.text().to_owned());
            return true;
        }
        let ok = self.talks.entry(here.topic.clone()).or_default().say(a);
        if ok {
            // 她正在別頁那串開口：一樣打斷
            self.talks.values_mut().for_each(Talk::cut_in);
            self.asked.insert(here.topic.clone(), here.clone());
        }
        ok
    }

    /// 停下她正在回的（她一次只回一句，不管是哪頁問的）
    pub fn stop(&mut self) {
        self.talks.values_mut().for_each(Talk::stop);
    }

    /// 見 [`Talk::soon`]
    pub fn soon(&mut self, here: &Place, now: i64) {
        if let Some(c) = self.talks.get_mut(&here.topic) {
            c.soon(now);
        }
    }

    pub fn retry(&mut self) {
        self.talks.values_mut().for_each(Talk::retry);
    }

    pub fn next(&mut self, topic: &str, now: i64) -> Next {
        self.talks
            .get_mut(topic)
            .map_or(Next::Idle, |c| c.next(now))
    }

    pub fn got(&mut self, topic: &str, seq: u32, what: &Do, got: Result<Got, Fail>, now: i64) {
        let Some(c) = self.talks.get_mut(topic) else {
            return;
        };
        let was = c.sent();
        c.got(seq, what, got, now);
        if let (true, Some(at)) = (c.sent() != was, self.asked.get(topic)) {
            self.trail.said(at, c.sent(), now);
            let line = c.lines().iter().find(|l| l.id == c.sent());
            self.sent = (c.sent(), line.map_or(String::new(), |l| l.body.clone()));
        }
    }

    /// 最後送成功的那句（id、字），不管在哪頁說的：畫面看到 id 變了就清輸入框（框裡還是這些字才清）
    pub fn sent(&self) -> (i64, &str) {
        (self.sent.0, &self.sent.1)
    }

    /// 要念出來的那則（[`Talk::reply`]）和它在哪一串：他最後問的那句的
    pub fn reply(&self) -> Option<(&str, i64, &str, bool)> {
        let (t, c) = (self.talks.iter()).find(|(_, c)| c.sent() > 0 && c.sent() == self.sent.0)?;
        c.reply().map(|(of, text, done)| (&**t, of, text, done))
    }

    /// 她寫到手寫板上的（[`Talk::board`]）：他最後問的那句的，不管在哪頁
    pub fn board(&self) -> Option<&serde_json::Value> {
        (self.talks.values())
            .find(|c| c.sent() > 0 && c.sent() == self.sent.0)?
            .board()
    }

    /// 字長出來一點；回要不要重畫
    pub fn grow(&mut self, now: i64) -> bool {
        (self.talks.values_mut()).fold(false, |more, c| c.grow(now) | more)
    }

    /// 這頁自己那串
    pub fn talk(&self, here: &Place) -> Option<&Talk> {
        self.talks.get(&here.topic)
    }

    fn on<'a>(&'a self, here: &Place, now: i64) -> impl Iterator<Item = &'a Talk> {
        (self.topics(here, now).into_iter().rev()).filter_map(|t| self.talks.get(&t))
    }

    /// 畫面上由上到下
    pub fn view<'a>(&'a self, here: &'a Place, now: i64) -> Vec<Item<'a>> {
        let mut out = self.trail.view(here, now, |t| self.talks.get(t));
        if let Some(c) = self.talk(here) {
            out.extend(c.sending().map(Item::Sending));
            out.extend(c.writing().map(|(t, d)| Item::Writing(t, d)));
        }
        out
    }

    /// 她正在回畫面上的哪一句（那顆鈕是「停下」）
    pub fn writing(&self, here: &Place, now: i64) -> bool {
        self.on(here, now).any(|c| c.writing().is_some())
    }

    /// 人物現在的樣子：畫面上哪一串在動就照哪一串
    pub fn face(&self, here: &Place, now: i64) -> Face {
        (self.on(here, now).map(Talk::face))
            .find(|f| *f != Face::Idle)
            .unwrap_or_default()
    }

    pub fn stopping(&self) -> bool {
        self.talks.values().any(Talk::stopping)
    }

    /// 對話下面那句：這頁的先，再來是剛才那幾頁的（她沒回成）
    pub fn note(&self, here: &Place, now: i64) -> Option<&str> {
        self.on(here, now).find_map(Talk::note)
    }
}

impl Trail {
    /// 送成功一句（[`Talk::sent`] 變了）
    pub fn said(&mut self, at: &Place, id: i64, now: i64) {
        self.said.retain(|s| now - s.when < KEEP_MS && s.id != id);
        self.said.push(Said {
            at: at.clone(),
            id,
            when: now,
        });
    }

    fn others<'a>(&'a self, here: &'a Place, now: i64) -> impl Iterator<Item = &'a Said> {
        self.said.iter().filter(move |s| {
            !here.alone && s.at.carry && s.at.topic != here.topic && now - s.when < KEEP_MS
        })
    }

    /// 除了這頁，畫面上還接著哪幾串（要一起讀新）
    pub fn topics(&self, here: &Place, now: i64) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for s in self.others(here, now) {
            if !out.contains(&s.at.topic) {
                out.push(s.at.topic.clone());
            }
        }
        out
    }

    /// 這頁的整條對話。剛才沒在別頁說過就只有這一串
    pub fn view<'a>(
        &'a self,
        here: &'a Place,
        now: i64,
        talk: impl Fn(&str) -> Option<&'a Talk>,
    ) -> Vec<Item<'a>> {
        let mine = talk(&here.topic).map_or(&[][..], Talk::lines);
        let topics = self.topics(here, now);
        let Some(from) = self.others(here, now).map(|s| s.id).min() else {
            return mine.iter().map(Item::Line).collect();
        };
        // 這一串更早以前的在最上面；從第一句帶過來的開始，幾串照編號排在一起
        let cut = mine.partition_point(|l| l.id < from);
        let mut out: Vec<Item> = mine[..cut].iter().map(Item::Line).collect();
        let mut lines: Vec<(&str, &Line)> =
            (mine[cut..].iter()).map(|l| (&*here.topic, l)).collect();
        let mut writing = Vec::new();
        for t in &topics {
            let Some(c) = talk(t) else { continue };
            let first = self.others(here, now).filter(|s| s.at.topic == *t);
            let first = first.map(|s| s.id).min().unwrap_or(i64::MAX);
            let new = c.lines().iter().filter(|l| l.id >= first);
            lines.extend(new.map(|l| (&**t, l)));
            writing.extend(c.writing().map(|w| (&**t, w)));
        }
        lines.sort_by_key(|(_, l)| l.id);
        let title = |t: &str, id: i64| {
            let mut s = (self.said.iter()).filter(|s| s.at.topic == t);
            // 同一串換過分頁：照說那句時的
            let s = s.rfind(|s| s.id <= id);
            s.map_or(&*here.title, |s| &*s.at.title)
        };
        let mut at: Option<&str> = None;
        for (t, l) in lines {
            if at != Some(t) {
                out.push(Item::Mark(title(t, l.id)));
                at = Some(t);
            }
            out.push(Item::Line(l));
        }
        for (t, (words, doing)) in writing {
            if at != Some(t) {
                out.push(Item::Mark(title(t, i64::MAX)));
                at = Some(t);
            }
            out.push(Item::Writing(words, doing));
        }
        if at != Some(&here.topic) {
            out.push(Item::Mark(&here.title));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Do, Next};
    use serde_json::json;
    use std::collections::HashMap;

    fn place(topic: &str, title: &str) -> Place {
        Place {
            topic: topic.into(),
            title: title.into(),
            carry: true,
            alone: false,
        }
    }

    /// 讀到這幾則（單數是我、雙數是她）；`live`：她還在回
    fn talk(ids: &[i64], live: bool) -> Talk {
        let mut t = Talk::default();
        t.look(0);
        let Next::Do(n, what) = t.next(0) else {
            panic!()
        };
        let who = |i: i64| if i % 2 == 0 { "manager.chief" } else { "me" };
        let chat: Vec<_> = (ids.iter())
            .map(|&i| json!({"id": i, "from": who(i), "body": format!("第{i}則")}))
            .collect();
        let v = json!({"chat": chat, "live": live.then(|| json!({"job": 9}))});
        t.got(n, &what, Ok(Do::Load.read(v).unwrap()), 0);
        t
    }

    fn words(v: Vec<Item>) -> Vec<String> {
        (v.into_iter())
            .map(|i| match i {
                Item::Mark(t) => format!("＝{t}"),
                Item::Line(l) => l.id.to_string(),
                Item::Writing(_, d) => d,
                Item::Sending(a) => format!("送：{}", a.text()),
            })
            .collect()
    }

    fn show(t: &Trail, here: &Place, now: i64, all: &HashMap<&str, Talk>) -> Vec<String> {
        words(t.view(here, now, |k| all.get(k)))
    }

    #[test]
    fn talk_follows_across_pages_in_order_with_a_line_where_the_page_changed() {
        let (tsmc, board) = (place("s", "2330 K 線"), place("o", "大盤"));
        let mut t = Trail::default();
        let mut all = HashMap::from([
            ("s", talk(&[1, 2, 11, 12], false)),
            ("o", talk(&[3, 4], false)),
        ]);
        assert_eq!(show(&t, &board, 0, &all), ["3", "4"], "沒在別頁說過");
        t.said(&tsmc, 11, 1000);
        assert_eq!(show(&t, &tsmc, 1000, &all), ["1", "2", "11", "12"]);
        // 換到大盤：這串的舊話在上面，剛才那兩則接著，再寫現在在看哪
        assert_eq!(
            show(&t, &board, 2000, &all),
            ["3", "4", "＝2330 K 線", "11", "12", "＝大盤"]
        );
        t.said(&board, 13, 3000);
        all.insert("o", talk(&[3, 4, 13, 14], false));
        let both = ["＝2330 K 線", "11", "12", "＝大盤", "13", "14"];
        assert_eq!(show(&t, &board, 3000, &all)[2..], both);
        // 換回來：這串從頭到剛才，後面是大盤那兩則
        assert_eq!(
            show(&t, &tsmc, 3000, &all),
            ["1", "2", "11", "12", "＝大盤", "13", "14", "＝2330 K 線"]
        );
        // 半小時後大盤那段還在、2330 那段不接了
        assert_eq!(
            show(&t, &board, 1000 + KEEP_MS, &all),
            ["3", "4", "13", "14"]
        );
    }

    #[test]
    fn private_pages_never_show_up_elsewhere_and_the_report_stands_alone() {
        let tsmc = place("s", "2330");
        let hold = Place {
            carry: false,
            ..place("h", "持股")
        };
        let day = Place {
            carry: false,
            alone: true,
            ..place("d", "日報")
        };
        let all = HashMap::from([
            ("s", talk(&[1, 2], false)),
            ("h", talk(&[3, 4], false)),
            ("d", talk(&[5, 6], false)),
        ]);
        let mut t = Trail::default();
        for (p, id) in [(&tsmc, 1), (&hold, 3), (&day, 5)] {
            t.said(p, id, 0);
        }
        assert_eq!(show(&t, &tsmc, 0, &all), ["1", "2"]);
        assert_eq!(
            show(&t, &hold, 0, &all),
            ["＝2330", "1", "2", "＝持股", "3", "4"]
        );
        assert_eq!(show(&t, &day, 0, &all), ["5", "6"]);
        assert!(t.topics(&tsmc, 0).is_empty() && t.topics(&day, 0).is_empty());
        assert_eq!(t.topics(&hold, 0), ["s"]);
    }

    #[test]
    fn she_keeps_writing_after_the_page_changed() {
        let (a, b) = (place("a", "消息"), place("b", "大盤"));
        let mut t = Trail::default();
        t.said(&a, 1, 0);
        let all = HashMap::from([("a", talk(&[1], true))]);
        assert_eq!(show(&t, &b, 0, &all), ["＝消息", "1", "在想…", "＝大盤"]);
    }

    /// 同一串換分頁再問：標題照說那句時的
    #[test]
    fn the_mark_names_the_tab_he_asked_from() {
        let mut t = Trail::default();
        t.said(&place("s", "2330 K 線"), 1, 0);
        t.said(&place("s", "2330 籌碼"), 3, 0);
        let all = HashMap::from([("s", talk(&[1, 2, 3, 4], false))]);
        let b = place("b", "大盤");
        assert_eq!(
            show(&t, &b, 0, &all),
            ["＝2330 K 線", "1", "2", "3", "4", "＝大盤"]
        );
        t.said(&place("b", "大盤"), 5, 0);
        let all = HashMap::from([
            ("s", talk(&[1, 2, 7, 8], false)),
            ("b", talk(&[5, 6], false)),
        ]);
        t.said(&place("s", "2330 籌碼"), 7, 0);
        assert_eq!(
            show(&t, &b, 0, &all),
            [
                "＝2330 K 線",
                "1",
                "2",
                "＝大盤",
                "5",
                "6",
                "＝2330 籌碼",
                "7",
                "8",
                "＝大盤"
            ]
        );
    }

    fn run(c: &mut Chats, t: &str, now: i64, reply: serde_json::Value) -> Do {
        let Next::Do(n, what) = c.next(t, now) else {
            panic!("沒事做")
        };
        c.got(t, n, &what, Ok(what.read(reply).unwrap()), now);
        what
    }

    /// 她在寫時打「等一下」：她停下，不送、多不出一則，輸入框清得掉；沒在寫時打也不送。後面接著問的照常送
    #[test]
    fn wait_stops_her_and_is_not_sent() {
        let a = place("a", "消息");
        let say = |c: &mut Chats, t: &str| c.say(&a, Ask::new(t, Some("一段新聞")).unwrap());
        let mut c = Chats::default();
        c.look(&a, 0);
        run(&mut c, "a", 0, json!({"chat": [], "live": null}));
        say(&mut c, "怎麼了？");
        run(&mut c, "a", 0, json!({"id": 1, "job": 9}));
        assert!(say(&mut c, "等一下"));
        assert!(c.stopping() && c.talk(&a).unwrap().sending().is_none());
        assert_eq!(c.sent(), (-2, "等一下"));
        assert_eq!(run(&mut c, "a", 10, json!({})), Do::Stop(9));
        assert!(say(&mut c, "等一下"));
        assert!(!c.stopping() && c.talk(&a).unwrap().sending().is_none());
        assert_eq!(c.sent(), (-3, "等一下"), "再打一次也清得掉");
        assert!(say(&mut c, "等一下，為什麼跌"));
        assert!(c.talk(&a).unwrap().sending().is_some());
    }

    /// 一頁問、換頁、停下：她在別頁還沒回完也看得到、停得了
    #[test]
    fn one_conversation_over_two_pages() {
        let (a, b) = (place("a", "消息"), place("b", "大盤"));
        let mut c = Chats::default();
        assert_eq!(c.look(&a, 0), ["a"]);
        run(&mut c, "a", 0, json!({"chat": [], "live": null}));
        assert!(c.look(&a, 0).is_empty(), "讀過了就不跑");
        assert!(c.say(&a, Ask::new("怎麼了？", None).unwrap()));
        assert_eq!(c.look(&a, 0), ["a"]);
        assert_eq!(words(c.view(&a, 0)), ["送：怎麼了？"]);
        assert_eq!(c.sent(), (0, ""));
        run(&mut c, "a", 0, json!({"id": 1, "job": 9}));
        assert_eq!(c.sent(), (1, "怎麼了？"));
        // 換頁：剛才那串接在上面，兩串都要讀
        assert_eq!(c.look(&b, 10), ["a", "b"]);
        assert_eq!(words(c.view(&b, 10)), ["＝消息", "1", "在想…", "＝大盤"]);
        assert!(c.writing(&b, 10) && !c.stopping());
        c.stop();
        assert!(c.stopping());
        assert_eq!(run(&mut c, "a", 10, json!({})), Do::Stop(9));
        assert!(!c.writing(&b, 10));
        // 沒有這串：迴圈結束
        assert_eq!(c.next("x", 0), Next::Idle);
    }

    /// 在這頁帶著板子問，換頁、別頁又問：她寫到板上的只認最後問的那句
    #[test]
    fn the_board_follows_the_last_question_across_pages() {
        let (a, b) = (place("a", "消息"), place("b", "大盤"));
        let ink = |s: &str| json!({"id": s, "marks": []});
        let mut c = Chats::default();
        assert_eq!(c.board(), None);
        for (p, job) in [(&a, 9), (&b, 10)] {
            c.look(p, 0);
            run(&mut c, &p.topic, 0, json!({"chat": [], "live": null}));
            c.say(p, Ask::new("看", None).unwrap().with_board(1));
            run(&mut c, &p.topic, 0, json!({"id": job, "job": job}));
            assert_eq!(c.board(), None);
            run(
                &mut c,
                &p.topic,
                0,
                json!({"chat": [], "live": {"job": job}}),
            );
            let l = json!({"status": "running", "partial": "", "board": ink(&p.topic)});
            run(&mut c, &p.topic, 0, l);
            assert_eq!(c.board(), Some(&ink(&p.topic)));
        }
    }

    /// 有他的錢的頁：她在那裡回的，別頁不露
    #[test]
    fn a_private_answer_is_not_shown_elsewhere() {
        let b = place("b", "大盤");
        let hold = Place {
            carry: false,
            ..place("h", "持股")
        };
        let mut c = Chats::default();
        c.say(&hold, Ask::new("這檔？", None).unwrap());
        run(&mut c, "h", 0, json!({"id": 1, "job": 9}));
        assert_eq!(c.look(&b, 0), ["b"]);
        assert!(c.view(&b, 0).is_empty() && !c.writing(&b, 0) && c.note(&b, 0).is_none());
        assert!(c.writing(&hold, 0));
    }
}
