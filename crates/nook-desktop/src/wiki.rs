//! Wiki（第 4 步，桌面）：左欄探索樹（照資料夾分類，同網頁 Quartz 的 Explorer）、首頁、看一頁、跟 [[連結]]、反向連結、搜尋；
//! 閱讀進度、複習、閱讀紀錄在 read.rs。資料和前處理在 nook_core::wiki，
//! 這裡用 gpui 的 markdown（原生畫，不跑 HTML、不跑腳本）。站內的圖（`/wiki/…`）用 Nook 金鑰拿（#5901），外站的圖不拿。

pub(crate) mod find;
pub(crate) mod hits;
pub(crate) mod peek;
mod read;
pub(crate) mod tall;
mod wave;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::{ElementExt as _, TextSelection};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::text::TextViewStyle;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::{
    div, prelude::*, relative, rems, rgb, AnyElement, Context, Div, Entity, FontWeight,
    MouseDownEvent, Overflow, Rems, ScrollHandle, SharedString, StyleRefinement, Subscription,
    WeakEntity, Window,
};
use nook_core::api::{ApiError, Client};
use nook_core::audio;
use nook_core::math::{Math, MATH_URL};
use nook_core::natasha::VISIBLE_MAX;
use nook_core::wiki::{self, Hit, Node};
use nook_core::wiki_read;

use self::peek::Peeks;
use crate::theme::{px, tx, Tokens};
use crate::{askpick, late, split, ui, Root};
pub(crate) use read::today;
pub(crate) use tall::Body;

/// 段落之間空多少
const PARAGRAPH_GAP: Rems = rems(0.9);

/// 內文的排法：表格只留列和列之間的細線，不圍框、不畫直線；段落之間空半行多
pub(crate) fn page_style(t: &Tokens) -> TextViewStyle {
    let clear = gpui_kit::transparent_black();
    let plain = StyleRefinement::default;
    // 放得下照內容；窄視窗每欄縮到最小寬度，再窄就左右捲（不設的話右邊的欄直接切掉）
    let mut table = plain().border_0().rounded(px(0.)).bg(clear);
    table.overflow.x = Some(Overflow::Scroll);
    TextViewStyle::default()
        .paragraph_gap(PARAGRAPH_GAP)
        .table(table)
        .table_head(
            plain()
                .bg(clear)
                .text_color(rgb(t.muted))
                .font_weight(FontWeight::MEDIUM),
        )
        .table_cell(plain().border_color(clear))
}

const LOADING: &str = "載入中…";
/// 拿不到的兩句（[`Root::wiki_done`] 的 what）：給「再試一次」
const BAD: [&str; 2] = ["打不開這頁", "搜尋不到"];

/// 拿不到的那句拆成（哪件事、為什麼）；不是 [`BAD`] 的 None
fn gone(note: &str) -> Option<(&'static str, Option<String>)> {
    let what = BAD.into_iter().find(|b| note.starts_with(b))?;
    let why = note[what.len()..].trim_start_matches('：');
    Some((what, (!why.is_empty()).then(|| why.to_owned())))
}

/// 「再試一次」要再做的那件
#[derive(Clone, Default)]
enum Again {
    #[default]
    Start,
    /// 哪頁、是不是按返回開的
    Page(String, bool),
    Search,
}

#[derive(Default)]
pub struct Wiki {
    /// 開著的那頁；None 是還沒載
    page: Option<Shown>,
    /// 載入中、錯誤
    note: Option<SharedString>,
    /// 上一頁（返回鈕）
    trail: Vec<String>,
    /// 返回清單裡每頁離開時停在哪（第幾塊、往下多少）：返回就停在那裡
    spots: HashMap<String, (usize, gpui_kit::Pixels)>,
    /// 按返回、還在開的那頁：開不了就放回 trail
    back: Option<String>,
    /// 搜尋結果，和從結果點開後怎麼返回
    hits: hits::Hits<Hit>,
    /// 蓋在內容區的複習、閱讀紀錄
    panel: Option<read::Panel>,
    /// 讀到哪、讀多久、閱讀紀錄、複習卡
    read: read::Read,
    query: Option<Entity<InputState>>,
    _query_sub: Option<Subscription>,
    /// 每發一次請求加一，舊的回應不蓋新的
    seq: u64,
    /// 內文裡的 K 線圖（換頁清掉）
    charts: crate::chart::Charts,
    /// 內文捲動；目錄點了捲到第幾段
    scroll: ScrollHandle,
    /// 內文只排畫面附近的（tall.rs）
    tall: tall::Tall,
    /// 頁裡找字那條；開沒開看 tall.finding()
    find: Option<Entity<find::FindBar>>,
    /// 從搜尋結果點進來：頁到了直接找搜的那個字（頁裡沒有就算了）
    find_seed: Option<SharedString>,
    /// 朗讀音檔（nook_core::audio）：第一次點才開；換頁、登出停
    pub(crate) speaker: Option<crate::voice::Speaker>,
    /// 每點一次加一，慢回來的舊音檔不播
    play_seq: u64,
    /// 哪個連結播不了、為什麼：影音的聽力教材也用這裡播，寫在按的那個字旁邊
    pub(crate) say_err: Option<(String, SharedString)>,
    /// 搜尋結果那欄多寬（摘要切兩行用）
    hits_w: Rc<Cell<f32>>,
    /// 正在聽的那一句的聲波圖
    wave: Option<wave::Wave>,
    /// 整站的頁（/knowledge/wiki/tree）和照資料夾分好的樹；None 是還沒拿到
    index: Option<Arc<wiki::Index>>,
    tree: Arc<Vec<Node>>,
    /// 探索樹正在拿、拿不到的原因
    index_loading: bool,
    again: Again,
    index_note: Option<SharedString>,
    /// 探索樹展開的資料夾（slug）
    open: HashSet<String>,
    tree_at: TreeAt,
    /// 內文字級（百分比，同網頁 A-／A+）；None 是還沒從這台讀
    scale: Option<u32>,
    /// 這頁拿到的站內圖：markdown 裡的網址原字 → 圖（換頁清掉）
    imgs: Arc<std::collections::HashMap<String, Arc<gpui_kit::Image>>>,
    /// 每換一頁加一，上一頁慢回來的圖不放
    img_seq: u64,
    /// 這頁的連結先看過哪些（換頁清掉）
    peeked: peek::Seen,
    /// 這次選字是在頁上按下去的（在 Natasha 對話串裡選的不算）
    picking: bool,
    /// 頁上選著的字（哪一頁、字），下一句問 Natasha 時帶；取消選取、換頁、送出就沒了
    picked: Option<(String, String)>,
}

/// 字級範圍和一次調多少（同網頁 WikiPage 的 0.8–1.6、0.1）
pub(crate) const SCALE_MIN: u32 = 80;
pub(crate) const SCALE_MAX: u32 = 160;
pub(crate) const SCALE_STEP: u32 = 10;

/// 字級存在這台（同網頁存 localStorage，不跨裝置）：書的快取資料夾旁邊的 wiki.json；登出不刪
fn scale_file() -> Option<PathBuf> {
    Some(
        nook_core::cache::default_dir()
            .ok()?
            .parent()?
            .join("wiki.json"),
    )
}

pub(crate) fn load_scale() -> u32 {
    scale_file()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("scale")?.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (SCALE_MIN..=SCALE_MAX).contains(n))
        .unwrap_or(100)
}

// 存不進去只是下次不記得，不擋畫面
pub(crate) fn save_scale(n: u32) {
    if let Some(p) = scale_file() {
        let tmp = p.with_extension("json.part");
        if std::fs::write(&tmp, serde_json::json!({ "scale": n }).to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, p);
        }
    }
}

/// 0.1.802 以前探索樹存的地方（現在跟別頁一起存，見 nook_core::kept）；裡面有標題，登出、過期時照樣刪
fn old_index() -> Option<PathBuf> {
    Some(
        nook_core::cache::default_dir()
            .ok()?
            .parent()?
            .join("wiki-index.json"),
    )
}

struct Shown {
    slug: String,
    title: SharedString,
    /// 照標題切好的段（nook_core::wiki::sections），一段一個 TextView，目錄點了捲到那段
    sections: Vec<wiki::Section>,
    /// 每段標題在網頁上的錨點，記位置用（跟網頁存同一份）
    anchors: Vec<Option<String>>,
    /// 頁裡老師畫的圖（過了白名單的 SVG），markdown 用 `nook-fig:N` 指到第幾張
    figs: Figs,
    /// 頁裡的數學式（`nook-math:N`）
    maths: Arc<Maths>,
    backlinks: Vec<String>,
    titles: std::collections::HashMap<String, String>,
    /// tags、日期、閱讀時間（/page 給的；舊後端沒給閱讀時間就用 markdown 估）
    tags: Vec<String>,
    date: Option<String>,
    checked: Option<String>,
    minutes: u32,
    /// 從 repo／網站整理的頁：原始碼、原網頁（#765）；展開看讀了哪些檔
    origin: Option<nook_core::wiki_sources::Origin>,
    origin_open: bool,
    /// 最近一次驗收（#827）；展開看答不出的題
    depth: Option<wiki::Depth>,
    missed_open: bool,
}

