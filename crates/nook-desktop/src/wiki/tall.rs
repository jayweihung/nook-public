//! 內文只排畫面附近的。書摘一頁可以到 2.5 MB、一百多萬字，每次重畫（打一個字、捲一下）都整頁排會卡住。
//! 一段切成幾 KB 的小塊；離畫面遠的只留一塊一樣高的空白，高度是上次量的，沒量過的照字數估。
//! 捲到附近才第一次量到的，跟估的差多少，捲動位置同一次重畫就補多少，畫面上的字不會跳。
//! 有選字的、剛點過的塊一直畫著：TextView 不在畫面上，選的字就沒了（複製、給 Natasha 都會少），
//! 鍵盤也沒有地方收（PageDown、End 都沒反應）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::base::{input::SelectAll, ElementExt as _};
use gpui_kit::component::text::{
    RangeHighlight, TableData, TextView, TextViewState, TextViewStyle,
};
use gpui_kit::{
    div, point, prelude::*, rgb, size, AnyElement, App, AvailableSpace, Entity, EntityId, Hsla,
    ImageSource, Pixels, ScrollHandle, SharedString, WeakEntity, Window,
};
use nook_core::find;
use nook_core::math::MATH_URL;
use nook_core::wiki;

use super::peek::Peeks;
use super::{page_style, Figs, Imgs, Maths, PARAGRAPH_GAP};
use crate::bigfig::BigFig;
use crate::theme::{px, tx, Tokens};
use crate::ui::tint;

/// 還沒畫過的圖先當這麼高
const CHART_H: f32 = 320.;

/// TextView 超過這麼多 byte 就在背景解析，解析好會把選的字清掉
const BIG: usize = 4 * 1024;
/// 全選時最多等大塊解析這麼久（整塊沒有字的，等不到）
const PARSE: Duration = Duration::from_secs(5);

/// 按 End 之後多久內還會跟著捲到底
const SETTLE: Duration = Duration::from_secs(1);

enum What {
    Md(SharedString),
    Chart(String, String),
}

struct Chunk {
    /// TextView 的狀態照這個認；同一頁重讀、字沒變的塊沿用
    id: usize,
    /// 第幾段
    part: usize,
    what: What,
    /// 下一塊是同一篇字切開的：補中間那段空白
    gap: Gap,
    /// 估高度用：字寬（一個中文字算 1）、行數
    ems: f32,
    lines: f32,
    /// 上次的高度；`real` 是照現在的寬和字級量的
    h: Option<Pixels>,
    real: bool,
    guess: Pixels,
    text: Option<WeakEntity<TextViewState>>,
    /// 畫出來的字（找字用）；找過一次就留著
    plain: Option<SharedString>,
    /// 大塊在背景解析，還沒好的先抓著（只有找字時）
    wait: Option<Entity<TextViewState>>,
    /// 標過第幾次的找字結果、標在哪個 TextView（捲遠了會換一個新的）
    marked: Option<(usize, EntityId)>,
}

/// 頁裡找字：打的字、每一處在第幾塊的哪裡、目前第幾處
#[derive(Default)]
struct Find {
    q: String,
    hits: Vec<(usize, Range<usize>)>,
    at: usize,
    /// 從哪裡往下找：打開時畫面最上面那塊，換過就是那一處
    from: (usize, usize),
    /// 結果或目前第幾處變了就加一，畫面上的塊照著重標
    rev: usize,
    /// 要重找：換了字、換了頁、還有大塊沒解析好
    dirty: bool,
    /// 捲到目前那一處
    go: bool,
    /// 同一頁重讀（這台電腦的資料夾有變）：重找重標就好，第幾處和畫面都不動
    keep: bool,
    /// 找不到就收掉（從搜尋結果點進來的，不是他自己按的）
    auto: bool,
}

