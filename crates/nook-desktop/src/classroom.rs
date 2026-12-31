//! 教室頁（網頁拿掉前的 OfficeClass 課程選單＋課程畫面的課程地圖）：進行中、各學院的老師、選一位看他的主題線和課程地圖。
//! 資料和地圖排版在 nook_core::classroom，跟 Android 共用；這裡只畫。只有選一節來上（take_section）會寫進帳號。
//! 第一次切到才拿；背景回來先核 same_api，登出、過期由 classroom_reset 清掉。

use std::cell::{Cell, OnceCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, Selectable, Sizable};
use gpui_kit::{
    canvas, div, point, prelude::*, rgb, Anchor, AnyElement, Context, ElementId, Entity,
    FontWeight, PathBuilder, ScrollAnchor, ScrollHandle, SharedString, Window,
};
use nook_core::api::{ApiError, Client};
use nook_core::classroom::{
    self, chapter_state, Active, ChapterState, Course, Map, MineRow, Pending, Roster, Seg, Syllabus,
};
use nook_core::items::{self, Item, Link, Need, Talk};
use nook_core::look::mix;
use nook_core::tutor_books::{
    self, Act, Book, Books, Gaps, Resolve, Stage, Suggested, Tone, UNSKIP_LABEL,
};
use nook_core::{game, skip_test};

use crate::media::BLEED;
use crate::theme::{px, tx, Tokens};
use crate::{late, ui, Root, Section};

#[derive(Default)]
pub(crate) struct Classroom {
    /// 正在播的老師的動畫
    pub(crate) anim: Option<crate::anim::OpenAnim>,
    roster: Option<Roster>,
    courses: HashMap<String, Course>,
    mine: Vec<MineRow>,
    loading: bool,
    note: Option<SharedString>,
    /// 選的老師
    tutor: Option<String>,
    /// 選的老師的課綱
    syllabus: Option<(String, Syllabus)>,
    /// 選的老師想加的書；拿不到就不畫（不擋課程地圖）
    books: Option<(String, Books)>,
    /// 送出去、還沒回來的那一本和動作（一次只送一個）
    book_busy: Option<(i64, Act)>,
    /// 沒成功的那一本、原因
    book_err: Option<(i64, SharedString)>,
    /// 下載失敗、卡住後按了「換一個檔」：攤開候選的那一本
    book_pick: Option<i64>,
    /// 找不到檔、按了「改書名作者再找」的那一本：書名、作者兩格
    book_words: Option<(i64, Entity<InputState>, Entity<InputState>)>,
    /// 「不用的書」攤開
    skipped_open: bool,
    /// 選的老師的缺口帳（沒教材的節靠哪本書、找不到教材的節、拿掉的節）；拿不到就不畫
    gaps: Option<(String, Gaps)>,
    /// 按了「請老師重排…」：寫意見那一格
    redo: Option<Entity<InputState>>,
    /// 找不到教材的節按了「我指定一本書」：那一張單、書名、作者兩格
    gap_book: Option<(i64, Entity<InputState>, Entity<InputState>)>,
    /// 按了「請老師重備這一堂」、這一堂已經開始上了：先問一次的那一節
    rebuild_ask: Option<String>,
    /// 「拿掉的節」攤開
    dropped_open: bool,
    /// 內容區多寬（地圖照它排）
    width: Rc<Cell<f32>>,
    syl_note: Option<SharedString>,
    /// 看的是草稿，不是現行的
    draft: bool,
    /// 按了「核可」的那一份（id），還要再按一次確定；途中換了一份就要重新看過
    approve_ask: Option<i64>,
    approving: bool,
    /// 核可之後要說的、有沒有成
    approved: Option<(SharedString, bool)>,
    /// 首頁「全部核可」走到哪
    bulk: Bulk,
    /// 所有老師建議、還沒找檔的書；名單攤開全部；「全部開始找檔」在送；送完每一行、是不是好消息
    suggested: Vec<Suggested>,
    suggested_all: bool,
    finding: bool,
    found: Vec<(SharedString, bool)>,
    /// 地圖上點開的那一章（[`Map`] 的第幾格）
    picked: Option<usize>,
    /// 圖例點的那一種：只亮有這種的章（再點取消）
    kind: Option<Seg>,
    /// 攤開的說明多高（後面的排照它往下推）
    card_h: Rc<Cell<f32>>,
    page: ScrollHandle,
    map_x: ScrollHandle,
    /// 說明裡按開的那一節（key）：底下是「上這一節」的鈕
    section: Option<String>,
    /// 選課（或排課綱、缺口、重讀、重備）送出去、還沒回來
    picking: bool,
    /// 選課之後要說的：哪一節（排課綱是 "draft"、缺口摘要是 "gaps"）、說什麼、是不是沒成功
    said: Option<(String, SharedString, bool)>,
    /// 正在上的課（有就畫黑板，不畫教室）
    pub(crate) seat: Option<crate::lesson::Seat>,
    /// 站在黑板前的老師
    pub(crate) teacher: Option<crate::teacher::Teacher>,
    /// 有前後層次的開場圖（圖的網址 → 景深）
    pub(crate) deep: std::collections::HashMap<String, crate::deep::Deep>,
    /// 這一張可以轉的立體模型
    pub(crate) spin: Option<crate::spin::Spin>,
    /// 上課念老師那句（#603）：自己一個，不靠 Natasha 欄有沒有開過
    pub(crate) speaker: Option<crate::voice::Speaker>,
    /// 這堂念不出來的原因（還沒有聲音、GPU 忙）：記下來就不再每句試，改看字
    pub(crate) mute: Option<String>,
    /// 跟老師一直聊著
    pub(crate) chat: Option<crate::natasha::Chatting>,
    /// 聽到了、沒送成的那句：下次畫輸入框時放進去
    pub(crate) unsaid: Option<String>,
    /// 上課中打開了 Natasha 欄
    pub(crate) ask_natasha: bool,
    /// 想學的（Natasha 記的學習需求）、討論結論；拿不到就不畫
    needs: Vec<Item<Need>>,
    needs_all: bool,
    talks: Vec<Item<Talk>>,
    talks_all: bool,
    /// 攤開的那一則討論
    talk: Option<i64>,
    /// 選的那位老師那一段：從上面的「想學的」點過來時捲到這裡
    tutor_at: OnceCell<ScrollAnchor>,
    /// 「從這裡開始往下」會跳過 2 節以上：先考一下（跳級小考）
    skip: Option<Skip>,
    /// 遊戲老師的隊伍、收集；讀不到是那一句
    game: Option<Result<GameView, SharedString>>,
}

/// 首頁「全部核可」：先列名單（要核可的就是列出來那幾份），再按一次確定才送
#[derive(Default)]
enum Bulk {
    #[default]
    Idle,
    Loading,
    /// 名單、取消勾選的（老師 id）
    Ask(Vec<Pending>, HashSet<String>),
    Sending,
    /// 每一行、是不是好消息；留到按「知道了」
    Said(Vec<(SharedString, bool)>),
}

/// 跳級小考：從哪一節開始、會跳過哪些；考卷、每題選了哪一個；沒送成那一句
#[derive(Default)]
struct Skip {
    key: String,
    plan: skip_test::Plan,
    test: Option<skip_test::Test>,
    picked: Vec<Option<usize>>,
    busy: bool,
    said: Option<SharedString>,
    /// 出題中自己收了幾次（到 skip_test::POLL_MAX 就停）
    polls: u32,
}

enum SkipOp {
    Start,
    Poll(i64),
    Submit(i64, Vec<usize>),
}

/// 遊戲老師的兩個面板：表與存的進度、畫面上四列隊伍（還沒存）、只看這附近
struct GameView {
    data: game::GameData,
    rows: Vec<game::Member>,
    near: bool,
    busy: bool,
    said: Option<(SharedString, bool)>,
}

impl Classroom {
    fn tutor_anchor(&self) -> &ScrollAnchor {
        (self.tutor_at).get_or_init(|| ScrollAnchor::for_handle(self.page.clone()))
    }
}

/// 想學的、討論結論先放幾筆
const FEW: usize = 3;

/// 送到後端的一個動作：回來那一句寫在那一節底下
type Job = Box<dyn FnOnce(&Client, &str) -> Result<String, ApiError> + Send>;

/// 拿不到時那一句（401 不到這裡，由呼叫的地方回登入）。403＝這把金鑰沒有教室的權限（後端 #5929 只放管理員的 library:read）
fn failure(e: &ApiError) -> SharedString {
    match e {
        ApiError::Http(403) => "這把金鑰沒有教室的權限（教室只給站長的帳號看）".into(),
        e => format!("拿不到教室的資料：{e}").into(),
    }
}

impl Root {
    /// 跳級小考開著、「全部核可」走到一半（swap.rs）
    pub(crate) fn classroom_half(&self) -> bool {
        self.classroom.skip.is_some() || !matches!(self.classroom.bulk, Bulk::Idle)
    }

    /// 遊戲老師的隊伍改了還沒存（swap.rs）
    pub(crate) fn game_half(&self) -> bool {
        matches!(&self.classroom.game, Some(Ok(g))
            if game::party(&g.rows) != game::party(&g.data.progress.party))
    }

    pub(crate) fn classroom_reset(&mut self) {
        self.classroom = Classroom::default();
    }

    /// 切到教室：還沒拿過就拿名冊、課程、進行中
    pub(crate) fn classroom_opened(&mut self, cx: &mut Context<Self>) {
        let c = &self.classroom;
        if c.roster.is_none() && !c.loading {
            self.load_classroom(cx);
        }
        self.load_records(cx);
        // 下載、整理會自己往下走：切回來就重拿
        if let Some(t) = self.classroom.tutor.clone() {
            self.load_books(t, cx);
        }
    }

