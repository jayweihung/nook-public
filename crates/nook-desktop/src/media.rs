//! 影音頁（第 3 步）：清單、播放、逐字稿、倍速、循環、續播。
//! 聲音交給隱藏的內嵌網頁 player.html 的 `<audio>` 播（設計稿 v5 §9 第 9 點）；這裡照它回報的時間推算現在位置、
//! 標出正在念的句子、存播放位置。資料和規則都在 nook-core::media，跟 Android 共用。
//! 卡片縮圖跟網頁一樣直接跟外站拿（只收 https、不帶金鑰）；只拿捲到的那幾張。
//! 重點詞照網頁拿 wiki 聽力頁（/knowledge/coach/lesson_page），拿不到什麼都不說。
//! 中譯字幕要 `?fields=cues_zh`（後端 #5908），沒有就不出「中譯」按鈕。
//! shortcut: 沒做迷你播放器、關 App 時存位置；之後要再加

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::{SelectableText, TextSelection};
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable};
use gpui_kit::{
    canvas, div, img, list, prelude::*, relative, rgb, rgba, AnyElement, Bounds, ClickEvent,
    Context, DispatchPhase, ElementId, Entity, FontWeight, HighlightStyle, Image, ImageFormat,
    ImageSource, KeyDownEvent, ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, ScrollHandle, SharedString, Subscription,
    Task, Window,
};
use nook_core::api::{ApiError, Client};
use nook_core::asked;
use nook_core::bold::bold;
use nook_core::items::{Item, Pick};
use nook_core::lesson::Figure;
use nook_core::look;
use nook_core::media::{
    self, Asset, ClozeLevel, Cue, Lesson, Loop, Playback, PlayerMsg, SavePlayback, Saver, Sentence,
    Shadow, Suggestion, Term, Word,
};
use nook_core::natasha::VISIBLE_MAX;
use nook_core::words::Said;

use crate::natasha::{said_view, With};
use crate::theme::{self, px, tx, Tokens};
use crate::{askpick, late, now_ms, ui, web, words, Root, Section, OPENING};

/// 單字的 AI 貼圖（去背）墊的淺色底，深淺主題都一樣
pub(crate) const STICKER_BG: u32 = 0xf4f1ea;
/// 倍速（同網頁）
const RATES: [f32; 3] = [0.75, 1., 1.25];
/// 重拿過網址之後，播超過這麼久才再給一次重試
const RETRY_AGAIN: Duration = Duration::from_secs(60);
/// ←→ 跳幾毫秒
const STEP_MS: i64 = 5_000;
/// 答錯的紅（主題沒有紅；淺色、深色底都看得清楚）
pub(crate) const WRONG: u32 = 0xe5484d;
/// 卡片：最窄多寬、左右間隔、上下間隔
const CARD_MIN_W: f32 = 220.;
const CARD_GAP: f32 = 20.;
const ROW_GAP: f32 = 24.;
/// 捲動區左右各多出這麼寬，卡片的影子才不會被切掉
pub(crate) const BLEED: f32 = 16.;
/// 封面的圓角
const COVER_R: f32 = 10.;
/// 標題一行多高（固定兩行，同一排的「來源 · 日期」才會對齊）
const TITLE_LH: f32 = 19.;

/// 一排放幾張卡（同網頁 grid：2／3／4 欄，寬螢幕再多）
pub(crate) fn card_cols(width: f32) -> usize {
    if width <= 0. {
        return 3;
    }
    (((width + CARD_GAP) / (CARD_MIN_W + CARD_GAP)) as usize).clamp(1, 6)
}

/// 量內容區多寬（量到才知道一排放幾張）；寬度變了重畫一次
pub(crate) fn width_probe(width: Rc<Cell<f32>>) -> impl IntoElement + Styled {
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let w = theme::unpx(b.size.width);
            if (w - width.get()).abs() > 0.5 {
                width.set(w);
                window.on_next_frame(|w, _| w.refresh());
            }
        },
    )
    .w_full()
    .h(px(0.))
}

fn source_hash(source: &str) -> usize {
    source.bytes().fold(2_166_136_261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16_777_619)
    }) as usize
        >> 9 // 低位元太集中：現有的五個來源會撞成三種顏色
}

/// 來源色標：同一個來源永遠同一色（圖表那六色輪流）
fn source_color(source: &str, t: &Tokens) -> u32 {
    [
        t.series1, t.series2, t.series3, t.series4, t.series5, t.series6,
    ][source_hash(source) % 6]
}

/// 沒有縮圖的封面底：來源色調進卡片色，分深淺兩種，六種顏色撞了還有得分
fn source_bg(source: &str, t: &Tokens) -> u32 {
    let k = if source_hash(source) / 30 % 2 == 1 {
        0.36
    } else {
        0.2
    };
    look::mix(t.card, source_color(source, t), k)
}

/// 沒有縮圖的封面上那個很淡的大圖示；跟顏色分開挑，撞色的兩個來源還是看得出差別
fn source_icon(source: &str) -> Lucide {
    [
        Lucide::AudioLines,
        Lucide::Headphones,
        Lucide::Radio,
        Lucide::Mic,
        Lucide::Rss,
    ][source_hash(source) / 6 % 5]
}

/// 選集員推薦放幾集、小封面多寬
const PICKS: usize = 4;
const PICK_W: f32 = 128.;

/// 封面多寬就多高：16:9
fn cover_h(w: f32) -> f32 {
    (w * 9. / 16.).round()
}

/// 一張卡片多寬（還沒量到內容區多寬時先當最窄）
fn card_w(width: f32) -> f32 {
    let cols = card_cols(width) as f32;
    ((width - CARD_GAP * (cols - 1.)) / cols).max(CARD_MIN_W)
}