impl Find {
    /// 找完一輪：停在哪一處、要不要捲過去；wait 是還有大塊沒解析好，等一下再找一輪
    fn land(&mut self, wait: bool) {
        if self.keep {
            self.at = self.at.min(self.hits.len().saturating_sub(1));
        } else {
            let next = (self.hits.iter()).position(|(i, r)| (*i, r.start) >= self.from);
            self.at = next.unwrap_or(0);
            self.go = !self.hits.is_empty();
        }
        self.rev += 1;
        self.dirty = wait;
        self.keep &= wait;
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Gap {
    None,
    Paragraph,
    /// 清單的兩條之間，跟 TextView 自己排的一樣（字級的 1/4）
    Item,
}

impl Chunk {
    fn height(&self) -> Pixels {
        self.h.unwrap_or(self.guess)
    }

    /// 剛點過這塊字：鍵盤（捲動、複製）都從它送出去
    fn focused(&self, window: &Window, cx: &App) -> bool {
        let text = self.text.as_ref().and_then(|t| t.upgrade());
        text.is_some_and(|t| t.read(cx).focus_handle().is_focused(window))
    }
}

#[derive(Clone, Copy)]
enum Goto {
    /// 捲動區的第幾個（0 是頁首）
    Part(usize),
    /// 第幾塊（找字）：看得到就不動
    Chunk(usize),
    /// 第幾塊往下多少（返回上一頁）：畫面上緣停在那裡
    Spot(usize, Pixels),
    End,
}

#[derive(Default)]
struct Inner {
    chunks: Vec<Chunk>,
    /// 返回上一頁（Goto::Spot）上次算出來要捲到哪
    aimed: Option<Pixels>,
    /// 每段的大標題上面空多少
    gaps: Vec<f32>,
    /// 寬、字級、行高、站內圖幾張：變了就重量
    key: Option<(Pixels, Pixels, Pixels, usize)>,
    goto: Option<Goto>,
    /// 剛按了 End：這時圖才載好、頁面變長的話再捲一次（見 [`SETTLE`]）
    end: Option<Instant>,
    /// 按了全選：這一段整段選起來，不是只選切開的那一小塊。
    /// 時間：什麼時候按的，見 [`PARSE`]
    all: Option<(usize, Instant)>,
    /// 畫面上面的塊晚一步才變高（圖載好了）：下次重畫補回來
    late: Pixels,
    ids: usize,
    find: Option<Find>,
}

impl Inner {
    /// 重找一次；大塊還在背景解析就先給找得到的，回 true（等一下再找一次）
    fn search(&mut self, cx: &mut App) -> bool {
        let Some(f) = &mut self.find else {
            return false;
        };
        let mut wait = false;
        f.hits.clear();
        for (i, c) in self.chunks.iter_mut().enumerate() {
            let What::Md(md) = &c.what else { continue };
            if c.plain.is_none() && !f.q.trim().is_empty() {
                let drawn = c.wait.take().or_else(|| c.text.as_ref()?.upgrade());
                let state =
                    drawn.unwrap_or_else(|| cx.new(|cx| TextViewState::markdown(md.as_str(), cx)));
                if state.read(cx).is_parsing() {
                    c.wait = Some(state);
                    wait = true;
                } else {
                    let text = state.read(cx).rendered_text();
                    c.plain = Some(SharedString::from(text.as_str().to_owned()));
                }
            }
            let text = c.plain.as_deref().unwrap_or_default();
            let left = find::SPOTS - f.hits.len();
            let spots = find::spots(text, &f.q).into_iter().take(left);
            f.hits.extend(spots.map(|r| (i, r)));
        }
        f.land(wait);
        if f.auto && f.hits.is_empty() && !wait {
            self.find = None;
        }
        wait
    }

    /// 畫面上的塊：標出找到的字，目前那處深一點；沒在找就拿掉
    fn mark(
        &mut self,
        i: usize,
        state: &Entity<TextViewState>,
        now: Hsla,
        all: Hsla,
        cx: &mut App,
    ) {
        let c = &mut self.chunks[i];
        let Some(f) = &self.find else {
            if c.marked.take().is_some() {
                state.update(cx, |t, cx| t.clear_range_highlights(cx));
            }
            return;
        };
        let want = Some((f.rev, state.entity_id()));
        if c.marked == want || state.read(cx).is_parsing() {
            return;
        }
        c.marked = want;
        let from = f.hits.partition_point(|(n, _)| *n < i);
        let marks: Vec<RangeHighlight> = (f.hits[from..].iter().enumerate())
            .take_while(|(_, (n, _))| *n == i)
            .map(|(k, (_, r))| {
                RangeHighlight::new(r.clone(), if from + k == f.at { now } else { all })
            })
            .collect();
        // 字對不上（不會發生）就不標，不影響看
        let _ = state.update(cx, |t, cx| t.set_range_highlights(marks, cx));
    }
}

/// 一頁內文的切塊和高度；家裡的 Wiki 和這台電腦的 Wiki 各一份，跟捲動區放一起
#[derive(Clone, Default)]
pub(crate) struct Tall(Rc<RefCell<Inner>>);

impl Tall {
    /// 換一頁（或同一頁重讀）
    pub(crate) fn set(&self, sections: &[wiki::Section]) {
        let s = &mut *self.0.borrow_mut();
        let mut old: HashMap<SharedString, Chunk> = (s.chunks.drain(..))
            .filter_map(|c| match &c.what {
                What::Md(t) => Some((t.clone(), c)),
                What::Chart(..) => None,
            })
            .collect();
        (s.key, s.aimed) = (None, None);
        s.goto = None;
        s.end = None;
        s.all = None;
        s.late = Pixels::ZERO;
        if let Some(f) = &mut s.find {
            // 還沒找完第一輪就重讀的不算：那時還沒停在哪一處
            f.keep |= !f.dirty;
            f.dirty = true;
        }
        s.gaps = sections.iter().map(gap_above).collect();
        for (part, sec) in sections.iter().enumerate() {
            // 一段裡的字和 K 線圖（nook_core::wiki::blocks）：字給 TextView，圖另外畫
            for b in wiki::blocks(&sec.md) {
                let mut add = |what, gap, (ems, lines), was: Option<Chunk>| {
                    s.ids += 1;
                    let (id, h, text, plain) = match was {
                        Some(c) => (c.id, c.h, c.text, c.plain),
                        None => (s.ids, None, None, None),
                    };
                    s.chunks.push(Chunk {
                        id,
                        part,
                        what,
                        gap,
                        ems,
                        lines,
                        h,
                        real: false,
                        guess: Pixels::ZERO,
                        text,
                        plain,
                        wait: None,
                        marked: None,
                    });
                };
                match b {
                    wiki::Block::Chart { kind, payload } => {
                        let what = What::Chart(kind.into(), payload.into());
                        add(what, Gap::None, (0., 0.), None);
                    }
                    wiki::Block::Md(md) => {
                        let cuts = wiki::cut(md);
                        for (i, md) in cuts.iter().enumerate() {
                            let gap = match cuts.get(i + 1) {
                                Some(next) if wiki::in_list(next) => Gap::Item,
                                Some(_) => Gap::Paragraph,
                                None => Gap::None,
                            };
                            let t = SharedString::from(wiki::fig_links(md).into_owned());
                            let was = old.remove(&t);
                            add(What::Md(t), gap, wiki::extent(md), was);
                        }
                    }
                }
            }
        }
    }

    /// 捲到捲動區的第幾個（0 是頁首）
    pub(crate) fn go(&self, part: usize) {
        let s = &mut *self.0.borrow_mut();
        (s.goto, s.end) = (Some(Goto::Part(part)), None);
    }

    /// 畫面上緣停在第幾塊、那塊往下多少；還在頁首是 None
    pub(crate) fn spot(&self, scroll: &ScrollHandle) -> Option<(usize, Pixels)> {
        let s = &*self.0.borrow();
        let head = (scroll.bounds_for_item(0)).map_or(Pixels::ZERO, |b| b.size.height);
        let (tops, ..) = tops(&s.chunks, &s.gaps, head);
        spot(&tops, -scroll.offset().y)
    }

    /// 回到 [`Self::spot`] 那裡
    pub(crate) fn go_spot(&self, chunk: usize, down: Pixels) {
        let s = &mut *self.0.borrow_mut();
        (s.goto, s.end) = (Some(Goto::Spot(chunk, down)), None);
    }

    /// 頁裡找 `q`（換一次字叫一次）；`top` 是畫面最上面那段（捲動區的第幾個），從那裡往下找
    pub(crate) fn find(&self, q: &str, top: usize) {
        let s = &mut *self.0.borrow_mut();
        let first = || s.chunks.iter().position(|c| c.part + 1 >= top);
        let f = match &mut s.find {
            Some(f) => f,
            None => {
                let from = (first().unwrap_or(0), 0);
                s.find.insert(Find {
                    from,
                    ..Default::default()
                })
            }
        };
        if f.q != q {
            (f.q, f.dirty, f.keep) = (q.to_owned(), true, false);
        }
        f.auto = false;
    }

    /// 從頭找 `q`；頁裡沒有就當沒找過
    pub(crate) fn find_if_any(&self, q: &str) {
        self.0.borrow_mut().find = Some(Find {
            q: q.to_owned(),
            dirty: true,
            auto: true,
            ..Default::default()
        });
    }

    /// 下一處、上一處；到底了繞回去
    pub(crate) fn find_step(&self, back: bool) {
        let s = &mut *self.0.borrow_mut();
        let Some(f) = s.find.as_mut().filter(|f| !f.hits.is_empty()) else {
            return;
        };
        let n = f.hits.len();
        f.at = (f.at + if back { n - 1 } else { 1 }) % n;
        f.from = (f.hits[f.at].0, f.hits[f.at].1.start);
        (f.rev, f.go) = (f.rev + 1, true);
    }

    pub(crate) fn find_close(&self) {
        let s = &mut *self.0.borrow_mut();
        s.find = None;
        s.chunks.iter_mut().for_each(|c| c.wait = None);
    }

    pub(crate) fn finding(&self) -> bool {
        self.0.borrow().find.is_some()
    }

    /// 找字條寫的那句；還沒打字是 None。第二個：找得到
    pub(crate) fn find_count(&self) -> Option<(String, bool)> {
        let s = self.0.borrow();
        let f = s.find.as_ref().filter(|f| !f.q.trim().is_empty())?;
        let n = f.hits.len();
        Some(match n {
            0 if f.dirty => ("找字中…".into(), false),
            0 => ("找不到".into(), false),
            find::SPOTS => (format!("{}／{n} 處以上", f.at + 1), true),
            _ => (format!("{}／{n}", f.at + 1), true),
        })
    }

    /// 按了翻頁鍵。End：底下的還沒量過，量了才知道多高；別的鍵就不再跟著捲到底
    pub(crate) fn key(&self, key: &str) {
        let s = &mut *self.0.borrow_mut();
        s.end = (key == "end").then(Instant::now);
        if s.end.is_some() {
            s.goto = Some(Goto::End);
        }
    }
}

pub(crate) type Link = Arc<dyn Fn(String, &mut App) + Send + Sync>;

/// 內文；家裡的 Wiki、這台電腦的 Wiki（local_wiki.rs）、本機 Natasha 的回答共用同一種排法
pub(crate) struct Body<'a> {
    pub(crate) figs: &'a Figs,
    pub(crate) maths: &'a Arc<Maths>,
    pub(crate) imgs: &'a Arc<HashMap<String, Arc<gpui_kit::Image>>>,
    pub(crate) charts: &'a crate::chart::Charts,
    /// 字級放大幾倍
    pub(crate) zoom: f32,
    /// 收按了的連結
    pub(crate) link: Link,
    /// 滑到頁名的連結上先看一眼；None 是不用
    pub(crate) peeks: Option<Peeks>,
}

impl Body<'_> {
    /// 一頁，整個捲動區：頁首、一段一塊、頁尾
    pub(crate) fn view(
        self,
        id: &'static str,
        (scroll, tall): (&ScrollHandle, &Tall),
        head: AnyElement,
        tail: Vec<AnyElement>,
        t: &Tokens,
    ) -> Page {
        let charts = (tall.0.borrow().chunks.iter().enumerate())
            .filter_map(|(i, c)| match &c.what {
                What::Chart(kind, payload) => {
                    Some((i, self.charts.view((c.part, i), kind, payload, t)))
                }
                What::Md(_) => None,
            })
            .collect();
        Page {
            id,
            scroll: scroll.clone(),
            tall: tall.clone(),
            head,
            tail,
            charts,
            text: self.text(t),
        }
    }

