//! 測試用（debug build、`NOOK_TRACE=1`）：問了之後畫面上看得到什麼，變了就印一行。
//! 出版前的檢查照它判斷：字是不是一點一點長、等的時候有沒有說明、有沒有聲音（#1253）。

use std::time::Duration;

use gpui_kit::Context;
use nook_core::natasha::{Line, Live};
use nook_core::open_mic::By;

use super::{chat::With, prep_secs};
use crate::{Root, Section};

impl Root {
    pub(crate) fn trace_start(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("NOOK_TRACE").is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut last = [const { String::new() }; 5];
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let Ok(now) = this.update(cx, |r, _| {
                    [
                        r.trace_hers(),
                        r.trace_hand(),
                        r.trace_barge(With::Natasha),
                        r.trace_barge(With::Teacher),
                        r.trace_below(),
                    ]
                }) else {
                    return;
                };
                for (was, now) in last.iter_mut().zip(now) {
                    if !now.is_empty() && *was != now {
                        eprintln!("TRACE {now}");
                    }
                    *was = now;
                }
            }
        })
        .detach();
    }

    /// 測試的一步 `do:<哪個鈕>`：叫那顆鈕按下去叫的那支，版面改了位置檢查照樣能跑
    pub(crate) fn trace_do(&mut self, what: &str, cx: &mut Context<Self>) {
        let (what, arg) = what.split_once(':').unwrap_or((what, ""));
        match what {
            // 右欄收著的頁先打開，跟真的要打字一樣
            "ask" => {
                self.natasha_show();
                self.natasha_open(cx);
                self.natasha_tell(arg.to_owned(), false, By::Type, cx);
            }
            "card" => self.card_do(arg, cx),
            // 他自己按開她那欄（上課、放大也是同一支）
            "open" => {
                self.natasha_open = false;
                self.natasha_toggle(cx);
            }
            // 選了對話裡的字按「講解」
            "pick" => self.natasha_ask(arg.to_owned(), cx),
            "talk" => self.natasha_talk_down(cx),
            "talk-go" => self.natasha_talk_go(cx),
            "chat" => self.chat_press(With::Natasha, cx),
            "chat-end" => self.chat_stop(With::Natasha, cx),
            "book" => self.natasha_explain_book("測試的一段".into(), cx),
            "line" => self.natasha_explain_line(cx),
            "three" => {
                let row = serde_json::json!({ "topic": "測試的一則" });
                if let Ok(row) = serde_json::from_value(row) {
                    self.natasha_three(&row, cx);
                }
            }
            "wiki" => self.natasha_explain_wiki(String::new(), cx),
            "chip" => self.natasha_explain_chip(cx),
            "llm" => self.natasha_ask_chip(self.llm.desk.ask().into(), cx),
            "notes" => self.natasha_notes(cx),
            "loud" =>
            {
                #[cfg(debug_assertions)]
                if let Some(c) = &mut self.natasha.chat {
                    c.trace_loud();
                }
            }
            "wiki-page" => self.go(Section::Wiki, cx),
            // 教室首頁按「上課」
            "enter" => self.enter_seat(arg.to_owned(), cx),
            "seat" => drop(self.hand_tell(arg.to_owned(), false, true, By::Type, cx)),
            "seat-more" => self.hand_ask(arg.to_owned(), cx),
            "seat-talk" => self.hand_talk_down(cx),
            "seat-talk-go" => self.hand_talk_go(cx),
            "seat-chat" => self.chat_press(With::Teacher, cx),
            "seat-chat-end" => self.chat_stop(With::Teacher, cx),
            // 暫停時換了耳機：麥克風本來就關著，聊天還留著
            "swap" => crate::voice::unplug(),
            // 耳機拔了：真的麥克風會停，聊天跟著結束
            "unplug" => {
                crate::voice::unplug();
                let why = Some("麥克風換了，先結束聊天了");
                self.chat_end(With::Natasha, why, cx);
                self.chat_end(With::Teacher, why, cx);
            }
            _ => eprintln!("TRACE 不認得 do:{what}"),
        }
    }

    /// 她那欄最下面還有多少沒看到（#1260：念完了卻停在半路，結尾看不到）
    fn trace_below(&self) -> String {
        let s = &self.natasha.scroll;
        let below = f32::from(s.max_offset().y + s.offset().y).round();
        format!("捲 她 下面={below} 自己捲走={}", self.natasha.away)
    }

    fn trace_hers(&self) -> String {
        let n = &self.natasha;
        let (mut at, mut all) = (n.typed, n.partial.len());
        let mut wait = String::new();
        if n.partial.is_empty() {
            if n.waiting() {
                let secs = n.asked.map_or(0, |t| t.elapsed().as_secs());
                wait = Live::waiting(n.live.as_ref(), secs);
                (at, all) = (0, 0);
            } else {
                let body = (nook_core::natasha::last_said(n.lines.lines()).filter(|l| l.hers()))
                    .map_or(0, |l: &Line| l.body.len());
                (at, all) = (n.tail.as_ref().map_or(body, |t| t.1), body);
            }
        }
        let (note, say) = (n.note.as_deref().unwrap_or(""), n.at.map_or(0, |i| i + 1));
        let prep = prep_secs(n.prep).unwrap_or(0);
        format!(
            "她 字={at}/{all} 念={say}/{} 聲音等={prep} 等={wait} 註={note}",
            n.script.len()
        )
    }

    fn trace_hand(&self) -> String {
        let Some(s) = &self.classroom.seat else {
            return String::new();
        };
        let Some(a) = s.hand.asks.last() else {
            return String::new();
        };
        let now = crate::hand::now_ms() as i64;
        let (words, all) = (a.words(now), a.answer.as_ref().map_or(0, String::len));
        let (at, wait) = if a.waiting() {
            (0, words.as_str())
        } else {
            (words.len(), "")
        };
        let note = (s.hand.note.as_deref())
            .or(self.classroom.mute.as_deref())
            .unwrap_or("");
        let say = if s.answering { s.answer_at + 1 } else { 0 };
        let prep = prep_secs(s.answer_prep).unwrap_or(0);
        format!(
            "老師 字={at}/{all} 念={say}/{} 聲音等={prep} 等={wait} 註={note}",
            s.answer.len()
        )
    }
}
