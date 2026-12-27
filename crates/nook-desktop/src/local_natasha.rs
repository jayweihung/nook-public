//! 看「這台電腦」的 Wiki 時的 Natasha 欄（#921）：問題交給同一台 Herdr 裡只讀的「本機 Natasha」（或本機老師），
//! 回答從它的對話紀錄讀回來。這個畫面手上沒有連後端的東西；找格、送、讀都在 nook_herdr。
//! 對話只留在記憶體，關掉就沒了。crates/nook-core/tests/local_wiki.rs 檢查這個檔沒有連後端。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::base::{ElementExt as _, TextSelection};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, IconName, Sizable};
use gpui_kit::{
    div, prelude::*, rgb, AnyElement, ClipboardItem, Context, Entity, ScrollHandle, SharedString,
    Subscription, Task, Window,
};
use nook_core::wiki;
use nook_herdr::{ask, Asked, Herdr, Question, Role, Said, Stop, Watch};
use nook_local::origin::Origins;
use nook_local::{synced, Index};

use crate::local_say::{self, Now, Voice};
use crate::local_wiki::LocalWiki;
use crate::natasha::Pane;
use crate::theme::{self, px, tx, Tokens};
use crate::wiki::{Body, Figs, Maths};
use crate::Root;

/// 多久看一次寫到哪
const EVERY: Duration = Duration::from_secs(1);
/// 它沒在寫、紀錄也沒動，等多久就請使用者自己去看
const GIVE_UP: Duration = Duration::from_secs(180);
/// 它一直在寫，最多等多久
const LONGEST: Duration = Duration::from_secs(15 * 60);
const LOST: &str = "讀不到它的回答，到 Herdr 那一格看";
const LONG: &str = "等太久先不等了，到 Herdr 那一格看";
const ASKS: &str = "它停下來在問你，到 Herdr 那一格按";
/// 從紀錄猜的：Herdr 沒說它停下來
const MAYBE: &str = "它可能停下來在問你（要不要讓它讀一個檔），到 Herdr 那一格看一下";
const CUT: &str = "這題在 Herdr 那一格被中斷了，沒有寫完";

/// 一次問答
struct Turn {
    ask: SharedString,
    /// 帶了哪段選起來的字（只給畫面看，前面一小段）
    picked: Option<SharedString>,
    said: Option<Shown>,
}

/// 排好的回答
struct Shown {
    sections: Vec<wiki::Section>,
    figs: Figs,
    maths: Arc<Maths>,
    /// 要念的字
    script: String,
}

/// 正在念的那則；丟掉就停
struct Reading {
    turn: usize,
    voice: Voice,
    _watch: Task<()>,
}

/// 照本機 Wiki 的排法；圖只畫回答裡自己畫的，檔案和外站的都不拿。畫圖會等好幾秒，背景叫
fn lay_out(text: &str, idx: &Index, from: &Origins, slug: &str) -> Shown {
    let (md, figs, maths) = wiki::prepare(text, &idx.targets(text, ""), &HashMap::new());
    let md = from.mark(slug, &md);
    Shown {
        script: nook_core::say::script(&md),
        sections: wiki::sections(&md),
        figs: Figs::new(figs),
        maths: Maths::new(maths),
    }
}

/// 沒送出去的：問題、選的字
type Unsent = (String, String);

pub(crate) struct LocalNatasha {
    wiki: Entity<LocalWiki>,
    root: Option<PathBuf>,
    turns: Vec<Turn>,
    input: Option<(Entity<InputState>, Subscription)>,
    who: Option<Role>,
    note: Option<SharedString>,
    unsent: Option<Unsent>,
    /// 沒送是因為這台接著別台
    linked: bool,
    /// 使用者說這個 Wiki 資料夾接著別台也要問；關 App 就要再按
    #[cfg(not(nook_public))]
    anyway: Option<PathBuf>,
    /// 正在等的那題；丟掉就停，問題檔跟著刪
    job: Option<Task<()>>,
    reading: Option<Reading>,
    charts: crate::chart::Charts,
    scroll: ScrollHandle,
    _quit: Subscription,
}

impl LocalNatasha {
    /// 有問答（只在記憶體裡）、在回、在念，或有沒送成的那題
    pub(crate) fn half(&self) -> bool {
        !self.turns.is_empty()
            || self.job.is_some()
            || self.reading.is_some()
            || self.unsent.is_some()
    }

