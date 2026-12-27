//! 「這台電腦」的 Wiki 和館藏的本機資料夾（#921）：讀寫都只在這台，給不能離開公司電腦的文件和程式碼用。
//! 這個畫面手上沒有連後端的東西，自己也不連網；站內圖從資料夾讀，外站的圖不拿，外面的連結問過才開。
//! 讀檔在 nook_local，排版跟家裡的 Wiki 共用（wiki.rs 的 Body、Tree）。整理由本機 Herdr 的編纂格做，
//! 兩邊靠 Wiki 資料夾裡的 sources.md 接起來。crates/nook-core/tests/local_wiki.rs 檢查這個檔沒有連後端。

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::TextSelection;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::{
    div, prelude::*, rgb, AnyElement, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    FontWeight, PathPromptOptions, ScrollHandle, SharedString, Subscription, Task, Window,
};
use nook_core::wiki::{self, Node};
use nook_core::wiki_read;
use nook_core::wiki_sources::{Badge, Look};
use nook_herdr::access::{self, Grant};
use nook_local::origin::Origins;
use nook_local::sources::{self, Kind, Source, State};
use nook_local::{Found, Index, Vault};

use crate::local_src::Src;
use crate::settings::{card, row};
use crate::theme::{self, px, tx, Tokens};
use crate::wiki::find;
use crate::wiki::hits::Hits;
use crate::wiki::peek::Peeks;
use crate::wiki::tall::Tall;
use crate::wiki::{
    cols_min, has_toc, image_format, load_scale, save_scale, toc, toc_button, tree_list, Body,
    Cols, Figs, Maths, Tree, TreeAt, SCALE_MAX, SCALE_MIN, SCALE_STEP,
};
use crate::{split, ui, Root, Section};

/// 本機編纂隨時會寫檔：看得到的時候隔幾秒看一次有沒有變
const EVERY: Duration = Duration::from_secs(5);