    /// 短的（一則回答）：一段一塊，全部排
    pub(crate) fn parts(
        self,
        id: &str,
        sections: &[wiki::Section],
        t: &Tokens,
    ) -> Vec<gpui_kit::Div> {
        let text = self.text(t);
        let part = |(i, sec): (usize, &wiki::Section)| {
            let blocks = (wiki::blocks(&sec.md).into_iter().enumerate()).map(|(j, b)| match b {
                wiki::Block::Md(md) => {
                    let md = SharedString::from(wiki::fig_links(md).into_owned());
                    let id = SharedString::from(format!("{id}-{i}-{j}"));
                    (text.view(TextView::markdown(id, md), Gap::None)).into_any_element()
                }
                wiki::Block::Chart { kind, payload } => self.charts.view((i, j), kind, payload, t),
            });
            text.part(gap_above(sec)).children(blocks)
        };
        sections.iter().enumerate().map(part).collect()
    }

    fn text(&self, t: &Tokens) -> Text {
        Text {
            figs: self.figs.at(t),
            maths: self.maths.clone(),
            imgs: self.imgs.clone(),
            link: self.link.clone(),
            peeks: self.peeks.clone(),
            style: page_style(t),
            fg: t.fg,
            muted: t.muted,
            found: (tint(t.warn, 0x99).into(), tint(t.warn, 0x40).into()),
            zoom: self.zoom,
            room: f32::MAX,
        }
    }
}

