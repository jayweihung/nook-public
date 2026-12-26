//! Natasha（第 5 步，桌面）：每頁右邊一欄（放大時整塊）上面是人物，下面對話串，最底下輸入框和說話鍵。
//! 換頁接著聊（#1196）：對話留在畫面上，換了在看的東西就插一行「現在在看：…」。
//! 對話、切句、context 的規則在 nook_core::natasha；錄音、念稿在 voice，人物在 stage。
//! 按住 ⌥Space（Windows Ctrl+Space）或按住麥克風鈕說話，放開送出；她在念、在寫時再說話就是插話。

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::{ElementExt as _, RangeHighlight, TextSelectionScopeId, TextViewState};
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::{
    div, img, linear_color_stop, linear_gradient, prelude::*, rgb, rgba, AnyElement, App, Context,
    Div, Entity, Focusable, Hsla, ImageSource, KeyDownEvent, KeyUpEvent, MouseButton,
    MouseDownEvent, PathPromptOptions, PlatformInput, RenderImage, ScrollHandle, SharedString,
    Stateful, Subscription, Task, Window,
};
use nook_core::api::{ApiError, Client};
use nook_core::chat::stay::{self, Move, Place, Stay};
use nook_core::chat::{hold_only, Event, Hers, Said};
use nook_core::look::{mix, Figure};
use nook_core::natasha::{
    self, BookAt, ChipAt, Line, Live, MediaAt, MoodAt, Seeing, Speech, TrendAt, WikiAt,
};
use nook_core::picture::{Picture, FITTING, MAX, NEED_WORDS, TOO_MANY};
use nook_core::reader::{self, At};
use nook_core::spot::{opens, Source};
use nook_core::thread::{Row as _, Spot, Thread, Turned};
use nook_core::typing;
use nook_core::{api::TrendRow, media, trend};
use nook_draw::avatar::wave::{Wave, BARS, FLOOR};
use nook_draw::avatar::{AvatarState, Mood};

use crate::lesson::SAID_BG;
use crate::picture::{self, Raw, Seen, Shot, Thumb};
use crate::stage::{self, Stage};
use crate::theme::{self, px, tx, Tokens};
use crate::voice::{self, Devices, Mic, Recorder, Speaker, Talk};
use crate::{askpick, late, ui, Root, Section};

/// 我這邊的 `from`（只在畫面上分左右用）
const ME: &str = "me";
const LOADING: &str = "載入中…";
/// 收起時右緣那條窄邊的寬（#1196）
pub(crate) const STRIP_W: f32 = 48.;
/// 整頁時對話那欄最寬

#[derive(Default)]
pub struct Natasha {
    /// 畫面上的對話（#1196）：換頁不清空，多一段「現在在看：…」；每段是後端的一串（[`Seeing::topic`]，#870），None 是一般那串
    lines: Thread<Line>,
    loaded: bool,
    /// outbox 最前面那句送出去、還沒拿到 job：這時不換段（不然她的回答沒人接）
    sending: bool,
    /// 說了、還沒送到的：一次送一句，照說的順序（她第一句還沒開口時又說一句，不算打斷）
    outbox: VecDeque<Out>,
    /// 送到了、還沒輪到的那幾輪：前一輪收完尾、念完才跟下一輪
    jobs: VecDeque<Queued>,
    /// 收完尾、在拿存好的對話串：這時不跟下一輪
    closing: bool,
    /// 正在跟的那一輪是哪一串
    job_topic: Option<String>,
    /// 最近收完尾的幾輪：拿對話串時後端還列著也不再跟一次
    done: Vec<i64>,
    /// 暫時編號（還沒送到的那幾則、附的圖）用到哪
    temp: i64,
    /// 第幾次拿整串：晚到的丟掉，不動 seq（seq 一動，正在跟的那輪就停了）
    loads: u64,
    /// 載入中、錯誤、「現在聽不到」這類的一行
    note: Option<SharedString>,
    /// 她正在回的那一輪
    job: Option<i64>,
    partial: String,
    /// 邊寫邊出字：partial 已經顯示到第幾個 byte（[`Root::typing_tick`]）
    typed: usize,
    /// 這句是什麼時候送的、她最近回報的進度：還沒有字時寫她在做什麼、過了幾秒
    asked: Option<Instant>,
    live: Option<Live>,
    /// 她最近寫到的那句的語氣：還沒開始念、關了念稿時的臉
    mood: Option<String>,
    speech: Speech,
    /// 念稿列在念對話串裡以前的哪一則（按「再念一次」；新的回答一來就清掉）
    replay: Option<usize>,
    /// 最近交給念稿的一句（人物的嘴型照它）
    words: String,
    /// 這次回答交給念稿的句子（念稿控制列：上一句、下一句、點一句跳過去，#775）
    script: Vec<String>,
    /// script 每句在那則回答原文裡的位置（念到哪句就標哪句，#917）
    spots: Vec<Range<usize>>,
    /// script 每句的語氣：念到哪句臉就換成哪句的（#1043）
    feels: Vec<Option<String>>,
    /// 她念的時候使用者自己捲走了：不再跟著念到的那句捲，下一則、按上下句再跟
    away: bool,
    /// 念稿列的句子是換串前那一串的：念完就收起來
    stray: bool,
    /// 上一次 tick 時有沒有在念（含暫停）：變了要重畫，人物關著時沒有新的一幀會帶到念稿列
    talking: bool,
    /// 正在念 script 的第幾句
    at: Option<usize>,
    rec: Option<Recorder>,
    /// 放開了、聽寫中
    hearing: bool,
    /// 他在錄、在聽寫時她寫好的句子先不念（不然會錄進去）：最近一次要念的字、語氣、寫完了沒，
    /// 放開、聽寫完（[`Root::natasha_tick`]）從這裡接著念
    held: Option<(String, Vec<MoodAt>, bool)>,
    /// 送的是按著說話鍵說的那句：按下那刻才算他開口，該打斷的那時已經打斷了；
    /// 她在他說話時才寫出的字不算被蓋過去，送出時不再打斷一次
    pressed: bool,
    /// 第幾次聽寫：聽寫中再按一下就取消，晚到的結果不理
    hears: u64,
    /// 一直聊著
    chat: Option<Chatting>,
    /// 按了結束：她還在寫的照樣寫完，不再念；下一句再念
    mute: bool,
    speaker: Option<Speaker>,
    stage: Option<Stage>,
    /// 閱讀器最後選的字（書 id、字）
    selection: Option<(u64, String)>,
    /// 正在跟的這一輪是整理哪支影片的重點
    notes_for: Option<String>,
    /// 沒送出去的那幾句（照說的順序）：「再送一次」用
    unsent: Vec<Out>,
    /// 要跟下一句一起送的圖（#1073）；按送出才上傳，拿掉的從沒離開這台
    shots: Vec<Shot>,
    /// 還在縮的那幾批：這時按送出先不送，不然圖沒跟到
    fitting: usize,
    /// 說的那句沒送：下次畫輸入框時放進去
    unsaid: Option<String>,
    /// 他只說了「等一下」：她停著安靜等（不念、寫好的先收著），他下一句（說或打字）再接
    wait: bool,
    /// 對話串裡附過的圖。剛送出、還沒拿到後端 id 的用負的暫時編號
    pictures: HashMap<i64, Seen>,
    /// 使用者放行給她看的那一個本機檔（換檔、關 App 就要再按）
    local_ok: Option<PathBuf>,
    input: Option<Entity<InputState>>,
    _input_sub: Option<Subscription>,
    /// 視窗失焦：按著說話時收不到放開，錄到的丟掉（資安審查 1d2dd8c）
    _focus_sub: Option<Subscription>,
    scroll: ScrollHandle,
    /// 每換一輪、登出加一，舊的回應丟掉
    seq: u64,
    /// 哪一次載入失敗了（跟 loads 一樣才給「再試一次」）
    missed: Option<u64>,
    _tick: Option<Task<()>>,
    /// 上一幀，換新的時從 gpui 的圖集拿掉
    shown: Option<Arc<RenderImage>>,
    frames: u64,
    /// 字幕框按「到對話裡看前後」要找的那則和按的時候（框起來亮 [`GOTO_LIT`]，#1211）
    goto: Option<(i64, Instant)>,
    /// 還沒捲過去：只捲一次，之後他自己捲不會被拉回來
    goto_scroll: std::cell::Cell<bool>,
    /// 按的時候對話還沒拿回來（欄收著、載入中、換頁拿以前聊的還在路上）：拿回來再找這則
    goto_wait: Option<i64>,
    /// 剛拿回前後那段、正在找的那則（[`Root::natasha_around`]）：這次找不到就說找不到，不再拿
    around: Option<i64>,
    /// 拿以前聊的還在路上幾次（[`Root::natasha_older`]）
    older_busy: u32,
}

/// 跳到的那則框起來亮多久
const GOTO_LIT: Duration = Duration::from_secs(4);

/// 說了還沒送到的一句：對話串裡暫時的 id、字、當時在看的、附的圖、用講的嗎、是整理哪支的重點、哪一串
#[derive(Clone)]
struct Out {
    id: i64,
    text: String,
    seeing: Seeing,
    shots: Vec<Shot>,
    spoken: bool,
    notes: Option<String>,
    topic: Option<String>,
}

/// 送到了、排著的一輪
struct Queued {
    job: i64,
    topic: Option<String>,
    notes: Option<String>,
    asked: Instant,
}

impl Natasha {
    /// 有話還沒回完：在送、排著、在寫、在收尾
    fn waiting(&self) -> bool {
        self.sending
            || self.job.is_some()
            || !self.outbox.is_empty()
            || !self.jobs.is_empty()
            || self.closing
    }

    /// 先不換段：她在回、在送、在錄、在聽寫、在整理重點（那一輪屬於原本那段）
    fn busy(&self) -> bool {
        self.waiting() || self.rec.is_some() || self.hearing || self.notes_for.is_some()
    }

    /// 正在整理（或排著要整理）哪支的重點
    fn noting(&self, id: &str) -> bool {
        let is = |x: &Option<String>| x.as_deref() == Some(id);
        is(&self.notes_for)
            || self.outbox.iter().any(|o| is(&o.notes))
            || self.jobs.iter().any(|q| is(&q.notes))
    }

    /// 排一輪。說完那句拿到的、拿對話串看到後端還在寫的可能是同一輪（說的回應比對話串晚到）：
    /// 正在跟、排著、跟完、打斷過的不再排；同一輪後來才知道是整理重點的，補記上
    fn queue(&mut self, job: i64, topic: Option<String>, notes: Option<String>) {
        if self.done.contains(&job) {
            return;
        }
        if self.job == Some(job) {
            if notes.is_some() {
                self.notes_for = notes;
            }
            return;
        }
        if let Some(q) = self.jobs.iter_mut().find(|q| q.job == job) {
            if notes.is_some() {
                q.notes = notes;
            }
            return;
        }
        self.jobs.push_back(Queued {
            job,
            topic,
            notes,
            asked: Instant::now(),
        });
    }

    /// 要念 `text` 的時候他在錄、在聽寫：不出聲（會錄進去），也先不切句，收著回 true；
    /// 放開、聽寫完（[`Root::natasha_tick`]）從收著的接著念。所有要她出聲的都經過這裡
    fn hold(&mut self, text: &str, moods: &[MoodAt], done: bool) -> bool {
        if !self.holding() {
            self.held = None;
            return false;
        }
        self.held = Some((text.to_owned(), moods.to_vec(), done));
        true
    }

    /// 開一直聊的麥克風。`deaf`：這次聊天已經改成她講完才聽
    fn listen(&self, deaf: bool) -> Talk {
        let her = self.speaker.as_ref();
        Talk::lasting(her.filter(|_| voice::barge() && !deaf))
    }

    /// 他說了「等一下」：念到一半的停著，還在寫的收著先不念，咳嗽、聽不出字的也不接著念
    fn wait_for_him(&mut self) {
        self.wait = true;
        self.unsaid = None;
    }

    /// 不等了（他說了新的一句、按了繼續、結束聊天）：回之前是不是在等
    fn go_on(&mut self) -> bool {
        std::mem::take(&mut self.wait)
    }

    /// 他在錄、在聽寫，或一直聊時他開口了還沒講完：她先不出聲
    fn holding(&self) -> bool {
        self.rec.is_some()
            || self.hearing
            || self.wait
            || (self.chat.as_ref()).is_some_and(|c| c.held || c.mic.is_none() && !self.elsewhere())
    }

    /// 一直聊暫停著，現在是另一串
    fn elsewhere(&self) -> bool {
        (self.chat.as_ref())
            .is_some_and(|c| c.mic.is_none() && c.topic.as_deref() != self.lines.topic())
    }

    /// 打斷正在跟的那一輪：記成跟完了，打斷沒送到後端、拿對話串時還列著也不接回來念
    fn cut(&mut self) -> Option<i64> {
        let job = self.job.take();
        if let Some(job) = job {
            self.finished(job);
        }
        job
    }

    /// 這一輪收完尾或打斷了：之後拿對話串時後端還列著（打斷沒送到）也不再跟、不再念
    fn finished(&mut self, job: i64) {
        self.done.push(job);
        if self.done.len() > 16 {
            self.done.remove(0);
        }
    }

    /// 收完尾拿存好的對話串沒拿到（斷網）：寫到的那段留在畫面上；整理重點不再等，鈕放開、換頁照換
    fn close_missed(&mut self) {
        self.closing = false;
        self.notes_for = None;
    }
}

/// 現在幾秒（unix）：接著聊的 30 分鐘照這個算
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// 一直聊時偵測到他在講：這句算不算蓋過她。只看他剛開口那一刻她出聲（`cut`）或出字（`said`）了沒，
/// 這句還沒講完前又偵測到的不改；講到一半她才開口念、被插話停下來（`cut`）的照樣算
fn talk_over(held: bool, over: bool, cut: bool, said: bool) -> bool {
    if held {
        over || cut
    } else {
        cut || said
    }
}

/// 一直聊：別的聲音停多久才接著聽
const QUIET: Duration = Duration::from_secs(2);

/// 一直聊：麥克風、還有幾句在聽寫、他開口了所以她先停著
struct Chatting {
    /// 暫停時是 None：麥克風真的關掉，不是開著不送
    mic: Option<Talk>,
    /// 多久沒講話、離開多久要結束
    stay: Stay,
    /// 「在聽」那一列還在不在畫面上；暫停時也要知道它回來了沒
    seen: voice::Seen,
    /// 開始時的金鑰、開麥克風時的耳機和喇叭：換了就不自己接著聽
    api: Arc<Client>,
    devices: Devices,
    /// 暫停時是哪一串：回來要同一串才接著聽
    topic: Option<String>,
    /// 剛接著聽的時候：那一列寫一下「接著聽了」
    back: Option<Instant>,
    /// 插話壞了或一直停錯，改成她講完才聽：暫停回來也照這樣
    deaf: bool,
    since: Instant,
    /// 影音、老師最後一次在出聲：停滿 2 秒才接著聽，換段、緩衝時不會一開一關
    loud: Option<Instant>,
    wait: usize,
    held: bool,
    /// 他開口那一刻她已經出聲或出字了：這句送出時才算打斷她；還沒開口就照順序各自回
    over: bool,
    /// 她念到一半按了「換我說」的時刻：先停下來看著他，再聽
    cut: Option<Instant>,
    /// 聊天列左邊的聲波、上次走到哪
    wave: Wave,
    bars: [f32; BARS],
    at: Instant,
}

impl Chatting {
    fn talking(&self) -> bool {
        self.mic.as_ref().is_some_and(Talk::talking)
    }
}

/// 放開之後：停錄、聽寫（連網，背景執行緒叫）。錯誤是給人看的一句，None 是登入過期
pub(crate) fn hear(api: &Client, rec: Recorder) -> Result<String, Option<String>> {
    let pcm = rec.finish().map_err(Some)?;
    match api.listen(&natasha::wav(&pcm)) {
        Ok(t) if t.trim().is_empty() => Err(Some("沒聽到說什麼".into())),
        Ok(t) => Ok(t),
        Err(ApiError::Http(503)) => Err(Some("現在聽不到，用打字".into())),
        Err(ApiError::Network(_)) => Err(Some(natasha::LISTEN_LOST.into())),
        Err(ApiError::Http(413)) => Err(Some("太長了，一次說一句".into())),
        Err(ApiError::Unauthorized) => Err(None),
        Err(e) => Err(Some(format!("聽不到：{e}"))),
    }
}