/// 選的 Wiki 資料夾記在這台（書的快取資料夾旁邊，不漫遊）
fn place_file() -> Option<PathBuf> {
    Some(
        nook_core::cache::default_dir()
            .ok()?
            .parent()?
            .join("local-wiki.txt"),
    )
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// 記過、現在打得開的 Wiki 資料夾
pub(crate) fn saved() -> Option<Vault> {
    let p = std::fs::read_to_string(place_file()?).ok()?;
    Vault::open(Path::new(p.trim())).ok()
}

struct Shown {
    slug: String,
    title: SharedString,
    sections: Vec<wiki::Section>,
    figs: Figs,
    maths: Arc<Maths>,
    imgs: Arc<HashMap<String, Arc<gpui_kit::Image>>>,
    backlinks: Vec<(String, String)>,
    tags: Vec<String>,
    updated: String,
    /// 照哪些檔寫的：給人看的字、點了開哪個檔、原本的網址
    refs: Vec<(String, Option<String>, String)>,
}

/// 給 Root：館藏按了「看 Wiki」
pub(crate) struct Open;

pub(crate) struct LocalWiki {
    vault: Option<Vault>,
    index: Arc<Index>,
    /// 搜尋結果那欄多寬（摘要切兩行用）
    hits_w: Rc<Cell<f32>>,
    tree: Vec<Node>,
    list: Vec<Source>,
    /// 使用者放行過、本機的角色讀得到的資料夾（照設定檔）
    grants: Vec<Grant>,
    /// 開著的原檔，蓋在頁上
    src: Option<Src>,
    open: HashSet<String>,
    tree_at: TreeAt,
    page: Option<Shown>,
    trail: Vec<String>,
    /// 開一頁之前的返回清單；從搜尋結果點的還有那時的 [`Hits::left`]：開不了就回到那時
    undo: Option<(Vec<String>, Option<bool>)>,
    /// 返回清單裡每頁離開時停在哪（第幾塊、往下多少）
    spots: HashMap<String, (usize, gpui_kit::Pixels)>,
    /// 正在返回：頁好了停在這裡
    spot: Option<(usize, gpui_kit::Pixels)>,
    query: Option<(Entity<InputState>, Subscription)>,
    hits: Hits<Found>,
    note: Option<SharedString>,
    /// 頁裡的外部連結：問過才用瀏覽器開
    outside: Option<String>,
    /// 按了「移除」，等再按一次
    removing: Option<String>,
    charts: crate::chart::Charts,
    scroll: ScrollHandle,
    tall: Tall,
    find: Option<Entity<find::FindBar>>,
    /// 從搜尋結果點進來：頁到了直接找搜的那個字
    find_seed: Option<(String, SharedString)>,
    /// 關掉找字時焦點還給 Root（翻頁鍵、⌘F 在那裡收）
    focus: FocusHandle,
    scale: u32,
    /// 換頁、換資料夾、搜尋加一：慢回來的舊結果不蓋新的
    seq: u64,
    /// 使用者換了要看的東西加一（背景重讀不算）：慢開好的原檔不蓋上來
    nav: u64,
    /// 看得到才看檔案有沒有變；中間內容區多寬。Root 每次畫的時候寫
    pub(crate) live: bool,
    pub(crate) main_w: f32,
    /// 左右欄多大（跟家裡的 Wiki 同一套）。也是 Root 寫
    cols: Option<Cols>,
    _tick: Task<()>,
}

impl EventEmitter<Open> for LocalWiki {}

impl Tree for LocalWiki {
    fn toggle(&mut self, slug: &str) {
        if !self.open.remove(slug) {
            self.open.insert(slug.to_owned());
        }
    }
    fn open(&mut self, slug: String, cx: &mut Context<Self>) {
        self.show(slug, true, cx);
    }
    fn jump(&mut self, part: usize) {
        self.tall.go(part);
    }
}

impl LocalWiki {
    fn new(focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        let tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(EVERY).await;
            let again = this.update(cx, |v: &mut Self, cx| {
                if v.live {
                    v.rescan(cx);
                }
            });
            if again.is_err() {
                break;
            }
        });
        let mut v = LocalWiki {
            vault: saved(),
            index: Default::default(),
            hits_w: Default::default(),
            tree: Vec::new(),
            list: Vec::new(),
            grants: Vec::new(),
            src: None,
            open: HashSet::new(),
            tree_at: TreeAt::default(),
            page: None,
            trail: Vec::new(),
            undo: None,
            spots: HashMap::new(),
            spot: None,
            query: None,
            hits: Default::default(),
            note: None,
            outside: None,
            removing: None,
            charts: Default::default(),
            scroll: ScrollHandle::new(),
            tall: Tall::default(),
            find: None,
            find_seed: None,
            focus,
            scale: load_scale(),
            seq: 0,
            nav: 0,
            live: false,
            main_w: 0.,
            cols: None,
            _tick: tick,
        };
        v.guard();
        v.rescan(cx);
        v
    }

    /// 讀檔的限制在有人開格之前就寫好，不等加第一個來源
    fn guard(&mut self) {
        let Some(v) = &self.vault else { return };
        self.note = match access::prepare(v.root()) {
            Ok(false) => None,
            Ok(true) => Some(
                "這個 Wiki 資料夾的讀檔限制寫好了。之前就開在這裡的角色請關掉重開，才會照著做"
                    .into(),
            ),
            Err(e) => Some(e.into()),
        };
    }

    /// 背景走一遍資料夾；有變才換，開著的那頁重讀、留在原來的位置
    fn rescan(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let old = self.index.clone();
        cx.spawn(async move |this, cx| {
            let v = vault.clone();
            let (idx, list, grants) = cx
                .background_executor()
                .spawn(async move {
                    (
                        v.scan(Some(&old)),
                        sources::load(&v),
                        access::granted(v.root()),
                    )
                })
                .await;
            let _ = this.update(cx, |me, cx| {
                if me.vault.as_ref().map(Vault::root) != Some(vault.root()) {
                    return;
                }
                let was = me.grants.len();
                me.grants = grants;
                match list {
                    Ok(l) if l != me.list || me.grants.len() != was => {
                        me.list = l;
                        // 「這頁讀的檔」點不點得開跟著變
                        if let Some(s) = me.page.as_ref().map(|p| p.slug.clone()) {
                            me.load(s, true, cx);
                        }
                        cx.notify();
                    }
                    Ok(_) => {}
                    Err(e) => {
                        me.note = Some(e.into());
                        cx.notify();
                    }
                }
                if *me.index == idx && !me.tree.is_empty() {
                    return;
                }
                let entries: BTreeMap<String, wiki::Entry> = (idx.pages.iter())
                    .map(|(s, m)| {
                        let e = wiki::Entry {
                            title: m.title.clone(),
                            tags: m.tags.clone(),
                            file: m.file.clone(),
                            minutes: 0,
                            day: None,
                        };
                        (s.clone(), e)
                    })
                    .collect();
                me.tree = wiki::tree(&entries);
                me.index = Arc::new(idx);
                match me.page.as_ref().map(|p| p.slug.clone()) {
                    Some(s) if me.index.pages.contains_key(&s) => me.load(s, true, cx),
                    Some(_) => me.page = None,
                    None => {}
                }
                if me.page.is_none() {
                    // 首頁還沒寫就開第一頁
                    let first = (me.index.pages.contains_key("").then(String::new))
                        .or_else(|| me.index.pages.keys().next().cloned());
                    if let Some(s) = first {
                        me.load(s, false, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 開一頁；push：現在這頁放進返回的清單
    pub(crate) fn show(&mut self, slug: String, push: bool, cx: &mut Context<Self>) {
        let left = self.hits.left();
        let over = self.hits.now.is_some().then_some(left);
        self.undo = Some((self.trail.clone(), over));
        if push && !left {
            if let Some(cur) = self.page.as_ref().filter(|p| p.slug != slug) {
                let s = cur.slug.clone();
                match self.tall.spot(&self.scroll) {
                    Some(at) => self.spots.insert(s.clone(), at),
                    None => self.spots.remove(&s),
                };
                self.trail.push(s);
            }
        }
        self.hits.open(push, self.trail.len());
        self.src = None;
        self.nav += 1;
        self.note = None;
        self.outside = None;
        self.spot = None;
        self.load(slug, false, cx);
    }

    fn load(&mut self, slug: String, stay: bool, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        let idx = self.index.clone();
        let list = self.readable();
        self.seq += 1;
        let seq = self.seq;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let p = vault.page(&idx, &slug)?;
                    let from = Origins::new(&list);
                    let (md, figs, maths) = wiki::prepare(&p.markdown, &p.targets, &HashMap::new());
                    let md = from.mark(&slug, &md);
                    let refs = (p.front.refs.iter())
                        .map(|r| {
                            let at = if r.pages.is_empty() {
                                &r.lines
                            } else {
                                &r.pages
                            };
                            let url = from.link(&slug, &r.path, at);
                            let gone = url.is_none() && from.has(&slug);
                            let mark = if gone {
                                "（找不到這個檔，請編纂補）"
                            } else {
                                ""
                            };
                            (r.label() + mark, url, r.url.clone())
                        })
                        .collect();
                    let mut imgs = HashMap::new();
                    for (url, path) in wiki::images(&md, &p.dir) {
                        // images 給的是 `/wiki/<從 Wiki 資料夾算起>`
                        let b = (path.strip_prefix("/wiki/")).and_then(|r| vault.image(r).ok());
                        if let Some((f, b)) = b.and_then(|b| Some((image_format(&b)?, b))) {
                            imgs.insert(url, Arc::new(gpui_kit::Image::from_bytes(f, b)));
                        }
                    }
                    Ok::<_, String>(Shown {
                        sections: wiki::sections(&md),
                        maths: Maths::new(maths),
                        figs: Figs::new(figs),
                        imgs: Arc::new(imgs),
                        title: p.title.into(),
                        slug: p.slug,
                        backlinks: p.backlinks,
                        tags: p.front.tags,
                        updated: p.front.updated,
                        refs,
                    })
                })
                .await;
            let _ = this.update(cx, |me, cx| {
                if me.seq != seq {
                    return;
                }
                let spot = me.spot.take();
                match got {
                    Ok(p) => {
                        me.charts.clear();
                        if !stay {
                            me.open.extend(wiki::ancestors(&p.slug));
                            me.open.insert(p.slug.clone());
                            me.scroll.set_offset(Default::default());
                        }
                        if me.page.as_ref().is_none_or(|o| o.slug != p.slug) {
                            me.tall.find_close();
                        }
                        me.tall.set(&p.sections);
                        if let Some((i, down)) = spot {
                            me.tall.go_spot(i, down);
                        }
                        me.page = Some(p);
                        me.undo = None;
                    }
                    Err(e) => {
                        me.note = Some(e.into());
                        // 還在原來那頁：返回清單回到點之前，從搜尋結果點的就留在結果
                        if let Some((trail, over)) = me.undo.take().filter(|_| !stay) {
                            me.trail = trail;
                            if let Some(left) = over {
                                me.hits.failed(left);
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 返回一層：蓋著的原檔、搜尋結果 → 頁面，從結果點開的頁 → 那份結果，其他 → 上一頁
    fn back(&mut self, cx: &mut Context<Self>) {
        if self.src.take().is_some() || self.hits.back(self.trail.len()) {
            // 還在路上的那頁不等了
            self.seq += 1;
            self.nav += 1;
            self.find_seed = None;
            self.note = None;
            return cx.notify();
        }
        if let Some(s) = self.trail.pop() {
            let at = self.spots.get(&s).copied();
            self.show(s, false, cx);
            self.spot = at;
        }
    }

    /// 放行過的來源。照設定檔，不照清單：清單編纂寫得到
    pub(crate) fn readable(&self) -> Vec<Source> {
        (self.list.iter())
            .filter(|s| self.grants.iter().any(|g| g.is(&s.path)))
            .cloned()
            .collect()
    }

    /// 開原檔。PDF 交給系統看 PDF 的程式，其他當文字畫在這裡
    fn open_src(&mut self, url: String, cx: &mut Context<Self>) {
        let list = self.readable();
        self.nav += 1;
        let nav = self.nav;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let s = (Origins::new(&list).open(&url))
                        .ok_or("這個檔現在開不了：可能搬走或改名了")?;
                    if s.pdf() {
                        return Ok((s, None));
                    }
                    let lines = Origins::read(&s)?;
                    Ok::<_, String>((s, Some(lines)))
                })
                .await;
            let _ = this.update(cx, |me, cx| {
                if me.nav != nav {
                    return;
                }
                me.note = None;
                match got {
                    Ok((s, Some(lines))) => me.src = Some(Src::new(&s, lines)),
                    Ok((s, None)) => {
                        // canonicalize 過的路徑在 Windows 是 `\\?\` 開頭，很多程式不認；開不成系統不會告訴我們
                        let file = nook_local::shown(&s.file);
                        cx.open_with_system(Path::new(&file));
                        let n = format!(
                            "交給看 PDF 的程式開了，請翻到第 {} 頁。沒跳出來就自己開：{file}",
                            s.from
                        );
                        me.note = Some(n.into());
                    }
                    Err(e) => me.note = Some(e.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn close_src(&mut self, cx: &mut Context<Self>) {
        self.src = None;
        self.nav += 1;
        cx.notify();
    }

    /// 連結先看一眼：只讀這個資料夾，不連後端
    pub(crate) fn peeks(&self) -> Option<Peeks> {
        let (vault, idx) = (self.vault.clone()?, self.index.clone());
        // 讀硬碟很快，不用記；檔案改了看到的也是新的
        Some(Peeks::new(Default::default(), move |slug| {
            let p = vault.page(&idx, slug).ok()?;
            Some(wiki::Peek {
                minutes: wiki::reading_minutes(&p.markdown),
                text: wiki::opening(&p.markdown, &p.targets),
                title: p.title,
            })
        }))
    }

    /// 頁裡的連結：[[頁]] 開那頁；檔案:行號 開原檔；https 先問；其他不理
    pub(crate) fn link(&mut self, url: &str, cx: &mut Context<Self>) {
        if let Some(slug) = wiki::link_slug(url) {
            self.show(slug.to_owned(), true, cx);
        } else if url.starts_with("src:") {
            self.open_src(url.to_owned(), cx);
        } else if (url.get(..8)).is_some_and(|p| p.eq_ignore_ascii_case("https://")) {
            self.outside = Some(url.to_owned());
            cx.notify();
        }
    }

    pub(crate) fn search(&mut self, q: String, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        if q.trim().is_empty() {
            self.hits.now = None;
            return cx.notify();
        }
        let idx = self.index.clone();
        self.seq += 1;
        let seq = self.seq;
        cx.spawn(async move |this, cx| {
            let text = q.clone();
            let hits = cx
                .background_executor()
                .spawn(async move { vault.search(&idx, &text) })
                .await;
            let _ = this.update(cx, |me, cx| {
                if me.seq == seq {
                    me.src = None;
                    me.nav += 1;
                    me.hits.put(q.into(), hits);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// ⌘K 比對用：頁名、標題
    pub(crate) fn titles(&self) -> impl Iterator<Item = (&str, &str)> {
        (self.index.pages.iter()).map(|(s, m)| (s.as_str(), m.title.as_str()))
    }

    // ---- 給 Natasha 欄 ----

    pub(crate) fn root(&self) -> Option<PathBuf> {
        self.vault.as_ref().map(|v| v.root().to_owned())
    }

    pub(crate) fn shown(&self) -> Option<String> {
        self.vault.as_ref().map(Vault::shown)
    }

    pub(crate) fn pages(&self) -> Arc<Index> {
        self.index.clone()
    }

    /// 開著哪個檔、捲到哪一小節；在看搜尋結果時沒有
    pub(crate) fn place_now(&self) -> (Option<String>, Option<String>) {
        let Some(p) = self.page.as_ref().filter(|_| self.hits.now.is_none()) else {
            return (None, None);
        };
        let part = self.scroll.top_item().saturating_sub(1);
        (
            self.index.pages.get(&p.slug).map(|m| m.file.clone()),
            wiki_read::place(&p.sections, part),
        )
    }

    /// 離開本機 Wiki：搜尋的字和結果清掉
    fn leave(&mut self) {
        self.live = false;
        self.query = None;
        self.hits = Default::default();
        self.src = None;
        self.nav += 1;
        self.outside = None;
        self.note = None;
    }

    pub(crate) fn key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) -> bool {
        let took = ui::page_keys(&self.scroll, key, shift);
        if took {
            self.tall.key(key);
            cx.notify();
        }
        took
    }

    /// ⌘F、⌘G：找開著的這頁（Root 收到再轉來）
    pub(crate) fn find_key(
        &mut self,
        key: find::Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.page.is_none() || self.hits.now.is_some() || self.src.is_some() {
            return false;
        }
        find::on_key(
            key,
            &mut self.find,
            (&self.tall, &self.scroll),
            &self.focus,
            window,
            cx,
        )
    }

    // ---- 資料夾和來源 ----

    /// 換一個 Wiki 資料夾（沒有就建），記在這台
    fn place(&mut self, dir: &Path, cx: &mut Context<Self>) -> Result<Vault, String> {
        let v = Vault::create(dir)?;
        if let Some(p) = place_file() {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            std::fs::write(&p, v.shown()).map_err(|e| format!("記不住這個資料夾：{e}"))?;
        }
        self.vault = Some(v.clone());
        self.guard();
        self.index = Default::default();
        self.tree.clear();
        self.list.clear();
        self.grants.clear();
        self.src = None;
        self.nav += 1;
        self.open.clear();
        self.trail.clear();
        self.undo = None;
        self.spots.clear();
        self.page = None;
        self.hits = Default::default();
        self.seq += 1;
        self.rescan(cx);
        Ok(v)
    }

    /// 沒選過就用家目錄的 nook-wiki
    fn vault_or_new(&mut self, cx: &mut Context<Self>) -> Result<Vault, String> {
        match &self.vault {
            Some(v) => Ok(v.clone()),
            None => {
                let dir = home().ok_or("找不到家目錄，請先選 Wiki 資料夾")?;
                self.place(&dir.join("nook-wiki"), cx)
            }
        }
    }

    fn pick(
        &mut self,
        prompt: &'static str,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, &mut Context<Self>) -> Result<(), String> + 'static,
    ) {
        let Some(doing) = crate::swap::picker() else {
            return;
        };
        let got = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let _doing = doing;
            let Ok(Ok(Some(paths))) = got.await else {
                return;
            };
            let Some(p) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |me, cx| {
                // 換了 Wiki 資料夾時 guard 會自己寫一句，沒出錯就留著
                me.note = None;
                if let Err(e) = then(me, p, cx) {
                    me.note = Some(e.into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_place(&mut self, cx: &mut Context<Self>) {
        self.pick("用這個資料夾放 Wiki", cx, |me, p, cx| {
            me.place(&p, cx).map(|_| ())
        });
    }

    fn pick_source(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.pick("加這個資料夾", cx, move |me, p, cx| {
            let v = me.vault_or_new(cx)?;
            let had = sources::load(&v)?;
            // 加過的再選一次：補放行；停用的一起開回來
            let path = match sources::add(&v, kind, &p, home().as_deref()) {
                Ok(s) => s.path,
                Err(e) => {
                    let path = sources::listed(&had, &p).ok_or(e)?;
                    let off = |s: &&Source| s.path == path && s.state == State::Off;
                    if let Some(s) = had.iter().find(off) {
                        sources::set_state(&v, &s.name, State::Waiting)?;
                    }
                    path
                }
            };
            let let_in = access::allow(v.root(), &path);
            me.reload(&v, cx)?;
            let_in
        });
    }

    fn reload(&mut self, v: &Vault, cx: &mut Context<Self>) -> Result<(), String> {
        self.list = sources::load(v)?;
        self.grants = access::granted(v.root());
        if let Some(s) = self.page.as_ref().map(|p| p.slug.clone()) {
            self.load(s, true, cx);
        }
        Ok(())
    }

    fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&Vault) -> Result<(), String>) {
        let Some(v) = self.vault.clone() else { return };
        self.removing = None;
        // 做到一半出錯也重讀：畫面要是檔案現在的樣子
        let done = f(&v);
        let read = self.reload(&v, cx);
        self.note = done.and(read).err().map(Into::into);
        cx.notify();
    }

    // ---- 畫 ----

    fn muted(t: &Tokens) -> gpui_kit::Div {
        div().text_size(tx(12.)).text_color(rgb(t.muted))
    }

    fn badge(s: &Source, t: &Tokens) -> gpui_kit::Div {
        let look = match s.state {
            State::Waiting => Look::Waiting,
            State::Running => Look::Running,
            State::Done => Look::Done,
            State::Off => Look::Off,
        };
        let text = s.state.label().to_owned();
        Root::wiki_src_badge(
            &Badge {
                text,
                look,
                frac: None,
            },
            t,
        )
    }

    /// 館藏「原始碼」「文件」分頁的本機資料夾；`home` 是同一頁上面還有家裡的清單
    pub(crate) fn sources_view(
        &mut self,
        kind: Kind,
        home: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mine: Vec<Source> = (self.list.iter())
            .filter(|s| s.kind == kind)
            .cloned()
            .collect();
        let n = mine.len();
        let rows: Vec<_> = (mine.into_iter().enumerate())
            .map(|(i, s)| self.source_row(i, s, t, cx))
            .collect();
        let add = row(t, n == 0)
            .child(Self::muted(t).flex_1().min_w_0().child(match kind {
                Kind::Code => "選一個放程式碼的資料夾，只讀不改",
                Kind::Doc => {
                    "選一個放 PDF、md、txt 的資料夾，只讀不改；Word、PowerPoint 請先另存成 PDF"
                }
            }))
            .child(
                Button::new(("lsrc-add", kind as usize))
                    .small()
                    .icon(Lucide::FolderPlus)
                    .label("加資料夾")
                    .on_click(cx.listener(move |me, _, _, cx| me.pick_source(kind, cx))),
            );
        let place = self.vault.as_ref().map(Vault::shown);
        let waiting = (self.list.iter()).any(|s| s.kind == kind && s.state == State::Waiting);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(home, |d| d.pt(px(12.)).child(ui::heading("這台電腦的資料夾")))
            .child(Self::muted(t).child(
                "只在這台：資料夾、檔名和整理出來的 Wiki 都不會傳出去，別台和手機看不到",
            ))
            .child(card(t).children(rows).child(add))
            .child(Self::muted(t).child(
                "加了就是放行：開在這個 Wiki 資料夾的本機角色（編纂、核稿、Natasha、老師）都讀得到裡面的檔，讀到的內容會送給 Claude 處理；金鑰、.env 不讀",
            ))
            .child(Self::muted(t).child(
                "在這個 Wiki 資料夾開的 Claude，改裡面的檔不會再問你。已經開著的角色要關掉重開，加資料夾、停用、收回才算數",
            ))
            .children(self.strays(t, cx))
            .when(waiting, |d| {
                d.child(Self::muted(t).child(
                    "等整理的：在 Herdr 的 Agents 面板把「本機 Wiki 編纂」拖進 space，資料夾選下面這個，跟它說「開始整理」",
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(Self::muted(t).min_w_0().child(match &place {
                        Some(p) => format!("Wiki 寫在 {p}"),
                        None => "Wiki 會寫在家目錄的 nook-wiki".into(),
                    }))
                    .children(place.map(|p| {
                        Button::new(("lsrc-copy", kind as usize))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Copy)
                            .label("複製路徑")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(p.clone()))
                            })
                    }))
                    .child(
                        Button::new(("lsrc-place", kind as usize))
                            .ghost()
                            .xsmall()
                            .label("換地方")
                            .on_click(cx.listener(|me, _, _, cx| me.pick_place(cx))),
                    ),
            )
            .children((self.note.clone()).map(|n| div().text_color(rgb(t.warn)).child(n)))
            .into_any_element()
    }

    /// 設定檔裡還放行、清單上已經沒有的：編纂改過清單的路徑就會這樣，讓使用者看得到、收得回
    fn strays(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<gpui_kit::Div> {
        let left: Vec<Grant> = (self.grants.iter())
            .filter(|g| !self.list.iter().any(|s| g.is(&s.path)))
            .cloned()
            .collect();
        (!left.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(Self::muted(t).child("不在清單上，但本機角色還讀得到的："))
                .child(card(t).children(left.into_iter().enumerate().map(|(i, g)| {
                    row(t, i == 0)
                        .child(div().flex_1().min_w_0().truncate().child(g.dir))
                        .child(
                            Button::new(("lsrc-stray", i))
                                .small()
                                .label("收回")
                                .on_click(cx.listener(move |me, _, _, cx| {
                                    me.edit(cx, |v| access::revoke(v.root(), &g.rule))
                                })),
                        )
                })))
        })
    }

    fn source_row(&self, i: usize, s: Source, t: &Tokens, cx: &mut Context<Self>) -> gpui_kit::Div {
        let id = |what: &str| SharedString::from(format!("lsrc-{what}-{}-{i}", s.kind as usize));
        // 名稱就是 Wiki 裡的資料夾，跟頁名一樣比
        let dir = format!("{}/", s.name);
        let pages = (self.index.pages.keys())
            .filter(|p| **p == s.name || p.starts_with(&dir))
            .count();
        let front = (self
            .index
            .pages
            .contains_key(&s.name)
            .then(|| s.name.clone()))
        .or_else(|| {
            (self.index.pages.keys())
                .find(|p| p.starts_with(&dir))
                .cloned()
        });
        let buttons = div().flex().flex_none().gap(px(8.));
        let (name, off) = (s.name.clone(), s.state == State::Off);
        let path = s.path.clone();
        let let_in = self.grants.iter().any(|g| g.is(&s.path));
        let buttons = if self.removing.as_ref() == Some(&s.name) {
            buttons
                .child(
                    Button::new(id("keep"))
                        .ghost()
                        .small()
                        .label("留著")
                        .on_click(cx.listener(|me, _, _, cx| {
                            me.removing = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new(id("yes"))
                        .danger()
                        .small()
                        .label("從清單拿掉")
                        .on_click(cx.listener(move |me, _, _, cx| {
                            me.edit(cx, |v| {
                                let gone = sources::remove(v, &name);
                                access::shut(v.root(), &path).and(gone)
                            })
                        })),
                )
        } else {
            let del = name.clone();
            buttons
                .children(front.map(|slug| {
                    Button::new(id("wiki"))
                        .primary()
                        .small()
                        .label("看 Wiki")
                        .on_click(cx.listener(move |me, _, _, cx| {
                            me.show(slug.clone(), true, cx);
                            cx.emit(Open);
                        }))
                }))
                .child(
                    Button::new(id("off"))
                        .ghost()
                        .small()
                        .label(if off { "再整理" } else { "停用" })
                        .on_click(cx.listener(move |me, _, _, cx| {
                            me.edit(cx, |v| {
                                if off {
                                    // 不在這裡放行：路徑是清單寫的，編纂改得到
                                    return sources::set_state(v, &name, State::Waiting);
                                }
                                let set = sources::set_state(v, &name, State::Off);
                                access::shut(v.root(), &path).and(set)
                            })
                        })),
                )
                .child(
                    Button::new(id("del"))
                        .danger()
                        .small()
                        .label("移除")
                        .tooltip("只從清單拿掉：原本的資料夾和寫好的 Wiki 頁都留著")
                        .on_click(cx.listener(move |me, _, _, cx| {
                            me.removing = Some(del.clone());
                            cx.notify();
                        })),
                )
        };
        let line = [
            s.path.clone(),
            s.rev.clone(),
            if pages > 0 {
                format!("{pages} 頁")
            } else {
                String::new()
            },
        ];
        let line: Vec<String> = line.into_iter().filter(|x| !x.is_empty()).collect();
        row(t, i == 0)
            .items_start()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().min_w_0().truncate().child(s.name.clone()))
                            .child(Self::badge(&s, t)),
                    )
                    .child(Self::muted(t).child(line.join(" · ")))
                    .when(off && let_in, |d| {
                        d.child(Self::muted(t).child(
                            "停用了，但本機角色還讀得到它。按「移除」收回",
                        ))
                    })
                    .when(!off && !let_in, |d| {
                        d.child(Self::muted(t).child(
                            "還沒放行：Natasha 讀它會停下來問、頁裡的檔案:行號點不開。按「加資料夾」再選一次它就好",
                        ))
                    })
                    .when(!s.note.is_empty(), |d| {
                        d.child(Self::muted(t).child(s.note.clone()))
                    }),
            )
            .child(buttons)
    }

    fn zoom(&mut self, up: bool, cx: &mut Context<Self>) {
        self.scale = if up {
            (self.scale + SCALE_STEP).min(SCALE_MAX)
        } else {
            self.scale.saturating_sub(SCALE_STEP).max(SCALE_MIN)
        };
        save_scale(self.scale);
        cx.notify();
    }

    /// 返回、首頁、搜尋框、字級
    fn bar(&mut self, t: &Tokens, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let q = match &self.query {
            Some((q, _)) => q.clone(),
            None => {
                let q = cx.new(|cx| InputState::new(window, cx).placeholder("搜尋這台電腦的 Wiki"));
                let sub = cx.subscribe(&q, |me, q, ev: &InputEvent, cx| {
                    if let InputEvent::PressEnter { .. } = ev {
                        me.search(q.read(cx).value().to_string(), cx);
                    }
                });
                self.query = Some((q.clone(), sub));
                q
            }
        };
        let can_back =
            !self.trail.is_empty() || self.src.is_some() || self.hits.can_back(self.trail.len());
        let scale = self.scale;
        let fold = split::fold_button(split::WIKI.key, "分類", cx);
        let has = self.src.is_none()
            && self.hits.now.is_none()
            && self.page.as_ref().is_some_and(|p| has_toc(&p.sections));
        let zoom = |id: &'static str, icon, tip: &'static str, up: bool, can: bool| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(Icon::new(icon))
                .tooltip(tip)
                .accessibility_label(tip)
                .disabled(!can)
                .on_click(cx.listener(move |me, _, _, cx| me.zoom(up, cx)))
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(fold)
            .child(
                Button::new("local-back")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeft)
                    .tooltip("上一頁")
                    .disabled(!can_back)
                    .on_click(cx.listener(|me, _, _, cx| me.back(cx))),
            )
            .child(
                Button::new("local-home")
                    .ghost()
                    .small()
                    .icon(Lucide::House)
                    .tooltip("首頁")
                    .accessibility_label("首頁")
                    .on_click(cx.listener(|me, _, _, cx| me.show(String::new(), true, cx))),
            )
            .child(
                Self::muted(t)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child("只在這台，不會傳出去"),
            )
            .child(
                div().w(px(240.)).min_w(px(72.)).child(
                    Input::new(&q)
                        .small()
                        .h(px(30.))
                        .prefix(Icon::new(IconName::Search).small()),
                ),
            )
            .child(
                ui::well(t)
                    .child(zoom(
                        "local-smaller",
                        IconName::Minus,
                        "字小一點",
                        false,
                        scale > SCALE_MIN,
                    ))
                    .child(
                        Self::muted(t)
                            .w(px(38.))
                            .text_center()
                            .child(format!("{scale}%")),
                    )
                    .child(zoom(
                        "local-bigger",
                        IconName::Plus,
                        "字大一點",
                        true,
                        scale < SCALE_MAX,
                    )),
            )
            .children(toc_button(has, self.main_w, cx))
            .into_any_element()
    }

    fn page_view(&self, p: &Shown, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity().downgrade();
        let zoom = self.scale as f32 / 100.;
        let mut meta: Vec<String> = Vec::new();
        if !p.updated.is_empty() {
            meta.push(format!("更新 {}", p.updated));
        }
        meta.extend(p.tags.iter().map(|x| format!("#{x}")));
        let list = |title: String| {
            div()
                .w_full()
                .mt(px(32.))
                .child(Self::muted(t).pb(px(8.)).child(title))
        };
        // 頁首算一個，目錄的 +1 才對得上
        let head = div()
            .w_full()
            .pb(px(24.))
            .child(
                div()
                    .text_size(tx(28.))
                    .line_height(tx(38.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(p.title.clone()),
            )
            .when(!meta.is_empty(), |d| {
                d.child(Self::muted(t).pt(px(8.)).child(meta.join("  ")))
            });
        let refs = (!p.refs.is_empty()).then(|| {
            list("這頁讀的檔".into())
                .children(p.refs.iter().enumerate().map(|(i, (label, src, web))| {
                    let go = |id: &'static str, text: String, url: String| {
                        div()
                            .id((id, i))
                            .cursor_pointer()
                            .text_color(rgb(t.accent))
                            .hover(|d| d.underline())
                            .child(text)
                            .on_click(cx.listener(move |me, _, _, cx| me.link(&url, cx)))
                    };
                    Self::muted(t)
                        .flex()
                        .flex_wrap()
                        .gap(px(12.))
                        .child(match src {
                            Some(u) => go("local-src", label.clone(), u.clone()).into_any_element(),
                            None => div().child(label.clone()).into_any_element(),
                        })
                        .children(
                            (!web.is_empty())
                                .then(|| go("local-web", "原本的網頁".into(), web.clone())),
                        )
                }))
                .into_any_element()
        });
        let peeks = self.peeks();
        let back = (!p.backlinks.is_empty()).then(|| {
            list(format!("連到這頁的 {}", p.backlinks.len()))
                .child(div().flex().flex_wrap().gap(px(8.)).children(
                    p.backlinks.iter().enumerate().map(|(i, (slug, title))| {
                        let (slug, peek) = (slug.clone(), slug.clone());
                        div()
                            .id(("local-ref", i))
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
                            .child(title.clone())
                            .on_click(
                                cx.listener(move |me, _, _, cx| me.show(slug.clone(), true, cx)),
                            )
                    }),
                ))
                .into_any_element()
        });
        Body {
            figs: &p.figs,
            maths: &p.maths,
            imgs: &p.imgs,
            charts: &self.charts,
            zoom,
            link: Arc::new(move |url, cx| {
                let _ = me.update(cx, |me, cx| me.link(&url, cx));
            }),
            peeks,
        }
        .view(
            "local-page",
            (&self.scroll, &self.tall),
            head.into_any_element(),
            refs.into_iter().chain(back).collect(),
            t,
        )
        .into_any_element()
    }

    fn hits_view(
        &self,
        q: &SharedString,
        hits: &[Found],
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if hits.is_empty() {
            return ui::empty(
                Lucide::Search,
                format!("找不到「{q}」"),
                Some("換個字再按 Enter".into()),
                t,
            )
            .into_any_element();
        }
        div()
            .id("local-hits")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.hits.scroll)
            .pb(px(32.))
            .child(crate::media::width_probe(self.hits_w.clone()))
            .child(
                Self::muted(t)
                    .px(px(12.))
                    .pb(px(8.))
                    .child(format!("「{q}」{} 筆", hits.len())),
            )
            .children(hits.iter().enumerate().map(|(i, h)| {
                let (slug, asked) = (h.slug.clone(), q.clone());
                ui::row(("local-hit", i), t)
                    .cursor_pointer()
                    .child(
                        div()
                            .text_size(tx(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(h.title.clone()),
                    )
                    .child(ui::hit_snippet(&h.snippet, self.hits_w.get(), f32::MAX, t))
                    .on_click(cx.listener(move |me, _, _, cx| {
                        me.show(slug.clone(), true, cx);
                        me.find_seed = Some((slug.clone(), asked.clone()));
                    }))
            }))
            .into_any_element()
    }

    /// 還沒有資料夾、資料夾裡還沒有頁
    fn blank(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let (title, hint) = match &self.vault {
            None => (
                "這台電腦還沒有 Wiki".to_owned(),
                "到館藏的「原始碼」或「文件」加一個資料夾，或直接選已經有的 Wiki 資料夾".to_owned(),
            ),
            Some(v) => (
                "還沒有整理好的頁".to_owned(),
                format!(
                    "在 Herdr 的 Agents 面板把「本機 Wiki 編纂」拖進 space，資料夾選 {}，跟它說「開始整理」。寫好的頁會自己出現在這裡",
                    v.shown()
                ),
            ),
        };
        ui::empty(Lucide::FolderOpen, title, Some(hint.into()), t)
            .child(
                Button::new("local-place")
                    .small()
                    .mt(px(8.))
                    .label("選 Wiki 資料夾")
                    .on_click(cx.listener(|me, _, _, cx| me.pick_place(cx))),
            )
            .into_any_element()
    }
}

impl Render for LocalWiki {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(window);
        let note = |s: SharedString| div().flex_none().text_color(rgb(t.warn)).child(s);
        if self.index.pages.is_empty() {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .children(self.note.clone().map(note))
                .child(self.blank(t, cx));
        }
        let bar = self.bar(t, window, cx);
        let here = self
            .hits
            .now
            .is_none()
            .then_some(self.page.as_ref())
            .flatten();
        let here = here.map(|p| p.slug.clone());
        if let Some((_, q)) = self.find_seed.take_if(|(s, _)| Some(&*s) == here.as_ref()) {
            find::seed(&mut self.find, &self.tall, &q, &self.focus, window, cx);
        }
        let (body, contents) = match (&self.hits.now, &self.page) {
            _ if self.src.is_some() => (
                self.src
                    .as_ref()
                    .map_or_else(|| div().into_any_element(), |s| s.view(t, cx)),
                None,
            ),
            (Some((q, hits)), _) => (self.hits_view(q, hits, t, cx), None),
            (None, Some(p)) => (
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .children(find::row(&self.find, &self.tall))
                    .child(div().flex_1().min_h_0().child(self.page_view(p, t, cx)))
                    .into_any_element(),
                (!split::folded(split::WIKI_TOC.key))
                    .then(|| toc(&p.sections, t, cx))
                    .flatten(),
            ),
            (None, None) => (div().into_any_element(), None),
        };
        let cur = self.page.as_ref().map(|p| p.slug.as_str());
        let shut = split::folded(split::WIKI.key);
        (self.cols.iter()).for_each(|c| self.tree_at.w.set(c.tree));
        let tree =
            (!shut).then(|| tree_list(&self.tree, cur, &self.open, None, &self.tree_at, t, cx));
        let (left, right) = if self.main_w < cols_min(shut) {
            (contents, None)
        } else {
            (None, contents)
        };
        let ask = self.outside.clone().map(|url| {
            let go = url.clone();
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .text_size(tx(13.))
                .child(
                    div()
                        .min_w_0()
                        .child(format!("要用瀏覽器開 {url} 嗎？會連到外面")),
                )
                .child(
                    Button::new("local-out-yes")
                        .small()
                        .label("開")
                        .on_click(cx.listener(move |me, _, _, cx| {
                            me.outside = None;
                            cx.open_url(&go);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("local-out-no")
                        .ghost()
                        .small()
                        .label("不要")
                        .on_click(cx.listener(|me, _, _, cx| {
                            me.outside = None;
                            cx.notify();
                        })),
                )
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(bar)
            .children(self.note.clone().map(note))
            .children(
                self.index
                    .cut
                    .then(|| note("頁太多，後面的沒有列出來".into())),
            )
            .children(ask)
            .children((self.cols.as_ref()).map(|c| c.lay(tree, left, div().child(body), right, t)))
    }
}

/// Root 這邊：Wiki 頁現在看家裡的還是這台電腦的
#[derive(Default)]
pub(crate) struct Local {
    /// None：還沒選過，沒登入、這台又有 Wiki 就先看這台的
    on: Option<bool>,
    view: Option<(Entity<LocalWiki>, [Subscription; 2])>,
    /// 上一次畫的時候在看本機 Wiki
    was: bool,
    /// 看本機 Wiki 時的 Natasha 欄（local_natasha.rs）
    pub(crate) ask: Option<Entity<crate::local_natasha::LocalNatasha>>,
}

impl Local {
    pub(crate) fn view(&self) -> Option<Entity<LocalWiki>> {
        self.view.as_ref().map(|(v, _)| v.clone())
    }
}

impl Root {
    /// 第一次要用才建
    pub(crate) fn local_view(&mut self, cx: &mut Context<Self>) -> Entity<LocalWiki> {
        if let Some((v, _)) = &self.local.view {
            return v.clone();
        }
        let focus = self.focus.clone();
        let v = cx.new(|cx| LocalWiki::new(focus, cx));
        let subs = [
            cx.observe(&v, |_, _, cx| cx.notify()),
            cx.subscribe(&v, |r, _, _: &Open, cx| {
                if r.wiki_local() {
                    r.go(Section::Wiki, cx);
                } else {
                    r.local_switch(true, cx);
                }
            }),
        ];
        self.local.view = Some((v.clone(), subs));
        v
    }

    /// Wiki 頁切在「這台電腦」
    pub(crate) fn wiki_local(&self) -> bool {
        self.local.on == Some(true)
    }

    /// 這台的 Natasha 有問答、在回、在念，或有沒送成的那題（swap.rs）
    pub(crate) fn local_half(&self, cx: &gpui_kit::App) -> bool {
        (self.local.ask.as_ref()).is_some_and(|a| a.read(cx).half())
    }

    /// 正在看本機的東西：Natasha 欄、⌘K、閱讀進度這時都不連後端
    pub(crate) fn on_local(&self) -> bool {
        self.section == Section::Wiki && self.wiki_local()
    }

    /// 進 Wiki 頁：沒登入、沒選過、這台有 Wiki，就先看這台的
    pub(crate) fn local_default(&mut self) {
        if self.local.on.is_none() && self.api.is_none() && saved().is_some() {
            self.local.on = Some(true);
        }
    }

    /// 要開家裡的頁了
    pub(crate) fn local_off(&mut self) {
        if self.wiki_local() {
            self.local.on = Some(false);
        }
    }

    pub(crate) fn local_switch(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.wiki_local() == on {
            return;
        }
        if on {
            self.wiki_drop();
        }
        self.local.on = Some(on);
        // 切回家裡而那頁還沒開過：go 會去開
        self.go(Section::Wiki, cx);
    }

    /// Wiki 標題旁的「家裡｜這台電腦」
    pub(crate) fn local_tabs(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let on = self.wiki_local();
        ui::well(t)
            .flex_none()
            .child(
                ui::tab("wiki-at-home", "家裡", !on, t)
                    .on_click(cx.listener(|r, _, _, cx| r.local_switch(false, cx))),
            )
            .child(
                ui::tab("wiki-at-local", "這台電腦", on, t)
                    .on_click(cx.listener(|r, _, _, cx| r.local_switch(true, cx))),
            )
            .into_any_element()
    }

    /// 每次畫的最前面：不管從哪裡離開（切回家裡、換頁、點了家裡的連結），本機的字都不留給下一頁。
    /// 要在 `wiki_bar` 之前：那裡會讀選的字給 Natasha
    pub(crate) fn local_moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = self.on_local();
        if self.local.was == on {
            return;
        }
        self.local.was = on;
        TextSelection::clear(window, cx);
        self.wiki_unpick();
        if let Some(v) = self.local.view().filter(|_| !on) {
            v.update(cx, |v, _| v.leave());
        }
    }

    /// 每次畫之前：看得到才去看檔案有沒有變
    pub(crate) fn local_prepare(&mut self, cx: &mut Context<Self>) {
        let sources =
            self.section == Section::Library && matches!(self.wiki_src.tab, Some("repo" | "doc"));
        let live = self.on_local() || sources;
        if live {
            self.local_view(cx);
        }
        let w = self.main_w;
        let cols = self.wiki_cols(cx);
        if let Some((v, _)) = &self.local.view {
            v.update(cx, |v, _| {
                v.live = live;
                v.main_w = w;
                v.cols = Some(cols);
            });
        }
    }

    /// 館藏分頁裡本機資料夾那塊
    pub(crate) fn local_sources(
        &self,
        kind: Kind,
        home: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (v, _) = self.local.view.as_ref()?;
        Some(
            v.clone()
                .update(cx, |v, cx| v.sources_view(kind, home, t, cx)),
        )
    }

    /// ⌘K：本機的頁
    pub(crate) fn local_titles(&self, cx: &gpui_kit::App) -> Vec<(String, String)> {
        let Some((v, _)) = &self.local.view else {
            return Vec::new();
        };
        (v.read(cx).titles())
            .map(|(s, t)| (s.to_owned(), t.to_owned()))
            .collect()
    }
}