/// 大標題前面多空一點，段落分得出來
fn gap_above(sec: &wiki::Section) -> f32 {
    match sec.level {
        1 | 2 => 28.,
        3 => 16.,
        _ => 0.,
    }
}

/// 一塊字怎麼畫
struct Text {
    figs: Imgs,
    maths: Arc<Maths>,
    imgs: Arc<HashMap<String, Arc<gpui_kit::Image>>>,
    link: Link,
    peeks: Option<Peeks>,
    style: TextViewStyle,
    fg: u32,
    muted: u32,
    /// 找到的字的底色：目前那處、其他
    found: (Hsla, Hsla),
    zoom: f32,
    /// 內文多寬：表格比它寬就在下面寫一句可以左右捲
    room: f32,
}

/// 表格左右捲之前最窄要多寬。算法跟元件的一樣（折成兩行，每欄 160–480，內距 24），字寬用估的
fn table_width(t: &TableData, size: f32) -> f32 {
    let mut cols: Vec<f32> = Vec::new();
    for row in std::iter::once(&t.headers).chain(&t.rows) {
        cols.resize(cols.len().max(row.len()), 0.);
        for (w, cell) in cols.iter_mut().zip(row) {
            *w = w.max(wiki::extent(cell).0 * size + 24.);
        }
    }
    (cols.iter())
        .map(|w| (w / 2.).clamp(160., 480.).min(*w))
        .sum()
}