    /// 想學的、討論結論：每次切過來都拿，進度才是新的；拿不到就留著舊的
    fn load_records(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let (needs, talks, books) = cx
                .background_executor()
                .spawn(async move { (a.needs(), a.talks(), a.suggested_books()) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let c = &mut r.classroom;
                if let Ok(l) = needs {
                    c.needs = l;
                }
                if let Ok(l) = talks {
                    c.talks = l;
                }
                if let Ok(l) = books {
                    c.suggested = l;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_classroom(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("class", cx);
        self.classroom.loading = true;
        self.classroom.note = None;
        let first = self.classroom.roster.is_none();
        cx.notify();
        cx.spawn(async move |this, cx| {
            if first {
                let get = |a: &Client| {
                    Ok((
                        a.tutor_roster()?,
                        a.tutor_courses()?,
                        a.tutor_courses_mine()?,
                    ))
                };
                late::show_last(&this, cx, &api, "class", n, get, Self::put_classroom).await;
            }
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    std::thread::scope(|s| {
                        let courses = s.spawn(|| a.tutor_courses());
                        let mine = s.spawn(|| a.tutor_courses_mine());
                        let roster = a.tutor_roster();
                        let (courses, mine) = (courses.join().unwrap(), mine.join().unwrap());
                        Ok::<_, ApiError>((roster?, courses?, mine?))
                    })
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("class", n) {
                    return;
                }
                let c = &mut r.classroom;
                c.loading = false;
                match got {
                    Ok(all) => {
                        r.old.remove("class");
                        r.put_classroom(all, cx);
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) if r.old_kept("class", &e) => {}
                    Err(e) => r.classroom.note = Some(failure(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn put_classroom(
        &mut self,
        (roster, courses, mine): (Roster, HashMap<String, Course>, Vec<MineRow>),
        cx: &mut Context<Self>,
    ) {
        let c = &mut self.classroom;
        // 先選進行中的第一位，沒有就選第一位有課的
        let first = (mine.first().map(|m| m.tutor.clone())).or_else(|| {
            (roster.ordered().into_iter())
                .find(|t| courses.contains_key(*t))
                .map(str::to_owned)
        });
        c.roster = Some(roster);
        c.courses = courses;
        c.mine = mine;
        if let Some(t) = first.filter(|_| c.tutor.is_none()) {
            self.pick_tutor(t, cx);
        }
    }

    fn pick_tutor(&mut self, tutor: String, cx: &mut Context<Self>) {
        let c = &mut self.classroom;
        if c.tutor.as_deref() != Some(tutor.as_str()) {
            (c.skip, c.game) = (None, None);
        }
        c.tutor = Some(tutor.clone());
        c.syl_note = None;
        if tutor == game::TUTOR && c.game.is_none() {
            self.load_game(cx);
        }
        let c = &mut self.classroom;
        (c.draft, c.approve_ask, c.approved) = (false, None, None);
        if c.syllabus.as_ref().is_some_and(|(t, ..)| *t == tutor) {
            return cx.notify();
        }
        c.syllabus = None;
        (c.picked, c.kind) = (None, None);
        (c.book_err, c.book_pick, c.book_words) = (None, None, None);
        (c.redo, c.gap_book, c.rebuild_ask, c.dropped_open) = (None, None, None, false);
        self.load_books(tutor, cx);
        self.load_map(cx);
    }

    /// 選著的那位的課綱、地圖
    fn load_map(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some(tutor)) = (self.api.clone(), self.classroom.tutor.clone()) else {
            return;
        };
        let n = self.wait("syllabus", cx);
        self.classroom.syl_note = None;
        let first = self.classroom.syllabus.is_none();
        if first {
            self.old.remove("syllabus"); // 上一位老師的
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            if first {
                let (t, who) = (tutor.clone(), tutor.clone());
                let get = move |a: &Client| a.tutor_syllabus(&t);
                late::show_last(&this, cx, &api, "syllabus", n, get, |r, s, _| {
                    r.classroom.syllabus = Some((who, s));
                })
                .await;
            }
            let (a, t) = (api.clone(), tutor.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.tutor_syllabus(&t) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 拿的途中登出、已經點了別位、或又拿了一次：丟掉
                if !r.same_api(&api) || !r.newest("syllabus", n) {
                    return;
                }
                match got {
                    Ok(s) => {
                        r.old.remove("syllabus");
                        r.classroom.syllabus = Some((tutor, s));
                        // 測試用：NOOK_OPEN=classroom:<第幾格>[:<節的 key>] 開 App 就點開地圖的那一章（那一節）
                        #[cfg(debug_assertions)]
                        if let Some((n, sec)) = std::env::var("NOOK_OPEN").ok().and_then(|s| {
                            let mut at = s.strip_prefix("classroom:")?.split(':');
                            Some((at.next()?.parse().ok()?, at.next().map(str::to_owned)))
                        }) {
                            r.pick_chapter(n, false, cx);
                            r.classroom.section = sec;
                            // 說明還沒量過高度，先當它很高，捲到底才到得了
                            r.classroom.card_h.set(900.);
                            r.classroom.page.scroll_to_bottom();
                        }
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) if r.old_kept("syllabus", &e) => {}
                    Err(e) => r.classroom.syl_note = Some(failure(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 那位老師想加的書、缺口帳；拿不到就不畫，401 回登入
    fn load_books(&mut self, tutor: String, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), tutor.clone());
            let (got, gaps) = cx
                .background_executor()
                .spawn(async move { (a.tutor_books(&t), a.tutor_gaps(&t)) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || r.classroom.tutor.as_deref() != Some(tutor.as_str()) {
                    return;
                }
                if let Ok(g) = gaps {
                    r.classroom.gaps = Some((tutor.clone(), g));
                }
                match got {
                    Ok(s) => r.classroom.books = Some((tutor, s)),
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 對一本書送一個動作，再重拿書單；沒成功的原因寫在那一本底下（被擋不登出：後端還不收這把金鑰時也一樣）
    /// words：改了書名、作者再找（只配 Act::Search）
    fn book_act(
        &mut self,
        id: i64,
        act: Act,
        words: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let c = &mut self.classroom;
        let (Some(api), Some(tutor)) = (self.api.clone(), c.tutor.clone()) else {
            return;
        };
        if c.book_busy.is_some() {
            return;
        }
        (c.book_busy, c.book_err) = (Some((id, act)), None);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), tutor.clone());
            let (sent, fresh) = cx
                .background_executor()
                .spawn(async move {
                    let sent = match &words {
                        Some((title, author)) => a.book_search(id, title, author),
                        None => a.book_act(id, act),
                    };
                    (sent, a.tutor_books(&t).ok())
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let c = &mut r.classroom;
                c.book_busy = None;
                // 等的時候換了別位老師：他的書單不動
                if c.tutor.as_deref() == Some(tutor.as_str()) {
                    if let Some(s) = fresh {
                        c.books = Some((tutor, s));
                    }
                    match sent {
                        Ok(()) => (c.book_pick, c.book_words) = (None, None),
                        Err(e) => {
                            c.book_err = Some((id, tutor_books::book_failure(act, &e).into()))
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 老師想加的書（同網頁教室的書單）：每一本走到哪、這一步能按的；整理完的收在「最近處理的」，說過不用的收在最下面可以反悔
    fn books_view(&self, tutor: &str, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = &self.classroom;
        let s = &(c.books.as_ref())
            .filter(|(x, s)| x == tutor && !s.is_empty())?
            .1;
        let err = |id: i64| {
            (c.book_err.as_ref())
                .filter(|(x, _)| *x == id)
                .map(|(_, w)| small(w.clone(), t.warn).text_size(tx(13.)))
        };
        // 已經列在節底下的書（地圖點開那一節看得到）不再列一次
        let now = (c.syllabus.as_ref())
            .filter(|(x, _)| x == tutor)
            .and_then(|(_, s)| s.current());
        let listed = match (&c.gaps, now) {
            (Some((x, g)), Some(a)) if x == tutor => g.listed(&a.lacking()),
            _ => vec![],
        };
        let recent: Vec<_> = (s.recent())
            .map(|b| small(format!("{} · {}", b.title, b.text()), t.muted))
            .collect();
        let skipped = s.skipped.iter().map(|k| {
            let id = k.id;
            let label = match c.book_busy {
                Some((x, a)) if x == id => a.busy_text(),
                _ => UNSKIP_LABEL,
            };
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(div().text_size(tx(13.)).child(k.text()))
                        .child(
                            Button::new(SharedString::from(format!("book-un-{id}")))
                                .ghost()
                                .small()
                                .label(label)
                                .disabled(c.book_busy.is_some())
                                .on_click(cx.listener(move |r, _, _, cx| {
                                    r.book_act(id, Act::Unskip, None, cx)
                                })),
                        ),
                )
                .children(err(id))
        });
        let skipped = (!s.skipped.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    Button::new("book-skipped")
                        .ghost()
                        .small()
                        .self_start()
                        .ml(px(-8.))
                        .label(s.skipped_head())
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.classroom.skipped_open = !r.classroom.skipped_open;
                            cx.notify();
                        })),
                )
                .when(c.skipped_open, |d| d.children(skipped))
        });
        Some(
            div()
                .mt(px(20.))
                .max_w(px(720.))
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(ui::heading("老師想加的書"))
                        .children((s.summary()).map(|(w, todo)| {
                            small(w, if todo { t.warn } else { t.muted }).text_size(tx(13.))
                        })),
                )
                .children(
                    (s.active().filter(|b| !listed.contains(&b.id)))
                        .map(|b| self.book_row(b, t, cx).children(err(b.id))),
                )
                .when(!recent.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(small("最近處理的", t.muted))
                            .children(recent),
                    )
                })
                .children(skipped)
                .into_any_element(),
        )
    }

    /// 一本：書名、作者；哪來的；理由；現在怎樣（第一句照語氣上色）；找到的檔；這一步的鈕
    fn book_row(&self, b: &Book, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let c = &self.classroom;
        let id = b.id;
        let mine = (c.book_busy).filter(|(x, _)| *x == id).map(|(_, a)| a);
        let tone = match b.tone() {
            Tone::Todo | Tone::Bad => t.warn,
            Tone::Busy => t.accent,
            Tone::Ok => t.muted,
            Tone::Hold => t.fg,
        };
        // 送出去還沒回來：只寫在做什麼，鈕收起來
        let lines = mine.map_or_else(|| b.lines(), |a| vec![a.busy_text().into()]);
        let lines = (lines.into_iter().enumerate())
            .map(|(i, l)| small(l, if i == 0 { tone } else { t.muted }).text_size(tx(13.)));
        let open = mine.is_none() && b.candidates_open(c.book_pick == Some(id));
        let cands = (0..b.candidates.len()).filter(|_| open).filter_map(|i| {
            let (title, detail) = b.candidate_text(i)?;
            let why = b.candidates[i].why.clone().filter(|w| !w.is_empty());
            Some(
                div()
                    .pl(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(tx(13.)).child(title))
                            .child(small(detail, t.muted))
                            .children(why.map(|w| small(w, t.fg))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("book-{id}-file-{i}")))
                            .small()
                            .label("下載這個")
                            .disabled(c.book_busy.is_some() || b.blocked.is_some())
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.book_act(id, Act::Choose(i), None, cx)
                            })),
                    ),
            )
        });
        let keys = if mine.is_some() { vec![] } else { b.keys() };
        let keys: Vec<_> = (keys.into_iter().enumerate())
            .map(|(i, k)| {
                let btn = Button::new(SharedString::from(format!("book-{id}-{i}")))
                    .small()
                    .label(k.label.clone())
                    .disabled(c.book_busy.is_some());
                let btn = if k.quiet() { btn.ghost() } else { btn };
                match k.act {
                    Some(a) => {
                        btn.on_click(cx.listener(move |r, _, _, cx| r.book_act(id, a, None, cx)))
                    }
                    None => btn.on_click(cx.listener(move |r, _, _, cx| {
                        let c = &mut r.classroom;
                        c.book_pick = (c.book_pick != Some(id)).then_some(id);
                        cx.notify();
                    })),
                }
            })
            .collect();
        let some = |s: &Option<String>| s.clone().filter(|s| !s.is_empty());
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap(px(8.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(b.title.clone()))
                    .children(some(&b.author).map(|a| small(a, t.muted))),
            )
            .child(small(b.meta(), t.muted))
            .children(b.exact_line().map(|x| small(x, t.fg)))
            .children(some(&b.reason).map(|x| div().text_size(tx(13.)).child(x)))
            .children(lines)
            .children(b.blocked.clone().map(|x| small(x, t.warn)))
            .children(cands)
            .children(self.book_words_form(b, t, cx))
            .when(!keys.is_empty(), |d| {
                d.child(ui::wrap().pt(px(4.)).ml(px(-8.)).children(keys))
            })
    }

    /// 找不到檔：先是一顆「改書名作者再找」，按了攤開書名、作者兩格（同網頁 BookSearchForm）
    fn book_words_form(&self, b: &Book, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = &self.classroom;
        if b.stage != Stage::Empty || c.book_busy.is_some_and(|(x, _)| x == b.id) {
            return None;
        }
        let (id, title, author) = (b.id, b.title.clone(), b.author.clone().unwrap_or_default());
        let Some((_, qt, qa)) = c.book_words.as_ref().filter(|w| w.0 == id) else {
            return Some(
                Button::new(SharedString::from(format!("book-{id}-words")))
                    .small()
                    .ghost()
                    .label("改書名作者再找")
                    .disabled(c.book_busy.is_some())
                    .on_click(cx.listener(move |r, _, window, cx| {
                        let mut field = |v: &str, hint: &'static str, cx: &mut Context<Self>| {
                            let v = v.to_owned();
                            cx.new(|cx| {
                                let mut s = InputState::new(window, cx).placeholder(hint);
                                s.set_value(v, window, cx);
                                s
                            })
                        };
                        let (qt, qa) = (
                            field(&title, "書名", cx),
                            field(&author, "作者（可以留空）", cx),
                        );
                        // 書名清空再打字，「用這組關鍵詞搜尋」要跟著亮
                        cx.subscribe_in(&qt, window, |_, _, ev: &InputEvent, _, cx| {
                            if let InputEvent::Change = ev {
                                cx.notify();
                            }
                        })
                        .detach();
                        r.classroom.book_words = Some((id, qt, qa));
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        };
        let (qt, qa) = (qt.clone(), qa.clone());
        let ok = !qt.read(cx).value().trim().is_empty();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .pt(px(4.))
                .max_w(px(420.))
                .child(Input::new(&qt).small())
                .child(Input::new(&qa).small())
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            Button::new(SharedString::from(format!("book-{id}-words-go")))
                                .small()
                                .label("用這組關鍵詞搜尋")
                                .disabled(!ok || c.book_busy.is_some())
                                .on_click(cx.listener(move |r, _, _, cx| {
                                    let (t, a) = (qt.read(cx).value(), qa.read(cx).value());
                                    if let Some(w) = tutor_books::search_words(&t, &a) {
                                        r.book_act(id, Act::Search, Some(w), cx);
                                    }
                                })),
                        )
                        .child(small(
                            "書名、作者都可以改，換成原文書名常常比較找得到",
                            t.muted,
                        )),
                )
                .into_any_element(),
        )
    }

    /// 課程地圖照現在的寬排（一位老師幾十章，排一次很快）；現行的、草稿都沒有就是 None
    fn course_map(&self) -> Option<(&Active, Map)> {
        let c = &self.classroom;
        let a = c.syllabus.as_ref()?.1.outline(c.draft)?;
        // 頁面最寬 PAGE_W：照量到的寬排，六欄會比頁面寬 8px，地圖變成能左右捲、滑一下就晃
        Some((a, classroom::map_of(&a.tracks, c.width.get().min(PAGE_W))))
    }

    /// 換看草稿或現行的：格子不一樣，點開的先收起來
    fn show_draft(&mut self, on: bool, cx: &mut Context<Self>) {
        let c = &mut self.classroom;
        (c.draft, c.approve_ask, c.approved) = (on, None, None);
        (c.picked, c.section, c.said) = (None, None, None);
        cx.notify();
    }

    /// 站長核可畫面上這一份草稿；換了一份就換成新的請他再看，不自己重送
    fn approve_draft(&mut self, id: i64, cx: &mut Context<Self>) {
        let c = &mut self.classroom;
        let (Some(api), Some(tutor)) = (self.api.clone(), c.tutor.clone()) else {
            return;
        };
        if std::mem::replace(&mut c.approving, true) {
            return;
        }
        c.approved = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), tutor.clone());
            let got = cx
                .background_executor()
                .spawn(async move {
                    let r = a.approve_syllabus(&t, id)?;
                    let fresh = (a.tutor_courses()).and_then(|c| Ok((c, a.tutor_courses_mine()?)));
                    Ok::<_, ApiError>((r, fresh.ok()))
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let c = &mut r.classroom;
                (c.approving, c.approve_ask) = (false, None);
                match got {
                    Ok((a, fresh)) => {
                        if let Some((courses, mine)) = fresh {
                            (c.courses, c.mine) = (courses, mine);
                        }
                        // 名冊不重拿：核可成了就把他的小點拿掉
                        let who = c.roster.as_mut().and_then(|r| r.tutors.get_mut(&tutor));
                        if let Some(x) = who.filter(|_| a.ok) {
                            x.draft = false;
                        }
                        // 等的時候換了別位老師：他的課綱不蓋掉
                        if c.tutor.as_deref() == Some(tutor.as_str()) {
                            if let Some(s) = a.syllabus {
                                c.syllabus = Some((tutor, s));
                                (c.picked, c.section, c.said) = (None, None, None);
                            }
                            c.draft &= !a.ok;
                            c.approved = Some((a.said.into(), a.ok));
                        }
                    }
                    // 只有金鑰失效才登出：斷網、伺服器錯不能把金鑰刪掉
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => c.approved = Some((format!("核可沒送成：{e}").into(), false)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 地圖上面：有草稿在等就說，想看按一下；看草稿時在這裡核可（先說清楚會怎樣，再按一次才送）
    fn draft_bar(&self, s: &Syllabus, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = &self.classroom;
        let said = (c.approved.clone())
            .map(|(w, ok)| small(w, if ok { t.ok } else { t.warn }).text_size(tx(13.)));
        let Some(d) = s.draft_shown() else {
            return said.map(|x| x.into_any_element());
        };
        let has = s.current().is_some();
        let viewing = c.draft || !has;
        let ask = viewing && c.approve_ask.is_some() && c.approve_ask == d.approvable();
        let words: SharedString = if ask {
            classroom::approve_warning(has).into()
        } else {
            d.headline().into()
        };
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(div().text_size(tx(13.)).mr(px(4.)).child(words));
        match d.approvable().filter(|_| viewing) {
            Some(id) if ask => {
                row = row
                    .child(
                        Button::new("class-approve-go")
                            .primary()
                            .small()
                            .label("確定核可")
                            .disabled(c.approving)
                            .on_click(cx.listener(move |r, _, _, cx| r.approve_draft(id, cx))),
                    )
                    .child(
                        Button::new("class-approve-no")
                            .ghost()
                            .small()
                            .label("先不要")
                            .disabled(c.approving)
                            .on_click(cx.listener(|r, _, _, cx| {
                                r.classroom.approve_ask = None;
                                cx.notify();
                            })),
                    )
            }
            Some(id) => {
                row = row.child(
                    Button::new("class-approve")
                        .primary()
                        .small()
                        .label("核可這一份")
                        .on_click(cx.listener(move |r, _, _, cx| {
                            (r.classroom.approve_ask, r.classroom.approved) = (Some(id), None);
                            cx.notify();
                        })),
                )
            }
            None => {}
        }
        if has && !ask {
            row = row.child(
                Button::new("class-draft")
                    .ghost()
                    .small()
                    .label(if viewing {
                        "看現行課綱"
                    } else {
                        "看草稿"
                    })
                    .on_click(cx.listener(move |r, _, _, cx| r.show_draft(!viewing, cx))),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(row)
                .children(said)
                .into_any_element(),
        )
    }

    /// 點開地圖的一章，再點一次收起來。說明在那一排下面攤開，上面的排收合會讓整頁跳動，所以捲動跟著補：
    /// 點格子時那一格留在原地，從說明裡跳去別章（from_card）時說明留在原地
    fn pick_chapter(&mut self, id: usize, from_card: bool, cx: &mut Context<Self>) {
        let Some((_, m)) = self.course_map() else {
            return;
        };
        let Some(to) = m.nodes.get(id) else { return };
        let end = |row: usize| m.rows[row].y + m.rows[row].h;
        let c = &self.classroom;
        let shift = match c.picked.and_then(|p| m.nodes.get(p)) {
            Some(old) if from_card => end(to.track) - end(old.track),
            Some(old) if old.track < to.track => -(c.card_h.get() + CARD_GAP),
            _ => 0.,
        };
        let at = c.page.offset();
        c.page.set_offset(point(at.x, at.y - px(shift)));
        let c = &mut self.classroom;
        c.picked = (c.picked != Some(id)).then_some(id);
        (c.section, c.said) = (None, None);
        cx.notify();
    }

    /// 選一節來上（寫進帳號，後端接著排備課），再重拿課綱和課程
    fn take_section(&mut self, key: String, from_here: bool, cx: &mut Context<Self>) {
        let c = &mut self.classroom;
        let (Some(api), Some(tutor)) = (self.api.clone(), c.tutor.clone()) else {
            return;
        };
        if std::mem::replace(&mut c.picking, true) {
            return;
        }
        c.said = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, t, k) = (api.clone(), tutor.clone(), key.clone());
            let got = cx
                .background_executor()
                .spawn(async move {
                    a.pick_section(&t, &k, from_here)?;
                    // 課已經選好了：重拿失敗就留著舊的，不能說成沒選到
                    let fresh = a
                        .tutor_syllabus(&t)
                        .and_then(|s| Ok((s, a.tutor_courses()?, a.tutor_courses_mine()?)));
                    Ok::<_, ApiError>(fresh.ok())
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let c = &mut r.classroom;
                c.picking = false;
                match got {
                    Ok(fresh) => {
                        if let Some((s, courses, mine)) = fresh {
                            (c.courses, c.mine) = (courses, mine);
                            // 等的時候換了別位老師：他的課綱不蓋掉
                            if c.tutor.as_deref() == Some(tutor.as_str()) {
                                c.syllabus = Some((tutor.clone(), s));
                            }
                        }
                        let waiting =
                            (c.courses.get(&tutor)).is_some_and(|x| x.teacher_wait.is_some());
                        c.section = None;
                        let words = classroom::picked_text(from_here, waiting);
                        c.said = Some((key, words.into(), false));
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => c.said = Some((key, classroom::pick_failure(&e).into(), true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 教室裡其他會寫進帳號的鈕（排課綱、缺口、重讀、重備）：送出去，成了重拿課綱、缺口帳、書單；
    /// 要說的寫在 at 那裡（節的 key、"draft"、"gaps"），沒成功的原因也是
    fn class_send(
        &mut self,
        at: String,
        job: impl FnOnce(&Client, &str) -> Result<String, ApiError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let c = &mut self.classroom;
        let (Some(api), Some(tutor)) = (self.api.clone(), c.tutor.clone()) else {
            return;
        };
        if std::mem::replace(&mut c.picking, true) {
            return;
        }
        c.said = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), tutor.clone());
            let (got, fresh) = cx
                .background_executor()
                .spawn(async move {
                    let got = job(&a, &t);
                    // 已經送成了：重拿失敗就留著舊的，不能說成沒送到
                    let fresh = got.is_ok().then(|| {
                        let progress =
                            (a.tutor_courses()).and_then(|c| Ok((c, a.tutor_courses_mine()?)));
                        (
                            a.tutor_syllabus(&t).ok(),
                            a.tutor_gaps(&t).ok(),
                            progress.ok(),
                        )
                    });
                    (got, fresh)
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let c = &mut r.classroom;
                c.picking = false;
                // 等的時候換了別位老師：他的不動
                if c.tutor.as_deref() != Some(tutor.as_str()) {
                    return cx.notify();
                }
                if let Some((syl, gaps, progress)) = fresh {
                    // 主題線的進度跟著換
                    if let Some((courses, mine)) = progress {
                        (c.courses, c.mine) = (courses, mine);
                    }
                    if let Some(s) = syl {
                        c.syllabus = Some((tutor.clone(), s));
                    }
                    if let Some(g) = gaps {
                        c.gaps = Some((tutor.clone(), g));
                    }
                }
                match got {
                    Ok(words) => {
                        c.said = Some((at, words.into(), false));
                        (c.redo, c.gap_book, c.rebuild_ask) = (None, None, None);
                        r.load_books(tutor, cx);
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => c.said = Some((at, classroom::sent_failure(&e).into(), true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 送出去之後要說的（排課綱、缺口摘要那一行用；節的寫在那一節底下）
    fn said_at(&self, at: &str, t: &Tokens) -> Option<gpui_kit::Div> {
        let (_, w, bad) = self.classroom.said.as_ref().filter(|(k, ..)| k == at)?;
        Some(small(w.clone(), if *bad { t.warn } else { t.accent }).text_size(tx(13.)))
    }

    /// 請老師排課綱（接著排、附意見重排）
    fn send_draft(&mut self, note: Option<String>, cx: &mut Context<Self>) {
        self.class_send(
            "draft".into(),
            move |a, t| Ok(classroom::drafted_text(a.draft_syllabus(t, note.as_deref())?).into()),
            cx,
        )
    }

    /// 地圖上面排課綱那一列（同網頁 SyllabusStatus）：排到哪、停了；請老師排、接著排、附一句意見重排
    fn syllabus_bar(&self, s: &Syllabus, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = &self.classroom;
        let keys = s.draft_keys();
        let text = s.draft_text();
        let said = self.said_at("draft", t);
        if keys.is_empty() && text.is_none() && said.is_none() {
            return None;
        }
        let btns: Vec<_> = keys
            .iter()
            .map(|&k| {
                let b = Button::new(("class-draft-key", k as usize))
                    .small()
                    .label(k.label())
                    .disabled(c.picking);
                match k {
                    classroom::DraftKey::First => b
                        .primary()
                        .on_click(cx.listener(|r, _, _, cx| r.send_draft(None, cx))),
                    classroom::DraftKey::Resume => {
                        let note = s.resume_note();
                        b.primary().on_click(
                            cx.listener(move |r, _, _, cx| r.send_draft(note.clone(), cx)),
                        )
                    }
                    classroom::DraftKey::Redo => {
                        b.ghost().on_click(cx.listener(|r, _, window, cx| {
                            let c = &mut r.classroom;
                            c.redo = match c.redo.take() {
                                Some(_) => None,
                                None => Some(cx.new(|cx| {
                                    InputState::new(window, cx).placeholder(classroom::NOTE_HINT)
                                })),
                            };
                            cx.notify();
                        }))
                    }
                }
            })
            .collect();
        let form = (c.redo.clone())
            .filter(|_| keys.contains(&classroom::DraftKey::Redo))
            .map(|q| {
                let n = q.read(cx).value().chars().count();
                let over = n > classroom::NOTE_MAX;
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .max_w(px(520.))
                    .child(Input::new(&q).small())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new("class-redo-go")
                                    .small()
                                    .primary()
                                    .label(classroom::REDO_SEND)
                                    .disabled(c.picking || over)
                                    .on_click(cx.listener(move |r, _, _, cx| {
                                        let note = classroom::draft_note(&q.read(cx).value());
                                        r.send_draft(note, cx)
                                    })),
                            )
                            .child(small(
                                format!("{n}／{}", classroom::NOTE_MAX),
                                if over { t.warn } else { t.muted },
                            )),
                    )
            });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(text.map(|w| small(w, t.muted).text_size(tx(13.))))
                .when(!keys.is_empty(), |d| d.child(ui::wrap().children(btns)))
                .children(form)
                .children(said)
                .into_any_element(),
        )
    }

    /// 地圖上面缺口那一塊（同網頁 GapSummary）：幾節沒教材、要你按幾件；書庫已有的一次全排；這週；拿掉的節可以放回來
    fn gaps_view(&self, tutor: &str, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = &self.classroom;
        let g = &c.gaps.as_ref().filter(|(x, g)| x == tutor && g.shown())?.1;
        let (ids, covers) = g.library();
        let lib = (!ids.is_empty()).then(|| {
            let n = ids.len();
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    Button::new("class-gaps-approve")
                        .small()
                        .primary()
                        .label(tutor_books::approve_label(n))
                        .disabled(c.picking)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            let ids = ids.clone();
                            r.class_send(
                                "gaps".into(),
                                move |a, t| {
                                    Ok(tutor_books::approved_text(a.approve_gap_books(t, &ids)?))
                                },
                                cx,
                            )
                        })),
                )
                .child(small(tutor_books::approve_help(covers), t.muted))
        });
        let line = g.summary_line();
        let dropped = (!g.dropped.is_empty()).then(|| {
            let rows = g.dropped.iter().map(|d| {
                let id = d.id;
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(tx(13.)).child(d.text()))
                    .child(
                        Button::new(("class-restore", id as usize))
                            .ghost()
                            .small()
                            .label(Resolve::Restore.label())
                            .disabled(c.picking)
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.class_send(
                                    "gaps".into(),
                                    move |a, t| {
                                        a.resolve_gap(t, id, &Resolve::Restore)?;
                                        Ok(Resolve::Restore.done_text().into())
                                    },
                                    cx,
                                )
                            })),
                    )
            });
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    Button::new("class-dropped")
                        .ghost()
                        .small()
                        .self_start()
                        .ml(px(-8.))
                        .label(tutor_books::dropped_head(g.dropped.len()))
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.classroom.dropped_open = !r.classroom.dropped_open;
                            cx.notify();
                        })),
                )
                .when(c.dropped_open, |d| d.children(rows))
        });
        Some(
            div()
                .max_w(px(720.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .when_some(line, |d, l| {
                    d.child(div().text_size(tx(13.)).text_color(rgb(t.warn)).child(l))
                        .child(small(tutor_books::GAP_HINT, t.muted))
                        .children(lib)
                        .child(small(g.week_line(), t.muted))
                })
                .children(dropped)
                .children(self.said_at("gaps", t))
                .into_any_element(),
        )
    }

    /// 說明裡的一節：能選的點開，底下兩顆鈕說清楚按了會怎樣
    fn section_row(
        &self,
        i: usize,
        s: classroom::SectionRow,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = &self.classroom;
        let gaps = (c.gaps.as_ref())
            .filter(|(x, _)| c.tutor.as_ref() == Some(x))
            .map(|g| &g.1);
        // 缺口帳是老師上次核對時記的：已經有教材的節不再列書
        let lack = matches!(s.seg, Seg::None | Seg::Book | Seg::Unlinked);
        let gap = gaps.and_then(|g| g.book_for(&s.key)).filter(|_| lack);
        let stuck = gaps.and_then(|g| g.stuck_for(&s.key));
        let opens = s.opens() || gap.is_some() || stuck.is_some();
        let open = opens && c.section.as_ref() == Some(&s.key);
        let said = c.said.clone().filter(|(k, ..)| *k == s.key);
        let inner = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .bg(seg_color(s.seg, t)),
            )
            .child(
                div()
                    .min_w_0()
                    .text_size(tx(13.))
                    .line_height(tx(18.))
                    .child(s.text.clone()),
            )
            .children(s.next.then(|| next_tag(t)))
            .child(div().flex_1())
            .child(small(s.label(), t.muted).flex_none());
        // 按了沒事的列不要亮
        let line = if opens {
            let key = s.key.clone();
            let mark = if open {
                Lucide::ChevronUp
            } else {
                Lucide::ChevronDown
            };
            let mark = Icon::new(mark).size(px(14.)).text_color(rgb(t.muted));
            ui::row(("class-section", i), t)
                .px(px(10.))
                .py(px(5.))
                .cursor_pointer()
                .child(inner.child(mark))
                .on_click(cx.listener(move |r, _, _, cx| {
                    let c = &mut r.classroom;
                    c.section = (c.section.as_ref() != Some(&key)).then(|| key.clone());
                    c.said = None;
                    cx.notify();
                }))
                .into_any_element()
        } else {
            (div().px(px(10.)).py(px(5.)))
                .child(inner.child(div().flex_none().w(px(14.))))
                .into_any_element()
        };
        let more = open.then(|| self.section_more(&s, gap, stuck, t, cx));
        let skip = (c.skip.as_ref())
            .filter(|k| k.key == s.key)
            .map(|k| self.skip_view(k, t, cx));
        let picks = (open && s.pick).then(|| {
            div()
                .pl(px(25.))
                .pr(px(10.))
                .pt(px(4.))
                .pb(px(8.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(classroom::PICKS.map(|(from_here, name, help)| {
                    let key = s.key.clone();
                    let b = Button::new(("class-take", usize::from(from_here)))
                        .small()
                        .label(name)
                        .disabled(c.picking)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            if from_here {
                                r.start_here(key.clone(), cx)
                            } else {
                                r.take_section(key.clone(), false, cx)
                            }
                        }));
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().flex_none().w(px(112.)).flex().child(if from_here {
                            b.secondary()
                        } else {
                            b.primary()
                        }))
                        .child(small(help, t.muted).flex_1().min_w_0())
                }))
        });
        // 先修沒過：點了跳到要先上的那一節、攤開它
        let wait = s.wait.clone().map(|(to, key, name)| {
            div()
                .id(("class-wait", i))
                .pl(px(25.))
                .pb(px(6.))
                .cursor_pointer()
                .text_size(tx(12.))
                .text_color(rgb(t.accent))
                .child(format!("要先上：{name}"))
                .on_click(cx.listener(move |r, _, _, cx| {
                    if r.classroom.picked != Some(to) {
                        r.pick_chapter(to, true, cx);
                    }
                    r.classroom.section = Some(key.clone());
                    cx.notify();
                }))
        });
        div()
            .mx(px(-10.))
            .child(line)
            .children(wait)
            .children(picks)
            .children(skip)
            .children(more)
            .children(said.map(|(_, words, bad)| {
                small(words, if bad { t.warn } else { t.accent })
                    .pl(px(25.))
                    .pb(px(8.))
            }))
            .into_any_element()
    }

    /// 攤開的一節底下：太淺卡在哪（淺在哪、開始、現在就請編纂重讀）、請老師重備這一堂、
    /// 找不到教材的三選一、補這一節的書和替代書（同網頁 ThinNeeds、Rebuild、GapStuck、SectionGap）
    fn section_more(
        &self,
        s: &classroom::SectionRow,
        gap: Option<&tutor_books::GapBook>,
        stuck: Option<&tutor_books::GapSection>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let c = &self.classroom;
        let key = s.key.clone();
        // 這一節的鈕：送出去，回來那一句寫在這一節底下
        let send = |id: &'static str, n: usize, label: SharedString, job: Job| {
            let key = key.clone();
            let job = std::cell::Cell::new(Some(job));
            Button::new((id, n))
                .small()
                .label(label)
                .disabled(c.picking)
                .on_click(cx.listener(move |r, _, _, cx| {
                    if let Some(job) = job.take() {
                        r.class_send(key.clone(), job, cx)
                    }
                }))
        };
        let mut d = div()
            .pl(px(25.))
            .pr(px(10.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.));
        if let Some(th) = &s.thin {
            d = d.child(small(th.line.clone(), t.muted).text_size(tx(13.)));
            if !th.needs.is_empty() {
                d = d.child(small("淺在哪：", t.muted)).children(
                    (th.needs.iter().enumerate())
                        .map(|(i, n)| small(format!("{}. {n}", i + 1), t.fg).pl(px(8.))),
                );
            }
            let mut keys = ui::wrap().ml(px(-8.));
            if let Some((id, label, said)) = th.start.clone() {
                keys = keys.child(
                    send(
                        "class-thin-start",
                        0,
                        label.into(),
                        Box::new(move |a, _| {
                            a.answer_suggestion(id, true)?;
                            Ok(said)
                        }),
                    )
                    .primary(),
                );
            }
            if let Some((label, said)) = th.refill.clone() {
                let k = s.key.clone();
                keys = keys.child(send(
                    "class-thin-refill",
                    0,
                    label.into(),
                    Box::new(move |a, t| {
                        a.refill_section(t, &k)?;
                        Ok(said)
                    }),
                ));
            }
            d = d.child(keys);
        }
        match s.rebuild {
            Some(classroom::Rebuild::Held) => d = d.child(small(classroom::REBUILD_HELD, t.muted)),
            Some(rb @ classroom::Rebuild::Go { started, .. }) => {
                let waiting = (c.tutor.as_ref())
                    .and_then(|x| c.courses.get(x))
                    .is_some_and(|x| x.teacher_wait.is_some());
                let k = s.key.clone();
                let go = move || -> Job {
                    let k = k.clone();
                    Box::new(move |a, t| {
                        a.rebuild_section(t, &k)?;
                        Ok(classroom::rebuilt_text(waiting))
                    })
                };
                if c.rebuild_ask.as_ref() == Some(&s.key) {
                    d = d
                        .child(small(classroom::REBUILD_ASK, t.warn).text_size(tx(13.)))
                        .child(
                            ui::wrap()
                                .ml(px(-8.))
                                .child(
                                    send("class-rebuild-go", 0, "確定重備".into(), go()).primary(),
                                )
                                .child(
                                    Button::new("class-rebuild-no")
                                        .ghost()
                                        .small()
                                        .label("不要")
                                        .on_click(cx.listener(|r, _, _, cx| {
                                            r.classroom.rebuild_ask = None;
                                            cx.notify();
                                        })),
                                ),
                        );
                } else {
                    let btn = if started {
                        let k = s.key.clone();
                        Button::new("class-rebuild")
                            .small()
                            .label(classroom::REBUILD_LABEL)
                            .disabled(c.picking)
                            .on_click(cx.listener(move |r, _, _, cx| {
                                r.classroom.rebuild_ask = Some(k.clone());
                                cx.notify();
                            }))
                    } else {
                        send("class-rebuild", 0, classroom::REBUILD_LABEL.into(), go())
                    };
                    d = d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(btn)
                            .child(small(rb.help(), t.muted).flex_1().min_w_0()),
                    );
                }
            }
            None => {}
        }
        if let Some(st) = stuck {
            let id = st.id;
            let resolve = move |r: Resolve| -> Job {
                Box::new(move |a, t| {
                    a.resolve_gap(t, id, &r)?;
                    Ok(r.done_text().into())
                })
            };
            d = d
                .child(small(tutor_books::STUCK_HEAD, t.warn).text_size(tx(13.)))
                .when(!st.tried.is_empty(), |d| {
                    d.child(small(format!("試過：{}", st.tried.join("、")), t.muted))
                })
                .child(small(tutor_books::STUCK_HELP, t.muted));
            match c.gap_book.as_ref().filter(|g| g.0 == id) {
                Some((_, qt, qa)) => {
                    let (qt, qa) = (qt.clone(), qa.clone());
                    let ok = !qt.read(cx).value().trim().is_empty();
                    d = d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .max_w(px(420.))
                            .child(Input::new(&qt).small())
                            .child(Input::new(&qa).small())
                            .child(
                                ui::wrap()
                                    .ml(px(-8.))
                                    .child(
                                        Button::new("class-gap-book-go")
                                            .small()
                                            .primary()
                                            .label("用這本書補")
                                            .disabled(!ok || c.picking)
                                            .on_click(cx.listener({
                                                let key = s.key.clone();
                                                move |r, _, _, cx| {
                                                    let (t, a) =
                                                        (qt.read(cx).value(), qa.read(cx).value());
                                                    if let Some(w) =
                                                        tutor_books::resolve_words(&t, &a)
                                                    {
                                                        r.class_send(key.clone(), resolve(w), cx);
                                                    }
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("class-gap-book-no")
                                            .ghost()
                                            .small()
                                            .label("取消")
                                            .on_click(cx.listener(|r, _, _, cx| {
                                                r.classroom.gap_book = None;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    );
                }
                None => {
                    d = d.child(
                        ui::wrap()
                            .ml(px(-8.))
                            .child(send(
                                "class-gap-own",
                                0,
                                Resolve::Own.label().into(),
                                resolve(Resolve::Own),
                            ))
                            .child(
                                Button::new("class-gap-book")
                                    .small()
                                    .label("我指定一本書")
                                    .disabled(c.picking)
                                    .on_click(cx.listener(move |r, _, window, cx| {
                                        let mut field =
                                            |hint: &'static str, cx: &mut Context<Self>| {
                                                cx.new(|cx| {
                                                    InputState::new(window, cx).placeholder(hint)
                                                })
                                            };
                                        let (qt, qa) =
                                            (field("書名", cx), field("作者（可以留空）", cx));
                                        r.classroom.gap_book = Some((id, qt, qa));
                                        cx.notify();
                                    })),
                            )
                            // 網頁也沒先問：拿掉的節在地圖上面「拿掉的節」放得回來
                            .child(
                                send(
                                    "class-gap-drop",
                                    0,
                                    Resolve::Drop.label().into(),
                                    resolve(Resolve::Drop),
                                )
                                .ghost(),
                            ),
                    );
                }
            }
        }
        if let Some(g) = gap {
            let err = |id: i64| {
                (c.book_err.as_ref())
                    .filter(|(x, _)| *x == id)
                    .map(|(_, w)| small(w.clone(), t.warn).text_size(tx(13.)))
            };
            // 書單那一筆比缺口帳新（按了書的鈕只重拿書單）
            let fresh = |b: &Book| -> Book {
                (c.books.as_ref())
                    .and_then(|(_, s)| s.books.iter().find(|x| x.id == b.id))
                    .unwrap_or(b)
                    .clone()
            };
            d = d.child(small(g.head(), t.muted));
            d = match &g.book {
                Some(b) => {
                    let b = fresh(b);
                    d.child(self.book_row(&b, t, cx).children(err(b.id)))
                }
                None => d.child(div().text_size(tx(13.)).child(g.text())),
            };
            if !g.alts.is_empty() {
                d = d.child(small(tutor_books::ALTS_HEAD, t.muted));
                for b in &g.alts {
                    let b = fresh(b);
                    d = d.child(self.book_row(&b, t, cx).pl(px(12.)).children(err(b.id)));
                }
            }
        }
        d
    }

    /// 給 Natasha 看的（#1196）：沒在上課時的教室首頁，我在上的課、各學院的老師、點開的那位老師
    pub(crate) fn classroom_seen(&self) -> Vec<String> {
        let c = &self.classroom;
        let mut out = vec!["教室".to_owned()];
        let Some(roster) = &c.roster else { return out };
        let name = |id: &str| {
            roster
                .tutors
                .get(id)
                .map_or(id.to_owned(), |t| t.topic.clone())
        };
        if !c.mine.is_empty() {
            out.push("【我在上的課】".to_owned());
            out.extend(c.mine.iter().map(|m| match m.due {
                0 => name(&m.tutor),
                n => format!("{}（{n} 節要複習）", name(&m.tutor)),
            }));
        }
        for col in &roster.colleges {
            let tutors: Vec<String> = (col.order.iter())
                .filter(|id| roster.tutors.contains_key(*id))
                .map(|id| name(id))
                .collect();
            if !tutors.is_empty() {
                out.push(format!("【{}】{}", col.name, tutors.join("、")));
            }
        }
        if let Some(tu) = &c.tutor {
            out.push(format!("點開的老師：{}", name(tu)));
        }
        out
    }

    pub(crate) fn classroom_view(
        &self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.api.is_none() {
            return self.shelf_view(t, cx);
        }
        let c = &self.classroom;
        if c.seat.is_some() {
            return div()
                .id("classroom")
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(crate::media::width_probe(c.width.clone()))
                .child(self.seat_view(c.width.get(), t, window, cx))
                .into_any_element();
        }
        let body = div()
            .max_w(px(PAGE_W))
            .pb(px(32.))
            .flex()
            .flex_col()
            .gap(px(32.));
        let body = match (&c.roster, &c.note) {
            (_, Some(n)) => body.child(
                ui::empty(Lucide::CloudOff, n.clone(), None, t).child(
                    Button::new("class-retry")
                        .small()
                        .label("再試一次")
                        .on_click(cx.listener(|r, _, _, cx| r.load_classroom(cx))),
                ),
            ),
            (None, _) => body.child(
                self.late("class", t, cx, Self::load_classroom)
                    // 還沒拿到：照這頁的樣子，先一張大的、再兩欄小的
                    .unwrap_or_else(|| {
                        (div().flex().flex_col().gap(px(12.)))
                            .child(ui::bone_cards(1, 1, 128.))
                            .child(ui::bone_cards(2, 4, 112.))
                    }),
            ),
            // 要你動手的放最上面：放在老師那裡要往下捲才看得到
            (Some(roster), None) => body
                .children(self.old_line("class", t, cx, Self::load_classroom))
                .children({
                    // 夠寬就兩件並排，不留右半邊空白
                    let todo = [self.bulk_view(roster, t, cx), self.find_view(roster, t, cx)];
                    let wide = c.width.get() >= 720.;
                    let both = wide && todo.iter().all(Option::is_some);
                    let todo = todo.into_iter().flatten().collect::<Vec<_>>();
                    (!todo.is_empty()).then(|| {
                        div()
                            .flex()
                            .gap(px(32.))
                            .when(!both, |d| d.flex_col())
                            .children(
                                todo.into_iter()
                                    .map(|x| div().min_w_0().when(both, |d| d.flex_1()).child(x)),
                            )
                    })
                })
                .children((!c.mine.is_empty()).then(|| self.mine_row(roster, t, cx)))
                .children((!c.needs.is_empty()).then(|| self.needs_view(roster, t, cx)))
                .children((!c.talks.is_empty()).then(|| self.talks_view(t, cx)))
                .child(self.colleges(roster, t, cx))
                .children(c.tutor.as_ref().map(|tu| {
                    (div().id("class-tutor"))
                        .anchor_scroll(Some(c.tutor_anchor().clone()))
                        .child(self.tutor_view(roster, tu, t, cx))
                })),
        };
        div()
            .id("classroom")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&c.page)
            .mx(px(-BLEED))
            .px(px(BLEED))
            .pt(px(1.)) // 第一張卡的上緣線不被捲動區切掉
            .child(crate::media::width_probe(c.width.clone()))
            .child(body)
            .into_any_element()
    }

    /// 進行中：這頁的主角。第一條（後端排的順序）放大，其他的小一號；點了選那位老師，「上課」直接進教室
    fn mine_row(&self, roster: &Roster, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.classroom;
        let one = |i: usize, m: &MineRow, cx: &mut Context<Self>| {
            let lead = i == 0;
            let topic = (roster.tutors.get(&m.tutor)).map_or(m.tutor.as_str(), |w| &w.topic);
            let track = (c.courses.get(&m.tutor))
                .and_then(|x| x.tracks.iter().find(|tr| tr.title == m.track));
            let next = track.map(|tr| match &tr.next {
                Some(n) => format!("下一節：{} {}", n.no, n.title),
                None => tr.status_text.clone(),
            });
            let (tutor, seat) = (m.tutor.clone(), m.tutor.clone());
            let button = Button::new(("class-mine-go", i))
                .label("上課")
                .on_click(cx.listener(move |r, _, _, cx| {
                    cx.stop_propagation();
                    r.enter_seat(seat.clone(), cx)
                }));
            ui::card(t)
                .id(("class-mine", i))
                .min_w_0()
                .flex_1()
                .p(px(if lead { 20. } else { 16. }))
                .flex()
                .flex_col()
                .gap(px(if lead { 16. } else { 12. }))
                .cursor_pointer()
                .hover(|s| s.shadow(ui::card_hover(t)))
                .on_click(cx.listener(move |r, _, _, cx| r.pick_tutor(tutor.clone(), cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(ui::seal(topic, if lead { 44. } else { 32. }, t))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    // 換行不截短：gpui 逐字量寬，中文標點量得偏窄，「…」會被切掉
                                    div()
                                        .text_size(tx(if lead { 18. } else { 14. }))
                                        .line_height(tx(if lead { 26. } else { 20. }))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(m.track.clone()),
                                )
                                .child(small(topic, t.muted)),
                        )
                        .child(if lead {
                            button.primary()
                        } else {
                            button.ghost().small()
                        }),
                )
                .children(next.map(|s| {
                    div()
                        .truncate()
                        .text_size(tx(13.))
                        .text_color(rgb(if lead { t.fg } else { t.muted }))
                        .child(s)
                }))
                .child(
                    div()
                        .mt_auto()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .children(track.map(|tr| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(crate::shelf::bar(pct(tr), t))
                        }))
                        .children(track.map(|tr| small(passed(tr), t.muted)))
                        .children(
                            (m.due > 0).then(|| small(format!("今天複習 {} 張", m.due), t.warn)),
                        ),
                )
        };
        let mut cards = c.mine.iter().enumerate();
        let lead = cards.next().map(|(i, m)| one(i, m, cx));
        let cols = if c.width.get() < 560. { 1 } else { 2 };
        let rest: Vec<_> = cards.map(|(i, m)| one(i, m, cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(ui::heading("進行中"))
            .children(lead.map(|d| div().flex().child(d)))
            .when(!rest.is_empty(), |d| {
                d.child(div().grid().grid_cols(cols).gap(px(12.)).children(rest))
            })
            .into_any_element()
    }

    /// 想學的：說過要學什麼、做到哪，做好的課、頁、影片點了就開
    fn needs_view(&self, roster: &Roster, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.classroom;
        let shown = if c.needs_all { c.needs.len() } else { FEW };
        let rows = c.needs.iter().take(shown).map(|n| {
            let links: Vec<_> = (n.data.links.iter().enumerate())
                .filter_map(|(i, l)| self.record_link(roster, n.id, i, l, cx))
                .collect();
            // 他自己說的那句優先，沒有才寫目的
            let said = (n.quote.clone().filter(|q| !q.is_empty()))
                .map(|q| format!("「{q}」"))
                .or_else(|| (!n.data.purpose.is_empty()).then(|| n.data.purpose.clone()));
            div()
                .flex()
                .gap(px(16.))
                .py(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(n.data.topic.clone()),
                        )
                        .children(said.map(|s| small(s, t.muted)))
                        .children(
                            (!links.is_empty())
                                .then(|| ui::wrap().pt(px(4.)).ml(px(-8.)).children(links)),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(ui::dot(match n.status() {
                            "完成" => t.ok,
                            "進行中" => t.accent,
                            _ => t.line,
                        }))
                        .child(small(n.status().to_owned(), t.muted)),
                )
        });
        div()
            .flex()
            .flex_col()
            .child(ui::heading("想學的").pb(px(4.)))
            .children(rows)
            .children(more("class-needs", c.needs.len(), c.needs_all).map(|b| {
                b.on_click(cx.listener(|r, _, _, cx| {
                    r.classroom.needs_all = !r.classroom.needs_all;
                    cx.notify();
                }))
            }))
            .into_any_element()
    }

    /// 做好的東西：課選那位老師、Wiki 開那一頁、影片開那一集；開不了的不畫
    fn record_link(
        &self,
        roster: &Roster,
        need: i64,
        i: usize,
        l: &Link,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        let label = match l.kind.as_str() {
            "course" => roster.tutors.get(&l.at)?.topic.clone(),
            _ => l.label()?,
        };
        let icon = match l.kind.as_str() {
            "wiki" => Lucide::BookOpenText,
            "video" => Lucide::Play,
            _ => Lucide::GraduationCap,
        };
        let l = l.clone();
        Some(
            Button::new(SharedString::from(format!("need-{need}-{i}")))
                .ghost()
                .small()
                .icon(icon)
                .label(label)
                .on_click(cx.listener(move |r, _, window, cx| match l.kind.as_str() {
                    "course" => {
                        r.pick_tutor(l.at.clone(), cx);
                        r.classroom.tutor_anchor().clone().scroll_to(window, cx);
                    }
                    "video" => r.open_media_id(l.at.clone(), window, cx),
                    _ => {
                        r.open_wiki(l.at.clone(), true, cx);
                        r.go(Section::Wiki, cx);
                    }
                })),
        )
    }

    /// 討論結論：標題、日期、結論前兩行；點開看全文、不同意見、還沒有答案的
    fn talks_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.classroom;
        let shown = if c.talks_all { c.talks.len() } else { FEW };
        let rows = c.talks.iter().take(shown).map(|k| {
            let (id, open) = (k.id, c.talk == Some(k.id));
            let d = &k.data;
            let body = div().text_size(tx(13.)).line_height(tx(20.));
            let line = (c.width.get() - 24.) / crate::theme::unpx(tx(13.));
            let meta = [Some(d.date.clone()).filter(|s| !s.is_empty()), k.checked()];
            let meta: Vec<_> = meta.into_iter().flatten().collect();
            ui::row(("talk", id as u64), t)
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(4.))
                .on_click(cx.listener(move |r, _, _, cx| {
                    let c = &mut r.classroom;
                    c.talk = (c.talk != Some(id)).then_some(id);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(16.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_weight(FontWeight::MEDIUM)
                                .child(d.topic.clone()),
                        )
                        .child(small(meta.join(" · "), t.muted).flex_none()),
                )
                .child(if open {
                    body.child(d.conclusion.clone())
                } else {
                    body.text_color(rgb(t.muted))
                        .line_clamp(2)
                        .text_ellipsis()
                        .child(ui::clipped(&d.conclusion, line, 2))
                })
                .when(open, |r| {
                    r.children(d.dissent.iter().map(|x| {
                        let who = items::role_name(&x.role);
                        small(format!("{who}有不同意見：{}", x.view), t.warn)
                    }))
                    .children((d.open.iter()).map(|x| small(format!("還沒有答案：{x}"), t.muted)))
                })
        });
        div()
            .flex()
            .flex_col()
            .child(ui::heading("討論結論").pb(px(4.)))
            .child(div().mx(px(-12.)).flex().flex_col().children(rows))
            .children(more("class-talks", c.talks.len(), c.talks_all).map(|b| {
                b.on_click(cx.listener(|r, _, _, cx| {
                    r.classroom.talks_all = !r.classroom.talks_all;
                    cx.notify();
                }))
            }))
            .into_any_element()
    }

    /// 「全部核可」按下去：拿每一科現在的草稿，列出來
    fn bulk_ask(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        self.classroom.bulk = Bulk::Loading;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.pending_drafts() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                r.classroom.bulk = match got {
                    Ok(l) => Bulk::Ask(l, HashSet::new()),
                    Err(ApiError::Unauthorized) => return r.expired(),
                    Err(e) => Bulk::Said(vec![(failure(&e), false)]),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// 確定核可：一科一科送，沒成功的不擋別科；送完重拿名冊，選著的那位的地圖也重拿
    fn bulk_send(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Bulk::Ask(l, off) = std::mem::replace(&mut self.classroom.bulk, Bulk::Sending) else {
            return;
        };
        let l: Vec<_> = (l.into_iter())
            .filter(|p| !off.contains(&p.tutor))
            .collect();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(
                    async move { Ok::<_, ApiError>((a.approve_all(&l)?, a.tutor_roster().ok())) },
                )
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let c = &mut r.classroom;
                match got {
                    Ok((sent, roster)) => {
                        c.bulk = Bulk::Said(
                            (classroom::sent_lines(&sent).into_iter())
                                .map(|(s, ok)| (s.into(), ok))
                                .collect(),
                        );
                        if roster.is_some() {
                            c.roster = roster;
                        }
                        (c.draft, c.approve_ask, c.approved) = (false, None, None);
                        (c.picked, c.section, c.said) = (None, None, None);
                        if let Some(t) = c.tutor.clone() {
                            r.refresh_tutor(t, cx);
                        }
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => c.bulk = Bulk::Said(vec![(failure(&e), false)]),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 首頁那一塊「N 科課綱等你核可」：不到兩科、也沒有在核可就不畫
    fn bulk_view(&self, roster: &Roster, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let head = roster.drafts_line();
        let bulk = &self.classroom.bulk;
        if head.is_none() && matches!(bulk, Bulk::Idle) {
            return None;
        }
        let start = (head.is_some()).then(|| {
            Button::new("class-bulk")
                .primary()
                .small()
                .label("全部核可")
                .disabled(matches!(bulk, Bulk::Loading | Bulk::Sending))
                .on_click(cx.listener(|r, _, _, cx| r.bulk_ask(cx)))
        });
        let close = |id: &'static str, label: &'static str, cx: &mut Context<Self>| {
            (Button::new(id).ghost().small().label(label)).on_click(cx.listener(|r, _, _, cx| {
                r.classroom.bulk = Bulk::Idle;
                cx.notify();
            }))
        };
        let keys = || div().flex().flex_wrap().items_center().gap(px(8.));
        let line = |s: SharedString, c| small(s, c).text_size(tx(13.));
        let body = div().flex().flex_col().items_start().gap(px(8.));
        let body = match bulk {
            Bulk::Idle => body.children(start),
            Bulk::Loading => (body.child(line("讀取各科的草稿…".into(), t.muted))).children(start),
            Bulk::Sending => body.child(line("核可中，一科一科送…".into(), t.muted)),
            Bulk::Said(l) => body
                .children(
                    (l.iter()).map(|(s, ok)| line(s.clone(), if *ok { t.ok } else { t.warn })),
                )
                .child(
                    keys()
                        .children(start)
                        .child(close("class-bulk-ok", "知道了", cx)),
                ),
            Bulk::Ask(l, off) => {
                let n = (l.iter())
                    .filter(|p| p.id.is_some() && !off.contains(&p.tutor))
                    .count();
                let rows = l.iter().map(|p| {
                    let id = p.tutor.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            Checkbox::new(SharedString::from(format!("class-bulk-{id}")))
                                .label(p.name.clone())
                                .checked(p.id.is_some() && !off.contains(&p.tutor))
                                .disabled(p.id.is_none())
                                .on_change(cx.listener(move |r, on: &bool, _, cx| {
                                    if let Bulk::Ask(_, off) = &mut r.classroom.bulk {
                                        if *on {
                                            off.remove(&id);
                                        } else {
                                            off.insert(id.clone());
                                        }
                                    }
                                    cx.notify();
                                })),
                        )
                        .children(p.note.clone().map(|s| small(s, t.muted)))
                });
                let rows: Vec<_> = rows.collect();
                // 確定鈕在名單上面：名單長時不會落在畫面外
                (body.child(line(classroom::APPROVE_ALL_ASK.into(), t.fg)))
                    .child(
                        keys()
                            .child(
                                Button::new("class-bulk-go")
                                    .primary()
                                    .small()
                                    .label(format!("確定核可 {n} 科"))
                                    .disabled(n == 0)
                                    .on_click(cx.listener(|r, _, _, cx| r.bulk_send(cx))),
                            )
                            .child(close("class-bulk-no", "先不要", cx)),
                    )
                    .children(rows)
            }
        };
        Some(
            div()
                .flex()
                .flex_col()
                .child(ui::heading(head.unwrap_or_else(|| "核可課綱".into())).pb(px(4.)))
                .child(body)
                .into_any_element(),
        )
    }

    /// 「全部開始找檔」：一本一本送，沒成功的不擋別本；送完重拿名單和選著那位的書單
    fn find_all(&mut self, cx: &mut Context<Self>) {
        let c = &mut self.classroom;
        let Some(api) = self.api.clone().filter(|_| !c.finding) else {
            return;
        };
        (c.finding, c.found) = (true, vec![]);
        let l = c.suggested.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let (lines, left) = cx
                .background_executor()
                .spawn(async move { (a.search_all(&l), a.suggested_books().ok()) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let c = &mut r.classroom;
                c.finding = false;
                c.found = lines.into_iter().map(|(s, ok)| (s.into(), ok)).collect();
                if let Some(l) = left {
                    c.suggested = l;
                }
                if let Some(t) = c.tutor.clone() {
                    r.load_books(t, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 首頁「老師建議的 N 本書還沒找檔」：只列候選、不下載，所以按一次就送
    fn find_view(&self, roster: &Roster, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = &self.classroom;
        let head = tutor_books::suggested_line(&c.suggested);
        if head.is_none() && c.found.is_empty() {
            return None;
        }
        let list = if head.is_some() {
            &c.suggested[..]
        } else {
            &[]
        };
        // 名單平常收著：這頁的主角是底下的課
        let shown = if c.suggested_all { list.len() } else { 0 };
        let rows = list.iter().take(shown).map(|b| {
            let who = (roster.tutors.get(&b.tutor)).map_or(&b.tutor, |x| &x.topic);
            div()
                .flex()
                .items_baseline()
                .gap(px(12.))
                .child(div().min_w_0().child(b.title.clone()))
                .child(small(who.clone(), t.muted).flex_none())
        });
        let hint = if c.finding {
            "一本一本送出中…"
        } else {
            tutor_books::SEARCH_ALL_HINT
        };
        let line = |s: SharedString, c| small(s, c).text_size(tx(13.));
        let keys = (div().flex().flex_none().items_center().gap(px(4.)))
            .children((!list.is_empty()).then(|| {
                Button::new("class-find-more")
                    .ghost()
                    .small()
                    .label(if c.suggested_all {
                        "收起"
                    } else {
                        "看名單"
                    })
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.classroom.suggested_all = !r.classroom.suggested_all;
                        cx.notify();
                    }))
            }))
            .children(head.is_some().then(|| {
                Button::new("class-find")
                    .small()
                    .label("全部開始找檔")
                    .disabled(c.finding)
                    .on_click(cx.listener(|r, _, _, cx| r.find_all(cx)))
            }))
            .children((!c.found.is_empty()).then(|| {
                (Button::new("class-find-ok").ghost().small().label("知道了")).on_click(
                    cx.listener(|r, _, _, cx| {
                        r.classroom.found.clear();
                        cx.notify();
                    }),
                )
            }));
        Some(
            ui::card(t)
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            Icon::new(Lucide::BookOpenText)
                                .size(px(18.))
                                .flex_none()
                                .text_color(rgb(t.muted)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(200.))
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div().font_weight(FontWeight::MEDIUM).child(
                                        head.clone().unwrap_or_else(|| "老師建議的書".into()),
                                    ),
                                )
                                .children(head.is_some().then(|| line(hint.into(), t.muted))),
                        )
                        .child(keys),
                )
                .children(
                    (c.found.iter())
                        .map(|(s, ok)| line(s.clone(), if *ok { t.ok } else { t.warn })),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    /// 各學院的老師：有課綱的可以點，沒有的淡掉
    fn colleges(&self, roster: &Roster, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.classroom;
        let rows = roster.colleges.iter().map(|col| {
            let chips = (col.order.iter())
                .filter_map(|id| roster.tutors.get(id).map(|tu| (id, tu)))
                .map(|(id, tu)| {
                    let has = c.courses.contains_key(id);
                    let on = c.tutor.as_deref() == Some(id.as_str());
                    let tutor = id.clone();
                    Button::new(SharedString::from(format!("class-t-{id}")))
                        .ghost()
                        .small()
                        .rounded(ButtonRounded::Size(px(16.)))
                        .h(px(32.))
                        .pl(px(5.))
                        .pr(px(12.))
                        .accessibility_label(tu.topic.clone())
                        .selected(on)
                        .text_color(rgb(if on { t.fg } else { t.muted }))
                        .when(on, |b| b.bg(rgb(t.sel)))
                        .when(!has && !tu.draft, |b| {
                            b.opacity(0.5).tooltip("這位老師還沒有課綱")
                        })
                        .when(tu.draft, |b| b.tooltip("新課綱排好了，等你核可"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(tx(13.))
                                .child(ui::seal(&tu.topic, 22., t))
                                .child(tu.topic.clone())
                                .children(tu.draft.then(|| ui::dot(t.accent))),
                        )
                        .on_click(cx.listener(move |r, _, _, cx| r.pick_tutor(tutor.clone(), cx)))
                });
            div()
                .flex()
                .items_start()
                .child(
                    div()
                        .w(px(64.))
                        .flex_none()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(col.name.clone()),
                )
                .child(ui::wrap().children(chips))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(ui::heading("老師").pb(px(4.)))
            .children(rows)
            .into_any_element()
    }

    /// 一位老師：停著的那一句、每條主題線、課程地圖
    fn tutor_view(
        &self,
        roster: &Roster,
        tutor: &str,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = &self.classroom;
        let name = (roster.tutors.get(tutor)).map_or(tutor.to_owned(), |w| w.topic.clone());
        let head = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(ui::seal(&name, 28., t))
            .child(ui::heading(name));
        let course = c.courses.get(tutor);
        let syl = c.syllabus.as_ref().filter(|(x, ..)| x == tutor);
        let bar = syl.and_then(|(_, s)| self.draft_bar(s, t, cx));
        // 看草稿時，檢查沒過的、提醒的全部列在地圖下面
        let notes = syl.and_then(|(_, s)| {
            let d = s.draft_shown()?;
            let l: Vec<_> = (d.remarks())
                .map(|x| small(format!("· {x}"), t.muted).text_size(tx(13.)))
                .collect();
            let on = (c.draft || s.current().is_none()) && !l.is_empty();
            on.then(|| {
                div()
                    .max_w(px(720.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::heading("檢查時標的"))
                    .children(l)
            })
        });
        let map: AnyElement = match (syl, &c.syl_note) {
            (_, Some(n)) => div()
                .flex()
                .items_center()
                .gap(px(12.))
                .text_color(rgb(t.muted))
                .child(n.clone())
                .child(late::retry("syllabus", cx, Self::load_map))
                .into_any_element(),
            (None, _) => self
                .late("syllabus", t, cx, Self::load_map)
                .unwrap_or_else(|| ui::bones(4))
                .into_any_element(),
            (Some((_, s)), None) => match self.course_map() {
                Some((a, m)) => div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .children(self.old_line("syllabus", t, cx, Self::load_map))
                    .child(self.map_view(a, m, t, cx))
                    .into_any_element(),
                None => div()
                    .text_color(rgb(t.muted))
                    .child(s.empty_text())
                    .into_any_element(),
            },
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            // 還沒有核可的課綱就沒有課可以上
            .child(head.children(course.map(|_| {
                let tu = tutor.to_owned();
                Button::new("class-seat")
                    .small()
                    .label("上課")
                    .on_click(cx.listener(move |r, _, _, cx| r.enter_seat(tu.clone(), cx)))
            })))
            .children(
                (course.and_then(|x| x.teacher_wait.clone()))
                    .map(|w| div().text_size(tx(13.)).text_color(rgb(t.warn)).child(w)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .children((course.iter().flat_map(|x| &x.tracks)).map(|tr| track_row(tr, t))),
            )
            .child(ui::heading("課程地圖").mt(px(20.)))
            .children(syl.and_then(|(_, s)| self.syllabus_bar(s, t, cx)))
            .children(bar)
            .children(self.gaps_view(tutor, t, cx))
            .children(syl.and_then(|(_, s)| self.teacher_view(s, t, cx)))
            .child(map)
            .children(notes)
            .children((tutor == game::TUTOR).then(|| self.game_view(t, cx)))
            .children(self.books_view(tutor, t, cx))
            .into_any_element()
    }
}

/// 「全部 N 筆」「收起」；沒有更多就不畫
fn more(id: &'static str, n: usize, all: bool) -> Option<Button> {
    (n > FEW).then(|| {
        Button::new(id)
            .ghost()
            .small()
            .self_start()
            .ml(px(-8.))
            .label(if all {
                "收起".into()
            } else {
                format!("全部 {n} 筆")
            })
    })
}

fn small(s: impl Into<SharedString>, c: u32) -> gpui_kit::Div {
    div()
        .text_size(tx(12.))
        .line_height(tx(18.))
        .text_color(rgb(c))
        .child(s.into())
}

/// 過關幾成（0–100）
fn pct(tr: &classroom::Track) -> f64 {
    f64::from(tr.passed) / f64::from(tr.total.max(1)) * 100.
}

fn passed(tr: &classroom::Track) -> String {
    format!("{}／{} 節", tr.passed, tr.total)
}

/// 一條主題線的一列：名字和程度、狀態句（下一節、要先學、要你動手的、教材更新）、過關幾節。
/// 一章一章的樣子在下面的課程地圖，這裡不再畫一次
fn track_row(tr: &classroom::Track, t: &Tokens) -> AnyElement {
    let step = tr.step_text.clone().map(|s| {
        let pct = tr.pct.map(|p| format!(" · {p:.0}%")).unwrap_or_default();
        format!("{s}{pct}")
    });
    let at = (tr.at.as_ref())
        .filter(|_| tr.next.is_none())
        .map(|a| format!("在「{a}」"));
    div()
        .flex()
        .gap(px(16.))
        .py(px(12.))
        .child(
            div()
                .w(px(120.))
                .flex_none()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr.title.clone()),
                )
                .children(tr.level.clone().map(|l| small(l, t.muted))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(tx(13.)).child(tr.status_text.clone()))
                .children(
                    (tr.next.as_ref())
                        .map(|n| small(format!("下一節：{} {}", n.no, n.title), t.muted)),
                )
                .children(at.map(|s| small(s, t.muted)))
                .children(step.map(|s| small(s, t.muted)))
                .children(tr.needs_text.clone().map(|s| small(s, t.warn)))
                .children(tr.todo_line.as_ref().map(|l| {
                    small(
                        l.text.clone(),
                        if l.tone == "you" { t.warn } else { t.muted },
                    )
                }))
                .children(tr.updated_text.clone().map(|s| small(s, t.muted))),
        )
        .child(
            div()
                .w(px(148.))
                .flex_none()
                .h(px(20.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(div().flex_1().child(crate::shelf::bar(pct(tr), t)))
                // 同寬靠右，每列的進度線才一樣長
                .child(small(passed(tr), t.muted).w(px(60.)).text_right()),
        )
        .into_any_element()
}

/// 色帶上一段的顏色
fn seg_color(s: Seg, t: &Tokens) -> gpui_kit::Rgba {
    match s {
        Seg::Passed => rgb(t.ok),
        Seg::Ready => rgb(t.accent),
        // 可以上、只是淺：主色淡一半
        Seg::Thin => ui::tint(t.accent, 0x70),
        Seg::Unlinked => rgb(t.warn),
        Seg::Book => rgb(t.muted),
        Seg::None => rgb(t.line),
    }
}

/// 這一頁最寬
const PAGE_W: f32 = 1180.;

/// 攤開的說明上下的空：上 8、下 16
const CARD_GAP: f32 = 24.;

/// 一章的狀態：小圓點的顏色
fn state_color(s: ChapterState, t: &Tokens) -> u32 {
    match s {
        ChapterState::Done => t.ok,
        ChapterState::Open => t.accent,
        ChapterState::Waiting => t.line,
    }
}

/// 「下一堂」小標
fn next_tag(t: &Tokens) -> gpui_kit::Div {
    div()
        .flex_none()
        .h(px(18.))
        .px(px(8.))
        .rounded_full()
        .bg(rgb(t.accent))
        .text_size(tx(12.))
        .line_height(px(18.))
        .text_color(rgb(t.on_accent))
        .child("下一堂")
}

impl Root {
    /// 課程地圖：每排左邊線名、上面程度名，一格一章，格子裡一條色帶（一段一節），線是要先學（跨線的是虛線）。
    /// 點一章：連到它的線和章亮著、其他變淡，說明在那一排下面攤開。照排好的座標畫，太寬就橫向捲
    fn map_view(&self, a: &Active, mut m: Map, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.classroom;
        let picked = c.picked.filter(|&p| p < m.nodes.len());
        let kind = c.kind;
        let links = picked.map_or(Vec::new(), |p| m.links(p));
        let card = picked.and_then(|p| {
            let mut d = a.detail(&m, p)?;
            let y = m.open_gap(m.nodes[p].track, c.card_h.get() + CARD_GAP);
            // 橫向捲動時說明留在看得到的地方
            let x = -crate::theme::unpx(c.map_x.offset().x);
            let w = m.w.min(c.width.get()).min(PAGE_W);
            let h = c.card_h.clone();
            let rows = (std::mem::take(&mut d.sections).into_iter().enumerate())
                .map(|(i, s)| self.section_row(i, s, t, cx))
                .collect();
            let body = chapter_card(d, rows, w, t, cx).child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, _| {
                        let now = crate::theme::unpx(b.size.height);
                        if (now - h.get()).abs() > 0.5 {
                            h.set(now);
                            window.on_next_frame(|w, _| w.refresh());
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
            Some(body.absolute().left(px(x)).top(px(y + 8.)))
        });
        let mut layer = div().relative().w(px(m.w)).h(px(m.h)).flex_none();
        for row in &m.rows {
            let tr = &a.tracks[row.track];
            // 一排深一排淺，分得出主題線
            if row.track % 2 == 0 {
                layer = layer.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(row.y))
                        .w(px(m.w))
                        .h(px(row.h))
                        .rounded(px(ui::CARD_R))
                        .bg(ui::tint(t.fg, 0x08)),
                );
            }
            layer = layer
                .child(
                    div()
                        .absolute()
                        .left(px(12.))
                        .top(px(row.y + classroom::PAD_Y + classroom::LEVEL_H + 6.))
                        .w(px(classroom::LABEL_W - 20.))
                        .text_size(tx(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_clamp(3)
                        .child(tr.title.clone()),
                )
                .children(row.levels.iter().zip(&tr.levels).map(|((x, y), lv)| {
                    div()
                        .absolute()
                        .left(px(*x))
                        .top(px(*y - 16.))
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(lv.name.clone())
                }));
        }
        // 點開一章時，連到它的線最後畫、有箭頭，其他的淡到快看不見
        let faint = if picked.is_some() { 0x20 } else { 0x80 };
        let mut edges: Vec<_> = (m.edges.iter())
            .filter(|e| !links.contains(e))
            .map(|e| (m.edge_curve(e), e.cross, false))
            .collect();
        edges.extend(links.iter().map(|e| (m.edge_curve(e), e.cross, true)));
        let (line, accent) = (ui::tint(t.muted, faint), rgb(t.accent));
        layer = layer.child(
            canvas(
                |_, _, _| {},
                move |b, _, window, _| {
                    let p = |(x, y): (f32, f32)| point(b.origin.x + px(x), b.origin.y + px(y));
                    for (c, cross, on) in &edges {
                        let color = if *on { accent } else { line };
                        let mut pb = PathBuilder::stroke(px(if *on { 1.8 } else { 1.4 }));
                        if *cross {
                            pb = pb.dash_array(&[px(4.), px(3.)]);
                        }
                        pb.move_to(p(c[0]));
                        pb.cubic_bezier_to(p(c[3]), p(c[1]), p(c[2]));
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, color);
                        }
                        if !on {
                            continue;
                        }
                        // 進格子的地方都是水平的，箭頭只有往左、往右
                        let ((x, y), back) = (c[3], (c[2].0 - c[3].0).signum() * 7.);
                        let mut pb = PathBuilder::fill();
                        pb.move_to(p((x, y)));
                        pb.line_to(p((x + back, y - 4.)));
                        pb.line_to(p((x + back, y + 4.)));
                        pb.close();
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, color);
                        }
                    }
                },
            )
            .absolute()
            .left_0()
            .top_0()
            .size_full(),
        );
        for (i, n) in m.nodes.iter().enumerate() {
            let ch = &a.tracks[n.track].levels[n.level].chapters[n.chapter];
            let segs = a.segs(ch);
            let state = chapter_state(&segs);
            let here = (a.target.as_ref()).is_some_and(|k| ch.sections.iter().any(|s| s.key == *k));
            let lit = match kind {
                Some(k) => segs.contains(&k),
                None => {
                    picked.is_none_or(|p| p == i) || links.iter().any(|e| e.from == i || e.to == i)
                }
            };
            // 卡片浮起來；教材還沒到的只有虛線框，看得出還是空的
            let face = match state {
                ChapterState::Waiting => div()
                    .rounded(px(8.))
                    .bg(rgb(t.bg))
                    .border_1()
                    .border_dashed()
                    .border_color(ui::tint(t.muted, 0x70))
                    .text_color(rgb(t.muted)),
                ChapterState::Done => ui::card(t).rounded(px(8.)).child(
                    // 過關的底淡淡一層綠（卡片的底要是實的，線才不會透過來）
                    div()
                        .absolute()
                        .size_full()
                        .rounded(px(8.))
                        .bg(ui::tint(t.ok, 0x24)),
                ),
                ChapterState::Open => ui::card(t).rounded(px(8.)),
            };
            let title = format!("{} {}", n.no, ch.title);
            let face = face
                .id(("class-map-node", i))
                .absolute()
                .left(px(n.x))
                .top(px(n.y))
                .w(px(m.node_w))
                .h(px(classroom::NODE_H))
                .cursor_pointer()
                // 聚焦時淡但看得出還在（太淡會像「沒有教材」，站長 12/18 誤會過）；點圖例篩選時要對比夠
                .when(!lit, |d| d.opacity(if kind.is_some() { 0.35 } else { 0.6 }))
                .when(here || picked == Some(i), |d| {
                    d.border_2().border_color(rgb(t.accent))
                })
                .hover({
                    let s = ui::card_hover(t);
                    move |d| d.shadow(s)
                })
                .on_click(cx.listener(move |r, _, _, cx| r.pick_chapter(i, false, cx)))
                .child(
                    div()
                        .absolute()
                        .left(px(10.))
                        .right(px(10.))
                        .top(px(5.))
                        .text_size(tx(12.))
                        .line_height(tx(16.))
                        .child(ui::clipped(&title, (m.node_w - 20.) / 12., 2)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(10.))
                        .right(px(10.))
                        .bottom(px(5.))
                        .h(px(6.))
                        .flex()
                        .gap(px(2.))
                        .children((segs.iter().enumerate()).map(|(i, s)| {
                            let tip = s.label();
                            div()
                                .id(("seg", n.y as usize * 10_000 + n.x as usize + i))
                                .flex_1()
                                .h_full()
                                .rounded_full()
                                .bg(seg_color(*s, t))
                                .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                        })),
                );
            layer = layer.child(face).children(here.then(|| {
                next_tag(t)
                    .absolute()
                    .left(px(n.x + m.node_w - 62.))
                    .top(px(n.y - 10.))
                    // 跟底色混，不用透明：不然後面那一格的框線會透出來
                    .when(!lit, |d| d.bg(rgb(mix(t.bg, t.accent, 0.35))))
            }));
        }
        let count = Seg::counts(
            m.nodes
                .iter()
                .flat_map(|n| a.segs(&a.tracks[n.track].levels[n.level].chapters[n.chapter])),
        );
        let legend = Seg::ALL.map(|s| {
            let n = count[Seg::ALL.iter().position(|k| *k == s).unwrap_or(5)];
            div()
                .id(("legend", s as usize))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .when(kind == Some(s), |d| d.text_color(rgb(t.fg)))
                .tooltip(|w, cx| Tooltip::new("只亮有這種的章，再點取消").build(w, cx))
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.classroom.kind = (r.classroom.kind != Some(s)).then_some(s);
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(12.))
                        .h(px(6.))
                        .rounded(px(3.))
                        .bg(seg_color(s, t)),
                )
                .child(format!("{} {n}", s.label()))
        });
        // 虛線也畫出來，不用字說明哪種線
        let dash = || div().w(px(4.)).h(px(1.5)).bg(rgb(t.muted));
        let cross = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .children([dash(), dash(), dash()])
            .child(div().pl(px(4.)).child("跨主題線的先修"));
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(16.))
                    .gap_y(px(4.))
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .children(legend)
                    .child(cross),
            )
            .child(
                div()
                    .id("class-map")
                    .overflow_x_scroll()
                    // 上下滾輪留給整頁捲，不換成左右捲
                    .restrict_scroll_to_axis()
                    .track_scroll(&c.map_x)
                    .child(layer.children(card)),
            )
            .into_any_element()
    }
}

/// 點開一章的說明：位置、老師的介紹、每一節的狀態、要先學和學完可以接的章（點了跳過去）
fn chapter_card(
    d: classroom::Detail,
    sections: Vec<AnyElement>,
    w: f32,
    t: &Tokens,
    cx: &mut Context<Root>,
) -> gpui_kit::Div {
    let label = |s: &'static str| small(s, t.muted).pb(px(4.));
    let sections = div()
        .flex_1()
        .min_w_0()
        .child(label("這一章的節"))
        .children(sections);
    let near = |id: &'static str,
                title: &'static str,
                list: Vec<classroom::Near>,
                cx: &mut Context<Root>| {
        let rows = (list.into_iter().enumerate())
            .map(|(i, n)| {
                let to = n.node;
                ui::row((id, i), t)
                    .mx(px(-10.))
                    .px(px(10.))
                    .py(px(5.))
                    .cursor_pointer()
                    .flex()
                    .gap(px(8.))
                    .on_click(cx.listener(move |r, _, _, cx| r.pick_chapter(to, true, cx)))
                    .child(ui::dot(state_color(n.state, t)).mt(px(6.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(tx(13.))
                                    .line_height(tx(18.))
                                    .child(n.name.clone()),
                            )
                            .child(small(n.why.unwrap_or(n.state.label().into()), t.muted)),
                    )
            })
            .collect::<Vec<_>>();
        (!rows.is_empty()).then(|| div().child(label(title)).children(rows))
    };
    let before = near("class-before", "要先學", d.before, cx);
    let after = near("class-after", "學完可以接", d.after, cx);
    let wide = w >= 620.;
    let body = div()
        .flex()
        .when(!wide, |d| d.flex_col())
        .gap(px(if wide { 40. } else { 16. }))
        .child(sections)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(16.))
                .children(before)
                .children(after),
        );
    ui::card(t)
        .w(px(w))
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_start()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(small(d.place, t.muted))
                        .child(ui::heading(d.title))
                        .child(small(classroom::FOCUS_HINT, t.muted).pt(px(2.))),
                )
                .child(
                    Button::new("class-card-close")
                        .ghost()
                        .small()
                        .icon(Lucide::X)
                        .tooltip("收起來")
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.classroom.picked = None;
                            cx.notify();
                        })),
                ),
        )
        .children(d.intro.map(|s| {
            div()
                .max_w(px(640.))
                .text_size(tx(13.))
                .line_height(tx(21.))
                .child(s)
        }))
        .child(body)
}

/// 一顆鈕寫現在選的，按了出選單（隊伍的人、職業）
fn pick_menu(
    id: impl Into<ElementId>,
    label: String,
    options: Vec<String>,
    cx: &Context<Root>,
    set: impl Fn(&mut Root, String, &mut Context<Root>) + Clone + 'static,
) -> impl IntoElement {
    let me = cx.entity().downgrade();
    Button::new(id)
        .ghost()
        .small()
        .label(label)
        .dropdown_caret(true)
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
            options.iter().fold(menu, |menu, o| {
                let (me, set, v) = (me.clone(), set.clone(), o.clone());
                menu.item(PopupMenuItem::new(o.clone()).on_click(move |_, _, cx| {
                    me.update(cx, |r, cx| {
                        set(r, v.clone(), cx);
                        cx.notify();
                    })
                    .ok();
                }))
            })
        })
}

impl Root {
    /// 「老師的說明」（同網頁 WhyStatus）：為什麼要先學、每一章的介紹寫到哪；還有沒寫的給「請老師寫」
    fn teacher_view(&self, s: &Syllabus, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let w = s.teacher_words()?;
        let busy = self.classroom.picking;
        Some(
            div()
                .max_w(px(720.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(
                    w.lines
                        .into_iter()
                        .map(|l| small(l, t.muted).text_size(tx(13.))),
                )
                .children(w.ask.map(|what| {
                    Button::new("class-write")
                        .small()
                        .self_start()
                        .label(classroom::WRITE_LABEL)
                        .disabled(busy)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.class_send(
                                "write".into(),
                                move |a, t| {
                                    Ok(classroom::written_text(a.ask_teacher_write(t, what)?)
                                        .into())
                                },
                                cx,
                            )
                        }))
                }))
                .children(self.said_at("write", t))
                .into_any_element(),
        )
    }

    /// 「從這裡開始往下」：先問後端會跳過幾節；跳 2 節以上又考得到就先問要不要考，不然直接跳
    fn start_here(&mut self, key: String, cx: &mut Context<Self>) {
        let c = &mut self.classroom;
        let (Some(api), Some(tutor)) = (self.api.clone(), c.tutor.clone()) else {
            return;
        };
        if std::mem::replace(&mut c.picking, true) {
            return;
        }
        (c.said, c.skip) = (None, None);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, t, k) = (api.clone(), tutor.clone(), key.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.skip_plan(&t, &k) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || r.classroom.tutor.as_deref() != Some(tutor.as_str()) {
                    return;
                }
                r.classroom.picking = false;
                match got {
                    Ok(plan) if plan.offer => {
                        r.classroom.skip = Some(Skip {
                            key,
                            plan,
                            ..Skip::default()
                        })
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    // 不用考、或問不到（舊後端）：照舊直接跳
                    _ => r.take_section(key, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 跳級小考送一次：開考、收（出題中每 3 秒一次）、交卷；交了卷過關的節要變色，重拿課綱和進度
    fn skip_send(&mut self, op: SkipOp, cx: &mut Context<Self>) {
        let c = &mut self.classroom;
        let (Some(api), Some(tutor)) = (self.api.clone(), c.tutor.clone()) else {
            return;
        };
        let Some(k) = c.skip.as_mut() else { return };
        if std::mem::replace(&mut k.busy, true) {
            return;
        }
        let poll = matches!(op, SkipOp::Poll(_));
        if matches!(op, SkipOp::Start) {
            k.polls = 0;
        }
        k.said = None;
        let key = k.key.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            if poll {
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
            let (a, t, k) = (api.clone(), tutor.clone(), key.clone());
            let got =
                cx.background_executor()
                    .spawn(async move {
                        match op {
                            SkipOp::Start => (a.start_skip_test(&t, &k))
                                .and_then(|id| a.settle_skip_test(&t, id)),
                            SkipOp::Poll(id) => a.settle_skip_test(&t, id),
                            SkipOp::Submit(id, p) => a.submit_skip_test(&t, id, &p),
                        }
                    })
                    .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || r.classroom.tutor.as_deref() != Some(tutor.as_str()) {
                    return;
                }
                // 收起來了、或換了一節：丟掉，也不再收
                let Some(k) = r.classroom.skip.as_mut().filter(|k| k.key == key) else {
                    return;
                };
                k.busy = false;
                match got {
                    Ok(test) => {
                        if k.picked.len() != test.questions.len() {
                            k.picked = vec![None; test.questions.len()];
                        }
                        let (again, done) =
                            (test.waiting().then_some(test.id), test.phase == "done");
                        k.test = Some(test);
                        if let Some(id) = again {
                            if k.polls < skip_test::POLL_MAX {
                                k.polls += 1;
                                r.skip_send(SkipOp::Poll(id), cx);
                            } else {
                                k.said = Some(skip_test::POLL_STOPPED.into());
                            }
                        }
                        if done {
                            r.refresh_tutor(tutor, cx);
                        }
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => k.said = Some(skip_test::failure(&e).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 重拿這位老師的課綱和課程進度（交了跳級小考之後）；拿不到留著舊的
    fn refresh_tutor(&mut self, tutor: String, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), tutor.clone());
            let (syl, progress) = cx
                .background_executor()
                .spawn(async move {
                    let progress =
                        (a.tutor_courses()).and_then(|c| Ok((c, a.tutor_courses_mine()?)));
                    (a.tutor_syllabus(&t), progress)
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let c = &mut r.classroom;
                if let Ok((courses, mine)) = progress {
                    (c.courses, c.mine) = (courses, mine);
                }
                if let Some(s) = syl
                    .ok()
                    .filter(|_| c.tutor.as_deref() == Some(tutor.as_str()))
                {
                    c.syllabus = Some((tutor, s));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 跳級小考那一塊（在「從這裡開始往下」的那一節底下）：要不要考 → 出題中 → 題目 → 交卷的結果與建議從哪一節開始
    fn skip_view(&self, k: &Skip, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let busy = k.busy || self.classroom.picking;
        let jump = |id: &'static str, key: String, label: SharedString| {
            Button::new(id)
                .small()
                .label(label)
                .disabled(busy)
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.classroom.skip = None;
                    r.take_section(key.clone(), true, cx)
                }))
        };
        let close = Button::new("class-skip-close")
            .small()
            .ghost()
            .label("收起")
            .on_click(cx.listener(|r, _, _, cx| {
                r.classroom.skip = None;
                cx.notify();
            }));
        let start = |id: &'static str, label: &'static str| {
            Button::new(id)
                .small()
                .primary()
                .label(label)
                .disabled(busy)
                .on_click(cx.listener(|r, _, _, cx| r.skip_send(SkipOp::Start, cx)))
        };
        let said = (k.said.clone()).map(|w| small(w, t.warn).text_size(tx(13.)));
        let d = div()
            .pl(px(25.))
            .pr(px(10.))
            .pb(px(8.))
            .max_w(px(720.))
            .flex()
            .flex_col()
            .gap(px(8.));
        let Some(test) = &k.test else {
            return d
                .child(small(k.plan.text(), t.fg).text_size(tx(13.)))
                .child(
                    ui::wrap()
                        .child(start("class-skip-go", skip_test::TEST_LABEL))
                        .child(jump(
                            "class-skip-jump",
                            k.key.clone(),
                            skip_test::JUMP_LABEL.into(),
                        ))
                        .child(close),
                )
                .children(said);
        };
        let (ready, done) = (test.phase == "ready", test.phase == "done");
        let questions = test.questions.iter().enumerate().map(|(qi, q)| {
            let mine = if done {
                q.picked
            } else {
                k.picked.get(qi).copied().flatten()
            };
            let choices = q.choices.iter().enumerate().map(|(ci, ch)| {
                let edge = if done && q.answer == Some(ci) {
                    t.ok
                } else if mine == Some(ci) {
                    t.accent
                } else {
                    t.line
                };
                div()
                    .id(("class-skip-choice", qi * 16 + ci))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(edge))
                    .text_size(tx(13.))
                    .child(ch.clone())
                    .when(ready && !busy, |d| {
                        d.cursor_pointer().on_click(cx.listener(move |r, _, _, cx| {
                            if let Some(p) =
                                (r.classroom.skip.as_mut()).and_then(|k| k.picked.get_mut(qi))
                            {
                                *p = Some(ci);
                            }
                            cx.notify();
                        }))
                    })
            });
            let head = q
                .section
                .as_ref()
                .map_or(String::new(), |s| format!("（{}）", s.name()));
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(tx(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{}. {}{head}", qi + 1, q.q)),
                )
                .children(choices)
                .children(q.verdict().map(|v| {
                    small(v, if q.answer == q.picked { t.ok } else { t.warn }).text_size(tx(13.))
                }))
        });
        let mut btns: Vec<AnyElement> = vec![];
        if ready {
            let (id, picks) = (test.id, test.picks(&k.picked));
            btns.push(
                Button::new("class-skip-submit")
                    .small()
                    .primary()
                    .label(skip_test::SUBMIT_LABEL)
                    .disabled(busy || picks.is_none())
                    .on_click(cx.listener(move |r, _, _, cx| {
                        if let Some(p) = picks.clone() {
                            r.skip_send(SkipOp::Submit(id, p), cx)
                        }
                    }))
                    .into_any_element(),
            );
        }
        if let Some(st) = test.result.as_ref().and_then(|x| x.start.clone()) {
            let label = format!("從 {} 開始", st.name());
            btns.push(
                jump("class-skip-start", st.key, label.into())
                    .primary()
                    .into_any_element(),
            );
        }
        if test.phase == "failed" {
            btns.push(start("class-skip-again", "再考一次").into_any_element());
            btns.push(
                jump(
                    "class-skip-jump",
                    k.key.clone(),
                    skip_test::JUMP_LABEL.into(),
                )
                .into_any_element(),
            );
        }
        // 收的時候斷線：輪詢停了，按一下再收
        if test.waiting() && !k.busy {
            let id = test.id;
            btns.push(
                Button::new("class-skip-poll")
                    .small()
                    .label("再看一次")
                    .on_click(cx.listener(move |r, _, _, cx| {
                        if let Some(k) = r.classroom.skip.as_mut() {
                            k.polls = 0;
                        }
                        r.skip_send(SkipOp::Poll(id), cx)
                    }))
                    .into_any_element(),
            );
        }
        btns.push(close.into_any_element());
        d.child(small(test.text(), if done { t.accent } else { t.muted }).text_size(tx(13.)))
            .children(questions)
            .child(ui::wrap().children(btns))
            .children(said)
    }

    /// 遊戲老師的表與他存的進度
    fn load_game(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("game", cx);
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.tutor_game(game::GAME) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api)
                    || !r.newest("game", n)
                    || r.classroom.tutor.as_deref() != Some(game::TUTOR)
                {
                    return;
                }
                r.classroom.game = Some(match got {
                    Ok(data) => Ok(GameView {
                        rows: data.rows(),
                        near: data.near_default(),
                        data,
                        busy: false,
                        said: None,
                    }),
                    Err(ApiError::Unauthorized) => return r.expired(),
                    Err(e) => Err(format!("遊戲資料讀不到：{}", failure(&e)).into()),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// 存隊伍（畫面上那四列）或收集（勾完的整份）；後端回存好的樣子
    fn save_game(&mut self, party: bool, collected: Option<Vec<String>>, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(Ok(g)) = self.classroom.game.as_mut() else {
            return;
        };
        if std::mem::replace(&mut g.busy, true) {
            return;
        }
        g.said = None;
        let p = party.then(|| game::party(&g.rows));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.save_game(game::GAME, p.as_deref(), collected.as_deref()) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                let Some(Ok(g)) = r.classroom.game.as_mut() else {
                    return;
                };
                g.busy = false;
                match got {
                    Ok(p) => {
                        g.data.progress = p;
                        if party {
                            g.said = Some((game::SAVED.into(), false));
                        }
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => g.said = Some((classroom::sent_failure(&e).into(), true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 地圖下面的隊伍、收集兩個面板（同網頁 GamePanels）
    fn game_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let g = match &self.classroom.game {
            None => {
                return self
                    .late("game", t, cx, Self::load_game)
                    .unwrap_or_else(|| small("讀取中…", t.muted))
                    .mt(px(20.))
                    .into_any_element()
            }
            Some(Err(e)) => return small(e.clone(), t.warn).mt(px(20.)).into_any_element(),
            Some(Ok(g)) => g,
        };
        let d = &g.data;
        let mut out = div()
            .mt(px(20.))
            .max_w(px(720.))
            .flex()
            .flex_col()
            .gap(px(10.));
        if !d.ready() {
            out = out.child(small(d.not_ready_text(), t.muted).text_size(tx(13.)));
        } else {
            let jobs = d.job_names();
            let rows = g.rows.iter().enumerate().map(|(i, m)| {
                let shown = |v: &str, none: &str| {
                    if v.is_empty() {
                        none.to_owned()
                    } else {
                        v.to_owned()
                    }
                };
                let mut subs = vec![game::NO_SUB.to_owned()];
                subs.extend(jobs.iter().cloned());
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(small(format!("{}", i + 1), t.muted).w(px(16.)))
                    .child(pick_menu(
                        ("game-who", i),
                        shown(&m.who, "選人"),
                        d.who_options(&g.rows, i),
                        cx,
                        move |r, v, _| {
                            if let Some(Ok(g)) = r.classroom.game.as_mut() {
                                let mut m = g.rows[i].clone();
                                g.data.set_who(&mut m, v);
                                g.rows[i] = m;
                            }
                        },
                    ))
                    .child(pick_menu(
                        ("game-job", i),
                        shown(&m.job, "主職業"),
                        jobs.clone(),
                        cx,
                        move |r, v, _| {
                            if let Some(Ok(g)) = r.classroom.game.as_mut() {
                                g.rows[i].job = v;
                            }
                        },
                    ))
                    .child(pick_menu(
                        ("game-sub", i),
                        m.sub.clone().unwrap_or_else(|| "副職業".into()),
                        subs,
                        cx,
                        move |r, v, _| {
                            if let Some(Ok(g)) = r.classroom.game.as_mut() {
                                g.rows[i].sub = (v != game::NO_SUB).then_some(v);
                            }
                        },
                    ))
            });
            let party = game::party(&g.rows);
            let boss = match d.boss(&party) {
                Err(w) => small(w, t.muted).text_size(tx(13.)),
                Ok(b) => div()
                    .p(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(t.line))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(tx(13.)).child(b.head))
                    .child(ui::wrap().children(b.weak.into_iter().map(|(w, hit)| {
                        small(
                            format!("{w} {}", if hit { "打得到" } else { "打不到" }),
                            if hit { t.accent } else { t.warn },
                        )
                        .px(px(6.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(if hit {
                            t.accent
                        } else {
                            t.warn
                        }))
                    })))
                    .children(
                        b.fix
                            .into_iter()
                            .map(|f| small(f, t.muted).text_size(tx(13.))),
                    ),
            };
            out = out
                .child(ui::heading(game::PARTY_HEAD))
                .child(small(game::PARTY_HELP, t.muted).text_size(tx(13.)))
                .children(rows)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            Button::new("game-save")
                                .small()
                                .primary()
                                .label(game::SAVE_LABEL)
                                .disabled(g.busy || party.is_empty())
                                .on_click(cx.listener(|r, _, _, cx| r.save_game(true, None, cx))),
                        )
                        .children((g.said.clone()).map(|(w, bad)| {
                            small(w, if bad { t.warn } else { t.accent }).text_size(tx(13.))
                        })),
                )
                .child(boss);
        }
        if !d.items.is_empty() {
            let shown = d.shown_items(g.near);
            let items = shown.iter().enumerate().map(|(i, it)| {
                let (have, name) = (d.has(&it.name), it.name.clone());
                ui::row(("game-item", i), t)
                    .px(px(6.))
                    .py(px(4.))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .when(!g.busy, |r| {
                        r.cursor_pointer().on_click(cx.listener(move |r, _, _, cx| {
                            let next = match &r.classroom.game {
                                Some(Ok(g)) => g.data.toggled(&name),
                                _ => return,
                            };
                            r.save_game(false, Some(next), cx)
                        }))
                    })
                    .child(
                        Icon::new(if have { Lucide::Check } else { Lucide::Square })
                            .size(px(14.))
                            .flex_none()
                            .mt(px(2.))
                            .text_color(rgb(if have { t.accent } else { t.muted })),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(tx(13.))
                            .text_color(rgb(if have { t.muted } else { t.fg }))
                            .when(have, |d| d.line_through())
                            .child(it.name.clone())
                            .child(small(format!(" · {}", it.info()), t.muted).text_size(tx(12.))),
                    )
            });
            let near = g.near;
            out = out
                .child(
                    div()
                        .mt(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(ui::heading(d.collect_head()))
                        .child(div().flex_1())
                        .child(
                            Button::new("game-near")
                                .small()
                                .ghost()
                                .label(game::NEAR_LABEL)
                                .selected(near)
                                .on_click(cx.listener(move |r, _, _, cx| {
                                    if let Some(Ok(g)) = r.classroom.game.as_mut() {
                                        g.near = !near;
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .when(shown.is_empty(), |o| {
                    o.child(
                        small(game::GameData::empty_items_text(near), t.muted).text_size(tx(13.)),
                    )
                })
                .children(items);
            if !d.ready() {
                out = out.children((g.said.clone()).map(|(w, bad)| {
                    small(w, if bad { t.warn } else { t.accent }).text_size(tx(13.))
                }));
            }
        }
        out.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{root, what};

    /// 隊伍改了還沒存：不自己重開；改回去、存好就不擋
    #[gpui_kit::test]
    fn a_changed_party_keeps_it_open(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        let mut data = game::GameData::default();
        let who = |job: &str| game::Member {
            who: "歐休特".into(),
            job: job.into(),
            sub: None,
        };
        data.progress.party = vec![who("學者")];
        r.update(cx, |r, _| {
            r.classroom.game = Some(Ok(GameView {
                rows: data.rows(),
                data,
                near: false,
                busy: false,
                said: None,
            }))
        });
        let set = |cx: &mut gpui_kit::VisualTestContext, f: &dyn Fn(&mut GameView)| {
            r.update(cx, |r, _| {
                f(r.classroom.game.as_mut().unwrap().as_mut().unwrap())
            })
        };
        assert_eq!(what(&r, cx), None, "跟存的一樣（空的那幾列不算）");
        set(cx, &|g| g.rows[0] = who("藥師"));
        assert_eq!(what(&r, cx), Some("隊伍改了還沒存"));
        set(cx, &|g| g.data.progress.party = vec![who("藥師")]);
        assert_eq!(what(&r, cx), None, "存好了");
    }
}