/// 排好的數學式；字級或顏色變了重畫，畫到的才轉成圖
pub(crate) struct Maths {
    list: Vec<Math>,
    drawn: Mutex<(String, HashMap<usize, Arc<gpui_kit::Image>>)>,
}

impl Maths {
    pub(crate) fn new(list: Vec<Math>) -> Arc<Self> {
        Arc::new(Maths {
            list,
            drawn: Default::default(),
        })
    }

    /// 內文裡圖的網址是第幾條公式就畫哪條；不是公式回 None
    pub(crate) fn at(&self, url: &str, px: f32, color: &str) -> Option<Arc<gpui_kit::Image>> {
        self.get(url.strip_prefix(MATH_URL)?.parse().ok()?, px, color)
    }

    /// `px` 是內文字級、`color` 是內文顏色
    fn get(&self, n: usize, px: f32, color: &str) -> Option<Arc<gpui_kit::Image>> {
        let m = self.list.get(n)?;
        let mut d = self.drawn.lock().ok()?;
        let key = format!("{px}{color}");
        if d.0 != key {
            *d = (key, HashMap::new());
        }
        let img = d.1.entry(n).or_insert_with(|| {
            Arc::new(gpui_kit::Image::from_bytes(
                gpui_kit::ImageFormat::Svg,
                m.svg_px(px, color).into_bytes(),
            ))
        });
        Some(img.clone())
    }
}

/// 頁裡的 SVG（過了白名單的）；畫面用的圖照現在的主題做，換主題才重做
pub(crate) struct Figs {
    raw: Vec<String>,
    made: Mutex<Option<(Tokens, Imgs)>>,
}

pub(crate) type Imgs = Arc<Vec<Arc<gpui_kit::Image>>>;

impl Figs {
    pub(crate) fn new(raw: Vec<String>) -> Self {
        let raw = raw.iter().map(|f| wiki::roomy(f)).collect();
        Figs {
            raw,
            made: Mutex::new(None),
        }
    }

    pub(crate) fn at(&self, t: &Tokens) -> Imgs {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((k, imgs)) = &*made {
            if k == t {
                return imgs.clone();
            }
        }
        let img = |f: &String| {
            Arc::new(gpui_kit::Image::from_bytes(
                gpui_kit::ImageFormat::Svg,
                wiki::fig_svg(f, t).into_bytes(),
            ))
        };
        let imgs: Imgs = Arc::new(self.raw.iter().map(img).collect());
        *made = Some((*t, imgs.clone()));
        imgs
    }
}

/// 看檔頭認圖的格式（不信副檔名）；不是 png／jpeg／gif／webp 的不畫
pub(crate) fn image_format(b: &[u8]) -> Option<gpui_kit::ImageFormat> {
    use gpui_kit::ImageFormat as F;
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(F::Png)
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(F::Jpeg)
    } else if b.starts_with(b"GIF8") {
        Some(F::Gif)
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some(F::Webp)
    } else {
        None
    }
}

/// 內容區至少這麼寬才排三欄（左右欄以外，正文還有約 520）
pub(crate) const THREE_COLS_W: f32 = 1040.;

/// 左邊分類那欄多寬（沒拖過的時候）
fn tree_w(main_w: f32) -> f32 {
    (main_w * 0.3).clamp(132., 208.)
}

/// 要這麼寬目錄才放右邊；分類欄收起來（`shut`）就少算那一欄
pub(crate) fn cols_min(shut: bool) -> f32 {
    THREE_COLS_W - if shut { 236. } else { 0. }
}

/// 左右欄現在多大、那幾條線怎麼拖；家裡的和這台電腦的 Wiki 都用這個排
pub(crate) struct Cols {
    /// 分類欄多寬
    pub(crate) tree: f32,
    toc: f32,
    /// 接在分類下面的目錄拖成多高；沒拖過是 None
    low: Option<f32>,
    /// 三條線各能拖到多大、是不是正在拖：分類、目錄、分類下面的目錄
    max: [f32; 3],
    on: [bool; 3],
    root: WeakEntity<Root>,
}

impl Root {
    pub(crate) fn wiki_cols(&self, cx: &Context<Self>) -> Cols {
        let all = [&split::WIKI, &split::WIKI_TOC, &split::WIKI_TOC_LOW];
        Cols {
            tree: self.pane_auto(&split::WIKI, tree_w(self.main_w)),
            toc: self.pane_auto(&split::WIKI_TOC, split::WIKI_TOC.def),
            low: self.pane_set(&split::WIKI_TOC_LOW),
            max: all.map(|p| self.pane_max(p)),
            on: all.map(|p| self.splitting(p)),
            root: cx.weak_entity(),
        }
    }
}

impl Cols {
    /// 分類（`low` 是窄視窗接在它下面的目錄）｜內文｜這頁的目錄
    pub(crate) fn lay(
        &self,
        tree: Option<AnyElement>,
        low: Option<AnyElement>,
        body: Div,
        right: Option<AnyElement>,
        t: &Tokens,
    ) -> Div {
        let line =
            |i: usize, p, w0| split::line(p, w0, self.max[i], self.on[i], self.root.clone(), t);
        // 兩欄中間的空，線在正中
        let tree = tree.map(|e| crate::ui::apart("pick-wiki-tree", e).into_any_element());
        let low = low.map(|e| crate::ui::apart("pick-wiki-low", e).into_any_element());
        let gap = || div().flex_none().h_full().px(px(14.));
        (div().flex_1().min_h_0().flex())
            .when_some(tree, |d, tree| {
                d.child(
                    (div().flex_none().w(px(self.tree)))
                        .pb(px(20.))
                        .flex()
                        .flex_col()
                        // 拖過下面那條：樹照線的位置佔滿，跟著滑鼠走；視窗矮時兩塊都至少留 80
                        .child(match self.low.filter(|_| low.is_some()) {
                            Some(_) => (div().flex_1().min_h(px(split::WIKI_TOC_LOW.min)))
                                .flex()
                                .flex_col()
                                .child(tree)
                                .into_any_element(),
                            None => tree,
                        })
                        .when_some(low, |d, c| {
                            d.child((div().flex_none().w_full().py(px(12.))).child(line(
                                2,
                                &split::WIKI_TOC_LOW,
                                0.,
                            )))
                            .child(
                                (div().relative().w_full().min_w_0())
                                    .map(|d| match self.low {
                                        Some(h) => d.h(px(h)).min_h(px(split::WIKI_TOC_LOW.min)),
                                        None => d.flex_none().max_h(relative(0.45)),
                                    })
                                    .flex()
                                    .flex_col()
                                    .child(c)
                                    .child(split::measure(&split::WIKI_TOC_LOW)),
                            )
                            // 還沒拖過、目錄短：底下空的那段也算，開始拖線才不會跳
                            .when(self.low.is_none(), |d| {
                                d.child(
                                    (div().relative().flex_1())
                                        .child(split::measure_more(&split::WIKI_TOC_LOW)),
                                )
                            })
                        }),
                )
                .child(gap().child(line(0, &split::WIKI, self.tree)))
            })
            // min_w_0：不然長的內容把右欄擠出畫面
            .child(body.flex_1().min_w_0())
            .when_some(right, |d, c| {
                d.child(gap().child(line(1, &split::WIKI_TOC, self.toc)))
                    .child((div().flex_none().w(px(self.toc)).flex().flex_col()).child(c))
            })
    }
}

/// 有探索樹的畫面：收合一個資料夾、開一頁
pub(crate) trait Tree: Sized + 'static {
    fn toggle(&mut self, slug: &str);
    fn open(&mut self, slug: String, cx: &mut Context<Self>);
    /// 內文捲到第幾塊
    fn jump(&mut self, part: usize);
}

impl Tree for Root {
    fn toggle(&mut self, slug: &str) {
        self.wiki_toggle(slug);
    }
    fn open(&mut self, slug: String, cx: &mut Context<Self>) {
        self.open_wiki(slug, true, cx);
    }
    fn jump(&mut self, part: usize) {
        self.wiki.tall.go(part);
    }
}

/// 探索樹捲到哪。換了一頁（從搜尋、連結、上次的地方開的）就捲到那一列一次，之後自己捲開不拉回來
#[derive(Default)]
pub(crate) struct TreeAt {
    scroll: ScrollHandle,
    seen: std::cell::RefCell<String>,
    /// 這欄多寬（照它把放不下的名字截短）
    pub(crate) w: std::cell::Cell<f32>,
}