/// 一集的封面：有縮圖放縮圖，沒有就用來源的顏色和名字排一張，像播客封面。
/// 聽到哪（0–1）貼在下緣，兩邊讓開圓角
fn cover(
    a: &Asset,
    pic: Option<Arc<Image>>,
    (w, h): (f32, f32),
    frac: Option<f32>,
    t: &Tokens,
) -> gpui_kit::Div {
    let color = source_color(&a.source, t);
    let big = w >= 180.;
    let d = div()
        .relative()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded(px(COVER_R))
        // Cover 會把比較高的縮圖（4:3、方的）放大超出框，不裁就蓋到下面的標題
        .overflow_hidden();
    let d = match pic {
        Some(pic) => d.bg(rgb(t.hover)).child(
            img(pic)
                .size_full()
                .rounded(px(COVER_R))
                .object_fit(ObjectFit::Cover),
        ),
        None => d
            .bg(rgb(source_bg(&a.source, t)))
            .text_color(rgb(look::mix(color, t.fg, 0.5)))
            .child(
                Icon::new(source_icon(&a.source))
                    .absolute()
                    .top(px(h * 0.12))
                    .right(px(w * 0.05))
                    .size(px(h * 0.56))
                    .text_color(ui::tint(color, if t.dark { 0x3d } else { 0x38 })),
            )
            .child(
                div()
                    .absolute()
                    .left(px(if big { 14. } else { 10. }))
                    .right(px(if big { 60. } else { 10. }))
                    .bottom(px(if big { 12. } else { 8. }))
                    .truncate()
                    .text_size(tx(if big { 19. } else { 14. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(a.source_label().to_owned()),
            ),
    };
    d.children(frac.filter(|f| *f > 0.).map(|f| {
        div()
            .absolute()
            .left(px(COVER_R))
            .right(px(COVER_R))
            .bottom_0()
            .h(px(3.))
            .rounded_t(px(1.5))
            .bg(rgba(0x00000040))
            .child(
                div()
                    .h_full()
                    .w(relative(f))
                    .rounded_t(px(1.5))
                    .bg(rgb(t.accent)),
            )
    }))
}

#[derive(Default)]
pub struct Media {
    list: Option<Vec<Asset>>,
    played: HashMap<String, Playback>,
    /// 載入中、拿不到這類的一行
    note: Option<SharedString>,
    player: Option<Player>,
    /// 第 0 項是上面那幾塊（繼續播放、選集員、篩選），後面一排一項：整頁一起捲，小視窗也看得到卡片
    grid: Option<ListState>,
    /// 隱藏的播放器頁；第一次開一集才建
    pub(crate) sound: web::Slot,
    opened: bool,
    /// 播放器頁送了 ready
    ready: bool,
    /// 頁面還沒好時要跑的 JS，好了照順序跑
    pending: String,
    /// 每開一集加一，背景拿回來時還是同一號才用
    seq: u64,
    /// 從 Natasha 的連結來：哪一集、從幾 ms 播
    jump: Option<(String, i64)>,
    /// 開 App 接回來的那一集：打開但停著
    still: Option<String>,
    loading: bool,
    /// 選的來源、分類（None 是全部）
    source: Option<String>,
    category: Option<String>,
    /// 搜尋框和裡面的字
    find: Option<(Entity<InputState>, Subscription)>,
    query: String,
    /// 清單區的寬（量到才知道一排放幾張）
    width: Rc<Cell<f32>>,
    /// 播放器進度條畫在哪（點的位置換成時間）
    bar: Rc<Cell<Bounds<Pixels>>>,
    /// 卡片縮圖（video_id → 圖）；拿過的不管成不成功都記在 thumb_asked，不重拿
    thumbs: HashMap<String, Arc<Image>>,
    thumb_asked: HashSet<String>,
    /// 全螢幕：播放器佔滿內容區（側欄、Natasha 欄收起來；同網頁工作台的全螢幕）
    full: bool,
    /// 選集員推薦的、說了為什麼的那幾集
    picks: Vec<Item<Pick>>,
    /// 選集員挑的、等站長按的（拿不到就不畫，同網頁）
    suggest: Vec<Suggestion>,
    /// 正在送「開始」「不要」的那幾件
    suggest_busy: HashSet<i64>,
    /// 沒送成的那一行
    suggest_err: Option<SharedString>,
    /// 正在排進 wiki 的那幾集
    ingesting: HashSet<String>,
    /// 有集在整理中、每 20 秒重拿清單的迴圈在跑
    polling: bool,
    /// 音量條（第一次開一集才建），換集留著
    volume: Option<(Entity<SliderState>, Subscription)>,
    muted: bool,
    /// 跟讀：每句念完自動停（P 鍵），換集留著
    shadow: bool,
    /// 位置沒送到後端的那幾集：這台沒另外記，重開就回到上次送到的地方（swap.rs）
    pub(crate) unsaved: HashSet<String>,
    /// 「聽力測驗」「單字庫」分頁（study.rs）
    pub(crate) study: crate::study::Study,
}

impl Media {
    /// 開著的這集問過的那幾則回答的圖。記成負的：跟對話裡同一則（可能接了好幾則）各記各的
    pub(crate) fn asked_figs(&self) -> impl Iterator<Item = (i64, &Figure)> {
        let marks = self.player.iter().flat_map(|p| &p.asked);
        marks.filter_map(|m| Some((-m.reply?, m.figure.as_ref()?)))
    }

    /// 照來源、分類、搜尋的字篩過的
    fn shown(&self) -> Vec<&Asset> {
        media::pick(
            self.list.as_deref().unwrap_or_default(),
            &self.played,
            self.source.as_deref(),
            self.category.as_deref(),
            &self.query,
        )
    }
}

/// 練習模式（同網頁：一般、聽寫、填空；N／D／C 切換）
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Mode {
    #[default]
    Normal,
    Dictation,
    Cloze,
}

/// 聽寫（同網頁 DictationMode）：一次一句，念完自動暫停，打字送出對答案
#[derive(Default)]
struct Dictation {
    idx: usize,
    input: Option<(Entity<InputState>, Subscription)>,
    /// 下次畫的時候清掉輸入框（清要 window）
    clear: bool,
    /// 送出後每個字對不對
    diff: Option<Vec<(String, bool)>>,
    shown: bool,
    correct: usize,
    total: usize,
    /// 念完這句、叫播放器暫停了，等它回報
    pausing: bool,
}

/// 填空的一格
#[derive(Debug, Clone, Copy, Default)]
struct Blank {
    correct: Option<bool>,
    revealed: bool,
}

/// 填空（同網頁 ClozeMode）：每句挖幾個字，輸入框按 Enter 對答案、按 ? 看答案
#[derive(Default)]
struct Cloze {
    /// 每句挖第幾個字
    blanks: Vec<Vec<usize>>,
    /// 輸入框捲到才建：(句, 字) → 框
    inputs: HashMap<(usize, usize), (Entity<InputState>, Subscription)>,
    state: HashMap<(usize, usize), Blank>,
}

/// 存過的字的編號，在這集的哪幾句
type SavedIn = Vec<(i64, Vec<usize>)>;

struct Player {
    seq: u64,
    asset: Asset,
    cues: Vec<Cue>,
    /// 字幕還在拿
    loading: bool,
    /// 每句拆成的字和幾時念（逐字變色用）
    words: Vec<Vec<Word>>,
    /// 正在念的那句念到第幾個字（變了才重畫）
    said: usize,
    /// 重點詞（wiki 聽力頁）；還沒到、拿不到都是 None，拿不到什麼都不說（同網頁）
    lesson: Option<Lesson>,
    /// 每個重點詞的單字圖（core 已經擋掉不安全的 svg）
    figs: Vec<Option<Arc<Image>>>,
    /// 字幕那塊換成這集的聽力教材（M 鍵）
    study: bool,
    /// 中譯字幕（跟 cues 一句對一句）；空的就不出「中譯」按鈕
    zh: Vec<Cue>,
    /// 每句下面都顯示中譯（T 鍵）
    zh_all: bool,
    /// 沒全開時點那句旁邊的「中」看的那一句
    zh_one: Option<usize>,
    /// 這集問過 Natasha 的地方（#1211），舊的在前；開一集、她回完一句重拿
    asked: Vec<asked::Mark>,
    /// 每句字幕問過哪幾則（`asked` 的索引）
    asked_on: BTreeMap<usize, Vec<usize>>,
    /// 展開了哪一句的問答
    asked_open: Option<usize>,
    /// 這集有哪些存過的字：單字庫第幾版時算的；展開了沒
    saved: std::cell::RefCell<Option<(u64, Rc<SavedIn>)>>,
    saved_open: bool,
    /// 框裡打開來看的舊問答（他說的那則 id）；最新的一則一直開著
    asked_old: HashSet<i64>,
    /// 按了「到對話裡看前後」沒找到的那幾則：None 是拿過前後那段還是沒有；Some 是沒拿到的原因（鈕留著再按）
    asked_far: HashMap<i64, Option<String>>,
    lines: ListState,
    /// 聽力教材捲到哪
    study_scroll: ScrollHandle,
    /// 打開中、播不了這類的一行；None 就是好了
    status: Option<SharedString>,
    /// 連結指定從哪播（毫秒）：再試一次還要用
    jump: Option<i64>,
    /// 位置沒存到
    notice: Option<SharedString>,
    /// 叫播放器頁播了；之前收到的回報是上一集的，不算
    armed: bool,
    /// 播放器最後回報的位置和收到的時刻；現在位置 = 那時 + 經過時間 × 倍速
    pos_ms: i64,
    at: Instant,
    playing: bool,
    dur_ms: Option<i64>,
    rate: f32,
    lp: Loop,
    /// 跟讀記的上次位置（念過句尾才停）
    shadow: Shadow,
    cur: Option<usize>,
    /// 字幕清單上次跟到哪一句；None 是下一句一定捲過去（剛開、跳到別處），見 [`Player::follow`]
    at_line: Option<usize>,
    /// 上次跟著捲時清單停在哪：還在那裡就是沒人動過，接著跟
    placed: Option<ListOffset>,
    /// 上次捲的時候途中有句子還沒量過高度（當一行算），位置不準：量到了再捲一次
    rough: bool,
    saver: Saver,
    /// 網址過期、斷線時重拿過一次網址的時間；播起來而且過了 [`RETRY_AGAIN`] 才重算，免得一播就當掉的一直重來
    retried: Option<Instant>,
    /// 重拿網址、重開播放器頁時本來就停著：載好先不要播
    hold: bool,
    painted: Instant,
    /// 正在拖進度條：拖到的位置（放開才跳）
    scrub: Option<i64>,
    mode: Mode,
    /// 聽寫簡單（給提示）還是困難（預設，同網頁）
    dict_easy: bool,
    cloze_level: ClozeLevel,
    dict: Dictation,
    cloze: Cloze,
    _tick: Task<()>,
}

impl Player {
    fn now(&self) -> i64 {
        let mut ms = self.pos_ms;
        if self.playing {
            ms += (self.at.elapsed().as_secs_f64() * 1000. * f64::from(self.rate)) as i64;
        }
        self.dur_ms.map_or(ms, |d| ms.min(d))
    }

    fn set(&mut self, ms: i64) {
        self.pos_ms = ms;
        self.at = Instant::now();
    }

    fn set_cues(&mut self, cues: Vec<Cue>) {
        self.words = split_words(&cues, self.lesson.as_ref());
        self.cues = cues;
        self.saved.take();
        let m = std::mem::take(&mut self.asked);
        self.set_asked(m);
        self.relist();
    }

    /// 問過的地方換了、字幕換了：重新掛到每一句；展開的那句沒有了就收起來
    fn set_asked(&mut self, marks: Vec<asked::Mark>) {
        let on = asked::on_cues(&self.cues, &marks);
        // 記號多了、少了的那幾句重量高度（不整份重量：他捲在哪就留在哪）
        let changed: Vec<usize> = (self.asked_on.keys().chain(on.keys()))
            .copied()
            .filter(|i| self.asked_on.get(i) != on.get(i) && *i < self.cues.len())
            .collect();
        (self.asked_on, self.asked) = (on, marks);
        self.asked_open = self.asked_open.filter(|i| self.asked_on.contains_key(i));
        for i in changed {
            self.lines.splice(i..i + 1, 1);
        }
    }

    /// 展開、收起某一句的問答
    fn toggle_asked(&mut self, i: usize) {
        let was = self.asked_open.replace(i);
        if was == Some(i) {
            self.asked_open = None;
        }
        for j in [was, Some(i)]
            .into_iter()
            .flatten()
            .filter(|j| *j < self.cues.len())
        {
            self.lines.splice(j..j + 1, 1);
        }
    }

    /// 字幕清單從頭量（換一批、換練習方式）
    fn relist(&mut self) {
        self.lines.reset(self.cues.len());
        self.at_line = None;
    }

    /// 念到第 `i` 句：捲到中間，不是貼在底下（站長 12/19 截圖）。
    /// 自己捲到別處看（清單被動過、上一句也不在畫面上）、或正在拉捲軸就不拉回來；捲回念到的地方、點一句、跳上下句才再跟著捲。
    /// 清單剛重量、還沒畫過時不知道高度，對不準：那不是使用者捲走的，量到高度後再對準
    fn follow(&mut self, i: usize) {
        let view = self.lines.viewport_bounds();
        let still = self.placed == Some(self.lines.logical_scroll_top());
        if view.size.height <= px(0.) || (self.at_line == Some(i) && !(self.rough && still)) {
            return;
        }
        let seen = |q: usize| {
            self.lines
                .bounds_for_item(q)
                .is_some_and(|b| b.bottom() > view.top() && b.top() < view.bottom())
        };
        let go = (still || self.at_line.is_none_or(seen)) && !self.lines.is_scrollbar_dragging();
        self.at_line = Some(i);
        self.rough = false;
        if !go {
            return;
        }
        // 還沒量過高度的當 0
        let h = self
            .lines
            .bounds_for_item(i)
            .map_or(px(0.), |b| b.size.height);
        self.lines.scroll_to(ListOffset {
            item_ix: i,
            offset_in_item: px(0.),
        });
        self.lines
            .scroll_by(-((view.size.height - h) / 2.).max(px(0.)));
        let top = self.lines.logical_scroll_top();
        self.placed = Some(top);
        self.rough = (top.item_ix..=i).any(|q| self.lines.bounds_for_item(q).is_none());
    }

    /// 停著時也標亮、捲到目前那句（從連結開到 2:19、接上次的位置、拉進度條）；有動到就要重畫。
    /// 跟著過的那句不再拉，使用者停著時可以捲到別處看
    fn follow_still(&mut self) -> bool {
        let cur = media::cue_at(&self.cues, self.now());
        let was = (self.cur, self.at_line, self.placed);
        self.cur = cur;
        if let Some(i) = cur {
            self.follow(i);
        }
        was != (self.cur, self.at_line, self.placed)
    }

    fn dur_s(&self) -> Option<f64> {
        self.dur_ms
            .map(|d| d as f64 / 1000.)
            .or(self.asset.duration.map(|d| d as f64))
    }
}

/// 廣告句前面的小標籤
fn ad_tag(t: &Tokens) -> gpui_kit::Div {
    div()
        .flex_none()
        .mt(px(3.))
        .px(px(4.))
        .rounded(px(3.))
        .bg(rgb(t.line))
        .text_color(rgb(t.muted))
        .text_size(tx(11.))
        .line_height(tx(18.))
        .not_italic()
        .child("廣告")
}

/// 每句挖哪幾個字
fn cloze_blanks(cues: &[Cue], level: ClozeLevel) -> Vec<Vec<usize>> {
    cues.iter()
        .map(|c| media::cloze_blanks(&c.text, level))
        .collect()
}

fn seek_js(ms: i64) -> String {
    format!("window.nook && window.nook.seek({})", ms.max(0))
}

impl Root {
    /// 字大小、縮放變了：逐字稿每句的高度重量
    pub(crate) fn media_remeasure(&self) {
        if let Some(p) = &self.media.player {
            p.lines.remeasure();
        }
        if let Some(g) = &self.media.grid {
            g.remeasure();
        }
    }

    /// 拿清單和每集播到哪（第一次切到影音、按重新整理）
    pub(crate) fn load_media(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        self.load_suggestions(cx);
        let n = self.wait("media", cx);
        self.media.loading = true;
        self.media.note = None;
        let first = self.media.list.is_none();
        cx.notify();
        cx.spawn(async move |this, cx| {
            if first {
                let get = |a: &Client| Ok((a.media_list()?, a.media_playbacks()?));
                late::show_last(&this, cx, &api, "media", n, get, |r, (list, played), _| {
                    r.media.list = Some(list);
                    r.media.played = played;
                })
                .await;
            }
            let a = api.clone();
            let (list, played) = cx
                .background_executor()
                .spawn(async move {
                    std::thread::scope(|s| {
                        let played = s.spawn(|| a.media_playbacks());
                        (a.media_list(), played.join().unwrap())
                    })
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 等的時候換了帳號：舊金鑰撤銷了會回 401，不能拿它把新帳號登出，舊清單也不能蓋上去
                if !r.same_api(&api) || !r.newest("media", n) {
                    return;
                }
                r.media.loading = false;
                if matches!(list, Err(ApiError::Unauthorized))
                    || matches!(played, Err(ApiError::Unauthorized))
                {
                    r.expired();
                    cx.notify();
                    return;
                }
                let mut bad = Vec::new();
                match list {
                    Ok(l) => {
                        r.old.remove("media");
                        r.media.list = Some(l)
                    }
                    Err(e) if r.old_kept("media", &e) => {}
                    Err(e) => bad.push(format!("拿不到清單：{e}")),
                }
                let old = r.old.contains_key("media");
                let m = &mut r.media;
                match played {
                    Ok(p) => m.played = p,
                    // 上面那行已經說沒更新成、拿不到清單
                    Err(_) if old || !bad.is_empty() => {}
                    Err(e) => bad.push(format!("拿不到播放紀錄：{e}")),
                }
                m.note = (!bad.is_empty()).then(|| bad.join("；").into());
                r.poll_wiki(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 重拿清單，換掉徽章（畫面不閃、拿不到就留著舊的）
    pub(crate) fn refresh_list(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let list = cx
                .background_executor()
                .spawn(async move { a.media_list() })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) {
                    return;
                }
                match list {
                    Ok(l) => {
                        r.old.remove("media");
                        r.media.list = Some(l)
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => eprintln!("nook: 影音清單沒更新：{e}"),
                }
                r.poll_wiki(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 有集在排隊或整理中：20 秒後再拿一次清單；看著別頁或在播的時候先不拿
    fn poll_wiki(&mut self, cx: &mut Context<Self>) {
        let busy = |r: &Self| media::wiki_busy(r.media.list.as_deref().unwrap_or_default());
        if self.media.polling || !busy(self) {
            return;
        }
        self.media.polling = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(media::WIKI_POLL_MS))
                .await;
            let wait = this.update(cx, |r, cx| {
                let wait = busy(r) && (r.section != Section::Media || r.media.player.is_some());
                if !wait {
                    r.media.polling = false;
                    if busy(r) {
                        r.refresh_list(cx);
                    }
                }
                wait
            });
            if !matches!(wait, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    /// 選集員挑的影片；拿不到就當沒有（同網頁）
    fn load_suggestions(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    std::thread::scope(|s| {
                        let picks = s.spawn(|| a.picks());
                        (a.media_suggestions(), picks.join().unwrap())
                    })
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if r.same_api(&api) {
                    r.media.suggest = got.0.unwrap_or_default();
                    r.media.picks = got.1.unwrap_or_default();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 「開始」或「不要」
    fn answer_suggestion(&mut self, id: i64, start: bool, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        if !self.media.suggest_busy.insert(id) {
            return;
        }
        self.media.suggest_err = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.answer_suggestion(id, start) })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.media.suggest_busy.remove(&id);
                if !r.same_api(&api) {
                    return;
                }
                match got {
                    Ok(()) => {
                        r.media.suggest.retain(|s| s.id != id);
                        // 開始了的那集要有「W 排隊」
                        r.refresh_list(cx);
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => {
                        r.media.suggest_err = Some(media::act_error(&e).into());
                        // 可能別的地方已經按過了
                        r.load_suggestions(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 卡片的「整理」：排進 wiki
    fn ingest_episode(&mut self, vid: String, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        if !self.media.ingesting.insert(vid.clone()) {
            return;
        }
        self.media.note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (a, v) = (api.clone(), vid.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.ingest_video(&v) })
                .await;
            let _ = this.update(cx, |r, cx| {
                r.media.ingesting.remove(&vid);
                if !r.same_api(&api) {
                    return;
                }
                match got {
                    Ok(()) => r.refresh_list(cx),
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => r.media.note = Some(media::act_error(&e).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 只重拿逐字稿，播放不動
    fn reload_cues(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(p) = self.media.player.as_mut().filter(|p| !p.loading) else {
            return;
        };
        p.loading = true;
        let (seq, vid) = (p.seq, p.asset.video_id.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let one = cx
                .background_executor()
                .spawn(async move { api.media_one(&vid) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let Some(p) = r.media.player.as_mut().filter(|p| p.seq == seq) else {
                    return;
                };
                p.loading = false;
                match one {
                    Ok(full) => p.set_cues(full.and_then(|a| a.cues).unwrap_or_default()),
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => p.notice = Some(format!("逐字稿拿不到：{e}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 把現在的音量送給播放器頁
    fn send_volume(&mut self, cx: &Context<Self>) {
        let m = &self.media;
        let Some((s, _)) = &m.volume else { return };
        let v = if m.muted {
            0.
        } else {
            s.read(cx).value().end()
        };
        self.sound_js(media::volume_js(v));
    }

    /// 播放器頁跑一段 JS；還沒好就先記著
    pub(crate) fn sound_js(&mut self, js: String) {
        let m = &mut self.media;
        match m.sound.borrow().as_ref().filter(|_| m.ready) {
            Some(page) => page.eval(&js),
            None => {
                m.pending.push_str(&js);
                m.pending.push(';');
            }
        }
    }

    /// 播放器頁還沒建就建（第一次開一集、聽單字的原句）
    pub(crate) fn player_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.media.opened {
            return;
        }
        self.media.opened = true;
        web::open(&self.media.sound, web::Kind::Player, window, cx);
        let s = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.05)
                .default_value(1.)
        });
        let sub = cx.subscribe(&s, |r, _, ev: &SliderEvent, cx| {
            if matches!(ev, SliderEvent::Change(_)) {
                r.media.muted = false;
                r.send_volume(cx);
                cx.notify();
            }
        });
        self.media.volume = Some((s, sub));
    }

    /// 開一集：拿字幕和上次的位置，從那裡播（離結尾 5 秒內從頭）
    pub(crate) fn open_episode(&mut self, a: Asset, window: &mut Window, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        self.palette_seen(crate::palette::Pick::episode(&a));
        self.stop_player(cx);
        self.clip_stop();
        // 手機剛存的也要畫底線
        self.words_list(cx);
        self.player_page(window, cx);
        // 別集留下的不算
        let jump = (self.media.jump.take()).and_then(|(v, ms)| (v == a.video_id).then_some(ms));
        let hold = self.media.still.take().is_some_and(|v| v == a.video_id);
        self.media.seq += 1;
        let seq = self.media.seq;
        let _tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(33))
                .await;
            if this.update(cx, |r, cx| r.media_tick(cx)).is_err() {
                break;
            }
        });
        let vid = a.video_id.clone();
        let now = Instant::now();
        self.media.player = Some(Player {
            seq,
            asset: a,
            cues: Vec::new(),
            loading: true,
            words: Vec::new(),
            said: 0,
            lesson: None,
            figs: Vec::new(),
            study: false,
            zh: Vec::new(),
            zh_all: false,
            zh_one: None,
            asked: Vec::new(),
            asked_on: BTreeMap::new(),
            asked_open: None,
            saved: Default::default(),
            saved_open: false,
            asked_old: HashSet::new(),
            asked_far: HashMap::new(),
            // 每句的高度一開始就量好：只量畫過的，捲軸會越捲越短、拉不到最下面
            lines: ListState::new(0, ListAlignment::Top, px(400.)).measure_all(),
            study_scroll: ScrollHandle::new(),
            at_line: None,
            placed: None,
            rough: false,
            status: Some(OPENING.into()),
            jump,
            notice: None,
            armed: false,
            pos_ms: 0,
            at: now,
            playing: false,
            dur_ms: None,
            rate: 1.,
            lp: Loop::Off,
            shadow: Shadow::default(),
            cur: None,
            saver: Saver::new(now_ms(), 0.),
            retried: None,
            hold,
            painted: now,
            scrub: None,
            mode: Mode::Normal,
            dict_easy: false,
            cloze_level: ClozeLevel::default(),
            dict: Dictation::default(),
            cloze: Cloze::default(),
            _tick,
        });
        cx.notify();
        let (a, v) = (api.clone(), vid.clone());
        cx.spawn(async move |this, cx| {
            // 重點詞和中譯拿不到都什麼都不說（同網頁）
            let (lesson, zh) = cx
                .background_executor()
                .spawn(async move { (a.lesson_page(&v), a.media_zh(&v)) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let Some(p) = r.media.player.as_mut().filter(|p| p.seq == seq) else {
                    return;
                };
                p.lesson = lesson.ok();
                p.figs = p.lesson.as_ref().map_or_else(Vec::new, |l| {
                    l.vocab
                        .iter()
                        .map(|t| {
                            let svg = t.illustration.as_ref()?.svg.clone()?;
                            Some(Arc::new(Image::from_bytes(
                                ImageFormat::Svg,
                                svg.into_bytes(),
                            )))
                        })
                        .collect()
                });
                p.words = split_words(&p.cues, p.lesson.as_ref());
                p.zh = zh.unwrap_or_default();
                r.stickers(seq, cx);
                cx.notify();
            });
        })
        .detach();
        self.episode_load(cx);
    }

    /// 單字的 AI 貼圖一張一張拿，拿到就放上去；拿不到的那張不畫，換集就停
    fn stickers(&self, seq: u64, cx: &mut Context<Self>) {
        let (Some(api), Some(p)) = (self.api.clone(), self.media.player.as_ref()) else {
            return;
        };
        let urls: Vec<(usize, String)> = (p.lesson.iter())
            .flat_map(|l| l.vocab.iter().enumerate())
            .filter_map(|(i, t)| {
                let f = t.illustration.as_ref().filter(|f| f.svg.is_none())?;
                Some((i, f.image.clone()?))
            })
            .collect();
        cx.spawn(async move |this, cx| {
            for (i, url) in urls {
                let a = api.clone();
                let got = cx
                    .background_executor()
                    .spawn(async move { a.lesson_paint(&url).ok().and_then(crate::library::cover) })
                    .await;
                let same = this.update(cx, |r, cx| {
                    let p = r.media.player.as_mut().filter(|p| p.seq == seq);
                    let Some(f) = p.and_then(|p| p.figs.get_mut(i)) else {
                        return false;
                    };
                    *f = got;
                    cx.notify();
                    true
                });
                if !same.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// 這集問過 Natasha 的地方（#1211）：開一集、她回完一句都重拿；拿不到照舊用手上的（記號只是少幾個，不擋播放）
    pub(crate) fn media_asked(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(p) = self.media.player.as_ref() else {
            return;
        };
        let (seq, vid) = (p.seq, p.asset.video_id.clone());
        cx.spawn(async move |this, cx| {
            let got = (cx.background_executor())
                .spawn(async move { api.asked_media(&vid) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let (Some(p), Ok(m)) = (r.media.player.as_mut(), got) else {
                    return;
                };
                if p.seq == seq && p.asked != m {
                    p.set_asked(m);
                    r.figs_ready(With::Natasha, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 拿開著的這集的音檔網址、字幕、上次的位置，好了就播；再試一次也走這裡
    fn episode_load(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let n = self.wait("episode", cx);
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        (p.loading, p.status) = (true, Some(OPENING.into()));
        let (seq, vid, jump) = (p.seq, p.asset.video_id.clone(), p.jump);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let (one, pb) = cx
                .background_executor()
                .spawn(async move { (a.media_one(&vid), a.playback(&vid)) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if r.media.player.as_ref().is_none_or(|p| p.seq != seq) || !r.newest("episode", n) {
                    return;
                }
                if matches!(one, Err(ApiError::Unauthorized))
                    || matches!(pb, Err(ApiError::Unauthorized))
                {
                    r.expired();
                    cx.notify();
                    return;
                }
                // 問過的地方跟字幕一起拿；先到後到都會掛到字幕上（set_cues、set_asked 各自重掛）
                r.media_asked(cx);
                let p = r.media.player.as_mut().expect("剛看過");
                p.loading = false;
                match one {
                    Ok(Some(mut full)) => {
                        p.set_cues(full.cues.take().unwrap_or_default());
                        p.asset = full;
                    }
                    Ok(None) => {
                        p.status = Some("這集已經不在了".into());
                        cx.notify();
                        return;
                    }
                    Err(e) => {
                        p.status = Some(format!("打不開：{e}").into());
                        cx.notify();
                        return;
                    }
                }
                // 連結指定了從哪播；不然接上次的位置，拿不到就從頭播（不擋）
                let start = match jump {
                    Some(ms) => ms as f64 / 1000.,
                    None => pb.ok().map_or(0., |b| media::resume_at(&b, p.dur_s())),
                };
                p.saver = Saver::new(now_ms(), start);
                p.set((start * 1000.) as i64);
                r.play_current(&api, cx);
            });
        })
        .detach();
    }

    /// 叫播放器頁從現在的位置播這集（`asset` 要是 media_one 拿回來、網址還沒過期的）
    fn play_current(&mut self, api: &nook_core::api::Client, cx: &mut Context<Self>) {
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        let Some(url) = p.asset.audio_url.as_deref().and_then(|u| api.media_url(u)) else {
            p.status = Some("這集沒有能播的音檔".into());
            cx.notify();
            return;
        };
        // 播放器頁建不起來（[`Root::player_failed`]）
        if !self.media.opened {
            p.status = Some(web::NO_PAGE.into());
            cx.notify();
            return;
        }
        p.armed = true;
        p.status = Some("載入中…".into());
        let js = media::play_js(&url, p.pos_ms, p.rate, p.hold);
        self.sound_js(js);
        cx.notify();
    }

    /// 停掉現在這集（位置先存）
    pub(crate) fn stop_player(&mut self, cx: &mut Context<Self>) {
        let Some(mut p) = self.media.player.take() else {
            return;
        };
        if !p.armed {
            return;
        }
        let save = p.saver.flush(now_ms(), p.now() as f64 / 1000., p.dur_s());
        if let Some(s) = save {
            self.save_pos(p.asset.video_id.clone(), s, cx);
        }
        self.sound_js("window.nook && window.nook.stop()".into());
    }

    /// 給 Natasha 的 context：正在播的那集、位置、那一句
    pub(crate) fn media_at(&self) -> Option<(String, i64, Option<String>)> {
        let p = self.media.player.as_ref()?;
        let ms = p.now();
        let line = media::line_at(&p.cues, ms).map(str::to_owned);
        Some((p.asset.video_id.clone(), ms, line))
    }

    /// 開著的那集的標題（「在聊：…」用）；開著的不是 id 是 None
    pub(crate) fn media_title_of(&self, id: &str) -> Option<String> {
        let a = &self.media.player.as_ref()?.asset;
        (a.video_id == id).then(|| a.title.clone())
    }

    /// 給 Natasha 的 visible：開著聽力教材是單字和重點句，在看清單是篩選後的標題
    pub(crate) fn media_visible(&self) -> Vec<String> {
        match &self.media.player {
            Some(p) if p.study && has_study(p) => {
                p.lesson.as_ref().map(Lesson::seen).unwrap_or_default()
            }
            None if self.on_episodes() => (self.media.shown().into_iter())
                .take(VISIBLE_MAX)
                .map(|a| a.title.clone())
                .collect(),
            // 測驗、單字庫、統計（#1196）
            None => self.study_seen(),
            _ => Vec::new(),
        }
    }

    /// 登出、過期：停掉播放、清掉這個帳號的清單（不存位置）
    pub(crate) fn media_reset(&mut self) {
        if self.media.player.take().is_some_and(|p| p.armed) {
            self.sound_js("window.nook && window.nook.stop()".into());
        }
        let m = &mut self.media;
        m.list = None;
        m.played.clear();
        m.unsaved.clear();
        m.note = None;
        m.loading = false;
        m.source = None;
        m.category = None;
        m.find = None;
        m.query.clear();
        m.thumbs.clear();
        m.thumb_asked.clear();
        m.suggest.clear();
        m.suggest_err = None;
        self.study_reset();
    }

    /// 捲到的卡片要縮圖：一張一個背景工作；拿不到就照沒縮圖的樣子畫
    fn want_thumbs(&mut self, want: Vec<(String, String)>, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        for (vid, url) in want {
            if !self.media.thumb_asked.insert(vid.clone()) {
                continue;
            }
            let api = api.clone();
            cx.spawn(async move |this, cx| {
                let a = api.clone();
                let pic = cx
                    .background_executor()
                    .spawn(async move { a.media_thumb(&url).ok().and_then(crate::library::cover) })
                    .await;
                let Some(pic) = pic else { return };
                let _ = this.update(cx, |r, cx| {
                    if r.same_api(&api) {
                        r.media.thumbs.insert(vid, pic);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// 存位置；清單上的進度先照送出的改
    fn save_pos(&mut self, vid: String, s: SavePlayback, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        self.media.played.insert(
            vid.clone(),
            Playback {
                position_seconds: s.position_seconds,
                duration_seconds: s.duration_seconds,
                updated_at: Some(s.updated_at.clone()),
            },
        );
        cx.spawn(async move |this, cx| {
            let (a, v) = (api.clone(), vid.clone());
            let got = cx
                .background_executor()
                .spawn(async move { a.save_playback(&v, &s) })
                .await;
            let _ = this.update(cx, |r, cx| {
                // 登出時送的最後一次位置：回來時已經換帳號，不能拿舊金鑰的 401 登出新帳號
                if !r.same_api(&api) {
                    return;
                }
                let p = r.media.player.as_mut().filter(|p| p.asset.video_id == vid);
                match got {
                    Ok(b) => {
                        r.media.unsaved.remove(&vid);
                        r.media.played.insert(vid, b);
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => {
                        eprintln!("nook: 播放位置沒存到：{e}");
                        if let Some(p) = p {
                            p.notice = Some(format!("位置沒存到：{e}").into());
                        }
                        r.media.unsaved.insert(vid);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 播放器頁建不起來：寫原因，下次開一集再試
    pub(crate) fn player_failed(&mut self) {
        self.media.opened = false;
        self.media.pending.clear();
        self.clip_lost(web::NO_PAGE);
        if let Some(p) = self.media.player.as_mut() {
            p.armed = false;
            p.status = Some(web::NO_PAGE.into());
        }
    }

    /// 播放器頁的程序死了：重開那一頁，從剛剛的位置接著播；本來停著就載好停在那裡
    pub(crate) fn player_gone(&mut self, cx: &mut Context<Self>) {
        self.media.ready = false;
        if let Some(page) = self.media.sound.borrow().as_ref() {
            page.load(web::PLAYER);
        }
        self.send_volume(cx);
        self.clip_lost("播放器當掉了，再按一次");
        let Some(p) = self.media.player.as_mut().filter(|p| p.armed) else {
            return;
        };
        p.set(p.now());
        if p.retried.is_some() {
            // 剛重開過又死了：不要一直重來
            p.playing = false;
            p.status = Some("播放器當掉了，重新打開這一集再試".into());
            cx.notify();
            return;
        }
        self.on_player(PlayerMsg::Error(2), cx);
    }

    /// 播放器頁的回報
    pub(crate) fn on_player(&mut self, m: PlayerMsg, cx: &mut Context<Self>) {
        if m == PlayerMsg::Ready {
            self.media.ready = true;
            let js = std::mem::take(&mut self.media.pending);
            if !js.is_empty() {
                self.sound_js(js);
            }
            return;
        }
        if self.clip_on() {
            return self.clip_msg(m, cx);
        }
        let Some(p) = self.media.player.as_mut().filter(|p| p.armed) else {
            return;
        };
        match m {
            PlayerMsg::Ready | PlayerMsg::Esc => {}
            PlayerMsg::Time {
                ms,
                dur_ms,
                playing,
            } => {
                let was = p.playing;
                p.set(ms);
                p.playing = playing;
                if !playing {
                    p.dict.pausing = false;
                }
                p.dur_ms = dur_ms.or(p.dur_ms);
                if playing {
                    p.status = None;
                    p.retried = p.retried.filter(|at| at.elapsed() < RETRY_AGAIN);
                    p.hold = false;
                } else if p.hold && dur_ms.is_some() {
                    p.status = None;
                }
                let (now, pos, dur) = (now_ms(), ms as f64 / 1000., p.dur_s());
                let save = if was && !playing {
                    p.saver.flush(now, pos, dur)
                } else {
                    p.saver.tick(now, pos, dur, playing)
                };
                let vid = p.asset.video_id.clone();
                if let Some(s) = save {
                    self.save_pos(vid, s, cx);
                }
                if was != playing {
                    cx.notify();
                }
            }
            PlayerMsg::Ended => cx.notify(),
            PlayerMsg::Error(0) => {
                p.playing = false;
                p.status = Some("按播放鈕開始".into());
                cx.notify();
            }
            // 斷線、網址過期：重拿一次簽好的網址，從剛剛的位置接著播
            PlayerMsg::Error(code @ (2 | 4)) if p.retried.is_none() => {
                p.retried = Some(Instant::now());
                // 狀態是空的又沒在播＝使用者按了暫停；第一次還沒載好的（載入中）照播
                p.hold = p.hold || (!p.playing && p.status.is_none());
                p.playing = false;
                p.status = Some("重新載入中…".into());
                let (seq, vid) = (p.seq, p.asset.video_id.clone());
                let Some(api) = self.api.clone() else { return };
                eprintln!("nook: 播放器錯誤 {code}，重拿網址");
                cx.spawn(async move |this, cx| {
                    let a = api.clone();
                    let one = cx
                        .background_executor()
                        .spawn(async move { a.media_one(&vid) })
                        .await;
                    let _ = this.update(cx, |r, cx| {
                        let Some(p) = r.media.player.as_mut().filter(|p| p.seq == seq) else {
                            return;
                        };
                        match one {
                            Ok(Some(mut full)) => {
                                full.cues = None;
                                p.asset.audio_url = full.audio_url;
                                r.play_current(&api, cx);
                            }
                            Err(ApiError::Unauthorized) => r.expired(),
                            _ => p.status = Some("播不了：拿不到音檔".into()),
                        }
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            }
            PlayerMsg::Error(code) => {
                p.playing = false;
                p.status = Some(
                    match code {
                        1 => "播放中斷了",
                        2 => "播不了：網路有問題",
                        3 => "播不了：音檔壞了",
                        _ => "播不了：格式不支援或網址過期",
                    }
                    .into(),
                );
                cx.notify();
            }
        }
    }

    /// 每 1/30 秒：循環到尾巴跳回去；換句了就重畫、捲到那句，不然每 1/4 秒重畫一次時間
    fn media_tick(&mut self, cx: &mut Context<Self>) {
        let shadow = self.media.shadow;
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        if !p.playing {
            if self.section == Section::Media && p.follow_still() {
                cx.notify();
            }
            return;
        }
        let mut js = None;
        // 小卡的「重聽這句」：念完就停，不照循環跳回去
        if self.words.stop_at.is_some_and(|e| p.now() >= e) {
            self.words.stop_at = None;
            js = Some("window.nook && window.nook.toggle(false)".to_owned());
        } else if let Some(b) = p.lp.back(&p.cues, p.now()) {
            p.set(b);
            js = Some(seek_js(b));
        }
        let now = p.now();
        // 聽寫：念完這句就停（同網頁）
        if p.mode == Mode::Dictation
            && !p.dict.pausing
            && p.cues.get(p.dict.idx).is_some_and(|c| now >= c.end_ms())
        {
            p.dict.pausing = true;
            js = Some("window.nook && window.nook.toggle(false)".to_owned());
        }
        // 跟讀：念完一句就停（聽寫自己會停，不疊）
        if p.shadow.tick(&p.cues, p.lp, now) && shadow && p.mode != Mode::Dictation {
            js = Some("window.nook && window.nook.toggle(false)".to_owned());
        }
        let cur = media::cue_at(&p.cues, now);
        let said = cur
            .and_then(|i| p.words.get(i))
            .map_or(0, |w| media::said_count(w, now as f64));
        let changed = cur != p.cur || said != p.said;
        p.said = said;
        if changed {
            p.cur = cur;
            if let Some(i) = cur {
                p.follow(i);
            }
        }
        if self.section == Section::Media
            && (changed || p.painted.elapsed() >= Duration::from_millis(250))
        {
            p.painted = Instant::now();
            cx.notify();
        }
        if let Some(js) = js {
            self.sound_js(js);
        }
    }

    fn toggle_play(&mut self) {
        let Some(p) = self.media.player.as_ref().filter(|p| p.armed) else {
            return;
        };
        let js = format!("window.nook && window.nook.toggle({})", !p.playing);
        self.sound_js(js);
    }

    /// 正在播就暫停；單字的原句就停掉
    pub(crate) fn media_pause(&mut self) {
        if self.media.player.as_ref().is_some_and(|p| p.playing) {
            self.toggle_play();
        }
        if self.clip_on() {
            self.clip_stop();
        }
    }

    /// 接著播（單字小卡關掉）
    pub(crate) fn media_play(&mut self) {
        if self.media.player.as_ref().is_some_and(|p| p.armed) {
            self.sound_js("window.nook && window.nook.toggle(true)".into());
        }
    }

    /// 影音或單字的原句正在出聲
    pub(crate) fn media_loud(&self) -> bool {
        self.clip_on() || self.media.player.as_ref().is_some_and(|p| p.playing)
    }

    /// 在練聽寫、填空：做到第幾句、填了什麼只在畫面上（swap.rs）
    pub(crate) fn media_drill(&self) -> bool {
        (self.media.player.as_ref()).is_some_and(|p| p.mode != Mode::Normal)
    }

    /// 開著一集
    pub(crate) fn player_on(&self) -> bool {
        self.media.player.is_some()
    }

    /// 正在播（停在）第幾句
    pub(crate) fn media_cur(&self) -> Option<usize> {
        self.media.player.as_ref()?.cur
    }

    /// 第 `i` 句，能點字的時候才有：哪一集、那句、中譯。聽寫、填空（會洩答案）、聽力教材、廣告句沒有
    pub(crate) fn media_cue(&self, i: usize) -> Option<(String, Cue, Option<String>)> {
        let p = self.media.player.as_ref()?;
        let c = p.cues.get(i).filter(|c| cue_opens(p.mode, p.study, c))?;
        let zh = p.zh.get(i).map(|z| z.text.clone());
        Some((p.asset.video_id.clone(), c.clone(), zh))
    }

    /// 正在聽哪一集
    pub(crate) fn media_vid(&self) -> Option<String> {
        Some(self.media.player.as_ref()?.asset.video_id.clone())
    }

    /// 開著的那集的名字、聲音（存單字時一起記，沒收到後端回的之前先用）
    pub(crate) fn media_line_from(&self, id: &str) -> (Option<String>, Option<String>) {
        match self.media.player.as_ref().map(|p| &p.asset) {
            Some(a) if a.video_id == id => (Some(a.title.clone()), a.audio_url.clone()),
            _ => (None, None),
        }
    }

    fn seek_to(&mut self, ms: i64) {
        let Some(p) = self.media.player.as_mut().filter(|p| p.armed) else {
            return;
        };
        let ms = p.dur_ms.map_or(ms, |d| ms.min(d)).max(0);
        p.set(ms);
        p.shadow.seeked();
        p.cur = media::cue_at(&p.cues, ms);
        p.at_line = None;
        // 聽寫還沒對答案時跳到別句：換成那句（廣告句不換；同網頁 seeked）
        let d = &mut p.dict;
        if p.mode == Mode::Dictation && d.diff.is_none() && !d.shown {
            if let Some(i) = p.cur.filter(|&i| i != d.idx && !p.cues[i].is_ad) {
                d.idx = i;
                d.clear = true;
            }
        }
        self.sound_js(seek_js(ms));
    }

    /// 跳到 `ms` 並播放（點句子、聽寫重播、下一句）
    pub(crate) fn play_from(&mut self, ms: i64) {
        self.seek_to(ms);
        if let Some(p) = self.media.player.as_mut().filter(|p| p.armed) {
            p.dict.pausing = false;
            self.sound_js("window.nook && window.nook.toggle(true)".into());
        }
    }

    /// 切練習模式（同網頁：單句循環一併取消；進聽寫從第一句不是廣告的開始播）
    fn set_mode(&mut self, mode: Mode) {
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        if matches!(p.lp, Loop::Cue(_)) {
            p.lp = Loop::Off;
        }
        if p.mode == mode {
            return;
        }
        p.mode = mode;
        p.relist();
        match mode {
            Mode::Normal => {}
            Mode::Cloze => {
                p.cloze = Cloze::default();
                p.cloze.blanks = cloze_blanks(&p.cues, p.cloze_level);
            }
            Mode::Dictation => {
                let input = p.dict.input.take();
                p.dict = Dictation {
                    idx: media::first_playable(&p.cues),
                    input,
                    clear: true,
                    ..Dictation::default()
                };
                if let Some(ms) = p.cues.get(p.dict.idx).map(|c| c.start_ms) {
                    self.play_from(ms);
                }
            }
        }
    }

    /// 字幕那塊換成聽力教材／換回來（M 鍵）；這集沒整理進 wiki 就沒有
    fn toggle_study(&mut self) {
        if let Some(p) = self.media.player.as_mut() {
            p.study = !p.study && has_study(p);
        }
    }

    /// 中譯全開／全關（T 鍵）；列高變了要重量，捲到的位置留著
    fn toggle_zh_all(&mut self) {
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        p.zh_all = !p.zh_all;
        let (top, at) = (p.lines.logical_scroll_top(), p.at_line);
        p.relist();
        p.lines.scroll_to(top);
        p.at_line = at;
    }

    /// 字幕框裡那則沒跳成：`why` None 是 Natasha 的對話裡找不到，Some 是沒拿到對話的原因。那句重量高度
    pub(crate) fn media_asked_far(&mut self, id: i64, why: Option<String>) {
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        p.asked_far.insert(id, why);
        if let Some(i) = p.asked_open.filter(|&i| i < p.cues.len()) {
            p.lines.splice(i..i + 1, 1);
        }
    }

    /// 沒全開時看某一句的中譯，再點一次收起來
    fn toggle_zh_one(&mut self, i: usize) {
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        let old = p.zh_one.take();
        if old != Some(i) {
            p.zh_one = Some(i);
            p.lines.splice(i..i + 1, 1);
        }
        if let Some(o) = old.filter(|&o| o < p.cues.len()) {
            p.lines.splice(o..o + 1, 1);
        }
    }

    fn set_cloze_level(&mut self, level: ClozeLevel) {
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        p.cloze_level = level;
        p.cloze = Cloze::default();
        p.cloze.blanks = cloze_blanks(&p.cues, level);
        p.relist();
    }

    /// 聽寫送出：一個字一個字對（空的不送）
    fn dict_submit(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        let d = &mut p.dict;
        let Some((input, _)) = d.input.as_ref() else {
            return;
        };
        let text = input.read(cx).value().to_string();
        let Some(c) = p.cues.get(d.idx) else { return };
        if text.trim().is_empty() || d.diff.is_some() || d.shown {
            return;
        }
        let diff = media::diff_words(&text, &c.text);
        d.correct += diff.iter().filter(|w| w.1).count();
        d.total += diff.len();
        d.diff = Some(diff);
        cx.notify();
    }

    /// 聽寫下一句（跳過廣告）
    fn dict_next(&mut self) {
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        let Some(i) = media::next_playable(&p.cues, p.dict.idx) else {
            return;
        };
        let d = &mut p.dict;
        d.idx = i;
        d.diff = None;
        d.shown = false;
        d.clear = true;
        let ms = p.cues[i].start_ms;
        self.play_from(ms);
    }

    /// 標題列右邊：搜尋框、播客來源、整理名單、重新整理
    pub(crate) fn media_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let m = &mut self.media;
        let (q, _) = m.find.get_or_insert_with(|| {
            let q = cx.new(|cx| InputState::new(window, cx).placeholder("找片名或來源"));
            let sub = cx.subscribe(&q, |r, q, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    r.media.query = q.read(cx).value().to_string();
                    r.media.grid = None; // 結果從最上面看
                    cx.notify();
                }
            });
            (q, sub)
        });
        let some = m.list.as_ref().is_some_and(|l| !l.is_empty());
        let mut bar = Vec::new();
        if some {
            bar.push(crate::shelf::search_box(q));
        }
        bar.push(Self::podcasts_button(cx).into_any_element());
        bar.push(crate::wiki_queue::button(true, cx).into_any_element());
        bar.push(
            Button::new("media-refresh")
                .ghost()
                .small()
                .icon(IconName::RefreshCw)
                .tooltip("重新整理")
                .accessibility_label("重新整理")
                .on_click(cx.listener(|r, _, _, cx| r.load_media(cx)))
                .into_any_element(),
        );
        bar
    }

    pub(crate) fn podcasts_button(cx: &mut Context<Self>) -> Button {
        Button::new("media-podcasts")
            .ghost()
            .small()
            .icon(Lucide::Rss)
            .tooltip("播客來源")
            .accessibility_label("播客來源")
            .on_click(cx.listener(|r, _, _, cx| r.open_podcasts(cx)))
    }

    /// 畫之前要 window 才能做的：建聽寫的輸入框、清掉它（main.rs 的 render 叫）
    pub(crate) fn media_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.study_prepare(window, cx);
        self.card_check();
        self.words_pics(cx);
        self.grid_prepare();
        let Some(p) = self
            .media
            .player
            .as_mut()
            .filter(|p| p.mode == Mode::Dictation)
        else {
            return;
        };
        if p.dict.input.is_none() {
            let q = cx.new(|cx| InputState::new(window, cx).placeholder("輸入你聽到的句子…"));
            let sub = cx.subscribe_in(&q, window, |r, _, ev: &InputEvent, _, cx| {
                match ev {
                    InputEvent::PressEnter { .. } => r.dict_submit(cx),
                    // 「送出」空的時候不能按
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            });
            p.dict.input = Some((q, sub));
        }
        if std::mem::take(&mut p.dict.clear) {
            if let Some((q, _)) = &p.dict.input {
                q.update(cx, |s, cx| s.set_value("", window, cx));
            }
        }
    }

    /// 卡片格線有幾排：清單、篩選、欄數變了才重排，捲到哪留著
    fn grid_prepare(&mut self) {
        let m = &mut self.media;
        let n = 1 + m.shown().len().div_ceil(card_cols(m.width.get()));
        let g = m
            .grid
            .get_or_insert_with(|| ListState::new(n, ListAlignment::Top, gpui_kit::px(400.)));
        if g.item_count() != n {
            let top = g.logical_scroll_top();
            g.reset(n);
            g.scroll_to(top);
        }
    }

    fn set_rate(&mut self, rate: f32) {
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        let now = p.now();
        p.set(now);
        p.rate = rate;
        self.sound_js(format!("window.nook && window.nook.rate({rate})"));
    }

    /// P：跟讀開關（每句念完自動停，學 Language Reactor 的 auto-pause）
    fn toggle_shadow(&mut self) {
        self.media.shadow = !self.media.shadow;
        if let Some(p) = self.media.player.as_mut() {
            p.shadow.seeked();
        }
    }

    /// L：單句循環開關（循環正在念的那句）；A、B：A-B 循環；Esc：不循環
    fn set_loop(&mut self, key: &str) {
        let Some(p) = self.media.player.as_mut() else {
            return;
        };
        let now = p.now();
        p.lp = match key {
            "l" => match media::cue_at(&p.cues, now) {
                Some(i) if p.lp != Loop::Cue(i) => Loop::Cue(i),
                _ => Loop::Off,
            },
            "a" => Loop::A(now),
            "b" => p.lp.mark_b(now),
            _ => Loop::Off,
        };
    }

    /// 影音頁有開一集時的鍵：空白播放／暫停、←→ 上一句／下一句（沒逐字稿跳 5 秒）、R 重聽這句、1／2／3 倍速、L 單句循環、A／B 循環起訖、Esc 不循環、P 跟讀（每句停）、N／D／C 一般／聽寫／填空、T 中譯全開／全關、M 聽力教材、E 請 Natasha 講解這句。
    /// 輸入框有焦點（聽寫、填空、Natasha）時都不算，字照打（同網頁）
    pub(crate) fn media_key(&mut self, ev: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        if self.section != Section::Media
            || self.media.player.is_none()
            || ev.keystroke.modifiers.modified()
            || crate::ui::typing(window)
        {
            return;
        }
        let Some(p) = self.media.player.as_ref() else {
            return;
        };
        let now = p.now();
        // 有逐字稿時 ←→ 跳句、R 重聽這句（同網頁）；沒有就跳 5 秒
        let step = |fwd: bool| {
            media::cue_step(&p.cues, now, fwd).unwrap_or(now + if fwd { STEP_MS } else { -STEP_MS })
        };
        match ev.keystroke.key.as_str() {
            "space" => self.toggle_play(),
            "left" => self.seek_to(step(false)),
            "right" => self.seek_to(step(true)),
            "r" => {
                if let Some(ms) = media::cue_replay(&p.cues, now) {
                    let playing = p.playing;
                    self.seek_to(ms);
                    if !playing {
                        self.toggle_play();
                    }
                }
            }
            k @ ("1" | "2" | "3") => self.set_rate(RATES[usize::from(k.as_bytes()[0] - b'1')]),
            k @ ("l" | "a" | "b" | "escape") => self.set_loop(k),
            "n" => self.set_mode(Mode::Normal),
            "d" => self.set_mode(Mode::Dictation),
            "c" => self.set_mode(Mode::Cloze),
            "t" => self.toggle_zh_all(),
            "m" => self.toggle_study(),
            "p" => self.toggle_shadow(),
            // 沒逐字稿的她也不知道在講什麼，同那顆鈕
            "e" if !p.cues.is_empty() => self.natasha_explain_line(cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// 影音頁：沒開一集是清單，開了是播放器和逐字稿
    pub(crate) fn media_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        if self.api.is_none() {
            return self.shelf_view(t, cx);
        }
        match &self.media.player {
            Some(p) => self.player_view(p, t, cx),
            None => self.study_view(t, cx),
        }
    }

    pub(crate) fn episodes_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = &self.media;
        let Some(grid) = m.grid.clone() else {
            return self.media_skeleton();
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(width_probe(m.width.clone()))
            .child(
                list(
                    grid,
                    cx.processor(|r, i: usize, window, cx| {
                        let t = theme::tokens(window);
                        let d = div().px(px(BLEED));
                        match i.checked_sub(1) {
                            None => d.pt(px(4.)).child(r.episodes_top(t, cx)),
                            Some(row) => d.child(r.episode_row(row, t, cx)),
                        }
                        .into_any_element()
                    }),
                )
                .flex_1()
                .mx(px(-BLEED)),
            )
            .into_any_element()
    }

    /// 格線上面那幾塊：繼續播放、選集員、來源和分類；清單還沒有、拿不到也放這裡
    fn episodes_top(&mut self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        // 在找東西時只留結果：繼續播放、推薦、建議先收起來
        let finding = !self.media.query.trim().is_empty();
        let resume = media::last_played(
            self.media.list.as_deref().unwrap_or_default(),
            &self.media.played,
        )
        .filter(|_| !finding)
        .cloned();
        if let Some(a) = &resume {
            self.want_covers(std::slice::from_ref(a), cx);
        }
        // 清單裡已經沒有的那集開不了，不放
        let picks: Vec<(Asset, Item<Pick>)> = (self.media.picks.iter())
            .filter(|_| !finding)
            .filter_map(|p| {
                let mut l = self.media.list.iter().flatten();
                Some((
                    l.find(|a| a.video_id == p.data.video_id)?.clone(),
                    p.clone(),
                ))
            })
            .take(PICKS)
            .collect();
        let eps: Vec<Asset> = picks.iter().map(|(a, _)| a.clone()).collect();
        self.want_covers(&eps, cx);
        let m = &self.media;
        let all = m.list.as_deref().unwrap_or_default();
        let chip = |id: SharedString, label: String, on: bool| ui::chip(id, label, on, t);
        let row = || div().flex().flex_wrap().items_center().gap(px(4.));
        let left = || {
            div()
                .pl(px(8.))
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(format!("{} 集", m.shown().len()))
        };
        // 只有一個來源就沒得挑，整排不畫
        let sources = media::sources(all, &m.played);
        let source_row = (sources.len() > 1 || m.source.is_some()).then(|| {
            row()
                .child(
                    chip(
                        "src-all".into(),
                        format!("全部 {}", all.len()),
                        m.source.is_none(),
                    )
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.media.source = None;
                        r.media.category = None;
                        cx.notify();
                    })),
                )
                .children(sources.into_iter().map(|(key, label, n)| {
                    let on = m.source.as_deref() == Some(key.as_str());
                    chip(format!("src-{key}").into(), format!("{label} {n}"), on).on_click(
                        cx.listener(move |r, _, _, cx| {
                            r.media.source = Some(key.clone());
                            r.media.category = None;
                            cx.notify();
                        }),
                    )
                }))
                .children((finding && !m.shown().is_empty()).then(left))
        });
        let cats = media::categories(all, m.source.as_deref());
        let cat_row = (!cats.is_empty()).then(|| {
            row()
                .child(
                    chip("cat-all".into(), "全部分類".into(), m.category.is_none()).on_click(
                        cx.listener(|r, _, _, cx| {
                            r.media.category = None;
                            cx.notify();
                        }),
                    ),
                )
                .children(cats.into_iter().map(|c| {
                    let on = m.category.as_deref() == Some(c.as_str());
                    chip(format!("cat-{c}").into(), c.clone(), on).on_click(cx.listener(
                        move |r, _, _, cx| {
                            r.media.category = Some(c.clone());
                            cx.notify();
                        },
                    ))
                }))
                // 分類鈕上沒有數字，選了才說剩幾集（在找東西時寫在來源那排）
                .children(m.category.as_ref().filter(|_| !finding).map(|_| left()))
        });
        let retry = |cx: &mut Context<Self>| {
            Button::new("media-retry")
                .secondary()
                .small()
                .label("再試一次")
                .on_click(cx.listener(|r, _, _, cx| r.load_media(cx)))
        };
        let body = if m.list.is_none() {
            Some(match m.note.clone().filter(|_| !m.loading) {
                Some(n) => ui::empty(
                    Lucide::CloudOff,
                    "拿不到影音清單",
                    Some(n.trim_start_matches("拿不到清單：").to_owned().into()),
                    t,
                )
                .child(retry(cx))
                .into_any_element(),
                None => div()
                    .children(self.late("media", t, cx, Self::load_media))
                    .child(self.media_skeleton())
                    .into_any_element(),
            })
        } else if all.is_empty() {
            Some(
                ui::empty(
                    Lucide::Headphones,
                    "還沒有影音",
                    Some("按右上的播客圖示加來源，收集到的會放在這裡".into()),
                    t,
                )
                .into_any_element(),
            )
        } else if m.shown().is_empty() {
            Some(
                ui::empty(Lucide::ListFilter, "沒有符合的影音", None, t)
                    .child(
                        Button::new("media-clear")
                            .secondary()
                            .small()
                            .label("清除篩選")
                            .on_click(cx.listener(|r, _, window, cx| {
                                r.media.source = None;
                                r.media.category = None;
                                if let Some((q, _)) = &r.media.find {
                                    let q = q.clone();
                                    q.update(cx, |q, cx| q.set_value("", window, cx));
                                }
                                r.media.query.clear();
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let filters = (source_row.is_some() || cat_row.is_some()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(source_row)
                .children(cat_row)
        });
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(24.))
            .pb(px(16.))
            .children(
                m.note
                    .clone()
                    .filter(|_| m.list.is_some())
                    .map(|n| ui::alert(n, t)),
            )
            .children(self.old_line("media", t, cx, Self::load_media))
            .children(resume.map(|a| self.resume_card(a, t, cx)))
            .children(self.picks_view(picks, t, cx))
            .children((!finding).then(|| self.suggest_view(t, cx)).flatten())
            .children(filters)
            .children(body)
            .into_any_element()
    }

    /// 沒拿過的縮圖去拿；很多集共用的那種（節目標誌）不拿，用字封面
    fn want_covers(&mut self, eps: &[Asset], cx: &mut Context<Self>) {
        let m = &self.media;
        let mut want: Vec<(String, String)> = eps
            .iter()
            .filter(|a| !m.thumb_asked.contains(&a.video_id))
            .filter_map(|a| Some((a.video_id.clone(), a.thumbnail_url.clone()?)))
            .collect();
        if want.is_empty() {
            return;
        }
        let dups = media::dup_thumbs(m.list.as_deref().unwrap_or_default());
        want.retain(|(_, u)| !dups.contains(u.as_str()));
        self.want_thumbs(want, cx);
    }

    /// 格線的一排
    fn episode_row(&mut self, row: usize, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let width = self.media.width.get();
        let cols = card_cols(width);
        let eps: Vec<Asset> = self
            .media
            .shown()
            .into_iter()
            .skip(row * cols)
            .take(cols)
            .cloned()
            .collect();
        self.want_covers(&eps, cx);
        let w = card_w(width);
        div()
            .flex()
            .gap(px(CARD_GAP))
            .pb(px(ROW_GAP))
            .children(eps.iter().map(|a| self.episode_card(a, w, t, cx)))
            .into_any_element()
    }

    /// 選集員挑的、等站長按的那幾集；沒有就不畫（同網頁 VideoSuggestions）
    fn suggest_view(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = &self.media;
        if m.suggest.is_empty() {
            return None;
        }
        let rows = m.suggest.iter().map(|s| {
            let (id, busy) = (s.id, m.suggest_busy.contains(&s.id));
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(36.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pr(px(12.))
                        .truncate()
                        .text_size(tx(13.5))
                        .child(s.name.clone()),
                )
                .child(
                    Button::new(("suggest-no", id as u64))
                        .small()
                        .ghost()
                        .text_color(rgb(t.muted))
                        .label("不要")
                        .disabled(busy)
                        .on_click(
                            cx.listener(move |r, _, _, cx| r.answer_suggestion(id, false, cx)),
                        ),
                )
                .child(
                    Button::new(("suggest-start", id as u64))
                        .small()
                        .secondary()
                        .bg(rgb(t.card))
                        .label(if busy { "送出中…" } else { "開始" })
                        .tooltip("排給影音編纂，整理進 wiki")
                        .disabled(busy)
                        .on_click(
                            cx.listener(move |r, _, _, cx| r.answer_suggestion(id, true, cx)),
                        ),
                )
        });
        Some(
            div()
                .rounded(px(ui::CARD_R))
                .bg(rgb(t.panel))
                .flex()
                .flex_col()
                .gap(px(8.))
                .px(px(16.))
                .pt(px(14.))
                .pb(px(8.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_none()
                                .text_size(tx(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("選集員挑了 {} 集", m.suggest.len())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(tx(12.))
                                .text_color(rgb(t.muted))
                                .child("按「開始」才會整理進 wiki"),
                        ),
                )
                .children(m.suggest_err.clone().map(|e| ui::alert(e, t)))
                .child(
                    div()
                        .id("suggest-rows")
                        .max_h(px(180.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    /// 選集員推薦：小封面、標題、為什麼值得聽；整理成 wiki 的附那一頁
    fn picks_view(
        &self,
        picks: Vec<(Asset, Item<Pick>)>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if picks.is_empty() {
            return None;
        }
        let cols = if self.media.width.get() < 720. { 1 } else { 2 };
        let rows = picks.into_iter().map(|(a, p)| {
            let pic = self.media.thumbs.get(&a.video_id).cloned();
            let page = Some(p.data.page.as_str()).filter(|s| !s.is_empty());
            let chip = page.and_then(|page| {
                let id = format!("pick-wiki-{}", a.video_id);
                self.wiki_chip(id, Some("W ✓".into()), Some(page), true, None, t, cx)
            });
            let open = a.clone();
            ui::row(SharedString::from(format!("pick-{}", a.video_id)), t)
                .min_w_0()
                .flex()
                .gap(px(16.))
                .cursor_pointer()
                .on_click(
                    cx.listener(move |r, _, window, cx| r.open_episode(open.clone(), window, cx)),
                )
                .child(cover(&a, pic, (PICK_W, cover_h(PICK_W)), None, t))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(4.))
                        .child(
                            div()
                                .w_full()
                                .truncate()
                                .text_size(tx(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .child(a.title.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(tx(12.5))
                                .line_height(tx(19.))
                                .text_color(rgb(t.muted))
                                .line_clamp(2)
                                .text_ellipsis()
                                .child(p.data.reason),
                        )
                        .children(chip),
                )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(ui::heading("選集員推薦"))
                .child(
                    div()
                        .mx(px(-12.))
                        .grid()
                        .grid_cols(cols)
                        .children(rows.collect::<Vec<_>>()),
                )
                .into_any_element(),
        )
    }

    /// 卡片角落的 wiki 徽章；整理好的點了開 wiki 那一頁
    fn wiki_badge(&self, a: &Asset, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = format!("wiki-{}", a.video_id);
        let done = a.wiki_status.as_deref() == Some("done");
        let tip = media::wiki_routed(a);
        self.wiki_chip(id, media::wiki_badge(a), a.wiki_page(), done, tip, t, cx)
    }

    /// 徽章本身；書架的書也用這個。字從 nook-core 來（「W ✓」「W 33%」），符號換成圖示；
    /// `tip` 是滑上去看到的派給哪一科（「照名冊派給科技：…」）
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn wiki_chip(
        &self,
        id: String,
        text: Option<String>,
        page: Option<&str>,
        done: bool,
        tip: Option<String>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let page = page.map(str::to_owned);
        let text = text?;
        let state = text.strip_prefix("W ").unwrap_or(&text);
        let (icon, state) = match state {
            "✓" => (Some(Lucide::Check), None),
            "✗" => (Some(Lucide::CircleAlert), None),
            s => (None, Some(s.to_owned())),
        };
        Some(
            div()
                .id(SharedString::from(id))
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(20.))
                .px(px(7.))
                .rounded(px(6.))
                .bg(rgb(t.card))
                .text_size(tx(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(if done { t.accent } else { t.muted }))
                .child("Wiki")
                .children(icon.map(|i| Icon::new(i).size(px(11.))))
                .children(state)
                .when_some(tip, |d, tip| {
                    d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                })
                .when_some(page, |d, page| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(rgb(t.hover)))
                        .on_click(cx.listener(move |r, _, _, cx| {
                            cx.stop_propagation();
                            r.open_wiki(page.clone(), true, cx);
                            r.go(Section::Wiki, cx);
                        }))
                })
                .into_any_element(),
        )
    }

    /// 「來源 · 日期」；在排隊、整理中的是「來源 · Wiki：前面還有 3 件」
    fn episode_meta(a: &Asset) -> String {
        let mut meta = vec![a.source_label().to_owned()];
        // 排進 Wiki 的那幾集改寫做到哪：這行只有一行高，跟日期擠不下
        meta.extend(
            media::wiki_step(a).or_else(|| a.upload_date.as_deref().and_then(media::date_short)),
        );
        meta.join(" · ")
    }

    /// 這頁的主角「繼續播放」：那集的封面、標題、聽到哪、剩多久
    fn resume_card(&self, a: Asset, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let played = self.media.played.get(&a.video_id);
        let frac = media::fraction(&a, played);
        let left = played.and_then(|p| {
            let d = p.duration_seconds.or(a.duration.map(|d| d as f64))?;
            let s = (d - p.position_seconds).max(0.);
            Some(if s < 60. {
                "剩不到 1 分鐘".to_owned()
            } else {
                format!("剩 {:.0} 分鐘", s / 60.)
            })
        });
        let w = if self.media.width.get() < 640. {
            216.
        } else {
            232.
        };
        let h = cover_h(w);
        let open = a.clone();
        ui::card(t)
            .id("media-resume")
            .flex()
            .gap(px(20.))
            .p(px(12.))
            .cursor_pointer()
            .hover(|s| s.shadow(ui::card_hover(t)))
            .on_click(cx.listener(move |r, _, window, cx| r.open_episode(a.clone(), window, cx)))
            .child(cover(
                &open,
                self.media.thumbs.get(&open.video_id).cloned(),
                (w, h),
                None,
                t,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(h))
                    .py(px(4.))
                    .pr(px(8.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .text_size(tx(18.))
                            .line_height(tx(25.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(open.title.clone()),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .truncate()
                            .text_size(tx(12.))
                            .text_color(rgb(t.muted))
                            .child(Self::episode_meta(&open)),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(
                                Button::new("media-resume-play")
                                    .primary()
                                    .icon(IconName::Play)
                                    .label("繼續播放")
                                    .on_click(cx.listener(move |r, _, window, cx| {
                                        cx.stop_propagation();
                                        r.open_episode(open.clone(), window, cx)
                                    })),
                            )
                            .children(frac.map(|f| {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .max_w(px(280.))
                                    .h(px(3.))
                                    .rounded_full()
                                    .bg(rgb(t.line))
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(f))
                                            .rounded_full()
                                            .bg(rgb(t.accent)),
                                    )
                            }))
                            .children(left.map(|s| {
                                div()
                                    .flex_none()
                                    .text_size(tx(12.))
                                    .text_color(rgb(t.muted))
                                    .child(s)
                            })),
                    ),
            )
            .into_any_element()
    }

    /// 一集：封面（左上 wiki、右下長度、下緣聽到哪）、標題兩行、「來源 · 日期」。
    /// 不畫外框，封面就是卡片；每張一樣高
    fn episode_card(&self, a: &Asset, w: f32, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let frac = media::fraction(a, self.media.played.get(&a.video_id));
        // 「整理」「開原網頁」滑到卡片上才出（同網頁）；送出中一直看得到
        let ingest = a.can_ingest().then(|| {
            let vid = a.video_id.clone();
            let busy = self.media.ingesting.contains(&vid);
            let b = Button::new(SharedString::from(format!("ingest-{vid}")))
                .xsmall()
                .secondary()
                .icon(Lucide::NotebookPen)
                .label(if busy { "排進去中…" } else { "整理" })
                .tooltip("整理進 wiki")
                .loading(busy)
                .on_click(cx.listener(move |r, _, _, cx| {
                    cx.stop_propagation();
                    r.ingest_episode(vid.clone(), cx);
                }));
            div().absolute().top(px(8.)).right(px(8.)).child(if busy {
                b
            } else {
                ui::reveal(b, "episode")
            })
        });
        let web = a.webpage().map(|u| {
            let u = u.to_owned();
            ui::reveal(
                Button::new(SharedString::from(format!("web-{}", a.video_id)))
                    .xsmall()
                    .ghost()
                    .icon(IconName::ExternalLink)
                    .tooltip("開原網頁")
                    .accessibility_label("開原網頁")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.open_url(&u);
                    })),
                "episode",
            )
        });
        let open = a.clone();
        div()
            .id(SharedString::from(format!("ep-{}", a.video_id)))
            .group("episode")
            .w(px(w))
            .flex_none()
            .flex()
            .flex_col()
            .cursor_pointer()
            .on_click(cx.listener(move |r, _, window, cx| r.open_episode(open.clone(), window, cx)))
            .child(
                cover(
                    a,
                    self.media.thumbs.get(&a.video_id).cloned(),
                    (w, cover_h(w)),
                    frac,
                    t,
                )
                .group_hover("episode", |s| s.shadow(ui::card_hover(t)))
                .children(
                    self.wiki_badge(a, t, cx)
                        .map(|b| div().absolute().top(px(8.)).left(px(8.)).child(b)),
                )
                .children(ingest)
                .children(a.duration.map(|d| {
                    div()
                        .absolute()
                        .right(px(8.))
                        .bottom(px(8.))
                        .px(px(5.))
                        .rounded(px(4.))
                        .bg(rgba(0x000000a6))
                        .text_color(rgb(0xffffff))
                        .text_size(tx(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(media::clock(d * 1000))
                })),
            )
            .child(
                div()
                    .mt(px(10.))
                    .max_h(tx(TITLE_LH * 2.))
                    .text_size(tx(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .line_height(tx(TITLE_LH))
                    .line_clamp(2)
                    .text_ellipsis()
                    .pr(px(6.))
                    .child(a.title.clone()),
            )
            // 來源緊跟著標題；只有一行標題時，空的那行留在卡片最下面
            .child(
                div()
                    .mt(px(4.))
                    .h(tx(20.))
                    .flex()
                    .items_center()
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(Self::episode_meta(a)),
                    )
                    .children(web),
            )
            .into_any_element()
    }

    /// 清單還沒拿到：跟真的卡片一樣的位置，先墊灰底
    fn media_skeleton(&self) -> AnyElement {
        let width = self.media.width.get();
        let (cols, w) = (card_cols(width), card_w(width));
        let bar = |k: f32| ui::bone().h(px(12.)).w(relative(k));
        div()
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .children((0..2).map(|_| {
                div().flex().gap(px(CARD_GAP)).children((0..cols).map(|_| {
                    div()
                        .w(px(w))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(ui::bone().h(px(cover_h(w))).rounded(px(COVER_R)))
                        .child(bar(0.85))
                        .child(bar(0.4))
                }))
            }))
            .into_any_element()
    }

    fn player_view(&self, p: &Player, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let now = p.scrub.unwrap_or_else(|| p.now());
        let dur = p.dur_ms.or(p.asset.duration.map(|d| d * 1000));
        let time = |ms: i64| {
            div()
                .flex_none()
                .min_w(px(36.))
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child(media::clock(ms))
        };
        let loop_text = match p.lp {
            Loop::Off => None,
            Loop::Cue(_) => Some("單句循環中（L 或 Esc 取消）".to_owned()),
            Loop::A(a) => Some(format!("A {}，按 B 定終點", media::clock(a))),
            Loop::Ab(a, b) => Some(format!(
                "A-B 循環 {}–{}（Esc 取消）",
                media::clock(a),
                media::clock(b)
            )),
        };
        let slow = (p.status.as_ref().is_some_and(|s| s == OPENING))
            .then(|| self.late("episode", t, cx, Self::episode_load))
            .flatten();
        let rates = RATES.iter().map(|&x| {
            ui::tab(
                SharedString::from(format!("rate-{x}")),
                format!("{x}×"),
                p.rate == x,
                t,
            )
            .on_click(cx.listener(move |r, _, _, cx| {
                r.set_rate(x);
                cx.notify();
            }))
        });
        let key_btn = |id: &'static str,
                       label: &'static str,
                       tip: &'static str,
                       on: bool,
                       key: &'static str,
                       cx: &mut Context<Self>| {
            ui::tab(id, label, on, t)
                .tooltip(tip)
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.set_loop(key);
                    cx.notify();
                }))
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                Button::new("media-back")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeft)
                    .tooltip("回清單")
                    .accessibility_label("回清單")
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.stop_player(cx);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(tx(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(p.asset.title.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px(12.))
                            .text_size(tx(12.))
                            .text_color(rgb(t.muted))
                            .child(Self::episode_meta(&p.asset))
                            // 不跟片名搶位子：窄的時候片名會被擠成「…」
                            .children(slow.or_else(|| {
                                (p.status.clone()).map(|s| div().text_color(rgb(t.accent)).child(s))
                            })),
                    ),
            )
            // 這集自己的 Wiki 頁（下面「聽力教材」只有單字、重點句）
            .children(p.lesson.as_ref().and_then(|l| l.path.clone()).map(|page| {
                Button::new("media-wiki")
                    .ghost()
                    .small()
                    .icon(Lucide::BookOpenText)
                    .label("Wiki")
                    .tooltip("開這集的 Wiki 頁")
                    .on_click(cx.listener(move |r, _, _, cx| {
                        r.open_wiki(page.clone(), true, cx);
                        r.go(Section::Wiki, cx);
                    }))
            }))
            .children(p.asset.webpage().map(|u| {
                let u = u.to_owned();
                Button::new("media-web")
                    .ghost()
                    .small()
                    .icon(IconName::ExternalLink)
                    .tooltip("開原網頁")
                    .accessibility_label("開原網頁")
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&u)))
            }))
            .child(
                Button::new("media-full")
                    .ghost()
                    .small()
                    .icon(if self.media.full {
                        IconName::Minimize
                    } else {
                        IconName::Maximize
                    })
                    .accessibility_label(if self.media.full {
                        "離開全螢幕"
                    } else {
                        "全螢幕"
                    })
                    .tooltip(if self.media.full {
                        "離開全螢幕"
                    } else {
                        "全螢幕"
                    })
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.media.full = !r.media.full;
                        cx.notify();
                    })),
            );
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .child(
                Button::new("media-back5")
                    .ghost()
                    .small()
                    .icon(IconName::Undo2)
                    .tooltip("倒退 5 秒")
                    .accessibility_label("倒退 5 秒")
                    .on_click(cx.listener(|r, _, _, cx| {
                        let now = r.media.player.as_ref().map_or(0, Player::now);
                        r.seek_to(now - STEP_MS);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("media-play")
                    .primary()
                    .rounded(ButtonRounded::Size(px(17.)))
                    .size(px(34.))
                    .icon(if p.playing {
                        IconName::Pause
                    } else {
                        IconName::Play
                    })
                    .accessibility_label(if p.playing { "暫停" } else { "播放" })
                    .tooltip(if p.playing {
                        "暫停（空白鍵）"
                    } else {
                        "播放（空白鍵）"
                    })
                    .on_click(cx.listener(|r, _, _, cx| {
                        r.toggle_play();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("media-fwd5")
                    .ghost()
                    .small()
                    .icon(IconName::Redo2)
                    .tooltip("快轉 5 秒")
                    .accessibility_label("快轉 5 秒")
                    .on_click(cx.listener(|r, _, _, cx| {
                        let now = r.media.player.as_ref().map_or(0, Player::now);
                        r.seek_to(now + STEP_MS);
                        cx.notify();
                    })),
            )
            .child(div().w(px(8.)))
            .child(ui::well(t).children(rates))
            .child(div().w(px(4.)))
            .child(
                ui::well(t)
                    .child(
                        key_btn(
                            "loop-cue",
                            "單句",
                            "單句循環（L）",
                            matches!(p.lp, Loop::Cue(_)),
                            "l",
                            cx,
                        )
                        .icon(Lucide::Repeat1),
                    )
                    .child(key_btn(
                        "loop-a",
                        "A",
                        "循環起點（A）",
                        matches!(p.lp, Loop::A(_) | Loop::Ab(..)),
                        "a",
                        cx,
                    ))
                    .child(key_btn(
                        "loop-b",
                        "B",
                        "循環終點（B）",
                        matches!(p.lp, Loop::Ab(..)),
                        "b",
                        cx,
                    )),
            )
            .child(div().w(px(4.)))
            .child(
                ui::well(t).child(
                    ui::tab("shadow", "跟讀", self.media.shadow, t)
                        .icon(Lucide::Mic)
                        .tooltip("跟讀：每句念完自動停，跟著念完按空白接著播（P）")
                        .on_click(cx.listener(|r, _, _, cx| {
                            r.toggle_shadow();
                            cx.notify();
                        })),
                ),
            )
            // 沒逐字稿的她也不知道在講什麼，不出
            .when(!p.cues.is_empty(), |d| {
                d.child(
                    Button::new("media-explain")
                        .ghost()
                        .small()
                        .icon(Lucide::MessageCircle)
                        .label("講解這句")
                        .child(ui::key("E", t))
                        .tooltip("先暫停，請 Natasha 講正在播的這句（E）")
                        .on_click(cx.listener(|r, _, _, cx| r.natasha_explain_line(cx))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(8.))
                    .truncate()
                    .text_size(tx(12.))
                    .text_color(rgb(t.accent))
                    .children(loop_text),
            )
            .children(self.media.volume.as_ref().map(|(s, _)| {
                let muted = self.media.muted;
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Button::new("media-mute")
                            .ghost()
                            .small()
                            .icon(if muted {
                                Lucide::VolumeX
                            } else {
                                Lucide::Volume2
                            })
                            .tooltip(if muted { "打開聲音" } else { "靜音" })
                            .accessibility_label(if muted { "打開聲音" } else { "靜音" })
                            .on_click(cx.listener(|r, _, _, cx| {
                                r.media.muted = !r.media.muted;
                                r.send_volume(cx);
                                cx.notify();
                            })),
                    )
                    .child(Slider::new(s).accessibility_label("音量").w(px(56.)))
            }));
        let bar = self.seek_bar(p, now, dur, t, cx);
        let practice = self.practice_bar(p, t, cx);
        let terms = (p.mode == Mode::Normal && !p.cues.is_empty() && !p.study)
            .then(|| self.saved_line(p, term_line(p, t), cx))
            .flatten();
        let lines = if p.study {
            self.lesson_panel(p, t, cx)
        } else if p.cues.is_empty() {
            let d = div().flex().flex_col().gap(px(10.));
            if p.loading {
                d.children([0.9, 0.7, 0.8, 0.6, 0.75].map(|w| {
                    div()
                        .h(px(16.))
                        .w(relative(w))
                        .rounded(px(4.))
                        .bg(rgb(t.hover))
                }))
                .into_any_element()
            } else if p.asset.has_subtitle {
                ui::empty(Lucide::CloudOff, "這集有逐字稿，但這次沒拿到", None, t)
                    .child(
                        Button::new("cues-retry")
                            .secondary()
                            .small()
                            .label("再試一次")
                            .on_click(cx.listener(|r, _, _, cx| r.reload_cues(cx))),
                    )
                    .into_any_element()
            } else {
                ui::empty(
                    Lucide::Captions,
                    "這集沒有逐字稿",
                    Some("一樣可以聽，倍速和區段循環都能用".into()),
                    t,
                )
                .into_any_element()
            }
        } else if p.mode == Mode::Dictation {
            self.dictation_view(p, t, cx)
        } else {
            // 問答裡的圖要知道多寬；清單在畫的時候不能再問它
            let w = theme::unpx(p.lines.viewport_bounds().size.width);
            let lay = self.words.lay.clone();
            let lines = ui::with_scrollbar(
                "media-lines-bar",
                &p.lines,
                list(
                    p.lines.clone(),
                    cx.processor(move |r, i: usize, window, cx| r.cue_row(i, w, window, cx)),
                )
                .size_full(),
            )
            .capture_any_mouse_down(
                cx.listener(|r, e, _, _| r.ask_pick_down(askpick::From::Talk, e)),
            );
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                // 每句的字畫在哪從頭記：捲走的不留
                .child(canvas(|_, _, _| {}, move |_, _, _, _| lay.borrow_mut().clear()).size_0())
                .child(lines)
                .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(header)
            .children(p.notice.clone().map(|s| ui::alert(s, t)))
            .child(
                ui::card(t)
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(time(now))
                            .child(div().flex_1().min_w_0().child(bar))
                            .children(dur.map(|d| time(d).text_right())),
                    )
                    .child(controls),
            )
            .child(practice)
            .children(terms)
            .child(lines)
            .child(
                div()
                    .flex_none()
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child("空白 播放／暫停 · ←→ 上一句／下一句 · R 重聽這句 · L 單句循環 · A／B 區段循環 · P 跟讀（每句停） · 1 2 3 倍速 · N／D／C 一般／聽寫／填空 · T 中譯 · M 聽力教材 · E 講解這句 · W 或點正在播的字看意思、存單字，右鍵直接存 · 拖過去選字，⌘C／Ctrl+C 複製"),
            )
            .into_any_element()
    }

    /// 練習模式和難度（同網頁：一般／聽寫／填空，聽寫分簡單困難、填空分簡單中等困難）
    fn practice_bar(&self, p: &Player, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let chip = |id: &'static str, label: &'static str, on: bool| ui::chip(id, label, on, t);
        let modes = [
            ("mode-normal", "一般", Mode::Normal),
            ("mode-dict", "聽寫", Mode::Dictation),
            ("mode-cloze", "填空", Mode::Cloze),
        ]
        .map(|(id, label, m)| {
            ui::tab(id, label, p.mode == m, t).on_click(cx.listener(move |r, _, _, cx| {
                r.set_mode(m);
                cx.notify();
            }))
        });
        let levels: Vec<Button> = match p.mode {
            // 有中譯才出（同網頁：不是每集都有）
            Mode::Normal if p.zh.is_empty() => Vec::new(),
            Mode::Normal => vec![chip("zh-all", "中譯", p.zh_all)
                .tooltip("每句下面顯示中譯（T）")
                .on_click(cx.listener(|r, _, _, cx| {
                    r.toggle_zh_all();
                    cx.notify();
                }))],
            Mode::Dictation => [("dict-easy", "簡單", true), ("dict-hard", "困難", false)]
                .into_iter()
                .map(|(id, label, easy)| {
                    chip(id, label, p.dict_easy == easy).on_click(cx.listener(
                        move |r, _, _, cx| {
                            if let Some(p) = r.media.player.as_mut() {
                                p.dict_easy = easy;
                            }
                            cx.notify();
                        },
                    ))
                })
                .collect(),
            Mode::Cloze => [
                ("cloze-easy", "簡單", ClozeLevel::Easy),
                ("cloze-medium", "中等", ClozeLevel::Medium),
                ("cloze-hard", "困難", ClozeLevel::Hard),
            ]
            .into_iter()
            .map(|(id, label, l)| {
                chip(id, label, p.cloze_level == l).on_click(cx.listener(move |r, _, _, cx| {
                    r.set_cloze_level(l);
                    cx.notify();
                }))
            })
            .collect(),
        };
        // 跟練習模式分開、放最右邊：只換下面那塊，不改模式
        let study = has_study(p).then(|| {
            chip("media-study", "聽力教材", p.study)
                .icon(Lucide::BookOpenText)
                .tooltip("字幕換成這集的聽力教材（M）")
                .on_click(cx.listener(|r, _, _, cx| {
                    r.toggle_study();
                    cx.notify();
                }))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .child(ui::well(t).children(modes))
            .when(!levels.is_empty(), |d| d.child(div().w(px(12.))))
            .children(levels)
            .child(div().flex_1())
            .children(study)
            .into_any_element()
    }

    /// 這集的聽力教材（wiki 聽力頁的內容放在影音頁裡，不另開 wiki 頁），順序照聽力頁：
    /// 摘要 → 詞彙（例句、單字圖）→ 重點句（notes）→ 語法重點 → 討論引子；句子有秒數的點了跳過去播
    fn lesson_panel(&self, p: &Player, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let Some(l) = p.lesson.as_ref() else {
            return div().into_any_element();
        };
        let head = |s: &'static str| {
            div()
                .mt(px(8.))
                .text_size(tx(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(s)
        };
        // 每段字都可以拖選、複製；沒給順序的話，複製出來的先後是亂的
        let n = Cell::new(0usize);
        let text = |x: String| {
            n.set(n.get() + 1);
            div().cursor_text().child(
                SelectableText::new(("lesson-text", n.get()), x).document_order(n.get() as u64),
            )
        };
        let para = |x: String| text(x).text_size(tx(14.5)).line_height(tx(22.));
        let muted = |x: String| {
            text(x)
                .text_size(tx(13.))
                .line_height(tx(20.))
                .text_color(rgb(t.muted))
        };
        // 播放時 media_tick 每 250ms 重畫一次，正在念的那句上淡底色
        let now = p.now();
        let sentence = |id: (&'static str, usize), s: &Sentence, cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(8.))
                .py(px(4.))
                .rounded(px(6.))
                .when(s.playing(now), |d| d.bg(ui::tint(t.accent, 0x26)))
                .child(para(s.en.clone()))
                .children(s.zh.clone().filter(|z| !z.is_empty()).map(muted))
                .children(s.notes.iter().map(|n| muted(format!("・{n}"))))
                .when_some(s.start_ms(), |d, ms| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(rgb(t.hover)))
                        .on_click(cx.listener(move |r, _, window, cx| {
                            if picked(window, cx) {
                                return;
                            }
                            r.play_from(ms);
                            cx.notify();
                        }))
                })
        };
        let summary = l.summary.as_deref().unwrap_or("").trim();
        let vocab: Vec<AnyElement> =
            l.vocab
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let fig = p.figs.get(i).cloned().flatten();
                    let ill = v.illustration.as_ref();
                    let caption = ill.and_then(|x| x.cap()).map(str::to_owned);
                    let sticker = ill.is_some_and(|x| x.svg.is_none() && x.image.is_some());
                    let link = v.sound();
                    let err = (self.wiki.say_err.as_ref())
                        .filter(|(l, _)| link.as_ref() == Some(l))
                        .map(|(_, e)| muted(e.to_string()));
                    let body = div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    text(v.word.clone())
                                        .text_size(tx(16.))
                                        .font_weight(FontWeight::SEMIBOLD),
                                )
                                .child(muted(v.pos.clone()))
                                .child(text(v.zh.clone()).text_size(tx(14.)))
                                .children(link.map(|link| {
                                    Button::new(("lesson-say", i))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Play)
                                        .tooltip("聽發音")
                                        .accessibility_label("聽發音")
                                        .on_click(cx.listener(move |r, _, _, cx| {
                                            r.wiki_play(link.clone(), cx)
                                        }))
                                }))
                                .child(self.lesson_add(i, p, v, cx))
                                .children(err),
                        )
                        .children(
                            v.example
                                .as_ref()
                                .map(|e| sentence(("lesson-ex", i), e, cx)),
                        );
                    let card = ui::card(t).flex().gap(px(14.)).p(px(14.));
                    if sticker {
                        // 貼圖是方的、去背：放字的右邊，墊淺色底（深色主題也看得清楚）；還沒拿到、拿不到就不占位子
                        return card
                            .child(body)
                            .children(fig.map(|f| {
                                let pic = img(ImageSource::Image(f))
                                    .size(px(140.))
                                    .rounded(px(8.))
                                    .bg(rgb(STICKER_BG))
                                    .object_fit(ObjectFit::Contain);
                                (div().flex_none().flex().flex_col().gap(px(4.)))
                                    .child(pic)
                                    .children(caption.map(muted))
                            }))
                            .into_any_element();
                    }
                    let body = body
                        .children(fig.map(|f| {
                            // 自帶背景、不換主題色；寬最多 480
                            img(ImageSource::Image(f))
                                .w(px(480.))
                                .max_w_full()
                                .h(px(300.))
                                .rounded(px(8.))
                                .object_fit(ObjectFit::Contain)
                        }))
                        .children(caption.map(muted));
                    card.child(body).into_any_element()
                })
                .collect();
        let keys: Vec<AnyElement> = l
            .key_sentences
            .iter()
            .enumerate()
            .map(|(i, s)| sentence(("lesson-key", i), s, cx).into_any_element())
            .collect();
        let grammar = l.grammar.iter().enumerate().map(|(i, g)| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(8.))
                .child(
                    text(g.title.clone())
                        .text_size(tx(14.5))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                // 不載圖、不開連結：只看字
                .child(
                    TextView::markdown(("lesson-grammar", i), bold(&g.body))
                        .selectable(true)
                        .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None))),
                )
        });
        let ask = l.discussion_ask.clone().filter(|a| !a.trim().is_empty());
        let talk = ask.iter().chain(&l.discussion).enumerate().map(|(i, q)| {
            para(format!("・{q}"))
                .px(px(8.))
                .when(i == 0 && ask.is_some(), |d| {
                    d.font_weight(FontWeight::SEMIBOLD)
                })
        });
        let empty = summary.is_empty()
            && vocab.is_empty()
            && keys.is_empty()
            && l.grammar.is_empty()
            && l.discussion.is_empty()
            && ask.is_none();
        let body = div()
            .id("media-lesson")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&p.study_scroll)
            .flex()
            .flex_col()
            .gap(px(8.))
            .pb(px(16.))
            .capture_any_mouse_down(
                cx.listener(|r, e, _, _| r.ask_pick_down(askpick::From::Talk, e)),
            )
            .when(!summary.is_empty(), |d| {
                d.child(head("摘要"))
                    .children(summary.lines().map(|x| para(x.to_owned())))
            })
            .when(!vocab.is_empty(), |d| d.child(head("詞彙")).children(vocab))
            .when(!keys.is_empty(), |d| d.child(head("重點句")).children(keys))
            .when(!l.grammar.is_empty(), |d| {
                d.child(head("語法重點")).children(grammar)
            })
            .when(ask.is_some() || !l.discussion.is_empty(), |d| {
                d.child(head("討論引子")).children(talk)
            })
            .when(empty, |d| {
                d.child(ui::empty(
                    Lucide::BookOpenText,
                    "這集的聽力頁還沒有內容",
                    None,
                    t,
                ))
            });
        ui::with_scrollbar("media-lesson-bar", &p.study_scroll, body).into_any_element()
    }

    /// 教材的詞加進單字庫；加過的寫「已在單字庫」
    fn lesson_add(&self, i: usize, p: &Player, v: &Term, cx: &mut Context<Self>) -> Button {
        let b = Button::new(("lesson-add", i)).ghost().xsmall();
        if self.words_view().has(&v.word).is_some() {
            return (b.icon(IconName::Check).disabled(true))
                .tooltip("已在單字庫")
                .accessibility_label("已在單字庫");
        }
        let d = (p.asset.video_id.clone(), v.clone());
        (b.icon(IconName::Plus).tooltip("加進單字庫"))
            .accessibility_label("加進單字庫")
            .on_click(cx.listener(move |r, _, _, cx| {
                r.words_put(nook_core::words::Draft::lesson(&d.0, &d.1), cx);
            }))
    }

    /// 聽寫（同網頁 DictationMode）：第幾句、正確率、提示或對完的答案、輸入框、四個按鈕
    fn dictation_view(&self, p: &Player, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let d = &p.dict;
        let Some(c) = p.cues.get(d.idx) else {
            return div().into_any_element();
        };
        let done = d.diff.is_some() || d.shown;
        let empty = d
            .input
            .as_ref()
            .is_none_or(|(q, _)| q.read(cx).value().trim().is_empty());
        let box_ = div()
            .px(px(16.))
            .py(px(14.))
            .rounded(px(8.))
            .bg(rgb(t.panel))
            .text_size(tx(17.))
            .line_height(tx(26.));
        let prompt = match (&d.diff, d.shown) {
            (Some(diff), _) => box_
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .font_weight(FontWeight::SEMIBOLD)
                .children(diff.iter().map(|(w, ok)| {
                    div()
                        .text_color(rgb(if *ok { t.ok } else { WRONG }))
                        .child(w.clone())
                })),
            (None, true) => box_.child(c.text.clone()),
            (None, false) if p.dict_easy => box_
                .text_color(rgb(t.muted))
                .font_family(cx.theme().mono_font_family.clone())
                .child(media::hint(&c.text)),
            (None, false) => box_
                .text_color(rgb(t.muted))
                .child("聽完這句，把聽到的打在下面"),
        };
        let last = media::next_playable(&p.cues, d.idx).is_none();
        ui::card(t)
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(20.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(format!("第 {} 句，共 {} 句", d.idx + 1, p.cues.len()))
                    .children(
                        (d.total > 0).then(|| {
                            format!("答對 {}%", (d.correct * 100 + d.total / 2) / d.total)
                        }),
                    ),
            )
            .child(prompt)
            .children(d.input.as_ref().map(|(q, _)| Input::new(q).disabled(done)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        Button::new("dict-replay")
                            .small()
                            .secondary()
                            .icon(IconName::RotateCw)
                            .label("重聽這句")
                            .on_click(cx.listener(|r, _, _, cx| {
                                let ms = r
                                    .media
                                    .player
                                    .as_ref()
                                    .and_then(|p| p.cues.get(p.dict.idx))
                                    .map(|c| c.start_ms);
                                if let Some(ms) = ms {
                                    r.play_from(ms);
                                }
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("dict-show")
                            .small()
                            .ghost()
                            .label("看答案")
                            .disabled(done)
                            .on_click(cx.listener(|r, _, _, cx| {
                                if let Some(p) = r.media.player.as_mut() {
                                    p.dict.shown = true;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("dict-submit")
                            .small()
                            .when(!done, |b| b.primary())
                            .when(done, |b| b.ghost())
                            .label("對答案")
                            .disabled(done || empty)
                            .on_click(cx.listener(|r, _, _, cx| r.dict_submit(cx))),
                    )
                    .child(
                        Button::new("dict-next")
                            .small()
                            .when(done, |b| b.primary())
                            .when(!done, |b| b.ghost())
                            .label("下一句")
                            .disabled(last)
                            .on_click(cx.listener(|r, _, _, cx| {
                                r.dict_next();
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    /// 進度條：點一下跳過去，按住拖放開才跳（拖的時候時間跟著變，聲音不亂跳）
    fn seek_bar(
        &self,
        p: &Player,
        now: i64,
        dur: Option<i64>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let frac = dur
            .filter(|d| *d > 0)
            .map_or(0., |d| (now as f32 / d as f32).clamp(0., 1.));
        let bounds = self.media.bar.clone();
        let at = move |x: Pixels| -> Option<i64> {
            let b = bounds.get();
            let w = f32::from(b.size.width);
            let d = dur.filter(|d| *d > 0)?;
            (w > 0.).then(|| (((f32::from(x - b.origin.x)) / w).clamp(0., 1.) * d as f32) as i64)
        };
        let dragging = p.scrub.is_some();
        let entity = cx.entity().downgrade();
        let bounds = self.media.bar.clone();
        div()
            .id("media-bar")
            .h(px(16.))
            .w_full()
            .flex()
            .items_center()
            .when(dur.is_some_and(|d| d > 0), |d| d.cursor_pointer())
            .on_mouse_down(MouseButton::Left, {
                let at = at.clone();
                cx.listener(move |r, ev: &MouseDownEvent, _, cx| {
                    if let (Some(ms), Some(p)) = (at(ev.position.x), r.media.player.as_mut()) {
                        p.scrub = Some(ms);
                        cx.notify();
                    }
                })
            })
            // 觸控板輕點：按下和放開在同一次重畫之前，下面整個視窗的那支還沒裝上
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|r, _: &MouseUpEvent, _, cx| {
                    if let Some(ms) = r.media.player.as_mut().and_then(|p| p.scrub.take()) {
                        r.seek_to(ms);
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .relative()
                    .h(px(4.))
                    .w_full()
                    .rounded(px(2.))
                    .bg(rgb(t.line))
                    .child(
                        div()
                            .h_full()
                            .rounded(px(2.))
                            .w(relative(frac))
                            .bg(rgb(t.accent)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(-4.))
                            .left(relative(frac))
                            .ml(px(-6.))
                            .size(px(12.))
                            .rounded_full()
                            .bg(rgb(t.accent))
                            .border_2()
                            .border_color(rgb(t.bg)),
                    )
                    .child(
                        canvas(
                            move |_, _, _| {},
                            move |b, _, window, _| {
                                bounds.set(b);
                                if !dragging {
                                    return;
                                }
                                // 拖出進度條外也要跟著：整個視窗聽移動和放開
                                let e = entity.clone();
                                let at = at.clone();
                                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                    if phase != DispatchPhase::Bubble
                                        || ev.pressed_button != Some(MouseButton::Left)
                                    {
                                        return;
                                    }
                                    let _ = e.update(cx, |r, cx| {
                                        if let (Some(ms), Some(p)) =
                                            (at(ev.position.x), r.media.player.as_mut())
                                        {
                                            p.scrub = Some(ms);
                                            cx.notify();
                                        }
                                    });
                                });
                                let e = entity.clone();
                                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                    if phase != DispatchPhase::Bubble {
                                        return;
                                    }
                                    let _ = e.update(cx, |r, cx| {
                                        if let Some(ms) =
                                            r.media.player.as_mut().and_then(|p| p.scrub.take())
                                        {
                                            r.seek_to(ms);
                                            cx.notify();
                                        }
                                    });
                                });
                            },
                        )
                        .absolute()
                        .size_full(),
                    ),
            )
            .into_any_element()
    }

    fn cue_row(
        &mut self,
        i: usize,
        w: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme::tokens(window);
        if self
            .media
            .player
            .as_ref()
            .is_some_and(|p| p.mode == Mode::Cloze)
        {
            return self.cloze_row(i, t, window, cx);
        }
        let Some(p) = self.media.player.as_ref() else {
            return div().into_any_element();
        };
        let Some(c) = p.cues.get(i) else {
            return div().into_any_element();
        };
        let on = p.cur == Some(i);
        let past = p.cur.is_some_and(|cur| i < cur);
        let start = c.start_ms;
        // 正在念的那句：念到的字變色；每句的重點詞都上淡底色，同一個詞的幾個字底色連起來（同網頁 CueText）
        let words = p.words.get(i).map_or(&[][..], Vec::as_slice);
        let n = if on {
            media::said_count(words, p.now() as f64)
        } else {
            0
        };
        let hl: Vec<_> = words
            .iter()
            .enumerate()
            .filter(|(k, w)| *k < n || w.term.is_some())
            .map(|(k, w)| {
                let next = words
                    .get(k + 1)
                    .filter(|x| w.term.is_some() && x.term == w.term);
                (
                    w.range.start..next.map_or(w.range.end, |x| x.range.start),
                    HighlightStyle {
                        color: (k < n).then(|| rgb(t.accent).into()),
                        background_color: w.term.map(|_| {
                            // 沒念到的淡一點，正在念的那句才搶眼
                            let a = if on { TERM_BG } else { TERM_BG / 2 };
                            rgba((t.accent << 8) | a).into()
                        }),
                        ..Default::default()
                    },
                )
            })
            .collect();
        // 存進單字庫的字畫底線；小卡指著的那幾個字加底色
        let opens = cue_opens(p.mode, p.study, c);
        let known = self.words_view();
        let mark = match opens {
            true => words::card::marks(&known.words, &c.text, self.card_range(i), t.accent),
            false => Vec::new(),
        };
        let hl: Vec<_> = gpui_kit::combine_highlights(hl, mark).collect();
        let en = SelectableText::new("en", c.text.clone())
            .highlights(hl)
            .document_order(i as u64 * 2);
        let (lay, at) = (self.words.lay.clone(), en.layout());
        // 中譯：全開時每句下面一行；沒全開時點旁邊的「中」只看這句（網頁是滑過去看，gpui 的 tooltip 不好做）
        let zh =
            p.zh.get(i)
                .map(|z| z.text.clone())
                .filter(|z| !z.is_empty());
        let show_zh = zh.is_some() && (p.zh_all || p.zh_one == Some(i));
        let zh_btn = (zh.is_some() && !p.zh_all).then(|| {
            let one = p.zh_one == Some(i);
            let b = Button::new(("zh-one", i))
                .ghost()
                .xsmall()
                .label("中")
                .tooltip("看這句的中譯")
                .accessibility_label("看這句的中譯")
                .selected(one)
                .on_click(cx.listener(move |r, _, _, cx| {
                    r.toggle_zh_one(i);
                    cx.notify();
                }));
            div()
                .flex_none()
                // 點「中」不算點這句（不跳過去）
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .h(tx(CUE_LH))
                .flex()
                .items_center()
                // 每句都擺一顆太吵：滑到那句才出，打開的、正在念的那句一直在
                .child(if one || on { b } else { ui::reveal(b, "cue") })
        });
        // 問過 Natasha 的句子（#1211）：旁邊一個記號寫問過幾次，點了在這句下面看當時的問答
        let asked_n = p.asked_on.get(&i).map_or(0, Vec::len);
        let asked_open = p.asked_open == Some(i);
        let asked_btn = (asked_n > 0).then(|| {
            let tip = if asked_open {
                "收起問過的"
            } else {
                "看問過 Natasha 的回答"
            };
            div()
                .flex_none()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .h(tx(CUE_LH))
                .flex()
                .items_center()
                .child(
                    Button::new(("asked", i))
                        .ghost()
                        .xsmall()
                        .icon(Lucide::MessageCircle)
                        .label(asked_n.to_string())
                        .tooltip(tip)
                        .accessibility_label(format!("這句問過 Natasha {asked_n} 次，{tip}"))
                        .selected(asked_open)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            if let Some(p) = r.media.player.as_mut() {
                                p.toggle_asked(i);
                            }
                            cx.notify();
                        })),
                )
        });
        let asked_box = asked_open.then(|| self.asked_box(i, w, t, window, cx));
        cue_line(("cue", i), on, past, start, t)
            .group("cue")
            // 廣告句留著但淡掉、斜體、標「廣告」（同網頁：藏起來時間會跳一段說不出為什麼）
            .when(c.is_ad, |d| d.opacity(0.4).italic())
            .on_click(cx.listener(move |r, ev: &ClickEvent, window, cx| {
                if picked(window, cx) || r.card_click(i, ev, window, cx) {
                    return;
                }
                if let Some(p) = r.media.player.as_mut() {
                    if matches!(p.lp, Loop::Cue(_)) {
                        p.lp = Loop::Cue(i);
                    }
                }
                r.seek_to(start);
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(c.is_ad, |d| {
                        d.flex().items_start().gap(px(6.)).child(ad_tag(t))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .relative()
                                    .cursor_text()
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |r, e: &MouseDownEvent, _, cx| {
                                            r.card_right(i, e.position, cx)
                                        }),
                                    )
                                    .child(en)
                                    // 畫過了才記：還沒畫的問不到位置
                                    .child(
                                        canvas(
                                            |_, _, _| {},
                                            move |_, _, _, _| {
                                                lay.borrow_mut().insert(i, at);
                                            },
                                        )
                                        .absolute()
                                        .size_0(),
                                    ),
                            )
                            .when_some(zh.filter(|_| show_zh), |d, z| {
                                d.child(
                                    div()
                                        .mt(px(2.))
                                        .text_size(tx(13.5))
                                        .line_height(tx(20.))
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(rgb(t.muted))
                                        .cursor_text()
                                        .child(
                                            SelectableText::new("zh", z)
                                                .document_order(i as u64 * 2 + 1),
                                        ),
                                )
                            })
                            .children(asked_box),
                    ),
            )
            .children(zh_btn)
            .children(asked_btn)
            .into_any_element()
    }

    /// 展開的那句問過的問答：照時間排，最新的一則打開，舊的收成一行（點了打開）。
    /// 點框裡不算點這句（不跳過去），字選得起來
    fn asked_box(
        &self,
        i: usize,
        w: f32,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(p) = self.media.player.as_ref() else {
            return div().into_any_element();
        };
        let list = p.asked_on.get(&i).map_or(&[][..], Vec::as_slice);
        let line = p.cues.get(i).map_or("", |c| c.text.as_str());
        let last = list.len().saturating_sub(1);
        let rows = list.iter().enumerate().filter_map(|(k, &m)| {
            let m = p.asked.get(m)?;
            let open = k == last || p.asked_old.contains(&m.id);
            let id = m.id;
            let head = div()
                .id(("asked-head", id as u64))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(tx(12.5))
                .line_height(tx(18.))
                .text_color(rgb(t.muted))
                .when(k != last, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.text_color(rgb(t.fg)))
                        .on_click(cx.listener(move |r, _, _, cx| {
                            if let Some(p) = r.media.player.as_mut() {
                                if !p.asked_old.remove(&id) {
                                    p.asked_old.insert(id);
                                }
                                p.lines.splice(i..i + 1, 1);
                            }
                            cx.notify();
                        }))
                        .child(
                            Icon::new(if open {
                                Lucide::ChevronDown
                            } else {
                                Lucide::ChevronRight
                            })
                            .size(px(12.)),
                        )
                })
                .child(asked::head(m, line))
                .when(!open, |d| {
                    let said: String = m.said.trim().chars().take(30).collect();
                    d.child(div().min_w_0().truncate().child(format!("你：{said}")))
                });
            let body =
                open.then(|| {
                    let answer = m.answer.clone().filter(|a| !a.trim().is_empty());
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_color(rgb(t.fg))
                                .font_weight(FontWeight::MEDIUM)
                                .child(SelectableText::new(
                                    ("asked-said", id as u64),
                                    format!("你：{}", m.said.trim()),
                                )),
                        )
                        .child(match answer {
                            Some(a) => {
                                let key = ("asked-answer", id as usize);
                                let md = said_view(key, &a, None, t.accent, false, window, cx);
                                let (body, vid) = (md.clone(), p.asset.video_id.clone());
                                // 點她說的英文字：出單字小卡
                                div()
                                    .capture_any_mouse_down(cx.listener(move |r, e, _, cx| {
                                        r.tap_md(&body, Said::natasha(Some(&vid)), e, cx)
                                    }))
                                    .child(TextView::new(&md).selectable(true).image_source(|_| {
                                        ImageSource::Custom(Arc::new(|_, _| None))
                                    }))
                                    .into_any_element()
                            }
                            None if m.reply.is_none() => div()
                                .text_color(rgb(t.muted))
                                .child("她還沒回這句")
                                .into_any_element(),
                            None => div()
                                .text_color(rgb(t.muted))
                                .child("她有回，這版後端還沒給回答的內容；打開 Natasha 的對話看")
                                .into_any_element(),
                        })
                        .children(m.reply.and_then(|id| {
                            // 後端沒給圖時，她的對話拿回來過就用那則的
                            let own = m.figure.as_ref().map(|f| (-id, f));
                            let (id, f) = own.or_else(|| self.natasha_fig(id))?;
                            self.natasha.figs.view(id, f, w, None, t, cx)
                        }))
                        // 回答說「像剛剛講的」時要看前文：跳到對話裡那一刻
                        .child(if let Some(None) = p.asked_far.get(&id) {
                            div()
                                .text_size(tx(12.5))
                                .text_color(rgb(t.muted))
                                .child("Natasha 的對話裡找不到這則")
                                .into_any_element()
                        } else {
                            div()
                                .id(("asked-goto", id as u64))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_size(tx(12.5))
                                .text_color(rgb(t.muted))
                                .cursor_pointer()
                                .hover(|s| s.text_color(rgb(t.fg)))
                                .child(Icon::new(Lucide::MessageCircle).size(px(12.)))
                                .child("到對話裡看前後")
                                .on_click(cx.listener(move |r, _, _, cx| {
                                    if let Some(p) = r.media.player.as_mut() {
                                        p.asked_far.remove(&id);
                                    }
                                    if !r.natasha_goto(id, cx) {
                                        r.media_asked_far(id, None);
                                    }
                                    cx.notify();
                                }))
                                .into_any_element()
                        })
                        .children(p.asked_far.get(&id).cloned().flatten().map(|why| {
                            div()
                                .text_size(tx(12.5))
                                .text_color(rgb(t.muted))
                                .child(format!("沒拿到那段對話（{why}），再按一次"))
                        }))
                });
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(head)
                    .children(body),
            )
        });
        div()
            .id(("asked-box", i))
            .mt(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.panel))
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_size(tx(14.))
            .line_height(tx(21.))
            .font_weight(FontWeight::NORMAL)
            .cursor_default()
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(rows)
            .into_any_element()
    }
}

impl Root {
    /// 填空的一格輸入框：捲到才建；改字就把對錯清掉，Enter 對答案（同網頁 ClozeMode）
    fn blank_input(
        &mut self,
        key: (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<InputState>> {
        let p = self.media.player.as_mut()?;
        if let Some((q, _)) = p.cloze.inputs.get(&key) {
            return Some(q.clone());
        }
        let q = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe_in(&q, window, move |r, q, ev: &InputEvent, _, cx| {
            let Some(p) = r.media.player.as_mut() else {
                return;
            };
            match ev {
                InputEvent::Change => {
                    p.cloze.state.insert(key, Blank::default());
                }
                InputEvent::PressEnter { .. } => {
                    let word = p
                        .cues
                        .get(key.0)
                        .and_then(|c| c.text.split_whitespace().nth(key.1))
                        .unwrap_or("");
                    let ok = media::cloze_ok(&q.read(cx).value(), word);
                    p.cloze.state.entry(key).or_default().correct = Some(ok);
                }
                _ => return,
            }
            cx.notify();
        });
        p.cloze.inputs.insert(key, (q.clone(), sub));
        Some(q)
    }

    /// 填空模式的一句：廣告句不畫；挖掉的字是輸入框＋「?」，答對綠字、看答案橘字底線
    fn cloze_row(
        &mut self,
        i: usize,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(p) = self.media.player.as_ref() else {
            return div().into_any_element();
        };
        let Some(c) = p.cues.get(i).filter(|c| !c.is_ad) else {
            return div().into_any_element();
        };
        let on = p.cur == Some(i);
        let past = p.cur.is_some_and(|cur| i < cur);
        let start = c.start_ms;
        let text = c.text.clone();
        let blanks = p.cloze.blanks.get(i).cloned().unwrap_or_default();
        let states: Vec<Blank> = blanks
            .iter()
            .map(|&w| p.cloze.state.get(&(i, w)).copied().unwrap_or_default())
            .collect();
        let mut words: Vec<AnyElement> = Vec::new();
        for (w, word) in text.split_whitespace().enumerate() {
            let Some(k) = blanks.iter().position(|&b| b == w) else {
                words.push(div().child(word.to_owned()).into_any_element());
                continue;
            };
            let st = states[k];
            if st.revealed {
                words.push(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.warn))
                        .underline()
                        .child(word.to_owned())
                        .into_any_element(),
                );
                continue;
            }
            if st.correct == Some(true) {
                words.push(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.ok))
                        .child(word.to_owned())
                        .into_any_element(),
                );
                continue;
            }
            let Some(q) = self.blank_input((i, w), window, cx) else {
                continue;
            };
            words.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    // 點框和 ? 不算點這句（不跳過去）
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .w(px(96.))
                            .border_b_2()
                            .border_color(rgb(if st.correct == Some(false) {
                                WRONG
                            } else {
                                look::mix(t.line, t.muted, 0.4)
                            }))
                            .child(Input::new(&q).xsmall().appearance(false)),
                    )
                    .child(
                        Button::new(SharedString::from(format!("reveal-{i}-{w}")))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Eye)
                            .tooltip("看答案")
                            .accessibility_label("看答案")
                            .on_click(cx.listener(move |r, _, _, cx| {
                                if let Some(p) = r.media.player.as_mut() {
                                    p.cloze.state.insert(
                                        (i, w),
                                        Blank {
                                            correct: Some(false),
                                            revealed: true,
                                        },
                                    );
                                }
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        // 網頁是反白；這裡的輸入框字色跟主題走、不跟著反，用跟一般模式一樣的淡強調底
        cue_line(("cloze", i), on, past, start, t)
            .on_click(cx.listener(move |r, _, _, cx| {
                r.play_from(start);
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(5.))
                    .gap_y(px(2.))
                    .children(words),
            )
            .into_any_element()
    }

    /// 清單給 ⌘K 比對；還沒拿到是空的
    pub(crate) fn media_assets(&self) -> &[Asset] {
        self.media.list.as_deref().unwrap_or_default()
    }

    /// ⌘K 打開時：清單還沒拿、也沒在拿才拿
    pub(crate) fn media_want(&mut self, cx: &mut Context<Self>) {
        if self.media.list.is_none() && !self.media.loading {
            self.load_media(cx);
        }
    }

    pub(crate) fn media_unloaded(&self) -> bool {
        self.media.list.is_none()
    }

    /// 影音頁開著一集（標題列由播放器畫）
    pub(crate) fn media_playing(&self) -> bool {
        self.media.player.is_some()
    }

    /// 播放器全螢幕中：側欄、Natasha 欄收起來，內容區留邊變小
    pub(crate) fn media_full(&self) -> bool {
        self.section == Section::Media && self.media.full && self.media.player.is_some()
    }

    /// 從 Natasha 的連結開一集、從 `ms` 播；正開著那集就只跳過去
    pub(crate) fn open_media_at(
        &mut self,
        vid: String,
        ms: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (self.media.player.as_ref()).is_some_and(|p| p.armed && p.asset.video_id == vid) {
            self.go(Section::Media, cx);
            if let Some(ms) = ms {
                self.play_from(ms);
            }
            return cx.notify();
        }
        self.media.jump = ms.map(|ms| (vid.clone(), ms));
        self.open_media_id(vid, window, cx);
    }

    /// 開 App 接回上次那集：停在上次聽到的地方
    pub(crate) fn media_hold(&mut self, vid: String, window: &mut Window, cx: &mut Context<Self>) {
        self.media.still = Some(vid.clone());
        self.open_media_id(vid, window, cx);
    }

    /// 從 Wiki 開一集（「原音檔」）：清單裡沒有（還沒載、被篩掉）就單獨拿
    pub(crate) fn open_media_id(
        &mut self,
        vid: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go(Section::Media, cx);
        let have = self.media.list.iter().flatten();
        if let Some(a) = have.clone().find(|a| a.video_id == vid).cloned() {
            self.open_episode(a, window, cx);
            return;
        }
        let Some(api) = self.api.clone() else { return };
        cx.spawn_in(window, async move |this, cx| {
            let a = api.clone();
            let got = cx
                .background_executor()
                .spawn(async move { a.media_one(&vid) })
                .await;
            let _ = this.update_in(cx, |r, window, cx| {
                // 等的時候離開影音、登出了就不開
                if !r.same_api(&api) || r.section != Section::Media {
                    return;
                }
                match got {
                    Ok(Some(a)) => r.open_episode(a, window, cx),
                    Ok(None) => r.media.note = Some("找不到這一集，可能已經刪掉了".into()),
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => r.media.note = Some(media::act_error(&e).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(debug_assertions)]
impl Root {
    /// 測試用：debug build 用 NOOK_OPEN=media:<video_id> 開 App 就切到影音、清單載好後播那集
    pub(crate) fn debug_open_media(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(vid) = std::env::var("NOOK_OPEN")
            .ok()
            .and_then(|s| s.strip_prefix("media:").map(str::to_owned))
        else {
            return;
        };
        // media:<id>:d 直接進聽寫、media:<id>:c 進填空
        let (vid, mode) = match vid.split_once(':') {
            Some((v, "d")) => (v.to_owned(), Mode::Dictation),
            Some((v, _)) => (v.to_owned(), Mode::Cloze),
            None => (vid, Mode::Normal),
        };
        self.go(Section::Media, cx);
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..100 {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let done = this.update_in(cx, |r, window, cx| {
                    if let Some(p) = r.media.player.as_ref() {
                        if p.cues.is_empty() {
                            return None;
                        }
                        r.set_mode(mode);
                        cx.notify();
                        return Some(());
                    }
                    let a = r.media.list.as_ref()?.iter().find(|a| a.video_id == vid)?;
                    r.open_episode(a.clone(), window, cx);
                    (mode == Mode::Normal).then_some(())
                });
                if !matches!(done, Ok(None)) {
                    break;
                }
            }
        })
        .detach();
    }
}

/// 逐字稿一行多高
const CUE_LH: f32 = 26.;
/// 逐字稿一行上下各留多少
const CUE_PY: f32 = 6.;

/// 逐字稿的一句（一般、填空共用）：時間在左邊；正在念的墊一層淡主色、字最深，念過的退最淡
fn cue_line(
    id: impl Into<ElementId>,
    on: bool,
    past: bool,
    start: i64,
    t: &Tokens,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .w_full()
        .flex()
        .gap(px(12.))
        .px(px(12.))
        .py(px(CUE_PY))
        .rounded(px(8.))
        .cursor_pointer()
        .text_size(tx(17.))
        .line_height(tx(CUE_LH))
        .map(|d| {
            if on {
                d.bg(ui::tint(t.accent, 0x1f))
                    .font_weight(FontWeight::MEDIUM)
            } else if past {
                d.text_color(rgb(t.muted)).hover(|s| s.bg(rgb(t.hover)))
            } else {
                d.text_color(rgb(look::mix(t.fg, t.muted, 0.45)))
                    .hover(|s| s.bg(rgb(t.hover)))
            }
        })
        .child(
            div()
                .w(px(44.))
                .flex_none()
                .text_size(tx(12.))
                .font_weight(FontWeight::NORMAL)
                .text_color(rgb(if on { t.accent } else { t.muted }))
                .child(media::clock(start)),
        )
}

/// 重點詞底色的透明度（同網頁 bg-accent/25）
const TERM_BG: u32 = 0x40;

/// 這句能不能點字看意思
fn cue_opens(mode: Mode, study: bool, c: &Cue) -> bool {
    mode == Mode::Normal && !study && !c.is_ad
}

/// 剛拖選了一段字：放開滑鼠不算點那句（不跳過去播）
fn picked(window: &mut Window, cx: &mut gpui_kit::App) -> bool {
    !TextSelection::selected_text(window, cx).is_empty()
}

/// 這集有沒有聽力教材（整理進 wiki 才有）
fn has_study(p: &Player) -> bool {
    p.lesson.as_ref().is_some_and(|l| l.path.is_some())
}

/// 每句拆字；廣告句不標重點詞（同網頁 VideoWorkbench）
fn split_words(cues: &[Cue], lesson: Option<&Lesson>) -> Vec<Vec<Word>> {
    let terms = lesson.map_or(&[][..], |l| l.vocab.as_slice());
    cues.iter()
        .map(|c| media::split_cue(c, if c.is_ad { &[] } else { terms }))
        .collect()
}

impl Root {
    /// 重點詞那行右邊：這集有幾個存過的字，按了列出來，點一個就從下一次出現的那句播
    fn saved_line(
        &self,
        p: &Player,
        terms: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let v = self.words_view();
        let fresh = (p.saved.borrow().as_ref()).is_none_or(|(rev, _)| *rev != v.rev);
        if fresh {
            *p.saved.borrow_mut() = Some((v.rev, Rc::new(v.words.lines(&p.cues))));
        }
        let saved = p.saved.borrow().as_ref().map(|s| s.1.clone())?;
        if saved.is_empty() {
            return terms;
        }
        let open = p.saved_open;
        let btn = Button::new("media-saved")
            .ghost()
            .xsmall()
            .label(format!("存過的字 {}", saved.len()))
            .tooltip(if open {
                "收起來"
            } else {
                "看這集有哪些你存過的字"
            })
            .selected(open)
            .on_click(cx.listener(|r, _, _, cx| {
                if let Some(p) = r.media.player.as_mut() {
                    p.saved_open = !p.saved_open;
                }
                cx.notify();
            }));
        let row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().children(terms))
            .child(btn);
        let list = open.then(|| {
            let words = saved.iter().enumerate().filter_map(|(k, (id, at))| {
                let w = v.item(*id)?;
                let mean = match w.zh.as_str() {
                    "" => "從下一次出現的那句播".to_owned(),
                    zh => zh.to_owned(),
                };
                let label = match at.len() {
                    1 => w.word.clone(),
                    n => format!("{} ×{n}", w.word),
                };
                let at = at.clone();
                Some(
                    Button::new(("media-saved-word", k))
                        .secondary()
                        .xsmall()
                        .label(label)
                        .tooltip(mean)
                        .on_click(cx.listener(move |r, _, _, cx| {
                            let to = r.media.player.as_ref().and_then(|p| {
                                Some(
                                    p.cues
                                        .get(nook_core::words::text::next_line(&at, p.cur))?
                                        .start_ms,
                                )
                            });
                            if let Some(ms) = to {
                                r.play_from(ms);
                            }
                            cx.notify();
                        })),
                )
            });
            div()
                .id("media-saved-list")
                .max_h(px(96.))
                .overflow_y_scroll()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .children(words.collect::<Vec<_>>())
        });
        let d = div().flex_none().flex().flex_col().gap(px(8.));
        Some(d.child(row).children(list).into_any_element())
    }
}

/// 重點詞固定佔一行（放在字幕裡的話每念到一個詞整串會跳）：沒整理進 wiki、正在念的那句的詞、或這集有幾個
fn term_line(p: &Player, t: &Tokens) -> Option<AnyElement> {
    let lesson = p.lesson.as_ref()?;
    let line = div()
        .h(tx(20.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(16.))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(tx(12.))
        .text_color(rgb(t.muted));
    if lesson.path.is_none() {
        return Some(
            line.child("這集還沒整理進 wiki，所以沒有重點詞。")
                .into_any_element(),
        );
    }
    if lesson.vocab.is_empty() {
        return None;
    }
    let mut cur: Vec<usize> = Vec::new();
    for k in p
        .cur
        .and_then(|i| p.words.get(i))
        .into_iter()
        .flatten()
        .filter_map(|w| w.term)
    {
        if !cur.contains(&k) {
            cur.push(k);
        }
    }
    if cur.is_empty() {
        let n = lesson.vocab.len();
        return Some(
            line.child(format!("這集有 {n} 個重點詞，唸到時會標出來。"))
                .into_any_element(),
        );
    }
    Some(
        line.children(cur.into_iter().map(|k| {
            let term = &lesson.vocab[k];
            div()
                .flex()
                .gap(px(6.))
                .child(
                    div()
                        .px(px(4.))
                        .rounded(px(4.))
                        .bg(rgba((t.accent << 8) | TERM_BG))
                        .text_color(rgb(t.fg))
                        .child(term.word.clone()),
                )
                .child(format!("{} {}", term.pos, term.zh))
        }))
        .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::tests::{offline, root, what};

    #[test]
    fn 聽寫_填空_教材_廣告句不能點字看意思() {
        let c = Cue::from((0, 1000, "hello there".to_owned(), false));
        let ad = Cue::from((0, 1000, "our sponsor".to_owned(), true));
        assert!(cue_opens(Mode::Normal, false, &c));
        assert!(!cue_opens(Mode::Normal, false, &ad));
        assert!(!cue_opens(Mode::Normal, true, &c));
        for m in [Mode::Dictation, Mode::Cloze] {
            assert!(!cue_opens(m, false, &c), "會洩漏答案");
        }
    }

    /// 聽到哪沒送到後端：不自己重開；登出就清掉
    #[gpui_kit::test]
    fn an_unsaved_place_keeps_it_open(cx: &mut gpui_kit::TestAppContext) {
        let (r, cx) = root(cx);
        offline(&r, cx);
        let at = SavePlayback {
            position_seconds: 60.,
            duration_seconds: None,
            updated_at: "2026-12-28T00:00:00Z".into(),
            listened_seconds: 0,
        };
        r.update(cx, |r, cx| r.save_pos("a".into(), at, cx));
        cx.run_until_parked();
        assert_eq!(what(&r, cx), Some("聽到哪沒存到"));
        r.update(cx, |r, _| r.media_reset());
        assert_eq!(what(&r, cx), None);
    }
}