/// 對話串第 `i` 則的字；`said`（原文 byte 範圍）是正在念的那句，標淡底（同老師講課的那句），`follow` 時換句就捲到看得到。
/// 標記只在變了的時候換：每換一次元件就重畫一次
fn said_view(
    i: usize,
    body: &str,
    said: Option<Range<usize>>,
    accent: u32,
    follow: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TextViewState> {
    let md = window.use_keyed_state(("natasha-md", i), cx, |_, cx| {
        TextViewState::markdown(body, cx).hit_testable(true)
    });
    let mark = window.use_keyed_state(("natasha-said", i), cx, |_, _| None);
    // 字還在背景解析時找不到位置，下一次畫再試；body 變了（寫完換成存好的那則）也要重標
    let now = said
        .and_then(|at| md.read(cx).rendered_text().range_for_source(at))
        .map(|at| (at, accent, body.len()));
    md.update(cx, |md, cx| md.set_text(body, cx));
    if *mark.read(cx) != now {
        md.update(cx, |md, cx| match &now {
            Some((at, ..)) => {
                let bg = rgba((accent << 8) | SAID_BG);
                let _ = md.set_range_highlights([RangeHighlight::new(at.clone(), bg)], cx);
                if follow {
                    let _ = md.reveal_range(at.clone(), cx);
                }
            }
            None => md.clear_range_highlights(cx),
        });
        mark.update(cx, |m, _| *m = now);
    }
    md
}

/// 邊寫邊念：新長出來的字也要看得到，往下捲到底，念的那句（從原文第 `from` 個 byte 起）不捲出去。
/// 等這格排完、知道多高了才捲；一直在換字時 on_reveal 常常等不到，不靠它
fn keep_up(md: Entity<TextViewState>, from: usize, scroll: ScrollHandle, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        let line = (md.read(cx))
            .bounds_for_source_offset(from, gpui_kit::component::text::CaretAffinity::Downstream);
        let Some(line) = line else { return };
        let to = scroll.offset();
        let top = to.y - (line.top() - scroll.bounds().top() - px(24.));
        let y = to.y.min(top.max(-scroll.max_offset().y));
        if y < to.y {
            scroll.set_offset(gpui_kit::point(to.x, y));
            window.refresh();
        }
    });
}