    fn new(wiki: Entity<LocalWiki>, cx: &mut Context<Self>) -> Self {
        let _quit = cx.on_app_quit(|me: &mut Self, _| {
            me.job = None;
            me.reading = None;
            async {}
        });
        LocalNatasha {
            wiki,
            root: None,
            turns: Vec::new(),
            input: None,
            who: None,
            note: None,
            unsent: None,
            linked: false,
            #[cfg(not(nook_public))]
            anyway: None,
            job: None,
            reading: None,
            charts: Default::default(),
            scroll: ScrollHandle::new(),
            _quit,
        }
    }

    /// 換了 Wiki 資料夾：那邊的對話不帶過來，沒刪到的舊問題檔清掉
    fn follow(&mut self, cx: &mut Context<Self>) {
        let root = self.wiki.read(cx).root();
        if self.root == root {
            return;
        }
        self.job = None;
        self.reading = None;
        self.turns.clear();
        self.note = None;
        self.unsent = None;
        self.linked = false;
        self.who = None;
        self.root = root.clone();
        if let Some(r) = root {
            (cx.background_executor())
                .spawn(async move { ask::sweep(&r) })
                .detach();
        }
    }

    /// 這台接著別台時還要不要送。公司版沒有這個選項
    fn anyway(&self) -> bool {
        #[cfg(nook_public)]
        return false;
        #[cfg(not(nook_public))]
        return self.anyway.is_some() && self.anyway == self.root;
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((q, _)) = &self.input else { return };
        let q = q.clone();
        let text = q.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        if self.job.is_some() {
            self.note = Some("它還在回答上一題".into());
            return cx.notify();
        }
        q.update(cx, |s, cx| s.set_value("", window, cx));
        let picked = TextSelection::selected_text(window, cx);
        TextSelection::clear(window, cx);
        self.say((text, picked), cx);
    }