impl Text {
    fn view(&self, text: TextView, gap: Gap) -> gpui_kit::Div {
        let (size, color) = (f32::from(tx(16. * self.zoom)), format!("#{:06x}", self.fg));
        let (figs, maths, imgs) = (self.figs.clone(), self.maths.clone(), self.imgs.clone());
        let (big, pics, link) = (self.figs.clone(), self.imgs.clone(), self.link.clone());
        let (room, muted) = (self.room, self.muted);
        let text = text
            .selectable(true)
            .style(self.style.clone())
            // 捲軸平常不顯示，整欄在外面時看不出右邊還有
            .table_actions(move |table, _, _| {
                div().when(table_width(table, size) > room, |d| {
                    (d.text_size(tx(12.)).text_color(rgb(muted)))
                        .child("表格右邊還有，可以左右捲 →")
                })
            })
            // 頁裡內嵌的圖（nook-fig:N）和拿到的站內圖；外站的、還沒回來的一直當作還在載（只留位置）
            .image_source(move |url| {
                let u: &str = url;
                let math = u.strip_prefix(MATH_URL).and_then(|n| n.parse().ok());
                if let Some(m) = math.and_then(|n| maths.get(n, size, &color)) {
                    return ImageSource::Image(m);
                }
                let n = u
                    .strip_prefix(wiki::FIG_URL)
                    .and_then(|n| n.parse::<usize>().ok());
                match n.and_then(|n| figs.get(n)).or_else(|| imgs.get(u)) {
                    Some(f) => ImageSource::Image(f.clone()),
                    None => ImageSource::Custom(Arc::new(|_, _| None)),
                }
            })
            .on_link_click(move |url, _, _, cx| {
                // 點圖：放大看；站內圖還沒拿到就不動
                if let Some(u) = url.strip_prefix(wiki::BIG_URL) {
                    if let Some(f) = pics.get(u) {
                        cx.set_global(BigFig(Some(f.clone()), false));
                    }
                    return;
                }
                let n = url.strip_prefix(wiki::FIG_URL);
                match n.and_then(|n| big.get(n.parse::<usize>().ok()?)) {
                    Some(f) => cx.set_global(BigFig(Some(f.clone()), false)),
                    None => link(url.to_string(), cx),
                }
            });
        let text = match self.peeks.clone() {
            Some(p) => text.link_tooltip(move |url, _, cx| p.link(url, cx)),
            None => text,
        };
        let d = div().w_full().child(text);
        match gap {
            Gap::None => d,
            Gap::Paragraph => d.pb(PARAGRAPH_GAP),
            Gap::Item => d.pb(tx(16. * self.zoom) * 0.25),
        }
    }

    /// 一段的外框
    fn part(&self, gap: f32) -> gpui_kit::Div {
        self.styled(div().w_full()).pt(px(gap)).pb(px(8.))
    }