impl TreeAt {
    /// `n` 是那一列在捲動區裡排第幾；樹還沒到、那列還沒畫出來就等下次
    fn follow(&self, cur: Option<&str>, n: Option<usize>) {
        if let (Some(cur), Some(n)) = (cur, n) {
            if *self.seen.borrow() != cur {
                *self.seen.borrow_mut() = cur.to_owned();
                self.scroll.scroll_to_item(n);
            }
        }
    }
}

/// 左欄的探索樹：展開的才畫，開著的那頁標出來
pub(crate) fn tree_list<V: Tree>(
    tree: &[Node],
    cur: Option<&str>,
    open: &HashSet<String>,
    note: Option<SharedString>,
    at: &TreeAt,
    t: &Tokens,
    cx: &mut Context<V>,
) -> AnyElement {
    let rows = wiki::tree_rows(tree, open);
    // 上面還有「探索」和那句話
    let above = 1 + usize::from(note.is_some());
    let here = rows.iter().position(|(_, n)| cur == Some(n.slug.as_str()));
    at.follow(cur, here.map(|i| i + above));
    div()
        .id("wiki-tree")
        .track_scroll(&at.scroll)
        .w_full()
        // 高度跟著內容（目錄緊接在下面），太長才縮、自己捲
        .flex_shrink_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_none()
                .pl(px(8.))
                .pb(px(8.))
                .text_size(tx(12.))
                .text_color(rgb(t.muted))
                .child("探索"),
        )
        .children(note.map(|n| div().text_size(tx(12.)).text_color(rgb(t.muted)).child(n)))
        .children(tree_items(rows, cur, open, at.w.get(), t, cx))
        .into_any_element()
}

/// 探索樹的每一列（`rows` 是展開後看得到的，和縮幾層）
fn tree_items<V: Tree>(
    rows: Vec<(usize, &Node)>,
    cur: Option<&str>,
    open: &HashSet<String>,
    width: f32,
    t: &Tokens,
    cx: &mut Context<V>,
) -> Vec<gpui_kit::Stateful<gpui_kit::Div>> {
    let row = |(i, (depth, n)): (usize, (usize, &Node))| {
        let here = cur == Some(n.slug.as_str());
        let expanded = open.contains(&n.slug);
        let (slug, folder, page) = (n.slug.clone(), n.folder(), n.page);
        // gpui 的 truncate 遇到中文常常切掉卻沒有「…」：自己先截短，滑過去看完整的名字
        let left = 8. + depth as f32 * 12.;
        let room = (width - left - 26.) / crate::theme::unpx(tx(13.));
        // 只有一行，不用留折行時空掉的那 1.5 個字
        let name = crate::ui::clip(&n.title, room + 1.5, 1);
        let full = (name != n.title).then(|| SharedString::from(n.title.clone()));
        // 資料夾的箭頭：點了收合、展開
        let toggle = slug.clone();
        let arrow = div()
            .id(("wiki-tree-arrow", i))
            .flex_none()
            .w(px(14.))
            .text_color(rgb(t.muted))
            .when(folder, |d| {
                d.cursor_pointer()
                    .child(
                        Icon::new(if expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(px(12.)),
                    )
                    .on_click(cx.listener(move |r: &mut V, _, _, cx| {
                        // 不往上傳：不然整列的點擊又把這頁開一次、展開回去
                        cx.stop_propagation();
                        r.toggle(&toggle);
                        cx.notify();
                    }))
            });
        div()
            .id(("wiki-tree", i))
            .flex()
            .items_center()
            .flex_none()
            .h(px(28.))
            .gap(px(4.))
            .pl(px(left))
            .pr(px(8.))
            .rounded(px(crate::ui::R))
            .text_size(tx(13.))
            .text_color(rgb(if here || folder { t.fg } else { t.muted }))
            .when(here, |d| d.bg(rgb(t.sel)).font_weight(FontWeight::MEDIUM))
            .when(!here, |d| {
                d.hover(|d| d.bg(rgb(t.hover)).text_color(rgb(t.fg)))
            })
            .cursor_pointer()
            .child(arrow)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(crate::ui::clipped(&n.title, room + 1.5, 1)),
            )
            .when_some(full, |d, full| {
                d.tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
            })
            // 有頁就開（資料夾也展開）；開著的那頁或沒有 index 的資料夾只收合、展開
            .on_click(cx.listener(move |r: &mut V, _, _, cx| {
                if folder && (here || !page) {
                    r.toggle(&slug);
                    cx.notify();
                } else if page {
                    r.open(slug.clone(), cx);
                }
            }))
    };
    rows.into_iter().enumerate().map(row).collect()
}

/// 目錄列的：二、三級標題（一級多半跟頁名一樣）
fn toc_items(sections: &[wiki::Section]) -> Vec<(usize, &wiki::Section)> {
    (sections.iter().enumerate())
        .filter(|(_, s)| matches!(s.level, 2 | 3) && !s.title.is_empty())
        .collect()
}

/// 兩個標題以上才有目錄
pub(crate) fn has_toc(sections: &[wiki::Section]) -> bool {
    toc_items(sections).len() >= 2
}

/// 工具列最右邊那顆：收起、打開這頁的目錄。這頁沒有目錄（`has`）按不下去；窄到沒地方放目錄就不畫
pub(crate) fn toc_button<V: 'static>(
    has: bool,
    main_w: f32,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    let shut = split::folded(split::WIKI.key);
    (!shut || main_w >= cols_min(shut)).then(|| {
        split::fold_button(split::WIKI_TOC.key, "這頁的目錄", cx)
            .icon(Lucide::ListTree)
            .disabled(!has)
            .into_any_element()
    })
}

/// 右欄的目錄；兩個標題以上才畫
pub(crate) fn toc<V: Tree>(
    sections: &[wiki::Section],
    t: &Tokens,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    let items = toc_items(sections);
    if !has_toc(sections) {
        return None;
    }
    Some(
        div()
            .id("wiki-toc")
            // 寬度跟著欄：不然捲動區照最長那行撐開，超出欄的部分被直接切掉、看不到「…」
            .w_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex_none()
                    .pl(px(8.))
                    .pb(px(8.))
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child("這頁的目錄"),
            )
            .children(items.into_iter().map(|(i, s)| {
                div()
                    .id(("wiki-toc", i))
                    // 不縮：標題多的時候捲，不是每一列壓扁（字被切掉）
                    .flex_none()
                    .pl(px(if s.level == 3 { 20. } else { 8. }))
                    // 長標題折行，不切掉
                    .pr(px(8.))
                    .py(px(4.))
                    .rounded(px(crate::ui::R))
                    .text_size(tx(13.))
                    .text_color(rgb(t.muted))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(t.hover)).text_color(rgb(t.fg)))
                    .child(s.title.clone())
                    // +1：捲動區第 0 個是頁名
                    .on_click(cx.listener(move |r: &mut V, _, _, cx| {
                        r.jump(i + 1);
                        cx.notify();
                    }))
            }))
            .into_any_element(),
    )
}

/// 頁名最後一段（後端沒給標題時顯示這個）；首頁是空字串
fn leaf(slug: &str) -> &str {
    match slug.trim_matches('/').rsplit('/').next() {
        Some("") | None => "首頁",
        Some(s) => s,
    }
}

impl Root {
    /// Wiki 頁的翻頁鍵（PageDown／PageUp／空白／Home／End）；輸入框裡、⌘K 開著、按著修飾鍵時不接
    pub(crate) fn wiki_key(
        &mut self,
        ev: &gpui_kit::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.wiki_find_key(ev, window, cx) {
            return cx.stop_propagation();
        }
        let k = &ev.keystroke;
        let m = k.modifiers;
        if self.section != crate::Section::Wiki
            || self.palette.is_some()
            || m.control
            || m.platform
            || m.alt
            || crate::ui::typing(window)
        {
            return;
        }
        if self.wiki_local() {
            let v = self.local_view(cx);
            if v.update(cx, |v, cx| v.key(&k.key, m.shift, cx)) {
                cx.stop_propagation();
            }
            return;
        }
        if crate::ui::page_keys(&self.wiki.scroll, &k.key, m.shift) {
            self.wiki.tall.key(&k.key);
            self.wiki_touched();
            cx.notify();
            cx.stop_propagation();
        }
    }

    /// ⌘F、⌘G、⇧⌘G、Esc：找開著的這頁（打字中也算；⌘K 開著、放大看圖時不接）
    fn wiki_find_key(
        &mut self,
        ev: &gpui_kit::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.section != crate::Section::Wiki || self.palette.is_some() {
            return false;
        }
        let Some(key) = find::key(ev, cx) else {
            return false;
        };
        if self.wiki_local() {
            let v = self.local_view(cx);
            return v.update(cx, |v, cx| v.find_key(key, window, cx));
        }
        if self.wiki_page_shown().is_none() {
            return false;
        }
        let w = &mut self.wiki;
        find::on_key(
            key,
            &mut w.find,
            (&w.tall, &w.scroll),
            &self.focus,
            window,
            cx,
        )
    }