    fn say(&mut self, (text, picked): Unsent, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone().filter(|_| self.job.is_none()) else {
            return;
        };
        let (page, section) = self.wiki.read(cx).place_now();
        let anyway = self.anyway();
        let short = picked.split_whitespace().collect::<Vec<_>>().join(" ");
        self.turns.push(Turn {
            ask: text.clone().into(),
            picked: (!short.is_empty()).then(|| {
                let cut: String = short.chars().take(60).collect();
                let more = if cut.len() < short.len() { "…" } else { "" };
                format!("選了：{cut}{more}").into()
            }),
            said: None,
        });
        self.reading = None;
        self.note = None;
        self.unsent = None;
        self.linked = false;
        self.scroll.scroll_to_bottom();
        let back = (text.clone(), picked.clone());
        // 她寫 `src/a.c:12` 時先當這一頁的來源找
        let slug = (page.as_deref())
            .map(|p| p.strip_suffix(".md").unwrap_or(p).to_owned())
            .unwrap_or_default();
        let q = Question {
            page,
            section,
            picked,
            text,
        };
        self.job = Some(cx.spawn(async move |this, cx| {
            let sent = (cx.background_executor())
                .spawn(async move {
                    let h = Herdr::find(&root)?;
                    let mut a = Asked::write(&root, &q).map_err(Stop::Other)?;
                    let c = h.send(&mut a, anyway)?;
                    let w = Watch::new(&root, &c, &a).ok_or_else(|| Stop::Other(LOST.into()))?;
                    Ok::<_, Stop>((h, a, c, w))
                })
                .await;
            // `_asked` 留到回答讀完：丟掉就刪問題檔
            let (mut h, _asked, mut c, mut w) = match sent {
                Ok(v) => v,
                Err(why) => {
                    let _ = this.update(cx, |me, cx| me.unsaid(why, back, cx));
                    return;
                }
            };
            let role = c.role;
            let _ = this.update(cx, |me, _| me.who = Some(role));
            let start = Instant::now();
            let (mut had, mut moved, mut still) = (String::new(), start, 0);
            loop {
                cx.background_executor().timer(EVERY).await;
                let said;
                let state;
                let mut shown;
                let got = this.update(cx, |me, cx| {
                    let w = me.wiki.read(cx);
                    (w.pages(), w.readable())
                });
                let Ok((idx, list)) = got else {
                    return;
                };
                let slug = slug.clone();
                (h, c, w, had, said, state, shown) = (cx.background_executor())
                    .spawn(async move {
                        let said = w.poll();
                        let state = h.status(&c).unwrap_or_default();
                        let shown = match &said {
                            Said::Done(t) | Said::Part(t) | Said::Cut(t) if *t != had => {
                                Some(lay_out(t, &idx, &Origins::new(&list), &slug))
                            }
                            _ => None,
                        };
                        (h, c, w, had, said, state, shown)
                    })
                    .await;
                // 那一格關掉了會問不到狀態，不能算還在寫
                let busy = matches!(state.as_str(), "working" | "blocked");
                let cut = matches!(said, Said::Cut(_));
                let (text, mut end) = match said {
                    Said::Done(t) | Said::Cut(t) => (t, true),
                    Said::Part(t) => (t, false),
                    Said::Nothing => (String::new(), false),
                    Said::Lost => {
                        let _ = this.update(cx, |me, cx| me.end(Some(LOST.into()), cx));
                        return;
                    }
                    Said::Failed(why) => {
                        let _ = this.update(cx, |me, cx| me.end(Some(why.into()), cx));
                        return;
                    }
                };
                if text != had || busy {
                    (moved, still) = (Instant::now(), 0);
                } else {
                    still += 1;
                }
                // 停筆了、紀錄也不再多：這樣就是寫完了
                end |= !text.is_empty() && still >= 5;
                had = text;
                let stop = if moved.elapsed() > GIVE_UP {
                    Some(LOST)
                } else {
                    (start.elapsed() > LONGEST).then_some(LONG)
                };
                let ok = this.update(cx, |me, cx| {
                    if let (Some(s), Some(t)) = (shown.take(), me.turns.last_mut()) {
                        t.said = Some(s);
                        cx.notify();
                    }
                    let asks = if state == "blocked" {
                        Some(ASKS)
                    } else {
                        w.stuck().then_some(MAYBE)
                    };
                    let was = [ASKS, MAYBE]
                        .into_iter()
                        .find(|s| me.note.as_deref() == Some(*s));
                    if asks != was {
                        me.note = asks.map(Into::into);
                        cx.notify();
                    }
                    if end || stop.is_some() {
                        me.end(
                            if cut {
                                Some(CUT)
                            } else {
                                stop.filter(|_| !end)
                            }
                            .map(Into::into),
                            cx,
                        );
                    }
                    end || stop.is_some()
                });
                if !matches!(ok, Ok(false)) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// 沒送出去：那則拿掉，留著再送
    fn unsaid(&mut self, why: Stop, back: Unsent, cx: &mut Context<Self>) {
        self.turns.pop();
        self.linked = why == Stop::Linked;
        self.note = Some(match why {
            Stop::NoCell => {
                "這台還沒開本機 Natasha。在 Herdr 的 Agents 面板把「本機 Natasha」拖進 space，資料夾選這個 Wiki，開好再送一次".into()
            }
            Stop::Busy => "它還在回答上一題".into(),
            Stop::Linked => "沒有送：這台的 Herdr 接著別台機器，或有別台用 ssh 接進來，那邊看得到這一格。把別台從這台的機器清單移除，也請別台把這台移除，再送一次".into(),
            Stop::Other(s) => s.into(),
        });
        self.unsent = Some(back);
        self.job = None;
        cx.notify();
    }

    fn end(&mut self, note: Option<SharedString>, cx: &mut Context<Self>) {
        self.note = note;
        self.job = None;
        cx.notify();
    }

    /// 念這則，或停。念不出來只寫一句，不用別的聲音
    fn read(&mut self, turn: usize, cx: &mut Context<Self>) {
        cx.notify();
        let was = self.reading.take().map(|r| r.turn);
        let said = self.turns.get(turn).and_then(|t| t.said.as_ref());
        let Some(said) = said.filter(|_| was != Some(turn)) else {
            return;
        };
        self.note = None;
        let voice = match Voice::say(&said.script) {
            Ok(v) => v,
            Err(why) => {
                self.note = Some(why.into());
                return;
            }
        };
        let _watch = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(local_say::EVERY).await;
            let on = this.update(cx, |me, cx| {
                match me.reading.as_mut().map(|r| r.voice.now()) {
                    Some(Now::Talking) => return true,
                    Some(Now::Failed(why)) => me.note = Some(why.into()),
                    _ => {}
                }
                me.reading = None;
                cx.notify();
                false
            });
            if !matches!(on, Ok(true)) {
                return;
            }
        });
        self.reading = Some(Reading {
            turn,
            voice,
            _watch,
        });
    }

    fn box_for(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((q, _)) = &self.input {
            return q.clone();
        }
        let q = cx.new(|cx| InputState::new(window, cx).placeholder("問這頁，或選一段字再問"));
        let sub = cx.subscribe_in(&q, window, |me, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter {
                secondary: false, ..
            } = ev
            {
                me.submit(window, cx);
            }
        });
        self.input = Some((q.clone(), sub));
        q
    }

    fn chat(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Stateful<gpui_kit::Div> {
        let small = || div().text_size(tx(12.)).text_color(rgb(t.muted));
        let mut list = div()
            .id("local-ask-chat")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .capture_any_mouse_down(|e, window, cx| Pane::Hers.press(e, window, cx))
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(16.))
            .py(px(12.));
        if self.turns.is_empty() {
            let home = if self.anyway() {
                "接著的別台看得到"
            } else {
                "不會送到家裡"
            };
            list = list.child(small().text_size(tx(13.)).child(format!(
                "問正在看的這頁，或先選一段字再問。由這台電腦上 Herdr 的「本機 Natasha」回答，{home}。她是 Claude：問題和她讀的頁會送到 Claude 的服務，公司的資料要公司准才問。",
            )));
        }
        let last = self.turns.len().saturating_sub(1);
        for (i, turn) in self.turns.iter().enumerate() {
            let wiki = self.wiki.downgrade();
            let said = turn.said.as_ref().map(|s| {
                Body {
                    figs: &s.figs,
                    maths: &s.maths,
                    imgs: &Default::default(),
                    charts: &self.charts,
                    zoom: 0.875,
                    // 連結交給 Wiki 頁：[[頁]] 開那頁，外面的先顯示完整網址、問過才開
                    link: Arc::new(move |url, cx| {
                        let _ = wiki.update(cx, |w, cx| w.link(&url, cx));
                    }),
                    peeks: self.wiki.read(cx).peeks(),
                }
                .parts(&format!("local-ask-{i}"), &s.sections, t)
            });
            let waiting = i == last && self.job.is_some();
            let on = self.reading.as_ref().is_some_and(|r| r.turn == i);
            let can = local_say::HAS
                && !waiting
                && (turn.said.as_ref()).is_some_and(|s| !s.script.is_empty());
            let read = can.then(|| {
                Button::new(("local-ask-read", i))
                    .xsmall()
                    .ghost()
                    .icon(if on { IconName::Close } else { IconName::Play })
                    .label(if on { "停" } else { "念這則" })
                    .tooltip("用這台電腦自己的聲音念，不會送到別的地方")
                    .on_click(cx.listener(move |me, _, _, cx| me.read(i, cx)))
            });
            list = list
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .self_end()
                        .max_w(gpui_kit::relative(0.9))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(12.))
                        .bg(rgb(t.sel))
                        .text_size(tx(14.))
                        .child(turn.ask.clone())
                        .children(turn.picked.clone().map(|p| small().child(p))),
                )
                .child(
                    div()
                        .flex_none()
                        .children(said.into_iter().flatten())
                        .when(waiting, |d| d.child(small().child("在寫…")))
                        .children(read.map(|b| div().flex().pt(px(4.)).child(b))),
                );
        }
        list
    }