/// 說話鍵的樣子（Natasha、上課舉手共用）；按下、放開由呼叫端接
pub(crate) fn talk_pill(
    id: &'static str,
    rec: Option<&Recorder>,
    hearing: bool,
    t: &Tokens,
) -> Stateful<Div> {
    let recording = rec.is_some();
    if let Some(r) = rec {
        r.seen();
    }
    div()
        .id(id)
        .flex_none()
        .px(px(10.))
        .h(px(32.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded_full()
        .text_color(rgb(if recording { t.accent } else { t.muted }))
        .when(recording, |d| d.bg(ui::tint(t.accent, 0x24)))
        .hover(|d| d.bg(rgb(t.hover)))
        .text_size(tx(13.))
        .cursor_pointer()
        .child(Icon::new(IconName::Mic).small())
        .child(if rec.is_some_and(Recorder::free) {
            "講完自動送出"
        } else if recording {
            "放開送出"
        } else if hearing {
            "聽寫中 · 取消"
        } else {
            "說話"
        })
}

/// 使用者自己電腦上的什麼：晶片頁開的一個檔，或「這台電腦」的 Wiki
enum Kept<'a> {
    File(&'a Path),
    Wiki,
}

/// [`Root::natasha_turn`]
enum Turn {
    Go(Arc<Client>),
    Wait,
    Stop,
}

/// 最後按在哪一欄：選字只選這一欄，從內文拖到右邊的 Natasha 欄（或反過來）不會兩邊一起選到
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Pane {
    #[default]
    Main,
    Hers,
}

impl gpui_kit::Global for Pane {}

impl Pane {
    fn now(cx: &App) -> Pane {
        cx.try_global().copied().unwrap_or_default()
    }

    /// 這一欄的字現在能不能選。gpui-kit 每次畫都把選字範圍設回預設的，所以是把另一欄移出去
    pub(crate) fn scope(self, cx: &App) -> TextSelectionScopeId {
        static OFF: LazyLock<TextSelectionScopeId> = LazyLock::new(TextSelectionScopeId::new);
        if Pane::now(cx) == self {
            TextSelectionScopeId::default()
        } else {
            *OFF
        }
    }

    /// 在這一欄按下滑鼠。換欄：重畫了這一欄的字才選得到，所以畫完再把這一下送一次
    pub(crate) fn press(self, e: &MouseDownEvent, window: &mut Window, cx: &mut App) {
        // 重送的那一下不再換欄：兩欄疊在一起也不會輪流搶
        static AGAIN: AtomicBool = AtomicBool::new(false);
        if Pane::now(cx) == self || AGAIN.load(Relaxed) {
            return;
        }
        cx.set_global(self);
        cx.stop_propagation();
        window.refresh();
        let e = e.clone();
        window.defer(cx, move |window, cx| {
            window.draw(cx).clear(cx);
            AGAIN.store(true, Relaxed);
            window.dispatch_event(PlatformInput::MouseDown(e), cx);
            AGAIN.store(false, Relaxed);
        });
    }
}

/// 放進 w×h 裡的大小；太窄太扁的留 24，看得到也按得到
fn fit(t: &Thumb, w: f32, h: f32) -> (f32, f32) {
    let k = (w / t.w).min(h / t.h).min(1.);
    ((t.w * k).max(24.), (t.h * k).max(24.))
}

/// 對話串裡附過的一張圖
fn seen_view(p: Option<&Seen>, t: &Tokens) -> AnyElement {
    let words = match p {
        Some(Seen::Here(p)) => {
            let (w, h) = fit(p, 220., 160.);
            return img(p.image.clone())
                .w(px(w))
                .h(px(h))
                .rounded(px(ui::CARD_R))
                .into_any_element();
        }
        Some(Seen::Gone) => "圖已過期",
        Some(Seen::Missed) => "圖拿不到",
        Some(Seen::Loading) | None => "載入中…",
    };
    div()
        .w(px(120.))
        .h(px(80.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(ui::CARD_R))
        .bg(ui::tint(t.fg, 0x0f))
        .text_size(tx(12.))
        .text_color(rgb(t.muted))
        .child(words)
        .into_any_element()
}

impl Root {
    /// 登出、金鑰失效：停念、停錄、停人物、刪模型，對話串和輸入框都清掉
    pub(crate) fn natasha_reset(&mut self) {
        let n = &mut self.natasha;
        if let Some(s) = &n.speaker {
            s.stop();
        }
        let seq = n.seq + 1;
        *n = Natasha {
            seq,
            ..Default::default()
        };
        // 老師的也先停：停了才刪，下載到一半的不會又寫回來
        self.classroom.teacher = None;
        stage::forget_model();
    }

    /// 打開 Natasha 欄；上課中老師退下讓給她
    pub(crate) fn natasha_show(&mut self) {
        self.natasha_open = true;
        self.classroom.ask_natasha = true;
    }

    /// Natasha 欄開關。上課時另外記：上課她先收著，下課照原本開著或收著
    pub(crate) fn natasha_toggle(&mut self, cx: &mut Context<Self>) {
        if self.in_lesson() {
            self.classroom.ask_natasha = !self.classroom.ask_natasha;
        } else {
            self.natasha_open = !self.natasha_open;
        }
        cx.notify();
    }

    /// 開著這台電腦上的東西：她整欄不連後端（放大鈕不出）
    pub(crate) fn natasha_local(&self) -> bool {
        self.natasha_kept().is_some()
    }

    /// 放大：她佔滿內容區、側欄還在（#1196）；再按一次縮回。
    /// 開著本機的東西時不放大：她在那頁整欄不連後端，打開右欄讓他看到為什麼
    pub(crate) fn natasha_zoom(&mut self, cx: &mut Context<Self>) {
        if self.section == Section::Natasha {
            return self.natasha_unzoom(cx);
        }
        if self.natasha_kept().is_some() {
            self.natasha_show();
            return cx.notify();
        }
        let from = self.section;
        if from == Section::Hot {
            self.hot_left();
        }
        self.natasha_from = from;
        self.section = Section::Natasha;
        self.ask_pick = None;
        self.drawer_open = false;
        self.natasha_stay();
        // 離開教室：老師這句不念了，回來再從這句念
        if from == Section::Classroom {
            self.lecture_moved(cx);
        }
        cx.notify();
    }

    /// 縮回放大前那頁，她回到右欄
    pub(crate) fn natasha_unzoom(&mut self, cx: &mut Context<Self>) {
        if self.section != Section::Natasha {
            return;
        }
        let to = self.natasha_from;
        self.section = to;
        self.natasha_show();
        self.natasha_stay();
        match to {
            Section::Classroom => self.lecture_moved(cx),
            Section::Hot => self.hot_opened(cx),
            _ => {}
        }
        cx.notify();
    }

    /// 放大、縮回換了寬度，每則重量高度：跟著最新的就停在最下面
    fn natasha_stay(&mut self) {
        if !self.natasha.away {
            self.natasha.scroll.scroll_to_bottom();
        }
    }

    /// 放大時按 Esc 縮回
    pub(crate) fn natasha_zoom_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let m = &ev.keystroke.modifiers;
        let plain = !(m.control || m.alt || m.platform || m.shift);
        if ev.keystroke.key != "escape" || !plain || self.section != Section::Natasha {
            return false;
        }
        if self.palette.is_some() || self.natasha.rec.is_some() {
            return false;
        }
        self.natasha_unzoom(cx);
        true
    }

    /// 老師上場：她的人物退下，不同時養兩個
    pub(crate) fn natasha_rest(&mut self) {
        self.natasha.stage = None;
    }

    /// 閱讀器選了字：下一句話帶在 context.book.selection
    pub(crate) fn natasha_selection(&mut self, text: String) {
        self.natasha.selection = self.reading.as_ref().map(|b| (b.id, text));
    }

    /// 設定頁改了念不念、畫不畫人物：馬上照做
    pub(crate) fn natasha_settings(&mut self) {
        let l = theme::look();
        let n = &mut self.natasha;
        if let Some(s) = n.speaker.as_ref().filter(|_| !l.voice) {
            s.stop();
        }
        // 改成要畫：看得到她時 natasha_open 會開，這裡不開（上課中放大縮小也走到這，會跟老師一起載）
        if l.figure == Figure::Off {
            n.stage = None;
        }
    }

    /// 開著使用者自己電腦上的東西：公司的檔名、內容、問的話都不能出去，整欄不連後端（#921）。
    /// 單一個檔可以自己放行，本機 Wiki 沒有放行
    fn natasha_kept(&self) -> Option<Kept<'_>> {
        // 放大時底下那頁也算（放大前在看本機 Wiki、本機檔）
        if self.on_local() || (self.page() == Section::Wiki && self.wiki_local()) {
            return Some(Kept::Wiki);
        }
        (self.chip_local())
            .filter(|_| self.page() == Section::Chip)
            .filter(|p| self.natasha.local_ok.as_deref() != Some(p))
            .map(Kept::File)
    }

    /// Natasha 要連後端都從這裡拿（tests/natasha_kept.rs 檢查這個檔沒有直接用 `self.api` 連的）
    pub(crate) fn natasha_api(&self) -> Option<Arc<Client>> {
        match self.natasha_kept() {
            Some(_) => None,
            None => self.api.clone(),
        }
    }

    /// 第一次看到 Natasha 欄：拿對話串，開人物和念稿
    pub(crate) fn natasha_open(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.natasha_api() else {
            return;
        };
        if self.natasha.loaded {
            // 上課時讓給老師的，回來再上場
            if self.natasha.stage.is_none() && theme::look().figure != Figure::Off {
                self.natasha.stage = Some(Stage::start(api, None));
            }
            self.natasha_topic_check(cx);
            // 字幕框按「到對話裡看前後」打開的：沒換串就現在找
            self.natasha_goto_again(cx);
            return;
        }
        self.natasha.loaded = true;
        let topic = self.seeing_of(false, cx).fit().topic();
        let label = self.natasha_label_of(topic.as_deref());
        self.natasha.lines = Thread::new(topic, label);
        if theme::look().figure != Figure::Off {
            self.natasha.stage = Some(Stage::start(api.clone(), None));
        }
        self.natasha.speaker = Some(crate::voice::speaker(api.clone()));
        self.natasha_fetch(true, cx);
        // 人物畫好一幀、念稿的音量變了就重畫
        self.natasha._tick = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(33))
                .await;
            if this.update(cx, |r, cx| r.natasha_tick(cx)).is_err() {
                break;
            }
        }));
    }

    /// 拿現在這一段的那一串；先那次還沒回來就不等了。first：剛開，她還在寫的接著等
    fn natasha_fetch(&mut self, first: bool, cx: &mut Context<Self>) {
        let Some(api) = self.natasha_api() else {
            return;
        };
        self.wait("chat", cx);
        let n = &mut self.natasha;
        n.note = Some(LOADING.into());
        n.loads += 1;
        let (loads, topic) = (n.loads, n.lines.topic().map(str::to_owned));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), topic.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.chat(t.as_deref()) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 登出又換人登入時 loads 會歸零重數：前一個帳號晚到的那份（含 401）不能畫到、登出新的這個
                if r.natasha.loads != loads || !r.same_api(&api) {
                    return;
                }
                let Some(c) = r.natasha_done(r.natasha.seq, got) else {
                    if r.api.is_some() {
                        r.natasha.missed = Some(loads);
                        // 字幕框按了等這份的：不要一直等，寫拿不到的原因（鈕留著可以再按）
                        if let Some(id) = r.natasha.goto_wait.take() {
                            let why = r.natasha.note.as_ref().map(|s| s.to_string());
                            r.media_asked_far(id, Some(why.unwrap_or_else(|| "沒拿到對話".into())));
                        }
                        cx.notify();
                    }
                    return;
                };
                r.natasha_lines(topic.as_deref(), c.chat);
                r.natasha.scroll.scroll_to_bottom();
                r.natasha_goto_again(cx);
                // 上次問到一半（App 關掉時她還在寫）：接著等
                if let Some(job) = c.live.and_then(|l| l.job).filter(|_| first) {
                    r.natasha.queue(job, topic, None);
                    r.natasha_next(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 換到別頁、說話前沒說過的那段：背景拿那頁以前聊的，收在「這頁以前聊過 N 句」。
    /// 不寫載入中、不動 seq，拿不到就算了
    fn natasha_older(&mut self, topic: Option<String>, cx: &mut Context<Self>) {
        let Some(api) = self.natasha_api() else {
            return;
        };
        self.natasha.older_busy += 1;
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), topic.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.chat(t.as_deref()) })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.natasha.older_busy = r.natasha.older_busy.saturating_sub(1);
                if let (Ok(c), true) = (got, r.same_api(&api)) {
                    r.natasha.lines.older(topic.as_deref(), c.chat);
                    cx.notify();
                }
                r.natasha_goto_again(cx);
            });
        })
        .detach();
    }

    /// 回應回來：舊的、已登出丟掉；401 走登入過期；其他錯誤寫在說明。Ok 才回 Some
    fn natasha_done<T>(&mut self, seq: u64, res: Result<T, ApiError>) -> Option<T> {
        if self.api.is_none() || self.natasha.seq != seq {
            return None;
        }
        match res {
            Err(ApiError::Unauthorized) => {
                self.expired();
                None
            }
            Err(e) => {
                self.natasha.note = Some(e.to_string().into());
                None
            }
            Ok(v) => {
                self.natasha.note = None;
                Some(v)
            }
        }
    }

    /// 換了在看的東西（#870、#1196）：對話留著，多一段「現在在看：…」；30 分鐘沒說話才整條換成那一串。
    /// 她在回、在送、在錄、在聽寫、在整理重點時不換段（那一輪屬於原本那段），回完下一次畫面再換；念到一半的照念
    fn natasha_topic_check(&mut self, cx: &mut Context<Self>) {
        if self.natasha.busy() {
            return;
        }
        let topic = self.seeing_of(false, cx).fit().topic();
        if topic.as_deref() == self.natasha.lines.topic() {
            // 名字比頁晚到（Wiki 標題還在載）；一般那串換頁時還沒說話，寫成現在這頁
            let label = self.natasha_label_of(topic.as_deref());
            let n = &mut self.natasha.lines;
            if n.label() != label && (topic.is_some() || n.quiet()) {
                n.name(label);
            }
            return;
        }
        if self.natasha_api().is_none() {
            return;
        }
        self.natasha_turn_to(topic, cx);
    }

    /// 換到 `topic` 那一串：接著聊的去背景拿那頁以前的，整條換掉的重拿
    fn natasha_turn_to(&mut self, topic: Option<String>, cx: &mut Context<Self>) {
        let label = self.natasha_label_of(topic.as_deref());
        match (self.natasha.lines).turn(topic.clone(), label, now_secs()) {
            Turned::Same | Turned::Back => {}
            Turned::Kept => self.natasha_older(topic, cx),
            Turned::Fresh => {
                let n = &mut self.natasha;
                n.unsent.clear();
                n.replay = None;
                n.stray = true;
                self.natasha_fetch(false, cx);
            }
        }
    }

    /// 一段的名字（「在聊：…」「現在在看：…」）：一般那串寫現在這頁
    fn natasha_label_of(&self, topic: Option<&str>) -> String {
        if topic.is_none() {
            return match self.page() {
                Section::Natasha => "一般".into(),
                p => p.title().into(),
            };
        }
        natasha::topic_label(topic, |kind, key| match kind {
            "chip" => (self.chip_example_title(key)).or_else(|| {
                use nook_core::journey::{name, EXAMPLE, LLM};
                [EXAMPLE, LLM].contains(&key).then(|| name(key).into())
            }),
            "wiki" => self.wiki_title_of(key),
            "book" => (self.reading.as_ref())
                .filter(|b| b.id.to_string() == key)
                .map(|b| b.title.to_string()),
            "media" => self
                .media_title_of(key)
                .or_else(|| self.video_title_of(key)),
            "class" => self.classroom.seat.as_ref()?.title_of(key),
            _ => None,
        })
    }

    /// 現在在看什麼（只帶 id 和位置；選的字放 selection，畫面上的清單放 visible）
    fn seeing(&self, cx: &App) -> Seeing {
        self.seeing_of(true, cx)
    }

    /// `full` false：只算是哪一串用（晶片不寫檔案內容、不列畫面上的清單，每一幀都會叫）
    fn seeing_of(&self, full: bool, cx: &App) -> Seeing {
        let mut s = Seeing {
            screen: "natasha",
            ..Default::default()
        };
        // 放大時是放大前那頁
        match self.page() {
            Section::Library => match &self.reading {
                Some(b) => {
                    s.screen = "reader";
                    let (page, cfi) = match &b.at {
                        Some(At::Page(p)) => (Some(*p), None),
                        Some(At::Cfi(c)) => (None, Some(c.clone())),
                        None => (None, None),
                    };
                    s.book = Some(BookAt {
                        id: b.id as i64,
                        page,
                        cfi,
                        selection: self
                            .natasha
                            .selection
                            .as_ref()
                            .filter(|(id, _)| *id == b.id)
                            .map(|(_, t)| t.clone()),
                    });
                }
                None => {
                    s.screen = "library";
                    if full {
                        s.visible = self.library_titles(cx);
                    }
                }
            },
            Section::Media => {
                s.screen = "media";
                s.media = self.media_at().map(|(id, ms, line)| MediaAt {
                    id,
                    position_ms: Some(ms),
                    selection: line,
                    transcript: None,
                });
                if full {
                    s.visible = self.media_visible();
                }
            }
            Section::Wiki => {
                s.screen = "wiki";
                s.wiki = self.wiki_slug().map(|slug| WikiAt {
                    slug,
                    anchor: self.wiki_place().filter(|_| full),
                    selection: self.wiki_picked().filter(|_| full),
                });
                if full {
                    s.visible = self.wiki_visible();
                }
            }
            Section::Hot => {
                s.screen = "trend";
                let (tab, report) = self.hot_at();
                s.trend = Some(TrendAt {
                    tab: tab.into(),
                    report,
                });
                if let Some((media, about)) = self.video_at() {
                    s.media = Some(media);
                    s.visible = about;
                } else if full && s.trend.as_ref().is_some_and(|t| t.report.is_none()) {
                    s.visible = self.hot_seen();
                }
            }
            // 晶片頁：哪個設計的哪個檔、檔裡的內容、波形游標、版圖圖層
            Section::Chip => {
                let at = if full {
                    self.chip_at()
                } else {
                    self.chip_where().map(|(design, file)| ChipAt {
                        design,
                        file,
                        ..Default::default()
                    })
                };
                if let Some(c) = at {
                    s.screen = "chip";
                    s.chip = Some(c);
                    if full {
                        s.visible = self.chip_seen();
                    }
                } else if full {
                    // 還沒開檔、沒點範例：範例清單（#1196；後端的 chip 要有設計，畫面留 natasha）
                    s.visible = self.ex_seen();
                }
            }
            // 上課中：哪位老師、哪一張、講到第幾句（課的內容後端照 id 讀）
            Section::Classroom => {
                if let Some(l) = (self.classroom.seat.as_ref()).and_then(|s| s.seen(None)) {
                    s.screen = "classroom";
                    s.lesson = Some(l);
                } else if full && self.classroom.seat.is_none() {
                    // 沒在上課：教室首頁（#1196；後端的 classroom 要有課，畫面留 natasha）
                    s.visible = self.classroom_seen();
                }
            }
            // 後端的 screen 是固定名單，沒有這一頁：畫面留 natasha，設計用文字帶
            // 開著學習路的一站：算晶片頁那條的 llm-from-scratch，後端照它帶題目和進度（#1195）
            Section::Llm => {
                let j = &self.llm.jr;
                let station = (j.study.ask(nook_core::journey::LLM)).filter(|_| j.open);
                // 全圖、全圖開著一課（#1195）也算 llm-from-scratch
                let code = self.map_mine();
                let station = station.map(|(_, say)| say).or_else(|| self.map_seen());
                if let Some(say) = &station {
                    let design = nook_core::journey::LLM.to_owned();
                    let file = code.map_or(nook_core::natasha::NO_FILE.into(), |c| c.file());
                    s.screen = "chip";
                    // 開著程式練習：他問的這一次帶上框裡的字
                    s.chip = Some(match code.filter(|_| full) {
                        Some(c) => ChipAt::writing(design, file, c.code()),
                        None => ChipAt {
                            design,
                            file,
                            ..Default::default()
                        },
                    });
                    if full {
                        s.visible = say.clone();
                    }
                }
                // 畫面上沒有設計台（全圖、寫程式）：那一大串數字不帶
                if full && self.desk_seen() {
                    s.visible.extend(self.llm.desk.seen());
                    // 送去訓練的那筆練到哪（同手機）
                    s.visible.extend(self.llm.train.t.tell(&self.llm.desk));
                }
            }
            // 設定：只送頁名和選項名稱，不送帳號、金鑰、伺服器位址、電腦路徑（#1196）
            Section::Settings => {
                if full {
                    s.visible = crate::settings::seen();
                }
            }
            Section::Natasha => {}
        }
        s
    }

    /// 這一頁問她時會不會帶上他正在寫的程式：寫在「在聊」下面
    fn natasha_hint(&self) -> Option<&'static str> {
        let code = match self.page() {
            Section::Chip => self.chip_mine(),
            Section::Llm => self.map_mine().map(|c| c.code()),
            _ => None,
        };
        nook_core::natasha::writing_hint(code?)
    }

    /// 熱門卡的「三句話」：打開右欄，替我問這一句；內容當資料帶過去
    pub(crate) fn natasha_three(&mut self, r: &TrendRow, cx: &mut Context<Self>) {
        self.natasha_show();
        self.natasha_open(cx);
        let (ask, visible) = trend::three_ask(r);
        let seeing = Seeing {
            visible,
            ..self.seeing(cx)
        };
        self.natasha_say_with(ask, seeing, Vec::new(), false, None, cx);
    }

    /// 晶片原始碼的「請 Natasha 解釋」：選了行就講那一行附近，沒選講整個檔；內容跟著 chip_at 送
    pub(crate) fn natasha_explain_chip(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.chip_at() else { return };
        let ask = match at.line {
            Some(l) => format!("解釋 {} 第 {l} 行附近在做什麼", at.file),
            None => format!("解釋 {} 這個檔在做什麼", at.file),
        };
        self.natasha_ask_chip(ask, cx);
    }

    /// 晶片頁替我問一句：畫面上的東西照 [`Root::seeing`] 帶
    pub(crate) fn natasha_ask_chip(&mut self, ask: String, cx: &mut Context<Self>) {
        self.natasha_show();
        if self.natasha_kept().is_some() {
            // 欄裡寫著為什麼不送、要放行按哪裡
            return cx.notify();
        }
        self.natasha_open(cx);
        let seeing = self.seeing(cx);
        self.natasha_say_with(ask, seeing, Vec::new(), false, None, cx);
    }

    /// 閱讀器工具列的「講解」：講選的（或點到的劃線）那段
    pub(crate) fn natasha_explain_book(&mut self, text: String, cx: &mut Context<Self>) {
        self.natasha_selection(text);
        self.natasha_show();
        self.natasha_open(cx);
        self.natasha_say(reader::EXPLAIN_ASK.into(), cx);
    }

    /// 影音的「講解這句」：先暫停，不跟她的聲音疊在一起
    pub(crate) fn natasha_explain_line(&mut self, cx: &mut Context<Self>) {
        self.media_pause();
        self.natasha_show();
        self.natasha_open(cx);
        self.natasha_say(media::EXPLAIN_ASK.into(), cx);
    }

    /// Wiki 頁首的「請 Natasha 講解」：選了字講選的，沒選講畫面最上面那段；那段的字放進 seeing 的 wiki.selection
    pub(crate) fn natasha_explain_wiki(&mut self, selected: String, cx: &mut Context<Self>) {
        let Some((ask, text)) = self.wiki_explain(selected) else {
            return;
        };
        self.natasha_show();
        self.natasha_open(cx);
        let mut seeing = self.seeing(cx);
        if let Some(w) = &mut seeing.wiki {
            w.selection = (!text.trim().is_empty()).then_some(text);
        }
        self.natasha_say_with(ask, seeing, Vec::new(), false, None, cx);
    }

    /// 影片頁的「問這支影片」：打開右欄、游標放進輸入框；播到哪、那一段字幕由 [`Root::seeing`] 帶
    pub(crate) fn natasha_ask_video(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.natasha_focus(window, cx);
    }

    /// 選了字按「講解」：直接問這一句
    pub(crate) fn natasha_ask(&mut self, text: String, cx: &mut Context<Self>) {
        self.natasha_show();
        self.natasha_open(cx);
        self.natasha_say(text, cx);
    }

    /// 接在輸入框原本的字後面，下次畫的時候放進去
    pub(crate) fn natasha_type(&mut self, text: String) {
        self.natasha.unsaid.get_or_insert_default().push_str(&text);
    }

    pub(crate) fn natasha_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.natasha_show();
        let q = self.natasha_input(window, cx);
        q.update(cx, |q, cx| q.focus(window, cx));
        cx.notify();
    }

    /// 影片頁的「整理重點」：整份字幕給她，寫好存成這支的重點（不念出來）
    pub(crate) fn natasha_notes(&mut self, cx: &mut Context<Self>) {
        // 沒登入送不出去，按鈕不能停在「整理中」
        let Some((id, ask, transcript)) = self
            .video_transcript()
            .filter(|_| self.natasha_api().is_some())
        else {
            return;
        };
        self.natasha_show();
        self.natasha_open(cx);
        let mut seeing = self.seeing(cx);
        if let Some(m) = &mut seeing.media {
            m.selection = None;
            m.transcript = Some(transcript);
        }
        self.natasha_say_with(ask, seeing, Vec::new(), false, Some(id), cx);
    }

    /// 正在整理（或排著要整理）哪支的重點
    pub(crate) fn natasha_noting(&self, id: &str) -> bool {
        self.natasha.noting(id)
    }

    /// 說一句：她還在念、在寫就先停（後端也會打斷上一輪）
    pub(crate) fn natasha_say(&mut self, text: String, cx: &mut Context<Self>) {
        let seeing = self.seeing(cx);
        self.natasha_say_with(text, seeing, Vec::new(), false, None, cx);
    }

    /// 自己打的、說的一句：附著的圖跟著送（講解、整理重點那些鈕走 [`Self::natasha_say`]，不帶圖）。
    /// 沒送的回 false，打的字留在輸入框。`spoken`：用講的、等著聽，她先回一句短的
    fn natasha_tell(&mut self, text: String, spoken: bool, cx: &mut Context<Self>) -> bool {
        if self.natasha_api().is_none() {
            return false;
        }
        // 只是叫她等：人對談時對方停下來安靜等，不會回一段話
        if hold_only(&text) {
            self.natasha_wait(cx);
            return true;
        }
        let n = &mut self.natasha;
        let why = if n.fitting > 0 {
            Some(FITTING)
        } else if text.trim().is_empty() {
            (!n.shots.is_empty()).then_some(NEED_WORDS)
        } else {
            None
        };
        if why.is_some() || text.trim().is_empty() {
            if let Some(why) = why {
                n.note = Some(why.into());
                cx.notify();
            }
            return false;
        }
        let shots = std::mem::take(&mut self.natasha.shots);
        let seeing = self.seeing(cx);
        self.natasha_say_with(text, seeing, shots, spoken, None, cx);
        true
    }

    /// 他說了「等一下」：念到一半的停在那裡，還在寫的照樣寫完但先不念；這句不送、不留、她不回
    fn natasha_wait(&mut self, cx: &mut Context<Self>) {
        let n = &mut self.natasha;
        n.wait_for_him();
        if let Some(s) = &n.speaker {
            s.pause(true);
        }
        cx.notify();
    }

    /// 附圖：貼上的、選的檔在背景縮好，放到輸入列上面等下一句；多的不收
    pub(crate) fn natasha_attach(&mut self, raw: Vec<Raw>, cx: &mut Context<Self>) {
        let Some(api) = self.natasha_api() else {
            return;
        };
        self.natasha.fitting += 1;
        self.natasha.note = None;
        cx.spawn(async move |this, cx| {
            // 多一張看得出超過就好，不用全縮
            for raw in raw.into_iter().take(MAX + 1) {
                let got = cx
                    .background_executor()
                    .spawn(async move { picture::ready(raw) })
                    .await;
                let more = this.update(cx, |r, cx| {
                    // 等的時候登出、換人
                    if !r.same_api(&api) {
                        return false;
                    }
                    let n = &mut r.natasha;
                    match got {
                        Ok(_) if n.shots.len() >= MAX => n.note = Some(TOO_MANY.into()),
                        Ok(s) => n.shots.push(s),
                        Err(e) => n.note = Some(e.into()),
                    }
                    cx.notify();
                    true
                });
                if !more.unwrap_or(false) {
                    return;
                }
            }
            let _ = this.update(cx, |r, cx| {
                if r.same_api(&api) {
                    let n = &mut r.natasha;
                    n.fitting -= 1;
                    if n.fitting == 0 && n.note.as_deref() == Some(FITTING) {
                        n.note = None;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// 附圖鈕：系統的選檔視窗
    fn natasha_pick(&mut self, cx: &mut Context<Self>) {
        let got = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("附圖".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = got.await {
                let raw = paths.into_iter().map(Raw::File).collect();
                let _ = this.update(cx, |r, cx| r.natasha_attach(raw, cx));
            }
        })
        .detach();
    }

    /// `topic` 那一段換成後端給的（還在送的留著）；上次沒拿到的圖再拿一次
    fn natasha_lines(&mut self, topic: Option<&str>, rows: Vec<Line>) {
        let n = &mut self.natasha;
        let (outbox, unsent) = (&n.outbox, &n.unsent);
        let sending = |id| (outbox.iter().chain(unsent)).any(|o| o.id == id);
        n.lines.merge(topic, rows, sending);
        (n.pictures).retain(|_, p| !matches!(p, Seen::Missed));
    }

    /// 對話串裡附過、還沒拿的圖：背景一張一張拿
    fn natasha_pictures(&mut self, cx: &mut Context<Self>) {
        let n = &self.natasha;
        let ids: Vec<i64> = (n
            .lines
            .lines()
            .iter()
            .flat_map(|l| &l.pictures)
            .map(|p| p.id))
        .filter(|id| !n.pictures.contains_key(id))
        .collect();
        if ids.is_empty() {
            return;
        }
        let Some(api) = self.natasha_api() else {
            return;
        };
        (self.natasha.pictures).extend(ids.iter().map(|id| (*id, Seen::Loading)));
        cx.spawn(async move |this, cx| {
            for id in ids {
                let a = api.clone();
                let got = cx
                    .background_executor()
                    .spawn(async move {
                        match a.picture(id) {
                            Ok(Some(b)) => picture::thumb(&b).map_or(Seen::Missed, Seen::Here),
                            Ok(None) => Seen::Gone,
                            Err(_) => Seen::Missed,
                        }
                    })
                    .await;
                let more = this.update(cx, |r, cx| {
                    let same = r.same_api(&api);
                    if same {
                        r.natasha.pictures.insert(id, got);
                        cx.notify();
                    }
                    same
                });
                if !more.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// 說一句：畫面上馬上看得到，排進 outbox 照順序送；`notes`：整理哪支影片的重點
    fn natasha_say_with(
        &mut self,
        text: String,
        seeing: Seeing,
        shots: Vec<Shot>,
        spoken: bool,
        notes: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let text = text.trim().to_string();
        if self.natasha_api().is_none() || text.is_empty() {
            return;
        }
        // 說了新的一句（打字、講的、按鈕問的）就不等了：她的回答照常念（審查 4453194）
        self.natasha.go_on();
        if self.natasha.pressed {
            // 按下說話鍵時停過、該打斷的打斷了；這段時間她的話只寫不念（held），送出後接著念
            if let Some(s) = &self.natasha.speaker {
                s.stop();
            }
        } else {
            self.natasha_hush();
        }
        self.others_hold(cx);
        // 選的字只跟著下一句送一次（審查 1d2dd8c）
        self.natasha.selection = None;
        self.wiki_unpick();
        let topic = seeing.clone().fit().topic();
        // 在新的頁直接說話：馬上多一段（按鈕直接問的也可能比畫面先換頁）
        if topic.as_deref() != self.natasha.lines.topic() {
            self.natasha_turn_to(topic.clone(), cx);
        }
        let n = &mut self.natasha;
        // 一直聊暫停時打字問的（在另一串、有別的聲音在播）：念不念照念稿開關，不因為在聊就出聲
        n.mute = n.chat.as_ref().is_some_and(|c| c.mic.is_none()) && !theme::look().voice;
        if let Some(s) = n.speaker.as_ref().filter(|_| n.elsewhere()) {
            s.pause(false);
        }
        n.note = None;
        n.unsent.clear();
        n.temp += 1;
        // 先看得到自己說的；送到了換成後端給的 id，沒送到留著給「再送一次」
        let k = n.temp;
        let mine = i64::MIN + k;
        let temp = |i: usize| -(k * MAX as i64 + i as i64 + 1);
        for (i, s) in shots.iter().enumerate() {
            n.pictures.insert(temp(i), Seen::Here(s.thumb.clone()));
        }
        n.lines.push(Line {
            id: mine,
            ids: Vec::new(),
            from: ME.into(),
            body: text.clone(),
            at: None,
            sources: Vec::new(),
            moods: Vec::new(),
            pictures: (0..shots.len()).map(|i| Picture { id: temp(i) }).collect(),
        });
        n.lines.spoke(now_secs());
        if !n.waiting() {
            n.asked = Some(Instant::now());
        }
        n.outbox.push_back(Out {
            id: mine,
            text,
            seeing,
            shots,
            spoken,
            notes,
            topic,
        });
        n.scroll.scroll_to_bottom();
        self.natasha_post(cx);
        self.natasha_next(cx);
        self.typing_tick(cx);
        cx.notify();
    }

    /// 送 outbox 最前面那句（一次一句）；送到了排進 jobs、接著送下一句。
    /// 切到本機的東西時先不送，切回來（[`Self::natasha_tick`]）再送
    fn natasha_post(&mut self, cx: &mut Context<Self>) {
        if self.natasha.sending {
            return;
        }
        let Some(o) = self.natasha.outbox.front().cloned() else {
            return;
        };
        let Some(api) = self.natasha_api() else {
            return;
        };
        self.natasha.sending = true;
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let (id, shots, seeing, text, spoken) = (o.id, o.shots, o.seeing, o.text, o.spoken);
            let got = cx
                .background_executor()
                .spawn(async move {
                    let ids = (shots.iter().map(|s| a.send_picture(&s.full)))
                        .collect::<Result<Vec<i64>, _>>()?;
                    a.say(&text, seeing, &ids, spoken).map(|said| (said, ids))
                })
                .await;
            let _ = this.update(cx, |r, cx| r.natasha_posted(&api, id, got, cx));
        })
        .detach();
    }

    /// outbox 最前面那句送完了（`id`）：等的時候登出、換人（outbox 清掉了）就不管
    fn natasha_posted(
        &mut self,
        api: &Arc<Client>,
        id: i64,
        got: Result<(nook_core::natasha::Said, Vec<i64>), ApiError>,
        cx: &mut Context<Self>,
    ) {
        if !self.same_api(api) || self.natasha.outbox.front().map(|f| f.id) != Some(id) {
            return;
        }
        let n = &mut self.natasha;
        n.sending = false;
        let o = n.outbox.pop_front().expect("剛看過");
        let (said, ids) = match got {
            Ok(v) => v,
            Err(ApiError::Unauthorized) => return self.expired(),
            Err(e) => {
                // 這句和後面排著的都留給「再送一次」（整理重點有自己的鈕）
                n.note = Some(e.to_string().into());
                n.unsent = (std::iter::once(o).chain(n.outbox.drain(..)))
                    .filter(|o| o.notes.is_none())
                    .collect();
                if !n.waiting() {
                    n.asked = None;
                }
                return cx.notify();
            }
        };
        if let Some(l) = n.lines.find(o.id) {
            l.id = said.id;
            // 手上就有圖，不用再跟後端拿
            for (p, id) in l.pictures.iter_mut().zip(ids) {
                if let Some(t) = n.pictures.remove(&p.id) {
                    n.pictures.insert(id, t);
                }
                p.id = id;
            }
        }
        match said.job {
            Some(job) => n.queue(job, o.topic, o.notes),
            None => n.note = Some("她現在忙，下次醒來會回".into()),
        }
        if !n.waiting() && n.outbox.is_empty() {
            n.asked = None;
        }
        self.natasha_post(cx);
        self.natasha_next(cx);
        cx.notify();
    }

    /// 輪到下一輪：沒在跟、沒在收尾、沒在錄、沒在念（含錄音時先收著還沒念的），才 seq 加一、跟排著的下一輪
    fn natasha_next(&mut self, cx: &mut Context<Self>) {
        let n = &self.natasha;
        let speaking = n.speaker.as_ref().is_some_and(Speaker::speaking) || n.held.is_some();
        // 還在聽寫時先不換下一輪：seq 一變，聽寫回來的那句會被當成過期丟掉
        if n.job.is_some() || n.closing || n.rec.is_some() || n.hearing || speaking {
            return;
        }
        let n = &mut self.natasha;
        let Some(q) = n.jobs.pop_front() else {
            return;
        };
        n.seq += 1;
        n.job_topic = q.topic;
        n.notes_for = q.notes;
        n.asked = Some(q.asked);
        self.natasha_follow(q.job, cx);
    }

    /// 沒送出去的那幾句照順序再送一次：看的東西照當時的
    fn natasha_again(&mut self, cx: &mut Context<Self>) {
        for o in std::mem::take(&mut self.natasha.unsent) {
            self.natasha.lines.remove(o.id);
            self.natasha_say_with(o.text, o.seeing, o.shots, false, o.notes, cx);
        }
    }

    /// 跟她說話時老師和影片先停，不跟她的聲音疊在一起、也不會錄進去
    fn others_hold(&mut self, cx: &mut Context<Self>) {
        self.lecture_hold(cx);
        self.media_pause();
        if let Some(s) = &self.wiki.speaker {
            s.stop();
        }
    }

    /// 影音或老師正在出聲
    fn others_loud(&self) -> bool {
        self.media_loud()
            || [&self.classroom.speaker, &self.wiki.speaker]
                .into_iter()
                .flatten()
                .any(|s| s.speaking() && !s.paused())
    }

    /// 插話：停念稿；她已經寫出字就打斷正在跟的那一輪（寫到的存成一則），排著的留著。
    /// 第一句還沒開口（還在送、排著、在想）時又說一句不算打斷：她照順序一句一句回
    fn natasha_hush(&mut self) {
        if let Some(s) = &self.natasha.speaker {
            s.stop();
        }
        let n = &self.natasha;
        if n.partial.is_empty()
            && (n.sending || n.job.is_some() || !n.jobs.is_empty() || !n.outbox.is_empty())
        {
            return;
        }
        if let (Some(job), Some(api)) = (self.natasha.cut(), self.natasha_api()) {
            std::thread::spawn(move || {
                if let Err(e) = api.interrupt(job) {
                    eprintln!("nook: 打斷沒送到：{e}");
                }
            });
            if !self.natasha.partial.is_empty() {
                let body = format!("{}（被你打斷）", self.natasha.partial);
                self.natasha.lines.push(Line {
                    id: -job,
                    ids: Vec::new(),
                    from: natasha::NATASHA.into(),
                    body,
                    at: None,
                    sources: Vec::new(),
                    moods: Vec::new(),
                    pictures: Vec::new(),
                });
            }
        }
        self.natasha.partial.clear();
        self.natasha.live = None;
        let n = &mut self.natasha;
        n.asked = n.jobs.front().map(|q| q.asked);
        n.notes_for = None;
        n.speech = Speech::default();
        n.held = None;
        self.natasha.script.clear();
        self.natasha.spots.clear();
        self.natasha.feels.clear();
        self.natasha.mood = None;
        self.natasha.away = false;
        self.natasha.stray = false;
        self.natasha.replay = None;
        self.natasha.at = None;
        // 還在路上的收尾、對話串不要再念
        self.natasha.seq += 1;
    }

    /// 她在寫的時候每次要連後端前問一次：切到自己電腦上的東西就等，切回來再接著拿（後端那邊照寫）
    fn natasha_turn(&self, job: i64) -> Turn {
        if self.natasha.job != Some(job) {
            return Turn::Stop;
        }
        if self.natasha_kept().is_some() {
            return Turn::Wait;
        }
        self.natasha_api().map_or(Turn::Stop, Turn::Go)
    }

    /// 一直問寫到哪（多久再問見 [`typing::ask_again`]），新寫完的句子交給念稿；寫完收尾、換成存好的那則
    fn natasha_follow(&mut self, job: i64, cx: &mut Context<Self>) {
        let n = &mut self.natasha;
        n.job = Some(job);
        n.partial.clear();
        n.typed = 0;
        n.live = None;
        // 接回還在寫的那一輪：從現在算起
        n.asked.get_or_insert_with(Instant::now);
        n.speech = Speech::default();
        n.held = None;
        n.script.clear();
        n.spots.clear();
        n.feels.clear();
        n.mood = None;
        n.away = false;
        n.stray = false;
        n.replay = None;
        n.at = None;
        let seq = n.seq;
        self.typing_tick(cx);
        let mut fails = 0;
        let (mut rev, mut next) = (None::<String>, 0);
        // 寫完、還沒收尾的那份：收尾是另一次連線，連之前要再看一次現在開著什麼
        let mut wrote: Option<Live> = None;
        cx.spawn(async move |this, cx| loop {
            // 斷線的那幾次隔久一點再問（同手機）
            let wait = Duration::from_millis(if fails > 0 { 3000 } else { next });
            if wrote.is_none() || fails > 0 {
                cx.background_executor().timer(wait).await;
            }
            let a = match this.update(cx, |r, _| r.natasha_turn(job)) {
                Ok(Turn::Go(a)) => a,
                Ok(Turn::Wait) => {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    continue;
                }
                Ok(Turn::Stop) | Err(_) => break,
            };
            let (last, was) = (wrote.clone(), rev.clone());
            let asked = Instant::now();
            let got = cx
                .background_executor()
                .spawn(async move {
                    match last {
                        Some(l) => a.finish(job).map(|_| (l, true)),
                        None => a.live(job, was.as_deref()).map(|l| (l, false)),
                    }
                })
                .await;
            if let Ok((l, false)) = &got {
                next = typing::ask_again(
                    rev.as_deref(),
                    l.rev.as_deref(),
                    asked.elapsed().as_millis() as u64,
                );
                rev.clone_from(&l.rev);
                if !l.writing() {
                    wrote = Some(l.clone());
                    fails = 0;
                    continue;
                }
            }
            // 收尾那一下剛好切走：下一步要拿存好的對話串，等切回來再做
            if matches!(got, Ok((_, true))) {
                while matches!(this.update(cx, |r, _| r.natasha_turn(job)), Ok(Turn::Wait)) {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                }
            }
            let go_on = this
                .update(cx, |r, cx| {
                    if r.natasha.job != Some(job) {
                        return false;
                    }
                    if fails < 3 && matches!(&got, Err(e) if !matches!(e, ApiError::Unauthorized)) {
                        fails += 1;
                        rev = None;
                        return true;
                    }
                    fails = 0;
                    let Some((l, done)) = r.natasha_done(seq, got) else {
                        r.natasha.job = None;
                        r.natasha.notes_for = None;
                        r.natasha_next(cx);
                        return false;
                    };
                    r.natasha_live(l, done);
                    if done {
                        r.natasha_reload(true, cx);
                    }
                    cx.notify();
                    !done
                })
                .unwrap_or(false);
            if !go_on {
                break;
            }
        })
        .detach();
    }

    fn natasha_live(&mut self, l: Live, done: bool) {
        let n = &mut self.natasha;
        if !l.partial.is_empty() {
            n.partial.clone_from(&l.partial);
        }
        n.live = Some(l.clone());
        n.mood = l.moods.last().and_then(|m| m.mood.clone());
        // 最後幾個字等收尾存好的那則再念（live 的片段可能慢一步）
        let text = n.partial.clone();
        self.natasha_speak(&text, &l.moods, false);
        self.natasha_bottom();
        if let Some(job) = self.natasha.job.take_if(|_| done) {
            self.natasha.finished(job);
        }
    }

    /// 新的字長出來：跟到最下面。正在念的時候畫面跟著念到的那句（natasha_chat），使用者自己捲走了也不拉
    fn natasha_bottom(&mut self) {
        if self.natasha_reading().is_none() && !self.natasha.away {
            self.natasha.scroll.scroll_to_bottom();
        }
    }

    /// 等回答、邊寫邊出字的計時（Natasha、老師舉手共用）：字一點一點長，等的時候每秒換一次秒數；都停了就收
    pub(crate) fn typing_tick(&mut self, cx: &mut Context<Self>) {
        if self.typing {
            return;
        }
        self.typing = true;
        cx.spawn(async move |this, cx| {
            let mut last = Instant::now();
            // 等的那行寫到第幾秒了
            let mut secs = 0;
            loop {
                (cx.background_executor())
                    .timer(Duration::from_millis(typing::TICK_MS))
                    .await;
                let ms = last.elapsed().as_millis() as u64;
                last = Instant::now();
                let go = this.update(cx, |r, cx| {
                    let n = &mut r.natasha;
                    let hers = n.waiting();
                    let to = typing::step(&n.partial, n.typed, ms);
                    let mut grew = to != n.typed;
                    n.typed = to;
                    if grew {
                        r.natasha_bottom();
                    }
                    let now = r.natasha.asked.map_or(0, |t| t.elapsed().as_secs());
                    grew |= hers && std::mem::replace(&mut secs, now) != now;
                    let hand = (r.classroom.seat.as_mut()).is_some_and(|s| s.hand.step(ms));
                    if grew || hand {
                        cx.notify();
                    }
                    r.typing = hers || hand || r.natasha.typed < r.natasha.partial.len();
                    r.typing
                });
                if !matches!(go, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// 新寫完的句子交給念稿；`done` 時連最後沒句號的也念
    fn natasha_speak(&mut self, text: &str, moods: &[MoodAt], done: bool) {
        // 切到本機的東西時不交給念稿：念稿的聲音是後端產生的，句子會送出去（#921）
        if self.natasha_kept().is_some() {
            return;
        }
        let n = &mut self.natasha;
        if n.notes_for.is_some() {
            return;
        }
        if n.hold(text, moods, done) {
            return;
        }
        // 關了念稿也照樣餵：中途打開從新的句子念起，不會把前面的補念一遍。一直聊的時候一定念
        let voice = (theme::look().voice || n.chat.is_some()) && !n.mute;
        for (s, at) in n.speech.feed_at(text, done) {
            if let Some(sp) = n.speaker.as_ref().filter(|_| voice) {
                n.words.clone_from(&s);
                n.script.push(s.clone());
                n.feels.push(natasha::mood_at(moods, text, at.start));
                n.spots.push(at);
                sp.say_tag(n.script.len() as u64, s);
            }
        }
    }

    /// 從第 i 句重新念到最後（上一句、下一句、重聽、點一句）；念過的幾句有存，不用再等念稿
    fn natasha_seek(&mut self, i: usize, cx: &mut Context<Self>) {
        let n = &mut self.natasha;
        if n.speaker.is_none() || i >= n.script.len() {
            return;
        }
        // 「等一下」之後點某一句＝要聽了：不等了，從那句念（審查 9575eec）
        let resume = n.go_on();
        let Some(sp) = n.speaker.as_ref() else { return };
        if resume {
            sp.pause(false);
        }
        sp.stop();
        for (j, s) in n.script.iter().enumerate().skip(i) {
            sp.say_tag(j as u64 + 1, s.clone());
        }
        n.at = Some(i);
        n.away = false;
        n.words.clone_from(&n.script[i]);
        cx.notify();
    }

    /// 對話串裡她以前的某一則（第 `i` 則）從頭再念：念稿列換成那則的句子，上一句、下一句照常。
    /// 她還在回的時候不換（念稿列在跟那則）
    fn natasha_replay(&mut self, i: usize, cx: &mut Context<Self>) {
        let n = &mut self.natasha;
        if n.job.is_some() || n.speaker.is_none() || n.notes_for.is_some() {
            return;
        }
        let Some(l) = n.lines.lines().get(i).filter(|l| l.hers()) else {
            return;
        };
        (n.script, n.spots) = Speech::default().feed_at(&l.body, true).into_iter().unzip();
        n.feels = (n.spots.iter())
            .map(|at| natasha::mood_at(&l.moods, &l.body, at.start))
            .collect();
        n.stray = false;
        n.replay = Some(i);
        self.natasha_seek(0, cx);
    }

    /// 正在念（含暫停）哪一則的哪一段：（對話串第幾則、原文 byte 範圍）；寫到一半那則是 `lines.len()`。
    /// 沒在念、換串前那一串的、整理重點都是 None
    fn natasha_reading(&self) -> Option<(usize, Range<usize>)> {
        let n = &self.natasha;
        if n.stray || n.notes_for.is_some() || !n.speaker.as_ref()?.speaking() {
            return None;
        }
        let at = n.spots.get(n.at?)?.clone();
        let line = match n.replay {
            Some(i) => i,
            None if n.job.is_some() || !n.partial.is_empty() => n.lines.lines().len(),
            None => n.lines.lines().iter().rposition(Line::hers)?,
        };
        Some((line, at))
    }

    /// 暫停／繼續；念完了按就從頭再念
    fn natasha_pause(&mut self, cx: &mut Context<Self>) {
        // 「等一下」之後按繼續＝不等了：停的接著念，收著的後半段也念（審查 4453194）
        if self.natasha.go_on() {
            if let Some(sp) = &self.natasha.speaker {
                sp.pause(false);
            }
            cx.notify();
            return;
        }
        let Some(sp) = self.natasha.speaker.as_ref() else {
            return;
        };
        if sp.speaking() {
            sp.pause(!sp.paused());
            cx.notify();
        } else {
            self.natasha_seek(0, cx);
        }
    }

    /// 她的念稿控制列
    fn natasha_say_bar(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = &self.natasha;
        let sp = n.speaker.as_ref()?;
        if n.script.is_empty() || !theme::look().voice || n.notes_for.is_some() {
            return None;
        }
        if n.stray && !sp.speaking() {
            return None;
        }
        let bar = SayBar {
            id: "natasha-say",
            script: &n.script,
            // 對話裡已經標著正在念的那句；換到別段、還在念上一段的那幾句，這裡看不到
            slim: !n.stray,
            at: n.at.unwrap_or(0),
            speaking: sp.speaking(),
            paused: sp.paused(),
            seek: Self::natasha_seek,
            pause: Self::natasha_pause,
            stop: |r, cx| {
                if let Some(sp) = &r.natasha.speaker {
                    sp.stop();
                }
                cx.notify();
            },
        };
        let d = bar.view(t, cx).flex_none().mx(px(12.)).mb(px(8.));
        Some(d.into_any_element())
    }

    /// 收尾後拿存好的那一串（她那則是後端存的版本），換掉那一段；`rest`：把她最後那則還沒念的念完。
    /// 後端一串只給先說的那一輪：收完再拿一次，才接得到同一串排著的下一輪
    fn natasha_reload(&mut self, rest: bool, cx: &mut Context<Self>) {
        let Some(api) = self.natasha_api() else {
            return;
        };
        let n = &mut self.natasha;
        let (seq, topic) = (n.seq, n.job_topic.clone());
        n.closing = true;
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), topic.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.chat(t.as_deref()) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                r.natasha.closing = false;
                // 等的時候又說了一句、打斷了：存好的照樣換上，不再念、不再說沒回成
                let now = r.natasha.seq == seq;
                let tail = r.natasha.partial.clone();
                match r.natasha_done(r.natasha.seq, got) {
                    Some(c) => {
                        let last = c.chat.last().filter(|l| l.hers()).cloned();
                        let none = natasha::no_reply(&c.chat, &tail);
                        r.natasha_lines(topic.as_deref(), c.chat);
                        r.natasha.lines.spoke(now_secs());
                        // 剛問的那句在字幕上做記號（#1211）：開著影音才拿
                        r.media_asked(cx);
                        if now {
                            r.natasha_closed(rest, last, none, tail, cx);
                        }
                        if let Some(job) = c.live.and_then(|l| l.job) {
                            r.natasha.queue(job, topic, None);
                        }
                    }
                    None if r.api.is_none() => return,
                    None => r.natasha.close_missed(),
                }
                r.natasha_next(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 收完尾換上存好的之後：整理重點存起來，或把她最後那則還沒念的念完
    fn natasha_closed(
        &mut self,
        rest: bool,
        last: Option<Line>,
        none: bool,
        tail: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.natasha.notes_for.take().filter(|_| rest) {
            // 只認後端存好的那則；寫到一半的不存
            match last.as_ref().and_then(|l| trend::notes_in(&l.body)) {
                Some(t) => self.video_note_save(&id, t.to_owned(), cx),
                None => self.natasha.note = Some("這次沒整理出重點，沒有存".into()),
            }
        } else if rest {
            // 後面還有排著的：她會接著回，不寫沒回成
            let n = &self.natasha;
            if none && n.jobs.is_empty() && n.outbox.is_empty() {
                self.natasha.note = Some(natasha::NO_REPLY.into());
            }
            let (body, moods) = last.map_or((tail, Vec::new()), |l| (l.body, l.moods));
            self.natasha_speak(&body, &moods, true);
        }
        let n = &mut self.natasha;
        n.partial.clear();
        n.live = None;
        n.asked = n.jobs.front().map(|q| q.asked);
        if !n.away && self.natasha_reading().is_none() {
            self.natasha.scroll.scroll_to_bottom();
        }
    }

    /// 聽寫到的一句：送出；圖還在縮、沒送就留到輸入框，不用再說一次
    pub(crate) fn natasha_heard(&mut self, text: String, cx: &mut Context<Self>) {
        if !self.natasha_tell(text.clone(), theme::look().voice, cx) {
            self.natasha.unsaid = Some(text);
        }
    }

    /// 開始一直聊：麥克風開到按「結束」，安靜也一直聽。看不到這一列、切到別的視窗、有別的聲音在播就暫停
    /// （麥克風關掉），回來自己接著聽；換了耳機、登出、太久沒講話或離開太久才結束（[`stay`]）
    fn chat_start(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.natasha_api().filter(|_| self.natasha.chat.is_none()) else {
            return;
        };
        self.natasha_open(cx);
        self.natasha_hush();
        self.others_hold(cx);
        let n = &mut self.natasha;
        (n.rec, n.hearing, n.note) = (None, false, None);
        // 剛按結束又開：她還在想的那一輪照樣念
        n.mute = false;
        n.hears += 1;
        n.chat = Some(Chatting {
            mic: Some(n.listen(false)),
            stay: Stay::new(Place::Desktop, SystemTime::now()),
            seen: voice::Seen::default(),
            api,
            devices: voice::devices(),
            topic: None,
            back: None,
            deaf: false,
            since: Instant::now(),
            loud: None,
            wait: 0,
            held: false,
            over: false,
            cut: None,
            wave: Wave::default(),
            bars: [FLOOR; BARS],
            at: Instant::now(),
        });
        cx.notify();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            if !this.update(cx, Self::chat_tick).unwrap_or(false) {
                return;
            }
        })
        .detach();
    }

    /// 結束；`why` 是為什麼（按「結束」的不用說）。念到一半的停下來，還在寫的字照樣寫完
    pub(crate) fn chat_end(&mut self, why: Option<&str>, cx: &mut Context<Self>) {
        let n = &mut self.natasha;
        // 丟掉就關麥克風
        if n.chat.take().is_none() {
            return;
        }
        n.mute = true;
        n.wait = false;
        if let Some(s) = &n.speaker {
            s.stop();
            s.pause(false);
            s.low(false);
        }
        if let Some(why) = why {
            n.note = Some(why.to_owned().into());
        }
        cx.notify();
    }

    /// 她在念、已經寫出字的時候按「換我說」：停下來、馬上聽
    fn chat_cut(&mut self, cx: &mut Context<Self>) {
        let on = self.chat_hers() == Hers::Speaking;
        self.natasha_hush();
        if let Some(c) = &mut self.natasha.chat {
            c.held = false;
            c.cut = on.then(Instant::now);
            c.stay.said(SystemTime::now());
        }
        cx.notify();
    }

    /// 她現在在做什麼（一直聊用）
    fn chat_hers(&self) -> Hers {
        let n = &self.natasha;
        let on = |s: &Speaker| s.speaking() && !s.paused();
        if n.speaker.as_ref().is_some_and(on) {
            Hers::Speaking
        } else if n.waiting() {
            Hers::Thinking
        } else {
            Hers::Quiet
        }
    }

    /// 她在聽、想、講還是被插話：人物和聲波照同一個
    fn natasha_state(&self) -> AvatarState {
        let n = &self.natasha;
        let chat = n.chat.as_ref();
        let cut = |c: &Chatting| {
            c.cut
                .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
        };
        if chat.is_some_and(cut) {
            return AvatarState::Interrupted;
        }
        if n.rec.is_some() || chat.is_some_and(Chatting::talking) {
            return AvatarState::Listening;
        }
        match self.chat_hers() {
            Hers::Speaking => AvatarState::Speaking,
            Hers::Thinking => AvatarState::Thinking,
            Hers::Quiet if n.hearing || chat.is_some_and(|c| c.wait > 0) => AvatarState::Thinking,
            Hers::Quiet if chat.is_some_and(|c| c.mic.is_some()) => AvatarState::Listening,
            Hers::Quiet => AvatarState::Idle,
        }
    }

    /// 正在出聲的多大聲：她在念是她的，其他是麥克風
    fn natasha_loud(&self) -> f32 {
        let n = &self.natasha;
        if self.chat_hers() == Hers::Speaking {
            return n.speaker.as_ref().map_or(0., Speaker::level);
        }
        let chat = (n.chat.as_ref()).and_then(|c| Some(c.mic.as_ref()?.level()));
        (n.rec.as_ref().map(Recorder::level)).or(chat).unwrap_or(0.)
    }

    /// 每 0.05 秒看一次麥克風那邊說什麼、該不該暫停；回 false 是結束了
    fn chat_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let loud = self.others_loud();
        if let Some(c) = (self.natasha.chat.as_mut()).filter(|c| loud && c.since.elapsed() > QUIET)
        {
            c.loud = Some(Instant::now());
        }
        let loud = self.chat_loud();
        let other = self.natasha.elsewhere();
        // 切到自己電腦上的東西（natasha_api 是 None）、登出也不聽
        let there = !loud && !other && self.natasha_api().is_some() && !voice::away(cx);
        let Some(c) = &mut self.natasha.chat else {
            return false;
        };
        let same = (self.api.as_ref()).is_some_and(|a| Arc::ptr_eq(a, &c.api));
        match (c.stay).tick(SystemTime::now(), there && !c.seen.hidden(), same) {
            Some(Move::End(why)) => self.chat_end(Some(why), cx),
            Some(Move::Pause) => self.chat_pause(cx),
            Some(Move::Resume) => self.chat_resume(cx),
            None => {}
        }
        let hers = self.chat_hers();
        let Some(c) = &self.natasha.chat else {
            return false;
        };
        let Some(mic) = &c.mic else { return true };
        mic.hers(hers);
        while let Some(said) = (self.natasha.chat.as_ref())
            .and_then(|c| c.mic.as_ref())
            .and_then(Talk::next)
        {
            match said {
                Mic::Event(e) => self.chat_on(e, cx),
                Mic::Stopped(why) => self.chat_end(Some(&why), cx),
            }
        }
        let (now, loud) = (self.natasha_state(), self.natasha_loud());
        let n = &mut self.natasha;
        let Some(c) = &mut n.chat else { return false };
        if let Some(mic) = &c.mic {
            let why = voice::dead_note(mic.name());
            let on = n.note.as_ref().is_some_and(|n| **n == *why);
            if mic.dead() != on {
                n.note = (!on).then(|| why.into());
            }
            if mic.live.deafened() && !std::mem::replace(&mut c.deaf, true) {
                n.note = Some(stay::DEAFENED.into());
            }
        }
        let dt = c.at.elapsed().as_secs_f64();
        c.at = Instant::now();
        c.bars = *c.wave.step(now, loud, dt);
        cx.notify();
        true
    }

    /// 有別的聲音在播（影音、老師），或停了還沒滿 2 秒：不聽。開始時才叫它們停的，要一下子才真的停下來
    fn chat_loud(&self) -> bool {
        let c = self.natasha.chat.as_ref().and_then(|c| c.loud);
        c.is_some_and(|t| t.elapsed() < QUIET)
    }

    /// 暫停：麥克風關掉，錄到一半的、還在聽寫的都不要，她停在念到的地方
    fn chat_pause(&mut self, cx: &mut Context<Self>) {
        let n = &mut self.natasha;
        let Some(c) = &mut n.chat else { return };
        c.mic = None;
        c.topic = n.lines.topic().map(str::to_owned);
        (c.wait, c.held, c.over, c.back) = (0, false, false, None);
        c.bars = [FLOOR; BARS];
        if let Some(s) = &n.speaker {
            s.pause(true);
            s.low(false);
        }
        cx.notify();
    }

    /// 回來了：接著聽，她從停的地方接著念（他說過「等一下」的照樣停著）
    fn chat_resume(&mut self, cx: &mut Context<Self>) {
        let n = &mut self.natasha;
        let Some(c) = &mut n.chat else { return };
        if voice::devices() != c.devices {
            return self.chat_end(
                Some("麥克風、耳機或喇叭換了，先結束了，要接著聊再按一次"),
                cx,
            );
        }
        let deaf = c.deaf;
        c.back = Some(Instant::now());
        c.at = Instant::now();
        let mic = n.listen(deaf);
        if let Some(c) = &mut n.chat {
            c.mic = Some(mic);
        }
        if let Some(s) = n.speaker.as_ref().filter(|_| !n.wait) {
            s.pause(false);
        }
        cx.notify();
    }

    fn chat_on(&mut self, e: Event, cx: &mut Context<Self>) {
        let hold = |n: &mut Natasha, cut: bool| {
            let said = !n.partial.is_empty();
            if let Some(c) = &mut n.chat {
                c.over = talk_over(c.held, c.over, cut, said);
                c.held = true;
                if cut {
                    c.cut = Some(Instant::now());
                }
            }
            if let Some(s) = &n.speaker {
                s.pause(true);
                s.low(false);
            }
        };
        match e {
            // 她在想的時候他先講了：還沒念的先不念
            Event::Talk => hold(&mut self.natasha, false),
            Event::Cut => hold(&mut self.natasha, true),
            // 好像有人插話：她先小聲，不是就還回去
            Event::Duck | Event::Back => {
                if let Some(s) = &self.natasha.speaker {
                    s.low(e == Event::Duck);
                }
            }
            Event::Send(i) => self.chat_say(i, cx),
            // 安靜多久、聊多久結束由 stay 看
            Event::Idle | Event::Full => {}
        }
    }

    /// 第 `i` 次的聲音拿去聽寫，等他真的講完了才跟她說
    fn chat_say(&mut self, i: u32, cx: &mut Context<Self>) {
        let Some(api) = self.natasha_api() else {
            return;
        };
        let n = &mut self.natasha;
        let Some(c) = &mut n.chat else { return };
        let Some(live) = c.mic.as_ref().map(|m| m.live.clone()) else {
            return;
        };
        c.wait += 1;
        let at = n.at.unwrap_or(0).min(n.script.len());
        let hers: String = (n.script[at.saturating_sub(1)..].iter().take(2))
            .map(String::as_str)
            .collect();
        cx.spawn(async move |this, cx| {
            let (a, l) = (api.clone(), live.clone());
            let got = (cx.background_executor())
                .spawn(async move { l.say(i, &hers, |w| Ok(a.listen_live(w)?)) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 暫停過、又開了一次的不是同一支：晚回來的不要
                let mine = |c: &&mut Chatting| {
                    (c.mic.as_ref()).is_some_and(|m| Arc::ptr_eq(&m.live, &live))
                };
                let Some(c) = r.natasha.chat.as_mut().filter(mine) else {
                    return;
                };
                c.wait -= 1;
                r.chat_got(got, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn chat_got(&mut self, got: Said, cx: &mut Context<Self>) {
        if let (Said::Text(_) | Said::Hold, Some(c)) = (&got, &mut self.natasha.chat) {
            c.stay.said(SystemTime::now());
        }
        match got {
            Said::Error { login: true, .. } => return self.expired(),
            Said::Error { end: true, .. } => {
                return self.chat_end(Some("連續聽不到，先結束了，可以打字"), cx)
            }
            Said::Error { why, .. } => self.natasha.note = Some(why.into()),
            Said::Again | Said::Drop => {}
            // 只是叫她等：一直停著（不從停的地方接著念），他下一句再接
            Said::Hold => {
                if let Some(c) = &mut self.natasha.chat {
                    c.held = false;
                }
                return self.natasha_wait(cx);
            }
            Said::Text(said) => {
                let n = &mut self.natasha;
                let over = n.chat.as_ref().is_some_and(|c| c.over);
                if let Some(c) = &mut n.chat {
                    c.held = false;
                    c.over = false;
                }
                // 他開口時她還沒出聲出字：不算打斷，她接著把第一句講完（收著的下一幀念），這句排在後面
                if !over {
                    if let Some(s) = &n.speaker {
                        s.pause(false);
                    }
                }
                n.pressed = !over;
                // 用講的就是一句話，跟打字一樣；會改資料的照舊要在畫面上按
                let told = self.natasha_tell(said.clone(), true, cx);
                self.natasha.pressed = false;
                if told {
                    return;
                }
                self.natasha.unsaid = Some(said);
            }
        }
        // 不是在問她（一聲咳嗽、聽不出字）：從停的地方接著念；他說過「等一下」的照樣停著（審查 4453194）
        let n = &mut self.natasha;
        if let Some(c) = (n.chat.as_mut()).filter(|c| !c.talking() && c.wait == 0) {
            c.held = false;
            if let Some(s) = n.speaker.as_ref().filter(|_| !n.wait) {
                s.pause(false);
            }
        }
    }

    /// 一直聊的那一列（代替輸入列）：現在輪到誰、換我說、結束
    fn chat_bar(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = &self.natasha;
        let c = n.chat.as_ref()?;
        c.seen.mark();
        let hers = self.chat_hers();
        let dead = c.mic.as_ref().is_some_and(Talk::dead);
        let name = c.mic.as_ref().map_or("", Talk::name).to_owned();
        let other = self.natasha.elsewhere();
        let (word, busy) = match (&c.mic, hers) {
            (None, _) if other => ("暫停中", false),
            (None, _) if self.chat_loud() => ("有別的聲音在播，停了再聽", false),
            (None, _) => (stay::PAUSED, false),
            _ if dead => ("沒有聲音", false),
            (Some(m), _) if m.talking() => ("在聽你說", false),
            _ if c.wait > 0 => ("在聽寫", false),
            (Some(m), Hers::Speaking) if m.barge() => ("開口就能插話", true),
            (_, Hers::Speaking) => ("她講完再聽你說", true),
            // 還沒寫出字時他直接講就好（不算打斷，她照順序回），沒有可以停的，不出「換我說」
            (_, Hers::Thinking) => ("她在想", !n.partial.is_empty()),
            _ if (c.back).is_some_and(|t| t.elapsed() < Duration::from_secs(3)) => {
                (stay::RESUMED, false)
            }
            _ => ("換你說", false),
        };
        let live = matches!(
            self.natasha_state(),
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
                    // 換你說的時候看得到是哪支麥克風在聽
                    (div().id("natasha-chat-mic").flex_1().min_w_0().truncate())
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .when(hers == Hers::Quiet && !dead, |d| {
                            let tip = format!("在用的麥克風：{name}");
                            d.child(name)
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        }),
                )
                .when(dead, |d| {
                    d.children(voice::SOUND_SETTINGS.map(|u| {
                        (Button::new("natasha-chat-sound").small().ghost())
                            .label("聲音設定")
                            .tooltip("打開系統的聲音設定，換一支麥克風")
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(u)))
                    }))
                })
                .when(other, |d| {
                    d.child(
                        Button::new("natasha-chat-here")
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
                        Button::new("natasha-chat-cut")
                            .small()
                            .ghost()
                            .label("換我說")
                            .tooltip("她先停下來，馬上聽你說")
                            .on_click(cx.listener(|r, _, _, cx| r.chat_cut(cx))),
                    )
                })
                .child(
                    Button::new("natasha-chat-end")
                        .small()
                        .primary()
                        .rounded(ButtonRounded::Size(px(16.)))
                        .label("結束")
                        .on_click(cx.listener(|r, _, _, cx| r.chat_end(None, cx))),
                )
                .into_any_element(),
        )
    }

    /// 按下說話：她在念、在寫就插話
    pub(crate) fn natasha_talk_down(&mut self, cx: &mut Context<Self>) {
        // 一直聊的時候本來就在聽：快捷鍵是「換我說」
        if self.natasha.chat.is_some() {
            return self.chat_cut(cx);
        }
        if std::mem::take(&mut self.natasha.hearing) {
            self.natasha.hears += 1;
            return cx.notify();
        }
        // 再按一下：不等安靜，現在就送
        if self.natasha.rec.as_ref().is_some_and(Recorder::free) {
            return self.natasha_talk_up(cx);
        }
        if self.natasha_api().is_none() || self.natasha.rec.is_some() {
            return;
        }
        self.natasha_open(cx);
        self.natasha_hush();
        self.others_hold(cx);
        self.natasha.note = None;
        self.natasha.rec = Some(Recorder::start());
        cx.notify();
    }

    /// 放開說話鍵：按住說的就送；只按了一下的接著聽，講完自己送
    pub(crate) fn natasha_talk_go(&mut self, cx: &mut Context<Self>) {
        match &self.natasha.rec {
            Some(rec) if rec.free() => {}
            Some(rec) if rec.let_go() => {
                cx.notify();
                self.talk_wait(|r| Some(&mut r.natasha.rec), Self::natasha_talk_up, cx);
            }
            _ => self.natasha_talk_up(cx),
        }
    }

    /// 按了一下的那句：講完就 `up`；說話鍵不在畫面上、切到別的視窗就關麥克風、不送
    pub(crate) fn talk_wait(
        &mut self,
        rec: fn(&mut Root) -> Option<&mut Option<Recorder>>,
        up: fn(&mut Root, &mut Context<Root>),
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let more = this.update(cx, |r, cx| {
                // 切到別的視窗也一樣：不在前面就不聽
                let away = voice::away(cx);
                let Some(slot) = rec(r) else {
                    return false;
                };
                let Some(now) = slot.as_ref().filter(|s| s.free()) else {
                    return false;
                };
                if away || now.hidden() {
                    *slot = None;
                    cx.notify();
                } else if now.over() {
                    up(r, cx);
                } else {
                    return true;
                }
                false
            });
            if !more.unwrap_or(false) {
                return;
            }
        })
        .detach();
    }

    /// 停錄、聽寫、送出；聽寫 GPU 掛了就叫你打字
    fn natasha_talk_up(&mut self, cx: &mut Context<Self>) {
        let Some(rec) = self.natasha.rec.take() else {
            return;
        };
        let Some(api) = self.natasha_api() else {
            return;
        };
        self.natasha.hearing = true;
        self.natasha.hears += 1;
        let (seq, hears) = (self.natasha.seq, self.natasha.hears);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { hear(&a, rec) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || r.natasha.hears != hears {
                    return;
                }
                // 先放開：等的時候打了字、按了三句話（seq 變了）也不能一直卡在聽寫中
                r.natasha.hearing = false;
                if r.natasha.seq != seq {
                    return cx.notify();
                }
                match got {
                    Ok(text) => {
                        r.natasha.pressed = true;
                        r.natasha_heard(text, cx);
                        r.natasha.pressed = false;
                    }
                    Err(Some(e)) => r.natasha.note = Some(e.into()),
                    // 401：跟其他畫面一樣走登入過期
                    Err(None) => return r.expired(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 說話的快捷鍵（同說話鍵：按住說，或按一下）：Mac ⌥Space、Windows Ctrl+Space（先攔下來，輸入框才不會打進空白）
    pub(crate) fn natasha_key_down(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let m = &ev.keystroke.modifiers;
        let held = if cfg!(target_os = "macos") {
            m.alt && !m.control && !m.platform
        } else {
            m.control && !m.alt
        };
        if ev.keystroke.key != "space" || !held || self.api.is_none() {
            return false;
        }
        if !ev.is_held {
            // 錄音時看得到她（右欄收著就打開，資安審查 1d2dd8c）
            self.natasha_show();
            self.natasha_talk_down(cx);
        }
        true
    }

    pub(crate) fn natasha_key_up(&mut self, ev: &KeyUpEvent, cx: &mut Context<Self>) -> bool {
        if ev.keystroke.key == "space" && self.natasha.rec.as_ref().is_some_and(|r| !r.free()) {
            self.natasha_talk_go(cx);
            return true;
        }
        false
    }

    /// 每 1/30 秒：人物的狀態、音量；念稿出錯的話寫出來；有新的一幀才重畫
    fn natasha_tick(&mut self, cx: &mut Context<Self>) {
        // 切到自己電腦上的東西：排著的句子不再去後端拿聲音（切回來按重聽）
        let kept = self.natasha_kept().is_some();
        if let Some(s) = (self.natasha.speaker.as_ref()).filter(|s| kept && s.speaking()) {
            s.stop();
        }
        // 按著說話、聽寫也停：錄到一半的丟掉，聽寫回來的不送
        if kept {
            let n = &mut self.natasha;
            if n.rec.take().is_some() {
                n.note = Some("換到你電腦上的東西，剛剛那句沒送".into());
                cx.notify();
            }
            if n.hearing {
                n.hearing = false;
                n.hears += 1;
                cx.notify();
            }
        }
        // 放開、聽寫完了：錄音時先收著的接著念（在換下一輪之前，換了就清掉了）
        let n = &mut self.natasha;
        if !kept && !n.holding() {
            if let Some((text, moods, done)) = n.held.take() {
                self.natasha_speak(&text, &moods, done);
            }
        }
        // 念完了、切回來了：排著的下一輪接著跟，還沒送的接著送
        if !kept {
            self.natasha_next(cx);
            self.natasha_post(cx);
        }
        let (state, loud) = (self.natasha_state(), self.natasha_loud());
        let n = &mut self.natasha;
        let paused = n.speaker.as_ref().is_some_and(Speaker::paused);
        let talking = n.speaker.as_ref().is_some_and(Speaker::speaking);
        let speaking = talking && !paused;
        let mut changed = std::mem::replace(&mut n.talking, talking) != talking;
        // 控制列跟著正在播的那句走；人物的嘴型也照這句
        let now = n.speaker.as_ref().and_then(Speaker::now);
        if let Some(i) = now.and_then(|t| (t as usize).checked_sub(1)) {
            if n.at != Some(i) && i < n.script.len() {
                n.at = Some(i);
                n.words.clone_from(&n.script[i]);
                changed = true;
            }
        }
        if let Some(e) = n.speaker.as_ref().and_then(Speaker::take_error) {
            if e.is_none() {
                return self.expired();
            }
            n.note = e.map(Into::into);
            changed = true;
        }
        let look = (self.reading.is_some() || self.section == Section::Media)
            .then_some(nook_draw::avatar::Side::Left);
        if let Some(st) = &n.stage {
            let feel = if speaking {
                n.at.and_then(|i| n.feels.get(i)?.as_deref())
            } else {
                n.mood.as_deref()
            };
            let mood = feel.and_then(Mood::parse);
            let words = n.words.clone();
            st.set(|i| {
                i.state = state;
                i.mood = mood;
                i.level = loud;
                i.words = words;
                i.look_at = look;
            });
            let c = st.count.load(std::sync::atomic::Ordering::SeqCst);
            if c != n.frames || matches!(st.status(), stage::Status::Failed(_)) && speaking {
                n.frames = c;
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    fn natasha_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(q) = self.natasha.input.clone() {
            if let Some(said) = self.natasha.unsaid.take() {
                q.update(cx, |s, cx| {
                    let all = format!("{}{said}", s.value());
                    s.set_value(all, window, cx)
                });
            }
            return q;
        }
        let q = cx.new(|cx| InputState::new(window, cx).placeholder("跟 Natasha 說…"));
        let sub = cx.subscribe_in(&q, window, |root, q, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter {
                secondary: false, ..
            } = ev
            {
                let text = q.read(cx).value().to_string();
                if root.natasha_tell(text, false, cx) {
                    q.update(cx, |s, cx| s.set_value("", window, cx));
                }
            }
            // 空的那顆是一直聊，有字是送出
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        self.natasha.input = Some(q.clone());
        self.natasha._input_sub = Some(sub);
        self.natasha._focus_sub = Some(cx.observe_window_activation(window, |r, w, cx| {
            if w.is_window_active() || !voice::away(cx) {
                return;
            }
            // 一直聊的由 chat_tick 暫停
            if r.natasha.rec.take().is_some() {
                // 丟掉 Recorder 就停錄，不送聽寫
                r.natasha.note = Some("切到別的視窗，剛剛那句沒送".into());
                cx.notify();
            }
        }));
        q
    }

    fn natasha_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(q) = self.natasha.input.clone() {
            let text = q.read(cx).value().to_string();
            if self.natasha_tell(text, false, cx) {
                q.update(cx, |s, cx| s.set_value("", window, cx));
            }
        }
    }

    /// 右下角的人物：說話時背後的光跟著音量亮。不畫、設定關了就沒有
    fn natasha_figure(&mut self, t: &Tokens, window: &mut Window) -> Option<gpui_kit::Div> {
        let n = &mut self.natasha;
        let stage = n.stage.as_ref()?;
        let level = n.speaker.as_ref().map_or(0.0, Speaker::level);
        let loud = if n.rec.is_some() {
            1.
        } else if let Some(c) = (n.chat.as_ref())
            .and_then(|c| c.mic.as_ref())
            .filter(|m| m.talking())
        {
            (c.level() * 6.).min(1.)
        } else {
            (level * 6.).min(1.)
        };
        let frame = stage.frame();
        if let Some(f) = &frame {
            if let Some(old) = n.shown.replace(f.clone()).filter(|s| !Arc::ptr_eq(s, f)) {
                let _ = window.drop_image(old);
            }
        }
        Some(stage::corner(frame, "N", loud, t))
    }

    /// 回答裡的連結：book:／media:／chip: 回那頁、那秒、那行（[`nook_core::spot`]），其他同 Wiki 頁
    pub(crate) fn natasha_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        use nook_core::cache::BookKind;
        use nook_core::spot::{parse, Spot};
        let spot = parse(url);
        // 開到 App 裡的頁：焦點離開聊天的輸入框，那頁的鍵（空白播放、←→）才有反應
        if spot.is_some() {
            window.focus(&self.focus, cx);
        }
        match spot {
            Some(Spot::Book { id, at, quote }) => {
                let book = match &self.shelf {
                    crate::Shelf::Ready(l) => {
                        l.iter().find(|b| u64::try_from(b.id) == Ok(id)).cloned()
                    }
                    _ => None,
                };
                let wants = at.as_ref().map(|a| match a {
                    At::Page(_) => BookKind::Pdf,
                    At::Cfi(_) => BookKind::Epub,
                });
                let have = book
                    .as_ref()
                    .and_then(|b| b.file_type.as_deref().and_then(BookKind::from_ext));
                // 書架還沒載到：照連結的位置認格式；都沒有就留在書庫
                self.go_read(cx);
                let Some(kind) = have.or(wants) else {
                    self.book_from = None;
                    return;
                };
                let title = book.map_or(String::new(), |b| b.title().to_owned());
                // 頁碼給了 EPUB 這種對不上的：開在上次讀到的地方
                let at = at.filter(|_| wants == Some(kind));
                let seek = crate::Seek { quote, href: None };
                self.open_at(id, kind, title.into(), at, seek, cx);
            }
            Some(Spot::Media { id, ms }) => self.open_media_at(id, ms, window, cx),
            Some(Spot::Chip { design, file, at }) => {
                self.go(Section::Chip, cx);
                self.chip_open_at(design, file, at, cx);
            }
            Some(Spot::Wiki(slug)) => {
                self.open_wiki(slug, true, cx);
                self.go(Section::Wiki, cx);
            }
            None => self.wiki_link(url, cx),
        }
    }

    fn natasha_chat(
        &self,
        w: f32,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let me = cx.entity().downgrade();
        // 她以前的回答下面一顆「再念一次」（開著念稿、她沒在回的時候）
        let can_replay = self.natasha.speaker.is_some()
            && theme::look().voice
            && self.natasha.job.is_none()
            && self.natasha.notes_for.is_none();
        // 「念這則中」只在念稿還在念（或暫停）時；念完就變回「再念一次」
        let reading = self.natasha.replay.filter(|_| {
            self.natasha
                .speaker
                .as_ref()
                .is_some_and(|s| s.speaking() || s.paused())
        });
        let wheel = cx.listener(|r, _, _, _| r.natasha.away = true);
        // 在對話串裡選字：不是 Wiki 頁上選的
        let unpick = cx.listener(|r, e, window, cx| {
            r.wiki_unpick();
            r.ask_pick_down(askpick::From::Talk, e);
            // 她自己那頁沒有別欄
            if r.section != Section::Natasha {
                Pane::Hers.press(e, window, cx);
            }
        });
        let said = self.natasha_reading();
        let (follow, scroll) = (!self.natasha.away, &self.natasha.scroll);
        // src 是 None：你自己打的，網址照樣點得開；其他誰寫的都只開出處裡有的
        // 還沒說過話：列幾句可以直接點。還在讀、讀不到時不列：點了會接在還沒拿到的那串後面
        let mut starts = (self.natasha.lines.lines().is_empty() && self.natasha.note.is_none())
            .then(|| {
                let starts =
                    nook_core::natasha::starters(self.natasha.lines.topic(), self.chip_doing());
                let one = |(i, q): (usize, &'static str)| {
                    ui::chip(("natasha-start", i), q, false, t)
                        .border_1()
                        .border_color(rgb(t.line))
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.natasha_tell(q.into(), false, cx);
                        }))
                };
                (div().flex().flex_col().items_center().gap(px(6.)))
                    .children(starts.iter().copied().enumerate().map(one))
            });
        let written = self.natasha.lines.lines().len();
        // 換頁接著聊：每段開頭那條先畫好（下面的 bubble 一直借著 cx）
        let mut heads: Vec<(usize, AnyElement)> = (self.natasha.lines.parts().iter().enumerate())
            .filter_map(|(p, part)| Some((part.from, self.natasha_part(p, part, t, cx)?)))
            .collect();
        let mut bubble =
            |i: usize, body: &str, hers: bool, src: Option<&[Source]>, redo: bool, lit: bool| {
                let sources = src.map(<[Source]>::to_vec);
                // 還在寫的那則：連結等存好、出處核過才開
                let writing = i == written;
                let again = redo.then(|| {
                    let me = me.clone();
                    Button::new(("natasha-replay", i))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Play)
                        .label(if reading == Some(i) {
                            "念這則中"
                        } else {
                            "再念一次"
                        })
                        .tooltip("從頭念這則，念稿列可上一句、下一句")
                        .on_click(move |_, _, cx| {
                            let _ = me.update(cx, |r, cx| r.natasha_replay(i, cx));
                        })
                });
                let me = me.clone();
                let said = said.as_ref().filter(|(line, _)| *line == i);
                let said = said.map(|(_, at)| at.clone());
                let from = said.as_ref().filter(|_| writing && follow);
                let from = from.map(|at| at.start);
                let md = said_view(i, body, said, t.accent, follow, window, cx);
                let scroll = scroll.clone();
                if let Some(from) = from {
                    keep_up(md.clone(), from, scroll.clone(), window);
                }
                let text = TextView::new(&md)
                    .selectable(true)
                    .stream_fade(writing)
                    .on_reveal(move |line, window, _| {
                        // 念到的那句不在畫面上：捲到看得到，上下留一點
                        let (view, gap) = (scroll.bounds(), px(24.));
                        let mut to = scroll.offset();
                        if line.top() < view.top() + gap {
                            to.y += view.top() + gap - line.top();
                        } else if line.bottom() > view.bottom() - gap {
                            to.y -= line.bottom() - (view.bottom() - gap);
                        }
                        scroll.set_offset(to);
                        window.refresh();
                    })
                    .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
                    // 模型寫的網址，不在出處裡的畫成一般字
                    .link(move |l, _| {
                        let ok = !writing && sources.as_ref().is_none_or(|s| opens(&l.url, s));
                        ok.then(|| l.clone())
                    })
                    .on_link_click(move |url, _, window, cx| {
                        let url = url.to_string();
                        let _ = me.update(cx, |r, cx| r.natasha_link(&url, window, cx));
                    });
                div()
                    .flex()
                    .flex_col()
                    .map(|d| if hers { d.items_start() } else { d.items_end() })
                    .child(
                        div()
                            .max_w(px((w * 0.85).min(820.)))
                            .px(px(14.))
                            .py(px(9.))
                            .rounded(px(16.))
                            // 字幕框跳過來的那則：框起來幾秒
                            .when(lit, |d| d.border_2().border_color(rgb(t.accent)))
                            // 她的：跟卡片同一個底和細邊，不另外調一個灰
                            .when(hers && !t.dark, |d| d.shadow(ui::hairline(t)))
                            .bg(if hers {
                                ui::tint(
                                    if t.dark {
                                        mix(t.card, t.fg, 0.05)
                                    } else {
                                        t.card
                                    },
                                    0xf0,
                                )
                            } else {
                                ui::tint(mix(t.card, t.accent, 0.28), 0xf0)
                            })
                            .text_size(tx(14.))
                            .child(text),
                    )
                    .children(again)
            };
        let n = &self.natasha;
        let mut list = div()
            .id("natasha-chat")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&n.scroll)
            .on_scroll(wheel)
            .capture_any_mouse_down(unpick)
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            // 話少的時候貼著輸入列，不浮在最上面
            .child(div().flex_1());
        // 第幾個子元素（字幕框跳過來時照這個捲）
        let mut kids = 1;
        let goto = n
            .goto
            .filter(|(_, at)| at.elapsed() < GOTO_LIT)
            .map(|(id, _)| id);
        if n.lines.lines().is_empty() && !n.waiting() && n.partial.is_empty() {
            list = list.child(
                div()
                    .px(px(12.))
                    .text_size(tx(13.))
                    .text_color(rgb(t.muted))
                    .text_center()
                    // 她自己那頁、設定沒有「在看的這頁」
                    .child(match self.page() {
                        Section::Natasha | Section::Settings => {
                            "想問什麼都可以，用打的或按「說話」"
                        }
                        _ => "問我正在看的這頁，用打的或按「說話」",
                    }),
            );
            list = list.children(starts.take());
        }
        for (i, l) in n.lines.lines().iter().enumerate() {
            // 換頁接著聊：這一段從這則起（#1196）
            let head: Vec<_> = heads.extract_if(.., |(from, _)| *from == i).collect();
            kids += head.len();
            list = list.children(head.into_iter().map(|(_, h)| h));
            if !l.pictures.is_empty() {
                kids += 1;
                list =
                    list.child(div().flex().flex_wrap().justify_end().gap(px(6.)).children(
                        (l.pictures.iter()).map(|p| seen_view(n.pictures.get(&p.id), t)),
                    ));
            }
            // 她連著回的幾則接成一則：要找的是第二則也框這則
            let lit = goto.is_some_and(|g| l.has(g));
            if lit && n.goto_scroll.replace(false) {
                // 前一則放在最上面：跳到的那則上面看得到前文（「像剛剛講的」）。
                // 不用 scroll_to_item：它只捲到剛好看得到，往下跳時前一則貼在底，跳到的那則落在下面看不到
                n.scroll
                    .scroll_to_top_of_item(kids.saturating_sub(1).max(1));
            }
            kids += 1;
            list = list.child(bubble(
                i,
                &l.body,
                l.hers(),
                (l.from != ME).then_some(&l.sources[..]),
                can_replay && l.hers(),
                lit,
            ));
        }
        let end = n.lines.lines().len();
        list = list.children(heads.into_iter().map(|(_, h)| h));
        // 寫完到存好的那則拿回來之間，片段先留著，不閃
        if !n.partial.is_empty() {
            let body = typing::tidy(&n.partial, n.typed);
            list = list.child(bubble(end, &body, true, Some(&[]), false, false));
        } else if n.waiting() {
            let secs = n.asked.map_or(0, |t| t.elapsed().as_secs());
            let line = Live::waiting(n.live.as_ref(), secs);
            list = list.child(ui::waiting("natasha-wait", line, t).px(px(14.)).py(px(9.)));
        }
        // 先說了一段、還在查：下面一行寫在查什麼
        let more = n.live.as_ref().filter(|_| !n.partial.is_empty());
        if let Some(l) = more.and_then(Live::looking) {
            list = list.child(
                div()
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(l.clone()),
            );
        }
        let below = n.scroll.max_offset().y + n.scroll.offset().y;
        let newest = (n.away && below > px(120.)).then(|| {
            div()
                .absolute()
                .bottom(px(8.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    Button::new("natasha-newest")
                        .small()
                        .rounded(ButtonRounded::Size(px(14.)))
                        .icon(IconName::ArrowDown)
                        .label("到最新")
                        .shadow_md()
                        .on_click(cx.listener(|r, _, _, cx| r.natasha_newest(cx))),
                )
        });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(list)
            .children(newest)
            .into_any_element()
    }

    /// 對話裡一段的開頭：換頁之後寫「現在在看：…」；這頁以前聊過的收著，按了展開
    fn natasha_part(
        &self,
        i: usize,
        part: &nook_core::thread::Part<Line>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let older = part.older.len();
        if i == 0 && older == 0 {
            return None;
        }
        let head = (div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .py(px(4.)))
        .when(i > 0, |d| {
            d.child(
                (div().w_full().flex().items_center().gap(px(8.)))
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(div().flex_1().h_px().bg(rgb(t.line)))
                    .child(
                        div()
                            .flex_none()
                            .max_w(gpui_kit::relative(0.8))
                            .truncate()
                            .child(format!("現在在看：{}", part.label)),
                    )
                    .child(div().flex_1().h_px().bg(rgb(t.line))),
            )
        })
        .when(older > 0, |d| {
            d.child(
                Button::new(("natasha-older", i))
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronUp)
                    .label(format!("這頁以前聊過 {older} 句"))
                    .tooltip("展開以前在這頁聊的")
                    .on_click(cx.listener(move |r, _, _, cx| r.natasha_unfold(i, cx))),
            )
        });
        Some(head.into_any_element())
    }

    /// 展開第 `i` 段以前聊的：正在重念的那則跟著往後移
    fn natasha_unfold(&mut self, i: usize, cx: &mut Context<Self>) {
        let n = &mut self.natasha;
        let Some(p) = n.lines.parts().get(i) else {
            return;
        };
        let (from, more) = (p.from, p.older.len());
        n.lines.unfold(i);
        if let Some(r) = n.replay.as_mut().filter(|r| **r >= from) {
            *r += more;
        }
        n.away = true;
        cx.notify();
    }

    /// 字幕框「到對話裡看前後」（#1211）：打開 Natasha、捲到那則（收在「這頁以前聊過」的先展開），
    /// 框起來亮幾秒。對話裡找不到（比拿回來的還早）回 false，框裡寫一句
    pub(crate) fn natasha_goto(&mut self, id: i64, cx: &mut Context<Self>) -> bool {
        let n = &self.natasha;
        // 欄收著時對話停在收起來那時的那一串，打開才換成這頁的
        let coming = !self.natasha_open
            || !n.loaded
            || n.note.as_deref() == Some(LOADING)
            || n.older_busy > 0;
        if coming && n.lines.spot(id).is_none() {
            // 還沒拿回來不算找不到：打開她的欄，拿回來再找（[`Self::natasha_goto_again`]）
            self.natasha.goto_wait = Some(id);
            self.natasha_show();
            cx.notify();
            return true;
        }
        let spot = match self.natasha.lines.spot(id) {
            Some(Spot::Folded(p)) => {
                self.natasha_unfold(p, cx);
                self.natasha.lines.spot(id)
            }
            s => s,
        };
        if !matches!(spot, Some(Spot::Line(_))) {
            // 比最近拿回來的還早：去拿那則前後那段；拿過還是沒有才算找不到
            return self.natasha.around != Some(id) && self.natasha_around(id, cx);
        }
        self.natasha_show();
        let n = &mut self.natasha;
        n.goto = Some((id, Instant::now()));
        n.goto_scroll.set(true);
        // 不要被新的字拉回最下面
        n.away = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(GOTO_LIT).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        cx.notify();
        true
    }

    /// 字幕框要找的那則比對話裡拿回來的還早（#1211）：打開她的欄，拿那則前後那段收進「這頁以前聊過」，再找一次。
    /// 拿的時候換了串、登出就不管；拿不到，字幕框寫原因、鈕留著可以再按
    fn natasha_around(&mut self, id: i64, cx: &mut Context<Self>) -> bool {
        let Some(api) = self.natasha_api() else {
            return false;
        };
        let topic = self.natasha.lines.topic().map(str::to_owned);
        self.natasha_show();
        cx.spawn(async move |this, cx| {
            let (a, t) = (api.clone(), topic.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.chat_around(t.as_deref(), id) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || r.natasha.lines.topic() != topic.as_deref() {
                    return;
                }
                match got {
                    Ok(rows) => {
                        let n = &mut r.natasha;
                        let put = n.lines.around(topic.as_deref(), rows).unwrap_or_default();
                        // 插在正在重念的那則前面的，那則往後移
                        if let Some(at) = n.replay.as_mut() {
                            for k in put {
                                *at += usize::from(k <= *at);
                            }
                        }
                        // 只在拿回來的這次找：之後對話重拿、換串回來再按，會重新拿
                        n.around = Some(id);
                        let found = r.natasha_goto(id, cx);
                        r.natasha.around = None;
                        if !found {
                            r.media_asked_far(id, None);
                        }
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => r.media_asked_far(id, Some(e.to_string())),
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// 對話拿回來了：按的時候還沒拿到的那則再找一次；拿完了還是沒有，字幕框改說「比對話裡拿回來的還早」
    fn natasha_goto_again(&mut self, cx: &mut Context<Self>) {
        let n = &self.natasha;
        if n.older_busy > 0 || n.note.as_deref() == Some(LOADING) {
            return;
        }
        let Some(id) = self.natasha.goto_wait.take() else {
            return;
        };
        if !self.natasha_goto(id, cx) {
            self.media_asked_far(id, None);
            cx.notify();
        }
    }

    /// 往上翻舊話時按「到最新」：回到最下面，接著照常跟著新的字捲。
    /// 正在重念以前那則時只到最下面，不跟：跟了會馬上被拉回那則
    fn natasha_newest(&mut self, cx: &mut Context<Self>) {
        let last = self.natasha.lines.lines().len().saturating_sub(1);
        self.natasha.away = self.natasha_reading().is_some_and(|(line, _)| line < last);
        self.natasha.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// `w` 寬的一塊（整頁或右欄）：對話是主角、用整個寬度；人物像直播主站在右下角，不擋字（站長 #1050）。
    /// 夠寬時對話一直到底、她在旁邊；窄的時候念稿列在她左邊
    pub(crate) fn natasha_body(
        &mut self,
        w: f32,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // 本機 Wiki 由這台的 Herdr 回答，不用登入
        if let Some(Kept::Wiki) = self.natasha_kept() {
            self.natasha_hidden();
            return self.local_ask(cx);
        }
        if self.api.is_none() {
            return div()
                .p(px(12.))
                .text_color(rgb(t.muted))
                .child("登入後就能跟 Natasha 說話")
                .into_any_element();
        }
        if let Some(Kept::File(file)) = self.natasha_kept() {
            let file = file.to_owned();
            self.natasha_hidden();
            return div()
                .p(px(16.))
                .pr(px(44.))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(12.))
                .text_size(tx(14.))
                .text_color(rgb(t.muted))
                .child("這是你電腦上的檔。檔名、內容和你問的話都不會送出去，所以 Natasha 在這裡看不到它。")
                // 公司版沒有這顆：按錯一次，公司的檔就送出去了
                .children((!cfg!(nook_public)).then_some(file).map(|p| {
                    Button::new("natasha-local-ok")
                        .small()
                        .label("只有這個檔，可以送給她看")
                        .tooltip("檔名和內容會送到 quarktech.org；公司的檔不要按")
                        .on_click(cx.listener(move |r, _, _, cx| {
                            r.natasha.local_ok = Some(p.clone());
                            cx.notify();
                        }))
                }))
                .into_any_element();
        }
        self.natasha_open(cx);
        self.natasha_pictures(cx);
        if let Some(s) = &self.natasha.stage {
            s.visible(true);
        }
        let big = w >= stage::BESIDE_W;
        let figure = self.natasha_figure(t, window);
        let input = self.natasha_input(window, cx);
        let chat = self.natasha_chat(w, t, window, cx);
        let say_bar = self.natasha_say_bar(t, cx);
        let label = self.natasha.lines.label().to_owned();
        let n = &self.natasha;
        let talk = talk_pill("natasha-talk", n.rec.as_ref(), n.hearing, t)
            .tooltip(|w, cx| {
                Tooltip::new(if cfg!(target_os = "macos") {
                    "按一下（或 ⌥Space）就開始聽，講完自動送出；也可以按住說、放開送出"
                } else {
                    "按一下（或 Ctrl+Space）就開始聽，講完自動送出；也可以按住說、放開送出"
                })
                .build(w, cx)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|r, _, _, cx| r.natasha_talk_down(cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|r, _, _, cx| r.natasha_talk_go(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|r, _, _, cx| r.natasha_talk_go(cx)),
            );
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        // 有字、有圖是送出，空的是一直聊
        let send =
            !input.read(cx).value().trim().is_empty() || !n.shots.is_empty() || n.fitting > 0;
        let chat_bar = self.chat_bar(t, cx);
        let chatting = chat_bar.is_some();
        let composer = div()
            .flex_none()
            .mx(px(12.))
            .mb(px(14.))
            .px(px(6.))
            .h(px(44.))
            .flex()
            .items_center()
            .gap(px(4.))
            .rounded(px(22.))
            .bg(ui::tint(t.card, 0xf2))
            .border_1()
            .border_color(if focused {
                ui::tint(t.accent, 0x99)
            } else {
                ui::tint(t.fg, 0x14)
            })
            .shadow_md()
            // 點輸入框、按住說話不清掉 Wiki 頁上選的字：下一句要帶
            .when(self.section == Section::Wiki, |d| {
                d.keep_text_selection("natasha-composer")
            })
            // 公司版不能附圖：按錯一次，公司的截圖就送出去了
            .when(!cfg!(nook_public), |d| {
                d.children((!chatting).then(|| {
                    Button::new("natasha-attach")
                        .ghost()
                        .small()
                        .rounded(ButtonRounded::Size(px(16.)))
                        .size(px(32.))
                        .icon(IconName::Plus)
                        .tooltip("附圖（也可以直接貼上截圖）")
                        .on_click(cx.listener(|r, _, _, cx| r.natasha_pick(cx)))
                }))
            })
            .children(chat_bar)
            .when(!chatting, |d| {
                d.child(div().flex_1().min_w_0().child({
                    let me = cx.entity().downgrade();
                    Input::new(&input)
                        .appearance(false)
                        .on_paste(move |item, _, cx| {
                            let raw = picture::pasted(item);
                            if cfg!(nook_public) || raw.is_empty() {
                                return false;
                            }
                            let _ = me.update(cx, |r, cx| r.natasha_attach(raw, cx));
                            true
                        })
                }))
                .child(talk)
                .child({
                    let b = Button::new("natasha-send")
                        .primary()
                        .small()
                        .rounded(ButtonRounded::Size(px(16.)))
                        .size(px(32.))
                        .disabled(n.hearing);
                    if send {
                        (b.icon(IconName::ArrowUp).tooltip("送出（Enter）"))
                            .on_click(cx.listener(|r, _, window, cx| r.natasha_send(window, cx)))
                    } else {
                        (b.icon(Lucide::AudioLines)
                            .tooltip("一直聊：不用按，講完她就回"))
                        .on_click(cx.listener(|r, _, _, cx| r.chat_start(cx)))
                    }
                })
            });
        let shots = (!n.shots.is_empty()).then(|| {
            div()
                .flex_none()
                .flex()
                .gap(px(8.))
                .px(px(18.))
                .pb(px(8.))
                .children(n.shots.iter().enumerate().map(|(i, s)| {
                    let (w, h) = fit(&s.thumb, 96., 64.);
                    div()
                        .relative()
                        .child(
                            img(s.thumb.image.clone())
                                .w(px(w))
                                .h(px(h))
                                .rounded(px(10.)),
                        )
                        .child(
                            div().absolute().top(px(-6.)).right(px(-6.)).child(
                                Button::new(("natasha-shot-off", i))
                                    .xsmall()
                                    .rounded(ButtonRounded::Size(px(10.)))
                                    .icon(IconName::Close)
                                    .tooltip("不附這張")
                                    .on_click(cx.listener(move |r, _, _, cx| {
                                        if i < r.natasha.shots.len() {
                                            r.natasha.shots.remove(i);
                                        }
                                        cx.notify();
                                    })),
                            ),
                        )
                }))
        });
        let loading = n.note.as_deref() == Some(LOADING);
        let late = loading && self.waits.late("chat");
        let again = (late || n.missed == Some(n.loads))
            .then(|| late::retry("chat", cx, |r, cx| r.natasha_fetch(true, cx)).xsmall());
        let note = n.note.clone().map(|note| {
            let note = if late {
                "比平常久，還在讀取…".into()
            } else {
                note
            };
            let unsent = !n.unsent.is_empty();
            let buttons = (again.is_some() || unsent).then(|| {
                div().flex().gap(px(8.)).children(again).when(unsent, |d| {
                    d.child(
                        Button::new("natasha-again")
                            .xsmall()
                            .ghost()
                            .label("再送一次")
                            .on_click(cx.listener(|r, _, _, cx| {
                                r.natasha_again(cx);
                            })),
                    )
                })
            });
            // 字自己一行、鈕排在下面：窄欄時人物在右邊，跟鈕擠同一行會被擠成一個字一行
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(18.))
                .pb(px(6.))
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(div().min_w_0().child(note))
                .children(buttons)
        });
        let col = || div().min_w_0().flex().flex_col();
        // 對話用整個寬度，只有最下面這一段讓給她：念稿、輸入列就在她旁邊。
        // 窄的時候輸入列擺她底下，不然太短
        let shots = shots.map(IntoElement::into_any_element);
        let (inner, outer) = if big && figure.is_some() {
            ((shots, Some(composer)), (None, None))
        } else {
            ((None, None), (shots, Some(composer)))
        };
        let talk = col().flex_1().min_h_0().child(chat).child(
            div()
                .flex_none()
                .flex()
                .items_end()
                .child(
                    col()
                        .flex_1()
                        .children(note)
                        .children(say_bar)
                        .children(inner.0)
                        .children(inner.1),
                )
                .children(figure.map(|f| f.mr(px(12.)))),
        );
        let back = Hsla::from(rgb(if self.section == Section::Natasha {
            t.bg
        } else {
            t.panel
        }));
        // 捲上去的話在標題底下淡掉，不是切一半
        let fade = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(16.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(back, 0.),
                linear_color_stop(back.opacity(0.), 1.),
            ));
        div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(back)
            // 在聊哪個（#870）：右上角是收起鈕，右邊留位置
            .child(
                div()
                    .flex_none()
                    .pl(px(18.))
                    .pr(px(80.))
                    .pt(px(12.))
                    .pb(px(4.))
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(div().truncate().child(format!("在聊：{label}")))
                    .children(self.natasha_hint().map(|h| div().child(h))),
            )
            .child(
                (div().relative().flex_1().min_h_0().flex().flex_col())
                    .child(talk)
                    .child(fade),
            )
            .children(outer.0)
            .children(outer.1)
            .into_any_element()
    }

    /// 收起時右緣的窄邊：小頭像，點了打開右欄；她在想、在講時頭像旁亮一點
    pub(crate) fn natasha_strip(&self, t: &Tokens, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.natasha.waiting() || self.chat_hers() == Hers::Speaking;
        let face = div()
            .relative()
            .size(px(32.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(ui::tint(t.accent, 0x24))
            .text_color(rgb(t.accent))
            .text_size(tx(14.))
            .child("N")
            .when(busy, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .right(px(0.))
                        .size(px(8.))
                        .rounded_full()
                        .bg(rgb(t.accent)),
                )
            });
        div()
            .id("natasha-strip")
            .flex_none()
            .w(px(STRIP_W))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(10.))
            .bg(rgb(t.panel))
            .border_l_1()
            .border_color(rgb(t.line))
            .cursor_pointer()
            .tooltip(|w, cx| {
                Tooltip::new(format!("跟 Natasha 說話（{}\\）", crate::MOD)).build(w, cx)
            })
            .on_click(cx.listener(|r, _, _, cx| r.natasha_toggle(cx)))
            .child(face)
    }

    /// Natasha 欄收起來、切到別頁：人物停畫
    pub(crate) fn natasha_hidden(&self) {
        if let Some(s) = &self.natasha.stage {
            s.visible(false);
        }
    }
}

/// 念稿控制列（像影音、上課；Natasha 和舉手的回答共用）：上一句、暫停、下一句、x/n、重聽；
/// 上面是上一句、這句、下一句，點了跳過去（`slim` 不放：旁邊已經標著念到哪句，站長 12/26）
pub(crate) struct SayBar<'a> {
    pub id: &'static str,
    /// 不能是空的
    pub script: &'a [String],
    pub slim: bool,
    pub at: usize,
    pub speaking: bool,
    pub paused: bool,
    pub seek: fn(&mut Root, usize, &mut Context<Root>),
    pub pause: fn(&mut Root, &mut Context<Root>),
    pub stop: fn(&mut Root, &mut Context<Root>),
}

impl SayBar<'_> {
    pub(crate) fn view(&self, t: &Tokens, cx: &mut Context<Root>) -> gpui_kit::Stateful<Div> {
        let total = self.script.len();
        let at = self.at.min(total.saturating_sub(1));
        let (speaking, paused) = (self.speaking, self.paused);
        let (seek, pause, stop) = (self.seek, self.pause, self.stop);
        let line = |i: usize, cur: bool, cx: &mut Context<Root>| {
            let d = div()
                .id(("line", i))
                .cursor_pointer()
                .text_size(tx(if cur { 14. } else { 12. }))
                .line_clamp(if cur { 3 } else { 1 })
                .on_click(cx.listener(move |r, _, _, cx| seek(r, i, cx)))
                .child(self.script[i].clone());
            if cur {
                d.pl(px(10.))
                    .border_l_2()
                    .border_color(rgb(t.accent))
                    .text_color(rgb(t.fg))
            } else {
                d.text_color(rgb(t.muted))
                    .hover(|d| d.text_color(rgb(t.fg)))
            }
        };
        let icon = |id: &'static str, i: IconName, tip: &'static str| {
            Button::new(id).small().ghost().icon(i).tooltip(tip)
        };
        let (play_icon, play_tip) = if !speaking {
            (IconName::Play, "從頭再念")
        } else if paused {
            (IconName::Play, "繼續念")
        } else {
            (IconName::Pause, "暫停")
        };
        div()
            .id(self.id)
            .map(|d| if self.slim { d.p(px(4.)) } else { d.p(px(10.)) })
            .flex()
            .flex_col()
            .gap(px(6.))
            .rounded(px(12.))
            .bg(ui::tint(t.card, 0xf2))
            .border_1()
            .border_color(ui::tint(t.fg, 0x14))
            .when(!self.slim, |d| {
                d.children(at.checked_sub(1).map(|i| line(i, false, cx)))
                    .child(line(at, true, cx))
                    .children((at + 1 < total).then(|| line(at + 1, false, cx)))
            })
            .child(
                // 側欄窄放不下時，右邊三個整組換到下一行，不擠出框外
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        icon("prev", IconName::ChevronLeft, "上一句")
                            .disabled(at == 0)
                            .on_click(
                                cx.listener(move |r, _, _, cx| seek(r, at.saturating_sub(1), cx)),
                            ),
                    )
                    .child(
                        Button::new("play")
                            .small()
                            .primary()
                            .icon(play_icon)
                            .accessibility_label(play_tip)
                            .tooltip(play_tip)
                            .on_click(cx.listener(move |r, _, _, cx| pause(r, cx))),
                    )
                    .child(
                        icon("next", IconName::ChevronRight, "下一句")
                            .disabled(at + 1 >= total)
                            .on_click(cx.listener(move |r, _, _, cx| seek(r, at + 1, cx))),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(tx(12.))
                                    .text_color(rgb(t.muted))
                                    .child(format!("{}/{total}", at + 1)),
                            )
                            .child(
                                Button::new("again")
                                    .small()
                                    .ghost()
                                    .icon(gpui_kit::assets::IconName::Repeat1)
                                    .tooltip("重聽這句")
                                    .on_click(cx.listener(move |r, _, _, cx| seek(r, at, cx))),
                            )
                            .child(
                                icon("stop", IconName::Close, "不念了")
                                    .disabled(!speaking)
                                    .on_click(cx.listener(move |r, _, _, cx| stop(r, cx))),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 同一輪只排一次_整理重點的補記上() {
        let mut n = Natasha::default();
        // 對話串先回來帶著還在寫的那輪，說的回應才到
        n.queue(7, None, None);
        n.queue(7, None, Some("v".into()));
        assert_eq!(n.jobs.len(), 1);
        assert_eq!(n.jobs[0].notes.as_deref(), Some("v"));
        // 已經在跟的那輪
        n.jobs.clear();
        n.job = Some(8);
        n.queue(8, None, Some("v".into()));
        assert!(n.jobs.is_empty());
        assert_eq!(n.notes_for.as_deref(), Some("v"));
    }

    #[test]
    fn 打斷過的_跟完的_不再接回來() {
        let mut n = Natasha {
            job: Some(9),
            ..Default::default()
        };
        assert_eq!(n.cut(), Some(9));
        assert_eq!(n.job, None);
        n.queue(9, None, None);
        n.finished(10);
        n.queue(10, None, None);
        assert!(n.jobs.is_empty());
    }

    #[test]
    fn 收尾拿不到對話串_整理重點不再卡著() {
        let mut n = Natasha {
            notes_for: Some("v".into()),
            closing: true,
            ..Default::default()
        };
        assert!(n.busy() && n.noting("v"));
        n.close_missed();
        assert!(!n.busy() && !n.noting("v"));
    }

    #[test]
    fn 他在聽寫時她先不念_聽寫完才念() {
        let mut n = Natasha {
            hearing: true,
            ..Default::default()
        };
        assert!(n.hold("第一句。", &[], false));
        assert!(n.hold("第一句。第二句。", &[], true));
        assert_eq!(n.held, Some(("第一句。第二句。".into(), Vec::new(), true)));
        n.hearing = false;
        assert!(!n.hold("第一句。第二句。", &[], true));
        assert_eq!(n.held, None);
    }

    #[test]
    fn 等一下之後_咳嗽不念_新的一句或按繼續才念() {
        let mut n = Natasha {
            unsaid: Some("剛剛沒送的".into()),
            ..Default::default()
        };
        n.wait_for_him();
        assert_eq!(n.unsaid, None);
        // 還在寫的收著不念；咳一聲、聽不出字（聽寫回 Again／Drop）不動 wait，照樣收著
        assert!(n.hold("第一句。", &[], false));
        assert!(n.holding());
        assert!(n.hold("第一句。第二句。", &[], true));
        // 說了新的一句（按鈕問也走 natasha_say_with）、點念稿某一句或按繼續：不等了，照常念
        assert!(n.go_on());
        assert!(!n.holding());
        assert!(!n.hold("第一句。第二句。", &[], true));
        assert_eq!(n.held, None);
        // 沒在等時按繼續照舊是暫停／繼續
        assert!(!n.go_on());
    }

    #[test]
    fn 一直聊_他開口時她還沒出字_不算打斷() {
        // 剛開口：她還沒出字不算，已經出字或在念算
        assert!(!talk_over(false, false, false, false));
        assert!(talk_over(false, false, false, true));
        assert!(talk_over(false, false, true, false));
        // 他還在講時她才寫出字：不改
        assert!(!talk_over(true, false, false, true));
        // 已經算了的不會變回不算；講到一半被判插話的算
        assert!(talk_over(true, true, false, false));
        assert!(talk_over(true, false, true, false));
    }
}