    /// 給 Natasha 的 context：開著的那頁（首頁的路徑是空的，後端認 index）
    /// 搜尋結果、複習、閱讀紀錄蓋著時是 None：底下那頁他看不到（#1196）
    pub(crate) fn wiki_slug(&self) -> Option<String> {
        if self.wiki_local() {
            return None;
        }
        self.wiki_page_shown().map(|p| match p.slug.as_str() {
            "" => "index".to_owned(),
            s => s.to_owned(),
        })
    }

    /// 開著的頁就在畫面上（沒被搜尋結果、複習、閱讀紀錄蓋住）
    fn wiki_page_shown(&self) -> Option<&Shown> {
        let w = &self.wiki;
        (w.page.as_ref()).filter(|_| w.hits.now.is_none() && w.panel.is_none())
    }

    /// 畫面上緣是第幾段（頁首算第一段）；捲動區第 0 個是頁首，第 i+1 個是第 i 段
    fn wiki_part(&self) -> usize {
        self.wiki.scroll.top_item().saturating_sub(1)
    }

    /// 給 Natasha 的 wiki.anchor：捲到哪一小節
    pub(crate) fn wiki_place(&self) -> Option<String> {
        let p = self.wiki_page_shown()?;
        wiki_read::place(&p.sections, self.wiki_part())
    }

    /// 給 Natasha 的 wiki.selection：這一頁上選著的字
    pub(crate) fn wiki_picked(&self) -> Option<String> {
        let p = self.wiki_page_shown()?;
        let (slug, text) = self.wiki.picked.as_ref()?;
        (*slug == p.slug).then(|| text.clone())
    }