    /// 內文的字級、行高、顏色
    fn styled<E: Styled>(&self, d: E) -> E {
        d.text_size(tx(16. * self.zoom))
            .line_height(px(28. * self.zoom))
            .text_color(rgb(self.fg))
    }
}

/// 畫的時候才算（RenderOnce）：這時字型是外層設好的，量的高度才跟畫出來的一樣
#[derive(IntoElement)]
pub(crate) struct Page {
    id: &'static str,
    scroll: ScrollHandle,
    tall: Tall,
    head: AnyElement,
    tail: Vec<AnyElement>,
    charts: HashMap<usize, AnyElement>,
    text: Text,
}

impl RenderOnce for Page {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let zoom = self.text.zoom;
        let view = self.scroll.bounds();
        let view_h = if view.size.height > Pixels::ZERO {
            view.size.height
        } else {
            window.viewport_size().height
        };
        // 還沒排過、不知道欄多寬：先猜一個，排好那次會重量
        let width = if view.size.width > Pixels::ZERO {
            view.size.width - px(16.)
        } else {
            px(720.)
        };
        self.text.room = f32::from(width);
        let mut states: HashMap<usize, Entity<TextViewState>> = HashMap::new();
        let tall = self.tall.clone();
        let mut s = tall.0.borrow_mut();
        let s = &mut *s;

        // 寬、字級變了：量過的先當參考，到附近再重量
        let (size_px, line) = (tx(16. * zoom), px(28. * zoom));
        let key = (width, size_px, line, self.text.imgs.len());
        if s.key != Some(key) {
            s.key = Some(key);
            for c in &mut s.chunks {
                c.real = false;
                let rows = (c.ems * f32::from(size_px) / f32::from(width).max(1.)).max(c.lines);
                c.guess = match c.what {
                    What::Md(_) => line * (rows + c.lines * 0.5),
                    What::Chart(..) => px(CHART_H),
                };
            }
        }