    /// 沒送出去、讀不到時的一行和按鈕
    fn why(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let note = self.note.clone()?;
        let mut d = div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .pb(px(8.))
            .text_size(tx(13.))
            .text_color(rgb(t.warn))
            // 整行寬才會換行，不然右半被切掉
            .child(div().w_full().child(note));
        if self.unsent.is_some() {
            d = d.child(
                Button::new("local-ask-again")
                    .xsmall()
                    .label("再送一次")
                    .on_click(cx.listener(|me, _, _, cx| {
                        if let Some(u) = me.unsent.take() {
                            me.say(u, cx);
                        }
                    })),
            );
            let path = self.wiki.read(cx).shown();
            d = d.children(path.map(|p| {
                Button::new("local-ask-path")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Copy)
                    .label("複製 Wiki 路徑")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(p.clone()))
                    })
            }));
        }
        // 公司版整段不編進去：按錯一次，家裡就看得到公司的字
        #[cfg(not(nook_public))]
        if self.linked {
            d = d.child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .text_color(rgb(t.muted))
                    .child("家裡的機器看得到這一格的畫面和回答。自己的資料不介意的話：")
                    .child(
                        Button::new("local-ask-anyway")
                            .xsmall()
                            .label("仍然要問")
                            .tooltip("只算這個 Wiki 資料夾，關掉 Nook 就要再按一次")
                            .on_click(cx.listener(|me, _, _, cx| {
                                me.anyway = me.root.clone();
                                if let Some(u) = me.unsent.take() {
                                    me.say(u, cx);
                                }
                            })),
                    ),
            );
        }
        Some(d.into_any_element())
    }
}