    /// 記住頁上現在選的字（每次畫都看一次：按全選、用鍵盤選的，元件不通知）；沒選了就清掉
    fn wiki_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slug = (self.wiki_page_shown())
            .filter(|_| self.wiki.picking)
            .map(|p| p.slug.clone());
        self.wiki.picked = slug.and_then(|slug| {
            let text = TextSelection::selected_text(window, cx);
            (!text.trim().is_empty()).then_some((slug, text))
        });
    }

    /// 選的字送出去了、或改在別的地方選字：不再帶
    pub(crate) fn wiki_unpick(&mut self) {
        self.wiki.picking = false;
        self.wiki.picked = None;
        self.ask_pick = None;
    }

    /// 給 Natasha 的 visible：搜尋結果的標題、蓋在上面的複習和閱讀紀錄，首頁是左欄探索樹看得到的列
    pub(crate) fn wiki_visible(&self) -> Vec<String> {
        let w = &self.wiki;
        if let Some((q, hits)) = &w.hits.now {
            let hits = hits.iter().take(VISIBLE_MAX - 1);
            return std::iter::once(format!("Wiki 搜尋「{q}」"))
                .chain(hits.map(|h| h.label().to_owned()))
                .collect();
        }
        if let Some(p) = w.panel {
            return self.wiki_panel_seen(p);
        }
        if split::folded(split::WIKI.key)
            || !self.wiki_page_shown().is_some_and(|p| p.slug.is_empty())
        {
            return Vec::new();
        }
        (wiki::tree_rows(&w.tree, &w.open).into_iter())
            .take(VISIBLE_MAX)
            .map(|(_, n)| n.title.clone())
            .collect()
    }

    pub(crate) fn wiki_unloaded(&self) -> bool {
        // 上次開不了（斷網）的也算，再進來就重試
        self.wiki.page.is_none() && self.wiki.note.as_ref().is_none_or(|n| n != LOADING)
    }

    /// 切到「這台電腦」：還在路上的那頁不等了（回來才不會又切回家裡），念稿停下
    pub(crate) fn wiki_drop(&mut self) {
        self.wiki_hush();
        self.wiki.seq += 1;
        self.wiki.note = None;
        self.wiki_unpick();
    }

    /// 登出、金鑰失效：全部清掉，搜尋框也重建（下一個登入的人看不到搜過什麼）
    pub(crate) fn wiki_reset(&mut self) {
        self.wiki_hush();
        self.wiki.speaker = None;
        let w = &mut self.wiki;
        w.query = None;
        w._query_sub = None;
        w.page = None;
        w.find = None;
        w.find_seed = None;
        w.tall.find_close();
        w.note = None;
        w.trail.clear();
        w.spots.clear();
        w.back = None;
        w.hits = Default::default();
        w.panel = None;
        w.read = Default::default();
        w.seq += 1;
        w.charts.clear();
        w.index = None;
        w.tree = Default::default();
        w.index_loading = false;
        w.index_note = None;
        w.open.clear();
        w.imgs = Default::default();
        w.img_seq += 1;
        w.peeked = Default::default();
        w.picking = false;
        w.picked = None;
        // 標題、tags 是登入才看得到的，跟金鑰一起清
        if let Some(p) = old_index() {
            let _ = std::fs::remove_file(p);
        }
    }

    /// 探索樹：第一次開 Wiki 時先放上次存的，再問 /knowledge/wiki/tree 有沒有變（沒變不重抓）
    pub(crate) fn wiki_load_index(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        // 等太久的不等了：換頁、再試一次時再拿一次
        let old = self.old.contains_key("wiki-tree");
        if (self.wiki.index.is_some() && !old)
            || (self.wiki.index_loading && !self.waits.late("wiki-tree"))
        {
            return;
        }
        let n = self.wait("wiki-tree", cx);
        self.wiki.index_loading = true;
        self.wiki.index_note = None;
        cx.spawn(async move |this, cx| {
            let get = |a: &Client| {
                a.wiki_index().map(|i| {
                    let tree = wiki::site_tree(&i.pages);
                    (Arc::new(i), Arc::new(tree))
                })
            };
            if !old {
                late::show_last(&this, cx, &api, "wiki-tree", n, get, Self::put_index).await;
            }
            let a = api.clone();
            let res = (cx.background_executor())
                .spawn(async move { get(&a) })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || !r.newest("wiki-tree", n) {
                    return;
                }
                r.wiki.index_loading = false;
                match res {
                    Ok(got) => {
                        r.old.remove("wiki-tree");
                        r.put_index(got, cx);
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => {
                        if !r.old_kept("wiki-tree", &e) {
                            r.wiki.index_note = Some(format!("拿不到分類：{e}").into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn put_index(&mut self, (i, t): (Arc<wiki::Index>, Arc<Vec<Node>>), cx: &mut Context<Self>) {
        self.wiki.index = Some(i);
        self.wiki.tree = t;
        // 頁比樹先到：圖是照 slug 猜的資料夾拿的，現在有原稿路徑了再拿一次
        let missed = |i: &gpui_kit::Image| i.bytes() == wiki::NO_IMAGE.as_bytes();
        if self.wiki.page.is_some()
            && (self.wiki.imgs.is_empty() || self.wiki.imgs.values().any(|i| missed(i)))
        {
            self.wiki_images(cx);
        }
    }

    /// 新的請求：前一個的回應丟掉
    fn wiki_begin(&mut self, again: Again, cx: &mut Context<Self>) -> u64 {
        self.wait("wiki", cx);
        let w = &mut self.wiki;
        w.again = again;
        w.seq += 1;
        w.note = Some(LOADING.into());
        cx.notify();
        w.seq
    }

    /// 「再試一次」：剛剛那件再做一次。接著讀的那段留著
    fn wiki_again(&mut self, cx: &mut Context<Self>) {
        self.wiki_load_index(cx);
        match self.wiki.again.clone() {
            Again::Start => self.wiki_start(cx),
            Again::Search => self.wiki_search(cx),
            // 返回沒開成的再返回一次，捲到上次那裡；點連結沒開成的照樣把現在這頁放進返回清單
            Again::Page(slug, back) => {
                let pos = self.wiki.read.resume.take();
                if back {
                    self.wiki.trail.pop_if(|s| *s == slug); // 開不了時放回去的
                    self.wiki_return(slug, cx);
                } else {
                    self.open_wiki(slug, true, cx);
                }
                self.wiki.read.resume = pos;
            }
        }
    }

    /// 回應回來：不是最新的請求、已經登出就丟掉；401 走登入過期；其他錯誤寫在說明。Ok 才回 Some
    fn wiki_done<T>(
        &mut self,
        seq: u64,
        res: Result<T, ApiError>,
        bad: impl FnOnce(&ApiError) -> String,
    ) -> Option<T> {
        if self.api.is_none() || self.wiki.seq != seq {
            return None;
        }
        match res {
            Err(ApiError::Unauthorized) => {
                self.expired();
                None
            }
            Err(e) => {
                self.wiki.note = Some(bad(&e).into());
                None
            }
            Ok(v) => {
                self.wiki.note = None;
                Some(v)
            }
        }
    }

    /// 開著哪頁、上緣附近那一段（關 App 時記）
    pub(crate) fn wiki_at(&self) -> Option<(String, Option<String>)> {
        let p = self.wiki.page.as_ref()?;
        Some((p.slug.clone(), self.wiki_anchor(p).map(str::to_owned)))
    }

    pub(crate) fn wiki_trail(&self) -> &[String] {
        &self.wiki.trail
    }

    /// 返回清單裡每頁離開時看到哪
    pub(crate) fn wiki_spots(&self) -> Vec<(String, usize, f32)> {
        let w = &self.wiki;
        (w.trail.iter())
            .filter_map(|s| w.spots.get(s).map(|(i, y)| (s.clone(), *i, f32::from(*y))))
            .collect()
    }

    /// 開 App：回到上次那頁那段，返回也照舊；那頁不在了就開首頁
    pub(crate) fn wiki_back_to(
        &mut self,
        path: String,
        anchor: Option<String>,
        (trail, spots): (Vec<String>, Vec<(String, usize, f32)>),
        cx: &mut Context<Self>,
    ) {
        self.open_wiki(path.clone(), false, cx);
        self.wiki.trail = trail;
        self.wiki.spots = (spots.into_iter())
            .map(|(s, i, y)| (s, (i, px(y))))
            .collect();
        self.wiki.hits = Default::default();
        self.wiki_resume(nook_core::wiki_read::Position { path, anchor });
    }

    /// 開一頁（空的是首頁）；push：現在這頁放進返回的清單
    pub(crate) fn open_wiki(&mut self, slug: String, push: bool, cx: &mut Context<Self>) {
        self.open_wiki_with(slug, push, None, cx);
    }

    /// 開一頁並捲到那一節；沒說哪節、對不到就在最上面
    pub(crate) fn open_wiki_at(
        &mut self,
        slug: String,
        anchor: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open_wiki(slug, true, cx);
        self.wiki.read.aim = anchor;
    }

    /// `got` 是已經拿到的這頁（剛進 Wiki 時跟「上次讀到哪」一起拿的），沒有就現在拿
    fn open_wiki_with(
        &mut self,
        slug: String,
        push: bool,
        got: Option<Result<wiki::Page, ApiError>>,
        cx: &mut Context<Self>,
    ) {
        let Some(api) = self.api.clone() else { return };
        // 開的是家裡的頁：正看著「這台電腦」就切回來
        self.local_off();
        self.wiki_hush();
        let (over, left) = (self.wiki.hits.now.is_some(), self.wiki.hits.left());
        if push && !left {
            if let Some(cur) = self.wiki.page.as_ref().filter(|p| p.slug != slug) {
                let s = cur.slug.clone();
                // 還沒開好又點別的：現在這頁已經在最後，不放兩次
                if self.wiki.trail.last() != Some(&s) {
                    match self.wiki.tall.spot(&self.wiki.scroll) {
                        Some(at) => self.wiki.spots.insert(s.clone(), at),
                        None => self.wiki.spots.remove(&s),
                    };
                    self.wiki.trail.push(s);
                }
            }
        }
        self.wiki.back = None;
        if !slug.is_empty() {
            let title = self
                .wiki_titles()
                .find(|(s, _)| *s == slug)
                .map(|(_, t)| t.to_owned());
            let p = crate::palette::Pick::wiki(&slug, title.as_deref().unwrap_or(""));
            self.palette_seen(p);
        }
        self.wiki.hits.open(push, self.wiki.trail.len());
        self.wiki.panel = None;
        self.wiki.find_seed = None;
        self.wiki_leave_resume();
        self.wiki_load_index(cx);
        self.wiki_load_read(cx);
        let seq = self.wiki_begin(Again::Page(slug.clone(), false), cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    got.unwrap_or_else(|| api.wiki_page(&slug)).map(|p| {
                        let (tags, date, checked) = (p.tags(), p.date(), p.checked());
                        let origin = nook_core::wiki_sources::origin(&p.frontmatter);
                        let minutes = p
                            .minutes
                            .unwrap_or_else(|| wiki::reading_minutes(&p.markdown));
                        // 句子旁的 ↗ 先換成連結，prepare 會把剩下的 HTML 拿掉
                        let md = wiki_read::quote_links(&p.markdown);
                        let (md, figs, maths) = wiki::prepare(&md, &p.targets, &p.audio);
                        let md = wiki::with_tries(&md, &p.headings, &p.tries);
                        let sections = wiki::sections(&md);
                        Shown {
                            anchors: wiki_read::anchors(&sections, &p.headings),
                            sections,
                            maths: Maths::new(maths),
                            figs: Figs::new(figs),
                            title: if p.title.is_empty() {
                                "Wiki".into()
                            } else {
                                p.title.into()
                            },
                            slug: p.slug,
                            backlinks: p.backlinks,
                            titles: p.titles,
                            tags,
                            date,
                            checked,
                            minutes,
                            origin,
                            origin_open: false,
                            depth: p.depth,
                            missed_open: false,
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |root, cx| {
                if root.wiki_resume_gone(seq, &res) {
                    root.open_wiki(String::new(), false, cx);
                } else if let Some(page) = root.wiki_done(seq, res, wiki::page_note) {
                    root.wiki.charts.clear();
                    if let Some(old) = root.wiki.page.as_ref().map(|p| p.slug.clone()) {
                        root.wiki_follow(old, &page.slug, cx);
                    }
                    // 探索樹展開到這頁（資料夾頁自己也展開）
                    let w = &mut root.wiki;
                    w.open.extend(wiki::ancestors(&page.slug));
                    w.open.insert(page.slug.clone());
                    if w.page.as_ref().is_none_or(|p| p.slug != page.slug) {
                        w.tall.find_close();
                    }
                    w.tall.set(&page.sections);
                    w.peeked = Default::default();
                    w.page = Some(page);
                    root.wiki_unpick();
                    root.wiki.scroll.set_offset(Default::default());
                    root.wiki_images(cx);
                    root.wiki_opened(cx);
                } else if root.wiki.seq == seq {
                    // 開不了、還在原來那頁：返回的清單也回到點之前（不然按返回又開同一頁、或少一頁）
                    let w = &mut root.wiki;
                    w.trail.extend(w.back.take());
                    if w.page
                        .as_ref()
                        .is_some_and(|p| w.trail.last() == Some(&p.slug))
                    {
                        w.trail.pop();
                    }
                    if over {
                        w.hits.failed(left);
                        w.find_seed = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 開著的那頁的站內圖：背景一張張拿（限張數、大小），全部回來再畫；拿不到的在原位寫一句
    fn wiki_images(&mut self, cx: &mut Context<Self>) {
        let w = &mut self.wiki;
        w.img_seq += 1;
        w.imgs = Default::default();
        let (Some(api), Some(p)) = (self.api.clone(), w.page.as_ref()) else {
            return;
        };
        // 原稿的資料夾（大小寫照原稿）；樹還沒到先用 slug 的上一層
        let file = w
            .index
            .as_ref()
            .and_then(|i| i.pages.get(&p.slug))
            .map(|e| e.file.as_str())
            .filter(|f| !f.is_empty())
            .unwrap_or(&p.slug);
        let dir = file.rsplit_once('/').map_or("", |(d, _)| d).to_owned();
        let md: String = p.sections.iter().map(|s| s.md.as_str()).collect();
        let list = wiki::images(&md, &dir);
        if list.is_empty() {
            return;
        }
        let seq = w.img_seq;
        // 樹還沒到，資料夾是猜的：先不說拿不到，樹到了 put_index 會再拿一次
        let sure = w.index.is_some();
        cx.spawn(async move |this, cx| {
            let a = api.clone();
            let (got, auth) = cx
                .background_executor()
                .spawn(async move {
                    let mut got = std::collections::HashMap::new();
                    for (url, path) in list {
                        let b = match a.wiki_image(&path) {
                            Ok(b) => image_format(&b).map(|f| (f, b)),
                            Err(ApiError::Unauthorized) => return (got, true),
                            Err(_) => None,
                        };
                        let none = || (gpui_kit::ImageFormat::Svg, wiki::NO_IMAGE.into());
                        if let Some((f, b)) = b.or_else(|| sure.then(none)) {
                            got.insert(url, Arc::new(gpui_kit::Image::from_bytes(f, b)));
                        }
                    }
                    (got, false)
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || r.wiki.img_seq != seq {
                    return;
                }
                if auth {
                    r.expired();
                } else {
                    r.wiki.imgs = Arc::new(got);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 返回一層（同手機）：蓋著的複習、搜尋結果 → 頁面，從結果點開的頁 → 那份結果，其他 → 上一頁
    fn wiki_back(&mut self, cx: &mut Context<Self>) {
        let w = &mut self.wiki;
        if w.panel.take().is_some() || w.hits.back(w.trail.len()) {
            w.find_seed = None;
            self.wiki_drop();
            if self.wiki.page.is_none() && self.wiki.hits.now.is_none() {
                self.wiki_start(cx);
            }
            return cx.notify();
        }
        if let Some(s) = self.wiki.trail.pop() {
            self.wiki_return(s, cx);
        }
    }

    /// 開返回清單拿出來的那頁，捲到離開時那裡
    fn wiki_return(&mut self, slug: String, cx: &mut Context<Self>) {
        self.open_wiki(slug.clone(), false, cx);
        self.wiki.again = Again::Page(slug.clone(), true);
        self.wiki.read.back = self.wiki.spots.get(&slug).copied();
        self.wiki.back = Some(slug);
    }

    fn wiki_search(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(q) = self.wiki.query.as_ref().map(|q| q.read(cx).value()) else {
            return;
        };
        if q.trim().is_empty() {
            self.wiki.hits.now = None;
            cx.notify();
            return;
        }
        let seq = self.wiki_begin(Again::Search, cx);
        let text = q.to_string();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { api.wiki_search(&text) })
                .await;
            let _ = this.update(cx, |root, cx| {
                if let Some(hits) = root.wiki_done(seq, res, |e| format!("搜尋不到：{e}")) {
                    root.wiki.hits.put(q, hits);
                    root.wiki.panel = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 頁面裡的連結：↗ 開原書到那句；wiki: 開那頁；https 交給系統瀏覽器；其他（頁內 #、相對路徑）不理
    pub(crate) fn wiki_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if audio::playable(url) {
            self.wiki_play(url.to_owned(), cx);
        } else if let Some(q) = wiki_read::link_quote(url) {
            self.wiki_open_quote(q, cx);
        } else if let Some(id) = wiki::try_id(url) {
            self.go(crate::Section::Chip, cx);
            self.chip_try(id, cx);
        } else if let Some(slug) = wiki::link_slug(url) {
            self.open_wiki(slug.to_owned(), true, cx);
        } else if url
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        {
            cx.open_url(url);
        }
    }

    /// 朗讀：背景拿檔、解碼，回來還是同一把金鑰、最後點的那個才播
    pub(crate) fn wiki_play(&mut self, link: String, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let w = &mut self.wiki;
        w.speaker
            .get_or_insert_with(|| crate::voice::speaker(api.clone()))
            .stop();
        w.play_seq += 1;
        w.say_err = None;
        let seq = w.play_seq;
        cx.spawn(async move |this, cx| {
            let (a, l) = (api.clone(), link.clone());
            let got = cx
                .background_executor()
                .spawn(async move {
                    audio::fetch(&a, &l)
                        .unwrap_or_else(|| Err(ApiError::Parse("不是能播的連結".into())))
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                if !r.same_api(&api) || r.wiki.play_seq != seq {
                    return;
                }
                match got {
                    Ok((rate, pcm)) => {
                        r.wiki_wave_set(&link, rate, &pcm, cx);
                        if let Some(s) = &r.wiki.speaker {
                            s.play(rate, pcm);
                        }
                    }
                    Err(ApiError::Unauthorized) => r.expired(),
                    Err(e) => {
                        r.wiki.wave = None;
                        r.wiki.say_err = Some((link, format!("播不了：{e}").into()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 換頁、登出：停朗讀，還沒回來的也不播
    fn wiki_hush(&mut self) {
        self.wiki.play_seq += 1;
        self.wiki.say_err = None;
        self.wiki.wave = None;
        if let Some(s) = &self.wiki.speaker {
            s.stop();
        }
    }

    /// 整站的頁（slug、標題）給 ⌘K 比對；索引還沒拿到是空的
    /// 整站頁裡這個 slug 的標題（還沒拿到整站就是 None）
    pub(crate) fn wiki_title_of(&self, slug: &str) -> Option<String> {
        (self.wiki.index.iter())
            .find_map(|i| i.pages.get(slug))
            .map(|e| e.title.clone())
            // 目錄不列的頁（英語聽力）：開著的話用它自己的標題
            .or_else(|| {
                let p = self.wiki.page.as_ref().filter(|p| p.slug == slug)?;
                Some(p.title.to_string())
            })
    }

    pub(crate) fn wiki_titles(&self) -> impl Iterator<Item = (&str, &str)> {
        self.wiki
            .index
            .iter()
            .flat_map(|i| i.pages.iter())
            .map(|(s, e)| (s.as_str(), e.title.as_str()))
    }

    /// ⌘K 的「在 Wiki 全文搜」：填進搜尋框再搜（同按 Enter）
    pub(crate) fn wiki_search_for(
        &mut self,
        q: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.wiki_query(window, cx);
        input.update(cx, |s, cx| s.set_value(q, window, cx));
        self.wiki_search(cx);
    }

    /// 搜尋框第一次畫時建（要 window）
    fn wiki_query(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(q) = &self.wiki.query {
            return q.clone();
        }
        let q = cx.new(|cx| InputState::new(window, cx).placeholder("搜尋 Wiki"));
        let sub = cx.subscribe_in(&q, window, |root, _, ev: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                root.wiki_search(cx);
            }
        });
        self.wiki.query = Some(q.clone());
        self.wiki._query_sub = Some(sub);
        q
    }

    /// 內文字級調大、調小一格，存在這台
    fn wiki_zoom(&mut self, up: bool, cx: &mut Context<Self>) {
        let cur = self.wiki.scale.unwrap_or(100);
        let n = if up {
            (cur + SCALE_STEP).min(SCALE_MAX)
        } else {
            cur.saturating_sub(SCALE_STEP).max(SCALE_MIN)
        };
        self.wiki.scale = Some(n);
        save_scale(n);
        cx.notify();
    }

    /// 標題列右邊：返回、首頁、搜尋框、字級、複習、閱讀紀錄
    pub(crate) fn wiki_bar(
        &mut self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.wiki_start_tick(window, cx);
        self.wiki_pick(window, cx);
        if self.wiki_page_shown().is_some() && self.wiki.note.is_none() {
            if let Some(q) = self.wiki.find_seed.take() {
                let w = &mut self.wiki;
                find::seed(&mut w.find, &w.tall, &q, &self.focus, window, cx);
            }
        }
        let q = self.wiki_query(window, cx);
        let [review, reading] = self.wiki_read_bar(cx);
        let w = &self.wiki;
        let can_back = !w.trail.is_empty() || w.panel.is_some() || w.hits.can_back(w.trail.len());
        let scale = *self.wiki.scale.get_or_insert_with(load_scale);
        let zoom = |id: &'static str, icon, tip: &'static str, up: bool, can: bool| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(Icon::new(icon))
                .tooltip(tip)
                .accessibility_label(tip)
                .disabled(!can)
                .on_click(cx.listener(move |r, _, _, cx| r.wiki_zoom(up, cx)))
        };
        // 很窄時不放字級：不然右邊那幾顆被擠出去
        let sizes = (self.view_w >= 640.).then(|| {
            // 三個是一組，放同一個凹槽
            ui::well(t)
                .child(zoom(
                    "wiki-smaller",
                    IconName::Minus,
                    "字小一點",
                    false,
                    scale > SCALE_MIN,
                ))
                .child(
                    div()
                        .w(px(38.))
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .text_center()
                        .child(format!("{scale}%")),
                )
                .child(zoom(
                    "wiki-bigger",
                    IconName::Plus,
                    "字大一點",
                    true,
                    scale < SCALE_MAX,
                ))
                .into_any_element()
        });
        let mut bar = vec![
            split::fold_button(split::WIKI.key, "分類", cx).into_any_element(),
            Button::new("wiki-back")
                .ghost()
                .small()
                .icon(IconName::ArrowLeft)
                .tooltip("上一頁")
                .disabled(!can_back)
                .on_click(cx.listener(|r, _, _, cx| r.wiki_back(cx)))
                .into_any_element(),
            Button::new("wiki-home")
                .ghost()
                .small()
                .icon(Lucide::House)
                .tooltip("Wiki 首頁")
                .accessibility_label("Wiki 首頁")
                .on_click(cx.listener(|r, _, _, cx| r.open_wiki(String::new(), true, cx)))
                .into_any_element(),
            div().flex_1().into_any_element(),
            div()
                // 窄視窗先縮搜尋框，右邊的字級、複習、閱讀紀錄才不會被擠出去
                .w(px(240.))
                .min_w(px(72.))
                .child(
                    Input::new(&q)
                        .small()
                        .h(px(30.))
                        .prefix(Icon::new(IconName::Search).small()),
                )
                .into_any_element(),
        ];
        bar.extend(sizes);
        bar.extend([review, reading]);
        let has = self.wiki_page_shown().is_some_and(|p| has_toc(&p.sections));
        bar.extend(toc_button(has, self.main_w, cx));
        bar
    }

    /// 頁上面那一句：在拿、等太久、拿不到（後兩種可以再試一次）、念稿的錯
    fn wiki_note(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        let w = &self.wiki;
        let line = |n: SharedString| div().text_size(tx(13.)).text_color(rgb(t.muted)).child(n);
        let Some(n) = w.note.clone() else {
            return w.say_err.as_ref().map(|(_, n)| line(n.clone()));
        };
        if n == LOADING {
            let late = self.late("wiki", t, cx, Self::wiki_again);
            // 底下已經放著灰塊，不用再寫一行
            if late.is_none() && w.page.is_none() && w.hits.now.is_none() && w.panel.is_none() {
                return None;
            }
            return Some(late.map_or_else(|| line(n), |d| d.text_size(tx(13.))));
        }
        let bad = BAD.iter().any(|b| n.starts_with(b));
        Some(line(n).when(bad, |d| {
            d.flex()
                .items_center()
                .gap(px(12.))
                .child(late::retry("wiki", cx, Self::wiki_again))
        }))
    }

    /// 一頁都還沒開成就拿不到：中間說一次、給「再試一次」（跟館藏、影音一樣），不在上面和左欄各說一次
    fn wiki_gone(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let w = &self.wiki;
        if w.page.is_some() || w.hits.now.is_some() || w.panel.is_some() {
            return None;
        }
        let (what, why) = gone(w.note.as_ref()?)?;
        Some(
            ui::empty(Lucide::CloudOff, what, why.map(Into::into), t)
                .child(late::retry("wiki", cx, Self::wiki_again))
                .into_any_element(),
        )
    }

    pub(crate) fn wiki_view(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        if self.wiki_local() {
            // local_prepare 在畫之前建好了
            return div()
                .flex_1()
                .min_h_0()
                .children(self.local.view())
                .into_any_element();
        }
        if self.api.is_none() {
            return self.shelf_view(t, cx);
        }
        let w = &self.wiki;
        let shut = split::folded(split::WIKI.key);
        let gone = self.wiki_gone(t, cx);
        let note = gone.is_none().then(|| self.wiki_note(t, cx)).flatten();
        let tree = (!shut && (gone.is_none() || !w.tree.is_empty())).then(|| self.wiki_tree(t, cx));
        let (mut toc, mut strip, mut finding) = (None, None, None);
        let body = if let Some(g) = gone {
            g
        } else if let Some((q, hits)) = &w.hits.now {
            self.wiki_hits(q, hits, t, cx)
        } else if let Some(p) = w.panel {
            self.wiki_panel_view(p, t, cx)
        } else if let Some(p) = &w.page {
            toc = (!split::folded(split::WIKI_TOC.key))
                .then(|| self::toc(&p.sections, t, cx))
                .flatten();
            strip = self.wiki_strip(p, t, cx);
            finding = find::row(&self.wiki.find, &self.wiki.tall);
            self.wiki_page_view(p, t, cx)
        } else if w.note.as_ref().is_some_and(|n| n == LOADING) {
            // 第一頁還沒拿到：先放字的樣子
            (ui::bones(9).pt(px(16.)).max_w(px(640.))).into_any_element()
        } else {
            div().into_any_element()
        };
        // 正文優先：放不下三欄時，這頁的目錄接在左欄的樹下面
        let (left_toc, right_toc) = if self.main_w < cols_min(shut) {
            (toc, None)
        } else {
            (None, toc)
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            // 動一下就算還在讀（閱讀時間、接回的位置）
            .capture_any_mouse_down(cx.listener(|r, _, _, _| r.wiki_touched()))
            .on_scroll(cx.listener(|r, _, _, _| r.wiki_touched()))
            .capture_key_down(cx.listener(|r, _, _, _| r.wiki_touched()))
            .children(note)
            .child(
                self.wiki_cols(cx).lay(
                    tree,
                    left_toc,
                    (div().flex().flex_col())
                        .children(strip)
                        .children(finding)
                        .child(body)
                        .children(self.wiki_wave_view(t, cx)),
                    right_toc,
                    t,
                ),
            )
            .into_any_element()
    }

    /// 左欄的探索樹：照資料夾分類，展開的才畫；開著的那頁標出來
    fn wiki_tree(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let w = &self.wiki;
        let cur = w.page.as_ref().map(|p| p.slug.as_str());
        let (note, again) = if self.old.contains_key("wiki-tree") {
            let say = self.old_say("wiki-tree");
            (say.clone(), say.is_some())
        } else if w.index_loading {
            (Some("載入分類中…".into()), self.waits.late("wiki-tree"))
        } else {
            (w.index_note.clone(), w.index_note.is_some())
        };
        // 頁那邊已經有「再試一次」就不放第二顆，按那顆分類也重拿
        let again = (again && w.note.is_none())
            .then(|| late::retry("wiki-tree", cx, Self::wiki_load_index));
        w.tree_at.w.set(self.wiki_cols(cx).tree);
        let list = tree_list(&w.tree, cur, &w.open, note, &w.tree_at, t, cx);
        match again {
            Some(b) => div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(8.))
                .child(list)
                .child(b)
                .into_any_element(),
            None => list,
        }
    }

    fn wiki_toggle(&mut self, slug: &str) {
        let open = &mut self.wiki.open;
        if !open.remove(slug) {
            open.insert(slug.to_owned());
        }
    }

    fn wiki_page_view(&self, p: &Shown, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        self.wiki_hold(cx);
        let me = cx.entity().downgrade();
        // 字級只放大內文（頁首、目錄、反向連結不變）；行寬一直用滿中間那欄（站長 12/26）
        let zoom = self.wiki.scale.unwrap_or(100) as f32 / 100.;
        let peeks = self.api.clone().map(|api| {
            Peeks::new(self.wiki.peeked.clone(), move |slug| {
                api.wiki_page(slug).ok().map(|p| wiki::Peek::new(&p))
            })
        });
        let backlinks = (!p.backlinks.is_empty()).then(|| {
            div()
                .w_full()
                .mt(px(48.))
                .child(
                    div()
                        .pb(px(8.))
                        .text_size(tx(12.))
                        .text_color(rgb(t.muted))
                        .child(format!("連到這頁的 {}", p.backlinks.len())),
                )
                .child(div().flex().flex_wrap().gap(px(8.)).children(
                    p.backlinks.iter().enumerate().map(|(i, s)| {
                        let (slug, peek) = (s.clone(), s.clone());
                        div()
                            .id(("wiki-back", i))
                            .when_some(peeks.clone(), |d, p| {
                                d.tooltip(move |_, cx| p.chip(&peek, cx))
                            })
                            .px(px(12.))
                            .py(px(4.))
                            .rounded(px(8.))
                            .bg(rgb(t.hover))
                            .text_size(tx(13.))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(t.sel)))
                            .child(
                                p.titles
                                    .get(s)
                                    .cloned()
                                    .unwrap_or_else(|| leaf(s).to_owned()),
                            )
                            .on_click(
                                cx.listener(move |r, _, _, cx| r.open_wiki(slug.clone(), true, cx)),
                            )
                    }),
                ))
        });
        // 頁首（麵包屑、頁名）算一個，目錄的 +1 才對得上
        let head = div()
            .w_full()
            .pb(px(24.))
            .children(self.wiki_crumbs(p, t, cx))
            .child(
                div()
                    .text_size(tx(28.))
                    .line_height(tx(38.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(p.title.clone()),
            )
            .child(self.wiki_props(p, t, cx))
            .children(self.wiki_prereqs(p, t, cx));
        let body = Body {
            figs: &p.figs,
            maths: &p.maths,
            imgs: &self.wiki.imgs,
            charts: &self.wiki.charts,
            zoom,
            link: Arc::new(move |url, cx| {
                let _ = me.update(cx, |r, cx| r.wiki_link(&url, cx));
            }),
            peeks,
        };
        let tail = backlinks.map(IntoElement::into_any_element);
        div()
            .flex_1()
            .min_h_0()
            .capture_any_mouse_down(cx.listener(|r, e: &MouseDownEvent, _, _| {
                r.wiki.picking = true;
                r.ask_pick_down(askpick::From::Wiki, e);
            }))
            .child(body.view(
                "wiki-page",
                (&self.wiki.scroll, &self.wiki.tall),
                head.into_any_element(),
                tail.into_iter().collect(),
                t,
            ))
            .into_any_element()
    }

    /// 頁首的麵包屑：首頁、遊戲…一路到上一層（這頁就在下面的大標題，不重複；首頁不畫）。每段用那個資料夾 index 頁的標題，
    /// 沒有就用連結的標題、再沒有用那段 slug；資料夾有 index 頁（樹裡有）才能點
    fn wiki_crumbs(&self, p: &Shown, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        if p.slug.is_empty() {
            return None;
        }
        let pages = self.wiki.index.as_ref().map(|i| &i.pages);
        let mut items: Vec<(Option<String>, String)> = vec![(Some(String::new()), "首頁".into())];
        items.extend(wiki::ancestors(&p.slug).into_iter().map(|a| {
            let e = pages.and_then(|ps| ps.get(&a));
            let title = e
                .map(|e| e.title.clone())
                .or_else(|| p.titles.get(&a).cloned())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| leaf(&a).to_owned());
            (e.map(|_| a), title)
        }));
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .pb(px(8.))
                .text_size(tx(13.))
                .text_color(rgb(t.muted))
                .children(items.into_iter().enumerate().map(|(i, (link, title))| {
                    let seg = div().id(("wiki-crumb", i)).child(title);
                    let seg = match link {
                        Some(slug) => seg
                            .cursor_pointer()
                            .hover(|d| d.text_color(rgb(t.fg)))
                            .on_click(
                                cx.listener(move |r, _, _, cx| r.open_wiki(slug.clone(), true, cx)),
                            ),
                        None => seg,
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .when(i > 0, |d| {
                            d.child(Icon::new(IconName::ChevronRight).size(px(12.)))
                        })
                        .child(seg)
                }))
                .into_any_element(),
        )
    }

    /// 頁名下面：日期、閱讀時間（同網頁 Quartz 的 content-meta）和 tags（note-properties）。
    /// tags、閱讀時間有樹就用樹的（跟網頁同一份），沒有用 /page 的
    fn wiki_props(&self, p: &Shown, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        // 首頁是 App 自己組的，樹上那筆是後端的整站索引
        let e = (self.wiki.index.as_ref())
            .and_then(|i| i.pages.get(&p.slug))
            .filter(|_| !p.slug.is_empty());
        let minutes = e.map_or(p.minutes, |e| e.minutes);
        let tags = e
            .map(|e| &e.tags)
            .filter(|t| !t.is_empty())
            .unwrap_or(&p.tags);
        let meta: Vec<String> = p
            .date
            .iter()
            .cloned()
            .chain((minutes > 0).then(|| format!("閱讀時間約 {minutes} 分鐘")))
            .chain(p.checked.clone())
            .chain(p.depth.as_ref().and_then(|d| d.line()))
            .collect();
        div()
            .pt(px(8.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(4.))
            .text_size(tx(13.))
            .text_color(rgb(t.muted))
            .when(!meta.is_empty(), |d| {
                d.child(div().max_w_full().child(meta.join(" · ")))
            })
            .children(tags.iter().map(|tag| format!("#{tag}")))
            .child(
                // 按下去不清掉選的字，點的時候才讀得到（選了講選的，沒選講這段）
                div().keep_text_selection("wiki-explain").child(
                    Button::new("wiki-explain")
                        .ghost()
                        .small()
                        .icon(Lucide::MessageCircle)
                        .label("請 Natasha 講解")
                        .tooltip("選了字講選的那段，沒選講畫面上這一段")
                        .on_click(cx.listener(|r, _, window, cx| {
                            let sel = TextSelection::selected_text(window, cx);
                            r.natasha_explain_wiki(sel, cx);
                        })),
                ),
            )
            .children(
                p.origin
                    .as_ref()
                    .map(|o| self.wiki_origin(o, p.origin_open, t, cx)),
            )
            .children(
                p.depth
                    .as_ref()
                    .and_then(|d| Self::wiki_missed(d, p.missed_open, cx)),
            )
            .into_any_element()
    }

    /// 驗收答不出的題：點了在下面列出來。題目是別人寫的，照純文字畫
    fn wiki_missed(d: &wiki::Depth, open: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let btn = Button::new("wiki-missed")
            .ghost()
            .small()
            .icon(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .label(d.missed_label()?)
            .tooltip("另一位編纂只看這頁來答題，這幾題頁上找不到答案")
            .on_click(cx.listener(|r, _, _, cx| {
                if let Some(p) = r.wiki.page.as_mut() {
                    p.missed_open = !p.missed_open;
                    cx.notify();
                }
            }));
        let rows = d.missed.iter().filter(|_| open);
        Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().flex().child(btn))
                .children(rows.map(|q| div().pl(px(12.)).child(format!("· {q}"))))
                .into_any_element(),
        )
    }

    /// 「請 Natasha 講解」要問的話和給她看的字：選了字就是選的字，沒選是捲到最上面那段（頁首算第一段）
    pub(crate) fn wiki_explain(&self, selected: String) -> Option<(String, String)> {
        let p = self.wiki.page.as_ref()?;
        let selected = selected.trim();
        if !selected.is_empty() {
            return Some((
                wiki_read::explain_ask(&p.title, None, true),
                selected.to_owned(),
            ));
        }
        let sec = p.sections.get(self.wiki_part()).or(p.sections.last());
        let ask = wiki_read::explain_ask(&p.title, sec.map(|s| s.title.as_str()), false);
        Some((
            ask,
            sec.map(|s| wiki_read::explain_text(&s.md))
                .unwrap_or_default(),
        ))
    }

    /// 「原始碼」「原網頁」：只讀了一個就直接開，多個點了在下面列出來挑
    fn wiki_origin(
        &self,
        o: &nook_core::wiki_sources::Origin,
        open: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let one = (o.links.len() == 1).then(|| o.links[0].1.clone());
        let btn = Button::new("wiki-origin")
            .ghost()
            .small()
            .icon(IconName::ExternalLink)
            .label(o.label.clone())
            .tooltip(o.help)
            .on_click(cx.listener(move |r, _, _, cx| match &one {
                Some(url) => cx.open_url(url),
                None => {
                    if let Some(p) = r.wiki.page.as_mut() {
                        p.origin_open = !p.origin_open;
                        cx.notify();
                    }
                }
            }));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(2.))
            // flex：不然鈕撐滿整行、字跑到中間
            .child(div().flex().child(btn))
            .when(open && o.links.len() > 1, |d| {
                d.children(o.links.iter().enumerate().map(|(i, (label, url))| {
                    let url = url.clone();
                    div()
                        .id(("wiki-origin-link", i))
                        .pl(px(12.))
                        .text_color(rgb(t.accent))
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .child(label.clone())
                        .on_click(move |_, _, cx| cx.open_url(&url))
                }))
            })
            .into_any_element()
    }

    fn wiki_hits(
        &self,
        q: &SharedString,
        hits: &[Hit],
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if hits.is_empty() {
            let title = format!("找不到「{q}」");
            return ui::empty(Lucide::Search, title, Some("換個字再按 Enter".into()), t)
                .into_any_element();
        }
        let pages = self.wiki.index.as_ref().map(|i| &i.pages);
        div()
            .id("wiki-hits")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.wiki.hits.scroll)
            .pb(px(32.))
            .child(crate::media::width_probe(self.wiki.hits_w.clone()))
            .child(
                div()
                    .px(px(12.))
                    .pb(px(8.))
                    .text_size(tx(12.))
                    .text_color(rgb(t.muted))
                    .child(format!("「{q}」{} 筆", hits.len())),
            )
            .children(hits.iter().enumerate().map(|(i, h)| {
                let (slug, asked) = (h.target().to_owned(), q.clone());
                ui::row(("wiki-hit", i), t)
                    .cursor_pointer()
                    .child(
                        div()
                            .text_size(tx(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(h.label().to_owned()),
                    )
                    .children(h.place(pages).map(|p| {
                        div()
                            .pt(px(2.))
                            .text_size(tx(12.))
                            .text_color(rgb(t.muted))
                            .truncate()
                            .child(p)
                    }))
                    .children(
                        h.excerpt()
                            .map(|s| ui::hit_snippet(&s, self.wiki.hits_w.get(), f32::MAX, t)),
                    )
                    .on_click(cx.listener(move |r, _, _, cx| {
                        r.open_wiki(slug.clone(), true, cx);
                        r.wiki.find_seed = Some(asked.clone());
                    }))
            }))
            .into_any_element()
    }
}

#[test]
fn gone_splits_what_and_why() {
    let why = |s: &str| Some(s.to_owned());
    assert_eq!(
        gone("打不開這頁：連線失敗：中途斷線"),
        Some((BAD[0], why("連線失敗：中途斷線")))
    );
    assert_eq!(gone("搜尋不到"), Some((BAD[1], None)));
    assert_eq!(gone(LOADING), None);
}