        if s.find.as_ref().is_some_and(|f| f.dirty) && s.search(cx) {
            window.request_animation_frame();
        }
        let hit = (s.find.as_mut())
            .and_then(|f| std::mem::take(&mut f.go).then(|| f.hits.get(f.at).cloned())?);
        if let Some((i, _)) = &hit {
            (s.goto, s.end) = (Some(Goto::Chunk(*i)), None);
        }
        let goto = s.goto.take();
        let all = s.all.map(|(part, _)| part);
        let late = std::mem::take(&mut s.late);
        let was = -self.scroll.offset().y;
        let mut y = was + late;
        let picked = picked(&s.chunks, cx);
        let head_h = (self.scroll.bounds_for_item(0)).map_or(Pixels::ZERO, |b| b.size.height);
        // 哪幾塊要畫：畫面上下各多半個畫面、選到的。裡面有沒量過的就先量，量完位置會變，再看一次
        let shown = loop {
            let (tops, parts, end) = tops(&s.chunks, &s.gaps, head_h);
            match goto {
                Some(Goto::Part(i)) => {
                    y = i.checked_sub(1).map_or(Pixels::ZERO, |i| {
                        parts.get(i).copied().unwrap_or(Pixels::ZERO)
                    });
                }
                // 在畫面外：先把那塊的頭放到畫面上，量好了再捲到那一行
                Some(Goto::Chunk(i)) => {
                    if tops[i] >= y + view_h || tops[i] + s.chunks[i].height() <= y {
                        y = (tops[i] - view_h * 0.3).max(Pixels::ZERO);
                    }
                }
                Some(Goto::Spot(i, down)) => y = tops.get(i).map_or(y, |t| *t + down),
                Some(Goto::End) => y = end - view_h,
                None => {}
            }
            let (from, to) = (y - view_h * 0.5, y + view_h * 1.5);
            let shown: Vec<bool> = (s.chunks.iter().enumerate())
                .map(|(i, c)| {
                    picked.contains(&i)
                        || all == Some(c.part)
                        || c.focused(window, cx)
                        || matches!(c.what, What::Chart(..))
                        || (tops[i] < to && tops[i] + c.height() > from)
                })
                .collect();
            let mut measured = false;
            for (i, c) in s.chunks.iter_mut().enumerate().filter(|(i, _)| shown[*i]) {
                let What::Md(md) = &c.what else { continue };
                let state = states.entry(i).or_insert_with(|| {
                    let md = md.clone();
                    let state = window.use_keyed_state(("wiki-text", c.id), cx, move |_, cx| {
                        TextViewState::markdown(&md, cx)
                    });
                    c.text = Some(state.downgrade());
                    state
                });
                if c.real {
                    continue;
                }
                let h = (self.text.styled(div().w(width)))
                    .child(self.text.view(TextView::new(state), c.gap))
                    .into_any_element()
                    .layout_as_root(
                        size(AvailableSpace::Definite(width), AvailableSpace::MinContent),
                        window,
                        cx,
                    )
                    .height;
                // 整塊在畫面上面：下面的字被推了多少，位置跟著補多少
                if tops[i] + c.height() <= y {
                    y += h - c.height();
                }
                (c.h, c.real, measured) = (Some(h), true, true);
            }
            if !measured {
                break shown;
            }
        };
        if let Some((part, at)) = s.all {
            let mut wait = false;
            for (i, state) in &states {
                let c = &s.chunks[*i];
                if c.part == part {
                    state.update(cx, |t, cx| t.select_all(cx));
                    wait |= matches!(&c.what, What::Md(t) if t.len() > BIG)
                        && state.read(cx).selected_text().is_empty();
                }
            }
            if wait && at.elapsed() < PARSE {
                window.request_animation_frame();
            } else {
                s.all = None;
            }
        }
        for (i, state) in &states {
            s.mark(*i, state, self.text.found.0, self.text.found.1, cx);
        }
        if let Some((i, r)) = hit {
            match states.get(&i) {
                // 大塊剛換上來還在解析：等它好
                Some(t) if t.read(cx).is_parsing() => {
                    if let Some(f) = &mut s.find {
                        f.go = true;
                    }
                    window.request_animation_frame();
                }
                Some(t) => {
                    let _ = t.update(cx, |t, cx| t.reveal_range(r, cx));
                }
                None => {}
            }
        }
        match goto {
            // 位置是用估的高度算的，對準交給 gpui（照這次排好的）
            Some(Goto::Part(i)) => {
                self.scroll.set_offset(point(self.scroll.offset().x, -y));
                self.scroll.scroll_to_top_of_item(i);
            }
            // 超過的 gpui 會收回到最底
            Some(Goto::End) => {
                let far = y + view_h * 100.;
                self.scroll.set_offset(point(self.scroll.offset().x, -far));
            }
            // 頁首的高度是上一次排的：算出來跟上次不同就再畫一次對準
            Some(Goto::Spot(..)) => {
                self.scroll.set_offset(point(self.scroll.offset().x, -y));
                if s.aimed.replace(y) != Some(y) {
                    s.goto = goto;
                    window.request_animation_frame();
                }
            }
            _ if y != was => self.scroll.set_offset(point(self.scroll.offset().x, -y)),
            _ => {}
        }

        let mut parts: Vec<gpui_kit::Div> =
            (s.gaps.iter()).map(|gap| self.text.part(*gap)).collect();
        for (i, c) in s.chunks.iter().enumerate() {
            let part = std::mem::replace(&mut parts[c.part], div());
            let view = match (self.charts.remove(&i), states.get(&i)) {
                (Some(chart), _) => div().w_full().child(chart),
                (_, Some(state)) if shown[i] => {
                    let scroll = self.scroll.clone();
                    let text = TextView::new(state).on_reveal(move |line, window, _| {
                        let view = scroll.bounds();
                        let at = line.top() - view.top() - view.size.height * 0.3;
                        let to = (scroll.offset().y - at).min(Pixels::ZERO);
                        scroll.set_offset(point(scroll.offset().x, to));
                        window.refresh();
                    });
                    self.text.view(text, c.gap)
                }
                _ => {
                    parts[c.part] = part.child(div().h(c.height()));
                    continue;
                }
            };
            let (tall, scroll) = (self.tall.clone(), self.scroll.clone());
            // 圖、比較長的字晚一步才排好：記下真的高度
            parts[c.part] = part.child(view.on_prepaint(move |b, window, _| {
                let s = &mut *tall.0.borrow_mut();
                let Some(c) = s.chunks.get_mut(i) else { return };
                let more = b.size.height - c.height();
                (c.h, c.real) = (Some(b.size.height), true);
                if more.abs() > px(0.5) && s.end.is_some_and(|at| at.elapsed() < SETTLE) {
                    s.goto = Some(Goto::End);
                    window.request_animation_frame();
                    return;
                }
                // 用變高之前的下緣看：剛好貼著畫面上緣的那塊長高時，下面也要補
                if more.abs() > px(0.5) && b.bottom() - more <= scroll.bounds().top() + px(0.5) {
                    s.late += more;
                    window.request_animation_frame();
                }
            }));
        }
        // 每段是捲動區的直接子元素，ScrollHandle::scroll_to_item 才捲得到（第 0 個是頁首）
        let (tall, again, up) = (self.tall.clone(), self.tall.clone(), self.tall.clone());
        div()
            .id(self.id)
            .capture_any_mouse_down(move |_, _, _| again.0.borrow_mut().all = None)
            // 按了 End 又往上捲：不再跟著捲到底
            .on_scroll(move |e, window, _| {
                if e.delta.pixel_delta(window.line_height()).y > Pixels::ZERO {
                    up.0.borrow_mut().end = None;
                }
            })
            .capture_action(move |_: &SelectAll, window, cx| {
                let s = &mut *tall.0.borrow_mut();
                let on = s.chunks.iter().find(|c| c.focused(window, cx));
                s.all = on.map(|c| (c.part, Instant::now()));
                window.refresh();
            })
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .items_center()
            .px(px(8.))
            .pb(px(48.))
            .child(self.head)
            .children(parts)
            .children(self.tail)
    }
}