impl Render for LocalNatasha {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(window);
        self.follow(cx);
        let small = || div().text_size(tx(12.)).text_color(rgb(t.muted));
        let q = self.box_for(window, cx);
        let cloud = self.root.as_deref().and_then(synced);
        let who = self.who.unwrap_or(Role::Natasha).label();
        let way = if self.anyway() {
            "接著的別台看得到這些問答"
        } else {
            "不經過家裡"
        };
        let busy = self.job.is_some();
        div()
            .size_full()
            .flex()
            .flex_col()
            // 右上角是收起鈕，右邊留位置
            .child(
                small()
                    .flex_none()
                    .pl(px(16.))
                    .pr(px(44.))
                    .pt(px(12.))
                    .truncate()
                    .child(format!("{who} · {way}")),
            )
            .children(cloud.map(|w| {
                small()
                    .flex_none()
                    .px(px(16.))
                    .pt(px(4.))
                    .text_color(rgb(t.warn))
                    .child(format!(
                        "Wiki 資料夾在 {w} 裡：頁面和你問的話會跟著傳到網路上"
                    ))
            }))
            .child(self.chat(t, cx))
            .children(self.why(t, cx))
            .child(
                div()
                    .flex_none()
                    .mx(px(12.))
                    .mb(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    // 點輸入框不清掉頁上選的字：下一句要帶
                    .keep_text_selection("local-ask-composer")
                    .child(div().flex_1().min_w_0().child(Input::new(&q)))
                    .child(if busy {
                        Button::new("local-ask-stop")
                            .small()
                            .ghost()
                            .icon(IconName::Close)
                            .tooltip("不等了（那一格會繼續寫完）")
                            .on_click(cx.listener(|me, _, _, cx| me.end(None, cx)))
                    } else {
                        Button::new("local-ask-send")
                            .small()
                            .primary()
                            .icon(IconName::ArrowUp)
                            .tooltip("送出（Enter）")
                            .disabled(self.root.is_none())
                            .on_click(cx.listener(|me, _, window, cx| me.submit(window, cx)))
                    }),
            )
    }
}

impl Root {
    /// 看不到本機的 Natasha 欄了：在念的停
    pub(crate) fn local_hush(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = &self.local.ask {
            v.update(cx, |v, _| v.reading = None);
        }
    }

    /// 看本機 Wiki 時的 Natasha 欄
    pub(crate) fn local_ask(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let wiki = self.local_view(cx);
        let v = (self.local.ask)
            .get_or_insert_with(|| cx.new(|cx| LocalNatasha::new(wiki, cx)))
            .clone();
        div().flex_1().min_h_0().child(v).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{root, what};

    /// 問答只在記憶體裡：答完了、切到哪一頁都不自己重開
    #[gpui_kit::test]
    fn answers_only_in_memory_keep_it_open(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        let ask = r.update(cx, |r, cx| {
            let _ = r.local_ask(cx);
            r.local.ask.clone().unwrap()
        });
        assert_eq!(what(&r, cx), None, "還沒問");
        ask.update(cx, |a, _| {
            a.turns.push(Turn {
                ask: "這頁在講什麼".into(),
                picked: None,
                said: None,
            })
        });
        assert_eq!(what(&r, cx), Some("這台的 Natasha 有問答"));
    }
}