/// 有選字的第一塊到最後一塊：按著 Shift 點很遠的地方，中間沒畫過的也算選到
fn picked(chunks: &[Chunk], cx: &App) -> Range<usize> {
    let has = |c: &Chunk| {
        let text = c.text.as_ref().and_then(|t| t.upgrade());
        text.is_some_and(|t| !t.read(cx).selected_text().is_empty())
    };
    match chunks.iter().position(has) {
        Some(a) => a..chunks.iter().rposition(has).unwrap_or(a) + 1,
        None => 0..0,
    }
}

/// 每塊的上緣、每段的上緣、內文的下緣（從捲動區最上面算）
fn tops(chunks: &[Chunk], gaps: &[f32], head: Pixels) -> (Vec<Pixels>, Vec<Pixels>, Pixels) {
    let (mut y, mut at) = (head, 0);
    let (mut tops, mut parts) = (
        Vec::with_capacity(chunks.len()),
        Vec::with_capacity(gaps.len()),
    );
    for (part, gap) in gaps.iter().enumerate() {
        parts.push(y);
        y += px(*gap);
        while let Some(c) = chunks.get(at).filter(|c| c.part == part) {
            tops.push(y);
            y += c.height();
            at += 1;
        }
        y += px(8.);
    }
    (tops, parts, y)
}

fn spot(tops: &[Pixels], y: Pixels) -> Option<(usize, Pixels)> {
    let i = tops.iter().rposition(|t| *t <= y)?;
    Some((i, y - tops[i]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 記得畫面上緣在哪一塊() {
        let tops = [px(100.), px(300.), px(700.)];
        assert_eq!(spot(&tops, px(0.)), None, "還在頁首：回到最上面");
        assert_eq!(spot(&tops, px(300.)), Some((1, px(0.))));
        assert_eq!(spot(&tops, px(650.)), Some((1, px(350.))));
    }

    #[test]
    fn 同一頁重讀_第幾處不動也不捲() {
        let hits = |n: usize| (0..n).map(|i| (i, 0..1)).collect::<Vec<_>>();
        let mut f = Find {
            from: (2, 0),
            hits: hits(9),
            ..Default::default()
        };
        f.land(false);
        assert_eq!(
            (f.at, std::mem::take(&mut f.go)),
            (2, true),
            "第一次找：從畫面往下"
        );
        (f.at, f.keep) = (5, true);
        f.land(true);
        assert_eq!(
            (f.at, f.go, f.keep),
            (5, false, true),
            "還沒解析好，下一輪也不動"
        );
        f.hits = hits(3);
        f.land(false);
        assert_eq!(
            (f.at, f.go, f.keep),
            (2, false, false),
            "剩三處：停在最後一處"
        );
    }

    #[test]
    fn 表格比內文寬才提示() {
        let row = |cells: &[&str]| cells.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        let long = "沒有內建非同步，大量同時請求時比較沒效率，要另外加工作行程";
        let t = |n: usize| TableData {
            headers: row(&vec!["比什麼"; n]),
            rows: vec![row(&vec![long; n])],
            ..Default::default()
        };
        assert!(table_width(&t(3), 16.) > 387.);
        assert!(table_width(&t(1), 16.) < 387.);
        let small = TableData {
            headers: row(&["一", "二", "三"]),
            ..Default::default()
        };
        assert_eq!(table_width(&small, 16.), 120.);
    }
}
